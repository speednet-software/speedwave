//! Host filesystem permission auto-fix for security-sensitive paths. Called before
//! `SecurityCheck::run()` on all start paths to fix mode bits; `speedwave check` reports-only.

use crate::consts;

/// Fixes permissions under the default data directory (`~/.speedwave/`): directories to `0o700`,
/// files lose their group and other bits. Skips symlinks; idempotent; no-op on non-Unix.
pub fn ensure_data_dir_permissions() -> anyhow::Result<()> {
    ensure_data_dir_permissions_in(consts::data_dir())
}

#[cfg(unix)]
pub(crate) fn ensure_data_dir_permissions_in(data_dir: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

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
    let mut fixed = 0u32;

    walk_data_dir(data_dir, |path, meta| -> anyhow::Result<()> {
        let mode = meta.mode() & 0o777;
        let target = target_mode(meta.is_dir(), mode);
        if mode == target || meta.uid() != expected_uid {
            return Ok(());
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(target))
            .with_context(|| format!("failed to fix permissions on {}", path.display()))?;
        log::warn!(
            "fixed permissions on {}: {mode:#05o} -> {target:#05o}",
            path.display()
        );
        fixed += 1;
        Ok(())
    })?;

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
pub(crate) fn walk_data_dir<E>(
    data_dir: &std::path::Path,
    mut visit: impl FnMut(&std::path::Path, &std::fs::Metadata) -> Result<(), E>,
) -> Result<(), E> {
    let mut pending = vec![data_dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                log::warn!("data dir walk: cannot read {}: {e}", dir.display());
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) => {
                    log::warn!("data dir walk: cannot read {}: {e}", path.display());
                    continue;
                }
            };
            if meta.is_symlink() || !(meta.is_dir() || meta.is_file()) {
                continue;
            }
            visit(&path, &meta)?;
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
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
        std::fs::create_dir_all(&outside).unwrap();
        set_mode(&outside, 0o755);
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
        assert_eq!(get_mode(&outside_file), 0o644);
        assert_eq!(get_mode(&loose_file), 0o644);
        assert_eq!(get_mode(&data_dir.join("tokens/proj")), 0o700);
        assert!(violations_of(&data_dir).is_empty());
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
}
