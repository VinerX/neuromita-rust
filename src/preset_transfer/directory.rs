//! A transfer owns only its new sibling until publication succeeds.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) struct Stage<'a> {
    destination: &'a Path,
    path: PathBuf,
    published: bool,
}

impl<'a> Stage<'a> {
    pub(super) fn create(destination: &'a Path) -> io::Result<Self> {
        let parent = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let metadata = fs::symlink_metadata(parent)?;
        if !destination.is_absolute() || destination.file_name().is_none() || !metadata.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        match fs::symlink_metadata(destination) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        }
        let path = parent.join(format!(
            ".python-presets-stage-{}",
            uuid::Uuid::new_v4().simple()
        ));
        crate::portable::create_private_directory(&path)?;
        Ok(Self {
            destination,
            path,
            published: false,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn publish(mut self) -> Result<(), super::PythonPresetStageError> {
        #[cfg(unix)]
        fs::File::open(&self.path)?.sync_all()?;
        rename_new(&self.path, self.destination)?;
        self.published = true;
        #[cfg(unix)]
        fs::File::open(self.destination.parent().expect("validated parent"))
            .and_then(|file| file.sync_all())
            .map_err(super::PythonPresetStageError::PublishedButNotSynced)?;
        Ok(())
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_dir_all(&self.path)
        {
            tracing::warn!(%error, "could not clean up unpublished Python transfer");
        }
    }
}

#[cfg(windows)]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use crate::portable::file_publication::{publish_staged, report_warning};
    report_warning(publish_staged(from, to, false)?);
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // Keep both C strings alive through the exclusive rename.
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn rename_new(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
