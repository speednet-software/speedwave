use std::fs::{DirEntry, Metadata};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::Context;

const TEMP_MAX_AGE: Duration = Duration::from_secs(3600);
const LEGACY_TEMP_PREFIX: &str = "write-";

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
enum Access {
    OwnerOnly,
    Shared,
}

/// Mode of an owner-only file.
pub const OWNER_ONLY_FILE_MODE: u32 = 0o600;

/// Mode of an owner-only directory.
pub const OWNER_ONLY_DIR_MODE: u32 = 0o700;

/// Mode of an owner-only executable.
pub const OWNER_EXECUTABLE_FILE_MODE: u32 = 0o700;

/// Restrict file permissions to owner-only access: Unix `chmod 0o600`; Windows DACL with a single
/// `GENERIC_ALL` ACE for the current user.
pub fn set_owner_only(path: &Path) -> Result<(), String> {
    set_owner_only_with_mode(path, OWNER_ONLY_FILE_MODE, false)
}

/// Restrict directory permissions to owner-only access: Unix `chmod 0o700`; Windows DACL with a
/// single inheritable `GENERIC_ALL` ACE for the current user (contents stay owner-accessible).
pub fn set_owner_only_dir(path: &Path) -> Result<(), String> {
    set_owner_only_with_mode(path, OWNER_ONLY_DIR_MODE, true)
}

fn set_owner_only_with_mode(path: &Path, _mode: u32, _dir_inheritable: bool) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(_mode))
            .map_err(|e| e.to_string())?;
    }

    #[cfg(windows)]
    {
        set_windows_acl_owner_only_in(path, _dir_inheritable)?;
    }

    Ok(())
}

#[cfg(windows)]
fn set_windows_acl_owner_only(path: &Path) -> Result<(), String> {
    set_windows_acl_owner_only_in(path, false)
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Windows DACL FFI boundary; every block carries a SAFETY comment"
)]
fn set_windows_acl_owner_only_in(path: &Path, dir_inheritable: bool) -> Result<(), String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_ALL};
    use windows_sys::Win32::Security::Authorization::{
        SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT,
        TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
        PROTECTED_DACL_SECURITY_INFORMATION, SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token_handle = std::mem::zeroed();
        // SAFETY: GetCurrentProcess returns a pseudo-handle needing no close;
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token_handle) == 0 {
            return Err("OpenProcessToken failed".to_string());
        }
        let mut buf = [0u64; 32];
        let mut returned = 0u32;
        // SAFETY: token_handle is live; buf is writable for the byte length passed.
        if GetTokenInformation(
            token_handle,
            TokenUser,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(&buf) as u32,
            &mut returned,
        ) == 0
        {
            CloseHandle(token_handle);
            return Err("GetTokenInformation failed".to_string());
        }
        // SAFETY: the call above succeeded, so buf holds an initialized TOKEN_USER;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let inheritance = if dir_inheritable {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        };
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_ALL,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: inheritance,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: user.User.Sid as *mut _,
            },
        };
        let mut new_acl: *mut ACL = std::ptr::null_mut();
        // SAFETY: ea's SID pointer targets buf, which outlives this call; on success
        if SetEntriesInAclW(1, &ea, std::ptr::null_mut(), &mut new_acl) != 0 {
            CloseHandle(token_handle);
            return Err("SetEntriesInAclW failed".to_string());
        }
        let wide_path: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: wide_path is NUL-terminated UTF-16 and new_acl is valid from
        let rc = SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_acl,
            std::ptr::null_mut(),
        );
        // SAFETY: new_acl and token_handle are owned here and released exactly once.
        LocalFree(new_acl.cast());
        CloseHandle(token_handle);
        if rc != 0 {
            return Err(format!("SetNamedSecurityInfoW failed: rc={rc}"));
        }
        Ok(())
    }
}

/// Test fixture: removes all read access to `path`.
#[cfg(any(test, feature = "test-support"))]
#[expect(
    clippy::expect_used,
    reason = "test fixture: setup failure must panic, not be swallowed"
)]
pub fn make_unreadable_for_test(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 0o000 on test artifact must succeed");
    }

    #[cfg(windows)]
    {
        set_windows_acl_empty_for_test(path).expect("empty-DACL test artifact must succeed");
    }
}

