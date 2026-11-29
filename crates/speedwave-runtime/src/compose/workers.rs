//! Host-side worker + built-in MCP worker wiring: per-worker Bearer auth tokens, the integrations
//! filter (drop disabled services + their hub env), and the URL to reach a host-side worker.

use super::secret_payload::WorkerCredentials;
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
use speedwave_secret_store::{ProjectSecrets, SecretStore};

const BEARER_PURPOSE: &str = "bearer";
pub(super) const DIGEST_PURPOSE: &str = "digest";

pub(crate) fn apply_credentials_digests_in(
    data_dir: &std::path::Path,
    yaml: &str,
    project_name: &str,
    plugin_manifests: &[plugin::PluginManifest],
) -> anyhow::Result<String> {
    let tokens_root = super::resolve_tokens_dir_in(data_dir, project_name);
    let store = SecretStore::open(data_dir)?;
    let secrets = store.read_project(project_name)?;
    let salt = store.derive_token(DIGEST_PURPOSE, project_name, "credentials")?;
    apply_credentials_digests(
        yaml,
        project_name,
        &tokens_root,
        &secrets,
        &salt,
        plugin_manifests,
    )
}

/// Testable core of [`apply_credentials_digests_in`] with explicit roots.
fn apply_credentials_digests(
    yaml: &str,
    project: &str,
    tokens_root: &std::path::Path,
    secrets: &ProjectSecrets,
    salt: &str,
    plugin_manifests: &[plugin::PluginManifest],
) -> anyhow::Result<String> {
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    let service_names: Vec<String> = doc
        .get("services")
        .and_then(|s| s.as_mapping())
        .map(|m| {
            m.keys()
                .filter_map(|k| k.as_str())
                .filter(|n| n.starts_with("mcp-") && *n != "mcp-hub")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    for name in service_names {
        let key = name.strip_prefix("mcp-").unwrap_or(&name);
        let credentials = worker_credentials(&name, plugin_manifests);
        match credentials_digest(&credentials, project, &tokens_root.join(key), secrets, salt) {
            Ok(Some(digest)) => {
                add_service_env_var(&mut doc, &name, "SPW_CREDENTIALS_DIGEST", &digest)?;
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("credentials_digest for '{name}' failed, skipping: {e}");
            }
        }
    }
    Ok(serde_yaml_ng::to_string(&doc)?)
}

fn worker_credentials(
    compose_name: &str,
    plugin_manifests: &[plugin::PluginManifest],
) -> WorkerCredentials {
    if let Some(svc) = consts::TOGGLEABLE_MCP_SERVICES
        .iter()
        .find(|svc| svc.compose_name == compose_name)
    {
        return WorkerCredentials::builtin(svc);
    }
    let key = compose_name.strip_prefix("mcp-").unwrap_or(compose_name);
    match plugin_manifests
        .iter()
        .find(|manifest| manifest.service_id.as_deref() == Some(key))
    {
        Some(manifest) => WorkerCredentials::plugin(key, manifest),
        None => WorkerCredentials::builtin_key(key),
    }
}

/// Machine-written files in a token dir that must NOT trigger recreate: `access_token` is rotated by
/// every OAuth refresh, the Slack features file is rewritten by Desktop at every sign-in.
/// Contract (ADR-060/071): add here any new machine-written file in the token mount.
const VOLATILE_CREDENTIAL_FILES: &[&str] = &[
    "access_token",
    crate::consts::SLACK_FEATURES_FILE,
    crate::consts::OAUTH_REFRESH_STATUS_FILE,
    crate::consts::OAUTH_SERVICE_NAME_FILE,
];

/// `writeRestrictedSecret` pattern: `<name>.tmp.<pid>.<rand>` — exclude mid-rename files.
pub(super) fn is_write_in_progress(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().contains(".tmp.")
}

fn credentials_digest(
    credentials: &WorkerCredentials,
    project: &str,
    token_dir: &std::path::Path,
    secrets: &ProjectSecrets,
    salt: &str,
) -> anyhow::Result<Option<String>> {
    use sha2::{Digest, Sha256};
    let Some(files) = credentials.files(project, token_dir, secrets)? else {
        return Ok(None);
    };
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update([0u8]);
    let mut found = false;
    for file in files
        .iter()
        .filter(|file| !VOLATILE_CREDENTIAL_FILES.contains(&file.name.as_str()))
    {
        hasher.update(file.name.as_bytes());
        hasher.update([0u8]);
        hasher.update(&file.content);
        found = true;
    }
    if !found {
        return Ok(None);
    }
    let mut hex = speedwave_crypto::hex_encode(&hasher.finalize());
    hex.truncate(16);
    Ok(Some(hex))
}

pub(crate) fn apply_worker_auth_tokens_in(
    data_dir: &std::path::Path,
    yaml: &str,
    project_name: &str,
    integrations: &ResolvedIntegrationsConfig,
    installed_plugins: &[plugin::PluginManifest],
) -> anyhow::Result<String> {
    let store = SecretStore::open(data_dir)?;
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
        let token = derived_worker_bearer(&store, project_name, worker.service_id)?;
        add_service_env_var(
            &mut doc,
            &worker.compose_name,
            &worker_bearer_env_name(worker.service_id),
            &token,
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

pub(super) fn derived_worker_bearer(
    store: &SecretStore,
    project: &str,
    token_key: &str,
) -> anyhow::Result<String> {
    Ok(store
        .derive_token(BEARER_PURPOSE, project, token_key)?
        .to_string())
}

/// SSOT for `apply_integrations_filter`'s `ENABLED_SERVICES`: enabled built-in MCP keys, `os` when
/// any OS sub-integration is on, and plugin service IDs backed by an MCP manifest (never a slug).
pub fn enabled_hub_service_ids(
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

/// Filters compose services by integrations: removes disabled MCP containers + their hub
/// WORKER_*_URL; injects ENABLED_SERVICES/DISABLED_OS_SERVICES (see [`enabled_hub_service_ids`]).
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

/// Removes an environment variable from an arbitrary service's `environment` sequence. No-op if
/// the service or its `environment` sequence is absent — same posture as [`inject_env_into`].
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

fn running_host_worker(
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

pub(crate) fn apply_worker_config(
    yaml: &str,
    label: &str,
    token_mount_path: &std::path::Path,
    lock_path: &std::path::Path,
    service: crate::host_mcp_process::lock::LockService,
    env_var: &str,
) -> anyhow::Result<String> {
    let Some((port, _)) = running_host_worker(label, token_mount_path, lock_path, service) else {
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

/// Read a worker's port from its `lock.json`. Test-only since the production
/// paths now read the full lock to also gate on PID liveness.
#[cfg(test)]
pub(crate) fn read_lock_port(
    lock_path: &std::path::Path,
    service: crate::host_mcp_process::lock::LockService,
) -> Option<u16> {
    crate::host_mcp_process::lock::read(lock_path, service).map(|lock| lock.port)
}

/// Container-facing URL of a host-side worker: under WSL2 mirrored mode the container
/// dials the guest relay port via `container_facing_port`, not the loopback bind (ADR-080).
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

/// Test-only alias — implementation is `worker_gateway_url`.
#[cfg(test)]
pub(crate) fn mcp_os_gateway_url(port: u16) -> String {
    worker_gateway_url(port)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test-only module: unwraps assert setup succeeded"
)]
mod credentials_digest_tests {
    use super::*;

    const PROJECT: &str = "p";
    const YAML: &str = "services:\n  mcp-hub:\n    image: hub\n  mcp-slack:\n    image: slack\n  mcp-github:\n    image: gh\n";
    const YAML2: &str = "services:\n  mcp-hub:\n    image: hub\n  mcp-sharepoint:\n    image: sp\n";
    const YAML_PLUGIN: &str =
        "services:\n  mcp-hub:\n    image: hub\n  mcp-example-plugin:\n    image: plugin\n";

    fn env_of(yaml: &str, svc: &str) -> Option<String> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let env = doc["services"][svc].get("environment")?;
        env.as_sequence()?
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| s.starts_with("SPW_CREDENTIALS_DIGEST="))
            .map(str::to_string)
    }

    fn put_secret(root: &std::path::Path, service: &str, field: &str, value: &str) {
        let name =
            speedwave_secret_store::SecretName::integration(PROJECT, service, field).unwrap();
        SecretStore::open(root)
            .unwrap()
            .write(&name, value)
            .unwrap();
    }

    fn put_file(root: &std::path::Path, service: &str, file: &str, value: &str) {
        let dir = root.join("tokens").join(service);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), value).unwrap();
    }

    fn digests_with(
        yaml: &str,
        root: &std::path::Path,
        manifests: &[plugin::PluginManifest],
    ) -> anyhow::Result<String> {
        let secrets = SecretStore::open(root)
            .unwrap()
            .read_project(PROJECT)
            .unwrap();
        let salt = SecretStore::open(root)
            .unwrap()
            .derive_token(DIGEST_PURPOSE, PROJECT, "credentials")
            .unwrap();
        apply_credentials_digests(
            yaml,
            PROJECT,
            &root.join("tokens"),
            &secrets,
            &salt,
            manifests,
        )
    }

    fn digests(yaml: &str, root: &std::path::Path) -> String {
        digests_with(yaml, root, &[]).unwrap()
    }

    fn example_plugin(secret_field: &str) -> plugin::PluginManifest {
        plugin::PluginManifest {
            name: "Example Plugin".to_string(),
            slug: "example-plugin".to_string(),
            service_id: Some("example-plugin".to_string()),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![plugin::AuthFieldDef {
                key: secret_field.to_string(),
                label: secret_field.to_string(),
                field_type: "password".to_string(),
                placeholder: String::new(),
                is_secret: true,
                required: true,
                description: None,
                validation: None,
                oauth_flow: false,
            }],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        }
    }

    #[test]
    fn injects_digest_only_into_workers_with_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        put_secret(tmp.path(), "github", "token", "ghp-secret");
        let out = digests(YAML, tmp.path());
        assert!(env_of(&out, "mcp-github").is_some(), "github has a secret");
        assert!(env_of(&out, "mcp-slack").is_none(), "slack has none");
        assert!(env_of(&out, "mcp-hub").is_none(), "hub must never get one");
    }

    #[test]
    fn the_digest_is_16_hex_characters_and_never_the_secret() {
        let tmp = tempfile::tempdir().unwrap();
        put_secret(tmp.path(), "github", "token", "ghp-secret");
        let out = digests(YAML, tmp.path());
        let env = env_of(&out, "mcp-github").unwrap();
        let digest = env.strip_prefix("SPW_CREDENTIALS_DIGEST=").unwrap();
        assert_eq!(digest.len(), 16);
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!out.contains("ghp-secret"));
    }

    #[test]
    fn the_digest_is_not_an_unsalted_hash_of_the_secret() {
        use sha2::{Digest, Sha256};
        let tmp = tempfile::tempdir().unwrap();
        put_secret(tmp.path(), "github", "token", "ghp-secret");
        let out = digests(YAML, tmp.path());
        let env = env_of(&out, "mcp-github").unwrap();
        let digest = env.strip_prefix("SPW_CREDENTIALS_DIGEST=").unwrap();

        let mut unsalted = Sha256::new();
        unsalted.update(b"token\0ghp-secret");
        let mut guess = speedwave_crypto::hex_encode(&unsalted.finalize());
        guess.truncate(16);
        assert_ne!(digest, guess);
    }

    #[test]
    fn the_same_value_gives_the_same_digest_and_another_install_gives_another() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        put_secret(first.path(), "github", "token", "same");
        let before = digests(YAML, first.path());
        put_secret(first.path(), "github", "token", "same");
        let after = digests(YAML, first.path());
        assert_eq!(env_of(&before, "mcp-github"), env_of(&after, "mcp-github"));

        put_secret(second.path(), "github", "token", "same");
        let other = digests(YAML, second.path());
        assert_ne!(env_of(&before, "mcp-github"), env_of(&other, "mcp-github"));
    }

    #[test]
    fn rotation_changes_digest_for_that_worker_only() {
        let tmp = tempfile::tempdir().unwrap();
        put_secret(tmp.path(), "github", "token", "old");
        put_file(tmp.path(), "slack", "team_id", "T1");
        let before = digests(YAML, tmp.path());
        put_secret(tmp.path(), "github", "token", "rotated");
        let after = digests(YAML, tmp.path());
        assert_ne!(
            env_of(&before, "mcp-github"),
            env_of(&after, "mcp-github"),
            "rotated token must change the digest (config-hash recreate)"
        );
        assert_eq!(
            env_of(&before, "mcp-slack"),
            env_of(&after, "mcp-slack"),
            "untouched worker keeps its digest"
        );
    }

    #[test]
    fn a_non_secret_credential_file_is_part_of_the_digest() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "sharepoint", "site_id", "site-a");
        let before = digests(YAML2, tmp.path());
        assert!(env_of(&before, "mcp-sharepoint").is_some());
        put_file(tmp.path(), "sharepoint", "site_id", "site-b");
        let after = digests(YAML2, tmp.path());
        assert_ne!(
            env_of(&before, "mcp-sharepoint"),
            env_of(&after, "mcp-sharepoint")
        );
    }

    #[test]
    fn volatile_oauth_artifacts_do_not_change_digest() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "sharepoint", "site_id", "site-a");
        put_secret(tmp.path(), "sharepoint", "access_token", "tok-A");
        let before = digests(YAML2, tmp.path());
        put_secret(tmp.path(), "sharepoint", "access_token", "tok-B");
        let after = digests(YAML2, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-sharepoint"),
            env_of(&after, "mcp-sharepoint"),
            "machine-managed access_token churn must not change the digest"
        );
        put_file(tmp.path(), "sharepoint", "site_id", "site-b");
        let rotated = digests(YAML2, tmp.path());
        assert_ne!(
            env_of(&after, "mcp-sharepoint"),
            env_of(&rotated, "mcp-sharepoint")
        );
    }

    #[test]
    fn the_host_only_refresh_token_does_not_change_digest() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "sharepoint", "site_id", "site-a");
        put_secret(tmp.path(), "sharepoint", "refresh_token", "r-1");
        let before = digests(YAML2, tmp.path());
        put_secret(tmp.path(), "sharepoint", "refresh_token", "r-2");
        let after = digests(YAML2, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-sharepoint"),
            env_of(&after, "mcp-sharepoint"),
            "the refresh token never reaches the worker, so its rotation must not recreate it"
        );
    }

    #[test]
    fn a_plaintext_secret_file_is_not_a_credential() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "github", "token", "plaintext-leftover");
        let out = digests(YAML, tmp.path());
        assert!(
            env_of(&out, "mcp-github").is_none(),
            "a secret field is read from the store only"
        );
    }

    #[test]
    fn an_unreadable_secret_skips_that_worker_only() {
        let tmp = tempfile::tempdir().unwrap();
        put_secret(tmp.path(), "github", "token", "ghp-secret");
        put_file(tmp.path(), "slack", "team_id", "T1");
        std::fs::write(tmp.path().join("secrets/p/github.token.enc"), "garbage\n").unwrap();

        let out = digests(YAML, tmp.path());

        assert!(env_of(&out, "mcp-github").is_none());
        assert!(env_of(&out, "mcp-slack").is_some());
    }

    #[test]
    fn a_plugin_secret_declared_by_its_manifest_is_part_of_the_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let manifests = [example_plugin("api_key")];
        put_secret(tmp.path(), "example-plugin", "api_key", "k-1");
        let before = digests_with(YAML_PLUGIN, tmp.path(), &manifests).unwrap();
        assert!(env_of(&before, "mcp-example-plugin").is_some());
        put_secret(tmp.path(), "example-plugin", "api_key", "k-2");
        let after = digests_with(YAML_PLUGIN, tmp.path(), &manifests).unwrap();
        assert_ne!(
            env_of(&before, "mcp-example-plugin"),
            env_of(&after, "mcp-example-plugin")
        );
    }

    #[test]
    fn a_plugin_secret_with_an_invalid_field_name_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let manifests = [example_plugin("Bad Field")];
        let out = digests_with(YAML_PLUGIN, tmp.path(), &manifests).unwrap();
        assert!(env_of(&out, "mcp-example-plugin").is_none());
    }

    #[test]
    #[cfg(unix)]
    #[expect(
        clippy::expect_used,
        reason = "test-only: expect asserts the render succeeded"
    )]
    fn transient_unreadable_dir_skips_worker_not_whole_render() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "slack", "team_id", "T1");
        put_secret(tmp.path(), "github", "token", "gh-token");
        let slack_dir = tmp.path().join("tokens").join("slack");
        std::fs::set_permissions(&slack_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = digests_with(YAML, tmp.path(), &[]);
        std::fs::set_permissions(&slack_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let out = result.expect("render must succeed despite one unreadable token dir");
        assert!(
            env_of(&out, "mcp-slack").is_none(),
            "unreadable slack dir must produce no digest (warn+skip, not fail)"
        );
        assert!(
            env_of(&out, "mcp-github").is_some(),
            "github with valid credentials must still get a digest"
        );
    }

    #[test]
    fn no_credentials_anywhere_yields_unchanged_services() {
        let tmp = tempfile::tempdir().unwrap();
        let out = digests(YAML, tmp.path());
        for svc in ["mcp-slack", "mcp-github", "mcp-hub"] {
            assert!(env_of(&out, svc).is_none());
        }
    }

    #[test]
    fn symlinked_token_file_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("tokens").join("slack")).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, "evil").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            &outside,
            tmp.path().join("tokens").join("slack").join("team_id"),
        )
        .unwrap();
        let out = digests(YAML, tmp.path());
        assert!(env_of(&out, "mcp-slack").is_none());
    }

    #[test]
    fn write_in_progress_tmp_file_does_not_change_digest() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "slack", "team_id", "T1");
        let slack_dir = tmp.path().join("tokens").join("slack");

        let before = digests(YAML, tmp.path());

        std::fs::write(slack_dir.join("team_id.tmp.1234.abcdef"), "ephemeral").unwrap();

        let during = digests(YAML, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-slack"),
            env_of(&during, "mcp-slack"),
            ".tmp. in-progress file must not change the digest"
        );

        std::fs::remove_file(slack_dir.join("team_id.tmp.1234.abcdef")).unwrap();
        put_secret(tmp.path(), "slack", "access_token", "tok-A");

        let after = digests(YAML, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-slack"),
            env_of(&after, "mcp-slack"),
            "access_token (volatile) must not change the digest either"
        );
    }

    #[test]
    fn slack_features_file_does_not_change_digest() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "slack", "team_id", "T1");
        let before = digests(YAML, tmp.path());
        assert!(env_of(&before, "mcp-slack").is_some());

        put_file(
            tmp.path(),
            "slack",
            crate::consts::SLACK_FEATURES_FILE,
            r#"{"enabled":["file_upload"]}"#,
        );

        let after = digests(YAML, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-slack"),
            env_of(&after, "mcp-slack"),
            "enabling a Slack feature must not recreate the worker"
        );
    }

    #[test]
    fn refresh_status_file_does_not_change_digest() {
        let tmp = tempfile::tempdir().unwrap();
        put_file(tmp.path(), "slack", "team_id", "T1");
        let before = digests(YAML, tmp.path());

        put_file(
            tmp.path(),
            "slack",
            crate::consts::OAUTH_REFRESH_STATUS_FILE,
            r#"{"state":"network_error","at":"2026-11-18T10:00:00Z"}"#,
        );

        let after = digests(YAML, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-slack"),
            env_of(&after, "mcp-slack"),
            "a refresh status write must not recreate the worker"
        );

        put_file(
            tmp.path(),
            "slack",
            crate::consts::OAUTH_SERVICE_NAME_FILE,
            "Slack",
        );
        let named = digests(YAML, tmp.path());
        assert_eq!(
            env_of(&before, "mcp-slack"),
            env_of(&named, "mcp-slack"),
            "a service name write must not recreate the worker"
        );
    }
}

#[cfg(test)]
mod worker_os_url_state_tests {
    use super::*;

    /// Minimal rendered-compose shape: the hub's `environment` sequence with `entries`.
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
