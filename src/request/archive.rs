//! Best-effort, redacted request diagnostics. Never part of accepting a turn.
use super::{DiagnosticView, RequestId};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

const MIB: usize = 1024 * 1024;
pub(super) const BODY_BYTES: usize = 2 * MIB;
pub(super) const PROMPT_BYTES: usize = 2 * MIB;
pub(super) const MESSAGE_COUNT: usize = 2048;
const ENTRY_BYTES: usize = 8 * MIB;
const DIRECTORY_BYTES: u64 = 512 * MIB as u64;
const PENDING: usize = 4;

type Pending = Arc<Mutex<HashMap<RequestId, Arc<DiagnosticView>>>>;

pub(crate) struct RequestArchive {
    root: PathBuf,
    enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    pending: Pending,
    sender: Option<mpsc::SyncSender<RequestId>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl RequestArchive {
    pub(crate) fn open(
        root: PathBuf,
        enabled: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Option<Arc<Self>> {
        let mut storage = Storage::default();
        match Self::start(root, Arc::new(enabled), move |root, view| {
            storage.persist(root, view)
        }) {
            Ok(archive) => Some(Arc::new(archive)),
            Err(error) => {
                tracing::warn!(%error, "request archive unavailable");
                None
            }
        }
    }

    pub(super) fn enabled(&self) -> bool {
        (self.enabled)()
    }

    fn start(
        root: PathBuf,
        enabled: Arc<dyn Fn() -> bool + Send + Sync>,
        mut write: impl FnMut(&Path, &DiagnosticView) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let pending: Pending = Arc::default();
        let (sender, receiver) = mpsc::sync_channel::<RequestId>(PENDING);
        let work = pending.clone();
        let directory = root.clone();
        let allowed = enabled.clone();
        let worker = thread::Builder::new().name("request-archive".into()).spawn(move || {
            while let Ok(id) = receiver.recv() {
                let view = work.lock().expect("pending archive").get(&id).cloned();
                if let Some(view) = view {
                    if allowed() && let Err(error) = write(&directory, &view) {
                        tracing::warn!(request_id = %id, %error, "request context archive failed");
                    }
                    work.lock().expect("pending archive").remove(&id);
                }
            }
        })?;
        Ok(Self {
            root,
            enabled,
            pending,
            sender: Some(sender),
            worker: Some(worker),
        })
    }

    pub(super) fn enqueue(&self, view: DiagnosticView) {
        if !self.enabled() {
            return;
        }
        let id = RequestId(view.request.id);
        let mut pending = self.pending.lock().expect("pending archive");
        if pending.contains_key(&id) {
            return;
        }
        // Count the in-flight write as well. A full queue drops the newest diagnostic only.
        if pending.len() < PENDING
            && self
                .sender
                .as_ref()
                .is_some_and(|tx| tx.try_send(id).is_ok())
        {
            pending.insert(id, Arc::new(view));
        } else {
            drop(pending);
            tracing::warn!(request_id = %id, "request archive busy or closed; skipped detailed copy");
        }
    }

    pub(super) fn pending(&self, id: RequestId) -> Option<Arc<DiagnosticView>> {
        self.pending
            .lock()
            .expect("pending archive")
            .get(&id)
            .cloned()
    }

    pub(super) fn read(&self, id: RequestId) -> io::Result<Vec<u8>> {
        let path = self.root.join(format!("{id}.json"));
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() || metadata.len() > ENTRY_BYTES as u64 {
            return Err(io::Error::other("invalid request archive entry"));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        fs::File::open(path)?
            .take(ENTRY_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > ENTRY_BYTES {
            return Err(io::Error::other("overlong request archive entry"));
        }
        Ok(bytes)
    }
}

impl Drop for RequestArchive {
    fn drop(&mut self) {
        // Only the last registry closes the sender. Drain accepted work before reopening.
        drop(self.sender.take());
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::warn!("request archive worker stopped unexpectedly");
        }
    }
}

#[derive(Default)]
struct Entry(Vec<u8>);

impl Write for Entry {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > ENTRY_BYTES - self.0.len() {
            return Err(io::Error::other("request diagnostic exceeds entry limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Storage {
    used: Option<u64>,
}

impl Storage {
    fn persist(&mut self, root: &Path, view: &DiagnosticView) -> io::Result<()> {
        let mut entry = Entry::default();
        serde_json::to_writer(&mut entry, view).map_err(io::Error::other)?;
        self.publish(root, RequestId(view.request.id), &entry.0, DIRECTORY_BYTES)
    }

    fn publish(&mut self, root: &Path, id: RequestId, data: &[u8], quota: u64) -> io::Result<()> {
        fs::create_dir_all(root)?;
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(io::Error::other("invalid archive directory"));
        }
        // One writer per profile. Count legacy files once, never evict user data implicitly.
        let used = match self.used {
            Some(bytes) => bytes,
            None => {
                let mut bytes = 0u64;
                for file in fs::read_dir(root)? {
                    let file = file?;
                    if file.file_type()?.is_file() {
                        bytes = bytes.saturating_add(file.metadata()?.len());
                    }
                }
                self.used = Some(bytes);
                bytes
            }
        };
        if quota.saturating_sub(used) < data.len() as u64 {
            return Err(io::Error::other("request diagnostic directory full"));
        }
        crate::portable::file_publication::atomic_create(&root.join(format!("{id}.json")), data)?;
        self.used = Some(used + data.len() as u64);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        identity::CharacterId,
        request::{RequestMetadata, RequestSource, RequestTrace, TurnIntent},
    };
    use std::time::Duration;

    fn trace(id: RequestId) -> RequestTrace {
        RequestTrace::new(
            RequestMetadata {
                id,
                character_id: CharacterId::Kind,
                source: RequestSource::Presenter,
                intent: TurnIntent::Initiate,
            },
            "test",
            Default::default(),
        )
    }

    fn view(id: RequestId) -> DiagnosticView {
        trace(id).view()
    }

    #[test]
    fn large_prompt_shares_one_utf8_budget_and_marks_missing_messages() {
        use crate::generation::{PreparedRequest, PromptMessage, PromptRole, ProviderKind};
        let mut trace = trace(RequestId::new());
        trace.enable_archive_capture();
        trace.provider_requested(PreparedRequest {
            protocol: "google".into(),
            dialect: "gemini".into(),
            provider: ProviderKind::Gemini,
            model: "fixture".into(),
            endpoint: "https://example.test".into(),
            temperature: None,
            max_output_tokens: None,
            prompt: [
                PromptMessage {
                    role: PromptRole::System,
                    text: "s".repeat(PROMPT_BYTES - 3).into(),
                },
                PromptMessage {
                    role: PromptRole::User,
                    text: "да".into(),
                },
                PromptMessage {
                    role: PromptRole::User,
                    text: "x".into(),
                },
            ]
            .into(),
            payload_json: "x".repeat(BODY_BYTES + 1).into(),
            captured_at: std::time::SystemTime::now(),
        });
        let view = trace.take_archive_view(true).unwrap();
        let prompt = view.prompt.unwrap();
        assert_eq!(prompt.messages.len(), 1);
        assert!(prompt.messages_truncated);
        assert!(prompt.messages[0].text.truncated);
        assert_eq!(prompt.messages[0].text.text, "д");
        let body = view.provider_request.unwrap().body;
        assert!(body.truncated);
        assert_eq!(body.text.len(), BODY_BYTES);
        assert!(trace.prompt.unwrap().messages_truncated);
    }

    #[test]
    fn disabled_archive_skips_new_copies_and_rechecks_queued_work() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let allowed = Arc::new(AtomicBool::new(false));
        let flag = allowed.clone();
        let (ready, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let first = RequestId::new();
        let archive = RequestArchive::start(
            PathBuf::new(),
            Arc::new(move || flag.load(Ordering::Acquire)),
            move |_, v| {
                ready.send(RequestId(v.request.id)).unwrap();
                if v.request.id == first.0 {
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Ok(())
            },
        )
        .unwrap();
        let disabled = RequestId::new();
        archive.enqueue(view(disabled));
        assert!(archive.pending(disabled).is_none());
        allowed.store(true, Ordering::Release);
        archive.enqueue(view(first));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), first);
        let queued = RequestId::new();
        archive.enqueue(view(queued));
        assert!(archive.pending(queued).is_some());
        allowed.store(false, Ordering::Release);
        resume.send(()).unwrap();
        drop(archive);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn stalled_writer_preserves_pending_order_and_drops_only_overflow() {
        let (ready, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let ids: Vec<_> = (0..=PENDING).map(|_| RequestId::new()).collect();
        let first = ids[0];
        let archive = RequestArchive::start(PathBuf::new(), Arc::new(|| true), move |_, v| {
            ready.send(RequestId(v.request.id)).unwrap();
            if v.request.id == first.0 {
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                return Err(io::Error::other("simulated disk failure"));
            }
            Ok(())
        })
        .unwrap();
        archive.enqueue(view(first));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), first);
        for id in &ids {
            archive.enqueue(view(*id));
        }
        for id in &ids[..PENDING] {
            assert_eq!(archive.pending(*id).unwrap().request.id, id.0);
        }
        assert!(archive.pending(ids[PENDING]).is_none());
        resume.send(()).unwrap();
        drop(archive);
        assert_eq!(rx.into_iter().collect::<Vec<_>>(), ids[1..PENDING]);
    }

    #[test]
    fn quota_counts_prior_files_and_never_replaces_or_deletes_them() {
        let root = std::env::temp_dir().join(format!("nm-archive-{}", RequestId::new()));
        let mut storage = Storage::default();
        let id = RequestId::new();
        storage.publish(&root, id, b"one", 6).unwrap();
        assert!(storage.publish(&root, id, b"two", 6).is_err());
        storage.publish(&root, RequestId::new(), b"two", 6).unwrap();
        assert!(
            Storage::default()
                .publish(&root, RequestId::new(), b"x", 6)
                .is_err()
        );
        assert_eq!(fs::read(root.join(format!("{id}.json"))).unwrap(), b"one");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_json_is_never_published() {
        let root = std::env::temp_dir().join(format!("nm-archive-{}", RequestId::new()));
        let mut record = view(RequestId::new());
        record.input.text = "\n".repeat(ENTRY_BYTES / 2);
        assert!(Storage::default().persist(&root, &record).is_err());
        assert!(!root.exists());
    }
}