#[cfg(all(windows, any(test, feature = "test-support")))]
#[expect(
    unsafe_code,
    reason = "Windows DACL FFI boundary; every block carries a SAFETY comment"
)]
fn set_windows_acl_empty_for_test(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        InitializeAcl, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION,
    };

    unsafe {
        let mut acl: ACL = std::mem::zeroed();
        let acl_size = std::mem::size_of::<ACL>() as u32;
        // SAFETY: `acl` is a stack-local ACL header sized exactly for zero ACEs;
        if InitializeAcl(&mut acl, acl_size, ACL_REVISION) == 0 {
            return Err("InitializeAcl failed".to_string());
        }
        let wide_path: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: wide_path is NUL-terminated UTF-16 and `acl` is a validly
        let rc = SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &acl,
            std::ptr::null_mut(),
        );
        if rc != 0 {
            return Err(format!("SetNamedSecurityInfoW failed: rc={rc}"));
        }
        Ok(())
    }
}

/// Flushes `file` to stable storage.
#[cfg(unix)]
pub fn fsync_file_durable(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use rustix::io::Errno;
        let fcntl_unsupported = |e: &Errno| {
            matches!(
                *e,
                Errno::NOTSUP | Errno::OPNOTSUPP | Errno::INVAL | Errno::NODEV
            )
        };
        let fsync_unsupported =
            |e: &Errno| matches!(*e, Errno::NOTSUP | Errno::OPNOTSUPP | Errno::NODEV);
        match rustix::fs::fcntl_fullfsync(file) {
            Ok(()) => Ok(()),
            Err(e) if fcntl_unsupported(&e) => match rustix::fs::fsync(file) {
                Ok(()) => Ok(()),
                Err(e2) if fsync_unsupported(&e2) => Ok(()),
                Err(e2) => Err(std::io::Error::from(e2)),
            },
            Err(e) => Err(std::io::Error::from(e)),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        rustix::fs::fsync(file).map_err(std::io::Error::from)
    }
}

/// Flushes `file` to stable storage.
#[cfg(not(unix))]
pub fn fsync_file_durable(_file: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

/// Best-effort flush of the directory entry of a file written into `dir`.
#[cfg(unix)]
pub fn fsync_parent_dir(dir: &Path) {
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = rustix::fs::fsync(&handle);
    }
}

/// Best-effort flush of the directory entry of a file written into `dir`.
#[cfg(not(unix))]
pub fn fsync_parent_dir(_dir: &Path) {}

/// Writes `content` to `path` via write-then-atomic-rename, owner-only perms; destination never
/// appears world-readable. Windows DACL failure returns `Err` (ADR-009); pre-existing dirs removed.
pub fn write_restricted_file(path: &Path, content: &str) -> anyhow::Result<()> {
    if path.is_dir() {
        log::warn!(
            "write_restricted_file: removing unexpected directory at {}",
            path.display()
        );
        std::fs::remove_dir_all(path)?;
    }
    write_atomically(path, content, Access::OwnerOnly)
}

/// Writes `content` to `path` atomically with owner-only permissions.
pub fn write_restricted_file_atomic(path: &Path, content: &str) -> anyhow::Result<()> {
    write_atomically(path, content, Access::OwnerOnly)
}

/// Atomically writes `content` unless the file already holds it; returns whether it wrote.
pub fn write_restricted_file_atomic_if_changed(path: &Path, content: &str) -> anyhow::Result<bool> {
    if std::fs::read(path).is_ok_and(|current| current == content.as_bytes()) {
        return Ok(false);
    }
    write_restricted_file_atomic(path, content)?;
    Ok(true)
}

/// Creates `path` with `content` and owner-only permissions unless it exists; returns whether
/// it created the file. Partly written content shows only where hard links are unavailable.
pub fn create_restricted_file(path: &Path, content: &str) -> anyhow::Result<bool> {
    create_restricted_file_publishing(path, content, |temp, path| std::fs::hard_link(temp, path))
}

/// Writes `content` to `path` atomically without tightening permissions.
pub fn write_shared_file_atomic(path: &Path, content: &str) -> anyhow::Result<()> {
    write_atomically(path, content, Access::Shared)
}

/// Creates `path` if missing and restricts it to the owner.
pub fn ensure_owner_only_dir(path: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(OWNER_ONLY_DIR_MODE))?;
    }

    #[cfg(windows)]
    {
        set_windows_acl_owner_only_in(path, true).map_err(|e| {
            anyhow::anyhow!("DACL tighten failed on directory {}: {}", path.display(), e)
        })?;
    }

    #[cfg(not(any(unix, windows)))]
    {
        compile_error!(
            "ensure_owner_only_dir: unsupported platform — add directory permission logic"
        );
    }

    Ok(())
}

/// Path of the temp file of an atomic write to `target`.
pub fn atomic_write_temp_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(".{name}.tmp.{}.{sequence}", std::process::id()))
}

/// Whether `name` is the name of an atomic write temp file.
pub fn is_atomic_write_temp_name(name: &str) -> bool {
    name.starts_with(LEGACY_TEMP_PREFIX) || is_renamed_temp_name(name)
}

