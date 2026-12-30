use super::secret_slots::{
    enabled_builtin_workers, enabled_plugin_workers, worker_auth_mount, WORKER_AUTH_FILE,
    WORKER_AUTH_TARGET,
};
use super::{
    add_service_env_var, add_service_volume, ensure_host_gateway_extra_host, inject_env_into,
    inject_worker_env,
};
use crate::config::ResolvedIntegrationsConfig;
use crate::consts;
use crate::plugin;
use speedwave_secret_store::SecretStore;
use std::collections::BTreeMap;

const BEARER_PURPOSE: &str = "bearer";
pub(super) const DIGEST_PURPOSE: &str = "digest";

pub(super) fn is_write_in_progress(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().contains(".tmp.")
}

pub(super) fn collect_plugin_bearers(
    store: &SecretStore,
    project: &str,
    integrations: &ResolvedIntegrationsConfig,
    installed_plugins: &[plugin::PluginManifest],
) -> anyhow::Result<BTreeMap<String, String>> {
    let mut bearers = BTreeMap::new();
    for worker in enabled_plugin_workers(integrations, installed_plugins) {
        if let Some(token) = existing_worker_bearer(store, project, worker.service_id)? {
            bearers.insert(worker.service_id.to_string(), token);
        }
    }
    Ok(bearers)
}

