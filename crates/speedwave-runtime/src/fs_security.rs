//! Fixes data dir permissions before `SecurityCheck::run()`.

use crate::consts;

/// Fixes the permissions of the data directory.
pub fn ensure_data_dir_permissions() -> anyhow::Result<()> {
    ensure_data_dir_permissions_in(consts::data_dir())
}

#[cfg(unix)]
pub(crate) fn ensure_data_dir_permissions_in(data_dir: &std::path::Path) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let expected_uid = match std::fs::metadata(data_dir) {
        Ok(meta) => meta.uid(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            log::warn!(
                "ensure_data_dir_permissions: cannot read {}: {e}",
                data_dir.display()
            );
            return Ok(());
        }
    };

    let fixed = walk_data_dir(
        data_dir,
        |_| {},
        |entry| {
            let target = target_mode(entry.is_dir, entry.mode);
            (entry.mode != target && entry.uid == expected_uid).then_some(target)
        },
    )?;

    if fixed == 0 {
        log::info!("data dir permissions verified");
    }

    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn ensure_data_dir_permissions_in(_data_dir: &std::path::Path) -> anyhow::Result<()> {
    log::debug!("file permission autofix skipped (non-Unix)");
    Ok(())
}

#[cfg(unix)]
pub(crate) struct Entry<'a> {
    pub(crate) path: &'a std::path::Path,
    pub(crate) mode: u32,
    pub(crate) uid: u32,
    pub(crate) is_dir: bool,
}