/// Whether `entry` is a dead atomic write temp file.
pub fn is_dead_atomic_write_temp(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .is_some_and(is_atomic_write_temp_name)
        && entry
            .metadata()
            .is_ok_and(|meta| meta.is_file() && is_older_than_temp_max_age(&meta))
}

/// Removes dead atomic write temp files in `dir`.
pub fn sweep_stale_atomic_write_temp_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(is_dead_atomic_write_temp)
        .filter(|entry| std::fs::remove_file(entry.path()).is_ok())
        .count()
}

/// Opens a regular file for reading without following a final-component link or blocking on a FIFO.
pub fn open_regular_file_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let file = no_follow_open_options().open(path)?;
    let meta = file.metadata()?;
    if meta.file_type().is_file() {
        Ok(file)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

/// Reads a file without following a final-component symlink (Unix `O_NOFOLLOW`; Windows
/// `FILE_FLAG_OPEN_REPARSE_POINT` + handle reparse check); regular-file confirmed via the handle.
pub fn read_regular_file_no_follow(path: &Path) -> Result<Option<String>, String> {
    use std::io::Read;

    let opts = no_follow_open_options();
    let mut file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open {}: {e}", path.display())),
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    #[cfg(windows)]
    {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "cannot open {}: refusing symlink/junction",
                path.display()
            ));
        }
    }
    if !meta.file_type().is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    let mut buf = String::new();
    file.read_to_string(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(Some(buf))
}

fn no_follow_open_options() -> std::fs::OpenOptions {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    opts
}

/// `0o600` on Unix) and its parent dir if missing. SSOT lock primitive — callers
/// needing a per-file (not per-datadir) lock point this at a sibling `.lock`.
pub fn with_file_lock_in<F, T>(lock_path: &Path, f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<T>,
{
    use fs2::FileExt;

    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let lock_file = std::fs::File::create(lock_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        lock_file.set_permissions(std::fs::Permissions::from_mode(OWNER_ONLY_FILE_MODE))?;
    }
    lock_file
        .lock_exclusive()
        .with_context(|| format!("Failed to acquire lock at '{}'", lock_path.display()))?;
    let result = f();
    lock_file.unlock()?;
    result
}

fn write_atomically(path: &Path, content: &str, access: Access) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("path has no parent: {}", path.display()))?;
    if path.file_name().is_none() {
        anyhow::bail!("path has no file name: {}", path.display());
    }
    let temp = atomic_write_temp_path(path);

    write_temp_file(&temp, content, access)
        .and_then(|()| {
            std::fs::rename(&temp, path).map_err(|e| {
                anyhow::anyhow!("rename {} -> {}: {}", temp.display(), path.display(), e)
            })
        })
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        })?;

    fsync_parent_dir(parent);
    Ok(())
}

fn create_restricted_file_publishing(
    path: &Path,
    content: &str,
    publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> anyhow::Result<bool> {
    let temp = atomic_write_temp_path(path);
    let published =
        write_temp_file(&temp, content, Access::OwnerOnly).map(|()| publish(&temp, path));
    let _ = std::fs::remove_file(&temp);
    let created = match published? {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(link_error) => create_in_place(path, content).map_err(|e| {
            anyhow::anyhow!("create {}: {e:#} (hard link: {link_error})", path.display())
        })?,
    };
    if created {
        if let Some(parent) = path.parent() {
            fsync_parent_dir(parent);
        }
    }
    Ok(created)
}

fn create_in_place(path: &Path, content: &str) -> anyhow::Result<bool> {
    let file = match create_temp_file(path, Access::OwnerOnly) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    fill_new_file(file, path, content, Access::OwnerOnly)
        .inspect_err(|_| {
            let _ = std::fs::remove_file(path);
        })
        .map(|()| true)
}

fn write_temp_file(temp: &Path, content: &str, access: Access) -> anyhow::Result<()> {
    let _ = std::fs::remove_file(temp);
    let file = create_temp_file(temp, access)?;
    fill_new_file(file, temp, content, access)
}

fn fill_new_file(
    mut file: std::fs::File,
    temp: &Path,
    content: &str,
    access: Access,
) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(unix_mode(access)))?;
    }

    #[cfg(windows)]
    if matches!(access, Access::OwnerOnly) {
        set_windows_acl_owner_only(temp).map_err(|e| {
            anyhow::anyhow!(
                "DACL tighten failed on tempfile {}: {}, refusing to leave a world-readable secret",
                temp.display(),
                e
            )
        })?;
    }

    #[cfg(not(any(unix, windows)))]
    {
        compile_error!(
            "atomic write: unsupported platform, add file permission logic for this target"
        );
    }

    file.write_all(content.as_bytes())?;
    file.flush()?;
    fsync_file_durable(&file)
        .map_err(|e| anyhow::anyhow!("fsync tempfile {}: {}", temp.display(), e))
}