pub(super) fn apply_worker_auth_tokens(
    yaml: &str,
    project_name: &str,
    integrations: &ResolvedIntegrationsConfig,
    installed_plugins: &[plugin::PluginManifest],
    plugin_bearers: &BTreeMap<String, String>,
) -> anyhow::Result<String> {
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;

    for svc in enabled_builtin_workers(integrations) {
        add_service_env_var(
            &mut doc,
            svc.compose_name,
            &format!("{}_FILE", worker_bearer_env_name(svc.config_key)),
            &format!("{WORKER_AUTH_TARGET}/{WORKER_AUTH_FILE}"),
        )?;
        add_service_volume(
            &mut doc,
            svc.compose_name,
            &worker_auth_mount(svc.compose_name)?.entry(project_name),
        )?;
    }

    for worker in enabled_plugin_workers(integrations, installed_plugins) {
        let token = plugin_bearers.get(worker.service_id).ok_or_else(|| {
            anyhow::anyhow!("no bearer was collected for plugin '{}'", worker.service_id)
        })?;
        add_service_env_var(
            &mut doc,
            &worker.compose_name,
            &worker_bearer_env_name(worker.service_id),
            token,
        )?;
    }

    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(super) fn worker_bearer_env_name(token_key: &str) -> String {
    format!(
        "MCP_{}_AUTH_TOKEN",
        token_key.to_uppercase().replace('-', "_")
    )
}

pub(super) fn worker_bearer_file_name(token_key: &str) -> String {
    format!("{token_key}-auth-token")
}

fn existing_worker_bearer(
    store: &SecretStore,
    project: &str,
    token_key: &str,
) -> anyhow::Result<Option<String>> {
    Ok(store
        .derive_existing_token(BEARER_PURPOSE, project, token_key)?
        .map(|token| token.to_string()))
}

pub(super) fn derived_worker_bearer(
    store: &SecretStore,
    project: &str,
    token_key: &str,
) -> anyhow::Result<String> {
    Ok(store
        .derive_token(BEARER_PURPOSE, project, token_key)?
        .to_string())
}

pub(crate) fn enabled_hub_service_ids(
    integrations: &ResolvedIntegrationsConfig,
    plugin_manifests: &[plugin::PluginManifest],
) -> Vec<String> {
    let mut ids: Vec<String> = consts::TOGGLEABLE_MCP_SERVICES
        .iter()
        .filter(|svc| integrations.is_service_enabled(svc.config_key) == Some(true))
        .map(|svc| svc.config_key.to_string())
        .collect();
    if integrations.any_os_enabled() {
        ids.push("os".to_string());
    }
    let mcp_plugin_ids: std::collections::HashSet<&str> = plugin_manifests
        .iter()
        .filter_map(|m| m.service_id.as_deref())
        .collect();
    ids.extend(
        integrations
            .enabled_plugin_service_ids()
            .into_iter()
            .filter(|id| mcp_plugin_ids.contains(*id))
            .map(String::from),
    );
    ids
}

pub(crate) fn apply_integrations_filter(
    yaml: &str,
    integrations: &ResolvedIntegrationsConfig,
    network_name: &str,
    plugin_manifests: &[plugin::PluginManifest],
) -> anyhow::Result<String> {
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;

    let service_enabled = |key: &str| -> bool {
        integrations.is_service_enabled(key).unwrap_or_else(|| {
            log::warn!(
                "apply_integrations_filter: unknown service key '{}', treating as disabled",
                key
            );
            false
        })
    };

    for svc in consts::TOGGLEABLE_MCP_SERVICES {
        if service_enabled(svc.config_key) {
            continue;
        }
        if let Some(services) = doc.get_mut("services") {
            if let Some(services_map) = services.as_mapping_mut() {
                services_map.remove(serde_yaml_ng::Value::String(svc.compose_name.to_string()));
            }
        }
        remove_env_from(&mut doc, "mcp-hub", svc.worker_env);
        if svc.egress_less {
            let net = super::egress_less_network_name(network_name, svc.config_key);
            if let Some(map) = doc.get_mut("networks").and_then(|n| n.as_mapping_mut()) {
                map.remove(serde_yaml_ng::Value::String(net.clone()));
            }
            if let Some(nets) = doc
                .get_mut("services")
                .and_then(|s| s.get_mut("mcp-hub"))
                .and_then(|h| h.get_mut("networks"))
                .and_then(|n| n.as_sequence_mut())
            {
                nets.retain(|n| n.as_str() != Some(net.as_str()));
            }
        }
    }

    let enabled_csv = enabled_hub_service_ids(integrations, plugin_manifests).join(",");
    log::debug!("integrations filter: enabled_services={}", enabled_csv);
    inject_env_into(&mut doc, "mcp-hub", "ENABLED_SERVICES", &enabled_csv);
    inject_env_into(&mut doc, "claude", "ENABLED_SERVICES", &enabled_csv);

    let disabled_os: Vec<&str> = consts::TOGGLEABLE_OS_SERVICES
        .iter()
        .filter(|svc| {
            !integrations
                .is_os_service_enabled(svc.config_key)
                .unwrap_or(false)
        })
        .map(|svc| svc.config_key)
        .collect();
    if !disabled_os.is_empty() {
        let disabled_csv = disabled_os.join(",");
        log::debug!("integrations filter: disabled_os={}", disabled_csv);
        inject_env_into(&mut doc, "mcp-hub", "DISABLED_OS_SERVICES", &disabled_csv);
        inject_env_into(&mut doc, "claude", "DISABLED_OS_SERVICES", &disabled_csv);
    }

    let os_available_csv = consts::TOGGLEABLE_OS_SERVICES
        .iter()
        .map(|svc| svc.config_key)
        .collect::<Vec<_>>()
        .join(",");
    inject_env_into(&mut doc, "claude", "OS_AVAILABLE_SUBS", &os_available_csv);

    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(crate) fn remove_env_from(doc: &mut serde_yaml_ng::Value, service: &str, env_name: &str) {
    let Some(services) = doc.get_mut("services") else {
        return;
    };
    let Some(svc) = services.get_mut(service) else {
        return;
    };
    let Some(environment) = svc.get_mut("environment") else {
        return;
    };
    let Some(env_seq) = environment.as_sequence_mut() else {
        return;
    };
    env_seq.retain(|item| {
        item.as_str()
            .map(|s| s.split('=').next() != Some(env_name))
            .unwrap_or(true)
    });
}

pub(super) fn mcp_os_paths_in(
    data_dir: &std::path::Path,
) -> (std::path::PathBuf, std::path::PathBuf) {
    (
        data_dir.join(consts::MCP_OS_AUTH_TOKEN_FILE),
        data_dir.join(consts::MCP_OS_LOCK_FILE),
    )
}

pub(super) fn running_mcp_os_in(data_dir: &std::path::Path) -> Option<(u16, String)> {
    let (token_path, lock_path) = mcp_os_paths_in(data_dir);
    running_host_worker(
        "mcp-os",
        &token_path,
        &lock_path,
        crate::host_mcp_process::lock::LockService::McpOs,
    )
}

pub(super) fn running_host_worker(
    label: &str,
    token_mount_path: &std::path::Path,
    lock_path: &std::path::Path,
    service: crate::host_mcp_process::lock::LockService,
) -> Option<(u16, String)> {
    let port = match crate::host_mcp_process::lock::read(lock_path, service) {
        Some(l) if crate::host_mcp_process::probe::is_pid_alive(l.pid) => l.port,
        _ => return None,
    };
    let token = match std::fs::read_to_string(token_mount_path) {
        Ok(s) => s.trim().to_string(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::debug!("{label} token mount read failed ({e}); treating as not running");
            return None;
        }
    };
    (!token.is_empty()).then_some((port, token))
}

pub(super) fn wire_host_worker(
    yaml: &str,
    label: &str,
    port: Option<u16>,
    env_var: &str,
) -> anyhow::Result<String> {
    let Some(port) = port else {
        return Ok(yaml.to_string());
    };
    let url = worker_gateway_url(port);

    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    if doc.get("services").and_then(|s| s.get("mcp-hub")).is_none() {
        anyhow::bail!("compose has no 'mcp-hub' service to wire the {label} worker into");
    }
    ensure_host_gateway_extra_host(&mut doc, "mcp-hub")?;
    inject_worker_env(&mut doc, env_var, &url);
    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(crate) fn worker_gateway_url(port: u16) -> String {
    let port = super::container_facing_port(port);
    format!("http://{}:{port}", consts::HOST_GATEWAY_ALIAS)
}

/// Whether a rendered host-worker URL (`WORKER_OS_URL`, `proxy.json` `ner.url`) still targets
/// the live worker.
#[derive(Debug, PartialEq, Eq)]
pub enum RenderedUrlState {
    /// Nothing rendered and nothing to target.
    Absent,
    /// The rendered URL equals the container-facing URL of the live port.
    Current,
    /// The rendered URL targets another port, one side is missing, or the file cannot be parsed.
    Stale,
}

/// Exact match against the URL the renderer injects for `current_port`; a substring
/// probe (`:80` inside `:8080`) or an unparsable compose never counts as current.
pub fn worker_os_url_state(yaml: &str, current_port: u16) -> RenderedUrlState {
    let doc: serde_yaml_ng::Value = match serde_yaml_ng::from_str(yaml) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("compose is not parsable ({e}); treating WORKER_OS_URL as stale");
            return RenderedUrlState::Stale;
        }
    };
    let expected = worker_gateway_url(current_port);
    match service_env_value(&doc, "mcp-hub", "WORKER_OS_URL") {
        None => RenderedUrlState::Absent,
        Some(value) if value == expected => RenderedUrlState::Current,
        Some(_) => RenderedUrlState::Stale,
    }
}

pub(super) fn service_env_value(
    doc: &serde_yaml_ng::Value,
    service: &str,
    env_name: &str,
) -> Option<String> {
    doc.get("services")?
        .get(service)?
        .get("environment")?
        .as_sequence()?
        .iter()
        .filter_map(serde_yaml_ng::Value::as_str)
        .find_map(|entry| entry.strip_prefix(env_name)?.strip_prefix('='))
        .map(str::to_string)
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    pub(crate) fn read_lock_port(
        lock_path: &std::path::Path,
        service: crate::host_mcp_process::lock::LockService,
    ) -> Option<u16> {
        crate::host_mcp_process::lock::read(lock_path, service).map(|lock| lock.port)
    }

    pub(crate) fn mcp_os_gateway_url(port: u16) -> String {
        worker_gateway_url(port)
    }
}

#[cfg(test)]
mod worker_os_url_state_tests {
    use super::*;

    fn hub_compose(entries: &[&str]) -> String {
        let mut yaml = String::from("services:\n  mcp-hub:\n    image: hub\n    environment:\n");
        for entry in entries {
            yaml.push_str("      - ");
            yaml.push_str(entry);
            yaml.push('\n');
        }
        yaml
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn reports_current_when_hub_url_targets_the_port() {
        let _direct = crate::compose::pin_direct_addressing(crate::consts::LIMA_VZ_HOST_IP);
        let yaml = hub_compose(&[
            "PORT=4000",
            "WORKER_OS_URL=http://host.docker.internal:54321",
        ]);
        assert_eq!(worker_os_url_state(&yaml, 54321), RenderedUrlState::Current);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn reports_stale_when_hub_url_targets_another_port() {
        let _direct = crate::compose::pin_direct_addressing(crate::consts::LIMA_VZ_HOST_IP);
        let yaml = hub_compose(&["WORKER_OS_URL=http://host.docker.internal:54321"]);
        assert_eq!(worker_os_url_state(&yaml, 54322), RenderedUrlState::Stale);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn reports_stale_when_current_port_is_a_decimal_prefix_of_the_hub_port() {
        let _direct = crate::compose::pin_direct_addressing(crate::consts::LIMA_VZ_HOST_IP);
        let yaml = hub_compose(&["WORKER_OS_URL=http://host.docker.internal:8080"]);
        assert_eq!(worker_os_url_state(&yaml, 80), RenderedUrlState::Stale);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn reports_absent_when_hub_has_no_os_url() {
        let _direct = crate::compose::pin_direct_addressing(crate::consts::LIMA_VZ_HOST_IP);
        let yaml = hub_compose(&["PORT=4000"]);
        assert_eq!(worker_os_url_state(&yaml, 54321), RenderedUrlState::Absent);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn compares_against_the_relay_port_under_mirrored_addressing() {
        let _mirrored = crate::compose::pin_mirrored_addressing();
        let relayed = hub_compose(&["WORKER_OS_URL=http://host.docker.internal:43739"]);
        assert_eq!(
            worker_os_url_state(&relayed, 60123),
            RenderedUrlState::Current
        );
        let raw = hub_compose(&["WORKER_OS_URL=http://host.docker.internal:60123"]);
        assert_eq!(worker_os_url_state(&raw, 60123), RenderedUrlState::Stale);
    }

    #[test]
    fn treats_an_unparsable_compose_as_stale() {
        assert_eq!(
            worker_os_url_state("services: [", 54321),
            RenderedUrlState::Stale
        );
    }
}
