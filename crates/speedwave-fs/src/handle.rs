use std::fs::File;
use std::path::PathBuf;

/// The path an open file has now, with every link resolved.
pub fn opened_path(file: &File) -> std::io::Result<PathBuf> {
    platform::opened_path(file)
}

/// The hard links of an open file.
pub fn link_count(file: &File) -> std::io::Result<u64> {
    platform::link_count(file)
}

#[cfg(unix)]
mod platform {
    use std::fs::File;
    use std::path::PathBuf;

    #[cfg(target_os = "macos")]
    pub(super) fn opened_path(file: &File) -> std::io::Result<PathBuf> {
        use std::os::unix::ffi::OsStrExt;
        let path = rustix::fs::getpath(file)?;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(path.as_bytes())))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn opened_path(file: &File) -> std::io::Result<PathBuf> {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(super) fn opened_path(_: &File) -> std::io::Result<PathBuf> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    pub(super) fn link_count(file: &File) -> std::io::Result<u64> {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.nlink())
    }
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Windows file handle FFI boundary; every block carries a SAFETY comment"
)]
mod platform {
    use std::fs::File;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::PathBuf;

    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION,
        FILE_NAME_NORMALIZED, VOLUME_NAME_DOS,
    };

    pub(super) fn opened_path(file: &File) -> std::io::Result<PathBuf> {
        let mut buffer = vec![0u16; 1024];
        loop {
            let capacity = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
            // SAFETY: the handle belongs to `file`, which outlives the call, and `buffer` holds `capacity` u16 values.
            let written = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    capacity,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            };
            let written = usize::try_from(written).unwrap_or(usize::MAX);
            if written == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if written < buffer.len() {
                buffer.truncate(written);
                return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
            }
            buffer.resize(written + 1, 0);
        }
    }

    pub(super) fn link_count(file: &File) -> std::io::Result<u64> {
        // SAFETY: BY_HANDLE_FILE_INFORMATION is a plain C struct of integers, for which all zero bytes are a valid value.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the handle belongs to `file`, which outlives the call, and `info` is a valid out pointer.
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(u64::from(info.nNumberOfLinks))
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    #[test]
    fn an_open_file_reports_its_resolved_path_and_its_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let target = root.join("target.txt");
        std::fs::write(&target, b"x").unwrap();
        let file = File::open(&target).unwrap();
        assert_eq!(opened_path(&file).unwrap(), target);
        assert_eq!(link_count(&file).unwrap(), 1);
        std::fs::hard_link(&target, root.join("twin.txt")).unwrap();
        assert_eq!(link_count(&file).unwrap(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_opened_through_a_link_reports_the_link_target() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let target = root.join("outside.txt");
        std::fs::write(&target, b"x").unwrap();
        std::fs::create_dir(root.join("project")).unwrap();
        std::os::unix::fs::symlink(&target, root.join("project").join("link.txt")).unwrap();
        let file = File::open(root.join("project").join("link.txt")).unwrap();
        assert_eq!(opened_path(&file).unwrap(), target);
    }
}