fn create_temp_file(temp: &Path, access: Access) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(unix_mode(access));
    }
    #[cfg(not(unix))]
    let _ = access;
    options.open(temp)
}

#[cfg(unix)]
fn unix_mode(access: Access) -> u32 {
    match access {
        Access::OwnerOnly => OWNER_ONLY_FILE_MODE,
        Access::Shared => 0o644,
    }
}

fn is_renamed_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let mut parts = rest.rsplitn(3, '.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(sequence), Some(pid), Some(head)) => {
            is_number(sequence) && is_number(pid) && head.ends_with(".tmp") && head.len() > 4
        }
        _ => false,
    }
}

fn is_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn is_older_than_temp_max_age(meta: &Metadata) -> bool {
    meta.modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age >= TEMP_MAX_AGE)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    #[test]
    fn make_unreadable_for_test_actually_blocks_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("t");
        std::fs::write(&p, "x").unwrap();
        make_unreadable_for_test(&p);
        let err = std::fs::read(&p).expect_err("read must fail on the planted artifact");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn read_no_follow_reads_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.txt");
        std::fs::write(&path, "line1\nline2\n").unwrap();
        assert_eq!(
            read_regular_file_no_follow(&path).unwrap(),
            Some("line1\nline2\n".to_string())
        );
    }

    #[test]
    fn open_no_follow_opens_a_regular_file_and_refuses_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "x").unwrap();

        let opened = open_regular_file_no_follow(&path);
        let refused = open_regular_file_no_follow(dir.path());

        assert!(opened.is_ok());
        assert!(refused.is_err());
    }

    #[test]
    fn read_no_follow_returns_none_for_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            read_regular_file_no_follow(&dir.path().join("nope")).unwrap(),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_no_follow_rejects_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "sk-ant-SECRET\n").unwrap();
        let link = dir.path().join("log.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(
            read_regular_file_no_follow(&link).is_err(),
            "a symlinked source must not be followed"
        );
    }

    #[cfg(windows)]
    fn assert_junction_rejected(base: &Path) {
        let target = base.join("real");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("secret.txt"), "sk-ant-SECRET\n").unwrap();
        let junction = base.join("log.txt");
        let status = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&junction)
            .arg(&target)
            .status()
            .expect("cmd /C mklink /J must spawn");
        assert!(status.success(), "junction creation must succeed");
        let planted = std::fs::symlink_metadata(&junction).expect("junction must exist");
        assert!(
            planted.file_type().is_symlink(),
            "planted junction must read as a reparse point"
        );
        let r = read_regular_file_no_follow(&junction);
        assert!(
            r.is_err(),
            "a final-component junction must be rejected: {r:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn read_no_follow_rejects_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "sk-ant-SECRET\n").unwrap();
        let link = dir.path().join("log.txt");
        if let Err(e) = std::os::windows::fs::symlink_file(&secret, &link) {
            assert_eq!(
                e.raw_os_error(),
                Some(1314),
                "unexpected symlink_file failure: {e}"
            );
            assert_junction_rejected(dir.path());
            return;
        }
        let r = read_regular_file_no_follow(&link);
        assert!(r.is_err(), "a symlinked source must not be followed: {r:?}");
    }

    #[cfg(windows)]
    #[test]
    fn read_no_follow_rejects_a_junction() {
        let dir = tempfile::tempdir().unwrap();
        assert_junction_rejected(dir.path());
    }

    #[cfg(unix)]
    #[test]
    fn read_no_follow_rejects_a_fifo() {
        use std::os::unix::fs::FileTypeExt;
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("log.txt");
        if std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            assert!(std::fs::symlink_metadata(&fifo)
                .unwrap()
                .file_type()
                .is_fifo());
            let r = read_regular_file_no_follow(&fifo);
            assert!(r.is_err(), "a non-regular file must be rejected: {r:?}");
        }
    }

    #[test]
    fn writes_content_to_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");

        write_restricted_file(&path, "hello").unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "hello");
    }

    #[test]
    fn shared_atomic_write_replaces_content_without_tightening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".wslconfig");
        write_shared_file_atomic(&path, "[wsl2]\n").unwrap();
        write_shared_file_atomic(&path, "[wsl2]\nnetworkingMode=mirrored\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[wsl2]\nnetworkingMode=mirrored\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o644, "shared write must stay world-readable");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sets_mode_0o600_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        write_restricted_file(&path, "abc123").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "expected 0o600, got 0o{mode:o}");
    }

    #[test]
    fn overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");
        std::fs::write(&path, "old content").unwrap();

        write_restricted_file(&path, "new content").unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "new content");
    }

    #[test]
    fn removes_existing_directory_at_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conflict");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inner"), "data").unwrap();

        write_restricted_file(&path, "file now").unwrap();

        assert!(path.is_file(), "expected file at {}", path.display());
        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "file now");
    }

    #[test]
    fn fails_when_parent_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("secret.txt");

        let result = write_restricted_file(&path, "x");

        assert!(result.is_err(), "expected error when parent missing");
    }

    #[test]
    fn writes_empty_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty");

        write_restricted_file(&path, "").unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "");
    }

    #[cfg(unix)]
    #[test]
    fn resets_mode_to_0o600_on_overwrite_of_world_readable_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let before = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(before, 0o644, "test setup: expected 0o644 pre-write");

        write_restricted_file(&path, "new").unwrap();

        let after = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            after, 0o600,
            "overwrite must tighten perms, got 0o{after:o}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn idempotent_consecutive_writes_with_same_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        write_restricted_file(&path, "abc").unwrap();
        write_restricted_file(&path, "abc").unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "abc");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn destination_never_observed_world_readable_under_overwrite() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        write_restricted_file(&path, "new").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn tempfile_created_in_destination_parent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        write_restricted_file(&path, "x").unwrap();
        assert!(path.exists());
    }

    #[test]
    fn atomic_writes_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        write_restricted_file_atomic(&path, "hello").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_sets_mode_0o600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        write_restricted_file_atomic(&path, "x").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn atomic_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        std::fs::write(&path, "old").unwrap();

        write_restricted_file_atomic(&path, "new").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn atomic_leaves_no_tmp_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        write_restricted_file_atomic(&path, "data").unwrap();

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            entries.len(),
            1,
            "only the dest file should remain: {entries:?}"
        );
        assert_eq!(entries[0], "secret");
    }

    #[test]
    fn atomic_recovers_when_stale_tmp_exists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        let stale_tmp = dir
            .path()
            .join(format!(".secret.tmp.{}.legacy", std::process::id()));
        std::fs::write(&stale_tmp, "garbage").unwrap();

        write_restricted_file_atomic(&path, "fresh").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh");
    }

    #[test]
    fn atomic_fails_when_parent_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("secret");

        assert!(write_restricted_file_atomic(&path, "x").is_err());
    }

    #[test]
    fn atomic_crash_before_rename_leaves_destination_with_old_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        write_restricted_file_atomic(&path, "old-content").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old-content");

        let crashed_tmp = dir.path().join(format!(
            ".secret.tmp.{}.simulated-crash",
            std::process::id()
        ));
        std::fs::write(&crashed_tmp, "would-have-been-new-content").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "old-content",
            "destination must be untouched while tmp orphan exists"
        );

        write_restricted_file_atomic(&path, "fresh").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn atomic_concurrent_writes_leave_destination_valid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        let path_a = path.clone();
        let path_b = path.clone();

        let (a, b) = tokio::join!(
            tokio::task::spawn_blocking(move || {
                write_restricted_file_atomic(&path_a, "writer-a")
            }),
            tokio::task::spawn_blocking(move || {
                write_restricted_file_atomic(&path_b, "writer-b")
            }),
        );
        a.unwrap().unwrap();
        b.unwrap().unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert!(
            content == "writer-a" || content == "writer-b",
            "destination must hold exactly one writer's content, got: {content:?}"
        );

        let stragglers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".secret.tmp."))
            .collect();
        assert!(
            stragglers.is_empty(),
            "no .tmp files should remain after both writes: {stragglers:?}"
        );
    }

    #[test]
    fn ensure_dir_creates_missing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("tokens").join("proj").join("local-llm");

        ensure_owner_only_dir(&target).unwrap();

        assert!(target.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn ensure_dir_sets_mode_0o700() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("svc");

        ensure_owner_only_dir(&target).unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_dir_tightens_existing_loose_perms() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("svc");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

        ensure_owner_only_dir(&target).unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn ensure_dir_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("svc");

        ensure_owner_only_dir(&target).unwrap();
        ensure_owner_only_dir(&target).unwrap();

        assert!(target.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn fsync_file_durable_ok_on_open_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let file = std::fs::File::create(&path).unwrap();
        std::io::Write::write_all(&mut (&file), b"data").unwrap();
        fsync_file_durable(&file).expect("fsync of an open writable file must succeed");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn fsync_file_durable_best_effort_on_unsupported_fd() {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();
        assert!(
            fsync_file_durable(&file).is_ok(),
            "unsupported-fsync target must degrade to best-effort, not hard-fail"
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_content_and_mode_survive_fsync() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compose.yml");

        write_restricted_file_atomic(&path, "networks:\n  net: {}\n").unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "networks:\n  net: {}\n"
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "expected 0o600, got 0o{mode:o}");
    }

    #[cfg(unix)]
    #[test]
    fn fsync_parent_dir_is_best_effort_on_missing_dir() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        fsync_parent_dir(&missing);
    }

    #[test]
    fn set_owner_only_sets_600_on_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");
        std::fs::File::create(&path)
            .unwrap()
            .write_all(b"secret")
            .unwrap();

        set_owner_only(&path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "expected 0o600, got 0o{mode:o}");
        }
    }

    #[test]
    fn set_owner_only_preserves_file_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.json");
        std::fs::write(&path, r#"{"key":"value"}"#).unwrap();

        set_owner_only(&path).unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, r#"{"key":"value"}"#);
    }

    #[test]
    fn set_owner_only_fails_on_nonexistent_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("does_not_exist.txt");

        let result = set_owner_only(&path);
        assert!(result.is_err(), "should fail on nonexistent file");
    }

    #[test]
    fn set_owner_only_works_on_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.txt");
        std::fs::File::create(&path).unwrap();

        set_owner_only(&path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "expected 0o600, got 0o{mode:o}");
        }
    }

    #[test]
    fn set_owner_only_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, "abc123").unwrap();

        set_owner_only(&path).unwrap();
        set_owner_only(&path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "expected 0o600, got 0o{mode:o}");
        }
    }

    #[test]
    fn set_owner_only_dir_sets_700_on_unix() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("subdir");
        std::fs::create_dir(&target).unwrap();

        set_owner_only_dir(&target).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "expected 0o700, got 0o{mode:o}");
        }
    }

    #[test]
    fn set_owner_only_dir_works_on_existing_dir() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("existing");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("file.txt"), b"contents").unwrap();

        set_owner_only_dir(&target).unwrap();

        let content = std::fs::read_to_string(target.join("file.txt")).unwrap();
        assert_eq!(content, "contents");
    }

    #[test]
    fn ensure_owner_only_dir_keeps_existing_contents_readable() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("ensure-existing");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("file.txt"), b"contents").unwrap();

        ensure_owner_only_dir(&target).unwrap();

        let content = std::fs::read_to_string(target.join("file.txt")).unwrap();
        assert_eq!(content, "contents");
    }

    #[test]
    fn set_owner_only_dir_fails_on_nonexistent_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("does_not_exist");

        let result = set_owner_only_dir(&target);
        assert!(result.is_err(), "should fail on nonexistent directory");
    }

    #[cfg(unix)]
    #[test]
    fn set_owner_only_tightens_world_readable_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loose.txt");
        std::fs::write(&path, "open").unwrap();

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        set_owner_only(&path).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "expected 0o600 after tightening, got 0o{mode:o}"
        );
    }

    fn backdate(path: &Path, age: std::time::Duration) {
        let file = std::fs::OpenOptions::new()
            .read(path.is_dir())
            .write(!path.is_dir())
            .open(path)
            .unwrap();
        let stamp = std::time::SystemTime::now() - age;
        file.set_modified(stamp).unwrap();
    }

    fn entry_named(dir: &Path, name: &str) -> std::fs::DirEntry {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .find(|e| e.file_name() == name)
            .unwrap()
    }

    #[test]
    fn temp_file_names_are_recognised_strictly() {
        for name in [
            ".a.tmp.1.2",
            ".a.enc.tmp.10.0",
            ".secret-store.key.tmp.4242.17",
            "write-x",
        ] {
            assert!(is_atomic_write_temp_name(name), "{name:?}");
        }
        for name in [
            ".a.tmp.1",
            ".a.tmp.x.2",
            "a.tmp.1.2",
            ".a.tmp.1.",
            ".a.tmp.1.2.bak",
            ".tmp.1.2",
            ".",
            "",
        ] {
            assert!(!is_atomic_write_temp_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_temp_file_is_dead_from_an_hour_of_age() {
        let dir = tempfile::tempdir().unwrap();
        for (name, age_secs, dead) in [
            (".a.tmp.1.1", 3500, false),
            (".a.tmp.1.2", 3600, true),
            (".a.tmp.1.3", 7200, true),
            ("write-old", 3600, true),
            ("write-new", 3500, false),
            ("plain.txt", 7200, false),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, "x").unwrap();
            backdate(&path, std::time::Duration::from_secs(age_secs));
            assert_eq!(
                is_dead_atomic_write_temp(&entry_named(dir.path(), name)),
                dead,
                "{name} aged {age_secs}s"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_with_a_temp_name_is_not_dead() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join(".a.tmp.1.2");
        std::fs::create_dir(&sub).unwrap();
        backdate(&sub, std::time::Duration::from_secs(7200));

        assert!(!is_dead_atomic_write_temp(&entry_named(
            dir.path(),
            ".a.tmp.1.2"
        )));
    }

    #[test]
    fn sweep_removes_only_dead_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let dead = dir.path().join(".a.tmp.1.2");
        let dead_legacy = dir.path().join("write-abc123");
        let fresh = dir.path().join(".a.tmp.1.3");
        let unrelated = dir.path().join("other-file.txt");
        for path in [&dead, &dead_legacy, &fresh, &unrelated] {
            std::fs::write(path, "x").unwrap();
        }
        backdate(&dead, std::time::Duration::from_secs(3600));
        backdate(&dead_legacy, std::time::Duration::from_secs(3600));
        backdate(&unrelated, std::time::Duration::from_secs(7200));

        let removed = sweep_stale_atomic_write_temp_files(dir.path());

        assert_eq!(removed, 2);
        assert!(!dead.exists());
        assert!(!dead_legacy.exists());
        assert!(
            fresh.exists(),
            "a young temp file may belong to a live write"
        );
        assert!(unrelated.exists());
    }

    #[test]
    fn sweep_is_shallow_and_ignores_subdirectories() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join(".looks-like-a-dir.tmp.1.2");
        std::fs::create_dir(&sub).unwrap();
        let nested = sub.join(".nested.tmp.1.2");
        std::fs::write(&nested, "should not be reached").unwrap();
        backdate(&nested, std::time::Duration::from_secs(7200));

        let removed = sweep_stale_atomic_write_temp_files(dir.path());

        assert_eq!(removed, 0, "a directory named like a tempfile is skipped");
        assert!(nested.exists(), "the sweep must not recurse");
    }

    #[test]
    fn sweep_on_missing_directory_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(
            sweep_stale_atomic_write_temp_files(&dir.path().join("does-not-exist")),
            0
        );
    }

    #[test]
    fn sweep_leaves_a_persisted_atomic_write_output_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state-file");
        write_shared_file_atomic(&path, "proj-a").unwrap();
        backdate(&path, std::time::Duration::from_secs(7200));

        let removed = sweep_stale_atomic_write_temp_files(dir.path());

        assert_eq!(removed, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "proj-a");
    }

    fn temp_files_seen_during(
        dir: &Path,
        write: impl Fn(&Path) + Send + Sync,
    ) -> Vec<(String, Option<u32>)> {
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let watcher = scope.spawn(|| {
                let mut seen = Vec::new();
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    for entry in std::fs::read_dir(dir).unwrap().flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.starts_with("target-") {
                            continue;
                        }
                        if let Ok(meta) = entry.metadata() {
                            seen.push((name, mode_of(&meta)));
                        }
                    }
                }
                seen
            });
            for round in 0..40 {
                write(&dir.join(format!("target-{round}")));
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            watcher.join().unwrap()
        })
    }

    #[cfg(unix)]
    fn mode_of(meta: &std::fs::Metadata) -> Option<u32> {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o777)
    }

    #[cfg(not(unix))]
    fn mode_of(_meta: &std::fs::Metadata) -> Option<u32> {
        None
    }

    const LARGE_CONTENT_LEN: usize = 2 * 1024 * 1024;

    #[test]
    fn an_atomic_write_creates_one_temp_file_with_the_shared_name() {
        let dir = tempfile::tempdir().unwrap();
        let content = "x".repeat(LARGE_CONTENT_LEN);

        let seen = temp_files_seen_during(dir.path(), |path| {
            write_restricted_file_atomic(path, &content).unwrap();
            write_shared_file_atomic(path, &content).unwrap();
            write_restricted_file(path, &content).unwrap();
        });

        assert!(!seen.is_empty(), "the watcher saw no temp file");
        for (name, _) in &seen {
            assert!(
                name.starts_with(".target-") && is_atomic_write_temp_name(name),
                "unexpected file during a write: {name:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_temp_file_is_created_with_the_mode_of_its_access() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();

        for (access, expected) in [(Access::OwnerOnly, 0o600), (Access::Shared, 0o644)] {
            let temp = atomic_write_temp_path(&dir.path().join("target"));
            let _file = create_temp_file(&temp, access).unwrap();

            let mode = std::fs::metadata(&temp).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, expected);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_restricted_temp_file_is_never_observed_with_wider_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let content = "x".repeat(LARGE_CONTENT_LEN);

        let seen = temp_files_seen_during(dir.path(), |path| {
            write_restricted_file_atomic(path, &content).unwrap();
        });

        assert!(!seen.is_empty(), "the watcher saw no temp file");
        for (name, mode) in seen {
            assert_eq!(mode, Some(0o600), "{name:?}");
        }
    }

    #[test]
    fn two_writes_to_one_target_use_different_temp_names() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret");

        let first = atomic_write_temp_path(&target);
        let second = atomic_write_temp_path(&target);

        assert_ne!(first, second);
        for temp in [first, second] {
            assert_eq!(temp.parent(), Some(dir.path()));
            assert!(is_atomic_write_temp_name(
                temp.file_name().unwrap().to_str().unwrap()
            ));
        }
    }

    #[test]
    fn write_if_changed_writes_a_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        assert!(write_restricted_file_atomic_if_changed(&path, "a").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a");
    }

    #[test]
    fn write_if_changed_leaves_an_identical_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        write_restricted_file_atomic(&path, "a").unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(!write_restricted_file_atomic_if_changed(&path, "a").unwrap());
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name() != "policy.json")
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn write_if_changed_replaces_different_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        write_restricted_file_atomic(&path, "a").unwrap();
        assert!(write_restricted_file_atomic_if_changed(&path, "b").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b");
    }

    #[test]
    fn write_if_changed_reports_a_write_it_cannot_do() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::create_dir(&path).unwrap();
        assert!(write_restricted_file_atomic_if_changed(&path, "a").is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn creating_a_restricted_file_writes_it_once_and_keeps_an_existing_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        let created = create_restricted_file(&path, "first").unwrap();
        let again = create_restricted_file(&path, "second").unwrap();

        assert!(created);
        assert!(!again);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        let leftovers = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_created_restricted_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        create_restricted_file(&path, "t").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, OWNER_ONLY_FILE_MODE);
    }

    #[test]
    fn creating_a_restricted_file_in_a_missing_directory_fails() {
        let dir = tempfile::tempdir().unwrap();

        let result = create_restricted_file(&dir.path().join("missing").join("token"), "t");

        assert!(result.is_err());
    }

    #[test]
    fn of_many_concurrent_creators_exactly_one_creates_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let start = std::sync::Barrier::new(8);

        let created: Vec<bool> = std::thread::scope(|scope| {
            let creators: Vec<_> = (0..8)
                .map(|n| {
                    let (path, start) = (&path, &start);
                    scope.spawn(move || {
                        start.wait();
                        create_restricted_file(path, &format!("content-{n}")).unwrap()
                    })
                })
                .collect();
            creators.into_iter().map(|c| c.join().unwrap()).collect()
        });

        let winner = created.iter().position(|won| *won).unwrap();
        assert_eq!(created.iter().filter(|won| **won).count(), 1);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("content-{winner}")
        );
    }

    fn links_unsupported(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[test]
    fn without_hard_links_the_file_is_created_once_and_an_existing_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        let created = create_restricted_file_publishing(&path, "first", links_unsupported).unwrap();
        let again = create_restricted_file_publishing(&path, "second", links_unsupported).unwrap();

        assert!(created);
        assert!(!again);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        let leftovers = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn a_link_refused_for_lack_of_permission_also_creates_the_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        let created = create_restricted_file_publishing(&path, "t", |_, _| {
            Err(std::io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();

        assert!(created);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "t");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_created_without_hard_links_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        create_restricted_file_publishing(&path, "t", links_unsupported).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, OWNER_ONLY_FILE_MODE);
    }

    #[test]
    fn a_creator_that_lost_the_link_to_another_one_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");

        let created = create_restricted_file_publishing(&path, "late", |_, _| {
            Err(std::io::ErrorKind::AlreadyExists.into())
        })
        .unwrap();

        assert!(!created);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn without_hard_links_a_directory_that_refuses_the_file_fails_with_both_errors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let read_only = std::fs::Permissions::from_mode(0o500);

        let failed = create_restricted_file_publishing(&path, "t", |_, path| {
            std::fs::set_permissions(path.parent().unwrap(), read_only)?;
            Err(std::io::ErrorKind::Unsupported.into())
        })
        .unwrap_err();

        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.to_string().contains("hard link"), "{failed}");
        assert!(!path.exists());
    }

    #[test]
    fn of_many_concurrent_creators_without_hard_links_exactly_one_creates_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let start = std::sync::Barrier::new(8);

        let created: Vec<bool> = std::thread::scope(|scope| {
            let creators: Vec<_> = (0..8)
                .map(|n| {
                    let (path, start) = (&path, &start);
                    scope.spawn(move || {
                        start.wait();
                        create_restricted_file_publishing(
                            path,
                            &format!("content-{n}"),
                            links_unsupported,
                        )
                        .unwrap()
                    })
                })
                .collect();
            creators.into_iter().map(|c| c.join().unwrap()).collect()
        });

        assert_eq!(created.iter().filter(|won| **won).count(), 1);
    }
}
