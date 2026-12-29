use super::inputs::ComposeInputs;
use super::{browser, oauth_compat};
use speedwave_secret_store::SecretStore;
use std::path::{Path, PathBuf};

/// Directory of the IDE bridge lock files of one project.
pub fn ide_lock_dir(data_dir: &Path, project: &str) -> PathBuf {
    ide_lock_root(data_dir).join(project)
}

fn ide_lock_root(data_dir: &Path) -> PathBuf {
    data_dir.join("ide-bridge")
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
    ensure_owner_only(&ide_lock_root(data_dir))?;
    ensure_owner_only(&ide_lock_dir(data_dir, project))?;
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

fn ensure_owner_only(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    speedwave_fs::set_owner_only_dir(dir)
        .map_err(|e| anyhow::anyhow!("failed to set owner-only perms on {}: {e}", dir.display()))
}
