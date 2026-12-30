use super::inputs::ComposeInputs;
use super::{browser, oauth_compat};
use speedwave_secret_store::SecretStore;
use std::path::{Path, PathBuf};

/// Creates the owner-only directory of the IDE bridge lock files of one project and returns it.
pub fn prepare_ide_lock_dir(data_dir: &Path, project: &str) -> anyhow::Result<PathBuf> {
    crate::validation::validate_project_name(project)?;
    ensure_owner_only(&ide_lock_root(data_dir))?;
    let dir = ide_lock_dir(data_dir, project);
    ensure_owner_only(&dir)?;
    Ok(dir)
}

pub(crate) fn ide_lock_dir(data_dir: &Path, project: &str) -> PathBuf {
    ide_lock_root(data_dir).join(project)
}

pub(super) fn proxy_usage_dir(data_dir: &Path, project: &str) -> PathBuf {
    data_dir.join("usage").join(project).join("proxy")
}

pub(super) fn install_keys(data_dir: &Path, project: &str) -> anyhow::Result<()> {
    SecretStore::open(data_dir)?.ensure_key()?;
    crate::pii_key::ensure_project_key_in(data_dir, project)?;
    Ok(())
}

pub(super) fn host(
    inputs: &ComposeInputs<'_>,
    runtime: Option<&crate::runtime::LockedRuntime>,
) -> anyhow::Result<()> {
    let request = inputs.request;
    let (data_dir, project) = (request.data_dir, request.project);

    std::fs::create_dir_all(crate::claude_home::claude_config_dir(data_dir, project).join("ide"))?;
    prepare_ide_lock_dir(data_dir, project)?;
    ensure_owner_only(&proxy_usage_dir(data_dir, project))?;
    speedwave_fs::ensure_owner_only_dir(&crate::audit::audit_dir_in(data_dir, project))?;

    crate::pii_policy::write_policy_config_in(data_dir, project, &inputs.policy_content)?;
    crate::access_policy::write_access_config_in(data_dir, project, &inputs.access_content)?;

    if request.resolved.telemetry.any_locked {
        crate::claude_managed::write_managed_settings(
            data_dir,
            project,
            &request.resolved.telemetry,
        )?;
    }
    oauth_compat::write_bearer_files(data_dir, project, &inputs.oauth_compat_ids)?;

    if let Some(rt) = runtime {
        let enabled_ids = request.integrations.enabled_plugin_service_ids();
        crate::plugin::ensure_plugin_images(rt, &enabled_ids)?;
    }
    Ok(())
}

pub(super) fn mount_sources_and_warnings(
    inputs: &ComposeInputs<'_>,
    yaml: &str,
) -> anyhow::Result<()> {
    let request = inputs.request;
    super::ensure_data_dir_mount_sources(request.data_dir, yaml)?;
    for warning in super::host_worker_warnings(request.data_dir, request.project, yaml) {
        log::warn!("{warning}");
    }
    if request.integrations.browser && inputs.browser_port.is_none() {
        log::warn!("{}", browser::unserved_warning(request.project));
    }
    Ok(())
}

pub(crate) fn ide_lock_root(data_dir: &Path) -> PathBuf {
    data_dir.join("ide-bridge")
}

fn ensure_owner_only(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    speedwave_fs::set_owner_only_dir(dir)
        .map_err(|e| anyhow::anyhow!("failed to set owner-only perms on {}: {e}", dir.display()))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;

    #[test]
    fn the_ide_lock_directory_of_a_project_is_created_and_returned() {
        let data_dir = tempfile::tempdir().unwrap();

        let dir = prepare_ide_lock_dir(data_dir.path(), "resql").unwrap();

        assert!(dir.is_dir());
        assert!(dir.starts_with(data_dir.path()));
        assert_eq!(dir, ide_lock_dir(data_dir.path(), "resql"));
    }

    #[test]
    fn preparing_the_ide_lock_directory_twice_keeps_its_files() {
        let data_dir = tempfile::tempdir().unwrap();
        let dir = prepare_ide_lock_dir(data_dir.path(), "resql").unwrap();
        std::fs::write(dir.join("4711.lock"), b"{}").unwrap();

        let again = prepare_ide_lock_dir(data_dir.path(), "resql").unwrap();

        assert_eq!(again, dir);
        assert!(dir.join("4711.lock").exists());
    }

    #[test]
    fn two_projects_get_separate_ide_lock_directories() {
        let data_dir = tempfile::tempdir().unwrap();

        let first = prepare_ide_lock_dir(data_dir.path(), "first").unwrap();
        let second = prepare_ide_lock_dir(data_dir.path(), "second").unwrap();

        assert_ne!(first, second);
        assert!(!first.starts_with(&second) && !second.starts_with(&first));
    }

    #[cfg(unix)]
    #[test]
    fn the_ide_lock_directory_and_its_parent_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let data_dir = tempfile::tempdir().unwrap();

        let dir = prepare_ide_lock_dir(data_dir.path(), "resql").unwrap();

        for path in [dir.as_path(), dir.parent().unwrap()] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", path.display());
        }
    }

    #[test]
    fn a_name_that_is_not_a_project_name_creates_no_directory() {
        let data_dir = tempfile::tempdir().unwrap();

        for name in ["../../code/repo", "a/b", "..", "", ".hidden/../x"] {
            assert!(
                prepare_ide_lock_dir(data_dir.path(), name).is_err(),
                "{name}"
            );
        }

        assert_eq!(std::fs::read_dir(data_dir.path()).unwrap().count(), 0);
    }
}
