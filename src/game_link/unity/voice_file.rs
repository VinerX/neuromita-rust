use crate::voice::AudioArtifact;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

const RETENTION: Duration = Duration::from_secs(86_400);
const SWEEP_INTERVAL: Duration = Duration::from_secs(3600);
static LAST_SWEEP: Mutex<Option<Instant>> = Mutex::new(None);

// Until the frame has an owner, cancellation must also discard its audio.
pub(in crate::game_link) struct VoiceFile {
    path: PathBuf,
    published: bool,
}

impl VoiceFile {
    pub(super) async fn stage(audio: AudioArtifact) -> io::Result<Self> {
        tokio::task::spawn_blocking(move || {
            let directory = std::env::temp_dir().join("neuromita-unity-voice");
            Self::write(&directory, &audio.bytes, &LAST_SWEEP)
        })
        .await
        .map_err(io::Error::other)?
    }

    fn write(directory: &Path, bytes: &[u8], last: &Mutex<Option<Instant>>) -> io::Result<Self> {
        if bytes.is_empty() || bytes.len() > 64 * 1024 * 1024 {
            return Err(io::Error::other("Unity voice artifact exceeds limits"));
        }
        if !directory.is_absolute()
            || directory.to_string_lossy().starts_with(r"\\")
            || directory.to_string_lossy().starts_with("//")
        {
            return Err(io::Error::other(
                "Unity voice output requires a local directory",
            ));
        }
        fs::create_dir_all(directory)?;
        let metadata = directory.symlink_metadata()?;
        if !metadata.is_dir() || redirected(&metadata) {
            return Err(io::Error::other(
                "Unity voice output requires a plain directory",
            ));
        }
        sweep(directory, last);
        let path = directory.join(format!("{}.wav", Uuid::new_v4()));
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        let staged = Self {
            path,
            published: false,
        };
        let result = file.write_all(bytes).and_then(|_| file.sync_all());
        drop(file);
        result?;
        Ok(staged)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
    pub(in crate::game_link) fn publish(mut self) {
        self.published = true;
    }
}

impl Drop for VoiceFile {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn sweep(directory: &Path, last: &Mutex<Option<Instant>>) {
    let Ok(mut previous) = last.try_lock() else {
        return;
    };
    if previous.is_some_and(|at| at.elapsed() < SWEEP_INTERVAL) {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    *previous = Some(Instant::now());
    drop(previous);
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("wav")
            && path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
                Uuid::parse_str(s).is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == s)
            })
            && let Ok(meta) = entry.metadata()
            && meta.is_file()
            && !redirected(&meta)
            && meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age > RETENTION)
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancellation_between_write_and_publication_discards_audio() {
        let root = std::env::temp_dir().join(format!("voice-cancel-{}", Uuid::new_v4()));
        let directory = root.clone();
        let (ready, path) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let staged = tokio::task::spawn_blocking(move || {
                VoiceFile::write(&directory, b"audio", &Mutex::new(None)).unwrap()
            })
            .await
            .unwrap();
            ready.send(staged.path().to_owned()).unwrap();
            std::future::pending::<()>().await;
            staged.publish();
        });
        let file = path.await.unwrap();
        assert!(file.is_file());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!file.exists());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn only_published_audio_survives_handoff_and_cleanup_is_scoped() {
        let root = std::env::temp_dir().join(format!("voice-handoff-{}", Uuid::new_v4()));
        let timer = Mutex::new(None);
        let write = || VoiceFile::write(&root, b"audio", &timer).unwrap();
        let aborted = write();
        let path = aborted.path().to_owned();
        assert_eq!(fs::read(&path).unwrap(), b"audio");
        drop(aborted);
        assert!(!path.exists());
        let published = write();
        let published_path = published.path().to_owned();
        published.publish();
        assert!(published_path.is_file());
        let unrelated = root.join("reference.wav");
        let expired = root.join(format!("{}.wav", Uuid::new_v4()));
        for path in [&expired, &unrelated] {
            fs::File::create(path)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - RETENTION - Duration::from_secs(2))
                .unwrap();
        }
        drop(write());
        assert!(expired.exists());
        *timer.lock().unwrap() = None;
        drop(write());
        assert!(!expired.exists());
        assert!(unrelated.exists() && published_path.exists());
        assert!(VoiceFile::write(&root, &[], &timer).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
