use super::{add_service_volume, inject_env_into};
use crate::config::ResolvedIntegrationsConfig;
use crate::consts;
use crate::engine_path::to_engine_path;
use crate::plugin::{self, PluginManifest};
use std::path::{Path, PathBuf};

pub(super) fn service_ids(
    integrations: &ResolvedIntegrationsConfig,
    manifests: &[PluginManifest],
) -> Vec<String> {
    manifests
        .iter()
        .filter(|m| m.oauth.is_some() && integrations.is_plugin_enabled(m.config_key()))
        .filter_map(|m| m.service_id.clone())
        .collect()
}

fn state_dir(data_dir: &Path, project: &str) -> PathBuf {
    data_dir.join(consts::OAUTH_SUBDIR).join(project)
}

fn bearer_file(data_dir: &Path, project: &str, service_id: &str) -> PathBuf {
    state_dir(data_dir, project).join(format!("bearer-{service_id}"))
}

pub(super) fn write_bearer_files(
    data_dir: &Path,
    project: &str,
    service_ids: &[String],
) -> anyhow::Result<()> {
    if service_ids.is_empty() {
        return Ok(());
    }
    speedwave_fs::ensure_owner_only_dir(&data_dir.join(consts::OAUTH_SUBDIR))?;
    speedwave_fs::ensure_owner_only_dir(&state_dir(data_dir, project))?;
    for service_id in service_ids {
        speedwave_fs::write_restricted_file(
            &bearer_file(data_dir, project, service_id),
            consts::OAUTH_COMPAT_BEARER,
        )?;
    }
    Ok(())
}

pub(super) fn apply(
    yaml: &str,
    data_dir: &Path,
    project: &str,
    service_ids: &[String],
) -> anyhow::Result<String> {
    if service_ids.is_empty() {
        return Ok(yaml.to_string());
    }
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    for service_id in service_ids {
        let compose_service = plugin::derive_compose_name(service_id);
        inject_env_into(
            &mut doc,
            &compose_service,
            "WORKER_OAUTH_URL",
            consts::OAUTH_COMPAT_URL,
        );
        let mount = format!(
            "{}:/secrets/oauth-auth-token-{service_id}:ro",
            to_engine_path(&bearer_file(data_dir, project, service_id))?
        );
        add_service_volume(&mut doc, &compose_service, &mount)?;
    }
    Ok(serde_yaml_ng::to_string(&doc)?)
}
