use std::path::Path;

use rustix::io::Errno;

#[cfg(target_os = "macos")]
const ABSENT: Errno = Errno::NOATTR;
#[cfg(target_os = "linux")]
const ABSENT: Errno = Errno::NODATA;

/// Removes the extended attribute `name` of `path`; returns whether the file had it.
pub fn remove_extended_attribute(path: &Path, name: &str) -> std::io::Result<bool> {
    match rustix::fs::removexattr(path, name) {
        Ok(()) => Ok(true),
        Err(e) if e == ABSENT => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    const NAME: &str = if cfg!(target_os = "macos") {
        "com.apple.quarantine"
    } else {
        "user.speedwave.test"
    };

    #[test]
    fn an_attribute_is_removed_once_and_then_reported_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("host");
        std::fs::write(&file, b"x").unwrap();
        if let Err(e) = rustix::fs::setxattr(
            &file,
            NAME,
            b"0081;0;Chrome;",
            rustix::fs::XattrFlags::empty(),
        ) {
            assert_eq!(
                e,
                Errno::OPNOTSUPP,
                "only a file system without user attributes skips"
            );
            return;
        }
        assert!(remove_extended_attribute(&file, NAME).unwrap());
        assert!(!remove_extended_attribute(&file, NAME).unwrap());
        assert!(rustix::fs::getxattr_query(&file, NAME).is_err());
    }

    #[test]
    fn a_file_without_the_attribute_reports_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("host");
        std::fs::write(&file, b"x").unwrap();
        assert!(!remove_extended_attribute(&file, NAME).unwrap());
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(remove_extended_attribute(&tmp.path().join("missing"), NAME).is_err());
    }
}
