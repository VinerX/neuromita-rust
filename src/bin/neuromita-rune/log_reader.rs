//! Bounded append-oriented session-log reader. All file operations run in FileWork.
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub(super) use super::features::logs::{LogDelta, MAX_BYTES, MAX_LINES};
const MAX_LINE_BYTES: usize = 16 * 1024;
const GUARD_BYTES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Identity(u64, u64);

#[cfg(unix)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok(Identity(meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::{mem::MaybeUninit, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // The borrowed file handle remains valid; successful Win32 calls initialize the output.
    let info = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    Ok(Identity(
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

#[derive(Default, Clone)]
pub(super) struct LogCursor {
    identity: Option<Identity>,
    offset: u64,
    guard: Vec<u8>,
    pending: Vec<u8>,
    discard: bool,
    overlong: bool,
}

fn read_at(file: &mut File, start: u64, count: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; count];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl LogCursor {
    pub fn read(mut self, path: &Path) -> Result<(Self, LogDelta), String> {
        self.read_inner(path).map_err(|e| e.to_string())
    }

    fn read_inner(&mut self, path: &Path) -> io::Result<(Self, LogDelta)> {
        if !std::fs::metadata(path)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Log is not a regular file",
            ));
        }
        let mut file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Log is not a regular file",
            ));
        }
        let id = identity(&file)?;
        let size = file.metadata()?.len();
        let same_prefix = self.identity == Some(id)
            && size >= self.offset
            && size - self.offset <= MAX_BYTES as u64
            && read_at(
                &mut file,
                self.offset - self.guard.len() as u64,
                self.guard.len(),
            )? == self.guard;
        let mut delta = LogDelta {
            reset: !same_prefix,
            lines: VecDeque::new(),
        };
        if !same_prefix {
            *self = Self {
                identity: Some(id),
                offset: size.saturating_sub(MAX_BYTES as u64),
                ..Self::default()
            };
            if self.offset > 0 {
                self.discard = read_at(&mut file, self.offset - 1, 1)?[0] != b'\n';
            }
        }
        // Bound each poll. A large backlog intentionally re-seeds from the latest tail.
        let bytes = read_at(&mut file, self.offset, (size - self.offset) as usize)?;
        self.consume(&bytes, &mut delta);
        self.offset = size;
        if !bytes.is_empty() || delta.reset {
            self.guard = read_at(
                &mut file,
                size.saturating_sub(GUARD_BYTES as u64),
                size.min(GUARD_BYTES as u64) as usize,
            )?;
            // Detect a concurrent truncate/rewrite of the bytes just read at the cursor boundary.
            let overlap = bytes.len().min(self.guard.len());
            if bytes[bytes.len() - overlap..] != self.guard[self.guard.len() - overlap..] {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Log changed during read",
                ));
            }
        }
        Ok((std::mem::take(self), delta))
    }

    fn consume(&mut self, bytes: &[u8], delta: &mut LogDelta) {
        for &byte in bytes {
            if byte == b'\n' {
                if !self.discard || self.overlong {
                    let line = if self.overlong {
                        "[Log line omitted: exceeds 16 KiB]".to_owned()
                    } else {
                        let raw = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
                        String::from_utf8_lossy(raw).into_owned()
                    };
                    if delta.lines.len() == MAX_LINES {
                        delta.lines.pop_front();
                        // No previous UI row can survive this many new complete rows.
                        delta.reset = true;
                    }
                    delta.lines.push_back(line);
                }
                self.pending.clear();
                self.discard = false;
                self.overlong = false;
            } else if !self.discard {
                if self.pending.len() == MAX_LINE_BYTES {
                    self.pending.clear();
                    self.discard = true;
                    self.overlong = true;
                } else {
                    self.pending.push(byte);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("neuromita-log-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn add(path: &Path, bytes: &[u8]) {
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    #[test]
    fn cursor_appends_complete_utf8_crlf_and_preserves_partial_record() {
        let dir = TempDir::new();
        let path = dir.path().join("session.log");
        fs::write(&path, b"INFO first\nWARN \xd0").unwrap();
        let (cursor, first) = LogCursor::default().read(&path).unwrap();
        assert!(first.reset);
        assert_eq!(first.lines, ["INFO first"]);
        assert_eq!(cursor.pending, b"WARN \xd0");
        add(&path, b"\x90\r");
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(!delta.reset && delta.lines.is_empty());
        add(&path, b"\n\nDEBUG end\n");
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(!delta.reset);
        assert_eq!(delta.lines, ["WARN А", "", "DEBUG end"]);
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(!delta.reset && delta.lines.is_empty());
        assert_eq!(cursor.offset, fs::metadata(&path).unwrap().len());
    }

    #[test]
    fn cursor_reseeds_on_rotation_truncation_and_changed_boundary() {
        let dir = TempDir::new();
        let path = dir.path().join("session.log");
        fs::write(&path, b"INFO old\npending").unwrap();
        let (cursor, _) = LogCursor::default().read(&path).unwrap();
        fs::rename(&path, dir.path().join("old.log")).unwrap();
        fs::write(&path, b"INFO old\npending\nNEW\n").unwrap();
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(delta.reset);
        assert_eq!(delta.lines, ["INFO old", "pending", "NEW"]);
        fs::write(&path, b"INFO cut\n").unwrap();
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(delta.reset);
        assert_eq!(delta.lines, ["INFO cut"]);
        fs::write(&path, b"INFO new\nEXTRA\n").unwrap();
        let (_, delta) = cursor.read(&path).unwrap();
        assert!(delta.reset);
        assert_eq!(delta.lines, ["INFO new", "EXTRA"]);
    }

    #[test]
    fn cursor_bounds_backlog_and_overlong_records() {
        let dir = TempDir::new();
        let path = dir.path().join("session.log");
        fs::write(&path, b"first\n").unwrap();
        let (cursor, _) = LogCursor::default().read(&path).unwrap();
        add(&path, &vec![b'x'; MAX_LINE_BYTES + 1]);
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(delta.lines.is_empty() && cursor.pending.is_empty() && cursor.overlong);
        add(&path, b"\nINFO ok\n");
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert_eq!(
            delta.lines,
            ["[Log line omitted: exceeds 16 KiB]", "INFO ok"]
        );
        add(&path, &vec![b'x'; MAX_BYTES + 5]);
        add(&path, b"\nINFO tail\n");
        let (cursor, delta) = cursor.read(&path).unwrap();
        assert!(delta.reset);
        assert_eq!(delta.lines, ["INFO tail"]);
        add(&path, &vec![b'\n'; MAX_LINES + 20]);
        let (_, delta) = cursor.read(&path).unwrap();
        assert!(delta.reset);
        assert_eq!(delta.lines.len(), MAX_LINES);
    }
}