#[cfg(unix)]
pub(crate) fn walk_data_dir(
    data_dir: &std::path::Path,
    mut report: impl FnMut(&Entry<'_>),
    mut fix: impl FnMut(&Entry<'_>) -> Option<u32>,
) -> anyhow::Result<u32> {
    use rustix::fs::{openat, Mode, OFlags, CWD};
    use rustix::io::Errno;

    let root = match openat(
        CWD,
        data_dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(0),
        Err(e) => {
            log::warn!("data dir walk: cannot open {}: {e}", data_dir.display());
            return Ok(0);
        }
    };
    let mut fixed = 0;
    walk_dir(&root, data_dir, &mut report, &mut fix, &mut fixed)?;
    Ok(fixed)
}

#[cfg(unix)]
fn walk_dir(
    dir: &rustix::fd::OwnedFd,
    path: &std::path::Path,
    report: &mut dyn FnMut(&Entry<'_>),
    fix: &mut dyn FnMut(&Entry<'_>) -> Option<u32>,
    fixed: &mut u32,
) -> anyhow::Result<()> {
    use rustix::fs::{statat, AtFlags, OFlags};
    use rustix::io::Errno;
    use std::os::unix::ffi::OsStrExt;

    for name in entry_names(dir, path) {
        let entry_path = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
        let stat = match statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(e) => {
                log::warn!("data dir walk: cannot read {}: {e}", entry_path.display());
                continue;
            }
        };
        let Some(entry) = entry_of(&entry_path, &stat) else {
            continue;
        };
        report(&entry);
        let flags = if entry.is_dir {
            OFlags::DIRECTORY
        } else if fix(&entry).is_some() {
            OFlags::NONBLOCK
        } else {
            continue;
        };
        let Some(opened) = open_below(dir, &name, &entry_path, flags) else {
            continue;
        };
        let Ok(stat) = rustix::fs::fstat(&opened) else {
            continue;
        };
        let Some(current) = entry_of(&entry_path, &stat).filter(|now| now.is_dir == entry.is_dir)
        else {
            continue;
        };
        if let Some(target) = fix(&current) {
            chmod_open(&opened, &entry_path, current.mode, target, fixed)?;
        }
        if current.is_dir {
            walk_dir(&opened, &entry_path, report, fix, fixed)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn entry_of<'a>(path: &'a std::path::Path, stat: &rustix::fs::Stat) -> Option<Entry<'a>> {
    use rustix::fs::{FileType, RawMode};

    let is_dir = match FileType::from_raw_mode(stat.st_mode as RawMode) {
        FileType::Directory => true,
        FileType::RegularFile => false,
        _ => return None,
    };
    Some(Entry {
        path,
        mode: (u64::from(stat.st_mode) & 0o777) as u32,
        uid: stat.st_uid,
        is_dir,
    })
}

#[cfg(unix)]
fn entry_names(dir: &rustix::fd::OwnedFd, path: &std::path::Path) -> Vec<std::ffi::CString> {
    let entries = match rustix::fs::Dir::read_from(dir) {
        Ok(entries) => entries,
        Err(e) => {
            log::warn!("data dir walk: cannot read {}: {e}", path.display());
            return Vec::new();
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => names.push(entry.file_name().to_owned()),
            Err(e) => {
                log::warn!("data dir walk: cannot read {}: {e}", path.display());
                break;
            }
        }
    }
    names.retain(|name| !matches!(name.to_bytes(), b"." | b".."));
    names
}

#[cfg(unix)]
fn open_below(
    dir: &rustix::fd::OwnedFd,
    name: &std::ffi::CStr,
    path: &std::path::Path,
    extra: rustix::fs::OFlags,
) -> Option<rustix::fd::OwnedFd> {
    use rustix::fs::{openat, Mode, OFlags};
    use rustix::io::Errno;

    match openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | extra,
        Mode::empty(),
    ) {
        Ok(fd) => Some(fd),
        Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => None,
        Err(e) => {
            log::warn!("data dir walk: cannot open {}: {e}", path.display());
            None
        }
    }
}

#[cfg(unix)]
fn chmod_open(
    fd: &rustix::fd::OwnedFd,
    path: &std::path::Path,
    mode: u32,
    target: u32,
    fixed: &mut u32,
) -> anyhow::Result<()> {
    use anyhow::Context;
    use rustix::fs::{fchmod, Mode};

    fchmod(fd, Mode::from_raw_mode(target as rustix::fs::RawMode))
        .map_err(std::io::Error::from)
        .with_context(|| format!("failed to fix permissions on {}", path.display()))?;
    log::warn!(
        "fixed permissions on {}: {mode:#05o} -> {target:#05o}",
        path.display()
    );
    *fixed += 1;
    Ok(())
}

#[cfg(unix)]
pub(crate) fn target_mode(is_dir: bool, mode: u32) -> u32 {
    if is_dir {
        0o700
    } else {
        mode & !0o077
    }
}

#[cfg(all(test, unix))]
#[expect(
    clippy::unwrap_used,
    reason = "test-only module: unwraps assert setup succeeded"
)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    use std::path::Path;

    #[test]
    fn test_ensure_correct_permissions_noop() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, true);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        assert_eq!(get_mode(&data_dir.join("secrets")), 0o700);
        assert_eq!(get_mode(&data_dir.join("tokens/proj/slack")), 0o700);
        assert_eq!(get_mode(&data_dir.join("bundle-state.json")), 0o600);
        let violations = violations_of(data_dir);
        assert!(
            violations.is_empty(),
            "SecurityCheck should pass for correct permissions, got: {violations:?}"
        );
    }

    #[test]
    fn test_check_reports_a_key_file_with_wider_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, true);
        set_mode(&data_dir.join("secret-store.key"), 0o644);

        let violations = violations_of(data_dir);

        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("secret-store.key"));
        assert!(violations[0].contains("group and other access not allowed"));
    }

    #[test]
    fn test_check_passes_a_file_with_owner_bits_only() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, true);
        set_mode(&data_dir.join("bundle-state.json"), 0o700);
        set_mode(&data_dir.join("secret-store.key"), 0o500);

        let violations = violations_of(data_dir);

        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn test_ensure_fixes_wrong_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, false);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        for dir in [
            "secrets",
            "secrets/proj",
            "tokens/proj/empty-service",
            "oauth/proj",
        ] {
            assert_eq!(get_mode(&data_dir.join(dir)), 0o700, "{dir}");
        }
        for file in [
            "secrets/proj/slack.token.enc",
            "tokens/proj/slack/token.txt",
            "bundle-state.json",
            "secret-store.key",
            "ide-bridge/1234.lock",
        ] {
            assert_eq!(get_mode(&data_dir.join(file)), 0o600, "{file}");
        }
        let violations = violations_of(data_dir);
        assert!(
            violations.is_empty(),
            "SecurityCheck should pass after autofix, got: {violations:?}"
        );
    }

    #[test]
    fn test_ensure_keeps_the_exec_bit_of_an_executable() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        std::fs::create_dir_all(data_dir.join("bin")).unwrap();
        let tool = data_dir.join("bin/tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        set_mode(&tool, 0o755);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        assert_eq!(get_mode(&tool), 0o700);
        assert_eq!(get_mode(&data_dir.join("bin")), 0o700);
    }

    #[test]
    fn test_ensure_never_changes_owner_bits() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        for (name, before, after) in [
            ("a", 0o644, 0o600),
            ("b", 0o755, 0o700),
            ("c", 0o440, 0o400),
        ] {
            let file = data_dir.join(name);
            std::fs::write(&file, "x").unwrap();
            set_mode(&file, before);
            ensure_data_dir_permissions_in(data_dir).unwrap();
            assert_eq!(get_mode(&file), after, "{name}");
        }
    }

    #[test]
    fn test_ensure_fixes_a_deep_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let deep = data_dir.join("a/b/c/d/e");
        std::fs::create_dir_all(&deep).unwrap();
        let file = deep.join("leaf.txt");
        std::fs::write(&file, "x").unwrap();
        for dir in ["a", "a/b", "a/b/c", "a/b/c/d", "a/b/c/d/e"] {
            set_mode(&data_dir.join(dir), 0o755);
        }
        set_mode(&file, 0o664);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        for dir in ["a", "a/b", "a/b/c", "a/b/c/d", "a/b/c/d/e"] {
            assert_eq!(get_mode(&data_dir.join(dir)), 0o700, "{dir}");
        }
        assert_eq!(get_mode(&file), 0o600);
        assert!(violations_of(data_dir).is_empty());
    }

    #[test]
    fn test_ensure_missing_data_dir_ok() {
        let tmp = tempfile::tempdir().unwrap();
        ensure_data_dir_permissions_in(&tmp.path().join("absent")).unwrap();
    }

    #[test]
    fn test_ensure_skips_symlinks_and_does_not_descend_into_them() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(data_dir.join("tokens/proj")).unwrap();
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        set_mode(&outside, 0o755);
        set_mode(&outside.join("sub"), 0o755);
        let outside_file = outside.join("inner.txt");
        std::fs::write(&outside_file, "x").unwrap();
        set_mode(&outside_file, 0o644);
        let loose_file = tmp.path().join("loose.txt");
        std::fs::write(&loose_file, "x").unwrap();
        set_mode(&loose_file, 0o644);
        std::os::unix::fs::symlink(&outside, data_dir.join("secrets")).unwrap();
        std::os::unix::fs::symlink(&outside, data_dir.join("tokens/proj/linked")).unwrap();
        std::os::unix::fs::symlink(&loose_file, data_dir.join("tokens/proj/link.txt")).unwrap();

        ensure_data_dir_permissions_in(&data_dir).unwrap();

        assert_eq!(get_mode(&outside), 0o755);
        assert_eq!(get_mode(&outside.join("sub")), 0o755);
        assert_eq!(get_mode(&outside_file), 0o644);
        assert_eq!(get_mode(&loose_file), 0o644);
        assert_eq!(get_mode(&data_dir.join("tokens/proj")), 0o700);
        assert!(violations_of(&data_dir).is_empty());
    }

    #[test]
    fn test_walk_does_not_follow_a_directory_swapped_for_a_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(data_dir.join("victim")).unwrap();
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        set_mode(&outside.join("sub"), 0o755);
        let outside_file = outside.join("inner.txt");
        std::fs::write(&outside_file, "x").unwrap();
        set_mode(&outside_file, 0o644);

        let fixed = walk_data_dir(
            &data_dir,
            |entry| {
                if entry.path.ends_with("victim") {
                    std::fs::remove_dir(entry.path).unwrap();
                    std::os::unix::fs::symlink(&outside, entry.path).unwrap();
                }
            },
            |_| Some(0o700),
        )
        .unwrap();

        assert_eq!(fixed, 0);
        assert_eq!(get_mode(&outside), 0o755);
        assert_eq!(get_mode(&outside.join("sub")), 0o755);
        assert_eq!(get_mode(&outside_file), 0o644);
    }

    #[test]
    fn test_walk_skips_an_entry_removed_before_the_fix() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        std::fs::create_dir_all(data_dir.join("gone-dir/inner")).unwrap();
        std::fs::write(data_dir.join("gone-file"), "x").unwrap();
        std::fs::write(data_dir.join("kept"), "x").unwrap();
        set_mode(&data_dir.join("kept"), 0o644);

        let fixed = walk_data_dir(
            data_dir,
            |entry| {
                if entry.path.ends_with("gone-dir") {
                    std::fs::remove_dir_all(entry.path).unwrap();
                } else if entry.path.ends_with("gone-file") {
                    std::fs::remove_file(entry.path).unwrap();
                }
            },
            |_| Some(0o600),
        )
        .unwrap();

        assert_eq!(fixed, 1);
        assert_eq!(get_mode(&data_dir.join("kept")), 0o600);
    }

    #[test]
    fn test_walk_takes_the_mode_from_the_opened_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let swapped = data_dir.join("swapped");
        std::fs::write(&swapped, "x").unwrap();
        set_mode(&swapped, 0o644);

        walk_data_dir(
            data_dir,
            |entry| {
                std::fs::remove_file(entry.path).unwrap();
                std::fs::write(entry.path, "y").unwrap();
                set_mode(entry.path, 0o755);
            },
            |entry| Some(target_mode(entry.is_dir, entry.mode)),
        )
        .unwrap();

        assert_eq!(get_mode(&swapped), 0o700);
    }

    #[test]
    fn test_ensure_does_not_fix_uid_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, true);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        let wrong_uid = std::fs::metadata(data_dir).unwrap().uid() + 1;
        let violations =
            crate::compose::SecurityCheck::check_file_security_with_uid(data_dir, wrong_uid);
        assert!(
            violations
                .iter()
                .any(|v| v.message.contains("owned by uid")),
            "At least one violation should be about UID ownership"
        );
    }

    #[test]
    fn test_ensure_roundtrip_fixes_then_check_passes() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, false);
        set_mode(&data_dir.join("tokens"), 0o777);
        set_mode(&data_dir.join("bundle-state.json"), 0o666);
        assert!(!violations_of(data_dir).is_empty());

        ensure_data_dir_permissions_in(data_dir).unwrap();

        let violations = violations_of(data_dir);
        assert!(
            violations.is_empty(),
            "SecurityCheck should pass after autofix, got: {violations:?}"
        );
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn get_mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn violations_of(data_dir: &Path) -> Vec<String> {
        let uid = std::fs::metadata(data_dir).unwrap().uid();
        crate::compose::SecurityCheck::check_file_security_with_uid(data_dir, uid)
            .iter()
            .map(|v| v.message.clone())
            .collect()
    }

    fn create_test_tree(data_dir: &Path, correct_perms: bool) {
        let dir_mode = if correct_perms { 0o700 } else { 0o755 };
        let file_mode = if correct_perms { 0o600 } else { 0o644 };

        let dirs = [
            "secrets",
            "secrets/proj",
            "snapshots",
            "snapshots/proj",
            "tokens",
            "tokens/proj",
            "tokens/proj/slack",
            "tokens/proj/empty-service",
            "ide-bridge",
            "oauth",
            "oauth/proj",
        ];
        for dir in dirs {
            let path = data_dir.join(dir);
            std::fs::create_dir_all(&path).unwrap();
            set_mode(&path, dir_mode);
        }

        let files = [
            "secrets/proj/slack.token.enc",
            "tokens/proj/slack/token.txt",
            "snapshots/proj/snapshot.json",
            "ide-bridge/1234.lock",
            "bundle-state.json",
            "secret-store.key",
            "mcp-os.lock.json",
            "oauth/proj/sharepoint.json",
            "oauth/proj/audit.log",
        ];
        for file in files {
            let path = data_dir.join(file);
            std::fs::write(&path, "test").unwrap();
            set_mode(&path, file_mode);
        }
    }
}
