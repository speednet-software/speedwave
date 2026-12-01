use std::path::Path;

use speedwave_fs::tree::{check_tree, ensure_tree, TreePolicy, TreeViolation, ViolationKind};

use super::store::{KEY_FILE, SECRETS_DIR};

/// Outcome of [`ensure_store_permissions`], one display text per entry.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PermissionReport {
    /// Entries whose mode was changed.
    pub fixed: Vec<String>,
    /// Entries that are wrong and cannot be repaired by the owner.
    pub unfixable: Vec<String>,
}

/// One entry of the store that does not match the policy.
#[derive(Debug, PartialEq, Eq)]
pub struct PermissionViolation {
    /// Display text of the entry, for a user report only.
    pub location: String,
    /// Whether the entry is a directory.
    pub is_dir: bool,
    /// What differs from the policy.
    pub kind: ViolationKind,
}

/// Applies `policy` to the secrets of every project and to the install key under `data_dir`.
pub fn ensure_store_permissions(
    data_dir: &Path,
    policy: &TreePolicy,
) -> anyhow::Result<PermissionReport> {
    let secrets = ensure_tree(&data_dir.join(SECRETS_DIR), policy)?;
    let key = ensure_tree(&data_dir.join(KEY_FILE), policy)?;
    Ok(PermissionReport {
        fixed: display_all(secrets.fixed.iter().chain(&key.fixed)),
        unfixable: display_all(secrets.unfixable.iter().chain(&key.unfixable)),
    })
}

/// Lists what under `data_dir` differs from `policy` among the secrets of every project and the
/// install key.
pub fn check_store_permissions(data_dir: &Path, policy: &TreePolicy) -> Vec<PermissionViolation> {
    let mut violations = check_tree(&data_dir.join(SECRETS_DIR), policy);
    violations.extend(check_tree(&data_dir.join(KEY_FILE), policy));
    violations.into_iter().map(violation_of).collect()
}

fn violation_of(violation: TreeViolation) -> PermissionViolation {
    PermissionViolation {
        location: violation.path.display().to_string(),
        is_dir: violation.is_dir,
        kind: violation.kind,
    }
}

fn display_all<'a>(paths: impl Iterator<Item = &'a std::path::PathBuf>) -> Vec<String> {
    paths.map(|path| path.display().to_string()).collect()
}

#[cfg(all(test, unix))]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use crate::name::SecretName;
    use crate::store::SecretStore;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    use std::path::PathBuf;

    fn policy(root: &Path) -> TreePolicy {
        TreePolicy::owner_only(std::fs::metadata(root).unwrap().uid())
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn key_path(root: &Path) -> PathBuf {
        root.join("secret-store.key")
    }

    fn loosened_store(root: &Path) -> PathBuf {
        let store = SecretStore::open(root).unwrap();
        let secret = SecretName::integration("demo", "slack", "token").unwrap();
        store.write(&secret, "v").unwrap();
        store.with_lock(&secret, |_| ()).unwrap();
        let enc = root.join("secrets/demo").join(secret.file_name());
        set_mode(&root.join("secrets"), 0o755);
        set_mode(&root.join("secrets/demo"), 0o755);
        set_mode(&enc, 0o644);
        set_mode(&key_path(root), 0o644);
        enc
    }

    #[test]
    fn ensure_repairs_the_secrets_tree_and_the_key_file() {
        let tmp = tempfile::tempdir().unwrap();
        let enc = loosened_store(tmp.path());

        let report = ensure_store_permissions(tmp.path(), &policy(tmp.path())).unwrap();

        assert_eq!(mode_of(&tmp.path().join("secrets")), 0o700);
        assert_eq!(mode_of(&tmp.path().join("secrets/demo")), 0o700);
        assert_eq!(mode_of(&enc), 0o600);
        assert_eq!(mode_of(&key_path(tmp.path())), 0o600);
        assert!(report
            .fixed
            .contains(&key_path(tmp.path()).display().to_string()));
        assert!(report.unfixable.is_empty());
        assert!(check_store_permissions(tmp.path(), &policy(tmp.path())).is_empty());
    }

    #[test]
    fn check_reports_without_changing_anything() {
        let tmp = tempfile::tempdir().unwrap();
        loosened_store(tmp.path());

        let violations = check_store_permissions(tmp.path(), &policy(tmp.path()));

        let key = key_path(tmp.path()).display().to_string();
        assert!(violations.iter().any(|v| v.location == key
            && !v.is_dir
            && v.kind
                == ViolationKind::WrongMode {
                    actual: 0o644,
                    expected: 0o600
                }));
        assert!(violations.iter().any(|v| v.is_dir
            && v.kind
                == ViolationKind::WrongMode {
                    actual: 0o755,
                    expected: 0o700
                }));
        assert_eq!(mode_of(&key_path(tmp.path())), 0o644);
        assert_eq!(mode_of(&tmp.path().join("secrets")), 0o755);
    }

    #[test]
    fn check_reports_another_owner() {
        let tmp = tempfile::tempdir().unwrap();
        loosened_store(tmp.path());
        let uid = std::fs::metadata(tmp.path()).unwrap().uid();

        let violations = check_store_permissions(tmp.path(), &TreePolicy::owner_only(uid + 1));

        assert!(violations.iter().any(|v| v.kind
            == ViolationKind::WrongOwner {
                actual: uid,
                expected: uid + 1
            }));
    }

    #[test]
    fn an_unreadable_key_file_is_still_repaired_and_nothing_is_created() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(key_path(tmp.path()), "not a key").unwrap();
        set_mode(&key_path(tmp.path()), 0o644);

        ensure_store_permissions(tmp.path(), &policy(tmp.path())).unwrap();

        assert_eq!(mode_of(&key_path(tmp.path())), 0o600);
        assert!(!tmp.path().join("secrets").exists());
    }

    #[test]
    fn an_empty_data_dir_gives_empty_results_and_stays_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let policy = policy(tmp.path());

        assert_eq!(
            ensure_store_permissions(tmp.path(), &policy).unwrap(),
            PermissionReport::default()
        );
        assert!(check_store_permissions(tmp.path(), &policy).is_empty());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }
}
