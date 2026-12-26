//! Cooperating file writers: one stable sidecar lock and atomic replacement.

use std::{io::Write, path::Path};

#[cfg(windows)]
mod windows_private;

#[derive(Clone, Copy)]
enum Publication {
    Create,
    Replace,
    ReplacePrivate,
}

/// Explicitly releases the OS lock independently of inherited file handles.
pub(crate) struct FileWriterLease {
    file: std::fs::File,
}

impl Drop for FileWriterLease {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) fn writer_lock(path: &Path) -> Result<FileWriterLease, std::io::Error> {
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no file name")
    })?;
    let mut lock_name = name.to_os_string();
    lock_name.push(".lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_file_name(lock_name))?;
    file.lock()?;
    Ok(FileWriterLease { file })
}

pub(crate) fn atomic_replace(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    report_warning(atomic_replace_report(path, bytes)?);
    Ok(())
}

pub(crate) fn atomic_create(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    report_warning(publish(path, bytes, Publication::Create, sync_parent)?);
    Ok(())
}

pub(crate) fn atomic_replace_report(
    path: &Path,
    bytes: &[u8],
) -> Result<super::PublicationDurability, std::io::Error> {
    publish(path, bytes, Publication::Replace, sync_parent)
}

pub(crate) fn atomic_replace_private(
    path: &Path,
    bytes: &[u8],
) -> Result<super::PublicationDurability, std::io::Error> {
    publish(path, bytes, Publication::ReplacePrivate, sync_parent)
}

pub(crate) fn report_warning(outcome: super::PublicationDurability) {
    if let super::PublicationDurability::PublishedDurabilityUnconfirmed(reason) = outcome {
        tracing::warn!(%reason, "file published; durability unconfirmed");
    }
}

fn publish(
    path: &Path,
    bytes: &[u8],
    mode: Publication,
    sync: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<super::PublicationDurability, std::io::Error> {
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no file name")
    })?;
    let mut temporary = name.to_os_string();
    temporary.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let temporary = path.with_file_name(temporary);
    match mode {
        Publication::ReplacePrivate => write_new_private(&temporary, bytes)?,
        _ => write_staging(&temporary, bytes, create_temporary)?,
    }
    let replace = !matches!(mode, Publication::Create);
    let publication = publish_staged_with_sync(&temporary, path, replace, sync);
    if publication.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    publication
}

pub(crate) fn write_new_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(not(windows))]
    use self::create_temporary as create;
    #[cfg(windows)]
    use windows_private::create;
    write_staging(path, bytes, create)
}

fn write_staging(
    path: &Path,
    bytes: &[u8],
    create: impl FnOnce(&Path) -> std::io::Result<std::fs::File>,
) -> std::io::Result<()> {
    let mut file = create(path)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn create_temporary(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// The caller has synced and closed a same-directory staging file. Only a
/// failure before name publication is returned as Err.
pub(crate) fn publish_staged(
    temporary: &Path,
    path: &Path,
    replace: bool,
) -> std::io::Result<super::PublicationDurability> {
    publish_staged_with_sync(temporary, path, replace, sync_parent)
}

fn publish_staged_with_sync(
    temporary: &Path,
    path: &Path,
    replace: bool,
    sync: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<super::PublicationDurability> {
    use super::PublicationDurability;
    publish_name(temporary, path, replace)?;
    let mut warnings = Vec::new();
    #[cfg(not(windows))]
    if !replace && let Err(error) = std::fs::remove_file(temporary) {
        warnings.push(format!(
            "private staging cleanup failed at {}: {error}",
            temporary.display()
        ));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if let Err(error) = sync(parent) {
        warnings.push(format!("directory sync unavailable: {error}"));
    }
    Ok(if warnings.is_empty() {
        PublicationDurability::Durable
    } else {
        PublicationDurability::PublishedDurabilityUnconfirmed(warnings.join("; "))
    })
}

#[cfg(not(windows))]
fn publish_name(temporary: &Path, path: &Path, replace: bool) -> std::io::Result<()> {
    if replace {
        std::fs::rename(temporary, path)
    } else {
        std::fs::hard_link(temporary, path)
    }
}

#[cfg(windows)]
fn publish_name(temporary: &Path, path: &Path, replace: bool) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let from = wide(temporary)?;
    let to = wide(path)?;
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn wide(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "NUL in publication path",
        ));
    }
    units.push(0);
    Ok(units)
}

#[cfg(unix)]
fn sync_parent(parent: &Path) -> std::io::Result<()> {
    std::fs::File::open(parent)?.sync_all()
}

#[cfg(windows)]
fn sync_parent(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn sync_parent(_: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "directory durability unavailable",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_staging_never_replaces_or_unlinks_an_existing_file() {
        let path = std::env::temp_dir().join(format!("private-{}", uuid::Uuid::new_v4()));
        write_new_private(&path, b"existing").unwrap();
        assert_eq!(
            write_new_private(&path, b"replacement").unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists,
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn directory_sync_failure_is_not_an_unpublished_error() {
        let root = std::env::temp_dir().join(format!("publication-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("state.json");
        std::fs::write(&path, b"old").unwrap();
        let outcome = publish(&path, b"new", Publication::Replace, |parent| {
            assert_eq!(parent, root);
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            Err(std::io::Error::other("fixture sync failure"))
        })
        .unwrap();
        assert!(matches!(
            outcome,
            super::super::PublicationDurability::PublishedDurabilityUnconfirmed(_)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        let error = atomic_create(&path, b"not allowed").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn writer_unlocks_while_inherited_descriptor_is_still_open() {
        let root = std::env::temp_dir().join(format!("settings-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let first = writer_lock(&path).unwrap();
        let inherited = first.file.try_clone().unwrap();
        drop(first);
        let second = writer_lock(&path).unwrap();
        drop(second);
        drop(inherited);
        std::fs::remove_dir_all(root).unwrap();
    }
}
