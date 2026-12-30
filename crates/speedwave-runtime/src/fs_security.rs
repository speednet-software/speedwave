use crate::consts;

/// Repairs the permissions of Speedwave's own data dir roots.
pub fn ensure_data_dir_permissions() -> anyhow::Result<()> {
    ensure_data_dir_permissions_in(consts::data_dir())
}

/// Whether `dir` holds the lock files of the bridges this release runs.
pub fn is_bridge_lock_root(data_dir: &std::path::Path, dir: &std::path::Path) -> bool {
    bridge_lock_roots(data_dir).iter().any(|root| root == dir)
}

#[cfg(unix)]
pub(crate) fn ensure_data_dir_permissions_in(data_dir: &std::path::Path) -> anyhow::Result<()> {
    use speedwave_fs::{ensure_tree, TreePolicy};
    use std::os::unix::fs::MetadataExt;

    let owner_uid = match std::fs::metadata(data_dir) {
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
    let policy = TreePolicy::owner_only(owner_uid);

    let mut fixed = 0;
    let mut unfixable: Vec<String> = Vec::new();
    for (root, root_policy) in protected_trees(data_dir, owner_uid) {
        let part = ensure_tree(&root, &root_policy)?;
        fixed += part.fixed.len();
        unfixable.extend(part.unfixable.iter().map(|p| p.display().to_string()));
    }
    let store = speedwave_secret_store::ensure_store_permissions(data_dir, &policy)?;
    fixed += store.fixed.len();
    unfixable.extend(store.unfixable);

    for location in &unfixable {
        log::warn!("cannot fix permissions on {location}");
    }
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
pub(crate) fn protected_trees(
    data_dir: &std::path::Path,
    owner_uid: u32,
) -> Vec<(std::path::PathBuf, speedwave_fs::TreePolicy)> {
    let owner_only = speedwave_fs::TreePolicy::owner_only(owner_uid);
    let executables = speedwave_fs::TreePolicy {
        file_mode: speedwave_fs::OWNER_EXECUTABLE_FILE_MODE,
        ..owner_only
    };
    protected_roots(data_dir)
        .into_iter()
        .map(|root| (root, owner_only))
        .chain(std::iter::once((browser_host_dir(data_dir), executables)))
        .collect()
}

#[cfg(unix)]
fn protected_roots(data_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    [
        data_dir.join("snapshots"),
        data_dir.join("tokens"),
        data_dir.join(consts::OAUTH_SUBDIR),
        data_dir
            .join(speedwave_browser_protocol::BROWSER_SUBDIR)
            .join(consts::BROWSER_MCP_LOCK_FILE),
        data_dir.join(consts::CLAUDE_MANAGED_SUBDIR),
        data_dir.join(crate::bundle::BUNDLE_STATE_FILE),
        data_dir.join(consts::MCP_OS_LOCK_FILE),
    ]
    .into_iter()
    .chain(bridge_lock_roots(data_dir))
    .collect()
}

fn bridge_lock_roots(data_dir: &std::path::Path) -> [std::path::PathBuf; 3] {
    [
        crate::compose::ide_lock_root(data_dir),
        crate::plugin_bridge::lock_root_in(data_dir),
        data_dir.join(speedwave_browser_protocol::BRIDGE_LOCK_SUBDIR),
    ]
}

#[cfg(unix)]
fn browser_host_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir
        .join(speedwave_browser_protocol::BROWSER_SUBDIR)
        .join(speedwave_browser_protocol::HOST_SUBDIR)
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

    const OUTSIDE_THE_SCOPE: [&str; 6] = [
        "claude-home/proj/.claude/plugins/marketplaces",
        "claude-resources/core/skills",
        "lima/data",
        "logs/proj",
        "audit/proj",
        "usage/proj",
    ];

    #[test]
    fn the_lock_directories_of_the_ide_plugin_and_browser_bridges_are_bridge_lock_roots() {
        let data_dir = Path::new("/data");

        for name in ["ide-bridge", "plugin-bridge", "browser-bridge"] {
            assert!(
                is_bridge_lock_root(data_dir, &data_dir.join(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn other_directories_are_no_bridge_lock_roots() {
        let data_dir = Path::new("/data");

        for dir in [
            data_dir.join("figma-bridge"),
            data_dir.join("ide-bridge").join("resql"),
            data_dir.join("tokens"),
            data_dir.to_path_buf(),
            Path::new("/elsewhere/ide-bridge").to_path_buf(),
        ] {
            assert!(!is_bridge_lock_root(data_dir, &dir), "{}", dir.display());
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
        assert!(violations[0].contains("has mode 0o644, expected 0o600"));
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
            "snapshots",
            "tokens/proj/empty-service",
            "oauth/proj",
            "claude-managed/proj",
            "ide-bridge",
            "plugin-bridge",
            "plugin-bridge/proj",
            "plugin-bridge/proj/presale",
            "browser-bridge",
        ] {
            assert_eq!(get_mode(&data_dir.join(dir)), 0o700, "{dir}");
        }
        for file in [
            "secrets/proj/slack.token.enc",
            "tokens/proj/slack/token.txt",
            "bundle-state.json",
            "mcp-os.lock.json",
            "secret-store.key",
            "ide-bridge/1234.lock",
            "plugin-bridge/proj/presale/1234.lock",
            "browser-bridge/1234.lock",
            "browser/mcp.lock.json",
            "claude-managed/proj/managed-settings.json",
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
    fn test_check_reports_a_plugin_bridge_lock_file_with_wider_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, true);
        set_mode(
            &data_dir.join("plugin-bridge/proj/presale/1234.lock"),
            0o644,
        );

        let violations = violations_of(data_dir);

        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("1234.lock"));
        assert!(violations[0].contains("has mode 0o644, expected 0o600"));
    }

    #[test]
    fn test_ensure_keeps_the_native_host_executable_for_its_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let host_dir = data_dir.join("browser/host");
        std::fs::create_dir_all(&host_dir).unwrap();
        let host = host_dir.join("speedwave-browser-host");
        std::fs::write(&host, "x").unwrap();
        set_mode(&host_dir, 0o755);
        set_mode(&host, 0o755);
        let violations = violations_of(data_dir);
        assert_eq!(violations.len(), 2, "{violations:?}");

        ensure_data_dir_permissions_in(data_dir).unwrap();

        assert_eq!(get_mode(&host_dir), 0o700);
        assert_eq!(get_mode(&host), 0o700);
        assert!(violations_of(data_dir).is_empty());
    }

    #[test]
    fn test_check_reports_a_native_host_without_the_execute_bit() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let host_dir = data_dir.join("browser/host");
        std::fs::create_dir_all(&host_dir).unwrap();
        set_mode(&host_dir, 0o700);
        let host = host_dir.join("speedwave-browser-host");
        std::fs::write(&host, "x").unwrap();
        set_mode(&host, 0o600);

        let violations = violations_of(data_dir);

        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("has mode 0o600, expected 0o700"));
    }

    #[test]
    fn test_ensure_fixes_a_deep_tree_below_a_root() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let deep = data_dir.join("oauth/proj/a/b/c");
        std::fs::create_dir_all(&deep).unwrap();
        let file = deep.join("leaf.txt");
        std::fs::write(&file, "x").unwrap();
        for dir in ["oauth", "oauth/proj", "oauth/proj/a", "oauth/proj/a/b"] {
            set_mode(&data_dir.join(dir), 0o755);
        }
        set_mode(&deep, 0o755);
        set_mode(&file, 0o664);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        assert_eq!(get_mode(&deep), 0o700);
        assert_eq!(get_mode(&file), 0o600);
        assert!(violations_of(data_dir).is_empty());
    }

    #[test]
    fn test_ensure_and_check_leave_container_and_vm_written_dirs_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        create_test_tree(data_dir, false);
        for dir in OUTSIDE_THE_SCOPE {
            std::fs::create_dir_all(data_dir.join(dir)).unwrap();
            let file = data_dir.join(dir).join("written-by-container.json");
            std::fs::write(&file, "x").unwrap();
            set_mode(&file, 0o644);
            set_mode(&data_dir.join(dir), 0o755);
        }
        let tool = data_dir.join("bin/tool");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        set_mode(&tool, 0o755);

        ensure_data_dir_permissions_in(data_dir).unwrap();

        for dir in OUTSIDE_THE_SCOPE {
            assert_eq!(get_mode(&data_dir.join(dir)), 0o755, "{dir}");
            assert_eq!(
                get_mode(&data_dir.join(dir).join("written-by-container.json")),
                0o644,
                "{dir}"
            );
        }
        assert_eq!(get_mode(&tool), 0o755);
        let violations = violations_of(data_dir);
        assert!(
            violations.is_empty(),
            "only the own roots are checked, got: {violations:?}"
        );
    }

    #[test]
    fn test_ensure_missing_data_dir_ok() {
        let tmp = tempfile::tempdir().unwrap();
        ensure_data_dir_permissions_in(&tmp.path().join("absent")).unwrap();
    }

    #[test]
    fn test_ensure_skips_symlinked_roots_and_does_not_descend_into_them() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&data_dir).unwrap();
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
        std::os::unix::fs::symlink(&outside, data_dir.join("tokens")).unwrap();
        std::os::unix::fs::symlink(&loose_file, data_dir.join("bundle-state.json")).unwrap();
        std::os::unix::fs::symlink(&loose_file, data_dir.join("secret-store.key")).unwrap();

        ensure_data_dir_permissions_in(&data_dir).unwrap();

        assert_eq!(get_mode(&outside), 0o755);
        assert_eq!(get_mode(&outside.join("sub")), 0o755);
        assert_eq!(get_mode(&outside_file), 0o644);
        assert_eq!(get_mode(&loose_file), 0o644);
        assert!(violations_of(&data_dir).is_empty());
    }

    #[test]
    fn test_check_reports_uid_mismatch() {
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
            "plugin-bridge",
            "plugin-bridge/proj",
            "plugin-bridge/proj/presale",
            "browser-bridge",
            "browser",
            "oauth",
            "oauth/proj",
            "claude-managed",
            "claude-managed/proj",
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
            "plugin-bridge/proj/presale/1234.lock",
            "browser-bridge/1234.lock",
            "browser/mcp.lock.json",
            "bundle-state.json",
            "secret-store.key",
            "mcp-os.lock.json",
            "oauth/proj/sharepoint.json",
            "oauth/proj/audit.log",
            "claude-managed/proj/managed-settings.json",
        ];
        for file in files {
            let path = data_dir.join(file);
            std::fs::write(&path, "test").unwrap();
            set_mode(&path, file_mode);
        }
    }
}
