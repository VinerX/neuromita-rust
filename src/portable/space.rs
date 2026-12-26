//! Free-space preflight. This does not reserve space or replace I/O error handling.
use std::{io, path::Path};

pub(crate) fn require(directory: &Path, required: u64) -> io::Result<()> {
    check(required, available(directory)?)
}

pub(crate) fn require_for_file(
    path: &Path,
    sizes: impl IntoIterator<Item = u64>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    require(parent, total(sizes)?)
}

pub(crate) fn total(sizes: impl IntoIterator<Item = u64>) -> io::Result<u64> {
    sizes.into_iter().try_fold(0_u64, |sum, size| {
        sum.checked_add(size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "transfer size exceeds u64"))
    })
}

pub(crate) fn check(required: u64, available: u64) -> io::Result<()> {
    if required > available {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!("insufficient disk space: need {required} bytes, {available} available"),
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn available(directory: &Path) -> io::Result<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut path: Vec<u16> = directory.as_os_str().encode_wide().collect();
    if path.is_empty() || path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if !path.ends_with(&[u16::from(b'\\')]) && !path.ends_with(&[u16::from(b'/')]) {
        path.push(u16::from(b'\\'));
    }
    path.push(0);
    let mut bytes = 0;
    // SAFETY: NUL-terminated directory, valid writable counter, optional outputs omitted.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut bytes, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

#[cfg(unix)]
pub(crate) fn available(directory: &Path) -> io::Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};

    let path = CString::new(directory.as_os_str().as_bytes())?;
    let mut info = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is a C string and statvfs initializes the supplied output on success.
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    let bytes = u128::from(info.f_bavail) * u128::from(info.f_frsize);
    Ok(u64::try_from(bytes).unwrap_or(u64::MAX))
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn available(_: &Path) -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_sizes_cannot_wrap_to_a_small_preflight() {
        assert_eq!(total([0, 3, 5]).unwrap(), 8);
        assert_eq!(
            total([u64::MAX, 1]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn exact_space_is_enough_and_probe_errors_are_not_a_full_disk() {
        check(8192, 8192).unwrap();
        let err = check(8192, 8191).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert!(err.to_string().contains("8191"));
        let missing = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        assert_ne!(
            require(&missing, 1).unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
    }
}
