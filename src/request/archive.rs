//! Best-effort, redacted request diagnostics. Never part of accepting a turn.
use super::{DiagnosticView, RequestId};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MIB: usize = 1024 * 1024;
pub(super) const BODY_BYTES: usize = 2 * MIB;
pub(super) const PROMPT_BYTES: usize = 2 * MIB;
pub(super) const MESSAGE_COUNT: usize = 2048;
const ENTRY_BYTES: usize = 8 * MIB;
const DIRECTORY_BYTES: u64 = 512 * MIB as u64;
const PENDING: usize = 4;

type Pending = Arc<Mutex<HashMap<RequestId, Arc<DiagnosticView>>>>;

/// A disk copy actually opened in this archive instance. Not transferable through JSON.
#[derive(Clone, Copy, Debug)]
pub struct ArchiveCopy {
    instance: uuid::Uuid,
    id: RequestId,
    timed: bool,
    digest: ring::digest::Digest,
}

enum Job {
    Write(RequestId),
    Remove(ArchiveCopy, tokio::sync::oneshot::Sender<io::Result<()>>),
}

pub(crate) struct RequestArchive {
    instance: uuid::Uuid,
    root: PathBuf,
    enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    pending: Pending,
    sender: Option<mpsc::SyncSender<Job>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl RequestArchive {
    pub(crate) fn open(
        root: PathBuf,
        enabled: impl Fn() -> bool + Send + Sync + 'static,
        retention: impl Fn() -> Option<Duration> + Send + 'static,
    ) -> Option<Arc<Self>> {
        match Self::start(root, Arc::new(enabled), move |storage, root, view| {
            let expires = retention()
                .map(|ttl| {
                    unix_seconds()?
                        .checked_add(ttl.as_secs())
                        .ok_or_else(|| io::Error::other("invalid expiry"))
                })
                .transpose()?;
            storage.persist(root, view, expires)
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
        mut write: impl FnMut(&mut Storage, &Path, &DiagnosticView) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let pending: Pending = Arc::default();
        let (sender, receiver) = mpsc::sync_channel::<Job>(PENDING);
        let work = pending.clone();
        let directory = root.clone();
        let allowed = enabled.clone();
        let worker = thread::Builder::new().name("request-archive".into()).spawn(move || {
            let mut storage = Storage::default();
            let mut next = Instant::now();
            loop {
                if Instant::now() >= next {
                    if let Err(error) = unix_seconds().and_then(|now| storage.expire(&directory, now)) {
                        tracing::warn!(%error, "request archive expiry check failed");
                    }
                    next = Instant::now() + Duration::from_secs(3600);
                }
                let id = match receiver.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(Job::Remove(copy, result)) => {
                        let _ = result.send(storage.remove_copy(&directory, copy));
                        continue;
                    }
                    Ok(Job::Write(id)) => id,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let view = work.lock().expect("pending archive").get(&id).cloned();
                if let Some(view) = view {
                    if allowed() && let Err(error) = write(&mut storage, &directory, &view) {
                        tracing::warn!(request_id = %id, %error, "request context archive failed");
                    }
                    work.lock().expect("pending archive").remove(&id);
                }
            }
        })?;
        Ok(Self {
            instance: uuid::Uuid::new_v4(),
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
                .is_some_and(|tx| tx.try_send(Job::Write(id)).is_ok())
        {
            pending.insert(id, Arc::new(view));
        } else {
            drop(pending);
            tracing::warn!(request_id = %id, "request archive busy or closed; skipped detailed copy");
        }
    }

    pub(super) fn pending(&self, id: RequestId) -> Option<Arc<DiagnosticView>> {
        if !self.enabled() {
            return None;
        }
        self.pending
            .lock()
            .expect("pending archive")
            .get(&id)
            .cloned()
    }

    pub(super) fn opened_copy(&self, id: RequestId, bytes: &[u8]) -> ArchiveCopy {
        ArchiveCopy {
            instance: self.instance,
            id,
            timed: expiry_header(bytes).is_some(),
            digest: ring::digest::digest(&ring::digest::SHA256, bytes),
        }
    }

    pub(super) async fn remove(&self, copy: ArchiveCopy) -> io::Result<()> {
        if self.instance != copy.instance {
            return Err(io::Error::other("archive changed"));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.sender
            .as_ref()
            .ok_or_else(|| io::Error::other("archive closed"))?
            .try_send(Job::Remove(copy, tx))
            .map_err(|_| io::Error::other("archive busy or closed"))?;
        rx.await.map_err(|_| io::Error::other("archive stopped"))?
    }

    pub(super) fn read(&self, id: RequestId) -> io::Result<Vec<u8>> {
        validate_directory(&self.root)?;
        let timed = self.root.join(format!("{id}.timed.json"));
        match read_entry(&timed) {
            Ok(bytes) => {
                let expiry =
                    expiry_header(&bytes).ok_or_else(|| io::Error::other("missing expiry"))?;
                if expiry <= unix_seconds()? {
                    return Err(io::ErrorKind::NotFound.into());
                }
                Ok(bytes)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let bytes = read_entry(&self.root.join(format!("{id}.json")))?;
                if expiry_header(&bytes).is_some() {
                    return Err(io::Error::other("timed entry has an invalid filename"));
                }
                Ok(bytes)
            }
            Err(error) => Err(error),
        }
    }
}

fn unix_seconds() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(io::Error::other)
}

fn validate_directory(root: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::other("invalid archive directory"));
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct TimedEntry<'a> {
    neuromita_expires_unix_s: u64,
    #[serde(flatten)]
    view: &'a DiagnosticView,
}

fn expiry_header(bytes: &[u8]) -> Option<u64> {
    let value = bytes.strip_prefix(br#"{"neuromita_expires_unix_s":"#)?;
    let end = value.iter().position(|&b| b == b',')?;
    std::str::from_utf8(&value[..end]).ok()?.parse().ok()
}

fn read_entry(path: &Path) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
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
    fn remove_copy(&mut self, root: &Path, copy: ArchiveCopy) -> io::Result<()> {
        validate_directory(root)?;
        let suffix = if copy.timed { "timed.json" } else { "json" };
        let path = root.join(format!("{}.{suffix}", copy.id));
        let bytes = read_entry(&path)?;
        if ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref() != copy.digest.as_ref() {
            return Err(io::Error::other("archive entry changed"));
        }
        fs::remove_file(path)?;
        self.used = None;
        Ok(())
    }

    fn expire(&mut self, root: &Path, now: u64) -> io::Result<()> {
        if let Err(error) = validate_directory(root) {
            return if error.kind() == io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(error)
            };
        }
        for item in fs::read_dir(root)? {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(id) = name
                .strip_suffix(".timed.json")
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
            else {
                continue;
            };
            if name != format!("{id}.timed.json") || !item.file_type()?.is_file() {
                continue;
            }
            if let Err(error) = self.expire_entry(&item.path(), id, now) {
                tracing::warn!(%id, %error, "could not expire request copy");
            }
        }
        Ok(())
    }

    fn expire_entry(&mut self, path: &Path, id: uuid::Uuid, now: u64) -> io::Result<()> {
        let mut head = [0; 64];
        fs::File::open(path)?.read_exact(&mut head)?;
        let Some(expiry) = expiry_header(&head) else {
            return Ok(());
        };
        if expiry > now {
            return Ok(());
        }
        let bytes = read_entry(path)?;
        if expiry_header(&bytes) != Some(expiry) {
            return Ok(());
        }
        let record = serde_json::from_slice::<DiagnosticView>(&bytes).map_err(io::Error::other)?;
        if record.schema_version == super::diagnostics::DIAGNOSTIC_SCHEMA_VERSION
            && record.request.id == id
        {
            fs::remove_file(path)?;
            self.used = None;
        }
        Ok(())
    }

    fn persist(
        &mut self,
        root: &Path,
        view: &DiagnosticView,
        expires: Option<u64>,
    ) -> io::Result<()> {
        let mut entry = Entry::default();
        match expires {
            Some(expiry) => serde_json::to_writer(
                &mut entry,
                &TimedEntry {
                    neuromita_expires_unix_s: expiry,
                    view,
                },
            ),
            None => serde_json::to_writer(&mut entry, view),
        }
        .map_err(io::Error::other)?;
        self.publish(root, RequestId(view.request.id), &entry.0, DIRECTORY_BYTES)
    }

    fn publish(&mut self, root: &Path, id: RequestId, data: &[u8], quota: u64) -> io::Result<()> {
        fs::create_dir_all(root)?;
        validate_directory(root)?;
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
        let (path, other) = (
            root.join(format!("{id}.json")),
            root.join(format!("{id}.timed.json")),
        );
        let (target, alternate) = if expiry_header(data).is_some() {
            (other, path)
        } else {
            (path, other)
        };
        if alternate.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        crate::portable::file_publication::atomic_create(&target, data)?;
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
    fn long_dialogue_bounds_both_views_without_losing_total_usage() {
        use crate::generation::{PreparedRequest, PromptMessage, PromptRole, ProviderKind};
        let mut trace = trace(RequestId::new());
        trace.enable_archive_capture();
        let limits = crate::request::DiagnosticsLimits::default();
        let count = MESSAGE_COUNT + 30;
        let messages: Vec<_> = (0..count)
            .map(|_| PromptMessage {
                role: PromptRole::User,
                text: "да".into(),
            })
            .collect();
        trace.provider_requested(PreparedRequest {
            protocol: "google".into(),
            dialect: "gemini".into(),
            provider: ProviderKind::Gemini,
            model: "fixture".into(),
            endpoint: "https://example.test".into(),
            temperature: None,
            max_output_tokens: None,
            prompt: messages.into(),
            payload_json: format!("{}ARCHIVE_ONLY", "x".repeat(limits.max_body_bytes)).into(),
            captured_at: SystemTime::now(),
        });
        assert!(!format!("{trace:?}").contains("ARCHIVE_ONLY"));
        let detailed = trace.take_archive_view(true).unwrap();
        assert!(
            detailed
                .provider_request
                .as_ref()
                .unwrap()
                .body
                .text
                .ends_with("ARCHIVE_ONLY")
        );
        let compact = trace.view();
        for (view, limit) in [(&detailed, MESSAGE_COUNT), (&compact, limits.max_messages)] {
            let prompt = view.prompt.as_ref().unwrap();
            assert!(prompt.messages_truncated);
            assert_eq!(prompt.messages.len(), limit);
            assert_eq!(view.usage.estimated.per_message.len(), limit);
            assert_eq!(view.usage.estimated.input_chars, count * 2);
        }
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
            move |_, _, v| {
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
        assert!(archive.pending(queued).is_none());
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
        let archive = RequestArchive::start(PathBuf::new(), Arc::new(|| true), move |_, _, v| {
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

    #[tokio::test]
    async fn manual_removal_only_accepts_the_exact_opened_copy() {
        let root = std::env::temp_dir().join(format!("nm-remove-{}", RequestId::new()));
        let mut storage = Storage::default();
        let first = RequestId::new();
        let other = RequestId::new();
        storage.persist(&root, &view(first), None).unwrap();
        storage
            .persist(&root, &view(other), Some(u64::MAX))
            .unwrap();
        let archive = RequestArchive::open(root.clone(), || false, || None).unwrap();
        let bytes = archive.read(first).unwrap();
        let copy = archive.opened_copy(first, &bytes);
        let path = root.join(format!("{first}.json"));
        let mut replacement = bytes.clone();
        replacement.push(b' ');
        fs::write(&path, &replacement).unwrap();
        assert!(archive.remove(copy).await.is_err());
        assert_eq!(fs::read(&path).unwrap(), replacement);
        let refreshed = archive.opened_copy(first, &archive.read(first).unwrap());
        archive.remove(refreshed).await.unwrap();
        assert!(!path.exists());
        assert!(archive.remove(refreshed).await.is_err());
        let timed = archive.opened_copy(other, &archive.read(other).unwrap());
        drop(archive);
        let reopened = RequestArchive::open(root.clone(), || false, || None).unwrap();
        assert!(reopened.remove(timed).await.is_err());
        let current = reopened.opened_copy(other, &reopened.read(other).unwrap());
        reopened.remove(current).await.unwrap();
        drop(reopened);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn expiry_only_removes_due_matching_copies_and_releases_quota() {
        let root = std::env::temp_dir().join(format!("nm-expiry-{}", RequestId::new()));
        let mut storage = Storage::default();
        let id = RequestId::new();
        let other = RequestId::new();
        let timed = root.join(format!("{id}.timed.json"));
        let future = RequestId::new();
        let legacy = RequestId::new();
        storage.persist(&root, &view(id), Some(100)).unwrap();
        storage
            .persist(&root, &view(future), Some(u64::MAX))
            .unwrap();
        storage.persist(&root, &view(legacy), None).unwrap();
        assert!(storage.persist(&root, &view(id), None).is_err());
        let mismatched = root.join(format!("{other}.timed.json"));
        fs::copy(&timed, &mismatched).unwrap();
        let unrelated = root.join("notes.timed.json");
        fs::copy(&timed, &unrelated).unwrap();
        storage.expire(&root, 99).unwrap();
        assert!(timed.exists());
        storage.expire(&root, 100).unwrap();
        assert!(!timed.exists());
        assert!(storage.used.is_none());
        assert!(mismatched.exists() && unrelated.exists());
        let archive = RequestArchive::open(root.clone(), || false, || None).unwrap();
        for key in [future, legacy] {
            let record: DiagnosticView =
                serde_json::from_slice(&archive.read(key).unwrap()).unwrap();
            assert_eq!(record.request.id, key.0);
        }
        assert!(archive.read(other).is_err());
        drop(archive);
        assert!(mismatched.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn renamed_timed_entry_cannot_bypass_expiry_or_select_another_copy() {
        let root = std::env::temp_dir().join(format!("nm-expiry-{}", RequestId::new()));
        let id = RequestId::new();
        let mut storage = Storage::default();
        storage.persist(&root, &view(id), Some(u64::MAX)).unwrap();
        let plain = root.join(format!("{id}.json"));
        fs::rename(root.join(format!("{id}.timed.json")), &plain).unwrap();
        let archive = RequestArchive::open(root.clone(), || false, || None).unwrap();
        assert!(archive.read(id).is_err());
        let expired = serde_json::to_vec(&TimedEntry {
            neuromita_expires_unix_s: 1,
            view: &view(id),
        })
        .unwrap();
        fs::write(&plain, &expired).unwrap();
        assert!(archive.read(id).is_err());
        drop(archive);
        assert_eq!(fs::read(plain).unwrap(), expired);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_json_is_never_published() {
        let root = std::env::temp_dir().join(format!("nm-archive-{}", RequestId::new()));
        let mut record = view(RequestId::new());
        record.input.text = "\n".repeat(ENTRY_BYTES / 2);
        assert!(Storage::default().persist(&root, &record, None).is_err());
        assert!(!root.exists());
    }
}
