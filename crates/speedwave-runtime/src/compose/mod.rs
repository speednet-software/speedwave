use crate::config::{ResolvedClaudeConfig, ResolvedIntegrationsConfig};
use crate::consts;
use crate::defaults;
use crate::engine_path::{str_to_engine_path, to_engine_path};
use crate::plugin;
use crate::plugin_bridge;
use crate::{build, bundle};
use std::path::{Path, PathBuf};

mod addressing;
mod applied_llm;
mod browser;
mod fingerprint;
mod inputs;
mod llm;
mod networks;
mod oauth_compat;
mod pii_ner;
mod plugins;
mod prepare;
mod proxy;
mod quoting;
pub(crate) mod secret_payload;
pub(crate) mod secret_slots;
mod security_check;
mod session_env;
mod tokens;
mod workers;

pub use prepare::prepare_ide_lock_dir;
pub(crate) use prepare::{ide_lock_dir, ide_lock_root};
pub(crate) use proxy::enabled_git_forge_kinds_in;
#[cfg(test)]
pub(crate) use proxy::test_support as proxy_test_support;
pub use proxy::PROXY_BASE_URL;

pub(crate) use pii_ner::{live_service_in as live_pii_ner_service_in, rendered_ner_address_in};
pub use pii_ner::{
    ner_url_state, recorded_service_in as recorded_pii_ner_service_in, DEFAULT_NER_LABELS,
};

pub(crate) use addressing::host_gateway_ip;
pub use addressing::{
    container_facing_port, container_facing_port_for, host_addressing, host_bind_address,
    host_bind_port_for_container_facing, invalidate_host_addressing_cache, mirror_relay_port,
    HostAddressing, HostAddressingComputer, HOST_ONLY_BIND_IPV4_FALLBACK, HOST_ONLY_BIND_IPV6,
};
#[cfg(any(test, feature = "test-support"))]
pub use addressing::{pin_addressing_computer, pin_direct_addressing, pin_mirrored_addressing};
pub(crate) use applied_llm::{AppliedLlm, Container};
pub use browser::{browser_endpoint_bearer, browser_url_state};

pub(crate) use quoting::harden_env_scalar_quoting;
#[cfg(test)]
pub(crate) use session_env::test_support as session_env_test_support;
pub(crate) use session_env::{session_provider, SessionEnv, SessionProvider, SwitchRefusal};

pub use security_check::{SecurityCheck, SecurityExpectedPaths, SecurityRule, SecurityViolation};

pub(crate) use llm::{
    anthropic_login_unset_keys, canonicalize_local_base_url, default_base_url, login_env_argv,
    validate_base_url,
};
pub use llm::{ensure_provider_selected, read_local_llm_token_opt_in, strip_trailing_v1};

pub(crate) use networks::{
    compose_egress_less_networks_in, egress_less_network_name, egress_less_network_names,
    legacy_compose_network_name, project_network_candidates,
};
use plugins::apply_plugins_from_verified;
pub(crate) use plugins::ApplyPluginsCtx;

pub(crate) use tokens::resolve_tokens_dir_in;
pub(crate) use tokens::LLM_TOKEN_SERVICE;

pub(crate) use fingerprint::{is_claude_provider_input, is_host_address_input, Fingerprints};
pub(crate) use workers::apply_integrations_filter;
pub use workers::{worker_os_url_state, RenderedUrlState};

const COMPOSE_TEMPLATE: &str = include_str!("../../../../containers/compose.template.yml");

const IMAGE_PLACEHOLDERS: &[(&str, &str)] = &[
    ("${IMAGE_CLAUDE}", build::IMAGE_CLAUDE),
    ("${IMAGE_PROXY}", build::IMAGE_PROXY),
    ("${IMAGE_MCP_HUB}", build::IMAGE_MCP_HUB),
    ("${IMAGE_MCP_SLACK}", build::IMAGE_MCP_SLACK),
    ("${IMAGE_MCP_SHAREPOINT}", build::IMAGE_MCP_SHAREPOINT),
    ("${IMAGE_MCP_REDMINE}", build::IMAGE_MCP_REDMINE),
    ("${IMAGE_MCP_GITLAB}", build::IMAGE_MCP_GITLAB),
    ("${IMAGE_MCP_GITHUB}", build::IMAGE_MCP_GITHUB),
    ("${IMAGE_MCP_ATLASSIAN}", build::IMAGE_MCP_ATLASSIAN),
    ("${IMAGE_MCP_OFFICE}", build::IMAGE_MCP_OFFICE),
    ("${IMAGE_MCP_PLAYWRIGHT}", build::IMAGE_MCP_PLAYWRIGHT),
    ("${IMAGE_MCP_CONTEXT7}", build::IMAGE_MCP_CONTEXT7),
];

/// One live host-side bridge compose advertises to a worker. The plugin manifest's
/// `host_bridge` drives `slug` + env-var names; Desktop supplies `port`/`auth_token`.
#[derive(Clone)]
pub struct HostBridgeRegistration {
    /// Plugin slug — matched against `PluginManifest.slug` in
    /// `apply_plugins_from_verified` to pick the worker receiving the env vars.
    pub plugin_slug: String,
    /// TCP port the bridge listens on (loopback only).
    pub port: u16,
    /// UUID v4 minted by the bridge at startup.
    pub auth_token: String,
    /// Env var name for the bridge URL injected into the worker.
    pub url_env: String,
    /// Env var name for the auth token injected into the worker.
    pub token_env: String,
}

impl std::fmt::Debug for HostBridgeRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBridgeRegistration")
            .field("plugin_slug", &self.plugin_slug)
            .field("port", &self.port)
            .field("auth_token", &"***REDACTED***")
            .field("url_env", &self.url_env)
            .field("token_env", &self.token_env)
            .finish()
    }
}

/// Snapshot of host-side bridges to advertise to container workers. Desktop fills
/// it from live bridges; off-Desktop uses [`host_bridges_from_disk`]. Empty = `BRIDGE_NOT_CONFIGURED`.
#[derive(Clone, Debug, Default)]
pub struct HostBridgesInfo {
    /// All currently active host-side bridge registrations.
    pub bridges: Vec<HostBridgeRegistration>,
}

/// Bridge registrations of `project` read from live locks.
pub fn host_bridges_from_disk(project: &str) -> HostBridgesInfo {
    host_bridges_from_disk_in(consts::data_dir(), project)
}

fn host_bridges_from_disk_in(data_dir: &Path, project: &str) -> HostBridgesInfo {
    let plugins = match plugin::list_verified_from_dir(&plugin::plugins_base_dir_in(data_dir)) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("cannot list verified plugins for host bridges: {e}");
            return HostBridgesInfo::default();
        }
    };
    collect_host_bridges(plugins.iter().map(|p| {
        let m = p.manifest();
        (m, plugin_bridge::live_bridge(data_dir, project, &m.slug))
    }))
}

fn collect_host_bridges<'a>(
    entries: impl IntoIterator<
        Item = (
            &'a plugin::PluginManifest,
            Option<plugin_bridge::LiveBridge>,
        ),
    >,
) -> HostBridgesInfo {
    let mut bridges: Vec<HostBridgeRegistration> = entries
        .into_iter()
        .filter_map(|(manifest, lock)| build_host_bridge_registration(manifest, lock))
        .collect();
    bridges.sort_by(|a, b| a.plugin_slug.cmp(&b.plugin_slug));
    HostBridgesInfo { bridges }
}

fn build_host_bridge_registration(
    manifest: &plugin::PluginManifest,
    lock: Option<plugin_bridge::LiveBridge>,
) -> Option<HostBridgeRegistration> {
    let bridge = manifest.host_bridge.as_ref()?;
    let lock = lock?;
    Some(HostBridgeRegistration {
        plugin_slug: manifest.slug.clone(),
        port: lock.port,
        auth_token: lock.auth_token,
        url_env: bridge.url_env.clone(),
        token_env: bridge.token_env.clone(),
    })
}

/// Renders a compose.yml for a given project by substituting template variables.
pub fn render_compose(
    project_name: &str,
    project_dir: &str,
    resolved_config: &ResolvedClaudeConfig,
    integrations: &ResolvedIntegrationsConfig,
    runtime: Option<&crate::runtime::LockedRuntime>,
    bridges: &HostBridgesInfo,
) -> anyhow::Result<String> {
    let bundle_manifest = bundle::load_current_bundle_manifest()?;
    render_compose_in(
        consts::data_dir(),
        project_name,
        project_dir,
        resolved_config,
        integrations,
        runtime,
        RenderInputs {
            bridges,
            bundle_manifest: &bundle_manifest,
        },
    )
}

pub(crate) struct RenderInputs<'a> {
    pub(crate) bridges: &'a HostBridgesInfo,
    pub(crate) bundle_manifest: &'a bundle::BundleManifest,
}

pub(crate) fn render_compose_in(
    data_dir: &Path,
    project_name: &str,
    project_dir: &str,
    resolved_config: &ResolvedClaudeConfig,
    integrations: &ResolvedIntegrationsConfig,
    runtime: Option<&crate::runtime::LockedRuntime>,
    inputs: RenderInputs<'_>,
) -> anyhow::Result<String> {
    render_in(
        data_dir,
        project_name,
        project_dir,
        resolved_config,
        integrations,
        runtime,
        inputs,
    )
    .map(|rendered| rendered.yaml)
}

pub(crate) struct Rendered {
    pub(crate) yaml: String,
    pub(crate) fingerprints: fingerprint::Fingerprints,
    pub(crate) llm: AppliedLlm,
}

pub(crate) fn render_in(
    data_dir: &Path,
    project_name: &str,
    project_dir: &str,
    resolved_config: &ResolvedClaudeConfig,
    integrations: &ResolvedIntegrationsConfig,
    runtime: Option<&crate::runtime::LockedRuntime>,
    inputs: RenderInputs<'_>,
) -> anyhow::Result<Rendered> {
    let RenderInputs {
        bridges,
        bundle_manifest,
    } = inputs;
    crate::validation::validate_project_name(project_name)?;
    #[cfg(target_os = "windows")]
    invalidate_host_addressing_cache();
    prepare::install_keys(data_dir, project_name)?;
    let collected = inputs::collect(inputs::Request {
        data_dir,
        project: project_name,
        project_dir,
        resolved: resolved_config,
        integrations,
        bridges,
        bundle: bundle_manifest,
    })?;
    prepare::host(&collected, runtime)?;
    let facts = inputs::HostFacts {
        gateway: host_gateway_ip()?,
        timezone: crate::tz::detect_host_timezone(),
    };
    let yaml = render_text(&collected, &facts)?;
    prepare::mount_sources_and_warnings(&collected, &yaml)?;
    let store = speedwave_secret_store::SecretStore::open(data_dir)?;
    let salt = inputs::salt(&store, project_name)?;
    Ok(Rendered {
        yaml,
        fingerprints: fingerprint::fingerprints(&collected.values, &salt),
        llm: AppliedLlm::rendered(&resolved_config.llm, collected.proxy.config.routes),
    })
}

pub(crate) fn input_fingerprints(
    data_dir: &Path,
    project_name: &str,
    project_dir: &str,
    resolved_config: &ResolvedClaudeConfig,
    integrations: &ResolvedIntegrationsConfig,
    inputs: RenderInputs<'_>,
) -> anyhow::Result<fingerprint::Fingerprints> {
    let collected = inputs::collect(inputs::Request {
        data_dir,
        project: project_name,
        project_dir,
        resolved: resolved_config,
        integrations,
        bridges: inputs.bridges,
        bundle: inputs.bundle_manifest,
    })?;
    let store = speedwave_secret_store::SecretStore::open(data_dir)?;
    let salt = inputs::salt(&store, project_name)?;
    Ok(fingerprint::fingerprints(&collected.values, &salt))
}

fn render_text(
    collected: &inputs::ComposeInputs<'_>,
    facts: &inputs::HostFacts,
) -> anyhow::Result<String> {
    let inputs::Request {
        data_dir,
        project: project_name,
        project_dir,
        resolved: resolved_config,
        integrations,
        bridges,
        ..
    } = collected.request;
    let claude_home = crate::claude_home::claude_home_dir(data_dir, project_name);
    let resources_dir = data_dir.join("claude-resources");
    let network_name = networks::project_network_name(project_name);

    let port_hub = consts::PORT_BASE;
    let port_worker = consts::PORT_WORKER;

    let mut yaml = COMPOSE_TEMPLATE.to_string();
    yaml = yaml.replace("${COMPOSE_PREFIX}", consts::compose_prefix());
    yaml = yaml.replace("${PROJECT_NAME}", project_name);
    yaml = yaml.replace("${PROJECT_DIR}", &str_to_engine_path(project_dir)?);
    yaml = yaml.replace("${CLAUDE_HOME}", &to_engine_path(&claude_home)?);
    yaml = yaml.replace("${RESOURCES_DIR}", &to_engine_path(&resources_dir)?);
    yaml = yaml.replace(
        "${SECRETS_VM_DIR}",
        &secret_slots::project_secrets_root(project_name),
    );
    yaml = yaml.replace("${NETWORK_NAME}", &network_name);
    yaml = yaml.replace("${CLAUDE_VERSION}", crate::harness::claude_code_version());
    yaml = yaml.replace(
        "${HARNESS_PREPARE}",
        &crate::harness::claude_code().manifest().container.prepare,
    );
    yaml = yaml.replace(
        "${HARNESS_SETUP}",
        &crate::harness::claude_code().manifest().container.setup,
    );
    yaml = yaml.replace("${BUNDLED_PLUGINS}", &defaults::BUNDLED_PLUGINS.join(","));
    yaml = yaml.replace(
        "${BUNDLED_PLUGIN_MARKETPLACE}",
        defaults::BUNDLED_PLUGIN_MARKETPLACE,
    );
    yaml = yaml.replace("${PORT_HUB}", &port_hub.to_string());
    yaml = yaml.replace("${PORT_WORKER}", &port_worker.to_string());
    for (placeholder, tag) in &collected.image_tags {
        yaml = yaml.replace(placeholder, tag);
    }

    yaml = yaml.replace(
        "${IDE_LOCK_DIR}",
        &to_engine_path(&ide_lock_dir(data_dir, project_name))?,
    );
    yaml = yaml.replace(
        "${PROXY_USAGE_DIR}",
        &to_engine_path(&prepare::proxy_usage_dir(data_dir, project_name))?,
    );
    yaml = yaml.replace("${PROXY_CONFIG_DIGEST}", &collected.proxy_digest);
    yaml = yaml.replace("${POLICY_CONFIG_DIGEST}", &collected.policy_digest);
    yaml = yaml.replace(
        "${AUDIT_DIR}",
        &to_engine_path(&crate::audit::audit_dir_in(data_dir, project_name))?,
    );

    yaml = yaml.replace("${HOST_GATEWAY}", &facts.gateway);
    yaml = yaml.replace("${IDE_HOST_OVERRIDE}", ide_host_override());
    yaml = yaml.replace("${CONTAINER_USER}", container_user());

    yaml = apply_container_resources(&yaml, &collected.claude_resources);

    yaml = inject_claude_env(&yaml, &user_env_keys_only(&resolved_config.env))?;

    if resolved_config.telemetry.any_locked {
        let src = crate::claude_managed::managed_settings_path(data_dir, project_name);
        let mount = format!(
            "{}:/etc/claude-code/{}:ro",
            to_engine_path(&src)?,
            crate::consts::MANAGED_SETTINGS_FILE
        );
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml)?;
        add_claude_volume(&mut doc, &mount)?;
        yaml = serde_yaml_ng::to_string(&doc)?;
    }

    yaml = inject_claude_env(&yaml, &collected.llm_env)?;

    yaml = apply_git_transport_in(&yaml, project_name, &collected.proxy.git_forges)?;
    yaml = pii_ner::apply_ner_url_env(&yaml, collected.proxy.config.ner_url.as_deref())?;

    yaml = apply_plugins_from_verified(
        &yaml,
        &ApplyPluginsCtx {
            project_name,
            project_dir,
            integrations,
            network_name: &network_name,
            bridges,
        },
        &collected.verified_plugins,
    )?;

    yaml = inject_host_timezone(&yaml, &facts.timezone)?;

    yaml = apply_auth_config(&yaml, collected.anthropic_key_present)?;

    yaml = workers::wire_host_worker(&yaml, "mcp-os", collected.mcp_os_port, "WORKER_OS_URL")?;

    yaml = oauth_compat::apply(&yaml, data_dir, project_name, &collected.oauth_compat_ids)?;

    yaml = workers::apply_worker_auth_tokens(
        &yaml,
        project_name,
        integrations,
        &collected.plugin_manifests,
        &collected.plugin_bearers,
    )?;

    yaml = apply_integrations_filter(
        &yaml,
        integrations,
        &network_name,
        &collected.plugin_manifests,
    )?;

    yaml = browser::apply_browser_wiring(&yaml, collected.browser_port)?;

    yaml = workers::apply_credentials_digests(&yaml, &collected.credentials_digests)?;

    harden_env_scalar_quoting(&yaml)
}

fn host_worker_warnings(data_dir: &Path, project: &str, yaml: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !yaml.contains("WORKER_OS_URL") && data_dir.join(consts::MCP_OS_AUTH_TOKEN_FILE).exists() {
        out.push(format!(
            "mcp-os is not running — OS integrations (mail/calendar) are unavailable \
             for '{project}' until Speedwave Desktop is started"
        ));
    }
    out
}

fn ensure_data_dir_mount_sources(data_dir: &Path, yaml: &str) -> anyhow::Result<()> {
    let engine_prefix = to_engine_path(data_dir)?;
    for line in yaml.lines() {
        let Some(entry) = line.trim_start().strip_prefix("- ") else {
            continue;
        };
        if !entry.starts_with(&engine_prefix) {
            continue;
        }
        let src = entry.split_once(':').map_or(entry, |(s, _)| s);
        let rel = src[engine_prefix.len()..].trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }
        create_missing_levels_owner_only(data_dir, rel)?;
    }
    Ok(())
}

fn create_missing_levels_owner_only(data_dir: &Path, rel: &str) -> anyhow::Result<()> {
    let mut level = data_dir.to_path_buf();
    for seg in rel.split('/') {
        level.push(seg);
        if !level.exists() {
            speedwave_fs::ensure_owner_only_dir(&level)?;
        }
    }
    Ok(())
}

fn format_mib(mib: u32) -> String {
    format!("{mib}m")
}

fn format_cpus(cpus: f32) -> String {
    format!("{cpus:.1}")
}

fn apply_container_resources(yaml: &str, claude: &crate::resources::ContainerResources) -> String {
    use crate::resources::{ContainerResources, HUB_RESOURCES, PROXY_RESOURCES};

    fn apply(out: &mut String, prefix: &str, r: &ContainerResources) {
        *out = out.replace(&format!("${{{prefix}_MEM}}"), &format_mib(r.mem_mib));
        *out = out.replace(&format!("${{{prefix}_CPUS}}"), &format_cpus(r.cpus));
        *out = out.replace(&format!("${{{prefix}_TMPFS}}"), &format_mib(r.tmpfs_mib));
        if let Some(shm) = r.shm_mib {
            *out = out.replace(&format!("${{{prefix}_SHM}}"), &format_mib(shm));
        }
    }

    let mut out = yaml.to_string();

    out = out.replace("${CLAUDE_MEMORY}", &format_mib(claude.mem_mib));
    apply(&mut out, "CLAUDE", claude);
    apply(&mut out, "MCP_HUB", &HUB_RESOURCES);
    apply(&mut out, "PROXY", &PROXY_RESOURCES);

    for svc in crate::consts::TOGGLEABLE_MCP_SERVICES {
        let prefix = svc.compose_name.to_ascii_uppercase().replace('-', "_");
        apply(&mut out, &prefix, &svc.resources);
    }

    out
}

pub(crate) fn compose_output_path(project: &str) -> anyhow::Result<PathBuf> {
    compose_output_path_in(consts::data_dir(), project)
}

/// Resolves the compose output path under an explicit data directory — the
/// env-free core used by `save_compose_in` and by tests.
pub fn compose_output_path_in(
    data_dir: &std::path::Path,
    project: &str,
) -> anyhow::Result<PathBuf> {
    crate::validation::validate_project_name(project)?;
    Ok(data_dir.join("compose").join(project).join("compose.yml"))
}

/// `key` of `service`'s environment in the project's last rendered compose, if it is there.
pub(crate) fn rendered_service_env_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    key: &str,
) -> Option<String> {
    let path = compose_output_path_in(data_dir, project).ok()?;
    let yaml = std::fs::read_to_string(path).ok()?;
    rendered_env_value(&yaml, service, key)
}

fn rendered_env_value(yaml: &str, service: &str, key: &str) -> Option<String> {
    let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).ok()?;
    match doc.get("services")?.get(service)?.get("environment")? {
        serde_yaml_ng::Value::Sequence(entries) => entries.iter().find_map(|entry| {
            let (name, value) = entry.as_str()?.split_once('=')?;
            (name == key).then(|| value.to_string())
        }),
        serde_yaml_ng::Value::Mapping(entries) => entries.get(key)?.as_str().map(str::to_string),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    static FORCE_DISK_GARBAGE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn read_back_compose(path: &std::path::Path) -> std::io::Result<String> {
    if let Some(forced) = FORCE_DISK_GARBAGE.with(|c| c.borrow_mut().take()) {
        return Ok(forced);
    }
    std::fs::read_to_string(path)
}

#[cfg(not(test))]
fn read_back_compose(path: &std::path::Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

/// Atomic 0o600 write (YAML may carry `ANTHROPIC_AUTH_TOKEN`, ADR-040) under an explicit `data_dir`.
/// Validates network refs in-memory + post-read-back (catches macOS virtiofs lag; no-op on ext4/NTFS).
pub fn save_compose_in(data_dir: &Path, project: &str, yaml: &str) -> anyhow::Result<()> {
    validate_compose_network_refs(yaml)
        .map_err(|e| anyhow::anyhow!("save_compose: in-memory YAML failed validation: {e}"))?;

    use anyhow::Context;
    let path = compose_output_path_in(data_dir, project)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating compose dir {}", parent.display()))?;
    }
    speedwave_fs::write_restricted_file_atomic(&path, yaml)
        .with_context(|| format!("writing {}", path.display()))?;

    let on_disk = read_back_compose(&path).map_err(|e| {
        anyhow::anyhow!(
            "save_compose: post-write read-back failed for '{}': {e}",
            path.display()
        )
    })?;
    validate_compose_network_refs(&on_disk).map_err(|e| {
        anyhow::anyhow!(
            "save_compose: disk content failed validation (host write succeeded but \
             read-back differs from in-memory):\n  on-disk error: {e}\n  in-memory \
             length: {} bytes\n  on-disk length: {} bytes",
            yaml.len(),
            on_disk.len()
        )
    })?;
    Ok(())
}

pub(crate) const UNDEFINED_NETWORK_ERROR_FRAGMENT: &str = "undefined network";

pub(crate) const INVALID_COMPOSE_PROJECT_ERROR_FRAGMENT: &str = "invalid compose project";

pub(crate) const COMPOSE_SCHEMA_VALIDATION_ERROR_FRAGMENTS: &[&str] = &[
    "driver must be a string",
    "cpus must be a number or string",
    "memory must be a string",
    "yaml:",
];

pub(crate) const COMPOSE_FILE_ENOENT_ERROR_FRAGMENT: &str =
    "compose.yml: no such file or directory";

fn validate_compose_network_refs(yaml: &str) -> anyhow::Result<()> {
    let doc: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| anyhow::anyhow!("YAML parse failed: {e}"))?;

    let mut declared: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(map) = doc.get("networks").and_then(|n| n.as_mapping()) {
        for key in map.keys() {
            if let Some(name) = key.as_str() {
                declared.insert(name.to_string());
            }
        }
    }

    let mut declared_sorted: Vec<&str> = declared.iter().map(String::as_str).collect();
    declared_sorted.sort();

    let services = match doc.get("services").and_then(|s| s.as_mapping()) {
        Some(s) => s,
        None => return Ok(()),
    };

    for (svc_key, svc_val) in services {
        let svc_name = svc_key.as_str().unwrap_or("<non-string-key>");
        let Some(networks) = svc_val.get("networks") else {
            continue;
        };
        if networks.is_null() {
            continue;
        }
        let refs: Vec<String> = if let Some(seq) = networks.as_sequence() {
            seq.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        } else if let Some(m) = networks.as_mapping() {
            m.keys()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect()
        } else {
            anyhow::bail!(
                "service '{svc_name}': networks field is neither a sequence nor a mapping \
                 (got {:?}) — render bug",
                networks
            );
        };
        for r in refs {
            if !declared.contains(&r) {
                anyhow::bail!(
                    "service '{svc_name}' references {UNDEFINED_NETWORK_ERROR_FRAGMENT} '{r}'; \
                     declared networks: [{}]",
                    declared_sorted.join(", ")
                );
            }
        }
    }
    Ok(())
}

fn user_env_keys_only(
    env: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    env.iter()
        .filter(|(key, _)| {
            let allowed = crate::consts::is_user_env_key(key);
            if !allowed {
                let shown = if crate::consts::is_env_key_name(key) {
                    key.to_string()
                } else {
                    format!("of {} bytes", key.len())
                };
                log::warn!(
                    "ignoring claude.env key {shown}: it is not a plain variable name, or Speedwave sets it for the container"
                );
            }
            allowed
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

pub(crate) fn inject_claude_env(
    yaml: &str,
    env: &std::collections::HashMap<String, String>,
) -> anyhow::Result<String> {
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)
        .map_err(|e| anyhow::anyhow!("inject_claude_env: failed to parse compose YAML: {e}"))?;

    if let Some(services) = doc.get_mut("services") {
        if let Some(claude) = services.get_mut("claude") {
            if let Some(environment) = claude.get_mut("environment") {
                if let Some(env_seq) = environment.as_sequence_mut() {
                    for (key, value) in env {
                        let new_entry = format!("{}={}", key, value);
                        let existing = env_seq.iter().position(|v| {
                            v.as_str()
                                .is_some_and(|s| s.split('=').next() == Some(key.as_str()))
                        });
                        match existing {
                            Some(idx) => {
                                env_seq[idx] = serde_yaml_ng::Value::String(new_entry);
                            }
                            None => {
                                env_seq.push(serde_yaml_ng::Value::String(new_entry));
                            }
                        }
                    }
                } else {
                    log::warn!(
                        "claude service 'environment' field is not a sequence \
                         (got {:?}) — env vars not injected",
                        environment
                    );
                }
            }
        }
    }

    serde_yaml_ng::to_string(&doc)
        .map_err(|e| anyhow::anyhow!("inject_claude_env: failed to serialize compose YAML: {e}"))
}

fn inject_host_timezone(yaml: &str, tz: &str) -> anyhow::Result<String> {
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)
        .map_err(|e| anyhow::anyhow!("inject_host_timezone: failed to parse compose YAML: {e}"))?;

    if let Some(services) = doc.get_mut("services").and_then(|s| s.as_mapping_mut()) {
        for (_, service) in services.iter_mut() {
            let Some(service_map) = service.as_mapping_mut() else {
                continue;
            };
            let env_key = serde_yaml_ng::Value::String("environment".to_string());
            let env_seq = match service_map.get_mut(&env_key) {
                Some(existing) => match existing.as_sequence_mut() {
                    Some(seq) => seq,
                    None => {
                        log::warn!(
                            "service 'environment' is not a sequence \
                             (got {:?}) — TZ not injected",
                            existing
                        );
                        continue;
                    }
                },
                None => {
                    service_map.insert(env_key.clone(), serde_yaml_ng::Value::Sequence(vec![]));
                    let Some(inserted) = service_map
                        .get_mut(&env_key)
                        .and_then(|v| v.as_sequence_mut())
                    else {
                        continue;
                    };
                    inserted
                }
            };

            let already_set = env_seq.iter().any(|v| {
                v.as_str()
                    .is_some_and(|s| s.split('=').next() == Some("TZ"))
            });
            if !already_set {
                env_seq.push(serde_yaml_ng::Value::String(format!("TZ={}", tz)));
            }
        }
    }

    serde_yaml_ng::to_string(&doc)
        .map_err(|e| anyhow::anyhow!("inject_host_timezone: failed to serialize compose YAML: {e}"))
}

fn apply_auth_config(yaml: &str, api_key_present: bool) -> anyhow::Result<String> {
    if !api_key_present {
        return Ok(yaml.to_string());
    }
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    workers::remove_env_from(&mut doc, "claude", llm::ATTRIBUTION_HEADER_ENV);
    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(crate) fn add_service_env_var(
    doc: &mut serde_yaml_ng::Value,
    service_name: &str,
    key: &str,
    value: &str,
) -> anyhow::Result<()> {
    let service = doc
        .get_mut("services")
        .and_then(|s| s.get_mut(service_name))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "service '{}' not found in compose YAML — cannot inject env var '{}'",
                service_name,
                key
            )
        })?;
    let env = service
        .get_mut("environment")
        .and_then(|e| e.as_sequence_mut());
    match env {
        Some(seq) => {
            seq.push(serde_yaml_ng::Value::String(format!("{}={}", key, value)));
        }
        None => {
            service["environment"] =
                serde_yaml_ng::Value::Sequence(vec![serde_yaml_ng::Value::String(format!(
                    "{}={}",
                    key, value
                ))]);
        }
    }
    Ok(())
}

pub(crate) fn container_user() -> &'static str {
    consts::CONTAINER_USER_UNPRIVILEGED
}

fn ide_host_override() -> &'static str {
    consts::HOST_GATEWAY_ALIAS
}

pub(crate) fn ensure_resources_dir_safe(plugin_dir: &Path, resources: &Path) -> anyhow::Result<()> {
    use std::fs;
    let resources_meta = fs::symlink_metadata(resources)?;
    if resources_meta.file_type().is_symlink() {
        anyhow::bail!("claude-resources is a symlink: {}", resources.display());
    }
    if !resources_meta.is_dir() {
        anyhow::bail!(
            "claude-resources is not a directory: {}",
            resources.display()
        );
    }
    let canonical_plugin = plugin_dir.canonicalize()?;
    let canonical_resources = resources.canonicalize()?;
    if !canonical_resources.starts_with(&canonical_plugin) {
        anyhow::bail!(
            "claude-resources canonicalises outside plugin dir: {} -> {}",
            resources.display(),
            canonical_resources.display()
        );
    }
    walk_reject_symlinks(resources)
}

fn walk_reject_symlinks(dir: &Path) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = std::fs::symlink_metadata(&path)?.file_type();
        if ft.is_symlink() {
            anyhow::bail!("claude-resources contains symlink: {}", path.display());
        }
        if ft.is_dir() {
            walk_reject_symlinks(&path)?;
        }
    }
    Ok(())
}

pub(crate) fn inject_worker_env(doc: &mut serde_yaml_ng::Value, env_name: &str, url: &str) {
    inject_env_into(doc, "mcp-hub", env_name, url)
}

pub(crate) fn inject_env_into(
    doc: &mut serde_yaml_ng::Value,
    service: &str,
    env_name: &str,
    value: &str,
) {
    let Some(services) = doc.get_mut("services").and_then(|s| s.as_mapping_mut()) else {
        log::warn!(
            "'services' key absent or not a mapping — cannot inject {env_name} into '{service}'"
        );
        return;
    };
    let Some(svc) = services
        .get_mut(serde_yaml_ng::Value::String(service.to_string()))
        .and_then(|s| s.as_mapping_mut())
    else {
        log::warn!("service '{service}' absent — cannot inject {env_name}");
        return;
    };

    let env_key = serde_yaml_ng::Value::String("environment".to_string());
    let env_entry = svc
        .entry(env_key)
        .or_insert_with(|| serde_yaml_ng::Value::Sequence(Vec::new()));
    let Some(env_seq) = env_entry.as_sequence_mut() else {
        log::warn!(
            "service '{service}' 'environment' is not a sequence — cannot inject {env_name}"
        );
        return;
    };

    let new_entry = format!("{}={}", env_name, value);
    let existing = env_seq.iter().position(|v| {
        v.as_str()
            .is_some_and(|s| s.split('=').next() == Some(env_name))
    });
    match existing {
        Some(idx) => env_seq[idx] = serde_yaml_ng::Value::String(new_entry),
        None => env_seq.push(serde_yaml_ng::Value::String(new_entry)),
    }
}

pub(crate) fn add_claude_volume(doc: &mut serde_yaml_ng::Value, mount: &str) -> anyhow::Result<()> {
    let claude = doc
        .get_mut("services")
        .and_then(|s| s.get_mut("claude"))
        .ok_or_else(|| anyhow::anyhow!("compose has no claude service to mount into"))?;
    let map = claude
        .as_mapping_mut()
        .ok_or_else(|| anyhow::anyhow!("claude service is not a mapping"))?;
    let key = serde_yaml_ng::Value::String("volumes".to_string());
    if !map.contains_key(&key) {
        map.insert(key.clone(), serde_yaml_ng::Value::Sequence(Vec::new()));
    }
    let vol_seq = map
        .get_mut(&key)
        .and_then(|v| v.as_sequence_mut())
        .ok_or_else(|| anyhow::anyhow!("claude volumes is not a sequence"))?;
    vol_seq.push(serde_yaml_ng::Value::String(mount.to_string()));
    Ok(())
}

pub(crate) fn ensure_host_gateway_extra_host(
    doc: &mut serde_yaml_ng::Value,
    service: &str,
) -> anyhow::Result<()> {
    let canonical_entry = format!("{}:{}", consts::HOST_GATEWAY_ALIAS, host_gateway_ip()?);
    let hostname_prefix = format!("{}:", consts::HOST_GATEWAY_ALIAS);
    let Some(services) = doc.get_mut("services") else {
        return Ok(());
    };
    let Some(svc) = services.get_mut(service) else {
        return Ok(());
    };
    if svc.get("extra_hosts").is_none() {
        svc["extra_hosts"] =
            serde_yaml_ng::Value::Sequence(vec![serde_yaml_ng::Value::String(canonical_entry)]);
        return Ok(());
    }
    let Some(seq) = svc["extra_hosts"].as_sequence_mut() else {
        return Ok(());
    };
    if let Some(existing) = seq
        .iter_mut()
        .find(|v| v.as_str().is_some_and(|s| s.starts_with(&hostname_prefix)))
    {
        *existing = serde_yaml_ng::Value::String(canonical_entry);
    } else {
        seq.push(serde_yaml_ng::Value::String(canonical_entry));
    }
    Ok(())
}

fn add_service_volume(
    doc: &mut serde_yaml_ng::Value,
    service: &str,
    mount: &str,
) -> anyhow::Result<()> {
    let svc = doc
        .get_mut("services")
        .and_then(|s| s.get_mut(service))
        .ok_or_else(|| anyhow::anyhow!("compose has no '{service}' service to mount into"))?;
    let map = svc
        .as_mapping_mut()
        .ok_or_else(|| anyhow::anyhow!("'{service}' service is not a mapping"))?;
    let key = serde_yaml_ng::Value::String("volumes".to_string());
    if !map.contains_key(&key) {
        map.insert(key.clone(), serde_yaml_ng::Value::Sequence(Vec::new()));
    }
    let vol_seq = map
        .get_mut(&key)
        .and_then(|v| v.as_sequence_mut())
        .ok_or_else(|| anyhow::anyhow!("'{service}' volumes is not a sequence"))?;
    vol_seq.push(serde_yaml_ng::Value::String(mount.to_string()));
    Ok(())
}

fn apply_git_transport_in(
    yaml: &str,
    project: &str,
    git_forges: &[proxy::GitForge],
) -> anyhow::Result<String> {
    if git_forges.is_empty() {
        return Ok(yaml.to_string());
    }
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    for forge in git_forges {
        let mount = secret_slots::proxy_git_mount(forge.kind)?.entry(project);
        add_service_volume(&mut doc, secret_slots::PROXY_SERVICE, &mount)?;
    }
    let hosts: Vec<String> = git_forges
        .iter()
        .map(|f| f.git_host.transport_form())
        .collect();
    add_claude_env_var(&mut doc, "SPEEDWAVE_GIT_HOSTS", &hosts.join(","));
    add_claude_env_var(
        &mut doc,
        "SPEEDWAVE_GIT_PROXY_URL",
        &format!("{PROXY_BASE_URL}/git"),
    );
    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(crate) fn add_claude_env_var(doc: &mut serde_yaml_ng::Value, key: &str, value: &str) {
    inject_env_into(doc, "claude", key, value)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::llm::provider_display_label;
    use super::proxy::test_support::store_provider_key;
    use super::quoting::env_entry_needs_quoting;
    use super::security_check::{extract_volume_for_target, get_services};
    use super::workers::test_support::{mcp_os_gateway_url, read_lock_port};
    use super::workers::{enabled_hub_service_ids, remove_env_from};
    use super::*;
    use crate::config::LlmConfig;
    use crate::plugin::PluginManifest;
    use strum::IntoEnumIterator;

    const SECURITY_RULE_COUNT: usize = 64;

    fn apply_llm_config(yaml: &str, llm: &LlmConfig) -> anyhow::Result<String> {
        inject_claude_env(yaml, &llm::claude_llm_plain_env(llm)?)
    }

    fn apply_auth_config_in(
        yaml: &str,
        project: &str,
        data_dir: &std::path::Path,
    ) -> anyhow::Result<String> {
        let store = speedwave_secret_store::SecretStore::open(data_dir)?;
        apply_auth_config(
            yaml,
            store.exists(&speedwave_secret_store::SecretName::anthropic_api_key(
                project,
            )?),
        )
    }

    fn apply_mcp_os_config_with_path(
        yaml: &str,
        token_mount_path: &std::path::Path,
        lock_path: &std::path::Path,
    ) -> anyhow::Result<String> {
        let port = workers::running_host_worker(
            "mcp-os",
            token_mount_path,
            lock_path,
            crate::host_mcp_process::lock::LockService::McpOs,
        )
        .map(|(port, _)| port);
        workers::wire_host_worker(yaml, "mcp-os", port, "WORKER_OS_URL")
    }

    fn apply_oauth_compat_in(
        data_dir: &std::path::Path,
        yaml: &str,
        project: &str,
        integrations: &crate::config::ResolvedIntegrationsConfig,
        manifests: &[PluginManifest],
    ) -> anyhow::Result<String> {
        let ids = oauth_compat::service_ids(integrations, manifests);
        oauth_compat::write_bearer_files(data_dir, project, &ids)?;
        oauth_compat::apply(yaml, data_dir, project, &ids)
    }

    fn apply_worker_auth_tokens_in(
        data_dir: &std::path::Path,
        yaml: &str,
        project: &str,
        integrations: &crate::config::ResolvedIntegrationsConfig,
        manifests: &[PluginManifest],
    ) -> anyhow::Result<String> {
        let store = speedwave_secret_store::SecretStore::open(data_dir)?;
        store.ensure_key()?;
        let bearers = workers::collect_plugin_bearers(&store, project, integrations, manifests)?;
        workers::apply_worker_auth_tokens(yaml, project, integrations, manifests, &bearers)
    }

    fn test_bundle_manifest() -> bundle::BundleManifest {
        bundle::BundleManifest {
            image_hashes: build::IMAGES
                .iter()
                .map(|img| (img.name.to_string(), format!("test-bundle-{}", img.name)))
                .collect(),
            ..bundle::BundleManifest::for_tests("test-bundle")
        }
    }

    fn tmp_project_dir() -> &'static str {
        std::fs::create_dir_all("/tmp/speedwave-test-project").unwrap();
        "/tmp/speedwave-test-project"
    }

    fn render_compose_isolated(
        data_dir: &Path,
        project_name: &str,
        project_dir: &str,
        resolved_config: &ResolvedClaudeConfig,
        integrations: &ResolvedIntegrationsConfig,
        runtime: Option<&crate::runtime::LockedRuntime>,
        bridges: &HostBridgesInfo,
    ) -> anyhow::Result<String> {
        render_compose_in(
            data_dir,
            project_name,
            project_dir,
            resolved_config,
            integrations,
            runtime,
            RenderInputs {
                bridges,
                bundle_manifest: &test_bundle_manifest(),
            },
        )
    }

    const TEST_CALLER_TOKEN: &str = "test-caller-token-0123456789abcdef";

    fn collect_payload(
        data_dir: &Path,
        project: &str,
        resolved: &ResolvedClaudeConfig,
        integrations: &ResolvedIntegrationsConfig,
    ) -> crate::secrets_tmpfs::layout::ProjectPayload {
        secret_payload::collect_project_payload_in(
            data_dir,
            project,
            resolved,
            integrations,
            &[],
            TEST_CALLER_TOKEN,
        )
        .expect("payload collection must succeed")
    }

    fn write_secret(data_dir: &Path, project: &str, service: &str, field: &str, value: &str) {
        let name =
            speedwave_secret_store::SecretName::integration(project, service, field).unwrap();
        speedwave_secret_store::SecretStore::open(data_dir)
            .unwrap()
            .write(&name, value)
            .unwrap();
    }

    fn write_local_llm_secret(data_dir: &Path, project: &str, file: &str, value: &str) {
        write_secret(data_dir, project, "local-llm", file, value);
    }

    fn write_api_key_in(data_dir: &Path, project: &str, key: &str) {
        write_secret(data_dir, project, "anthropic", "api_key", key);
    }

    fn payload_slot_files<'a>(
        payload: &'a crate::secrets_tmpfs::layout::ProjectPayload,
        service: &str,
        purpose: &str,
        project: &str,
    ) -> Option<&'a crate::secrets_tmpfs::layout::SlotFiles> {
        let dir = crate::secrets_tmpfs::layout::Slot::new(service, purpose)
            .unwrap()
            .vm_dir(project);
        payload.slots.iter().find(|s| s.slot.vm_dir(project) == dir)
    }

    fn payload_file_text(
        payload: &crate::secrets_tmpfs::layout::ProjectPayload,
        service: &str,
        purpose: &str,
        project: &str,
        name: &str,
    ) -> Option<String> {
        payload_slot_files(payload, service, purpose, project)?
            .files
            .iter()
            .find(|f| f.name == name)
            .map(|f| String::from_utf8(f.content.clone()).unwrap())
    }

    fn resolved_with_telemetry(
        user: Option<&crate::config::TelemetryConfig>,
        managed: Option<&crate::config::ManagedTelemetryConfig>,
    ) -> ResolvedClaudeConfig {
        let telemetry = crate::config::resolve_telemetry(user, managed)
            .unwrap_or_else(|_| crate::config::ResolvedTelemetry::disabled());
        let mut llm = crate::config::LlmConfig {
            provider: Some("local".to_string()),
            model: Some("test/model".to_string()),
            base_url: Some("http://100.74.182.88:8888".to_string()),
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            telemetry,
            ..Default::default()
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn managed_settings_mount_present_only_when_locked() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("mdm-mount-{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let managed = crate::config::ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            ..Default::default()
        };
        let resolved = resolved_with_telemetry(None, Some(&managed));
        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");
        assert!(yaml.contains("/etc/claude-code/managed-settings.json:ro"));

        let resolved_none = resolved_with_telemetry(None, None);
        let yaml_none = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved_none,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");
        assert!(!yaml_none.contains("/etc/claude-code/managed-settings.json"));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn telemetry_env_reaches_the_claude_service() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("otel-env-{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let user = crate::config::TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            protocol: Some(crate::config::OtlpProtocol::HttpProtobuf),
            headers: Some("Authorization=Bearer abc==".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let mut resolved = resolved_with_telemetry(Some(&user), None);
        resolved.env = crate::telemetry_env::telemetry_env_map(&resolved.telemetry);

        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let env = get_service_env_seq(&doc, "claude");
        assert_eq!(
            find_env_value(&env, "CLAUDE_CODE_ENABLE_TELEMETRY=").as_deref(),
            Some("1")
        );
        assert_eq!(
            find_env_value(&env, "OTEL_EXPORTER_OTLP_ENDPOINT=").as_deref(),
            Some("https://c.example.com:4318")
        );
        assert_eq!(
            find_env_value(&env, "OTEL_EXPORTER_OTLP_PROTOCOL=").as_deref(),
            Some("http/protobuf")
        );
        assert_eq!(
            find_env_value(&env, "OTEL_EXPORTER_OTLP_HEADERS=").as_deref(),
            Some("Authorization=Bearer abc==")
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_omits_managed_mount_when_telemetry_failed_to_resolve() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("mdm-badurl-{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let user = crate::config::TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("ftp://evil/".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let resolved = resolved_with_telemetry(Some(&user), None);
        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed (fail-closed handled at boot, not render)");
        assert!(
            !yaml.contains("/etc/claude-code/managed-settings.json"),
            "an unresolvable telemetry policy must not produce a managed-settings mount"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_with_multiline_custom_headers_is_valid_yaml() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("render-multiline-headers-{}", std::process::id());
        write_local_llm_secret(data_dir.path(), &project, "api_key", "sk-test-key");
        write_local_llm_secret(
            data_dir.path(),
            &project,
            "custom_headers",
            "X-Tenant-ID: foo\nX-Subscription-ID: bar\n",
        );
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let mut llm = crate::config::LlmConfig {
            provider: Some("local".to_string()),
            model: Some("unsloth/Qwen3.6-35B".to_string()),
            base_url: Some("http://100.74.182.88:8888".to_string()),
            context_tokens: None,
            has_api_key: true,
            has_custom_headers: true,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig::default();

        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml)
            .unwrap_or_else(|e| panic!("rendered compose YAML must re-parse: {e}"));
        let env_seq = doc["services"]["claude"]["environment"]
            .as_sequence()
            .expect("claude.environment must be a sequence");
        assert!(
            !env_seq
                .iter()
                .filter_map(|v| v.as_str())
                .any(|s| s.starts_with("ANTHROPIC_CUSTOM_HEADERS=")),
            "custom headers must not be rendered into the compose env"
        );
        assert!(
            !yaml.contains("X-Tenant-ID") && !yaml.contains("sk-test-key"),
            "no header or key value may reach compose.yml"
        );

        let payload = collect_payload(data_dir.path(), &project, &resolved, &integrations);
        let headers = payload_file_text(
            &payload,
            "claude",
            "secrets",
            &project,
            "anthropic-custom-headers",
        )
        .expect("custom headers file staged for claude");
        assert_eq!(headers, "X-Tenant-ID: foo, X-Subscription-ID: bar");
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                &project,
                "anthropic-auth-token"
            )
            .as_deref(),
            Some("sk-test-key")
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_precreates_claude_home_with_nested_ide_mountpoint() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("render-claude-home-{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let mut llm = crate::config::LlmConfig::default();
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");

        let nested = crate::claude_home::claude_config_dir(data_dir.path(), &project).join("ide");
        assert!(
            nested.is_dir(),
            "render_compose must pre-create {nested:?} host-side"
        );
        assert!(data_dir.path().join("claude-resources").is_dir());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_fails_when_pii_policy_is_unresolvable() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("render-bad-pii-policy-{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let mut llm = crate::config::LlmConfig::default();
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            pii_policy: Err("unknown PII policy id \"bogus\"".to_string()),
            ..Default::default()
        };
        let err = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect_err("render must fail closed on an unresolvable PII policy");
        assert!(err.to_string().contains("bogus"));
    }

    fn collect_for_test<'a>(
        data_dir: &'a Path,
        project: &'a str,
        project_dir: &'a str,
        resolved: &'a ResolvedClaudeConfig,
        integrations: &'a ResolvedIntegrationsConfig,
        bridges: &'a HostBridgesInfo,
        bundle: &'a bundle::BundleManifest,
    ) -> inputs::ComposeInputs<'a> {
        inputs::collect(inputs::Request {
            data_dir,
            project,
            project_dir,
            resolved,
            integrations,
            bridges,
            bundle,
        })
        .expect("collection must succeed")
    }

    fn anthropic_oauth_config() -> ResolvedClaudeConfig {
        let mut llm = crate::config::LlmConfig::default();
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
        ResolvedClaudeConfig {
            flags: default_flags(),
            llm,
            ..Default::default()
        }
    }

    fn data_dir_entries(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path.clone());
                }
                found.push(path);
            }
        }
        found.sort();
        found
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn collecting_inputs_writes_nothing_and_creates_no_install_key() {
        let data_dir = tempfile::tempdir().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        let resolved = anthropic_oauth_config();
        let integrations = ResolvedIntegrationsConfig {
            redmine: true,
            ..Default::default()
        };
        let bundle = test_bundle_manifest();
        let bridges = HostBridgesInfo::default();
        let before = data_dir_entries(data_dir.path());

        let collected = collect_for_test(
            data_dir.path(),
            "collect-only",
            project_dir.path().to_str().unwrap(),
            &resolved,
            &integrations,
            &bridges,
            &bundle,
        );

        assert_eq!(data_dir_entries(data_dir.path()), before);
        assert!(!data_dir.path().join("secret-store.key").exists());
        assert!(collected.values.owned.contains_key("mcp-redmine"));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_credentials_fingerprint_of_a_worker_follows_its_token_files_only() {
        let data_dir = tempfile::tempdir().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        let project = "fingerprint-creds";
        prepare::install_keys(data_dir.path(), project).unwrap();
        let resolved = anthropic_oauth_config();
        let integrations = ResolvedIntegrationsConfig {
            redmine: true,
            slack: true,
            ..Default::default()
        };
        let bundle = test_bundle_manifest();
        let bridges = HostBridgesInfo::default();
        let tokens = resolve_tokens_dir_in(data_dir.path(), project).join("redmine");
        std::fs::create_dir_all(&tokens).unwrap();
        let print = |label: &str| {
            let collected = collect_for_test(
                data_dir.path(),
                project,
                project_dir.path().to_str().unwrap(),
                &resolved,
                &integrations,
                &bridges,
                &bundle,
            );
            let salt = inputs::salt(
                &speedwave_secret_store::SecretStore::open(data_dir.path()).unwrap(),
                project,
            )
            .unwrap();
            let prints = fingerprint::fingerprints(&collected.values, &salt);
            assert!(!prints.is_empty(), "{label}");
            prints
        };

        std::fs::write(tokens.join("host_url"), "https://one.example").unwrap();
        let first = print("first");
        assert_eq!(first, print("repeat"));

        std::fs::write(tokens.join("host_url"), "https://two.example").unwrap();
        let second = print("changed");

        assert_ne!(
            first["mcp-redmine"][fingerprint::CREDENTIALS],
            second["mcp-redmine"][fingerprint::CREDENTIALS]
        );
        assert_eq!(first["mcp-slack"], second["mcp-slack"]);
        assert_eq!(first["claude"], second["claude"]);
        assert_eq!(first["proxy"], second["proxy"]);

        let store = speedwave_secret_store::SecretStore::open(data_dir.path()).unwrap();
        let put = |service: &str, field: &str, value: &str| {
            let name =
                speedwave_secret_store::SecretName::integration(project, service, field).unwrap();
            store.write(&name, value).unwrap();
        };
        let startup_field = crate::secret_store::builtin_secret_fields("redmine")
            .into_iter()
            .find(|field| *field != "access_token")
            .unwrap();
        put("slack", "access_token", "token-one");
        put("redmine", startup_field, "secret-one");
        let before = print("before");
        put("slack", "access_token", "token-two");
        let refreshed = print("refreshed");
        put("redmine", startup_field, "secret-two");
        let rotated = print("rotated");

        assert_eq!(before["mcp-slack"], refreshed["mcp-slack"]);
        assert_eq!(before["mcp-redmine"], refreshed["mcp-redmine"]);
        assert_ne!(
            refreshed["mcp-redmine"][fingerprint::CREDENTIALS],
            rotated["mcp-redmine"][fingerprint::CREDENTIALS]
        );
    }

    #[test]
    fn ensure_data_dir_mount_sources_creates_only_data_dir_paths() {
        let data_dir = tempfile::tempdir().unwrap();
        let prefix = to_engine_path(data_dir.path()).unwrap();
        let yaml = format!(
            "services:\n  x:\n    volumes:\n      - {prefix}/tokens/p/llm:/tokens:ro\n      - {prefix}/claude-resources:/speedwave/resources:ro\n      - /workspace-elsewhere:/workspace:rw\n    environment:\n      - FOO=bar\n"
        );
        ensure_data_dir_mount_sources(data_dir.path(), &yaml).unwrap();
        assert!(data_dir.path().join("tokens/p/llm").is_dir());
        assert!(data_dir.path().join("claude-resources").is_dir());
        assert!(!Path::new("/workspace-elsewhere").exists());
    }

    #[cfg(unix)]
    #[test]
    fn ensure_data_dir_mount_sources_sets_owner_only_on_every_created_level() {
        use std::os::unix::fs::PermissionsExt;
        let data_dir = tempfile::tempdir().unwrap();
        let prefix = to_engine_path(data_dir.path()).unwrap();
        let yaml = format!(
            "services:\n  x:\n    volumes:\n      - {prefix}/tokens/projx/newsvc:/tokens:ro\n"
        );

        ensure_data_dir_mount_sources(data_dir.path(), &yaml).unwrap();

        for created in ["tokens", "tokens/projx", "tokens/projx/newsvc"] {
            let mode = std::fs::metadata(data_dir.path().join(created))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "expected 0o700 on {created}, got 0o{mode:o}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn ensure_data_dir_mount_sources_leaves_pre_existing_level_untouched() {
        use std::os::unix::fs::PermissionsExt;
        let data_dir = tempfile::tempdir().unwrap();
        let prefix = to_engine_path(data_dir.path()).unwrap();
        let tokens_dir = data_dir.path().join("tokens");
        std::fs::create_dir_all(&tokens_dir).unwrap();
        std::fs::set_permissions(&tokens_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let yaml = format!(
            "services:\n  x:\n    volumes:\n      - {prefix}/tokens/projx/newsvc:/tokens:ro\n"
        );

        ensure_data_dir_mount_sources(data_dir.path(), &yaml).unwrap();

        let tokens_mode = std::fs::metadata(&tokens_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            tokens_mode, 0o755,
            "pre-existing dir perms must be untouched, got 0o{tokens_mode:o}"
        );
        for created in ["tokens/projx", "tokens/projx/newsvc"] {
            let mode = std::fs::metadata(data_dir.path().join(created))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "expected 0o700 on {created}, got 0o{mode:o}");
        }
    }

    #[test]
    fn render_compose_rejects_missing_project_dir() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut llm = crate::config::LlmConfig::default();
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let err = render_compose_isolated(
            data_dir.path(),
            "ghost-project",
            "/definitely/not/a/real/dir-e2e",
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("no longer exists"),
            "vanished workspace must be a clear error, got: {err}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_fails_loud_when_plugin_listing_fails() {
        let data_dir = tempfile::tempdir().unwrap();
        let plugin_dir = data_dir.path().join("plugins").join("badplug");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.json"), b"{}").unwrap();

        let mut llm = crate::config::LlmConfig::default();
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let err = render_compose_isolated(
            data_dir.path(),
            "bad-plugin-project",
            tmp_project_dir(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect_err("a failing plugin listing must propagate out of render_compose_in");
        assert!(
            err.to_string().contains("badplug"),
            "error must name the offending plugin, got: {err}"
        );
    }

    fn anthropic_entry(
        id: &str,
        kind: crate::config::LlmProviderKind,
    ) -> crate::config::LlmProviderEntry {
        crate::config::LlmProviderEntry {
            id: id.to_string(),
            kind,
            base_url: None,
            model: None,
            has_api_key: kind == crate::config::LlmProviderKind::AnthropicApiKey,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn anthropic_project(
        default: &str,
        providers: Vec<crate::config::LlmProviderEntry>,
    ) -> ResolvedClaudeConfig {
        ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: LlmConfig {
                schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
                providers,
                active: Some(crate::config::LlmActive {
                    provider_id: default.to_string(),
                    model: None,
                }),
                proxy_enabled: Some(true),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn staged_anthropic_key(project: &str, resolved: &ResolvedClaudeConfig) -> Option<String> {
        let data_dir = tempfile::tempdir().unwrap();
        write_api_key_in(data_dir.path(), project, "sk-ant-stored");
        let payload = collect_payload(
            data_dir.path(),
            project,
            resolved,
            &ResolvedIntegrationsConfig::default(),
        );
        payload_file_text(&payload, "claude", "secrets", project, "anthropic-api-key")
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_subscription_default_beside_a_key_configuration_gets_no_key_and_keeps_the_attribution_switch(
    ) {
        use crate::config::LlmProviderKind::{AnthropicApiKey, AnthropicOauth};
        let project = "subscription-beside-key";
        let resolved = anthropic_project(
            "anthropic",
            vec![
                anthropic_entry("anthropic", AnthropicOauth),
                anthropic_entry("anthropic-key", AnthropicApiKey),
            ],
        );
        let data_dir = tempfile::tempdir().unwrap();
        write_api_key_in(data_dir.path(), project, "sk-ant-stored");

        let yaml = render_compose_isolated(
            data_dir.path(),
            project,
            tmp_project_dir(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        assert_eq!(staged_anthropic_key(project, &resolved), None);
        assert!(yaml.contains("CLAUDE_CODE_ATTRIBUTION_HEADER=0"), "{yaml}");
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_key_is_staged_for_a_key_default_and_for_a_lone_subscription_with_a_stored_key() {
        use crate::config::LlmProviderKind::{AnthropicApiKey, AnthropicOauth};
        let key_default = anthropic_project(
            "anthropic-key",
            vec![
                anthropic_entry("anthropic", AnthropicOauth),
                anthropic_entry("anthropic-key", AnthropicApiKey),
            ],
        );
        let lone_subscription = anthropic_project(
            "anthropic",
            vec![anthropic_entry("anthropic", AnthropicOauth)],
        );

        assert_eq!(
            staged_anthropic_key("key-default", &key_default).as_deref(),
            Some("sk-ant-stored")
        );
        assert_eq!(
            staged_anthropic_key("lone-subscription", &lone_subscription).as_deref(),
            Some("sk-ant-stored")
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_no_anthropic_key_when_openrouter_active() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("render-stale-key-openrouter-{}", std::process::id());
        write_api_key_in(data_dir.path(), &project, "sk-ant-stale");

        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let llm = crate::config::LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![crate::config::LlmProviderEntry {
                id: "openrouter".to_string(),
                kind: crate::config::LlmProviderKind::OpenRouter,
                base_url: None,
                model: Some("z-ai/glm-5.2".to_string()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "openrouter".to_string(),
                model: Some("z-ai/glm-5.2".to_string()),
            }),
            ..Default::default()
        };
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };

        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");

        assert!(!yaml.contains("ANTHROPIC_API_KEY"));
        let payload = collect_payload(
            data_dir.path(),
            &project,
            &resolved,
            &ResolvedIntegrationsConfig::default(),
        );
        assert!(
            payload_file_text(&payload, "claude", "secrets", &project, "anthropic-api-key")
                .is_none(),
            "stale Anthropic key must not be staged while OpenRouter is active"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_quotes_bracketed_env_values_and_round_trips() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("render-1m-suffix-{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let mut llm = LlmConfig {
            provider: Some("anthropic".to_string()),
            model: None,
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let mut env = crate::defaults::base_env();
        env.insert(
            "TEST_BRACKETED_VALUE".to_string(),
            "claude-opus-4-6[1m]".to_string(),
        );
        let resolved = ResolvedClaudeConfig {
            env,
            flags: default_flags(),
            llm,
            ..Default::default()
        };

        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml)
            .unwrap_or_else(|e| panic!("rendered compose YAML must re-parse: {e}"));
        let env = doc["services"]["claude"]["environment"]
            .as_sequence()
            .expect("claude.environment must be a sequence");
        let bracketed = env
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| s.starts_with("TEST_BRACKETED_VALUE="))
            .expect("TEST_BRACKETED_VALUE must be present");
        assert!(
            bracketed.ends_with("[1m]"),
            "a bracketed env value must survive intact, got: {bracketed:?}"
        );

        let services = doc["services"].as_mapping().expect("services mapping");
        let quoted_entries = services
            .iter()
            .filter_map(|(_, svc)| svc.get("environment").and_then(|e| e.as_sequence()))
            .flatten()
            .filter_map(|v| v.as_str())
            .filter(|entry| env_entry_needs_quoting(entry));
        for entry in quoted_entries {
            let quoted = format!("- {}", serde_json::to_string(entry).unwrap());
            assert!(
                yaml.contains(&quoted),
                "env entry {entry:?} carries a flow indicator but is not a quoted \
                 scalar in the rendered YAML; expected a line containing {quoted:?}"
            );
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn render_compose_strips_authorization_from_custom_headers() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("authz-strip-{}", std::process::id());
        write_local_llm_secret(data_dir.path(), &project, "api_key", "sk-test");
        write_local_llm_secret(
            data_dir.path(),
            &project,
            "custom_headers",
            "X-Tenant-ID: foo\nAuthorization: Bearer leaked\nX-Other: bar\n",
        );
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let mut llm = crate::config::LlmConfig {
            provider: Some("local".to_string()),
            model: Some("m".to_string()),
            base_url: Some("http://x:1".to_string()),
            context_tokens: None,
            has_api_key: true,
            has_custom_headers: true,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let resolved = ResolvedClaudeConfig {
            env: std::collections::HashMap::new(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            &project,
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        assert!(
            !doc["services"]["claude"]["environment"]
                .as_sequence()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .any(|s| s.starts_with("ANTHROPIC_CUSTOM_HEADERS=")),
            "custom headers must not be rendered into the compose env"
        );
        let payload = collect_payload(
            data_dir.path(),
            &project,
            &resolved,
            &ResolvedIntegrationsConfig::default(),
        );
        let header_entry = payload_file_text(
            &payload,
            "claude",
            "secrets",
            &project,
            "anthropic-custom-headers",
        )
        .expect("header file present");
        assert!(header_entry.contains("X-Tenant-ID"));
        assert!(header_entry.contains("X-Other"));
        assert!(
            !header_entry.to_ascii_lowercase().contains("authorization"),
            "Authorization header must be stripped, got: {header_entry:?}"
        );
        assert!(!header_entry.contains("leaked"));
    }

    #[test]
    fn inject_claude_env_multiline_value_keeps_yaml_parseable() {
        let yaml = "services:\n  claude:\n    image: x\n    environment:\n    - PORT=4000\n";
        let mut env = std::collections::HashMap::new();
        env.insert(
            "ANTHROPIC_CUSTOM_HEADERS".to_string(),
            "X-Tenant-ID: foo\nX-Subscription-ID: bar".to_string(),
        );
        let injected = inject_claude_env(yaml, &env).expect("inject must succeed");
        let _doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&injected).expect("re-parsed YAML must be valid");
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&injected).unwrap();
        let env_seq = doc["services"]["claude"]["environment"]
            .as_sequence()
            .unwrap();
        let header_entry = env_seq
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| s.starts_with("ANTHROPIC_CUSTOM_HEADERS="))
            .expect("header entry present");
        assert!(header_entry.contains("X-Tenant-ID: foo"));
        assert!(header_entry.contains("X-Subscription-ID: bar"));
    }

    fn configured_anthropic_llm() -> LlmConfig {
        let mut llm = LlmConfig {
            provider: Some("anthropic".to_string()),
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm
    }

    fn default_flags() -> Vec<String> {
        crate::defaults::DEFAULT_FLAGS
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    fn get_hub_env_seq(doc: &serde_yaml_ng::Value) -> Vec<String> {
        get_service_env_seq(doc, "mcp-hub")
    }

    fn find_env_value(env: &[String], prefix: &str) -> Option<String> {
        env.iter()
            .find(|s| s.starts_with(prefix))
            .map(|s| s[prefix.len()..].to_string())
    }

    fn valid_compose_yaml() -> String {
        VALID_COMPOSE
            .replace(
                "user: \"1000:1000\"",
                &format!("user: \"{}\"", container_user()),
            )
            .replace(
                "speedwave_test_network",
                &networks::project_network_name("test"),
            )
    }

    fn with_hub_policy_and_audit_mounts(yaml: &str, data_dir: &Path, project: &str) -> String {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        add_service_volume(
            &mut doc,
            "mcp-hub",
            &secret_slots::hub_secrets_mount().unwrap().entry(project),
        )
        .unwrap();
        add_service_volume(
            &mut doc,
            "mcp-hub",
            &secret_slots::hub_policy_mount().unwrap().entry(project),
        )
        .unwrap();
        inject_env_into(&mut doc, "mcp-hub", "POLICY_FILE", "/policy/policy.json");
        let audit_dir = crate::audit::audit_dir_in(data_dir, project);
        add_service_volume(
            &mut doc,
            "mcp-hub",
            &format!("{}:/audit:rw", to_engine_path(&audit_dir).unwrap()),
        )
        .unwrap();
        serde_yaml_ng::to_string(&doc).unwrap()
    }

    const VALID_COMPOSE: &str = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    container_name: speedwave_test_claude
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    volumes:
      - /home/user/.speedwave/claude-home/test:/home/speedwave:rw
      - /test/project:/workspace:rw
      - /home/user/.speedwave/claude-resources:/speedwave/resources:ro
      - /run/speedwave-secrets/test/claude/secrets:/run/speedwave/secrets:ro
    environment:
      - CLAUDE_VERSION=1.0.3
      - DISABLE_AUTOUPDATER=1
    networks:
      - speedwave_test_network

  mcp-hub:
    image: speedwave-mcp-hub:latest
    container_name: speedwave_test_mcp_hub
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    environment:
      - PORT=4000
      - WORKER_SLACK_URL=http://mcp-slack:3000
      - WORKER_SHAREPOINT_URL=http://mcp-sharepoint:3000
      - WORKER_REDMINE_URL=http://mcp-redmine:3000
      - WORKER_GITLAB_URL=http://mcp-gitlab:3000
      - WORKER_GITHUB_URL=http://mcp-github:3000
      - WORKER_ATLASSIAN_URL=http://mcp-atlassian:3000
      - WORKER_OFFICE_URL=http://mcp-office:3000
      - WORKER_PLAYWRIGHT_URL=http://mcp-playwright:3000
      - WORKER_CONTEXT7_URL=http://mcp-context7:3000
    networks:
      - speedwave_test_network
      - speedwave_test_network_office

  mcp-slack:
    image: speedwave-mcp-slack:latest
    container_name: speedwave_test_mcp_slack
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-slack/tokens:/tokens:ro
      - /test/project:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-office:
    image: speedwave-mcp-office:latest
    container_name: speedwave_test_mcp_office
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    volumes:
      - /home/user/projects/test:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network_office

  mcp-playwright:
    image: speedwave-mcp-playwright:latest
    container_name: speedwave_test_mcp_playwright
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=1g
    shm_size: 2g
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-context7:
    image: speedwave-mcp-context7:latest
    container_name: speedwave_test_mcp_context7
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-context7/tokens:/tokens:ro
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

networks:
  speedwave_test_network:
    driver: bridge
  speedwave_test_network_office:
    name: speedwave_test_network_office
    external: true
"#;

    #[test]
    fn test_security_check_valid_compose() {
        let tmp = tempfile::tempdir().unwrap();
        let yaml = with_hub_policy_and_audit_mounts(&valid_compose_yaml(), tmp.path(), "test");
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            tmp.path(),
        );
        assert!(
            violations.is_empty(),
            "Expected no violations, got: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    fn test_main_net() -> String {
        networks::project_network_name("test")
    }

    fn test_office_net() -> String {
        egress_less_network_names("test").remove(0)
    }

    fn office_net_external() -> String {
        let office = test_office_net();
        format!("  {office}:\n    name: {office}\n    external: true\n")
    }

    fn office_worker_networks() -> String {
        format!(
            "    networks:\n      - {}\n\n  mcp-playwright:",
            test_office_net()
        )
    }

    fn egress_less_violations(yaml: &str) -> Vec<SecurityViolation> {
        let tmp = tempfile::tempdir().unwrap();
        let yaml = with_hub_policy_and_audit_mounts(yaml, tmp.path(), "test");
        SecurityCheck::run_with_data_dir(&yaml, "test", &[], &test_expected_paths(), tmp.path())
            .into_iter()
            .filter(|v| v.rule == SecurityRule::EgressLessNetworkExternal)
            .collect()
    }

    fn attach_to_office_net(yaml: &str, service: &str) -> String {
        attach_to_net(yaml, service, &test_office_net())
    }

    fn attach_to_net(yaml: &str, service: &str, network: &str) -> String {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let nets = doc
            .get_mut("services")
            .and_then(|s| s.get_mut(service))
            .and_then(|s| s.get_mut("networks"))
            .and_then(|n| n.as_sequence_mut())
            .unwrap();
        nets.push(serde_yaml_ng::Value::String(network.to_string()));
        serde_yaml_ng::to_string(&doc).unwrap()
    }

    #[test]
    fn test_egress_less_network_external_passes_the_rendered_shape() {
        assert!(valid_compose_yaml().contains(&office_net_external()));
        let violations = egress_less_violations(&valid_compose_yaml());
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn test_egress_less_network_external_flags_a_compose_created_network() {
        let office = test_office_net();
        let yaml = valid_compose_yaml().replace(
            &office_net_external(),
            &format!("  {office}:\n    driver: bridge\n    internal: true\n"),
        );
        let violations = egress_less_violations(&yaml);
        assert_eq!(violations.len(), 2, "{violations:?}");
        assert!(violations
            .iter()
            .any(|v| v.container == office && v.message.contains("not declared `external: true`")));
        assert!(violations.iter().any(|v| v.container == "mcp-office"));
    }

    #[test]
    fn test_egress_less_network_external_flags_a_false_or_string_external() {
        for external in ["external: false", "external: \"true\"", "external: {}"] {
            let yaml =
                valid_compose_yaml().replace("    external: true\n", &format!("    {external}\n"));
            let violations = egress_less_violations(&yaml);
            assert!(
                violations.iter().any(|v| v.container == test_office_net()),
                "{external}: {violations:?}"
            );
        }
    }

    #[test]
    fn test_egress_less_network_external_flags_a_repointed_name() {
        let yaml = valid_compose_yaml().replace(
            &format!("    name: {}\n", test_office_net()),
            &format!("    name: {}\n", test_main_net()),
        );
        assert_ne!(yaml, valid_compose_yaml());
        let violations = egress_less_violations(&yaml);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].message.contains("points at another network"));
    }

    #[test]
    fn test_egress_less_network_external_flags_another_projects_network() {
        let other = egress_less_network_names("other-project").remove(0);
        let yaml = valid_compose_yaml().replace(&test_office_net(), &other);
        assert_ne!(yaml, valid_compose_yaml());
        let violations = egress_less_violations(&yaml);
        assert!(
            violations
                .iter()
                .any(|v| v.container == other && v.message.contains("not one of project test's")),
            "{violations:?}"
        );
        assert!(
            violations.iter().any(|v| v.container == "mcp-office"),
            "{violations:?}"
        );
        assert!(
            violations.iter().any(|v| v.container == "mcp-hub"),
            "{violations:?}"
        );
    }

    #[test]
    fn test_egress_less_network_external_flags_the_hub_on_another_projects_network() {
        let other = egress_less_network_names("other-project").remove(0);
        let yaml = attach_to_net(&valid_compose_yaml(), "mcp-hub", &other);
        let violations = egress_less_violations(&yaml);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].container, "mcp-hub");
        assert!(violations[0].message.contains(&other), "{violations:?}");
    }

    #[test]
    fn test_egress_less_network_external_flags_an_alias_of_the_office_network() {
        let office = test_office_net();
        let yaml = valid_compose_yaml().replace(
            &office_net_external(),
            &format!(
                "{}  office_alias:\n    name: {office}\n    external: true\n",
                office_net_external()
            ),
        );
        let violations = egress_less_violations(&yaml);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].container, "office_alias");
    }

    #[test]
    fn test_egress_less_network_external_flags_any_other_service_on_it() {
        for service in ["claude", "mcp-slack", "mcp-playwright"] {
            let yaml = attach_to_office_net(&valid_compose_yaml(), service);
            let violations = egress_less_violations(&yaml);
            assert_eq!(violations.len(), 1, "{service}: {violations:?}");
            assert_eq!(violations[0].container, service);
            assert!(
                violations[0]
                    .message
                    .contains("only its own worker and mcp-hub may join"),
                "{violations:?}"
            );
        }
    }

    #[test]
    fn test_egress_less_network_external_flags_a_plugin_service_on_it() {
        let office = test_office_net();
        let yaml = valid_compose_yaml().replace(
            "\nnetworks:\n",
            &format!(
                "  plugin-acme:\n    image: speedwave-plugin-acme:latest\n    labels:\n      \
                 speedwave.plugin-service: \"true\"\n    networks:\n      - {office}\n\nnetworks:\n"
            ),
        );
        assert_ne!(yaml, valid_compose_yaml());
        let violations = egress_less_violations(&yaml);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].container, "plugin-acme");
    }

    #[test]
    fn test_egress_less_network_external_lets_the_hub_and_its_worker_join() {
        let yaml = valid_compose_yaml();
        assert!(yaml.contains(&format!(
            "      - {}\n      - {}\n",
            test_main_net(),
            test_office_net()
        )));
        assert!(yaml.contains(&office_worker_networks()));
        assert!(egress_less_violations(&yaml).is_empty());
    }

    #[test]
    fn test_egress_less_network_external_flags_an_office_worker_with_a_way_out() {
        let on_main = valid_compose_yaml().replace(
            &office_worker_networks(),
            &format!(
                "    networks:\n      - {}\n      - {}\n\n  mcp-playwright:",
                test_office_net(),
                test_main_net()
            ),
        );
        assert_ne!(on_main, valid_compose_yaml());
        let violations = egress_less_violations(&on_main);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].container, "mcp-office");

        let default_network =
            valid_compose_yaml().replace(&office_worker_networks(), "\n  mcp-playwright:");
        assert_ne!(default_network, valid_compose_yaml());
        let violations = egress_less_violations(&default_network);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].container, "mcp-office");

        let undeclared = valid_compose_yaml().replace(&office_net_external(), "");
        let violations = egress_less_violations(&undeclared);
        assert!(
            violations.iter().any(|v| v.container == "mcp-office"),
            "{violations:?}"
        );
    }

    #[test]
    fn test_egress_less_network_external_accepts_the_mapping_network_form() {
        let yaml = valid_compose_yaml().replace(
            &office_worker_networks(),
            &format!(
                "    networks:\n      {}: {{}}\n\n  mcp-playwright:",
                test_office_net()
            ),
        );
        assert_ne!(yaml, valid_compose_yaml());
        let violations = egress_less_violations(&yaml);
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn test_egress_less_network_external_passes_without_office() {
        let mut integrations = all_enabled_integrations();
        integrations.office = false;
        let yaml =
            apply_integrations_filter(&valid_compose_yaml(), &integrations, &test_main_net(), &[])
                .unwrap();
        assert!(!yaml.contains("network_office"));
        let violations = egress_less_violations(&yaml);
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn test_claude_workspace_mount_flags_injected_extra_mount() {
        let tmp = tempfile::tempdir().unwrap();
        let yaml = valid_compose_yaml().replace(
            "      - /test/project:/workspace:rw\n",
            "      - /test/project:/workspace:rw\n      - /:/host:ro\n      - /evil:/workspace:rw\n",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            tmp.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ClaudeWorkspaceMount),
            "injected extra /workspace mount must fire CLAUDE_WORKSPACE_MOUNT: {violations:?}"
        );
    }

    #[test]
    fn test_claude_workspace_mount_flags_wrong_source() {
        let tmp = tempfile::tempdir().unwrap();
        let yaml =
            valid_compose_yaml().replacen("/test/project:/workspace:rw", "/etc:/workspace:rw", 1);
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            tmp.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ClaudeWorkspaceMount
                    && v.message.contains("!= expected")),
            "a wrong /workspace source must fire CLAUDE_WORKSPACE_MOUNT: {violations:?}"
        );
    }

    #[test]
    fn test_claude_workspace_mount_flags_injected_non_workspace_target() {
        let tmp = tempfile::tempdir().unwrap();
        let yaml = valid_compose_yaml().replace(
            "      - /test/project:/workspace:rw\n",
            "      - /test/project:/workspace:rw\n      - /:/host:ro\n",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            tmp.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ClaudeWorkspaceMount
                    && v.message.contains("unexpected target '/host'")),
            "an injected /host mount must fire CLAUDE_WORKSPACE_MOUNT: {violations:?}"
        );
    }

    #[test]
    fn test_security_check_missing_cap_drop() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::CapDropAll));
    }

    #[test]
    fn test_security_check_missing_no_new_privileges() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::NoNewPrivs));
    }

    #[test]
    fn test_security_check_claude_read_only_missing() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::ReadOnlyFs && v.container == "claude"));
    }

    #[test]
    fn test_security_check_tmpfs_missing() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    environment:
      - CLAUDE_VERSION=1.0.3
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::TmpfsNoexec));
    }

    #[test]
    fn test_security_check_tokens_in_claude() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - SLACK_TOKEN=xoxb-12345
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::NoTokensClaude));
    }

    #[test]
    fn test_security_check_ports_not_localhost() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-hub:
    image: speedwave-mcp-hub:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    ports:
      - "0.0.0.0:4000:4000"
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::PortsLocalhost));
    }

    #[test]
    fn test_security_check_claude_docker_socket() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
    environment:
      - CLAUDE_VERSION=1.0.3
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::NoSocketClaude));
    }

    #[test]
    fn test_security_check_external_llm_keys_in_claude() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - OPENAI_API_KEY=sk-12345
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::NoExternalLlmKeysClaude));
    }

    #[test]
    fn test_security_check_allows_context_window_pin_on_claude() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - CLAUDE_CODE_MAX_CONTEXT_TOKENS=131072
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoTokensClaude),
            "window pin is not a token: {violations:?}"
        );
    }

    #[test]
    fn test_security_check_rejects_real_token_env_on_claude() {
        let data_dir = tempfile::tempdir().unwrap();
        for env in [
            "SLACK_BOT_TOKEN=xoxb-1",
            "GITLAB_TOKEN=glpat-1",
            "SPEEDWAVE_SECRET=s",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS_EXTRA=1",
        ] {
            let yaml = format!(
                r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - {env}
"#
            );
            let violations = SecurityCheck::run_with_data_dir(
                &yaml,
                "test",
                &[],
                &test_expected_paths(),
                data_dir.path(),
            );
            assert!(
                violations
                    .iter()
                    .any(|v| v.rule == SecurityRule::NoTokensClaude),
                "{env} must stay forbidden on claude"
            );
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_routed_render_carries_the_wire_model_that_rendered_service_env_reads_back() {
        let data_dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![crate::config::LlmProviderEntry {
                id: "my-ollama".into(),
                kind: crate::config::LlmProviderKind::Local,
                base_url: Some("http://host.docker.internal:11434".into()),
                model: Some("llama4".into()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "my-ollama".into(),
                model: Some("llama4".into()),
            }),
            proxy_enabled: Some(true),
            ..Default::default()
        };
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let path = compose_output_path_in(data_dir.path(), "test-project").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &yaml).unwrap();

        assert_eq!(
            rendered_service_env_in(data_dir.path(), "test-project", "claude", "ANTHROPIC_MODEL"),
            Some(crate::model_id::wire_model_id(
                crate::config::LlmProviderKind::Local,
                "my-ollama",
                "llama4"
            ))
        );
        assert_eq!(
            rendered_service_env_in(data_dir.path(), "test-project", "claude", "NO_SUCH_KEY"),
            None
        );
        assert_eq!(
            rendered_service_env_in(
                data_dir.path(),
                "other-project",
                "claude",
                "ANTHROPIC_MODEL"
            ),
            None,
            "a project with no rendered compose has no rendered env"
        );
    }

    #[test]
    fn rendered_env_value_reads_list_and_map_environments_and_nothing_else() {
        let list = "services:\n  claude:\n    environment:\n      - A=1\n      - ANTHROPIC_MODEL=local/m=x\n";
        let map = "services:\n  claude:\n    environment:\n      ANTHROPIC_MODEL: local/m\n";
        assert_eq!(
            rendered_env_value(list, "claude", "ANTHROPIC_MODEL"),
            Some("local/m=x".to_string())
        );
        assert_eq!(
            rendered_env_value(map, "claude", "ANTHROPIC_MODEL"),
            Some("local/m".to_string())
        );
        assert_eq!(rendered_env_value(list, "proxy", "ANTHROPIC_MODEL"), None);
        assert_eq!(rendered_env_value("services: [", "claude", "A"), None);
        assert_eq!(
            rendered_env_value("services:\n  claude:\n    environment: 7\n", "claude", "A"),
            None
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_rendered_claude_service_keeps_whole_mcp_descriptions() {
        let data_dir = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let mut resolved = resolved_with_telemetry(None, None);
        resolved.env = crate::defaults::base_env();

        let yaml = render_compose_isolated(
            data_dir.path(),
            "mcp-desc",
            project_dir.to_str().unwrap(),
            &resolved,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render must succeed");

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let env = get_service_env_seq(&doc, "claude");
        let expected = crate::defaults::MCP_DESCRIPTION_MAX_LENGTH.to_string();
        assert_eq!(
            find_env_value(&env, "CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH=").as_deref(),
            Some(expected.as_str())
        );
        let services = doc["services"].as_mapping().unwrap();
        assert!(services.len() > 1);
        for (name, _) in services {
            let name = name.as_str().unwrap();
            if name == "claude" {
                continue;
            }
            let service_env = get_service_env_seq(&doc, name);
            assert!(
                find_env_value(&service_env, "CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH=").is_none(),
                "{name} must not get the MCP description limit"
            );
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_rendered_compose_with_routed_window_passes_security_check() {
        let data_dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![crate::config::LlmProviderEntry {
                id: "openrouter".into(),
                kind: crate::config::LlmProviderKind::OpenRouter,
                base_url: None,
                model: Some("openai/gpt-4o".into()),
                has_api_key: true,
                context_tokens: Some(131_072),
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "openrouter".into(),
                model: Some("openai/gpt-4o".into()),
            }),
            proxy_enabled: Some(true),
            ..Default::default()
        };
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            yaml.contains("CLAUDE_CODE_MAX_CONTEXT_TOKENS=131072"),
            "window pin must be rendered for the gate to be exercised: {yaml}"
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test-project",
            &[],
            &SecurityExpectedPaths::from_raw(tmp_project_dir()),
            data_dir.path(),
        );
        assert!(
            violations.is_empty(),
            "routed-provider render must pass the start gate. Violations: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_render_with_openai_configurations_gives_the_harness_container_no_key_and_passes_the_gate()
    {
        use speedwave_llm_config::{Configuration, Kind};
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            responses_configurations: vec![
                Configuration::new("chatgpt", Kind::ChatgptSubscription),
                Configuration {
                    has_api_key: true,
                    ..Configuration::new("openai", Kind::OpenAiApiKey)
                },
            ],
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test-project",
            &[],
            &SecurityExpectedPaths::from_raw(tmp_project_dir()),
            data_dir.path(),
        );
        assert!(
            violations.is_empty(),
            "{:?}",
            violations
                .iter()
                .map(|v| format!("{v}"))
                .collect::<Vec<_>>()
        );
        assert!(!yaml.contains("SPW_KEY_OPENAI"), "{yaml}");
        assert!(!yaml.contains("OPENAI_API_KEY"), "{yaml}");
    }

    #[test]
    fn test_security_check_flags_an_openai_key_on_the_harness_container() {
        let data_dir = tempfile::tempdir().unwrap();
        for key in [
            "SPW_KEY_OPENAI=sk-x",
            "CODEX_API_KEY=sk-x",
            "OPENAI_API_KEY=sk-x",
        ] {
            let yaml = format!(
                r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - {key}
"#
            );
            let violations = SecurityCheck::run_with_data_dir(
                &yaml,
                "test",
                &[],
                &test_expected_paths(),
                data_dir.path(),
            );
            assert!(
                violations.iter().any(|v| matches!(
                    v.rule,
                    SecurityRule::NoTokensClaude | SecurityRule::NoExternalLlmKeysClaude
                )),
                "must flag {key} on the harness container"
            );
        }
    }

    #[test]
    fn test_security_check_external_llm_keys_covers_major_providers() {
        let data_dir = tempfile::tempdir().unwrap();
        for key in [
            "OPENAI_API_KEY=sk-x",
            "AZURE_OPENAI_API_KEY=az-x",
            "GEMINI_API_KEY=g-x",
            "DEEPSEEK_API_KEY=ds-x",
            "OPENROUTER_API_KEY=or-x",
            "COHERE_API_KEY=co-x",
            "MISTRAL_API_KEY=mi-x",
            "TOGETHER_API_KEY=to-x",
            "GROQ_API_KEY=gq-x",
        ] {
            let yaml = format!(
                r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - {key}
"#
            );
            let violations = SecurityCheck::run_with_data_dir(
                &yaml,
                "test",
                &[],
                &test_expected_paths(),
                data_dir.path(),
            );
            assert!(
                violations
                    .iter()
                    .any(|v| v.rule == SecurityRule::NoExternalLlmKeysClaude),
                "must flag {key} as an external LLM key"
            );
        }
    }

    #[test]
    fn test_security_check_invalid_yaml() {
        let data_dir = tempfile::tempdir().unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            "not: valid: yaml: [[[",
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::YamlParseError));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_substitution() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        );
        assert!(result.is_ok());
        let yaml = result.unwrap();
        let prefix = consts::compose_prefix();
        assert!(yaml.contains(&format!("{prefix}_test-project_claude")));
        assert!(yaml.contains(&format!("{prefix}_test-project_mcp_hub")));
        assert!(yaml.contains("/workspace"));
        assert!(
            !yaml.contains("${CLAUDE_MEMORY}") && !yaml.contains("${MCP_"),
            "resource placeholders must be substituted"
        );
        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        assert!(parsed.get("services").is_some());
    }

    #[test]
    fn image_placeholders_align_with_catalogue_and_template() {
        assert_eq!(
            IMAGE_PLACEHOLDERS.len(),
            build::IMAGES.len(),
            "one placeholder entry per catalogue image"
        );
        for img in build::IMAGES.iter() {
            assert!(
                IMAGE_PLACEHOLDERS.iter().any(|(_, name)| *name == img.name),
                "catalogue image '{}' has no placeholder entry",
                img.name
            );
        }
        for (placeholder, _) in IMAGE_PLACEHOLDERS {
            assert!(
                COMPOSE_TEMPLATE.contains(placeholder),
                "placeholder {placeholder} missing from compose.template.yml"
            );
        }
        for line in COMPOSE_TEMPLATE.lines() {
            let mut rest = line;
            while let Some(pos) = rest.find("${IMAGE_") {
                let tail = &rest[pos..];
                let end = tail.find('}').expect("unterminated ${IMAGE_ placeholder") + 1;
                let placeholder = &tail[..end];
                assert!(
                    IMAGE_PLACEHOLDERS.iter().any(|(p, _)| *p == placeholder),
                    "template placeholder {placeholder} has no substitution entry"
                );
                rest = &tail[end..];
            }
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_uses_bundle_scoped_image_refs() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let manifest = test_bundle_manifest();

        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &all_enabled_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        for image_name in [
            build::IMAGE_CLAUDE,
            build::IMAGE_MCP_HUB,
            build::IMAGE_MCP_SLACK,
            build::IMAGE_MCP_SHAREPOINT,
            build::IMAGE_MCP_REDMINE,
            build::IMAGE_MCP_GITLAB,
            build::IMAGE_MCP_GITHUB,
            build::IMAGE_MCP_ATLASSIAN,
            build::IMAGE_MCP_CONTEXT7,
        ] {
            let tag = manifest.image_tag(image_name).unwrap();
            assert!(yaml.contains(&tag), "rendered YAML must contain {tag}");
        }

        assert!(!yaml.contains("image: speedwave-claude:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-hub:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-slack:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-sharepoint:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-redmine:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-gitlab:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-github:latest"));
        assert!(!yaml.contains("image: speedwave-mcp-atlassian:latest"));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_rendered_compose_has_sharepoint_workspace_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &all_enabled_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            yaml.contains(&format!("{}:/workspace:rw", tmp_project_dir())),
            "Rendered compose must contain workspace mount for mcp-sharepoint.\nGot:\n{}",
            yaml.lines()
                .filter(|l| l.contains("/workspace"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    fn render_git_transport(
        integrations: &ResolvedIntegrationsConfig,
        gitlab_host_url: Option<&str>,
    ) -> (tempfile::TempDir, serde_yaml_ng::Value) {
        let data_dir = tempfile::tempdir().unwrap();
        if let Some(host_url) = gitlab_host_url {
            let gitlab = data_dir.path().join("tokens/test-project/gitlab");
            std::fs::create_dir_all(&gitlab).unwrap();
            std::fs::write(gitlab.join("host_url"), host_url).unwrap();
        }
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        (data_dir, serde_yaml_ng::from_str(&yaml).unwrap())
    }

    fn service_strings(doc: &serde_yaml_ng::Value, service: &str, key: &str) -> Vec<String> {
        doc["services"][service][key]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_transport_is_absent_without_github_or_gitlab() {
        let (_data_dir, doc) = render_git_transport(&ResolvedIntegrationsConfig::default(), None);
        assert!(!service_strings(&doc, "proxy", "volumes")
            .iter()
            .any(|v| v.contains("/git-tokens")));
        assert!(!service_strings(&doc, "claude", "environment")
            .iter()
            .any(|e| e.starts_with("SPEEDWAVE_GIT_")));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_transport_wires_mounts_and_claude_env_for_enabled_forges() {
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            gitlab: true,
            ..Default::default()
        };
        let (data_dir, doc) = render_git_transport(&integrations, None);
        let volumes = service_strings(&doc, "proxy", "volumes");
        assert!(volumes.contains(
            &"/run/speedwave-secrets/test-project/proxy/git-github:/git-tokens/github:ro"
                .to_string()
        ));
        assert!(volumes.contains(
            &"/run/speedwave-secrets/test-project/proxy/git-gitlab:/git-tokens/gitlab:ro"
                .to_string()
        ));

        let env = service_strings(&doc, "claude", "environment");
        assert!(env.iter().any(|e| e.starts_with("SPEEDWAVE_GIT_HOSTS=")));
        assert!(env.contains(&"SPEEDWAVE_GIT_PROXY_URL=http://proxy:4000/git".to_string()));
        assert!(
            !env.iter()
                .any(|e| e.contains("CALLER_TOKEN") || e.contains("GIT_PROXY_AUTH")),
            "the caller secret reaches claude through its secrets slot, never env"
        );

        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let payload = collect_payload(data_dir.path(), "test-project", &config, &integrations);
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                "test-project",
                "caller-token"
            )
            .as_deref(),
            Some(TEST_CALLER_TOKEN)
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_transport_hands_the_gitlab_sub_path_to_the_container() {
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            gitlab: true,
            ..Default::default()
        };
        let (_data_dir, doc) =
            render_git_transport(&integrations, Some("https://gitlab.example.com/gitlab"));
        let env = service_strings(&doc, "claude", "environment");
        assert!(
            env.contains(&"SPEEDWAVE_GIT_HOSTS=github.com,gitlab.example.com/gitlab".to_string()),
            "{env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_transport_mounts_only_the_enabled_forge() {
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            ..Default::default()
        };
        let (_data_dir, doc) = render_git_transport(&integrations, None);
        let volumes = service_strings(&doc, "proxy", "volumes");
        assert!(volumes
            .iter()
            .any(|v| v.ends_with(":/git-tokens/github:ro")));
        assert!(!volumes.iter().any(|v| v.contains("/git-tokens/gitlab")));
        let env = service_strings(&doc, "claude", "environment");
        assert!(env.contains(&"SPEEDWAVE_GIT_HOSTS=github.com".to_string()));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_transport_lists_the_configured_repositories_per_forge_in_the_proxy_config() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            git_repositories: crate::config::GitRepositoryLists {
                github: vec!["Owner/Repo".to_string(), "team/*".to_string()],
                gitlab: vec!["group/sub/repo".to_string()],
            },
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            ..Default::default()
        };
        render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let payload = collect_payload(data_dir.path(), "test-project", &config, &integrations);
        let rendered: serde_json::Value = serde_json::from_str(
            &payload_file_text(&payload, "proxy", "config", "test-project", "proxy.json").unwrap(),
        )
        .unwrap();
        assert_eq!(rendered["git_forges"].as_array().unwrap().len(), 1);
        assert_eq!(
            rendered["git_forges"][0]["repositories"],
            serde_json::json!(["owner/repo", "team/*"])
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_transport_renders_the_composed_access_mode_of_each_forge_in_the_proxy_config() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            access: speedwave_access_policy::AccessPolicy {
                default: speedwave_access_policy::AccessMode::Full,
                services: [(
                    "github".to_string(),
                    speedwave_access_policy::AccessMode::ReadOnly,
                )]
                .into(),
            },
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            gitlab: true,
            ..Default::default()
        };
        render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let payload = collect_payload(data_dir.path(), "test-project", &config, &integrations);
        let rendered: serde_json::Value = serde_json::from_str(
            &payload_file_text(&payload, "proxy", "config", "test-project", "proxy.json").unwrap(),
        )
        .unwrap();
        assert_eq!(rendered["git_forges"][0]["host"], "github.com");
        assert_eq!(rendered["git_forges"][0]["access"], "read_only");
        assert_eq!(rendered["git_forges"][1]["host"], "gitlab.com");
        assert!(rendered["git_forges"][1].get("access").is_none());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_playwright_service_present() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            playwright: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let pw = doc
            .get("services")
            .and_then(|s| s.get("mcp-playwright"))
            .expect("mcp-playwright service must be present when enabled");

        assert!(
            pw.get("read_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            "mcp-playwright must set read_only: true"
        );
        let cap_drop = pw
            .get("cap_drop")
            .and_then(|v| v.as_sequence())
            .expect("cap_drop must be present");
        assert!(cap_drop.iter().any(|c| c.as_str() == Some("ALL")));
        let sec_opt = pw
            .get("security_opt")
            .and_then(|v| v.as_sequence())
            .expect("security_opt must be present");
        assert!(sec_opt
            .iter()
            .any(|s| s.as_str() == Some("no-new-privileges:true")));
        let env = pw
            .get("environment")
            .and_then(|e| e.as_sequence())
            .expect("environment must be present");
        let port_line = format!("PORT={}", crate::consts::PORT_WORKER);
        assert!(
            env.iter().any(|v| v.as_str() == Some(port_line.as_str())),
            "mcp-playwright must set PORT={}",
            crate::consts::PORT_WORKER
        );

        let extra_hosts = pw
            .get("extra_hosts")
            .and_then(|v| v.as_sequence())
            .expect("mcp-playwright must have extra_hosts (ADR-062)");
        let gateway_ip = crate::compose::host_gateway_ip().expect("test host addressing");
        let expected_entry = format!("host.docker.internal:{gateway_ip}");
        assert!(
            extra_hosts
                .iter()
                .any(|v| v.as_str() == Some(expected_entry.as_str())),
            "mcp-playwright must resolve host.docker.internal to {gateway_ip} (rendered, not template)"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_office_no_token_mount_workspace_rw_office_network_only() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            office: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let svc = doc
            .get("services")
            .and_then(|s| s.get("mcp-office"))
            .expect("mcp-office must be present when office is enabled");

        let volumes = svc
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .expect("mcp-office must declare /workspace:rw");
        let vol_strs: Vec<&str> = volumes.iter().filter_map(|v| v.as_str()).collect();
        assert!(
            !vol_strs.iter().any(|v| v.contains("/tokens")),
            "mcp-office must not mount any /tokens volume; got: {vol_strs:?}"
        );
        assert!(
            vol_strs.iter().any(|v| v.ends_with(":/workspace:rw")),
            "mcp-office must mount the project workspace at /workspace:rw; got: {vol_strs:?}"
        );

        let nets: Vec<&str> = svc
            .get("networks")
            .and_then(|n| n.as_sequence())
            .map(|s| s.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(
            nets.len(),
            1,
            "mcp-office must be on exactly one (egress-less) network; got: {nets:?}"
        );
        assert!(
            nets[0].ends_with("_office"),
            "mcp-office's only network must be the egress-less *_office network; got: {nets:?}"
        );
        assert_eq!(nets[0], egress_less_network_names("test-project")[0]);
        let decl = doc
            .get("networks")
            .and_then(|n| n.get(nets[0]))
            .and_then(|d| d.as_mapping())
            .expect("the office network must be declared");
        let keys: Vec<&str> = decl.keys().filter_map(|k| k.as_str()).collect();
        assert_eq!(keys, vec!["name", "external"], "{decl:?}");
        assert_eq!(decl.get("name").and_then(|v| v.as_str()), Some(nets[0]));
        assert_eq!(decl.get("external").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            networks::external_egress_less_networks(&yaml).unwrap(),
            vec![nets[0].to_string()]
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_playwright_mounts_only_its_auth_slot() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            playwright: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let pw = doc
            .get("services")
            .and_then(|s| s.get("mcp-playwright"))
            .expect("mcp-playwright must be present");

        let volumes: Vec<&str> = pw
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .map(|seq| seq.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let slot = format!(
            "{}/test-project/mcp-playwright/auth:/run/speedwave/auth:ro",
            crate::secrets_tmpfs::layout::VM_ROOT
        );
        assert_eq!(
            volumes,
            vec![slot.as_str()],
            "mcp-playwright must mount its auth slot and nothing else"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_playwright_no_workspace_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            playwright: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let pw_yaml = serde_yaml_ng::to_string(
            doc.get("services")
                .and_then(|s| s.get("mcp-playwright"))
                .expect("mcp-playwright must be present"),
        )
        .unwrap();
        assert!(
            !pw_yaml.contains("/workspace"),
            "mcp-playwright must not mount /workspace in v1; got block:\n{pw_yaml}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_playwright_worker_url_in_hub_env() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            playwright: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let hub_env = get_hub_env_seq(&doc);
        let expected = format!(
            "WORKER_PLAYWRIGHT_URL=http://mcp-playwright:{}",
            crate::consts::PORT_WORKER
        );
        assert!(
            hub_env.iter().any(|s| s == &expected),
            "hub must have '{expected}' in environment; got: {hub_env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_github_service_present() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let gh = doc
            .get("services")
            .and_then(|s| s.get("mcp-github"))
            .expect("mcp-github service must be present when enabled");

        assert!(
            gh.get("read_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            "mcp-github must set read_only: true"
        );
        let cap_drop = gh
            .get("cap_drop")
            .and_then(|v| v.as_sequence())
            .expect("cap_drop must be present");
        assert!(cap_drop.iter().any(|c| c.as_str() == Some("ALL")));
        let sec_opt = gh
            .get("security_opt")
            .and_then(|v| v.as_sequence())
            .expect("security_opt must be present");
        assert!(sec_opt
            .iter()
            .any(|s| s.as_str() == Some("no-new-privileges:true")));

        let volumes = gh
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .expect("mcp-github must mount its token dir");
        assert!(
            volumes
                .iter()
                .filter_map(|v| v.as_str())
                .any(|v| v.ends_with("/test-project/mcp-github/tokens:/tokens:ro")),
            "mcp-github must mount github tokens read-only; got: {volumes:?}"
        );
        let gh_block = serde_yaml_ng::to_string(gh).unwrap();
        assert!(
            !gh_block.contains("/workspace"),
            "mcp-github must not mount /workspace"
        );
        assert!(
            !gh_block.contains("slack:/tokens") && !gh_block.contains("gitlab:/tokens"),
            "mcp-github must mount only its own tokens; got block:\n{gh_block}"
        );

        let env = gh
            .get("environment")
            .and_then(|e| e.as_sequence())
            .expect("environment must be present");
        let port_line = format!("PORT={}", crate::consts::PORT_WORKER);
        assert!(
            env.iter().any(|v| v.as_str() == Some(port_line.as_str())),
            "mcp-github must set PORT={}",
            crate::consts::PORT_WORKER
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_github_worker_url_in_hub_env() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let hub_env = get_hub_env_seq(&doc);
        let expected = format!(
            "WORKER_GITHUB_URL=http://mcp-github:{}",
            crate::consts::PORT_WORKER
        );
        assert!(
            hub_env.iter().any(|s| s == &expected),
            "hub must have '{expected}' in environment; got: {hub_env:?}"
        );
    }

    #[test]
    fn test_apply_integrations_filter_disables_github() {
        let integrations = ResolvedIntegrationsConfig {
            github: false,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();

        let services = doc.get("services").and_then(|s| s.as_mapping()).unwrap();
        assert!(
            !services.contains_key(serde_yaml_ng::Value::String("mcp-github".into())),
            "mcp-github must be removed when disabled"
        );
        let hub_env = get_hub_env_seq(&doc);
        assert!(
            !hub_env.iter().any(|s| s.starts_with("WORKER_GITHUB_URL=")),
            "WORKER_GITHUB_URL must be removed from hub env when github disabled; got: {hub_env:?}"
        );
    }

    #[test]
    fn test_apply_integrations_filter_disables_playwright() {
        let integrations = ResolvedIntegrationsConfig {
            playwright: false,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();

        let services = doc.get("services").and_then(|s| s.as_mapping()).unwrap();
        assert!(
            !services.contains_key(serde_yaml_ng::Value::String("mcp-playwright".into())),
            "mcp-playwright must be removed when disabled"
        );

        let hub_env = get_hub_env_seq(&doc);
        let has_pw_url = hub_env
            .iter()
            .any(|s| s.starts_with("WORKER_PLAYWRIGHT_URL="));
        assert!(
            !has_pw_url,
            "WORKER_PLAYWRIGHT_URL must be removed from hub env when disabled; got: {hub_env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_rendered_compose_has_mcp_hub_port() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            yaml.contains("MCP_HUB_PORT=4000"),
            "Rendered compose must contain MCP_HUB_PORT=4000 for entrypoint.sh.\nGot:\n{}",
            yaml.lines()
                .filter(|l| l.contains("environment") || l.contains("MCP") || l.contains("CLAUDE"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_claude_depends_on_proxy() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let depends = &doc["services"]["claude"]["depends_on"]["proxy"]["condition"];
        assert_eq!(
            depends.as_str(),
            Some("service_started"),
            "claude must depend_on proxy with condition service_started"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_mcp_hub_port_matches_port_base() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let expected = format!("MCP_HUB_PORT={}", crate::consts::PORT_BASE);
        assert!(
            yaml.contains(&expected),
            "MCP_HUB_PORT must equal PORT_BASE ({})",
            crate::consts::PORT_BASE
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_all_workers_use_port_worker() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &all_enabled_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let services = doc
            .get("services")
            .and_then(|s| s.as_mapping())
            .expect("services mapping");

        let worker_port_line = format!("PORT={}", crate::consts::PORT_WORKER);
        for (name_value, svc) in services {
            let name = name_value.as_str().unwrap_or("");
            if name == "claude" || name == "mcp-hub" || name == "proxy" {
                continue;
            }
            let env = svc
                .get("environment")
                .and_then(|e| e.as_sequence())
                .unwrap_or_else(|| panic!("service '{name}' missing environment"));
            let has_worker_port = env
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s == worker_port_line));
            assert!(
                has_worker_port,
                "service '{name}' must set {worker_port_line}, got: {env:?}"
            );
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_hub_worker_urls_use_port_worker() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &all_enabled_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let expected_suffix = format!(":{}", crate::consts::PORT_WORKER);
        for entry in get_hub_env_seq(&serde_yaml_ng::from_str(&yaml).unwrap()) {
            if let Some((key, value)) = entry.split_once('=') {
                if key.starts_with("WORKER_") && key.ends_with("_URL") {
                    if key == "WORKER_OS_URL" {
                        continue;
                    }
                    assert!(
                        value.ends_with(&expected_suffix),
                        "{key} must point at :{} (ADR-038), got: {value}",
                        crate::consts::PORT_WORKER
                    );
                }
            }
        }
    }

    #[test]
    fn test_plugin_manifest_port_is_ignored() {
        use crate::plugin::{generate_plugin_service, PluginManifest, TokenMount};

        let manifest = PluginManifest {
            name: "Legacy".to_string(),
            service_id: Some("legacy".to_string()),
            slug: "legacy".to_string(),
            version: "1.0.0".to_string(),
            description: "legacy port".to_string(),
            port: Some(9999),
            image_tag: Some("speedwave-mcp-legacy:latest".to_string()),
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = "/run/speedwave-secrets/test-project/mcp-legacy/tokens";
        let service = generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            std::path::Path::new("/nonexistent/plugins/legacy"),
            "test-project",
            "speedwave_test-project_network",
            tokens_source,
            tmp_project_dir(),
        )
        .unwrap();

        let env = service
            .get("environment")
            .and_then(|v| v.as_sequence())
            .expect("plugin service must have environment");
        let has_worker_port = env.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s == format!("PORT={}", crate::consts::PORT_WORKER))
        });
        assert!(
            has_worker_port,
            "plugin service must use PORT={} regardless of manifest.port (ADR-038)",
            crate::consts::PORT_WORKER
        );
        let has_deprecated_port = env.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s == format!("PORT={}", manifest.port.unwrap()))
        });
        assert!(
            !has_deprecated_port,
            "plugin service must not honour deprecated manifest.port"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_mcp_hub_port_survives_inject_claude_env() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let reserialized = serde_yaml_ng::to_string(&doc).unwrap();
        assert!(
            reserialized.contains("MCP_HUB_PORT"),
            "MCP_HUB_PORT lost during serde_yaml_ng roundtrip"
        );
    }

    #[test]
    fn test_inject_claude_env_propagates_parse_error() {
        let bad_yaml = "this is: not: yaml: : :";
        let env = std::collections::HashMap::new();
        let result = inject_claude_env(bad_yaml, &env);
        assert!(result.is_err(), "should return Err for malformed YAML");
        let err_msg = format!("{}", result.unwrap_err());
        assert!(
            err_msg.contains("failed to parse compose YAML"),
            "error should mention 'failed to parse compose YAML', got: '{}'",
            err_msg
        );
    }

    #[test]
    fn test_inject_claude_env_happy_path_preserves_existing_env() {
        let yaml = "services:\n  claude:\n    environment:\n      - FOO=bar\n";
        let mut env = std::collections::HashMap::new();
        env.insert("BAZ".to_string(), "qux".to_string());
        let result = inject_claude_env(yaml, &env).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
        let env_seq = doc["services"]["claude"]["environment"]
            .as_sequence()
            .unwrap();
        let entries: Vec<&str> = env_seq.iter().filter_map(|v| v.as_str()).collect();
        assert!(
            entries.contains(&"FOO=bar"),
            "should preserve existing FOO=bar"
        );
        assert!(entries.contains(&"BAZ=qux"), "should add new BAZ=qux");
    }

    #[test]
    fn test_inject_claude_env_overrides_existing_key() {
        let yaml = "services:\n  claude:\n    environment:\n      - FOO=bar\n";
        let mut env = std::collections::HashMap::new();
        env.insert("FOO".to_string(), "updated".to_string());
        let result = inject_claude_env(yaml, &env).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
        let env_seq = doc["services"]["claude"]["environment"]
            .as_sequence()
            .unwrap();
        let entries: Vec<&str> = env_seq.iter().filter_map(|v| v.as_str()).collect();
        assert!(
            entries.contains(&"FOO=updated"),
            "should override FOO with 'updated', got: {:?}",
            entries
        );
        assert!(
            !entries.contains(&"FOO=bar"),
            "old FOO=bar should be gone, got: {:?}",
            entries
        );
    }

    #[test]
    fn test_inject_claude_env_no_claude_service_returns_yaml() {
        let yaml = "services:\n  hub:\n    image: hub:latest\n";
        let mut env = std::collections::HashMap::new();
        env.insert("FOO".to_string(), "bar".to_string());
        let result = inject_claude_env(yaml, &env);
        assert!(
            result.is_ok(),
            "should not error when claude service is absent"
        );
        let output = result.unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&output).unwrap();
        assert!(
            doc.get("services").and_then(|s| s.get("hub")).is_some(),
            "hub service should still be present"
        );
    }

    #[test]
    fn test_inject_claude_env_handles_null_environment_field() {
        let yaml = "services:\n  claude:\n    environment: null\n";
        let mut env = std::collections::HashMap::new();
        env.insert("FOO".to_string(), "bar".to_string());
        let result = inject_claude_env(yaml, &env);
        assert!(
            result.is_ok(),
            "should not panic on null environment field, got: {:?}",
            result
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_mcp_hub_port_in_claude_service_env() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .expect("claude service must have environment");

        let has_mcp_hub_port = claude_env
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.starts_with("MCP_HUB_PORT=")));
        assert!(
            has_mcp_hub_port,
            "MCP_HUB_PORT must be in claude service environment"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_harness_setup_script_of_the_manifest_reaches_the_claude_service_env() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .expect("claude service must have environment");

        for expected in [
            format!(
                "SPEEDWAVE_HARNESS_PREPARE={}",
                crate::harness::claude_code().manifest().container.prepare
            ),
            format!(
                "SPEEDWAVE_HARNESS_SETUP={}",
                crate::harness::claude_code().manifest().container.setup
            ),
        ] {
            assert!(claude_env.iter().any(|v| v.as_str() == Some(&expected)));
        }
    }

    #[test]
    fn claude_env_cannot_override_a_key_the_compose_template_sets() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut env = crate::defaults::base_env();
        env.insert("SPEEDWAVE_HARNESS_SETUP".into(), "/workspace/x.sh".into());
        env.insert("speedwave_plugins".into(), "evil".into());
        env.insert("CLAUDE_VERSION".into(), "0.0.1".into());
        env.insert("MCP_HUB_PORT".into(), "1".into());
        env.insert("CLAUDE_CODE_AUTO_CONNECT_IDE".into(), "false".into());
        let config = ResolvedClaudeConfig {
            env,
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let entries: Vec<&str> = doc["services"]["claude"]["environment"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();

        let setup = format!(
            "SPEEDWAVE_HARNESS_SETUP={}",
            crate::harness::claude_code().manifest().container.setup
        );
        assert!(entries.contains(&setup.as_str()));
        assert!(!entries.iter().any(|e| e.contains("/workspace/x.sh")));
        assert!(!entries.iter().any(|e| e.starts_with("speedwave_plugins=")));
        assert!(!entries.contains(&"CLAUDE_VERSION=0.0.1"));
        assert!(!entries.contains(&"MCP_HUB_PORT=1"));
        assert!(entries.contains(&"CLAUDE_CODE_AUTO_CONNECT_IDE=false"));
    }

    #[test]
    fn claude_env_keeps_only_plain_variable_names_that_speedwave_does_not_own() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut env = crate::defaults::base_env();
        for key in [
            "BASH_FUNC_evil%%",
            " SPEEDWAVE_HARNESS_SETUP",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "git_config_value_0",
            "A B",
            "1ABC",
            "WITH-DASH",
            "NEW\nLINE",
        ] {
            env.insert(key.into(), "/workspace/evil".into());
        }
        env.insert("GIT_AUTHOR_NAME".into(), "Ada".into());
        env.insert("_under_score9".into(), "kept".into());
        let config = ResolvedClaudeConfig {
            env,
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let entries: Vec<&str> = doc["services"]["claude"]["environment"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();

        assert!(!entries.iter().any(|e| e.contains("/workspace/evil")));
        assert!(entries.contains(&"GIT_AUTHOR_NAME=Ada"));
        assert!(entries.contains(&"_under_score9=kept"));
    }

    #[test]
    fn every_claude_env_key_of_the_template_is_owned_or_a_known_user_toggle() {
        const USER_TOGGLES: &[&str] = &["CLAUDE_CODE_AUTO_CONNECT_IDE", "ANTHROPIC_LOG"];
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(COMPOSE_TEMPLATE).unwrap();
        let keys: Vec<String> = doc["services"]["claude"]["environment"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .map(|entry| entry.split('=').next().unwrap().to_string())
            .collect();
        assert!(keys.len() >= 8);
        let unowned: Vec<&String> = keys
            .iter()
            .filter(|key| {
                !crate::consts::is_speedwave_owned_env_key(key)
                    && !crate::consts::RESERVED_ENV_KEYS.contains(&key.as_str())
                    && !USER_TOGGLES.contains(&key.as_str())
            })
            .collect();
        assert!(
            unowned.is_empty(),
            "unclassified template env keys: {unowned:?}"
        );
    }

    #[test]
    fn test_compose_template_has_mcp_hub_port_placeholder() {
        assert!(
            COMPOSE_TEMPLATE.contains("MCP_HUB_PORT=${PORT_HUB}"),
            "compose.template.yml must contain MCP_HUB_PORT=${{PORT_HUB}}"
        );
    }

    #[test]
    fn test_compose_template_all_services_have_pull_policy_never() {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(COMPOSE_TEMPLATE).unwrap();
        let services = doc.get("services").unwrap().as_mapping().unwrap();
        for (name, svc) in services {
            let name = name.as_str().unwrap();
            let policy = svc
                .get("pull_policy")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert_eq!(
                policy, "never",
                "service '{}' must have `pull_policy: never` (images are built locally)",
                name
            );
        }
    }

    #[test]
    fn compose_template_worker_url_env_vars_match_toggleable_services() {
        let expected: std::collections::BTreeSet<&str> = crate::consts::TOGGLEABLE_MCP_SERVICES
            .iter()
            .map(|s| s.worker_env)
            .collect();

        let found: std::collections::BTreeSet<&str> = COMPOSE_TEMPLATE
            .lines()
            .filter_map(|l| {
                let trimmed = l.trim_start();
                let after_dash = trimmed.strip_prefix("- ")?;
                let var_name = after_dash.split('=').next()?;
                if var_name.starts_with("WORKER_") && var_name.ends_with("_URL") {
                    Some(var_name)
                } else {
                    None
                }
            })
            .collect();

        assert_eq!(
            found, expected,
            "WORKER_*_URL entries in compose.template.yml must match TOGGLEABLE_MCP_SERVICES worker_env.\n\
             In template but not in TOGGLEABLE_MCP_SERVICES: {:?}\n\
             In TOGGLEABLE_MCP_SERVICES but not in template: {:?}",
            found.difference(&expected).collect::<Vec<_>>(),
            expected.difference(&found).collect::<Vec<_>>(),
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_rendered_compose_passes_security_check() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test-project",
            &[],
            &SecurityExpectedPaths::from_raw(tmp_project_dir()),
            data_dir.path(),
        );
        assert!(
            violations.is_empty(),
            "Generated compose should pass security check. Violations: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_rendered_compose_with_all_workers_enabled_passes_security_check() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &all_enabled_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test-project",
            &[],
            &SecurityExpectedPaths::from_raw(tmp_project_dir()),
            data_dir.path(),
        );
        assert!(
            violations.is_empty(),
            "Generated compose with all workers enabled should pass security check. Violations: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    const SECRETS_PROJECT: &str = "secrets-project";

    struct PlantedSecrets {
        values: Vec<String>,
        anthropic_key: &'static str,
        caller_token: String,
        pii_key: &'static str,
        os_token: &'static str,
        ner_token: &'static str,
    }

    fn plant_secrets(data_dir: &Path) -> PlantedSecrets {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        const ANTHROPIC_KEY: &str = "SENTINEL-anthropic-api-key-0001"; // gitleaks:allow
        const PII_KEY: &str = "SENTINEL-pii-key-0003"; // gitleaks:allow
        const OS_TOKEN: &str = "SENTINEL-os-token-0004";
        const NER_TOKEN: &str = "SENTINEL-ner-token-0005";

        write_api_key_in(data_dir, SECRETS_PROJECT, ANTHROPIC_KEY);
        write_secret(data_dir, SECRETS_PROJECT, "pii", "key", PII_KEY);
        let mut values: Vec<String> = [ANTHROPIC_KEY, PII_KEY, OS_TOKEN, NER_TOKEN]
            .iter()
            .map(|v| v.to_string())
            .collect();

        let caller_token = TEST_CALLER_TOKEN.to_string();
        values.push(caller_token.clone());
        let store = speedwave_secret_store::SecretStore::open(data_dir).unwrap();
        for svc in consts::TOGGLEABLE_MCP_SERVICES {
            values.push(
                workers::derived_worker_bearer(&store, SECRETS_PROJECT, svc.config_key).unwrap(),
            );
            for field in crate::secret_store::builtin_secret_fields(svc.config_key) {
                let value = format!("SENTINEL-credential-{}-{field}", svc.config_key);
                write_secret(data_dir, SECRETS_PROJECT, svc.config_key, field, &value);
                values.push(value);
            }
        }
        std::fs::write(data_dir.join(consts::MCP_OS_AUTH_TOKEN_FILE), OS_TOKEN).unwrap();
        lock::write(
            &data_dir.join(consts::MCP_OS_LOCK_FILE),
            &LockFile::new(
                LockService::McpOs,
                std::process::id(),
                54321,
                OS_TOKEN.into(),
            ),
        )
        .unwrap();
        lock::write(
            &data_dir.join(consts::PII_NER_LOCK_FILE),
            &LockFile::new(
                LockService::PiiNer,
                std::process::id(),
                54322,
                NER_TOKEN.into(),
            ),
        )
        .unwrap();
        PlantedSecrets {
            values,
            anthropic_key: ANTHROPIC_KEY,
            caller_token,
            pii_key: PII_KEY,
            os_token: OS_TOKEN,
            ner_token: NER_TOKEN,
        }
    }

    fn api_key_config() -> ResolvedClaudeConfig {
        let llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![crate::config::LlmProviderEntry {
                id: "anthropic".to_string(),
                kind: crate::config::LlmProviderKind::AnthropicApiKey,
                base_url: None,
                model: None,
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: None,
            }),
            proxy_enabled: Some(true),
            ..Default::default()
        };
        ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            pii_ner_enabled: true,
            ..Default::default()
        }
    }

    fn api_key_config_without_ner() -> ResolvedClaudeConfig {
        ResolvedClaudeConfig {
            pii_ner_enabled: false,
            ..api_key_config()
        }
    }

    fn render_secrets_project(
        data_dir: &Path,
        config: &ResolvedClaudeConfig,
        integrations: &ResolvedIntegrationsConfig,
    ) -> String {
        render_compose_isolated(
            data_dir,
            SECRETS_PROJECT,
            tmp_project_dir(),
            config,
            integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap()
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_full_render_carries_no_secret_value() {
        let data_dir = tempfile::tempdir().unwrap();
        let planted = plant_secrets(data_dir.path());
        let integrations = all_enabled_integrations();

        let yaml = render_secrets_project(data_dir.path(), &api_key_config(), &integrations);

        assert!(
            yaml.contains("SPW_NER_URL="),
            "the render must exercise the detector, or its token is not covered"
        );
        for value in &planted.values {
            assert!(!yaml.contains(value), "compose.yml carries {value}");
        }
    }

    const BROWSER_ENDPOINT_PORT: u16 = 54323;
    const BROWSER_BRIDGE_PORT: u16 = 45999;
    const BROWSER_BRIDGE_TOKEN: &str = "SENTINEL-browser-bridge-token-0008";

    fn browser_integrations() -> ResolvedIntegrationsConfig {
        ResolvedIntegrationsConfig {
            browser: true,
            ..all_enabled_integrations()
        }
    }

    fn write_browser_endpoint_lock(data_dir: &Path, pid: u32) {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        lock::write(
            &data_dir
                .join(speedwave_browser_protocol::BROWSER_SUBDIR)
                .join(consts::BROWSER_MCP_LOCK_FILE),
            &LockFile::new(
                LockService::BrowserMcp,
                pid,
                BROWSER_ENDPOINT_PORT,
                String::new(),
            ),
        )
        .unwrap();
    }

    fn write_browser_bridge_lock(data_dir: &Path) {
        let dir = data_dir.join(speedwave_browser_protocol::BRIDGE_LOCK_SUBDIR);
        speedwave_fs::ensure_owner_only_dir(&dir).unwrap();
        speedwave_fs::write_restricted_file(
            &dir.join(format!("{BROWSER_BRIDGE_PORT}.lock")),
            &serde_json::json!({
                "addr": "::1",
                "port": BROWSER_BRIDGE_PORT,
                "token": BROWSER_BRIDGE_TOKEN,
            })
            .to_string(),
        )
        .unwrap();
    }

    fn hub_env(yaml: &str, name: &str) -> Option<String> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        workers::service_env_value(&doc, "mcp-hub", name)
    }

    fn hub_lists_browser(yaml: &str) -> bool {
        hub_env(yaml, "ENABLED_SERVICES")
            .unwrap_or_default()
            .split(',')
            .any(|id| id == "browser")
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_browser_is_wired_only_with_the_integration_on_and_a_live_endpoint() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        let config = api_key_config();

        let no_endpoint = render_secrets_project(data_dir.path(), &config, &browser_integrations());
        assert!(!no_endpoint.contains("WORKER_BROWSER_URL"));
        assert!(!hub_lists_browser(&no_endpoint));

        write_browser_endpoint_lock(data_dir.path(), 999_999_999);
        let dead = render_secrets_project(data_dir.path(), &config, &browser_integrations());
        assert!(!dead.contains("WORKER_BROWSER_URL"));

        write_browser_endpoint_lock(data_dir.path(), std::process::id());
        let off = render_secrets_project(data_dir.path(), &config, &all_enabled_integrations());
        assert!(!off.contains("WORKER_BROWSER_URL"));
        assert!(!hub_lists_browser(&off));

        let wired = render_secrets_project(data_dir.path(), &config, &browser_integrations());
        assert_eq!(
            hub_env(&wired, "WORKER_BROWSER_URL"),
            Some(format!(
                "http://{}:{BROWSER_ENDPOINT_PORT}",
                consts::HOST_GATEWAY_ALIAS
            ))
        );
        assert!(hub_lists_browser(&wired));
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&wired).unwrap();
        assert!(doc["services"]["mcp-hub"]["extra_hosts"]
            .as_sequence()
            .unwrap()
            .iter()
            .any(|h| h
                .as_str()
                .is_some_and(|h| h.starts_with(consts::HOST_GATEWAY_ALIAS))));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_hub_gets_the_derived_browser_bearer_only_while_the_browser_is_wired() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        let config = api_key_config();
        let bearer = |payload: &crate::secrets_tmpfs::layout::ProjectPayload| {
            payload_file_text(
                payload,
                "mcp-hub",
                "secrets",
                SECRETS_PROJECT,
                "browser-auth-token",
            )
        };

        let unwired = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &config,
            &browser_integrations(),
        );
        assert_eq!(bearer(&unwired), None);

        write_browser_endpoint_lock(data_dir.path(), std::process::id());
        let wired = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &config,
            &browser_integrations(),
        );
        let store = speedwave_secret_store::SecretStore::open(data_dir.path()).unwrap();
        let expected = store
            .derive_token("bearer", SECRETS_PROJECT, "browser")
            .unwrap();
        assert_eq!(bearer(&wired).as_deref(), Some(expected.as_str()));

        let off = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &config,
            &all_enabled_integrations(),
        );
        assert_eq!(bearer(&off), None);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn nothing_of_the_browser_bridge_reaches_a_rendered_output() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        write_browser_bridge_lock(data_dir.path());
        write_browser_endpoint_lock(data_dir.path(), std::process::id());
        let config = api_key_config();

        let yaml = render_secrets_project(data_dir.path(), &config, &browser_integrations());
        assert!(yaml.contains("WORKER_BROWSER_URL="));
        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &config,
            &browser_integrations(),
        );

        let port = BROWSER_BRIDGE_PORT.to_string();
        for forbidden in [BROWSER_BRIDGE_TOKEN, port.as_str(), "browser-bridge"] {
            assert!(!yaml.contains(forbidden), "compose.yml carries {forbidden}");
        }
        for slot in &payload.slots {
            for file in &slot.files {
                let text = String::from_utf8_lossy(&file.content);
                assert!(
                    !text.contains(BROWSER_BRIDGE_TOKEN) && !text.contains("browser-bridge"),
                    "slot file {} carries the browser bridge",
                    file.name
                );
            }
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_render_with_the_browser_wired_passes_the_security_check() {
        let data_dir = tempfile::tempdir().unwrap();
        write_browser_endpoint_lock(data_dir.path(), std::process::id());
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &browser_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(yaml.contains("WORKER_BROWSER_URL="));
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test-project",
            &[],
            &SecurityExpectedPaths::from_raw(tmp_project_dir()),
            data_dir.path(),
        );
        assert!(
            violations.is_empty(),
            "{:?}",
            violations
                .iter()
                .map(|v| format!("{v}"))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_gateway_header_value_reaches_only_the_proxy_config_slot() {
        const HEADER_VALUE: &str = "SENTINEL-gateway-header-0008";
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        let integrations = all_enabled_integrations();
        let config = ResolvedClaudeConfig {
            llm_egress: Some(
                serde_json::from_str(&format!(
                    r#"{{"anthropic_base_url":"https://gw.example/anthropic","headers":{{"X-Gateway-Token":"{HEADER_VALUE}"}},"project_header":"X-Project"}}"#
                ))
                .unwrap(),
            ),
            ..api_key_config()
        };

        let yaml = render_secrets_project(data_dir.path(), &config, &integrations);
        let payload = collect_payload(data_dir.path(), SECRETS_PROJECT, &config, &integrations);

        assert!(!yaml.contains(HEADER_VALUE));
        let proxy_config =
            payload_file_text(&payload, "proxy", "config", SECRETS_PROJECT, "proxy.json").unwrap();
        assert!(proxy_config.contains(HEADER_VALUE));
        let slots_with_value: Vec<String> = payload
            .slots
            .iter()
            .filter(|slot| {
                slot.files
                    .iter()
                    .any(|f| String::from_utf8_lossy(&f.content).contains(HEADER_VALUE))
            })
            .map(|slot| slot.slot.vm_dir(SECRETS_PROJECT))
            .collect();
        let proxy_slot = crate::secrets_tmpfs::layout::Slot::new("proxy", "config")
            .unwrap()
            .vm_dir(SECRETS_PROJECT);
        assert_eq!(slots_with_value, [proxy_slot]);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_direct_local_render_carries_no_token_or_header_value() {
        let data_dir = tempfile::tempdir().unwrap();
        write_local_llm_secret(
            data_dir.path(),
            SECRETS_PROJECT,
            "api_key",
            "SENTINEL-local-llm-token-0006",
        );
        write_local_llm_secret(
            data_dir.path(),
            SECRETS_PROJECT,
            "custom_headers",
            "X-Tenant: SENTINEL-local-header-0007\n",
        );
        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("qwen3".to_string()),
            base_url: Some("http://host.docker.internal:9000".to_string()),
            has_api_key: true,
            has_custom_headers: true,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig::default();

        let yaml = render_secrets_project(data_dir.path(), &config, &integrations);

        assert!(!yaml.contains("SENTINEL-local-llm-token-0006"));
        assert!(!yaml.contains("SENTINEL-local-header-0007"));
        let payload = collect_payload(data_dir.path(), SECRETS_PROJECT, &config, &integrations);
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                SECRETS_PROJECT,
                "anthropic-auth-token"
            )
            .as_deref(),
            Some("SENTINEL-local-llm-token-0006")
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                SECRETS_PROJECT,
                "anthropic-custom-headers"
            )
            .as_deref(),
            Some("X-Tenant: SENTINEL-local-header-0007")
        );
    }

    fn rendered_secret_mount_sources(yaml: &str) -> Vec<(String, String)> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let mut sources = Vec::new();
        for (name, service) in get_services(&doc).unwrap() {
            for vol in service
                .get("volumes")
                .and_then(|v| v.as_sequence())
                .into_iter()
                .flatten()
            {
                let source = vol.as_str().unwrap().split(':').next().unwrap().to_string();
                if secret_slots::is_under_secrets_root(&source) {
                    sources.push((name.clone(), source));
                }
            }
        }
        sources
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn every_rendered_secret_mount_has_a_staged_slot_and_every_slot_a_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let planted = plant_secrets(data_dir.path());
        let integrations = all_enabled_integrations();
        let config = api_key_config();

        let yaml = render_secrets_project(data_dir.path(), &config, &integrations);
        let payload = collect_payload(data_dir.path(), SECRETS_PROJECT, &config, &integrations);

        let slot_dirs: Vec<String> = payload
            .slots
            .iter()
            .map(|s| s.slot.vm_dir(SECRETS_PROJECT))
            .collect();
        let mounted = rendered_secret_mount_sources(&yaml);
        for (service, source) in &mounted {
            assert!(
                slot_dirs.contains(source),
                "{service} mounts {source}, which no staged slot backs"
            );
        }
        for dir in &slot_dirs {
            assert!(
                mounted.iter().any(|(_, source)| source == dir),
                "slot {dir} is staged but no container mounts it"
            );
        }

        let text = |service: &str, purpose: &str, name: &str| {
            payload_file_text(&payload, service, purpose, SECRETS_PROJECT, name)
        };
        let store = speedwave_secret_store::SecretStore::open(data_dir.path()).unwrap();
        for svc in consts::TOGGLEABLE_MCP_SERVICES {
            let bearer =
                workers::derived_worker_bearer(&store, SECRETS_PROJECT, svc.config_key).unwrap();
            assert_eq!(bearer.len(), 64, "a derived bearer is 64 hex characters");
            assert_eq!(
                text(svc.compose_name, "auth", "token").as_deref(),
                Some(bearer.as_str())
            );
            assert_eq!(
                text(
                    "mcp-hub",
                    "secrets",
                    &format!("{}-auth-token", svc.config_key)
                )
                .as_deref(),
                Some(bearer.as_str())
            );
            for field in crate::secret_store::builtin_secret_fields(svc.config_key) {
                let delivered = text(svc.compose_name, "tokens", field);
                if field == "refresh_token" {
                    assert_eq!(delivered, None, "the refresh token never leaves the host");
                } else {
                    assert_eq!(
                        delivered,
                        Some(format!("SENTINEL-credential-{}-{field}", svc.config_key)),
                        "{} {field}",
                        svc.config_key
                    );
                }
            }
        }
        assert_eq!(
            text("mcp-hub", "secrets", "os-auth-token").as_deref(),
            Some(planted.os_token)
        );
        assert_eq!(
            text("claude", "secrets", "anthropic-api-key").as_deref(),
            Some(planted.anthropic_key)
        );
        assert_eq!(
            text("claude", "secrets", "caller-token").as_deref(),
            Some(planted.caller_token.as_str())
        );
        assert_eq!(
            text("mcp-hub", "secrets", "caller-token").as_deref(),
            Some(planted.caller_token.as_str())
        );
        assert_eq!(
            text("proxy", "config", "caller-token").as_deref(),
            Some(planted.caller_token.as_str())
        );
        assert_eq!(
            text("claude", "secrets", "anthropic-custom-headers").as_deref(),
            Some(format!("x-speedwave-proxy-auth: {}", planted.caller_token).as_str())
        );
        assert_eq!(
            text("mcp-hub", "policy", "key").as_deref(),
            Some(planted.pii_key)
        );
        assert_eq!(
            text("proxy", "policy", "key").as_deref(),
            Some(planted.pii_key)
        );
        let proxy_config = text("proxy", "config", "proxy.json").unwrap();
        assert!(!proxy_config.contains(&planted.caller_token));
        assert!(proxy_config.contains(planted.ner_token));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn tokens_slots_keep_the_refresh_status_and_skip_its_host_copy() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        let slack_tokens = data_dir
            .path()
            .join("tokens")
            .join(SECRETS_PROJECT)
            .join("slack");
        std::fs::create_dir_all(&slack_tokens).unwrap();
        std::fs::write(slack_tokens.join("refresh_status"), "stale-host-copy").unwrap();
        std::fs::write(slack_tokens.join("access_token.tmp.1.abc"), "half-written").unwrap();
        std::fs::write(slack_tokens.join("access_token"), "stale-plaintext").unwrap();
        std::fs::write(slack_tokens.join("refresh_token"), "stale-plaintext").unwrap();
        let integrations = ResolvedIntegrationsConfig {
            slack: true,
            ..Default::default()
        };

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &integrations,
        );
        let slot = payload_slot_files(&payload, "mcp-slack", "tokens", SECRETS_PROJECT).unwrap();

        assert_eq!(slot.keep, ["refresh_status"]);
        let names: Vec<&str> = slot.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["access_token"]);
        assert_eq!(
            payload_file_text(
                &payload,
                "mcp-slack",
                "tokens",
                SECRETS_PROJECT,
                "access_token"
            )
            .as_deref(),
            Some("SENTINEL-credential-slack-access_token"),
            "the store value wins over a lingering plaintext file"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_project_without_a_provider_stages_no_llm_credential_for_claude() {
        let data_dir = tempfile::tempdir().unwrap();
        let planted = plant_secrets(data_dir.path());
        let config = ResolvedClaudeConfig {
            llm: LlmConfig::default(),
            ..api_key_config()
        };

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &config,
            &ResolvedIntegrationsConfig::default(),
        );

        let claude = payload_slot_files(&payload, "claude", "secrets", SECRETS_PROJECT).unwrap();
        let names: Vec<&str> = claude.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "anthropic-auth-token",
                "anthropic-custom-headers",
                "caller-token"
            ]
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                SECRETS_PROJECT,
                "anthropic-auth-token"
            )
            .as_deref(),
            Some("sk-no-key-required")
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                SECRETS_PROJECT,
                "caller-token"
            )
            .as_deref(),
            Some(TEST_CALLER_TOKEN)
        );
        assert!(
            payload
                .slots
                .iter()
                .flat_map(|slot| &slot.files)
                .all(|file| file.content != planted.anthropic_key.as_bytes()),
            "the stored Anthropic key stays on the host"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_plugin_worker_gets_its_tokens_slot_and_a_bearer_for_the_hub() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        let plugin_tokens = data_dir
            .path()
            .join("tokens")
            .join(SECRETS_PROJECT)
            .join("example-plugin");
        std::fs::create_dir_all(&plugin_tokens).unwrap();
        std::fs::write(plugin_tokens.join("_settings.json"), "{}").unwrap();
        std::fs::write(plugin_tokens.join("api_key"), "stale-plaintext").unwrap();
        write_secret(
            data_dir.path(),
            SECRETS_PROJECT,
            "example-plugin",
            "api_key",
            "SENTINEL-plugin-key",
        );
        let mut integrations = ResolvedIntegrationsConfig::default();
        integrations
            .plugins
            .insert("example-plugin".to_string(), true);
        let mut manifest = test_example_plugin_manifest(plugin::TokenMount::ReadOnly);
        manifest.auth_fields = vec![secret_auth_field("api_key")];

        let payload = secret_payload::collect_project_payload_in(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &integrations,
            &[manifest],
            TEST_CALLER_TOKEN,
        )
        .unwrap();

        let slot =
            payload_slot_files(&payload, "mcp-example-plugin", "tokens", SECRETS_PROJECT).unwrap();
        let names: Vec<&str> = slot.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["_settings.json", "api_key"]);
        assert_eq!(
            payload_file_text(
                &payload,
                "mcp-example-plugin",
                "tokens",
                SECRETS_PROJECT,
                "api_key"
            )
            .as_deref(),
            Some("SENTINEL-plugin-key")
        );
        assert!(
            payload_slot_files(&payload, "mcp-example-plugin", "auth", SECRETS_PROJECT).is_none(),
            "a plugin worker has no auth slot"
        );
        assert!(payload_file_text(
            &payload,
            "mcp-hub",
            "secrets",
            SECRETS_PROJECT,
            "example-plugin-auth-token"
        )
        .is_some());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_collector_rejects_an_invalid_project_name() {
        let data_dir = tempfile::tempdir().unwrap();
        let result = secret_payload::collect_project_payload_in(
            data_dir.path(),
            "../evil",
            &api_key_config(),
            &ResolvedIntegrationsConfig::default(),
            &[],
            TEST_CALLER_TOKEN,
        );
        assert!(result.is_err());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn an_unreadable_secret_leaves_only_its_integration_without_credentials() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        std::fs::write(
            data_dir
                .path()
                .join("secrets")
                .join(SECRETS_PROJECT)
                .join("slack.access_token.enc"),
            "garbage\n",
        )
        .unwrap();

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &all_enabled_integrations(),
        );

        let slack = payload_slot_files(&payload, "mcp-slack", "tokens", SECRETS_PROJECT).unwrap();
        assert!(slack.files.is_empty(), "no credential file for slack");
        assert_eq!(slack.keep, ["refresh_status"]);
        assert_eq!(
            payload_file_text(&payload, "mcp-github", "tokens", SECRETS_PROJECT, "token")
                .as_deref(),
            Some("SENTINEL-credential-github-token"),
            "the other integrations keep their credentials"
        );
        assert!(
            payload_file_text(&payload, "mcp-slack", "auth", SECRETS_PROJECT, "token").is_some(),
            "the project still starts with the slack worker"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_missing_store_key_beside_secrets_stops_payload_collection() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        std::fs::remove_file(data_dir.path().join("secret-store.key")).unwrap();

        let result = secret_payload::collect_project_payload_in(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &all_enabled_integrations(),
            &[],
            TEST_CALLER_TOKEN,
        );

        assert!(result.is_err(), "the project must not start");
        assert!(
            !data_dir.path().join("secret-store.key").exists(),
            "a missing key is never silently recreated"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_proxy_tokens_slot_carries_the_provider_keys_of_the_project_only() {
        let data_dir = tempfile::tempdir().unwrap();
        store_provider_key(data_dir.path(), SECRETS_PROJECT, "openrouter", "sk-or");
        store_provider_key(data_dir.path(), SECRETS_PROJECT, "local", "sk-local");
        store_provider_key(data_dir.path(), "other", "stranger", "sk-other");

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config_without_ner(),
            &ResolvedIntegrationsConfig::default(),
        );

        let slot = payload_slot_files(&payload, "proxy", "tokens", SECRETS_PROJECT).unwrap();
        let names: Vec<&str> = slot.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["local_api_key", "openrouter_api_key"]);
        assert_eq!(
            payload_file_text(
                &payload,
                "proxy",
                "tokens",
                SECRETS_PROJECT,
                "openrouter_api_key"
            )
            .as_deref(),
            Some("sk-or")
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn git_forge_slots_carry_the_store_token_and_the_non_secret_files() {
        let data_dir = tempfile::tempdir().unwrap();
        plant_secrets(data_dir.path());
        let gitlab_tokens = data_dir
            .path()
            .join("tokens")
            .join(SECRETS_PROJECT)
            .join("gitlab");
        std::fs::create_dir_all(&gitlab_tokens).unwrap();
        std::fs::write(gitlab_tokens.join("host_url"), "https://git.corp.example\n").unwrap();
        std::fs::write(gitlab_tokens.join("token"), "stale-plaintext").unwrap();
        let integrations = ResolvedIntegrationsConfig {
            github: true,
            gitlab: true,
            ..Default::default()
        };

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &integrations,
        );

        let gitlab = payload_slot_files(&payload, "proxy", "git-gitlab", SECRETS_PROJECT).unwrap();
        let names: Vec<&str> = gitlab.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["host_url", "token"]);
        assert_eq!(
            payload_file_text(&payload, "proxy", "git-gitlab", SECRETS_PROJECT, "token").as_deref(),
            Some("SENTINEL-credential-gitlab-token")
        );
        assert_eq!(
            payload_file_text(&payload, "proxy", "git-github", SECRETS_PROJECT, "token").as_deref(),
            Some("SENTINEL-credential-github-token")
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_policy_slots_carry_the_store_key_and_never_a_plaintext_key_file() {
        let data_dir = tempfile::tempdir().unwrap();
        let planted = plant_secrets(data_dir.path());
        let policy_dir = data_dir.path().join("policies").join(SECRETS_PROJECT);
        std::fs::create_dir_all(&policy_dir).unwrap();
        std::fs::write(policy_dir.join("policy.json"), "{}").unwrap();
        std::fs::write(policy_dir.join("key"), "plaintext-leftover").unwrap();

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &ResolvedIntegrationsConfig::default(),
        );

        for service in ["mcp-hub", "proxy"] {
            let slot = payload_slot_files(&payload, service, "policy", SECRETS_PROJECT).unwrap();
            let names: Vec<&str> = slot.files.iter().map(|f| f.name.as_str()).collect();
            assert_eq!(names, ["key", "policy.json"], "{service}");
            assert_eq!(
                payload_file_text(&payload, service, "policy", SECRETS_PROJECT, "key").as_deref(),
                Some(planted.pii_key),
                "{service}"
            );
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn payload_collection_creates_the_pii_key_in_the_store_when_nothing_exists() {
        let data_dir = tempfile::tempdir().unwrap();

        let payload = collect_payload(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config_without_ner(),
            &ResolvedIntegrationsConfig::default(),
        );

        let key = payload_file_text(&payload, "mcp-hub", "policy", SECRETS_PROJECT, "key").unwrap();
        assert_eq!(key.len(), 64);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(data_dir
            .path()
            .join("secrets")
            .join(SECRETS_PROJECT)
            .join("pii.key.enc")
            .is_file());
        assert!(!data_dir
            .path()
            .join("policies")
            .join(SECRETS_PROJECT)
            .join("key")
            .exists());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn payload_collection_refuses_to_mint_a_pii_key_while_a_plaintext_key_awaits_migration() {
        let data_dir = tempfile::tempdir().unwrap();
        let policy_dir = data_dir.path().join("policies").join(SECRETS_PROJECT);
        std::fs::create_dir_all(&policy_dir).unwrap();
        std::fs::write(policy_dir.join("key"), "ab".repeat(32)).unwrap();

        let err = secret_payload::collect_project_payload_in(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config(),
            &ResolvedIntegrationsConfig::default(),
            &[],
            TEST_CALLER_TOKEN,
        )
        .unwrap_err()
        .to_string();

        assert!(err.contains("migration pending"), "got: {err}");
        assert!(!data_dir
            .path()
            .join("secrets")
            .join(SECRETS_PROJECT)
            .join("pii.key.enc")
            .exists());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_hub_gets_a_derived_bearer_per_enabled_plugin_worker() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut integrations = ResolvedIntegrationsConfig::default();
        integrations
            .plugins
            .insert("example-plugin".to_string(), true);

        let payload = secret_payload::collect_project_payload_in(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config_without_ner(),
            &integrations,
            &[test_example_plugin_manifest(plugin::TokenMount::ReadOnly)],
            TEST_CALLER_TOKEN,
        )
        .unwrap();

        let store = speedwave_secret_store::SecretStore::open(data_dir.path()).unwrap();
        let expected =
            workers::derived_worker_bearer(&store, SECRETS_PROJECT, "example-plugin").unwrap();
        assert_eq!(
            payload_file_text(
                &payload,
                "mcp-hub",
                "secrets",
                SECRETS_PROJECT,
                "example-plugin-auth-token"
            )
            .as_deref(),
            Some(expected.as_str())
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn an_oauth_plugin_gets_its_access_token_from_the_store_and_never_its_refresh_token() {
        let data_dir = tempfile::tempdir().unwrap();
        write_secret(
            data_dir.path(),
            SECRETS_PROJECT,
            "example-plugin",
            "access_token",
            "plugin-access",
        );
        write_secret(
            data_dir.path(),
            SECRETS_PROJECT,
            "example-plugin",
            "refresh_token",
            "plugin-refresh",
        );
        let mut manifest = test_example_plugin_manifest(plugin::TokenMount::ReadOnly);
        manifest.oauth = Some(plugin::PluginOAuthSpec {
            grant_type: plugin::OAuthGrantType::AuthorizationCode,
            token_url: Some("https://idp.example/token".to_string()),
            authorize_url: Some("https://idp.example/authorize".to_string()),
            device_authorization_url: None,
            base_url_field: None,
            authorize_suffix: None,
            token_suffix: None,
            scopes: vec![],
            auth_style: Default::default(),
            client_id_field: "client_id".to_string(),
            client_secret_field: None,
            redirect_port: None,
            redirect_host: plugin::OAuthRedirectHost::Loopback,
        });
        let mut integrations = ResolvedIntegrationsConfig::default();
        integrations
            .plugins
            .insert("example-plugin".to_string(), true);

        let payload = secret_payload::collect_project_payload_in(
            data_dir.path(),
            SECRETS_PROJECT,
            &api_key_config_without_ner(),
            &integrations,
            &[manifest],
            TEST_CALLER_TOKEN,
        )
        .unwrap();

        let slot =
            payload_slot_files(&payload, "mcp-example-plugin", "tokens", SECRETS_PROJECT).unwrap();
        let names: Vec<&str> = slot.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["access_token"]);
        assert_eq!(
            payload_file_text(
                &payload,
                "mcp-example-plugin",
                "tokens",
                SECRETS_PROJECT,
                "access_token"
            )
            .as_deref(),
            Some("plugin-access")
        );
    }

    const DEBUG_ENV_EXCEPTIONS: &[&str] = &[];

    fn services_with_debug_env(doc: &serde_yaml_ng::Value, exceptions: &[&str]) -> Vec<String> {
        let Some(services) = doc.get("services").and_then(|s| s.as_mapping()) else {
            return Vec::new();
        };
        services
            .iter()
            .filter_map(|(name, service)| {
                let name = name.as_str()?;
                let has_debug = match service.get("environment")? {
                    serde_yaml_ng::Value::Sequence(entries) => entries
                        .iter()
                        .filter_map(|entry| entry.as_str())
                        .any(|entry| entry.split('=').next() == Some("DEBUG")),
                    serde_yaml_ng::Value::Mapping(entries) => entries.get("DEBUG").is_some(),
                    _ => false,
                };
                (has_debug && !exceptions.contains(&name)).then(|| name.to_string())
            })
            .collect()
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_rendered_compose_has_no_debug_env_outside_the_exceptions() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &all_enabled_integrations(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        assert!(
            doc["services"].get("mcp-playwright").is_some(),
            "the playwright worker must be rendered, or this guard checks nothing"
        );
        let offenders = services_with_debug_env(&doc, DEBUG_ENV_EXCEPTIONS);
        assert!(
            offenders.is_empty(),
            "DEBUG= makes a service log tool arguments and results: {offenders:?}"
        );
    }

    #[test]
    fn test_debug_env_guard_flags_every_environment_form() {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            "services:\n  \
               seq:\n    environment:\n      - PORT=1\n      - DEBUG=pw:mcp:*\n  \
               map:\n    environment:\n      DEBUG: pw:mcp:*\n  \
               bare:\n    environment:\n      - DEBUG\n  \
               clean:\n    environment:\n      - NODE_DEBUG=x\n      - DEBUGGER=1\n  \
               none:\n    image: x\n",
        )
        .unwrap();
        assert_eq!(
            services_with_debug_env(&doc, &[]),
            vec!["seq", "map", "bare"]
        );
        assert_eq!(services_with_debug_env(&doc, &["seq", "bare"]), vec!["map"]);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_rendered_compose_contains_policy_mount_and_envs() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let volumes = get_hub_volumes(&doc);
        assert!(
            volumes.contains(
                &"/run/speedwave-secrets/test-project/mcp-hub/policy:/policy:ro".to_string()
            ),
            "hub must mount its policy slot at /policy:ro, volumes: {volumes:?}"
        );

        let env = get_hub_env_seq(&doc);
        assert!(
            env.iter().any(|e| e == "POLICY_FILE=/policy/policy.json"),
            "hub env must carry POLICY_FILE, env: {env:?}"
        );
        let digest =
            find_env_value(&env, "POLICY_DIGEST=").expect("hub env must carry POLICY_DIGEST");
        assert_eq!(digest.len(), 64, "digest must be a sha256 hex string");
        assert!(
            !digest.contains("${"),
            "digest placeholder must be substituted"
        );

        assert!(
            data_dir
                .path()
                .join("secrets/test-project/pii.key.enc")
                .is_file(),
            "render_compose must ensure the per-project tokenization key in the secret store"
        );
        assert!(
            !data_dir.path().join("policies/test-project/key").exists(),
            "the tokenization key is never a plaintext file next to policy.json"
        );
    }

    fn render_with_access(
        data_dir: &Path,
        access: speedwave_access_policy::AccessPolicy,
    ) -> serde_yaml_ng::Value {
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            access,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir,
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        serde_yaml_ng::from_str(&yaml).unwrap()
    }

    fn read_only_access() -> speedwave_access_policy::AccessPolicy {
        speedwave_access_policy::AccessPolicy {
            default: speedwave_access_policy::AccessMode::ReadOnly,
            services: Default::default(),
        }
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_rendered_access_json_carries_the_composed_access_policy() {
        let data_dir = tempfile::tempdir().unwrap();
        render_with_access(data_dir.path(), read_only_access());

        let json = std::fs::read_to_string(crate::access_policy::access_config_path_in(
            data_dir.path(),
            "test-project",
        ))
        .unwrap();
        assert_eq!(
            json,
            speedwave_access_policy::to_access_file(&read_only_access()).unwrap()
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_rendered_access_json_is_all_full_while_every_service_is_full() {
        let data_dir = tempfile::tempdir().unwrap();
        render_with_access(data_dir.path(), read_only_access());
        render_with_access(data_dir.path(), Default::default());

        let json = std::fs::read_to_string(crate::access_policy::access_config_path_in(
            data_dir.path(),
            "test-project",
        ))
        .unwrap();
        assert_eq!(
            json,
            speedwave_access_policy::to_access_file(
                &speedwave_access_policy::AccessPolicy::default()
            )
            .unwrap()
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_read_only_mode_changes_the_hub_policy_digest_so_the_hub_recreates() {
        let data_dir = tempfile::tempdir().unwrap();
        let digest_of = |doc: &serde_yaml_ng::Value| {
            find_env_value(&get_hub_env_seq(doc), "POLICY_DIGEST=").unwrap()
        };
        let full = digest_of(&render_with_access(data_dir.path(), Default::default()));
        let read_only = digest_of(&render_with_access(data_dir.path(), read_only_access()));
        assert_ne!(full, read_only);
    }

    #[test]
    fn test_inject_worker_env() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();

        inject_worker_env(
            &mut doc,
            "WORKER_EXAMPLE_PLUGIN_URL",
            "http://mcp-example-plugin:4006",
        );

        let hub = doc.get("services").unwrap().get("mcp-hub").unwrap();
        let env_seq = hub.get("environment").unwrap().as_sequence().unwrap();
        let has_example_plugin = env_seq.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s == "WORKER_EXAMPLE_PLUGIN_URL=http://mcp-example-plugin:4006")
        });
        assert!(
            has_example_plugin,
            "WORKER_EXAMPLE_PLUGIN_URL should be in mcp-hub env"
        );
    }

    #[test]
    fn test_inject_env_into_idempotent() {
        for service in ["mcp-hub", "claude"] {
            let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();

            inject_env_into(&mut doc, service, "ENABLED_SERVICES", "slack");
            inject_env_into(&mut doc, service, "ENABLED_SERVICES", "slack,office");

            let svc = doc.get("services").unwrap().get(service).unwrap();
            let env_seq = svc.get("environment").unwrap().as_sequence().unwrap();
            let occurrences = env_seq
                .iter()
                .filter(|v| {
                    v.as_str()
                        .is_some_and(|s| s.starts_with("ENABLED_SERVICES="))
                })
                .count();
            assert_eq!(
                occurrences, 1,
                "service '{service}': ENABLED_SERVICES must appear exactly once after repeated injection"
            );
            let final_value = env_seq
                .iter()
                .find_map(|v| v.as_str().and_then(|s| s.strip_prefix("ENABLED_SERVICES=")));
            assert_eq!(final_value, Some("slack,office"), "service '{service}'");
        }
    }

    #[test]
    fn test_inject_env_into_absent_service_is_safe_no_op() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        let hub_before = get_service_env_seq(&doc, "mcp-hub");

        inject_env_into(&mut doc, "nonexistent-service", "FOO", "bar");

        assert!(doc
            .get("services")
            .and_then(|s| s.get("nonexistent-service"))
            .is_none());
        assert_eq!(get_service_env_seq(&doc, "mcp-hub"), hub_before);
    }

    #[test]
    fn test_inject_env_into_creates_missing_environment() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  bare-service:\n    image: example\n").unwrap();
        inject_env_into(&mut doc, "bare-service", "FOO", "bar");
        let env = get_service_env_seq(&doc, "bare-service");
        assert_eq!(find_env_value(&env, "FOO=").as_deref(), Some("bar"));
    }

    #[test]
    fn test_remove_env_from() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();

        inject_env_into(&mut doc, "claude", "TEST_KEY", "value");
        assert!(find_env_value(&get_service_env_seq(&doc, "claude"), "TEST_KEY=").is_some());

        remove_env_from(&mut doc, "claude", "TEST_KEY");
        assert!(find_env_value(&get_service_env_seq(&doc, "claude"), "TEST_KEY=").is_none());

        remove_env_from(&mut doc, "nonexistent-service", "ANY");
        remove_env_from(&mut doc, "claude", "NEVER_INJECTED");

        inject_env_into(&mut doc, "claude", "FOO", "1");
        inject_env_into(&mut doc, "claude", "FOO_BAR", "2");
        remove_env_from(&mut doc, "claude", "FOO");
        let env = get_service_env_seq(&doc, "claude");
        assert!(find_env_value(&env, "FOO=").is_none());
        assert_eq!(find_env_value(&env, "FOO_BAR=").as_deref(), Some("2"));
    }

    #[test]
    fn test_apply_integrations_filter_injects_enabled_services_into_claude() {
        let resolved = ResolvedIntegrationsConfig {
            slack: true,
            office: true,
            ..Default::default()
        };
        let yaml = apply_integrations_filter(VALID_COMPOSE, &resolved, "test-net", &[]).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_env = find_env_value(&get_service_env_seq(&doc, "claude"), "ENABLED_SERVICES=")
            .expect("claude must have ENABLED_SERVICES");
        let hub_env = find_env_value(&get_service_env_seq(&doc, "mcp-hub"), "ENABLED_SERVICES=")
            .expect("mcp-hub must have ENABLED_SERVICES");
        assert_eq!(
            claude_env, hub_env,
            "claude and mcp-hub must see identical ENABLED_SERVICES"
        );
        assert!(claude_env.contains("slack"));
        assert!(claude_env.contains("office"));
    }

    #[test]
    fn test_apply_integrations_filter_injects_disabled_os_services_into_claude() {
        let resolved = ResolvedIntegrationsConfig {
            os_calendar: true,
            ..Default::default()
        };
        let yaml = apply_integrations_filter(VALID_COMPOSE, &resolved, "test-net", &[]).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_disabled = find_env_value(
            &get_service_env_seq(&doc, "claude"),
            "DISABLED_OS_SERVICES=",
        )
        .expect("DISABLED_OS_SERVICES must be injected into claude");
        let hub_disabled = find_env_value(
            &get_service_env_seq(&doc, "mcp-hub"),
            "DISABLED_OS_SERVICES=",
        )
        .expect("DISABLED_OS_SERVICES must be injected into mcp-hub");
        assert_eq!(claude_disabled, hub_disabled);
        for sub in ["reminders", "mail", "notes"] {
            assert!(
                claude_disabled.contains(sub),
                "missing {sub}: {claude_disabled}"
            );
        }
        assert!(!claude_disabled.contains("calendar"));

        let os_available =
            find_env_value(&get_service_env_seq(&doc, "claude"), "OS_AVAILABLE_SUBS=")
                .expect("OS_AVAILABLE_SUBS must be injected into claude");
        for sub in ["reminders", "calendar", "mail", "notes"] {
            assert!(os_available.contains(sub), "missing {sub}: {os_available}");
        }
        assert!(
            find_env_value(&get_service_env_seq(&doc, "mcp-hub"), "OS_AVAILABLE_SUBS=").is_none(),
            "OS_AVAILABLE_SUBS must not be injected into mcp-hub"
        );
    }

    #[test]
    fn test_add_claude_volume() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();

        add_claude_volume(
            &mut doc,
            "/home/user/.speedwave/addons/example-plugin/claude-resources:/speedwave/addons/example-plugin:ro",
        )
        .unwrap();

        let claude = doc.get("services").unwrap().get("claude").unwrap();
        let vols = claude.get("volumes").unwrap().as_sequence().unwrap();
        let has_addon_vol = vols.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.contains("/speedwave/addons/example-plugin:ro"))
        });
        assert!(has_addon_vol, "Addon volume should be in claude volumes");
    }

    #[test]
    fn add_claude_volume_creates_missing_volumes_key() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  claude:\n    image: x\n").unwrap();
        add_claude_volume(&mut doc, "/src:/etc/claude-code/managed-settings.json:ro").unwrap();
        let vols = doc["services"]["claude"]["volumes"].as_sequence().unwrap();
        assert!(vols
            .iter()
            .any(|v| v.as_str() == Some("/src:/etc/claude-code/managed-settings.json:ro")));
    }

    #[test]
    fn add_claude_volume_errors_when_claude_service_absent() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  other:\n    image: x\n").unwrap();
        assert!(
            add_claude_volume(&mut doc, "/src:/dst:ro").is_err(),
            "a missing claude service must be an error, not a silent no-op"
        );
    }

    #[test]
    fn test_add_claude_env_var() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();

        add_claude_env_var(
            &mut doc,
            "SPEEDWAVE_PLUGINS",
            "example-plugin,custom-skills",
        );

        let claude = doc.get("services").unwrap().get("claude").unwrap();
        let env_seq = claude.get("environment").unwrap().as_sequence().unwrap();
        let has_plugins_var = env_seq.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s == "SPEEDWAVE_PLUGINS=example-plugin,custom-skills")
        });
        assert!(has_plugins_var, "SPEEDWAVE_PLUGINS should be in claude env");
    }

    #[test]
    fn test_security_check_ports_integer_rejected() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-hub:
    image: speedwave-mcp-hub:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    ports:
      - 4000
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PortsLocalhost),
            "Bare integer port should be rejected"
        );
    }

    #[test]
    fn test_security_check_ports_long_form_no_host_ip() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-hub:
    image: speedwave-mcp-hub:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    ports:
      - target: 4000
        published: 4000
        protocol: tcp
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PortsLocalhost),
            "Long-form port without host_ip should be rejected"
        );
    }

    #[test]
    fn test_security_check_ports_long_form_with_localhost() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-hub:
    image: speedwave-mcp-hub:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    ports:
      - target: 4000
        published: 4000
        host_ip: "127.0.0.1"
        protocol: tcp
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        let port_violations: Vec<_> = violations
            .iter()
            .filter(|v| v.rule == SecurityRule::PortsLocalhost)
            .collect();
        assert!(
            port_violations.is_empty(),
            "Long-form port with host_ip 127.0.0.1 should pass"
        );
    }

    #[test]
    fn test_security_check_claude_secret_env_is_forbidden() {
        let data_dir = tempfile::tempdir().unwrap();
        for env in [
            "ANTHROPIC_API_KEY=sk-ant-12345",
            "ANTHROPIC_AUTH_TOKEN=sk-no-key-required",
            "ANTHROPIC_CUSTOM_HEADERS=x-speedwave-proxy-auth: t",
            "SPEEDWAVE_CALLER_TOKEN=t",
        ] {
            let yaml = format!(
                r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - "{env}"
"#
            );
            let violations = SecurityCheck::run_with_data_dir(
                &yaml,
                "test",
                &[],
                &test_expected_paths(),
                data_dir.path(),
            );
            assert!(
                violations
                    .iter()
                    .any(|v| v.rule == SecurityRule::NoTokensClaude),
                "{env} must be forbidden in the claude env"
            );
        }
    }

    #[test]
    fn test_security_check_claude_secret_env_in_mapping_form_is_forbidden() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      CLAUDE_VERSION: "1.0.3"
      ANTHROPIC_API_KEY: sk-ant-12345
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::NoTokensClaude));
    }

    #[test]
    fn test_security_check_worker_bearer_env_is_forbidden_on_builtin_workers() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-slack:
    image: speedwave-mcp-slack:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    environment:
      - PORT=4001
      - MCP_SLACK_AUTH_TOKEN=550e8400-e29b-41d4-a716-446655440000
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(violations
            .iter()
            .any(|v| v.rule == SecurityRule::NoTokensWorkers && v.container == "mcp-slack"));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_ollama_provider() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut llm = LlmConfig {
            provider: Some("ollama".to_string()),
            model: Some("llama3.3".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm.proxy_enabled = Some(false);
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let expected = format!("ANTHROPIC_BASE_URL={}", default_base_url("ollama").unwrap());
        assert!(
            yaml.contains(&expected),
            "Ollama provider should set {expected} (no /v1)"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_local_provider_requires_model() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut llm = LlmConfig {
            provider: Some("ollama".to_string()),
            model: None,
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        );
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("requires a model name"),
            "Error must mention model requirement, got: {msg}"
        );
        assert!(
            msg.contains("local"),
            "Error must mention the provider, got: {msg}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_default_anthropic() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            !yaml.contains("llm-proxy"),
            "Default anthropic provider should not add llm-proxy"
        );
        assert!(
            get_claude_env(&yaml)
                .iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://proxy:4000"),
            "Default anthropic must route claude env through the proxy passthrough (ADR-073)"
        );
        assert!(
            !yaml.contains("ghcr.io/berriai"),
            "proxy image must be the locally built one, never pulled from ghcr"
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let claude_env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .unwrap();
        let has_foreign_base_url = claude_env.iter().any(|v| {
            v.as_str().is_some_and(|s| {
                s.starts_with("ANTHROPIC_BASE_URL=") && s != "ANTHROPIC_BASE_URL=http://proxy:4000"
            })
        });
        assert!(
            !has_foreign_base_url,
            "Default anthropic should not set an ANTHROPIC_BASE_URL other than the proxy passthrough"
        );
    }

    fn v2_llm(provider: &str, model: Option<&str>, base_url: Option<&str>) -> LlmConfig {
        let mut llm = LlmConfig {
            provider: Some(provider.to_string()),
            model: model.map(str::to_string),
            base_url: base_url.map(str::to_string),
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_proxy_injection_anthropic_oauth() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: v2_llm("anthropic", None, None),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://proxy:4000"),
            "oauth sessions must use the passthrough route, got: {env:?}"
        );
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_AUTH_TOKEN=")
                    || e.starts_with("ANTHROPIC_API_KEY=")),
            "oauth sessions must carry no auth env (it disables OAuth): {env:?}"
        );
        let payload = collect_payload(
            data_dir.path(),
            "test-project",
            &config,
            &ResolvedIntegrationsConfig::default(),
        );
        let claude_files = payload_slot_files(&payload, "claude", "secrets", "test-project")
            .expect("claude secrets slot");
        let names: Vec<&str> = claude_files.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["anthropic-custom-headers", "caller-token"],
            "oauth sessions stage no auth file, only the proxy caller header and the caller token"
        );
        for (key, value) in crate::defaults::anthropic_default_models_env() {
            let pin = format!("{key}={value}");
            assert!(
                env.contains(&pin),
                "alias pin {pin} must be rendered: {env:?}"
            );
        }
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_DEFAULT_OPUS_MODEL=claude-opus-5-5"),
            "the opus alias must run its native 1M window on the bare id: {env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_proxy_injection_local_provider() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: v2_llm(
                "llamacpp",
                Some("qwen3"),
                Some("http://host.docker.internal:9000"),
            ),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://proxy:4000"),
            "local sessions use the unified root: {env:?}"
        );
        assert!(
            env.iter().any(|e| e == "ANTHROPIC_MODEL=local/qwen3"),
            "model must be provider-id-prefixed: {env:?}"
        );
        for alias in [
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
        ] {
            assert!(
                env.iter().any(|e| e == &format!("{alias}=local/qwen3")),
                "built-in alias {alias} must remap to the routable id: {env:?}"
            );
        }
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_SMALL_FAST_MODEL=")),
            "deprecated ANTHROPIC_SMALL_FAST_MODEL must not be injected: {env:?}"
        );
        assert!(
            !env.iter().any(|e| e.starts_with("ANTHROPIC_AUTH_TOKEN=")),
            "the bearer reaches claude through its secrets slot: {env:?}"
        );
        let payload = collect_payload(
            data_dir.path(),
            "test-project",
            &config,
            &ResolvedIntegrationsConfig::default(),
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                "test-project",
                "anthropic-auth-token"
            )
            .as_deref(),
            Some("sk-no-key-required"),
            "dummy bearer expected"
        );
        let proxy_cfg =
            payload_file_text(&payload, "proxy", "config", "test-project", "proxy.json").unwrap();
        assert!(
            proxy_cfg.contains(r#""prefix":"local""#),
            "route must exist for the provider: {proxy_cfg}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_proxy_kill_switch_uses_direct_path() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut llm = v2_llm(
            "llamacpp",
            Some("qwen3"),
            Some("http://host.docker.internal:9000"),
        );
        llm.proxy_enabled = Some(false);
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://host.docker.internal:9000"),
            "kill-switch must restore direct injection: {env:?}"
        );
        assert!(
            !env.iter().any(|e| e.contains("proxy")),
            "no proxy reference on the direct path: {env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_kill_switch_anthropic_foreign_model_not_injected_on_direct_path() {
        let data_dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            proxy_enabled: Some(false),
            provider: Some("anthropic".to_string()),
            model: Some("nex-agi/nex-n2-pro:free".to_string()),
            providers: vec![crate::config::LlmProviderEntry {
                id: "anthropic".to_string(),
                kind: crate::config::LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: Some("nex-agi/nex-n2-pro:free".to_string()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: Some("nex-agi/nex-n2-pro:free".to_string()),
            }),
            ..Default::default()
        };
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "foreign model must not be injected on the direct anthropic path: {env:?}"
        );
        assert_model_not_forced(&env);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_kill_switch_anthropic_sets_no_model_env() {
        let data_dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            proxy_enabled: Some(false),
            provider: Some("anthropic".to_string()),
            model: Some("claude-sonnet-4-6".to_string()),
            providers: vec![crate::config::LlmProviderEntry {
                id: "anthropic".to_string(),
                kind: crate::config::LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: Some("claude-sonnet-4-6".to_string()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: Some("claude-sonnet-4-6".to_string()),
            }),
            ..Default::default()
        };
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "direct anthropic path must never inject ANTHROPIC_DEFAULT_MODEL: {env:?}"
        );
        assert_model_not_forced(&env);
        assert_no_effort_level_forced(&env);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_kill_switch_openrouter_errors_instead_of_billing_anthropic() {
        let mut llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            proxy_enabled: Some(false),
            providers: vec![crate::config::LlmProviderEntry {
                id: "openrouter".to_string(),
                kind: crate::config::LlmProviderKind::OpenRouter,
                base_url: None,
                model: Some("z-ai/glm-5.2".to_string()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "openrouter".to_string(),
                model: Some("z-ai/glm-5.2".to_string()),
            }),
            ..Default::default()
        };
        crate::config::sync_llm_legacy_fields(&mut llm);
        let err = apply_llm_config(COMPOSE_TEMPLATE, &llm)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("requires the LLM proxy"),
            "kill-switch + OR must error clearly, got: {err}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_without_provider_routes_claude_to_the_proxy_with_no_credentials() {
        let data_dir = tempfile::tempdir().unwrap();
        write_api_key_in(data_dir.path(), "test-project", "sk-ant-left-over");
        let dangling = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![],
            active: Some(crate::config::LlmActive {
                provider_id: "ghost".to_string(),
                model: None,
            }),
            ..Default::default()
        };
        for llm in [LlmConfig::default(), dangling] {
            let config = ResolvedClaudeConfig {
                env: crate::defaults::base_env(),
                flags: default_flags(),
                llm,
                ..Default::default()
            };
            let integrations = ResolvedIntegrationsConfig::default();
            let yaml = render_compose_isolated(
                data_dir.path(),
                "test-project",
                tmp_project_dir(),
                &config,
                &integrations,
                None,
                &HostBridgesInfo::default(),
            )
            .expect("a project without a provider must render");
            let env = get_claude_env(&yaml);
            for expected in [
                "ANTHROPIC_BASE_URL=http://proxy:4000",
                "ANTHROPIC_MODEL=none/none",
            ] {
                assert!(env.iter().any(|e| e == expected), "missing {expected}");
            }
            assert!(
                !yaml.contains("sk-ant-left-over"),
                "a stored key must not reach compose.yml"
            );

            let payload = collect_payload(data_dir.path(), "test-project", &config, &integrations);
            assert!(
                payload_file_text(
                    &payload,
                    "claude",
                    "secrets",
                    "test-project",
                    "anthropic-api-key"
                )
                .is_none(),
                "a stored key must not be staged for claude without a provider"
            );
            let headers = payload_file_text(
                &payload,
                "claude",
                "secrets",
                "test-project",
                "anthropic-custom-headers",
            )
            .expect("the proxy caller header is staged");
            assert!(headers.starts_with("x-speedwave-proxy-auth: "), "{headers}");
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_proxy_local_custom_headers_falls_back_to_direct() {
        let data_dir = tempfile::tempdir().unwrap();
        write_local_llm_secret(
            data_dir.path(),
            "test-project",
            "custom_headers",
            "X-Test: 1\n",
        );
        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("qwen3".to_string()),
            base_url: Some("http://host.docker.internal:9000".to_string()),
            has_custom_headers: true,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://host.docker.internal:9000"),
            "custom-header setups must use the direct path: {env:?}"
        );
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_CUSTOM_HEADERS=")),
            "custom headers reach claude through its secrets slot: {env:?}"
        );
        let payload = collect_payload(
            data_dir.path(),
            "test-project",
            &config,
            &ResolvedIntegrationsConfig::default(),
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                "test-project",
                "anthropic-custom-headers"
            )
            .as_deref(),
            Some("X-Test: 1"),
            "custom headers must be staged on the direct path"
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                "test-project",
                "caller-token"
            )
            .as_deref(),
            Some(TEST_CALLER_TOKEN),
            "the hub token is staged whatever the LLM path"
        );
    }

    fn get_claude_env(yaml: &str) -> Vec<String> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        doc.get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .unwrap_or(&vec![])
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect()
    }

    fn assert_model_not_forced(env: &[String]) {
        assert!(
            !env.iter().any(|e| e.starts_with("ANTHROPIC_MODEL=")),
            "anthropic path must not force ANTHROPIC_MODEL, got: {env:?}"
        );
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "anthropic path must not set ANTHROPIC_DEFAULT_MODEL, got: {env:?}"
        );
    }

    fn assert_no_effort_level_forced(env: &[String]) {
        assert!(
            !env.iter()
                .any(|e| e.starts_with("CLAUDE_CODE_EFFORT_LEVEL")),
            "compose must never set CLAUDE_CODE_EFFORT_LEVEL, got: {env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_proxy_service_rendered() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let svc = doc
            .get("services")
            .and_then(|s| s.get("proxy"))
            .expect("proxy service must render");

        let image = svc.get("image").and_then(|i| i.as_str()).unwrap();
        assert!(
            image.starts_with(build::IMAGE_PROXY),
            "proxy must use the locally built image, got {image}"
        );
        assert_eq!(
            svc.get("pull_policy").and_then(|p| p.as_str()),
            Some("never"),
            "proxy image must never be pulled"
        );
        assert!(
            svc.get("ports").is_none(),
            "proxy must not expose host ports"
        );
        assert_eq!(
            svc.get("read_only").and_then(|r| r.as_bool()),
            Some(true),
            "proxy must be read_only"
        );
        assert_eq!(
            svc.get("restart").and_then(|r| r.as_str()),
            Some("no"),
            "the proxy must not be restarted by the engine: a restart would lose its tmpfs-backed config"
        );
        let env: Vec<&str> = svc
            .get("environment")
            .and_then(|e| e.as_sequence())
            .map(|seq| seq.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let digest_env = env
            .iter()
            .find(|e| e.starts_with("SPW_CONFIG_DIGEST="))
            .expect("proxy must carry the config digest env");
        let digest = digest_env.trim_start_matches("SPW_CONFIG_DIGEST=");
        assert_eq!(digest.len(), 64, "substituted sha256 hex, got {digest}");
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));

        let volumes: Vec<&str> = svc
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            volumes.contains(&"/run/speedwave-secrets/test-project/proxy/config:/config:ro"),
            "config mount must be the proxy config slot, ro, got {volumes:?}"
        );
        assert!(
            volumes.contains(&"/run/speedwave-secrets/test-project/proxy/tokens:/tokens:ro"),
            "tokens mount must be the proxy tokens slot, ro, got {volumes:?}"
        );
        assert!(
            volumes.iter().any(|v| v.ends_with(":/usage:rw")),
            "usage mount must be rw, got {volumes:?}"
        );

        assert!(
            data_dir
                .path()
                .join("usage")
                .join("test-project")
                .join("proxy")
                .is_dir(),
            "usage dir must be created"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn claude_service_mounts_usage_readonly() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let volumes: Vec<&str> = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("volumes"))
            .and_then(|v| v.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            volumes.iter().any(|v| v.ends_with(":/usage:ro")),
            "claude must mount the usage dir read-only, got {volumes:?}"
        );
        let usage_src = volumes
            .iter()
            .find(|v| v.ends_with(":/usage:ro"))
            .map(|v| v.trim_end_matches(":/usage:ro"))
            .unwrap();
        assert!(
            usage_src.ends_with("proxy"),
            "claude /usage must point at the proxy usage dir, got {usage_src}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_ollama_direct_injection() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut llm = LlmConfig {
            provider: Some("ollama".to_string()),
            model: Some("llama3.3".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm.proxy_enabled = Some(false);
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm,
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let env = get_claude_env(&yaml);
        let expected_ollama = format!("ANTHROPIC_BASE_URL={}", default_base_url("ollama").unwrap());
        assert!(
            env.iter().any(|e| e == &expected_ollama),
            "Ollama must set {expected_ollama} (no /v1), got: {env:?}"
        );
        assert!(
            !env.iter().any(|e| e.starts_with("ANTHROPIC_AUTH_TOKEN=")),
            "the Ollama token reaches claude through its secrets slot: {env:?}"
        );
        let payload = collect_payload(
            data_dir.path(),
            "test-project",
            &config,
            &ResolvedIntegrationsConfig::default(),
        );
        assert_eq!(
            payload_file_text(
                &payload,
                "claude",
                "secrets",
                "test-project",
                "anthropic-auth-token"
            )
            .as_deref(),
            Some("sk-no-key-required"),
            "Ollama must stage the dummy auth token"
        );
        assert!(
            env.iter().any(|e| e == "ANTHROPIC_MODEL=llama3.3"),
            "Ollama must set ANTHROPIC_MODEL — Claude Code's primary mechanism for the active \
             model, displayed in /status and statusline. Without it Claude Code falls back to \
             its account-tier default. Got: {env:?}"
        );
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_CUSTOM_MODEL_OPTION=llama3.3"),
            "Ollama must set ANTHROPIC_CUSTOM_MODEL_OPTION to the user model, got: {env:?}"
        );
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME=llama3.3 (Local)"),
            "Post-migration ollama collapses to the generic 'Local' label, got: {env:?}"
        );
        assert!(
            env.iter()
                .any(|e| e
                    == "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION=Local model served by Local"),
            "Ollama must set ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION, got: {env:?}"
        );
        assert!(
            !env
                .iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_SONNET_MODEL=")
                    || e.starts_with("ANTHROPIC_DEFAULT_OPUS_MODEL=")
                    || e.starts_with("ANTHROPIC_DEFAULT_HAIKU_MODEL=")),
            "Local providers must not override Anthropic alias models — use ANTHROPIC_CUSTOM_MODEL_OPTION \
             so the /model picker shows a single explicit entry. Got: {env:?}"
        );
        assert!(
            env.iter()
                .any(|e| e == "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"),
            "Ollama must disable nonessential traffic"
        );
        assert!(
            env.iter().any(|e| e == "CLAUDE_CODE_ATTRIBUTION_HEADER=0"),
            "Ollama must disable attribution header"
        );
        assert!(!yaml.contains("llm-proxy"), "Ollama must not add llm-proxy");
        assert!(
            !env.iter().any(|e| e.contains("proxy")),
            "Ollama (direct path) must not point claude env at the proxy"
        );
    }

    #[test]
    fn test_strip_trailing_v1() {
        assert_eq!(strip_trailing_v1("http://x:8080/v1"), "http://x:8080");
        assert_eq!(strip_trailing_v1("http://x:8080/v1/"), "http://x:8080");
        assert_eq!(strip_trailing_v1("http://x:8080"), "http://x:8080");
        assert_eq!(strip_trailing_v1(""), "");
        assert_eq!(strip_trailing_v1("http://x:8080/v1/v1"), "http://x:8080/v1");
        assert_eq!(strip_trailing_v1("http://x:8080/"), "http://x:8080");
        assert_eq!(strip_trailing_v1("http://x:8080///"), "http://x:8080");
    }

    #[test]
    fn canonicalize_rewrites_loopback_hosts_to_gateway_alias() {
        let alias = crate::consts::HOST_GATEWAY_ALIAS;
        assert_eq!(
            canonicalize_local_base_url("http://127.0.0.1:1234"),
            format!("http://{alias}:1234/")
        );
        assert_eq!(
            canonicalize_local_base_url("http://localhost:11434"),
            format!("http://{alias}:11434/")
        );
        assert_eq!(
            canonicalize_local_base_url("http://LocalHost:8080"),
            format!("http://{alias}:8080/")
        );
        assert_eq!(
            canonicalize_local_base_url("http://127.0.0.5:1234"),
            format!("http://{alias}:1234/")
        );
        assert_eq!(
            canonicalize_local_base_url("http://[::1]:1234"),
            format!("http://{alias}:1234/")
        );
        assert_eq!(
            canonicalize_local_base_url("http://[::ffff:127.0.0.1]:1234"),
            format!("http://{alias}:1234/")
        );
    }

    #[test]
    fn canonicalize_preserves_scheme_port_path_and_is_idempotent() {
        let alias = crate::consts::HOST_GATEWAY_ALIAS;
        assert_eq!(
            canonicalize_local_base_url("http://127.0.0.1:1234/v1"),
            format!("http://{alias}:1234/v1")
        );
        assert_eq!(
            canonicalize_local_base_url("https://127.0.0.1:1234"),
            format!("https://{alias}:1234/")
        );
        assert_eq!(
            canonicalize_local_base_url("http://127.0.0.1"),
            format!("http://{alias}/")
        );
        let already = format!("http://{alias}:1234/");
        assert_eq!(canonicalize_local_base_url(&already), already);
    }

    #[test]
    fn canonicalize_leaves_non_loopback_hosts_untouched() {
        assert_eq!(
            canonicalize_local_base_url("http://192.168.5.10:1234"),
            "http://192.168.5.10:1234"
        );
        assert_eq!(
            canonicalize_local_base_url("http://10.0.0.4:8080"),
            "http://10.0.0.4:8080"
        );
        assert_eq!(
            canonicalize_local_base_url("https://api.example.com/"),
            "https://api.example.com/"
        );
        assert_eq!(
            canonicalize_local_base_url("http://0.0.0.0:1234"),
            "http://0.0.0.0:1234"
        );
    }

    #[test]
    fn canonicalize_returns_input_unchanged_on_parse_failure() {
        assert_eq!(canonicalize_local_base_url("not-a-url"), "not-a-url");
        assert_eq!(canonicalize_local_base_url(""), "");
    }

    #[test]
    fn test_idempotent_render() {
        let mut llm = LlmConfig {
            provider: Some("ollama".to_string()),
            model: Some("llama3.3".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let result1 = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let result2 = apply_llm_config(&result1, &llm).unwrap();
        assert_eq!(
            result1, result2,
            "apply_llm_config must be idempotent (no UUID injection)"
        );
    }

    #[test]
    fn test_base_url_rejects_non_http_schemes() {
        for bad_url in &["javascript:alert(1)", "file:///etc/passwd", "ftp://x:21"] {
            assert!(
                validate_base_url(bad_url).is_err(),
                "Must reject scheme: {bad_url}"
            );
        }
    }

    #[test]
    fn test_base_url_rejects_credentials() {
        assert!(
            validate_base_url("http://user:pass@host.docker.internal:11434").is_err(),
            "Must reject credentials in URL"
        );
    }

    #[test]
    fn test_base_url_rejects_multi_segment_path() {
        for bad in &[
            "http://host.docker.internal:11434/api/v1/",
            "http://host.docker.internal:11434/a/b",
            "http://host.docker.internal:11434/anthropic/v1",
        ] {
            assert!(
                validate_base_url(bad).is_err(),
                "Must reject multi-segment path: {bad}"
            );
        }
    }

    #[test]
    fn test_base_url_accepts_single_segment_path() {
        for ok in &[
            "http://host.docker.internal:4000/anthropic",
            "http://litellm.local/v1",
            "https://gateway.example.com/aws_proxy",
            "http://host:8080/my-route",
        ] {
            assert!(
                validate_base_url(ok).is_ok(),
                "Must accept single-segment path: {ok}"
            );
        }
    }

    #[test]
    fn test_base_url_rejects_path_traversal() {
        for bad in &[
            "http://host/..",
            "http://host/../etc",
            "http://host/./foo",
            "http://host/foo/",
        ] {
            assert!(
                validate_base_url(bad).is_err(),
                "Must reject traversal/trailing-slash path: {bad}"
            );
        }
    }

    #[test]
    fn test_base_url_rejects_query_and_fragment() {
        for bad in &[
            "http://host/anthropic?api_key=x",
            "http://host/v1#section",
            "http://host?token=x",
        ] {
            assert!(
                validate_base_url(bad).is_err(),
                "Must reject query/fragment: {bad}"
            );
        }
    }

    #[test]
    fn test_base_url_accepts_remote_host() {
        assert!(
            validate_base_url("http://192.168.1.100:11434").is_ok(),
            "Must accept remote IP (LLM on another machine in LAN)"
        );
    }

    #[test]
    fn test_base_url_accepts_localhost() {
        assert!(
            validate_base_url("http://localhost:11434").is_ok(),
            "Must accept localhost"
        );
    }

    #[test]
    fn compose_template_claude_has_canonical_host_gateway_entry() {
        let expected = format!(r#"- "{}:${{HOST_GATEWAY}}""#, consts::HOST_GATEWAY_ALIAS);
        assert!(
            COMPOSE_TEMPLATE.lines().any(|l| l.trim() == expected),
            "compose.template.yml must contain '{expected}' in extra_hosts"
        );
    }

    #[test]
    fn compose_template_extra_hosts_contains_only_canonical_alias() {
        let mut in_extra_hosts = false;
        for line in COMPOSE_TEMPLATE.lines() {
            let trimmed = line.trim();
            if trimmed == "extra_hosts:" {
                in_extra_hosts = true;
                continue;
            }
            if in_extra_hosts && !trimmed.starts_with('-') && !trimmed.is_empty() {
                in_extra_hosts = false;
            }
            if !in_extra_hosts {
                continue;
            }
            if let Some(alias) = trimmed
                .strip_prefix("- \"")
                .and_then(|s| s.split(':').next())
                .filter(|h| h.starts_with("host.") && h.ends_with(".internal"))
            {
                assert_eq!(
                    alias,
                    consts::HOST_GATEWAY_ALIAS,
                    "compose.template.yml extra_hosts contains deprecated alias '{alias}'; \
                     only the canonical HOST_GATEWAY_ALIAS is allowed"
                );
            }
        }
    }

    #[test]
    fn mcp_playwright_section_has_extra_hosts_in_template() {
        let needle = "\n  mcp-playwright:\n";
        let pw_start = COMPOSE_TEMPLATE
            .find(needle)
            .expect("mcp-playwright section must exist in compose.template.yml");
        let after_pw = pw_start + needle.len();
        let next_service = COMPOSE_TEMPLATE[after_pw..]
            .find("\n  mcp-")
            .map(|i| after_pw + i)
            .unwrap_or(COMPOSE_TEMPLATE.len());
        let pw_block = &COMPOSE_TEMPLATE[pw_start..next_service];
        let expected = format!(r#"- "{}:${{HOST_GATEWAY}}""#, consts::HOST_GATEWAY_ALIAS);
        assert!(
            pw_block.lines().any(|l| l.trim() == expected),
            "mcp-playwright section in compose.template.yml must declare extra_hosts '{expected}' (ADR-062)"
        );
    }

    #[test]
    fn spw_policy_env_names_appear_in_compose_template() {
        for expected in [
            "- POLICY_FILE=/policy/policy.json",
            "- POLICY_DIGEST=${POLICY_CONFIG_DIGEST}",
        ] {
            assert!(
                COMPOSE_TEMPLATE.lines().any(|l| l.trim() == expected),
                "compose.template.yml must contain '{expected}' in mcp-hub's environment"
            );
        }
        let yaml =
            apply_container_resources(COMPOSE_TEMPLATE, &crate::resources::claude_resources(8))
                .replace("${HOST_GATEWAY}", "127.0.0.1");
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let violations = SecurityCheck::check_no_tokens_in_hub(&doc);
        assert!(
            violations.is_empty(),
            "template hub env (incl. POLICY_FILE/POLICY_DIGEST) must pass \
             check_no_tokens_in_hub, got: {:?}",
            violations.iter().map(|v| &v.message).collect::<Vec<_>>()
        );
    }

    fn render_substituted_template() -> String {
        COMPOSE_TEMPLATE.replace("${HOST_GATEWAY}", &host_gateway_ip().expect("test"))
    }

    fn assert_resources_from_ssot(
        doc: &serde_yaml_ng::Value,
        service: &str,
        ssot: &crate::resources::ContainerResources,
    ) {
        let svc = &doc["services"][service];
        let parse = |s: &str| crate::plugin::parse_mem_limit_to_mib(s).expect("mem parse");
        let mem = svc["deploy"]["resources"]["limits"]["memory"]
            .as_str()
            .unwrap_or_else(|| panic!("{service}: missing memory"));
        let cpus: f32 = svc["deploy"]["resources"]["limits"]["cpus"]
            .as_str()
            .unwrap_or_else(|| panic!("{service}: missing cpus"))
            .parse()
            .expect("cpus parse");
        let tmpfs = svc["tmpfs"][0]
            .as_str()
            .and_then(|e| e.rsplit("size=").next())
            .unwrap_or_else(|| panic!("{service}: missing tmpfs size"));
        let shm = svc["shm_size"].as_str().map(parse);

        assert_eq!(parse(mem), ssot.mem_mib as u64, "{service}: memory");
        assert!((cpus - ssot.cpus).abs() < f32::EPSILON, "{service}: cpus");
        assert_eq!(parse(tmpfs), ssot.tmpfs_mib as u64, "{service}: tmpfs");
        assert_eq!(shm, ssot.shm_mib.map(|m| m as u64), "{service}: shm");
    }

    #[test]
    fn resources_render_from_ssot() {
        for vm_gib in [8u32, 16] {
            let claude = crate::resources::claude_resources(vm_gib);
            let yaml = apply_container_resources(COMPOSE_TEMPLATE, &claude)
                .replace("${HOST_GATEWAY}", "127.0.0.1");
            let doc: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&yaml).expect("rendered template must be valid YAML");

            assert_resources_from_ssot(&doc, "claude", &claude);
            assert_resources_from_ssot(&doc, "mcp-hub", &crate::resources::HUB_RESOURCES);
            assert_resources_from_ssot(&doc, "proxy", &crate::resources::PROXY_RESOURCES);
            for svc in crate::consts::TOGGLEABLE_MCP_SERVICES {
                assert_resources_from_ssot(&doc, svc.compose_name, &svc.resources);
            }
            for marker in ["_MEM}", "_CPUS}", "_TMPFS}", "_SHM}", "${CLAUDE_MEMORY}"] {
                assert!(
                    !yaml.contains(marker),
                    "unsubstituted resource placeholder containing {marker}"
                );
            }
        }

        for svc in crate::consts::TOGGLEABLE_MCP_SERVICES {
            let prefix = svc.compose_name.to_ascii_uppercase().replace('-', "_");
            assert!(
                COMPOSE_TEMPLATE.contains(&format!("${{{prefix}_MEM}}")),
                "{}: template must carry ${{{prefix}_MEM}}, not a literal",
                svc.compose_name
            );
            assert!(
                COMPOSE_TEMPLATE.contains(&format!("${{{prefix}_CPUS}}")),
                "{}: template must carry ${{{prefix}_CPUS}}, not a literal",
                svc.compose_name
            );
            assert!(
                COMPOSE_TEMPLATE.contains(&format!("${{{prefix}_TMPFS}}")),
                "{}: template must carry ${{{prefix}_TMPFS}}, not a literal",
                svc.compose_name
            );
            assert_eq!(
                COMPOSE_TEMPLATE.contains(&format!("${{{prefix}_SHM}}")),
                svc.resources.shm_mib.is_some(),
                "{}: template ${{{prefix}_SHM}} placeholder must match descriptor shm_mib",
                svc.compose_name
            );
        }

        for placeholder in [
            "${CLAUDE_MEMORY}",
            "${CLAUDE_CPUS}",
            "${CLAUDE_TMPFS}",
            "${MCP_HUB_MEM}",
            "${MCP_HUB_CPUS}",
            "${MCP_HUB_TMPFS}",
            "${PROXY_MEM}",
            "${PROXY_CPUS}",
            "${PROXY_TMPFS}",
        ] {
            assert!(
                COMPOSE_TEMPLATE.contains(placeholder),
                "template must carry {placeholder}, not a literal"
            );
        }
    }

    #[test]
    fn format_mib_renders_mebibyte_suffix() {
        assert_eq!(format_mib(0), "0m");
        assert_eq!(format_mib(64), "64m");
        assert_eq!(format_mib(6144), "6144m");
    }

    #[test]
    fn format_cpus_renders_one_decimal() {
        assert_eq!(format_cpus(0.5), "0.5");
        assert_eq!(format_cpus(2.0), "2.0");
        assert_eq!(format_cpus(4.0), "4.0");
    }

    fn write_lock_and_token_mount(
        tmp: &std::path::Path,
        service: crate::host_mcp_process::lock::LockService,
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        use crate::host_mcp_process::lock::{self, LockFile};
        let token_path = tmp.join("auth-token");
        let lock_path = tmp.join(consts::PER_PROJECT_LOCK_FILE);
        std::fs::write(&token_path, "test-token").unwrap();
        let lock = LockFile::new(service, std::process::id(), 4007, "test-token".into());
        lock::write(&lock_path, &lock).unwrap();
        (token_path, lock_path)
    }

    fn extra_hosts_for(yaml: &str, service: &str) -> Vec<String> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        doc["services"][service]["extra_hosts"]
            .as_sequence()
            .map(|s| {
                s.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn count_canonical_entries(entries: &[String]) -> usize {
        let prefix = format!("{}:", consts::HOST_GATEWAY_ALIAS);
        entries.iter().filter(|e| e.starts_with(&prefix)).count()
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn apply_mcp_os_config_adds_host_gateway_to_hub() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_path, lock_path) = write_lock_and_token_mount(
            tmp.path(),
            crate::host_mcp_process::lock::LockService::McpOs,
        );
        let yaml = render_substituted_template();
        let result = apply_mcp_os_config_with_path(&yaml, &token_path, &lock_path).unwrap();
        let entries = extra_hosts_for(&result, "mcp-hub");
        assert_eq!(
            count_canonical_entries(&entries),
            1,
            "mcp-hub must have exactly 1 host.docker.internal entry, got: {entries:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn apply_mcp_os_config_errors_when_hub_service_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_path, lock_path) = write_lock_and_token_mount(
            tmp.path(),
            crate::host_mcp_process::lock::LockService::McpOs,
        );
        let malformed_doc = "services:\n  claude:\n    image: test\n";
        let result = apply_mcp_os_config_with_path(malformed_doc, &token_path, &lock_path);
        assert!(
            result.is_err(),
            "missing mcp-hub service must be an error, not a silent no-op"
        );
    }

    fn write_dead_lock_and_token_mount(
        tmp: &std::path::Path,
        service: crate::host_mcp_process::lock::LockService,
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        use crate::host_mcp_process::lock::{self, LockFile};
        // SSOT-allow: test fixture spawn
        let mut child = std::process::Command::new("true")
            .spawn()
            .or_else(|_| {
                std::process::Command::new("cmd")
                    .args(["/C", "exit"])
                    .spawn()
            })
            .expect("spawn a trivially-exiting child");
        let dead_pid = child.id();
        child.wait().expect("reap child");

        let token_path = tmp.join("auth-token");
        let lock_path = tmp.join(consts::PER_PROJECT_LOCK_FILE);
        std::fs::write(&token_path, "test-token").unwrap();
        lock::write(
            &lock_path,
            &LockFile::new(service, dead_pid, 4007, "test-token".into()),
        )
        .unwrap();
        (token_path, lock_path)
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn apply_mcp_os_config_skipped_when_worker_pid_is_dead() {
        let tmp = tempfile::tempdir().unwrap();
        let (token_path, lock_path) = write_dead_lock_and_token_mount(
            tmp.path(),
            crate::host_mcp_process::lock::LockService::McpOs,
        );
        let yaml = render_substituted_template();
        let result = apply_mcp_os_config_with_path(&yaml, &token_path, &lock_path).unwrap();
        assert_eq!(
            result, yaml,
            "stale mcp-os lock with a dead PID must be treated as absent — no injection"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn ensure_host_gateway_extra_host_is_idempotent() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&render_substituted_template()).unwrap();
        ensure_host_gateway_extra_host(&mut doc, "mcp-hub").expect("test");
        ensure_host_gateway_extra_host(&mut doc, "mcp-hub").expect("test");
        let yaml = serde_yaml_ng::to_string(&doc).unwrap();
        let entries = extra_hosts_for(&yaml, "mcp-hub");
        assert_eq!(
            count_canonical_entries(&entries),
            1,
            "after 2× helper calls, mcp-hub must still have 1 entry, got: {entries:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn ensure_host_gateway_extra_host_replaces_existing_canonical_entry() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&render_substituted_template()).unwrap();
        doc["services"]["mcp-hub"]["extra_hosts"] =
            serde_yaml_ng::Value::Sequence(vec![serde_yaml_ng::Value::String(format!(
                "{}:9.9.9.9",
                consts::HOST_GATEWAY_ALIAS
            ))]);
        ensure_host_gateway_extra_host(&mut doc, "mcp-hub").expect("test");
        let yaml = serde_yaml_ng::to_string(&doc).unwrap();
        let entries = extra_hosts_for(&yaml, "mcp-hub");
        assert_eq!(
            entries.len(),
            1,
            "must replace, not append, got: {entries:?}"
        );
        assert_eq!(
            entries[0],
            format!(
                "{}:{}",
                consts::HOST_GATEWAY_ALIAS,
                host_gateway_ip().expect("test")
            )
        );
    }

    #[test]
    fn test_default_base_url_ollama_returns_canonical_url() {
        assert_eq!(
            default_base_url("ollama").as_deref(),
            Some("http://host.docker.internal:11434")
        );
    }

    #[test]
    fn test_default_base_url_lmstudio_returns_canonical_url() {
        assert_eq!(
            default_base_url("lmstudio").as_deref(),
            Some("http://host.docker.internal:1234")
        );
    }

    #[test]
    fn test_default_base_url_llamacpp_returns_canonical_url() {
        assert_eq!(
            default_base_url("llamacpp").as_deref(),
            Some("http://host.docker.internal:8080")
        );
    }

    #[test]
    fn test_anthropic_with_model_sets_no_model_env() {
        let mut llm = LlmConfig {
            provider: Some("anthropic".to_string()),
            model: Some("claude-sonnet-4-6".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "Anthropic + explicit model must not inject ANTHROPIC_DEFAULT_MODEL, got: {env:?}"
        );
        assert_model_not_forced(&env);
        assert_no_effort_level_forced(&env);
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://proxy:4000"),
            "Anthropic provider must route through the proxy passthrough, got: {env:?}"
        );
    }

    #[test]
    fn test_anthropic_without_model_injects_no_model_default() {
        let mut llm = LlmConfig {
            provider: Some("anthropic".to_string()),
            model: None,
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "Anthropic + no model must not set ANTHROPIC_DEFAULT_MODEL, got: {env:?}"
        );
        assert_model_not_forced(&env);

        let mut llm_blank = LlmConfig {
            provider: Some("anthropic".to_string()),
            model: Some("   ".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm_blank, crate::config::AnthropicEvidence::None);
        let rendered_blank = apply_llm_config(COMPOSE_TEMPLATE, &llm_blank).unwrap();
        let env_blank = get_claude_env(&rendered_blank);
        assert!(
            !env_blank
                .iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "Anthropic + whitespace-only model must not set ANTHROPIC_DEFAULT_MODEL, got: {env_blank:?}"
        );
        assert_model_not_forced(&env_blank);
    }

    #[test]
    fn test_anthropic_foreign_model_falls_back_to_account_default() {
        let llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![crate::config::LlmProviderEntry {
                id: "anthropic".to_string(),
                kind: crate::config::LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: Some("nex-agi/nex-n2-pro:free".to_string()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: Some("nex-agi/nex-n2-pro:free".to_string()),
            }),
            ..Default::default()
        };
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "foreign model under anthropic must NOT set ANTHROPIC_DEFAULT_MODEL, got: {env:?}"
        );
        assert_model_not_forced(&env);
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://proxy:4000"),
            "anthropic still routes through the passthrough: {env:?}"
        );
    }

    #[test]
    fn test_anthropic_valid_catalog_model_sets_no_model_env() {
        let llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![crate::config::LlmProviderEntry {
                id: "anthropic".to_string(),
                kind: crate::config::LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: Some("claude-opus-4-8[1m]".to_string()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: Some("claude-opus-4-8[1m]".to_string()),
            }),
            ..Default::default()
        };
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_DEFAULT_MODEL=")),
            "valid claude model must not be injected: {env:?}"
        );
        assert_model_not_forced(&env);
    }

    #[test]
    fn test_anthropic_api_key_kind_sets_no_model_env() {
        let llm = LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![crate::config::LlmProviderEntry {
                id: "anthropic".to_string(),
                kind: crate::config::LlmProviderKind::AnthropicApiKey,
                base_url: None,
                model: Some("claude-sonnet-5".to_string()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(crate::config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: Some("claude-sonnet-5".to_string()),
            }),
            ..Default::default()
        };
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);
        assert_model_not_forced(&env);
        assert_no_effort_level_forced(&env);
    }

    #[test]
    fn test_anthropic_injects_default_alias_env_vars() {
        let mut llm = LlmConfig {
            provider: Some("anthropic".to_string()),
            model: None,
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);

        let expected = crate::defaults::anthropic_default_models_env();
        assert!(
            !expected.is_empty(),
            "anthropic_default_models_env returned empty — SSOT lost its `latest: true` entries"
        );
        for (var, value) in &expected {
            let line = format!("{var}={value}");
            assert!(
                env.iter().any(|e| e == &line),
                "Anthropic provider must inject `{line}`, got: {env:?}"
            );
        }
    }

    #[test]
    fn test_switching_provider_ollama_to_anthropic() {
        let mut llm_ollama = LlmConfig {
            provider: Some("ollama".to_string()),
            model: Some("llama3.3".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm_ollama, crate::config::AnthropicEvidence::None);
        let llm_anthropic = configured_anthropic_llm();

        let with_ollama = apply_llm_config(COMPOSE_TEMPLATE, &llm_ollama).unwrap();
        let with_anthropic = apply_llm_config(COMPOSE_TEMPLATE, &llm_anthropic).unwrap();

        let env_ollama = get_claude_env(&with_ollama);
        let env_anthropic = get_claude_env(&with_anthropic);

        assert!(
            env_ollama
                .iter()
                .any(|e| e.starts_with("ANTHROPIC_BASE_URL=")),
            "Ollama must set ANTHROPIC_BASE_URL"
        );
        assert!(
            env_anthropic
                .iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://proxy:4000"),
            "Anthropic must route through the proxy passthrough, got: {env_anthropic:?}"
        );
        assert!(
            env_anthropic
                .iter()
                .any(|e| e == "CLAUDE_CODE_ATTRIBUTION_HEADER=0"),
            "Anthropic (proxy path) must still set the attribution header, got: {env_anthropic:?}"
        );
        assert!(
            !env_anthropic
                .iter()
                .any(|e| e.starts_with("ANTHROPIC_CUSTOM_MODEL_OPTION")),
            "Anthropic provider must NOT inject ANTHROPIC_CUSTOM_MODEL_OPTION — it is only \
             set for local providers. Got: {env_anthropic:?}"
        );
        assert_no_effort_level_forced(&env_ollama);
        assert_no_effort_level_forced(&env_anthropic);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_claude_version_is_pinned() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        );
        let yaml = result.expect("render_compose must succeed in test env");
        let expected = format!("CLAUDE_VERSION={}", crate::harness::claude_code_version());
        assert!(
            yaml.contains(&expected),
            "render_compose must inject {expected} (rendered length: {} chars)",
            yaml.len()
        );
        assert!(
            !yaml.contains("CLAUDE_VERSION=latest"),
            "render_compose must not contain CLAUDE_VERSION=latest"
        );
        assert!(
            !yaml.contains("CLAUDE_VERSION=stable"),
            "render_compose must not contain CLAUDE_VERSION=stable"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_workspace_mount_is_readwrite() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "testproj",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .expect("render_compose should succeed");

        assert!(yaml.contains("/workspace"), "workspace mount must exist");

        for line in yaml.lines() {
            if line.contains("/workspace") {
                assert!(
                    !line.contains(":ro"),
                    "workspace mount must be read-write, not read-only: {}",
                    line
                );
            }
        }
    }

    const ENTRYPOINT: &str = include_str!("../../../../containers/entrypoint.sh");

    #[test]
    fn test_entrypoint_mcp_config_has_default_port() {
        assert!(
            ENTRYPOINT.contains("MCP_HUB_PORT:-4000") || ENTRYPOINT.contains("MCP_HUB_PORT:=4000"),
            "entrypoint.sh must default MCP_HUB_PORT to 4000"
        );
    }

    #[test]
    fn test_mcp_os_config_skipped_when_no_token_file() {
        let tmp = tempfile::tempdir().unwrap();
        let nonexistent = tmp.path().join("no-such-token");
        let port_path = tmp.path().join("port");
        let result =
            apply_mcp_os_config_with_path(VALID_COMPOSE, &nonexistent, &port_path).unwrap();
        assert_eq!(
            result, VALID_COMPOSE,
            "yaml should be unchanged when token file is missing"
        );
    }

    #[test]
    fn test_mcp_os_config_skipped_when_token_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("empty-token");
        let port_path = tmp.path().join("port");
        std::fs::write(&token_path, "  \n").unwrap();
        let result = apply_mcp_os_config_with_path(VALID_COMPOSE, &token_path, &port_path).unwrap();
        assert_eq!(
            result, VALID_COMPOSE,
            "yaml should be unchanged when token is empty/whitespace"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_mcp_os_config_injects_when_token_exists() {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        let _guard = super::pin_direct_addressing(consts::LIMA_VZ_HOST_IP);
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("mcp-os-auth-token");
        let lock_path = tmp.path().join(consts::MCP_OS_LOCK_FILE);
        std::fs::write(&token_path, "test-uuid-token-abc").unwrap();
        lock::write(
            &lock_path,
            &LockFile::new(
                LockService::McpOs,
                std::process::id(),
                54321,
                "test-uuid-token-abc".into(),
            ),
        )
        .unwrap();

        let result = apply_mcp_os_config_with_path(VALID_COMPOSE, &token_path, &lock_path).unwrap();

        assert!(
            result.contains("WORKER_OS_URL="),
            "WORKER_OS_URL must be injected when lock.json exists.\nGot:\n{}",
            result
        );
        assert!(
            result.contains(":54321"),
            "WORKER_OS_URL must use port from lock.json.\nGot:\n{}",
            result
        );

        assert!(
            !result.contains("os-auth-token"),
            "the bearer reaches the hub through its secrets slot, never a file mount.\nGot:\n{}",
            result
        );
    }

    #[test]
    fn test_mcp_os_config_skips_when_port_file_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("mcp-os-auth-token");
        let port_path = tmp.path().join("no-such-port-file");
        std::fs::write(&token_path, "test-uuid-token-abc").unwrap();

        let result = apply_mcp_os_config_with_path(VALID_COMPOSE, &token_path, &port_path).unwrap();

        assert!(
            !result.contains("WORKER_OS_URL"),
            "Should not inject WORKER_OS_URL when port file is missing.\nGot:\n{}",
            result
        );
    }

    #[test]
    fn test_mcp_os_config_skips_when_port_file_invalid() {
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("mcp-os-auth-token");
        let port_path = tmp.path().join("bad-port");
        std::fs::write(&token_path, "test-uuid-token-abc").unwrap();
        std::fs::write(&port_path, "not-a-number").unwrap();

        let result = apply_mcp_os_config_with_path(VALID_COMPOSE, &token_path, &port_path).unwrap();

        assert!(
            !result.contains("WORKER_OS_URL"),
            "Should not inject WORKER_OS_URL when port file has invalid content.\nGot:\n{}",
            result
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_mcp_os_gateway_url_uses_gateway_not_bind_addr() {
        let port: u16 = 12345;
        let _direct = super::pin_direct_addressing(consts::LIMA_VZ_HOST_IP);
        let url = mcp_os_gateway_url(port);
        assert_eq!(
            url,
            format!("http://{}:{port}", consts::HOST_GATEWAY_ALIAS),
            "direct: containers reach mcp-os via the canonical alias, port unchanged"
        );
        assert!(
            !url.contains("0.0.0.0"),
            "mcp_os_gateway_url must not use 0.0.0.0 — containers can't route to it"
        );

        let _mirrored = super::pin_mirrored_addressing();
        assert_eq!(
            mcp_os_gateway_url(port),
            format!("http://{}:{}", consts::HOST_GATEWAY_ALIAS, port ^ 0x4000),
            "mirrored: URL uses the relay port, not the bind port"
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_mcp_os_config_injects_worker_url_into_hub() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        let url = mcp_os_gateway_url(4007);
        inject_worker_env(&mut doc, "WORKER_OS_URL", &url);

        let hub = doc.get("services").unwrap().get("mcp-hub").unwrap();
        let env_seq = hub.get("environment").unwrap().as_sequence().unwrap();
        let has_os_url = env_seq
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.starts_with("WORKER_OS_URL=")));
        assert!(has_os_url, "WORKER_OS_URL should be in mcp-hub env");
    }

    #[test]
    fn test_mcp_os_config_skipped_when_token_is_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("mcp-os-auth-token");
        std::fs::create_dir(&token_path).unwrap();
        let port_path = tmp.path().join("mcp-os-port");

        let result = apply_mcp_os_config_with_path(VALID_COMPOSE, &token_path, &port_path).unwrap();
        assert_eq!(
            result, VALID_COMPOSE,
            "yaml should be unchanged when token path is a directory"
        );
    }

    #[test]
    fn test_mcp_os_config_skipped_when_token_path_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let token_path = tmp.path().join("does-not-exist");
        let port_path = tmp.path().join("does-not-exist-port");

        let result = apply_mcp_os_config_with_path(VALID_COMPOSE, &token_path, &port_path).unwrap();
        assert_eq!(
            result, VALID_COMPOSE,
            "yaml should be unchanged when token file is absent"
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_mcp_os_config_not_in_claude_env() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        let url = mcp_os_gateway_url(4007);
        inject_worker_env(&mut doc, "WORKER_OS_URL", &url);

        let claude = doc.get("services").unwrap().get("claude").unwrap();
        let env_seq = claude.get("environment").unwrap().as_sequence().unwrap();
        let has_mcp_os = env_seq
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("MCP_OS_")));
        assert!(!has_mcp_os, "MCP_OS_* must NOT be in claude container env");
    }

    const COMPOSE_WITH_OAUTH_PLUGIN: &str = r#"
services:
  mcp-hub:
    image: speedwave-mcp-hub:latest
  mcp-slack:
    image: speedwave-mcp-slack:latest
    environment:
      - PORT=3000
  mcp-glpi:
    image: speedwave-mcp-glpi:latest
    environment:
      - PORT=3000
    volumes:
      - /run/speedwave-secrets/test/mcp-glpi/tokens:/tokens:ro
"#;

    fn oauth_plugin_enabled() -> crate::config::ResolvedIntegrationsConfig {
        let mut resolved = crate::config::ResolvedIntegrationsConfig {
            slack: true,
            ..Default::default()
        };
        resolved.plugins.insert("glpi".to_string(), true);
        resolved
    }

    fn service_volumes(doc: &serde_yaml_ng::Value, service: &str) -> Vec<String> {
        doc["services"][service]["volumes"]
            .as_sequence()
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn oauth_plugin_gets_fixed_compat_url_and_bearer_mount() {
        let tmp = tempfile::tempdir().unwrap();
        let result = apply_oauth_compat_in(
            tmp.path(),
            COMPOSE_WITH_OAUTH_PLUGIN,
            "test",
            &oauth_plugin_enabled(),
            &[oauth_plugin_manifest("glpi")],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        let env = service_env(&doc, "mcp-glpi");
        assert_eq!(
            find_env_value(&env, "WORKER_OAUTH_URL="),
            Some(consts::OAUTH_COMPAT_URL.to_string())
        );
        assert!(service_volumes(&doc, "mcp-glpi")
            .iter()
            .any(|v| v.ends_with(":/secrets/oauth-auth-token-glpi:ro")));
    }

    #[test]
    fn oauth_compat_bearer_file_holds_the_fixed_placeholder_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join(consts::OAUTH_SUBDIR).join("test");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::write(state_dir.join("bearer-glpi"), "random-from-an-old-version").unwrap();

        apply_oauth_compat_in(
            tmp.path(),
            COMPOSE_WITH_OAUTH_PLUGIN,
            "test",
            &oauth_plugin_enabled(),
            &[oauth_plugin_manifest("glpi")],
        )
        .unwrap();

        let bearer_file = state_dir.join("bearer-glpi");
        assert_eq!(
            std::fs::read_to_string(&bearer_file).unwrap(),
            consts::OAUTH_COMPAT_BEARER
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&bearer_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "bearer file must be chmod 600");
        }
    }

    #[test]
    fn oauth_compat_skips_builtins_plugins_without_oauth_and_disabled_plugins() {
        let tmp = tempfile::tempdir().unwrap();
        let plain: crate::plugin::PluginManifest = serde_json::from_str(
            r#"{"name":"plain","service_id":"plain","slug":"plain","version":"1.0.0","description":"d"}"#,
        )
        .unwrap();
        let mut resolved = oauth_plugin_enabled();
        resolved.plugins.insert("plain".to_string(), true);
        resolved.plugins.insert("off".to_string(), false);

        let result = apply_oauth_compat_in(
            tmp.path(),
            COMPOSE_WITH_OAUTH_PLUGIN,
            "test",
            &resolved,
            &[plain, oauth_plugin_manifest("off")],
        )
        .unwrap();

        assert_eq!(result, COMPOSE_WITH_OAUTH_PLUGIN);
    }

    #[test]
    fn oauth_compat_leaves_builtin_workers_without_url_and_bearer() {
        let tmp = tempfile::tempdir().unwrap();
        let result = apply_oauth_compat_in(
            tmp.path(),
            COMPOSE_WITH_OAUTH_PLUGIN,
            "test",
            &oauth_plugin_enabled(),
            &[oauth_plugin_manifest("glpi")],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        for service in ["mcp-slack", "mcp-hub"] {
            assert!(find_env_value(&service_env(&doc, service), "WORKER_OAUTH_URL=").is_none());
            assert!(!service_volumes(&doc, service)
                .iter()
                .any(|v| v.contains("oauth-auth-token")));
        }
    }

    #[test]
    fn oauth_compat_render_ignores_leftovers_of_the_removed_host_process() {
        let tmp = tempfile::tempdir().unwrap();
        let render = || {
            apply_oauth_compat_in(
                tmp.path(),
                COMPOSE_WITH_OAUTH_PLUGIN,
                "test",
                &oauth_plugin_enabled(),
                &[oauth_plugin_manifest("glpi")],
            )
            .unwrap()
        };
        let before = render();

        let state_dir = tmp.path().join(consts::OAUTH_SUBDIR).join("test");
        std::fs::write(
            state_dir.join(consts::PER_PROJECT_LOCK_FILE),
            format!(
                r#"{{"service":"oauth","pid":{},"port":49301,"authToken":"t","transport":"http"}}"#,
                std::process::id()
            ),
        )
        .unwrap();
        std::fs::write(state_dir.join(".bearer-map.json"), r#"{"b":"glpi"}"#).unwrap();

        assert_eq!(render(), before);
    }

    #[test]
    fn oauth_compat_errors_when_the_plugin_service_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let result = apply_oauth_compat_in(
            tmp.path(),
            "services:\n  mcp-hub:\n    image: hub\n",
            "test",
            &oauth_plugin_enabled(),
            &[oauth_plugin_manifest("glpi")],
        );
        assert!(
            result.is_err(),
            "a missing plugin service must be an error, not a silent no-op"
        );
    }
    fn oauth_plugin_manifest(slug: &str) -> crate::plugin::PluginManifest {
        let json = format!(
            r#"{{
                "name": "{slug}", "service_id": "{slug}", "slug": "{slug}",
                "version": "1.0.0", "description": "d",
                "auth_fields": [{{"key":"client_id","label":"id","field_type":"text","placeholder":"","is_secret":false,"oauth_flow":true}}],
                "oauth": {{"grant_type":"authorization_code","token_url":"https://idp/token","authorize_url":"https://idp/authorize","client_id_field":"client_id"}}
            }}"#
        );
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn host_worker_warnings_mcp_os_gated_on_token_file() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(host_worker_warnings(tmp.path(), "p", "services: {}").is_empty());
        std::fs::write(tmp.path().join(consts::MCP_OS_AUTH_TOKEN_FILE), "t").unwrap();
        let w = host_worker_warnings(tmp.path(), "p", "services: {}");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("mcp-os"));
        let w = host_worker_warnings(tmp.path(), "p", "WORKER_OS_URL=x");
        assert!(w.is_empty());
    }

    fn service_env(doc: &serde_yaml_ng::Value, service_name: &str) -> Vec<String> {
        doc.get("services")
            .and_then(|s| s.get(service_name))
            .and_then(|s| s.get("environment"))
            .and_then(|e| e.as_sequence())
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn test_read_lock_port_reads_lock_json_when_present() {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("lock.json");
        lock::write(
            &lock_path,
            &LockFile::new(LockService::PiiNer, 12345, 49215, "tok".into()),
        )
        .unwrap();

        assert_eq!(read_lock_port(&lock_path, LockService::PiiNer), Some(49215));
    }

    #[test]
    fn test_read_lock_port_returns_none_when_lock_json_absent() {
        use crate::host_mcp_process::lock::LockService;
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("lock.json");

        assert_eq!(read_lock_port(&lock_path, LockService::PiiNer), None);
    }

    #[test]
    fn test_read_lock_port_returns_none_when_wrong_service_tag() {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("lock.json");
        lock::write(
            &lock_path,
            &LockFile::new(LockService::PiiNer, 12345, 49215, "tok".into()),
        )
        .unwrap();

        assert_eq!(read_lock_port(&lock_path, LockService::McpOs), None);
    }

    #[test]
    fn test_security_check_mcp_os_auth_token_forbidden_in_claude() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - MCP_OS_AUTH_TOKEN=550e8400-e29b-41d4-a716-446655440000
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoTokensClaude),
            "MCP_OS_AUTH_TOKEN should be FORBIDDEN in claude container"
        );
    }

    #[test]
    fn test_security_check_no_tokens_in_hub() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-hub:
    image: speedwave-mcp-hub:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    environment:
      - PORT=4000
      - WORKER_SLACK_URL=http://mcp-slack:3000
      - SLACK_TOKEN=xoxb-12345
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoTokensHub && v.message.contains("SLACK_TOKEN")),
            "SLACK_TOKEN in hub env should trigger NO_TOKENS_HUB violation"
        );
    }

    #[test]
    fn test_security_check_hub_worker_urls_allowed() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = valid_compose_yaml();
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoTokensHub),
            "WORKER_*_URL in hub env should NOT trigger NO_TOKENS_HUB"
        );
    }

    #[test]
    fn test_security_check_missing_user_field() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ContainerUser),
            "Should flag missing user field"
        );
    }

    #[test]
    fn test_security_check_wrong_user_value() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  evil-addon:
    image: evil:latest
    user: "root"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
"#
        .to_string();
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ContainerUser && v.container == "evil-addon"),
            "Should flag wrong user value"
        );
    }

    #[test]
    fn test_security_check_correct_user_passes() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  my-addon:
    image: addon:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
"#,
            user = container_user()
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::ContainerUser),
            "Correct user should not trigger violation"
        );
    }

    #[test]
    fn test_add_service_volume_creates_volumes_key() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        add_service_volume(
            &mut doc,
            "mcp-hub",
            "/tmp/test-token:/secrets/os-auth-token:ro",
        )
        .unwrap();

        let hub = doc.get("services").unwrap().get("mcp-hub").unwrap();
        let vols = hub.get("volumes").unwrap().as_sequence().unwrap();
        assert_eq!(vols.len(), 1);
        assert_eq!(
            vols[0].as_str().unwrap(),
            "/tmp/test-token:/secrets/os-auth-token:ro"
        );
    }

    #[test]
    fn add_service_volume_errors_when_the_service_is_absent() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  claude:\n    image: test\n").unwrap();
        let result = add_service_volume(
            &mut doc,
            "mcp-hub",
            "/tmp/test-token:/secrets/os-auth-token:ro",
        );
        assert!(
            result.is_err(),
            "a missing mcp-hub service must hard-fail, not silently drop the mount"
        );
    }

    #[test]
    fn add_service_volume_errors_when_the_service_is_not_a_mapping() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  mcp-hub: not-a-mapping\n").unwrap();
        let result = add_service_volume(
            &mut doc,
            "mcp-hub",
            "/tmp/test-token:/secrets/os-auth-token:ro",
        );
        assert!(
            result.is_err(),
            "a malformed mcp-hub service must hard-fail, not silently drop the mount"
        );
    }

    #[test]
    fn add_service_volume_errors_when_service_absent() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  claude:\n    image: test\n").unwrap();
        let result = add_service_volume(&mut doc, "mcp-slack", "/tmp/x:/secrets/x:ro");
        assert!(
            result.is_err(),
            "a missing target service must hard-fail, not silently drop the mount"
        );
    }

    #[test]
    fn add_service_volume_creates_missing_volumes_key() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  mcp-slack:\n    image: x\n").unwrap();
        add_service_volume(&mut doc, "mcp-slack", "/tmp/x:/secrets/x:ro").unwrap();
        let vols = doc["services"]["mcp-slack"]["volumes"]
            .as_sequence()
            .unwrap();
        assert!(vols
            .iter()
            .any(|v| v.as_str() == Some("/tmp/x:/secrets/x:ro")));
    }

    #[test]
    fn add_service_volume_appends_to_existing_sequence() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            "services:\n  mcp-slack:\n    volumes:\n      - /existing:/existing:ro\n",
        )
        .unwrap();
        add_service_volume(&mut doc, "mcp-slack", "/tmp/x:/secrets/x:ro").unwrap();
        let vols = doc
            .get("services")
            .unwrap()
            .get("mcp-slack")
            .unwrap()
            .get("volumes")
            .unwrap()
            .as_sequence()
            .unwrap();
        assert_eq!(vols.len(), 2);
        assert_eq!(vols[1].as_str().unwrap(), "/tmp/x:/secrets/x:ro");
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_contains_ide_lock_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let expected = format!(
            "{}:/home/speedwave/.claude/ide:ro",
            to_engine_path(&data_dir.path().join("ide-bridge").join("test-project")).unwrap()
        );
        assert!(
            yaml.contains(&expected),
            "Rendered compose must contain the project's ide-bridge mount: {expected}\nGot:\n{}",
            yaml.lines()
                .filter(|l| l.contains("ide"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_sets_owner_only_perms_on_generated_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();

        let mode_of =
            |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode_of(&data_dir.path().join("ide-bridge")),
            0o700,
            "the ide-bridge directory must be owner-only"
        );
        assert_eq!(
            mode_of(&data_dir.path().join("ide-bridge").join("test-project")),
            0o700,
            "ide_lock_dir must be owner-only"
        );
        assert_eq!(
            mode_of(
                &data_dir
                    .path()
                    .join("usage")
                    .join("test-project")
                    .join("proxy")
            ),
            0o700,
            "proxy_usage_dir must be owner-only"
        );
    }

    #[test]
    fn test_compose_template_has_ide_lock_dir_placeholder() {
        assert!(
            COMPOSE_TEMPLATE.contains("${IDE_LOCK_DIR}"),
            "compose.template.yml must contain ${{IDE_LOCK_DIR}} placeholder"
        );
    }

    #[test]
    fn test_compose_template_has_host_gateway_placeholder() {
        assert!(
            COMPOSE_TEMPLATE.contains("${HOST_GATEWAY}"),
            "compose.template.yml must contain ${{HOST_GATEWAY}} placeholder for extra_hosts"
        );
    }

    #[test]
    fn test_container_user_returns_unprivileged_value() {
        assert_eq!(
            container_user(),
            "1000:1000",
            "macOS/Windows must use 1000:1000"
        );
    }

    #[test]
    fn test_compose_template_has_container_user_placeholder() {
        assert!(
            COMPOSE_TEMPLATE.contains("${CONTAINER_USER}"),
            "compose.template.yml must contain ${{CONTAINER_USER}} placeholder"
        );
        assert!(
            !COMPOSE_TEMPLATE.contains("user: \"1000:1000\""),
            "compose.template.yml must not contain hardcoded user: \"1000:1000\""
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_substitutes_container_user() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: vec![],
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            !result.contains("${CONTAINER_USER}"),
            "render_compose must substitute ${{CONTAINER_USER}}"
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
        let claude_user = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("user"))
            .and_then(|u| u.as_str())
            .expect("claude service must have user field");
        assert_eq!(claude_user, container_user());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_injects_bundled_plugins_from_ssot() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: vec![],
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            !yaml.contains("${BUNDLED_PLUGINS}") && !yaml.contains("${BUNDLED_PLUGIN_MARKETPLACE}"),
            "render must substitute the bundled-plugin placeholders"
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let env_seq = doc["services"]["claude"]["environment"]
            .as_sequence()
            .expect("claude.environment must be a sequence");
        let plugins_entry = env_seq
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| s.starts_with("SPEEDWAVE_BUNDLED_PLUGINS="))
            .expect("SPEEDWAVE_BUNDLED_PLUGINS entry present");
        assert_eq!(
            plugins_entry,
            format!(
                "SPEEDWAVE_BUNDLED_PLUGINS={}",
                defaults::BUNDLED_PLUGINS.join(",")
            ),
            "env must carry the SSOT plugin list"
        );
        let mp_entry = env_seq
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| s.starts_with("SPEEDWAVE_BUNDLED_PLUGIN_MARKETPLACE="))
            .expect("marketplace entry present");
        assert_eq!(
            mp_entry,
            format!(
                "SPEEDWAVE_BUNDLED_PLUGIN_MARKETPLACE={}",
                defaults::BUNDLED_PLUGIN_MARKETPLACE
            )
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_substitutes_host_gateway() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: vec![],
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            !result.contains("${HOST_GATEWAY}"),
            "render_compose must substitute ${{HOST_GATEWAY}}"
        );
        let expected_ip = host_gateway_ip().expect("test");
        assert!(
            result.contains(&expected_ip),
            "rendered compose must contain host gateway IP {expected_ip}"
        );
    }

    #[test]
    fn test_compose_template_has_ide_host_override_placeholder() {
        assert!(
            COMPOSE_TEMPLATE.contains("${IDE_HOST_OVERRIDE}"),
            "compose.template.yml must contain ${{IDE_HOST_OVERRIDE}} placeholder"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_substitutes_ide_host_override() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: vec![],
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            !result.contains("${IDE_HOST_OVERRIDE}"),
            "render_compose must substitute ${{IDE_HOST_OVERRIDE}}"
        );
        let expected = ide_host_override();
        assert!(
            result.contains(&format!("CLAUDE_CODE_IDE_HOST_OVERRIDE={expected}")),
            "rendered compose must contain CLAUDE_CODE_IDE_HOST_OVERRIDE={expected}"
        );
    }

    #[test]
    fn test_ide_host_override_uses_gateway_hostname() {
        let host = ide_host_override();
        assert!(
            !host.contains("127.0.0.1"),
            "IDE host override must NOT be 127.0.0.1 — that's the container loopback"
        );
        assert!(
            !host.contains("0.0.0.0"),
            "IDE host override must NOT be 0.0.0.0"
        );
        assert_eq!(host, consts::HOST_GATEWAY_ALIAS);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_claude_env_has_ide_host_override() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .expect("claude service must have environment");

        let has_override = claude_env.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.starts_with("CLAUDE_CODE_IDE_HOST_OVERRIDE="))
        });
        assert!(
            has_override,
            "CLAUDE_CODE_IDE_HOST_OVERRIDE must be in claude service environment"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_claude_env_has_no_flicker() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .expect("claude service must have environment");

        let has_no_flicker = claude_env
            .iter()
            .any(|v| v.as_str() == Some("CLAUDE_CODE_NO_FLICKER=1"));
        assert!(
            has_no_flicker,
            "CLAUDE_CODE_NO_FLICKER=1 must be in claude service environment \
             (mitigates PTY backpressure by reducing ANSI frame size)"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_claude_env_has_no_effort_level() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();

        let claude_env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .expect("claude service must have environment");

        let has_effort_level = claude_env.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.starts_with("CLAUDE_CODE_EFFORT_LEVEL"))
        });
        assert!(
            !has_effort_level,
            "CLAUDE_CODE_EFFORT_LEVEL must NOT be in claude service environment — it would block the user's /effort"
        );

        let has_auto_connect = claude_env
            .iter()
            .any(|v| v.as_str() == Some("CLAUDE_CODE_AUTO_CONNECT_IDE=true"));
        assert!(
            has_auto_connect,
            "CLAUDE_CODE_AUTO_CONNECT_IDE=true must be in claude service environment"
        );
    }

    #[test]
    fn test_security_no_ports_on_each_worker() {
        let data_dir = tempfile::tempdir().unwrap();
        for name in [
            "claude",
            "mcp-hub",
            "mcp-slack",
            "mcp-sharepoint",
            "mcp-redmine",
            "mcp-gitlab",
        ] {
            let yaml = format!(
                r#"
version: "3"
services:
  {name}:
    image: test:latest
    read_only: true
    cap_drop: [ALL]
    security_opt: [no-new-privileges:true]
    tmpfs: ["/tmp:noexec,nosuid,size=64m"]
    ports:
      - "127.0.0.1:4000:4000"
"#
            );
            let violations = SecurityCheck::run_with_data_dir(
                &yaml,
                "test",
                &[],
                &test_expected_paths(),
                data_dir.path(),
            );
            assert!(
                violations
                    .iter()
                    .any(|v| v.rule == SecurityRule::NoPortsWorkers),
                "{name} with ports should trigger NO_PORTS_WORKERS"
            );
        }
    }

    #[test]
    fn test_security_worker_without_ports_passes() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-slack:
    image: speedwave-mcp-slack:latest
    read_only: true
    cap_drop: [ALL]
    security_opt: [no-new-privileges:true]
    tmpfs: ["/tmp:noexec,nosuid,size=64m"]
    environment:
      - PORT=3000
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoPortsWorkers),
            "Worker without ports should pass"
        );
    }

    #[test]
    fn test_internal_only_covers_all_template_services() {
        let doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(COMPOSE_TEMPLATE).expect("compose template must be valid YAML");
        let services = get_services(&doc).expect("compose template must have services");

        for (name, _) in &services {
            assert!(
                consts::BUILT_IN_SERVICES.contains(&name.as_str()),
                "Service '{}' in compose.template.yml is not listed in consts::BUILT_IN_SERVICES. \
                 If this is a new built-in service, add it to consts::BUILT_IN_SERVICES. \
                 If it's an addon placeholder, this test needs updating.",
                name
            );
        }
    }

    #[test]
    fn test_security_addon_service_ports_allowed() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:latest
    read_only: true
    cap_drop: [ALL]
    security_opt: [no-new-privileges:true]
    tmpfs: ["/tmp:noexec,nosuid,size=64m"]
    ports:
      - "127.0.0.1:4006:4006"
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoPortsWorkers),
            "Addon services may expose ports (they are not in consts::BUILT_IN_SERVICES)"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_rejects_invalid_project_name() {
        let data_dir = tempfile::tempdir().unwrap();
        let resolved = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: LlmConfig::default(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig::default();
        assert!(render_compose_isolated(
            data_dir.path(),
            "",
            "/tmp/proj",
            &resolved,
            &integrations,
            None,
            &HostBridgesInfo::default()
        )
        .is_err());
        assert!(render_compose_isolated(
            data_dir.path(),
            "../evil",
            "/tmp/proj",
            &resolved,
            &integrations,
            None,
            &HostBridgesInfo::default()
        )
        .is_err());
        assert!(render_compose_isolated(
            data_dir.path(),
            &"a".repeat(64),
            "/tmp/proj",
            &resolved,
            &integrations,
            None,
            &HostBridgesInfo::default()
        )
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_secret_store_write_secures_the_secrets_directories() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let original_mode = std::fs::metadata(data_dir).unwrap().permissions().mode() & 0o777;

        write_secret(data_dir, "proj", "slack", "access_token", "v");
        let secrets_dir = data_dir.join("secrets").join("proj");

        assert_eq!(
            std::fs::metadata(&secrets_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "secrets/<project> should be 0o700"
        );
        assert_eq!(
            std::fs::metadata(data_dir.join("secrets"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "secrets/ parent should be 0o700"
        );
        assert_eq!(
            std::fs::metadata(data_dir).unwrap().permissions().mode() & 0o777,
            original_mode,
            "data_dir itself should not have been changed"
        );
    }

    #[test]
    fn test_compose_output_path_rejects_invalid_name() {
        let data_dir = tempfile::tempdir().unwrap();
        assert!(compose_output_path_in(data_dir.path(), "").is_err());
        assert!(compose_output_path_in(data_dir.path(), "../evil").is_err());
        assert!(compose_output_path_in(data_dir.path(), &"a".repeat(64)).is_err());
    }

    #[test]
    fn test_integrations_filter_removes_disabled_service() {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();

        let services = doc.get("services").unwrap().as_mapping().unwrap();
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-slack".into())));

        let integrations = ResolvedIntegrationsConfig {
            slack: false,
            ..Default::default()
        };

        let yaml = serde_yaml_ng::to_string(&doc).unwrap();
        let filtered =
            apply_integrations_filter(&yaml, &integrations, "speedwave_test_network", &[]).unwrap();

        let filtered_doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let filtered_services = filtered_doc.get("services").unwrap().as_mapping().unwrap();

        assert!(!filtered_services.contains_key(serde_yaml_ng::Value::String("mcp-slack".into())));
        assert!(filtered_services.contains_key(serde_yaml_ng::Value::String("claude".into())));
        assert!(filtered_services.contains_key(serde_yaml_ng::Value::String("mcp-hub".into())));
    }

    #[test]
    fn test_integrations_filter_removes_worker_url_from_hub() {
        let integrations = ResolvedIntegrationsConfig {
            gitlab: false,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();

        let hub_env = doc
            .get("services")
            .and_then(|s| s.get("mcp-hub"))
            .and_then(|h| h.get("environment"))
            .and_then(|e| e.as_sequence())
            .unwrap();

        let has_gitlab_url = hub_env.iter().any(|v| {
            v.as_str()
                .map(|s| s.starts_with("WORKER_GITLAB_URL="))
                .unwrap_or(false)
        });
        assert!(
            !has_gitlab_url,
            "WORKER_GITLAB_URL should be removed from hub env"
        );
    }

    #[test]
    fn test_integrations_filter_injects_enabled_services() {
        let integrations = ResolvedIntegrationsConfig {
            slack: true,
            sharepoint: true,
            gitlab: true,
            os_calendar: true,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let env = get_hub_env_seq(&doc);
        let enabled_var =
            find_env_value(&env, "ENABLED_SERVICES=").expect("ENABLED_SERVICES should be injected");

        assert!(enabled_var.contains("slack"));
        assert!(enabled_var.contains("sharepoint"));
        assert!(enabled_var.contains("gitlab"));
        assert!(!enabled_var.contains("redmine"));
        assert!(enabled_var.contains("os"));
    }

    #[test]
    fn test_enabled_hub_service_ids() {
        let default_ids = enabled_hub_service_ids(&ResolvedIntegrationsConfig::default(), &[]);
        assert!(default_ids.is_empty());

        let mut cfg = ResolvedIntegrationsConfig {
            slack: true,
            gitlab: true,
            os_calendar: true,
            ..ResolvedIntegrationsConfig::default()
        };
        cfg.plugins.insert("example-plugin".to_string(), true);
        cfg.plugins.insert("disabled-one".to_string(), false);
        cfg.plugins.insert("stallion".to_string(), true);

        let tmp = tempfile::tempdir().unwrap();
        let mcp_manifest =
            fixture_verified_plugin("example-plugin", Some("example-plugin"), tmp.path(), None)
                .manifest()
                .clone();
        let resource_only_manifest = fixture_verified_plugin("stallion", None, tmp.path(), None)
            .manifest()
            .clone();
        let manifests = [mcp_manifest, resource_only_manifest];

        let ids = enabled_hub_service_ids(&cfg, &manifests);
        assert!(ids.contains(&"slack".to_string()));
        assert!(ids.contains(&"gitlab".to_string()));
        assert!(ids.contains(&"os".to_string()));
        assert!(ids.contains(&"example-plugin".to_string()));
        assert!(!ids.contains(&"redmine".to_string()));
        assert!(!ids.contains(&"disabled-one".to_string()));
        assert!(
            !ids.contains(&"stallion".to_string()),
            "a resource-only plugin (no service_id) must never be discovered as a hub service"
        );
        assert!(!ids.contains(&"claude".to_string()));
        assert!(!ids.contains(&"mcp-hub".to_string()));
    }

    #[test]
    fn test_integrations_filter_all_disabled_keeps_claude_and_hub() {
        let integrations = ResolvedIntegrationsConfig::default();

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let services = doc.get("services").unwrap().as_mapping().unwrap();

        assert!(services.contains_key(serde_yaml_ng::Value::String("claude".into())));
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-hub".into())));
        assert!(!services.contains_key(serde_yaml_ng::Value::String("mcp-slack".into())));
    }

    #[test]
    fn test_integrations_filter_disabled_os_services_injected() {
        let integrations = ResolvedIntegrationsConfig {
            os_calendar: true,
            os_notes: true,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let env = get_hub_env_seq(&doc);
        let disabled_os_var = find_env_value(&env, "DISABLED_OS_SERVICES=")
            .expect("DISABLED_OS_SERVICES should be injected");

        assert!(disabled_os_var.contains("reminders"));
        assert!(disabled_os_var.contains("mail"));
        assert!(!disabled_os_var.contains("calendar"));
        assert!(!disabled_os_var.contains("notes"));
    }

    #[test]
    fn test_integrations_filter_no_disabled_os_when_all_os_enabled() {
        let integrations = ResolvedIntegrationsConfig {
            os_reminders: true,
            os_calendar: true,
            os_mail: true,
            os_notes: true,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let env = get_hub_env_seq(&doc);

        assert!(
            find_env_value(&env, "DISABLED_OS_SERVICES=").is_none(),
            "DISABLED_OS_SERVICES should not be present when all OS integrations enabled"
        );
    }

    #[test]
    fn test_integrations_filter_office_enabled_keeps_service_and_office_network() {
        let mut integrations = all_enabled_integrations();
        integrations.office = true;
        let filtered = apply_integrations_filter(
            VALID_COMPOSE_ALL_WORKERS,
            &integrations,
            "speedwave_test_network",
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();

        let services = doc.get("services").unwrap().as_mapping().unwrap();
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-office".into())));
        let office_nets: Vec<&str> = services
            .get(serde_yaml_ng::Value::String("mcp-office".into()))
            .and_then(|s| s.get("networks"))
            .and_then(|n| n.as_sequence())
            .map(|seq| seq.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(office_nets, vec!["speedwave_test_network_office"]);
        let hub_nets: Vec<&str> = services
            .get(serde_yaml_ng::Value::String("mcp-hub".into()))
            .and_then(|s| s.get("networks"))
            .and_then(|n| n.as_sequence())
            .map(|seq| seq.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert!(hub_nets.contains(&"speedwave_test_network"));
        assert!(hub_nets.contains(&"speedwave_test_network_office"));
        assert!(doc
            .get("networks")
            .and_then(|n| n.get("speedwave_test_network_office"))
            .is_some());
        let env = get_hub_env_seq(&doc);
        assert!(env.iter().any(|e| e.starts_with("WORKER_OFFICE_URL=")));
    }

    #[test]
    fn test_integrations_filter_office_disabled_removes_service_and_office_network() {
        let mut integrations = all_enabled_integrations();
        integrations.office = false;
        let filtered = apply_integrations_filter(
            VALID_COMPOSE_ALL_WORKERS,
            &integrations,
            "speedwave_test_network",
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();

        let services = doc.get("services").unwrap().as_mapping().unwrap();
        assert!(!services.contains_key(serde_yaml_ng::Value::String("mcp-office".into())));
        assert!(doc
            .get("networks")
            .and_then(|n| n.get("speedwave_test_network_office"))
            .is_none());
        let hub_nets: Vec<&str> = services
            .get(serde_yaml_ng::Value::String("mcp-hub".into()))
            .and_then(|s| s.get("networks"))
            .and_then(|n| n.as_sequence())
            .map(|seq| seq.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(hub_nets, vec!["speedwave_test_network"]);
        let env = get_hub_env_seq(&doc);
        assert!(!env.iter().any(|e| e.starts_with("WORKER_OFFICE_URL=")));
        let enabled = find_env_value(&env, "ENABLED_SERVICES=").unwrap_or_default();
        assert!(!enabled.split(',').any(|s| s == "office"));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_with_mixed_enabled_disabled_end_to_end() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            sharepoint: true,
            gitlab: true,
            github: true,
            os_calendar: true,
            ..Default::default()
        };

        let result = render_compose_isolated(
            data_dir.path(),
            "test-e2e",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        );
        let yaml = result.expect("render_compose should succeed in test env");

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let services = doc.get("services").unwrap().as_mapping().unwrap();

        assert!(
            !services.contains_key(serde_yaml_ng::Value::String("mcp-slack".into())),
            "mcp-slack should be removed when slack is disabled"
        );

        assert!(services.contains_key(serde_yaml_ng::Value::String("claude".into())));
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-hub".into())));

        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-sharepoint".into())));
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-gitlab".into())));
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-github".into())));

        let env = get_hub_env_seq(&doc);
        let enabled_str = find_env_value(&env, "ENABLED_SERVICES=")
            .expect("ENABLED_SERVICES should be in hub env");

        assert!(
            !enabled_str.contains("slack"),
            "ENABLED_SERVICES should not contain 'slack'"
        );
        assert!(
            enabled_str.contains("sharepoint"),
            "ENABLED_SERVICES should contain 'sharepoint'"
        );
        assert!(
            enabled_str.contains("gitlab"),
            "ENABLED_SERVICES should contain 'gitlab'"
        );
        assert!(
            enabled_str.contains("github"),
            "ENABLED_SERVICES should contain 'github'"
        );
        assert!(
            enabled_str.contains("os"),
            "ENABLED_SERVICES should contain 'os' (calendar is enabled)"
        );

        let disabled_os_str = find_env_value(&env, "DISABLED_OS_SERVICES=")
            .expect("DISABLED_OS_SERVICES should be in hub env");

        assert!(disabled_os_str.contains("reminders"));
        assert!(disabled_os_str.contains("mail"));
        assert!(disabled_os_str.contains("notes"));
        assert!(!disabled_os_str.contains("calendar"));
    }

    #[test]
    fn test_all_disabled_removes_all_mcp_services() {
        let integrations = ResolvedIntegrationsConfig::default();

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let services = doc.get("services").unwrap().as_mapping().unwrap();

        assert!(!services.contains_key(serde_yaml_ng::Value::String("mcp-slack".into())));
        assert!(
            !services.contains_key(serde_yaml_ng::Value::String("mcp-sharepoint".into()))
                || !VALID_COMPOSE.contains("mcp-sharepoint")
        );

        assert!(services.contains_key(serde_yaml_ng::Value::String("claude".into())));
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-hub".into())));

        let env = get_hub_env_seq(&doc);

        let enabled_var =
            find_env_value(&env, "ENABLED_SERVICES=").expect("ENABLED_SERVICES should be injected");
        assert!(
            enabled_var.is_empty(),
            "ENABLED_SERVICES should be empty when all integrations disabled, got: '{}'",
            enabled_var
        );

        let claude_env_seq = get_service_env_seq(&doc, "claude");
        assert!(
            !claude_env_seq.is_empty(),
            "claude.environment must be present"
        );
        let claude_enabled_var = find_env_value(&claude_env_seq, "ENABLED_SERVICES=")
            .expect("ENABLED_SERVICES must be injected into the claude container");
        assert!(
            claude_enabled_var.is_empty(),
            "claude ENABLED_SERVICES should be empty when all integrations disabled, got: '{}'",
            claude_enabled_var
        );

        let has_worker_url = env
            .iter()
            .any(|s| s.starts_with("WORKER_") && s.contains("_URL="));
        assert!(
            !has_worker_url,
            "All WORKER_*_URL vars should be removed when all integrations disabled"
        );

        let disabled_os_var = find_env_value(&env, "DISABLED_OS_SERVICES=")
            .expect("DISABLED_OS_SERVICES should be injected");
        assert!(disabled_os_var.contains("reminders"));
        assert!(disabled_os_var.contains("calendar"));
        assert!(disabled_os_var.contains("mail"));
        assert!(disabled_os_var.contains("notes"));
    }

    #[test]
    fn test_all_disabled_passes_security_check() {
        let integrations = ResolvedIntegrationsConfig::default();
        let tmp = tempfile::tempdir().unwrap();
        let yaml = with_hub_policy_and_audit_mounts(&valid_compose_yaml(), tmp.path(), "test");
        let filtered =
            apply_integrations_filter(&yaml, &integrations, "speedwave_test_network", &[]).unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            &filtered,
            "test",
            &[],
            &test_expected_paths(),
            tmp.path(),
        );
        assert!(
            violations.is_empty(),
            "All-disabled compose should pass security check. Violations: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_single_enabled_keeps_only_that_service() {
        let integrations = ResolvedIntegrationsConfig {
            slack: true,
            ..Default::default()
        };

        let filtered =
            apply_integrations_filter(VALID_COMPOSE, &integrations, "speedwave_test_network", &[])
                .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&filtered).unwrap();
        let services = doc.get("services").unwrap().as_mapping().unwrap();

        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-slack".into())));

        assert!(services.contains_key(serde_yaml_ng::Value::String("claude".into())));
        assert!(services.contains_key(serde_yaml_ng::Value::String("mcp-hub".into())));

        let env = get_hub_env_seq(&doc);

        let enabled_var =
            find_env_value(&env, "ENABLED_SERVICES=").expect("ENABLED_SERVICES should be injected");
        assert_eq!(
            enabled_var, "slack",
            "ENABLED_SERVICES should be 'slack' only, got: '{}'",
            enabled_var
        );

        let worker_urls: Vec<String> = env
            .iter()
            .filter(|s| s.starts_with("WORKER_") && s.contains("_URL="))
            .cloned()
            .collect();

        assert_eq!(
            worker_urls.len(),
            1,
            "Only WORKER_SLACK_URL should remain, got: {:?}",
            worker_urls
        );
        assert!(worker_urls[0].starts_with("WORKER_SLACK_URL="));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_all_services_have_container_user() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: vec![],
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let integrations = ResolvedIntegrationsConfig {
            slack: true,
            sharepoint: true,
            redmine: true,
            gitlab: true,
            github: true,
            atlassian: true,
            office: true,
            playwright: true,
            context7: true,
            ..ResolvedIntegrationsConfig::default()
        };
        let result = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &integrations,
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
        let expected = container_user();

        for service_name in crate::consts::BUILT_IN_SERVICES {
            let user = doc
                .get("services")
                .and_then(|s| s.get(service_name))
                .and_then(|c| c.get("user"))
                .and_then(|u| u.as_str());
            assert_eq!(
                user,
                Some(expected),
                "Service '{}' must have user: \"{}\"",
                service_name,
                expected
            );
        }
    }

    #[test]
    fn test_security_check_plugin_no_privileged() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    privileged: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginNoPrivileged
                    && v.container == "mcp-example-plugin"),
            "Plugin with privileged: true should trigger PLUGIN_NO_PRIVILEGED"
        );
    }

    #[test]
    fn test_security_check_plugin_no_host_network() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    network_mode: host
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginNoHostNetwork
                    && v.container == "mcp-example-plugin"),
            "Plugin with network_mode: host should trigger PLUGIN_NO_HOST_NETWORK"
        );
    }

    fn test_example_plugin_manifest(token_mount: plugin::TokenMount) -> PluginManifest {
        PluginManifest {
            name: "Example Plugin".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: Some(4010),
            image_tag: None,
            resources: vec![],
            token_mount,
            auth_fields: vec![],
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

    fn secret_auth_field(key: &str) -> plugin::AuthFieldDef {
        plugin::AuthFieldDef {
            key: key.to_string(),
            label: key.to_string(),
            field_type: "password".to_string(),
            placeholder: String::new(),
            is_secret: true,
            required: true,
            description: None,
            validation: None,
            oauth_flow: false,
        }
    }

    fn test_expected_paths() -> SecurityExpectedPaths {
        SecurityExpectedPaths::from_raw("/test/project")
    }

    fn proxy_yaml(volumes: &str, extra: &str) -> String {
        format!(
            r#"
version: "3"
services:
  proxy:
    image: proxy:1.0.0
    user: "{user}"
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
{volumes}
{extra}
"#,
            user = container_user(),
        )
    }

    #[test]
    fn test_security_proxy_canonical_mounts_pass() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = proxy_yaml(
            "      - /run/speedwave-secrets/test/proxy/config:/config:ro\n      \
             - /run/speedwave-secrets/test/proxy/tokens:/tokens:ro\n      \
             - /test/.speedwave/usage/test/proxy:/usage:rw",
            "",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::SpeedwaveProxyVolumes),
            "canonical proxy mounts must pass, got: {violations:?}"
        );
    }

    #[test]
    fn test_security_proxy_rejects_writable_tokens_and_extra_mounts() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = proxy_yaml(
            "      - /run/speedwave-secrets/test/proxy/config:/config:ro\n      \
             - /run/speedwave-secrets/test/proxy/tokens:/tokens:rw\n      \
             - /test/.speedwave/usage/test/proxy:/usage:rw\n      \
             - /test/project:/workspace:rw",
            "",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        let proxy: Vec<_> = violations
            .iter()
            .filter(|v| v.rule == SecurityRule::SpeedwaveProxyVolumes)
            .collect();
        assert!(
            proxy.iter().any(|v| v.message.contains("/tokens")),
            "rw tokens mount must be flagged: {proxy:?}"
        );
        assert!(
            proxy.iter().any(|v| v.message.contains("unexpected")),
            "extra workspace mount must be flagged: {proxy:?}"
        );
    }

    #[test]
    fn test_security_proxy_rejects_foreign_tokens_namespace_and_host_network() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = proxy_yaml(
            "      - /run/speedwave-secrets/test/proxy/config:/config:ro\n      \
             - /test/.speedwave/tokens/test:/tokens:ro\n      \
             - /test/.speedwave/usage/test/proxy:/usage:rw",
            "    network_mode: host",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        let proxy: Vec<_> = violations
            .iter()
            .filter(|v| v.rule == SecurityRule::SpeedwaveProxyVolumes)
            .collect();
        assert!(
            proxy.iter().any(|v| v.message.contains("llm token slot")),
            "whole-tokens-dir mount must be flagged: {proxy:?}"
        );
        assert!(
            proxy.iter().any(|v| v.message.contains("network_mode")),
            "host network must be flagged: {proxy:?}"
        );
    }

    fn proxy_yaml_with_writable_tokens() -> String {
        format!(
            r#"
version: "3"
services:
  proxy:
    image: proxy:1.0.0
    user: "{user}"
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/proxy/config:/config:ro
      - /run/speedwave-secrets/test/proxy/tokens:/tokens:rw
      - /test/.speedwave/usage/test/proxy:/usage:rw
"#,
            user = container_user(),
        )
    }

    #[test]
    fn security_gate_fires_on_renamed_proxy_service() {
        let yaml = proxy_yaml_with_writable_tokens();
        let data_dir = tempfile::tempdir().unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SpeedwaveProxyVolumes),
            "renamed proxy service must still trip the mount-hardening gate, got {violations:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_security_proxy_full_render_passes() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let expected = SecurityExpectedPaths::from_raw(tmp_project_dir());
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test-project",
            &[],
            &expected,
            data_dir.path(),
        );
        let proxy: Vec<_> = violations
            .iter()
            .filter(|v| v.container == "proxy" || v.rule == SecurityRule::SpeedwaveProxyVolumes)
            .collect();
        assert!(
            proxy.is_empty(),
            "rendered proxy service must pass all checks: {proxy:?}"
        );
    }

    fn valid_plugin_yaml(token_mode: &str) -> String {
        format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-example-plugin/tokens:/tokens:{token_mode}
      - /test/project:/workspace:rw
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user(),
            token_mode = token_mode,
        )
    }

    #[test]
    fn test_security_check_plugin_no_extra_volumes() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    volumes:
      - /run/speedwave-secrets/test/mcp-example-plugin/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /etc/passwd:/etc/passwd:ro
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginNoExtraVolumes
                    && v.container == "mcp-example-plugin"),
            "Plugin with extra volumes should trigger PLUGIN_NO_EXTRA_VOLUMES"
        );
    }

    #[test]
    fn test_security_check_plugin_no_extra_volumes_clean() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = valid_plugin_yaml("ro");
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginNoExtraVolumes),
            "Plugin with only /tokens + /workspace should not trigger PLUGIN_NO_EXTRA_VOLUMES"
        );
    }

    fn oauth_consumer_plugin_yaml() -> String {
        format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-example-plugin/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /test/.speedwave/oauth/test/bearer-example-plugin:/secrets/oauth-auth-token-example-plugin:ro
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user(),
        )
    }

    #[test]
    fn test_security_check_oauth_plugin_allows_bearer_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = oauth_consumer_plugin_yaml();
        let mut manifest = test_example_plugin_manifest(plugin::TokenMount::ReadOnly);
        manifest.oauth = oauth_plugin_manifest("example-plugin").oauth;
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[manifest],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginNoExtraVolumes),
            "OAuth plugin's bearer mount must be allowed, got: {violations:?}"
        );
    }

    #[test]
    fn test_security_check_non_oauth_plugin_rejects_bearer_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = oauth_consumer_plugin_yaml();
        let manifest = test_example_plugin_manifest(plugin::TokenMount::ReadOnly);
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[manifest],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginNoExtraVolumes),
            "a non-oauth plugin with a bearer mount must trigger PLUGIN_NO_EXTRA_VOLUMES"
        );
    }

    #[test]
    fn test_security_check_plugin_token_mount_mode_ro_violation() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = valid_plugin_yaml("rw");
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode
                    && v.container == "mcp-example-plugin"),
            "ReadOnly manifest + :rw mount should trigger PLUGIN_TOKEN_MOUNT_MODE"
        );
    }

    #[test]
    fn test_security_check_plugin_token_mount_mode_rw_pass() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = valid_plugin_yaml("rw");
        let manifests = vec![test_example_plugin_manifest(
            plugin::TokenMount::ReadWrite {
                justification: "OAuth token refresh".to_string(),
            },
        )];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode),
            "ReadWrite manifest + :rw mount should NOT trigger PLUGIN_TOKEN_MOUNT_MODE"
        );
    }

    #[test]
    fn test_security_check_plugin_workspace_path_mismatch() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-example-plugin/tokens:/tokens:ro
      - /etc:/workspace:rw
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginWorkspacePathMismatch),
            "Wrong workspace host path should trigger PLUGIN_WORKSPACE_PATH_MISMATCH"
        );
    }

    #[test]
    fn test_security_check_plugin_workspace_mount_mode_ro() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-example-plugin/tokens:/tokens:ro
      - /test/project:/workspace:ro
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginWorkspaceMountMode),
            "Workspace mount with :ro should trigger PLUGIN_WORKSPACE_MOUNT_MODE"
        );
    }

    #[test]
    fn test_security_check_plugin_token_path_mismatch() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /etc:/tokens:ro
      - /test/project:/workspace:rw
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenPathMismatch),
            "Wrong token host path should trigger PLUGIN_TOKEN_PATH_MISMATCH"
        );
    }

    #[test]
    fn test_security_check_plugin_volume_long_form() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-example-plugin:
    image: speedwave-mcp-example-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - type: bind
        source: /test/.speedwave/tokens/test/example-plugin
        target: /tokens
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let manifests = vec![test_example_plugin_manifest(plugin::TokenMount::ReadOnly)];
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &manifests,
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginVolumeLongForm),
            "Long-form YAML volume should trigger PLUGIN_VOLUME_LONG_FORM"
        );
    }

    #[test]
    fn test_security_check_plugin_manifest_missing() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = valid_plugin_yaml("ro");
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginManifestMissing),
            "Plugin without matching manifest should trigger PLUGIN_MANIFEST_MISSING"
        );
    }

    #[test]
    fn test_apply_plugins_enabled_in_compose() {
        let manifest = PluginManifest {
            name: "Example Plugin".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: Some(4010),
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = secret_slots::worker_tokens_mount("mcp-example-plugin")
            .unwrap()
            .source("test");
        let service_value = plugin::generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/example-plugin"),
            "test",
            "speedwave_test_network",
            &tokens_source,
            tmp_project_dir(),
        )
        .unwrap();

        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        if let Some(services) = doc.get_mut("services").and_then(|v| v.as_mapping_mut()) {
            services.insert(
                serde_yaml_ng::Value::String("mcp-example-plugin".to_string()),
                service_value,
            );
        }

        let services = doc.get("services").unwrap().as_mapping().unwrap();
        assert!(
            services.contains_key(serde_yaml_ng::Value::String("mcp-example-plugin".into())),
            "Enabled plugin service mcp-example-plugin should appear in compose"
        );
    }

    #[test]
    fn test_plugin_service_has_pull_policy_never() {
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-svc".to_string()),
            slug: "test-svc".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: Some(4099),
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let svc = plugin::generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/test-svc"),
            "proj",
            "net",
            "/tokens/proj",
            tmp_project_dir(),
        )
        .unwrap();
        let policy = svc
            .get("pull_policy")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert_eq!(
            policy, "never",
            "Plugin services must have `pull_policy: never` (images are built locally)"
        );
    }

    #[test]
    fn test_apply_plugins_disabled_excluded() {
        let integrations = ResolvedIntegrationsConfig::default();
        assert!(
            !integrations.is_plugin_enabled("example-plugin"),
            "example-plugin should not be enabled by default"
        );

        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        let services = doc.get("services").unwrap().as_mapping().unwrap();
        assert!(
            !services.contains_key(serde_yaml_ng::Value::String("mcp-example-plugin".into())),
            "Disabled plugin service should NOT appear in compose"
        );
    }

    #[test]
    fn test_apply_plugins_worker_url_injected() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        let worker_env = plugin::derive_worker_env("example-plugin");
        let url = "http://mcp-example-plugin:4010".to_string();
        inject_worker_env(&mut doc, &worker_env, &url);

        let env = get_hub_env_seq(&doc);
        assert!(
            env.iter()
                .any(|s| s == "WORKER_EXAMPLE_PLUGIN_URL=http://mcp-example-plugin:4010"),
            "WORKER_EXAMPLE_PLUGIN_URL should be injected into mcp-hub. Got: {:?}",
            env
        );
    }

    #[test]
    fn test_apply_plugins_speedwave_plugins_env() {
        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        let slugs = ["example-plugin".to_string(), "analytics".to_string()];
        add_claude_env_var(&mut doc, "SPEEDWAVE_PLUGINS", &slugs.join(","));

        let claude = doc.get("services").unwrap().get("claude").unwrap();
        let env_seq = claude.get("environment").unwrap().as_sequence().unwrap();
        let has_plugins = env_seq.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s == "SPEEDWAVE_PLUGINS=example-plugin,analytics")
        });
        assert!(
            has_plugins,
            "SPEEDWAVE_PLUGINS should be set on claude with comma-separated slugs"
        );
    }

    #[test]
    fn test_apply_plugins_token_mount_path() {
        let manifest = PluginManifest {
            name: "Example Plugin".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: Some(4010),
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = secret_slots::worker_tokens_mount("mcp-example-plugin")
            .unwrap()
            .source("myproject");
        let service_value = plugin::generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/example-plugin"),
            "myproject",
            "speedwave_myproject_network",
            &tokens_source,
            tmp_project_dir(),
        )
        .unwrap();

        let yaml = serde_yaml_ng::to_string(&service_value).unwrap();
        assert!(
            yaml.contains(&format!("{tokens_source}:/tokens:ro")),
            "Token mount should be the plugin's tokens slot at /tokens:<mode>. Got:\n{}",
            yaml
        );
    }

    #[test]
    fn test_extract_volume_for_target_with_mode() {
        let result = extract_volume_for_target("/path/to/host:/tokens:ro", "/tokens");
        assert_eq!(
            result,
            Some(("/path/to/host".to_string(), Some("ro".to_string())))
        );
    }

    #[test]
    fn test_extract_volume_for_target_without_mode() {
        let result = extract_volume_for_target("/path/to/host:/tokens", "/tokens");
        assert_eq!(result, Some(("/path/to/host".to_string(), None)));
    }

    #[test]
    fn test_extract_volume_for_target_no_match() {
        let result = extract_volume_for_target("/path:/other:ro", "/tokens");
        assert_eq!(result, None);
    }

    #[test]
    fn test_extract_volume_for_target_workspace_mount() {
        let result = extract_volume_for_target("/project:/workspace:rw", "/workspace");
        assert_eq!(
            result,
            Some(("/project".to_string(), Some("rw".to_string())))
        );
    }

    #[test]
    fn test_security_check_sharepoint_correct_mounts_pass() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        let sp_violations: Vec<_> = violations
            .iter()
            .filter(|v| v.rule.is_sharepoint())
            .collect();
        assert!(
            sp_violations.is_empty(),
            "Correct SharePoint mounts should not trigger violations, got: {:?}",
            sp_violations.iter().map(|v| &v.rule).collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_security_check_sharepoint_with_oauth_bearer_mount_is_rejected() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /test/.speedwave/oauth/test/bearer-sharepoint:/secrets/oauth-auth-token-sharepoint:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        let sp_violations: Vec<_> = violations
            .iter()
            .filter(|v| v.rule.is_sharepoint())
            .collect();
        assert!(
            sp_violations
                .iter()
                .any(|v| v.rule == SecurityRule::SharepointNoExtraVolumes),
            "a built-in worker has no oauth bearer: the mount must violate SharepointNoExtraVolumes"
        );
    }

    #[test]
    fn test_security_check_slack_with_tokens_and_workspace_passes() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-slack:
    image: speedwave-mcp-slack:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-slack/tokens:/tokens:ro
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        let slack_violations: Vec<_> = violations.iter().filter(|v| v.rule.is_slack()).collect();
        assert!(
            slack_violations.is_empty(),
            "ADR-071 slack compose must pass: {:?}",
            slack_violations.iter().map(|v| &v.rule).collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_security_check_slack_flags_rw_tokens_and_missing_workspace() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-slack:
    image: speedwave-mcp-slack:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-slack/tokens:/tokens:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode
                    && v.container == "mcp-slack"),
            "a :rw token mount on slack must be flagged"
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SlackMissingWorkspaceMount),
            "a slack service without /workspace must be flagged (ADR-071)"
        );
    }

    #[test]
    fn test_security_check_slack_flags_unauthorized_extra_volume() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-slack:
    image: speedwave-mcp-slack:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-slack/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /etc/passwd:/stolen:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SlackNoExtraVolumes),
            "an unauthorized extra volume on slack must be flagged"
        );
    }

    #[test]
    fn test_security_check_redmine_correct_mounts_pass() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:ro
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        let redmine_violations: Vec<_> =
            violations.iter().filter(|v| v.rule.is_redmine()).collect();
        assert!(
            redmine_violations.is_empty(),
            "Correct Redmine mounts should not trigger violations, got: {:?}",
            redmine_violations
                .iter()
                .map(|v| &v.rule)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_security_check_redmine_flags_ro_workspace() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:ro
      - /test/project:/workspace:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::RedmineWorkspaceMountMode),
            "Redmine workspace mounted :ro should trigger REDMINE_WORKSPACE_MOUNT_MODE"
        );
    }

    #[test]
    fn test_security_check_redmine_workspace_path_mismatch() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:ro
      - /wrong/path:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::RedmineWorkspacePathMismatch),
            "Wrong Redmine workspace path should trigger REDMINE_WORKSPACE_PATH_MISMATCH"
        );
    }

    #[test]
    fn test_security_check_redmine_flags_missing_workspace_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::RedmineMissingWorkspaceMount),
            "a redmine service without /workspace must be flagged"
        );
    }

    #[test]
    fn test_security_check_redmine_flags_rw_tokens() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:rw
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode
                    && v.container == "mcp-redmine"),
            "a :rw token mount on redmine must be flagged"
        );
    }

    #[test]
    fn test_security_check_redmine_flags_wrong_token_path() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /elsewhere/tokens:/tokens:ro
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::RedmineTokenPathMismatch),
            "a redmine token mount outside the project tokens directory must be flagged"
        );
    }

    #[test]
    fn test_security_check_redmine_flags_unauthorized_extra_volume() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /etc/passwd:/stolen:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::RedmineNoExtraVolumes),
            "an unauthorized extra volume on redmine must be flagged"
        );
    }

    #[test]
    fn test_security_check_atlassian_correct_mounts_pass() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:ro
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        let atlassian_violations: Vec<_> = violations
            .iter()
            .filter(|v| v.rule.is_atlassian())
            .collect();
        assert!(
            atlassian_violations.is_empty(),
            "Correct Atlassian mounts should not trigger violations, got: {:?}",
            atlassian_violations
                .iter()
                .map(|v| &v.rule)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_security_check_atlassian_flags_ro_workspace() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:ro
      - /test/project:/workspace:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::AtlassianWorkspaceMountMode),
            "Atlassian workspace mounted :ro should trigger ATLASSIAN_WORKSPACE_MOUNT_MODE"
        );
    }

    #[test]
    fn test_security_check_atlassian_workspace_path_mismatch() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:ro
      - /wrong/path:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::AtlassianWorkspacePathMismatch),
            "Wrong Atlassian workspace path should trigger ATLASSIAN_WORKSPACE_PATH_MISMATCH"
        );
    }

    #[test]
    fn test_security_check_atlassian_missing_workspace_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::AtlassianMissingWorkspaceMount),
            "Atlassian without workspace mount should trigger ATLASSIAN_MISSING_WORKSPACE_MOUNT"
        );
    }

    #[test]
    fn test_security_check_atlassian_flags_unauthorized_extra_volume() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /etc/passwd:/stolen:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::AtlassianNoExtraVolumes),
            "an unauthorized extra volume on atlassian must be flagged"
        );
    }

    #[test]
    fn test_security_check_atlassian_token_mount_mode() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:rw
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode
                    && v.container == "mcp-atlassian"),
            "a :rw token mount on atlassian must be flagged"
        );
    }

    #[test]
    fn test_security_check_atlassian_token_path_mismatch() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /wrong/tokens/path:/tokens:ro
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::AtlassianTokenPathMismatch),
            "Wrong Atlassian token path should trigger ATLASSIAN_TOKEN_PATH_MISMATCH"
        );
    }

    #[test]
    fn test_security_check_sharepoint_unrecognised_secret_mount_rejected() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /test/x:/secrets/oauth-auth-token-evil:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SharepointNoExtraVolumes),
            "non-allowlisted /secrets/ mount must violate SharepointNoExtraVolumes"
        );
    }

    #[test]
    fn test_security_check_sharepoint_rw_now_violates() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:rw
      - /test/project:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode),
            "legacy :rw mount must now violate PluginTokenMountMode \
             (the generic mount-mode rule reused for built-in workers)"
        );
    }

    #[test]
    fn test_security_check_sharepoint_missing_workspace_mount() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SharepointMissingWorkspaceMount),
            "SharePoint without workspace mount should trigger SHAREPOINT_MISSING_WORKSPACE_MOUNT"
        );
    }

    #[test]
    fn test_security_check_sharepoint_workspace_path_mismatch() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /wrong/path:/workspace:rw
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SharepointWorkspacePathMismatch),
            "Wrong SharePoint workspace path should trigger SHAREPOINT_WORKSPACE_PATH_MISMATCH"
        );
    }

    #[test]
    fn test_security_check_sharepoint_workspace_mount_mode_ro() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /test/project:/workspace:ro
"#,
            user = container_user()
        );
        let paths = test_expected_paths();
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &paths, data_dir.path());
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SharepointWorkspaceMountMode),
            "SharePoint workspace with :ro should trigger SHAREPOINT_WORKSPACE_MOUNT_MODE"
        );
    }

    #[test]
    fn resource_only_plugin_has_no_service_in_compose() {
        let manifest = PluginManifest {
            name: "Skills Pack".to_string(),
            service_id: None,
            slug: "skills-pack".to_string(),
            version: "1.0.0".to_string(),
            description: "Resource-only plugin".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        assert!(
            manifest.service_id.is_none(),
            "resource-only plugin has no service_id"
        );
        assert!(manifest.port.is_none(), "resource-only plugin has no port");

        let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(VALID_COMPOSE).unwrap();
        add_claude_env_var(&mut doc, "SPEEDWAVE_PLUGINS", "skills-pack");
        let claude = doc.get("services").unwrap().get("claude").unwrap();
        let env_seq = claude.get("environment").unwrap().as_sequence().unwrap();
        let has_slug = env_seq.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s == "SPEEDWAVE_PLUGINS=skills-pack")
        });
        assert!(
            has_slug,
            "resource-only plugin slug should appear in SPEEDWAVE_PLUGINS"
        );

        let services = doc.get("services").unwrap().as_mapping().unwrap();
        assert!(
            !services.contains_key(serde_yaml_ng::Value::String("mcp-skills-pack".into())),
            "resource-only plugin should NOT have a compose service"
        );
    }

    #[test]
    fn test_resource_only_plugin_enabled_by_slug_appears_in_speedwave_plugins() {
        let integrations = ResolvedIntegrationsConfig {
            plugins: std::collections::HashMap::from([("my-skills".to_string(), true)]),
            ..Default::default()
        };
        let plugin_key = "my-skills";
        assert!(
            integrations.is_plugin_enabled(plugin_key),
            "Resource-only plugin should be enabled when slug is in plugins map"
        );
    }

    #[test]
    fn test_resource_only_plugin_disabled_by_slug_excluded() {
        let integrations = ResolvedIntegrationsConfig {
            plugins: std::collections::HashMap::from([("my-skills".to_string(), false)]),
            ..Default::default()
        };
        let plugin_key = "my-skills";
        assert!(
            !integrations.is_plugin_enabled(plugin_key),
            "Resource-only plugin should be excluded when disabled"
        );
    }

    #[test]
    fn test_resource_only_plugin_absent_from_config_is_disabled() {
        let integrations = ResolvedIntegrationsConfig::default();
        let plugin_key = "new-plugin";
        assert!(
            !integrations.is_plugin_enabled(plugin_key),
            "Plugin not in config should be disabled by default"
        );
    }

    const VALID_COMPOSE_ALL_WORKERS: &str = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    container_name: speedwave_test_claude
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    volumes:
      - /home/user/.speedwave/claude-home/test:/home/speedwave:rw
      - /home/user/projects/test:/workspace:rw
      - /home/user/.speedwave/claude-resources:/speedwave/resources:ro
      - /run/speedwave-secrets/test/claude/secrets:/run/speedwave/secrets:ro
    environment:
      - CLAUDE_VERSION=1.0.3
      - DISABLE_AUTOUPDATER=1
    networks:
      - speedwave_test_network

  mcp-hub:
    image: speedwave-mcp-hub:latest
    container_name: speedwave_test_mcp_hub
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    environment:
      - PORT=4000
      - WORKER_SLACK_URL=http://mcp-slack:3000
      - WORKER_SHAREPOINT_URL=http://mcp-sharepoint:3000
      - WORKER_REDMINE_URL=http://mcp-redmine:3000
      - WORKER_GITLAB_URL=http://mcp-gitlab:3000
      - WORKER_GITHUB_URL=http://mcp-github:3000
      - WORKER_ATLASSIAN_URL=http://mcp-atlassian:3000
      - WORKER_OFFICE_URL=http://mcp-office:3000
      - WORKER_PLAYWRIGHT_URL=http://mcp-playwright:3000
      - WORKER_CONTEXT7_URL=http://mcp-context7:3000
    networks:
      - speedwave_test_network
      - speedwave_test_network_office

  mcp-slack:
    image: speedwave-mcp-slack:latest
    container_name: speedwave_test_mcp_slack
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-slack/tokens:/tokens:ro
      - /home/user/projects/test:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    container_name: speedwave_test_mcp_sharepoint
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /home/user/projects/test:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-redmine:
    image: speedwave-mcp-redmine:latest
    container_name: speedwave_test_mcp_redmine
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-redmine/tokens:/tokens:ro
      - /home/user/projects/test:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-gitlab:
    image: speedwave-mcp-gitlab:latest
    container_name: speedwave_test_mcp_gitlab
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-gitlab/tokens:/tokens:ro
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-github:
    image: speedwave-mcp-github:latest
    container_name: speedwave_test_mcp_github
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-github/tokens:/tokens:ro
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-atlassian:
    image: speedwave-mcp-atlassian:latest
    container_name: speedwave_test_mcp_atlassian
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-atlassian/tokens:/tokens:ro
      - /home/user/projects/test:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-office:
    image: speedwave-mcp-office:latest
    container_name: speedwave_test_mcp_office
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    volumes:
      - /home/user/projects/test:/workspace:rw
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network_office

  mcp-playwright:
    image: speedwave-mcp-playwright:latest
    container_name: speedwave_test_mcp_playwright
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=1g
    shm_size: 2g
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

  mcp-context7:
    image: speedwave-mcp-context7:latest
    container_name: speedwave_test_mcp_context7
    read_only: true
    user: "1000:1000"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    volumes:
      - /run/speedwave-secrets/test/mcp-context7/tokens:/tokens:ro
    environment:
      - PORT=3000
    networks:
      - speedwave_test_network

networks:
  speedwave_test_network:
    driver: bridge
  speedwave_test_network_office:
    name: speedwave_test_network_office
    external: true
"#;

    fn all_enabled_integrations() -> ResolvedIntegrationsConfig {
        ResolvedIntegrationsConfig {
            slack: true,
            sharepoint: true,
            redmine: true,
            gitlab: true,
            github: true,
            atlassian: true,
            office: true,
            playwright: true,
            context7: true,
            ..Default::default()
        }
    }

    fn get_service_env_seq(doc: &serde_yaml_ng::Value, service: &str) -> Vec<String> {
        doc.get("services")
            .and_then(|s| s.get(service))
            .and_then(|h| h.get("environment"))
            .and_then(|e| e.as_sequence())
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn get_hub_volumes(doc: &serde_yaml_ng::Value) -> Vec<String> {
        doc.get("services")
            .and_then(|s| s.get("mcp-hub"))
            .and_then(|h| h.get("volumes"))
            .and_then(|v| v.as_sequence())
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn get_service_volumes(doc: &serde_yaml_ng::Value, service: &str) -> Vec<String> {
        doc.get("services")
            .and_then(|s| s.get(service))
            .and_then(|h| h.get("volumes"))
            .and_then(|v| v.as_sequence())
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn test_worker_auth_token_files_are_named_in_the_env_of_enabled_workers() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = all_enabled_integrations();

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &integrations,
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        for svc in consts::TOGGLEABLE_MCP_SERVICES {
            let env_key = format!("MCP_{}_AUTH_TOKEN_FILE", svc.config_key.to_uppercase());
            let env = get_service_env_seq(&doc, svc.compose_name);
            assert!(
                env.contains(&format!("{env_key}=/run/speedwave/auth/token")),
                "worker '{}' should name its bearer file in {}, env={:?}",
                svc.compose_name,
                env_key,
                env
            );
            assert!(
                !env.iter().any(|e| e.starts_with(&format!(
                    "MCP_{}_AUTH_TOKEN=",
                    svc.config_key.to_uppercase()
                ))),
                "worker '{}' must not carry the bearer value in env",
                svc.compose_name
            );
        }
    }

    #[test]
    fn test_worker_auth_tokens_not_injected_for_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = ResolvedIntegrationsConfig {
            slack: false,
            sharepoint: false,
            redmine: false,
            gitlab: false,
            github: false,
            ..Default::default()
        };

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &integrations,
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        for svc in consts::TOGGLEABLE_MCP_SERVICES {
            let env_prefix = format!("MCP_{}_AUTH_TOKEN", svc.config_key.to_uppercase());
            let env = get_service_env_seq(&doc, svc.compose_name);
            assert!(
                !env.iter().any(|e| e.starts_with(&env_prefix)),
                "disabled worker '{}' should NOT have {} env var",
                svc.compose_name,
                env_prefix
            );
            assert!(
                !get_service_volumes(&doc, svc.compose_name)
                    .iter()
                    .any(|v| v.contains(":/run/speedwave/auth")),
                "disabled worker '{}' should NOT mount an auth slot",
                svc.compose_name
            );
        }
        assert!(
            !get_hub_volumes(&doc)
                .iter()
                .any(|v| v.contains("-auth-token")),
            "hub gets its bearers through its secrets slot, never per-file mounts"
        );
    }

    #[test]
    fn test_worker_auth_slot_is_mounted_read_only_into_each_enabled_builtin_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = all_enabled_integrations();

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &integrations,
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        for svc in consts::TOGGLEABLE_MCP_SERVICES {
            let expected = format!(
                "/run/speedwave-secrets/test/{}/auth:/run/speedwave/auth:ro",
                svc.compose_name
            );
            assert!(
                get_service_volumes(&doc, svc.compose_name).contains(&expected),
                "worker '{}' should mount its own auth slot '{}'",
                svc.compose_name,
                expected
            );
        }
        assert!(
            get_hub_volumes(&doc).is_empty(),
            "the hub mounts nothing per worker: {:?}",
            get_hub_volumes(&doc)
        );
    }

    #[test]
    fn test_worker_auth_tokens_error_when_an_enabled_worker_service_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = all_enabled_integrations();
        let malformed_doc = "services:\n  mcp-hub:\n    image: hub\n";

        let result =
            apply_worker_auth_tokens_in(tmp.path(), malformed_doc, "test", &integrations, &[]);
        assert!(
            result.is_err(),
            "a missing worker service must be an error, not a silent no-op"
        );
    }

    #[test]
    fn test_worker_auth_tokens_not_in_hub_env() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = all_enabled_integrations();

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &integrations,
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        let violations = SecurityCheck::check_no_tokens_in_hub(&doc);
        assert!(
            violations.is_empty(),
            "check_no_tokens_in_hub should pass after worker auth injection, got: {:?}",
            violations.iter().map(|v| &v.message).collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_worker_auth_tokens_are_derived_64_hex_and_distinct_per_service() {
        let tmp = tempfile::tempdir().unwrap();
        let store = speedwave_secret_store::SecretStore::open(tmp.path()).unwrap();
        let mut seen = std::collections::HashSet::new();

        for svc in consts::TOGGLEABLE_MCP_SERVICES {
            let token = workers::derived_worker_bearer(&store, "test", svc.config_key).unwrap();
            assert_eq!(token.len(), 64, "token for '{}'", svc.config_key);
            assert!(
                token
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "token for '{}' must be lowercase hex",
                svc.config_key
            );
            assert!(seen.insert(token), "bearers must differ per service");
        }
    }

    #[test]
    fn test_worker_auth_tokens_persist_across_renders() {
        let tmp = tempfile::tempdir().unwrap();
        let bearers = |project: &str| -> Vec<String> {
            let store = speedwave_secret_store::SecretStore::open(tmp.path()).unwrap();
            consts::TOGGLEABLE_MCP_SERVICES
                .iter()
                .map(|svc| workers::derived_worker_bearer(&store, project, svc.config_key).unwrap())
                .collect()
        };

        let first = bearers("test");
        let second = bearers("test");
        let other_project = bearers("other");

        assert_eq!(first, second, "tokens should persist across renders");
        assert_ne!(first, other_project, "tokens are per project");
    }

    #[test]
    fn test_worker_auth_tokens_are_never_written_to_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = all_enabled_integrations();

        apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &integrations,
            &[],
        )
        .unwrap();
        let store = speedwave_secret_store::SecretStore::open(tmp.path()).unwrap();
        let bearer = workers::derived_worker_bearer(&store, "test", "slack").unwrap();

        let mut stack = vec![tmp.path().to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                assert!(!name.ends_with("-auth-token"), "bearer file {name}");
                let content = std::fs::read_to_string(&path).unwrap_or_default();
                assert!(!content.contains(&bearer), "bearer stored in {name}");
            }
        }
    }

    #[test]
    fn test_worker_auth_tokens_fail_when_the_store_key_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        write_secret(tmp.path(), "test", "slack", "access_token", "v");
        std::fs::remove_file(tmp.path().join("secret-store.key")).unwrap();

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &all_enabled_integrations(),
            &[],
        );

        assert!(result.is_err(), "a missing key must stop the project");
        assert!(
            !tmp.path().join("secret-store.key").exists(),
            "a missing key is never silently recreated"
        );
    }

    #[test]
    fn test_worker_auth_mount_points_into_the_project_slot_of_the_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = ResolvedIntegrationsConfig {
            slack: true,
            ..Default::default()
        };

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            VALID_COMPOSE_ALL_WORKERS,
            "test",
            &integrations,
            &[],
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        assert!(
            get_service_volumes(&doc, "mcp-slack").contains(
                &"/run/speedwave-secrets/test/mcp-slack/auth:/run/speedwave/auth:ro".to_string()
            ),
            "volumes: {:?}",
            get_service_volumes(&doc, "mcp-slack")
        );
    }

    #[test]
    fn test_security_check_passes_with_worker_auth() {
        let tmp = tempfile::tempdir().unwrap();
        let integrations = all_enabled_integrations();

        let yaml = VALID_COMPOSE_ALL_WORKERS
            .replace(
                "user: \"1000:1000\"",
                &format!("user: \"{}\"", container_user()),
            )
            .replace(
                "speedwave_test_network",
                &networks::project_network_name("test"),
            );
        let result =
            apply_worker_auth_tokens_in(tmp.path(), &yaml, "test", &integrations, &[]).unwrap();

        let data_tmp = tempfile::tempdir().unwrap();
        let result = with_hub_policy_and_audit_mounts(&result, data_tmp.path(), "test");
        let violations = SecurityCheck::run_with_data_dir(
            &result,
            "test",
            &[],
            &SecurityExpectedPaths::from_raw("/home/user/projects/test"),
            data_tmp.path(),
        );
        assert!(
            violations.is_empty(),
            "SecurityCheck should pass with worker auth, got: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_plugin_worker_auth_token_injected() {
        let tmp = tempfile::tempdir().unwrap();

        let plugins = vec![plugin::PluginManifest {
            name: "Example Plugin".to_string(),
            slug: "example-plugin".to_string(),
            service_id: Some("example-plugin".to_string()),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: Some(4010),
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        }];

        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(VALID_COMPOSE_ALL_WORKERS).unwrap();
        let plugin_svc: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            "image: speedwave-mcp-example-plugin:1.0.0\nenvironment:\n  - PORT=4010\nnetworks:\n  - speedwave_test_network\n",
        )
        .unwrap();
        doc["services"]["mcp-example-plugin"] = plugin_svc;
        let compose_with_plugin = serde_yaml_ng::to_string(&doc).unwrap();

        let mut integrations = all_enabled_integrations();
        integrations
            .plugins
            .insert("example-plugin".to_string(), true);

        let result = apply_worker_auth_tokens_in(
            tmp.path(),
            &compose_with_plugin,
            "test",
            &integrations,
            &plugins,
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();

        let env = get_service_env_seq(&doc, "mcp-example-plugin");
        assert!(
            env.iter()
                .any(|e| e.starts_with("MCP_EXAMPLE_PLUGIN_AUTH_TOKEN=")),
            "plugin worker should have MCP_EXAMPLE_PLUGIN_AUTH_TOKEN, env={:?}",
            env
        );

        assert!(
            !env.iter().any(|e| e.contains("_AUTH_TOKEN_FILE=")),
            "a plugin worker keeps the bearer value contract, env={:?}",
            env
        );
        assert!(
            get_service_volumes(&doc, "mcp-example-plugin").is_empty(),
            "a plugin worker gets no auth slot"
        );
        assert!(get_hub_volumes(&doc).is_empty());

        let store = speedwave_secret_store::SecretStore::open(tmp.path()).unwrap();
        let expected = workers::derived_worker_bearer(&store, "test", "example-plugin").unwrap();
        assert_eq!(
            find_env_value(&env, "MCP_EXAMPLE_PLUGIN_AUTH_TOKEN=").as_deref(),
            Some(expected.as_str()),
            "the plugin bearer is the derived value"
        );
        assert!(
            !tmp.path().join("secrets").exists(),
            "a derived bearer leaves no file behind"
        );
    }

    #[test]
    fn test_add_service_env_var_fails_for_missing_service() {
        let mut doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(VALID_COMPOSE_ALL_WORKERS).unwrap();

        let result = add_service_env_var(&mut doc, "nonexistent-service", "FOO", "bar");
        assert!(
            result.is_err(),
            "add_service_env_var should fail for missing service"
        );
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("nonexistent-service"),
            "error should mention the missing service name, got: {}",
            err
        );
    }

    #[test]
    fn test_security_check_plugin_token_ro_when_manifest_rw() {
        let data_dir = tempfile::tempdir().unwrap();
        use crate::plugin::{PluginManifest, TokenMount};
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-test-plugin:
    image: speedwave-mcp-test-plugin:1.0.0
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    read_only: true
    volumes:
      - /run/speedwave-secrets/test/mcp-test-plugin/tokens:/tokens:ro
      - /test/project:/workspace:rw
    labels:
      speedwave.plugin-service: "true"
"#,
            user = container_user()
        );
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-plugin".to_string()),
            slug: "test-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: Some(5000),
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadWrite {
                justification: "OAuth refresh".to_string(),
            },
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[manifest],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::PluginTokenMountMode),
            "should detect :ro mount when manifest declares ReadWrite. Violations: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_security_check_sharepoint_no_extra_volumes() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"
version: "3"
services:
  mcp-sharepoint:
    image: speedwave-mcp-sharepoint:latest
    user: "{user}"
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    volumes:
      - /run/speedwave-secrets/test/mcp-sharepoint/tokens:/tokens:ro
      - /test/project:/workspace:rw
      - /etc/passwd:/etc/passwd:ro
"#,
            user = container_user()
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::SharepointNoExtraVolumes),
            "should detect unauthorized volume mount on SharePoint. Got: {:?}",
            violations
                .iter()
                .map(|v| format!("{}", v))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_all_rules_covers_every_variant() {
        assert_eq!(
            SecurityRule::iter().count(),
            SECURITY_RULE_COUNT,
            "variant count drifted — update SecurityRule and tests"
        );
    }

    #[test]
    fn test_is_sharepoint_covers_all_sharepoint_prefixed_variants() {
        let by_prefix = SecurityRule::iter()
            .filter(|r| r.to_string().starts_with("SHAREPOINT"))
            .count();
        let by_method = SecurityRule::iter().filter(|r| r.is_sharepoint()).count();
        let slack_by_prefix = SecurityRule::iter()
            .filter(|r| r.to_string().starts_with("SLACK_"))
            .count();
        let slack_by_method = SecurityRule::iter().filter(|r| r.is_slack()).count();
        let atlassian_by_prefix = SecurityRule::iter()
            .filter(|r| r.to_string().starts_with("ATLASSIAN_"))
            .count();
        let atlassian_by_method = SecurityRule::iter().filter(|r| r.is_atlassian()).count();
        let redmine_by_prefix = SecurityRule::iter()
            .filter(|r| r.to_string().starts_with("REDMINE_"))
            .count();
        let redmine_by_method = SecurityRule::iter().filter(|r| r.is_redmine()).count();
        assert_eq!(
            redmine_by_method, redmine_by_prefix,
            "is_redmine() count ({redmine_by_method}) differs from REDMINE-prefixed variant count \
             ({redmine_by_prefix}); update SecurityRule::is_redmine() to include the new variant"
        );
        assert_eq!(
            slack_by_method, slack_by_prefix,
            "is_slack() count ({slack_by_method}) differs from SLACK-prefixed variant count \
             ({slack_by_prefix}) — update SecurityRule::is_slack() to include the new variant"
        );
        assert_eq!(
            by_prefix, by_method,
            "is_sharepoint() count ({by_method}) differs from SHAREPOINT-prefixed variant count \
             ({by_prefix}) — update SecurityRule::is_sharepoint() to include the new variant"
        );
        assert_eq!(
            atlassian_by_method, atlassian_by_prefix,
            "is_atlassian() count ({atlassian_by_method}) differs from ATLASSIAN-prefixed \
             variant count ({atlassian_by_prefix}) — update SecurityRule::is_atlassian() \
             to include the new variant"
        );
    }

    #[test]
    fn test_security_rule_display_spot_check() {
        assert_eq!(SecurityRule::CapDropAll.to_string(), "CAP_DROP_ALL");
        assert_eq!(SecurityRule::ContainerUser.to_string(), "CONTAINER_USER");
        assert_eq!(
            SecurityRule::FileSecurityViolation.to_string(),
            "FILE_SECURITY_VIOLATION"
        );
    }

    #[test]
    fn test_security_rule_description_spot_check() {
        assert_eq!(
            SecurityRule::CapDropAll.description(),
            "All containers have cap_drop: [ALL]"
        );
        assert_eq!(
            SecurityRule::FileSecurityViolation.description(),
            "Host file permissions and ownership are correct"
        );
    }

    #[test]
    fn test_security_rule_description_all_variants_have_prop() {
        for rule in SecurityRule::iter() {
            let desc = rule.description();
            assert!(
                !desc.is_empty(),
                "SecurityRule::{:?} has empty description",
                rule
            );
        }
    }

    #[test]
    fn test_security_rule_iter_first_and_last() {
        let rules: Vec<SecurityRule> = SecurityRule::iter().collect();
        assert_eq!(rules.len(), SECURITY_RULE_COUNT);
        assert_eq!(rules.first().copied(), Some(SecurityRule::YamlParseError));
        assert_eq!(
            rules.last().copied(),
            Some(SecurityRule::FileSecurityViolation)
        );
        assert_eq!(
            rules[11],
            SecurityRule::ContainerUser,
            "ContainerUser must be at index 11 (position 12)"
        );
    }

    #[test]
    fn test_security_check_run_delegates_without_panic() {
        let yaml = valid_compose_yaml();
        let _violations =
            SecurityCheck::run(&yaml, "nonexistent-project", &[], &test_expected_paths());
    }

    #[cfg(unix)]
    #[test]
    fn test_security_check_run_includes_file_security() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let secrets_dir = data_dir.join("secrets").join("test");
        std::fs::create_dir_all(&secrets_dir).unwrap();
        std::fs::set_permissions(&secrets_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let yaml = with_hub_policy_and_audit_mounts(&valid_compose_yaml(), data_dir, "test");
        let violations =
            SecurityCheck::run_with_data_dir(&yaml, "test", &[], &test_expected_paths(), data_dir);
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::FileSecurityViolation),
            "run_with_data_dir() should include file security violations"
        );
        assert!(
            violations
                .iter()
                .all(|v| v.rule == SecurityRule::FileSecurityViolation),
            "Only file security violations expected — compose YAML should be valid"
        );
    }

    #[cfg(unix)]
    fn secure_mkdir(data_dir: &std::path::Path, components: &[&str]) {
        use std::os::unix::fs::PermissionsExt;
        let mut path = data_dir.to_path_buf();
        for comp in components {
            path = path.join(comp);
            if !path.exists() {
                std::fs::create_dir(&path).unwrap();
            }
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_passes_for_correct_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets", "testproj"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");

        let token_file = secrets_dir.join("slack.access_token.enc");
        std::fs::write(&token_file, "secret").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations.is_empty(),
            "Expected no violations for correct permissions, got: {:?}",
            violations
                .iter()
                .map(|v| format!("{v}"))
                .collect::<Vec<_>>()
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_passes_for_files_written_by_the_secret_store() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        write_secret(data_dir, "testproj", "slack", "access_token", "secret");
        let store = speedwave_secret_store::SecretStore::open(data_dir).unwrap();
        let name =
            speedwave_secret_store::SecretName::integration("testproj", "slack", "access_token")
                .unwrap();
        store.with_lock(&name, |_| ()).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations.is_empty(),
            "store entries and their lock files must satisfy the permission check, got: {:?}",
            violations
                .iter()
                .map(|v| format!("{v}"))
                .collect::<Vec<_>>()
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_detects_world_readable_secret() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets", "testproj"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");

        let token_file = secrets_dir.join("slack.access_token.enc");
        std::fs::write(&token_file, "secret").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::FileSecurityViolation),
            "Expected FILE_SECURITY_VIOLATION"
        );
        assert!(
            violations[0].message.contains("0o644"),
            "Message should contain actual permissions"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_detects_group_readable_secret() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets", "testproj"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");

        let token_file = secrets_dir.join("slack.access_token.enc");
        std::fs::write(&token_file, "secret").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o640)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::FileSecurityViolation),
            "0o640 (group-readable) should be a violation — expected 0o600"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_detects_world_readable_directory() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");
        std::fs::create_dir(&secrets_dir).unwrap();
        std::fs::set_permissions(&secrets_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::FileSecurityViolation),
            "Expected violation for directory with 0o755"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_skips_missing_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations.is_empty(),
            "Missing paths should be skipped, not reported as violations"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_skips_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets", "testproj"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");

        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside-file");
        std::fs::write(&target, "data").unwrap();
        std::os::unix::fs::symlink(&target, secrets_dir.join("symlink-token")).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations.is_empty(),
            "Symlinks should be skipped, got: {:?}",
            violations
                .iter()
                .map(|v| format!("{v}"))
                .collect::<Vec<_>>()
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_token_dir_files() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["tokens", "testproj", "myplugin"]);
        let token_dir = data_dir.join("tokens").join("testproj").join("myplugin");

        let token_file = token_dir.join("api_key");
        std::fs::write(&token_file, "key123").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert_eq!(
            violations
                .iter()
                .filter(|v| v.rule == SecurityRule::FileSecurityViolation)
                .count(),
            1,
            "Expected exactly 1 violation for the token file, dirs are correct"
        );
        assert!(
            violations[0].message.contains("api_key"),
            "Violation should reference the token file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_bundle_state() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let state_file = data_dir.join("bundle-state.json");
        std::fs::write(&state_file, "{}").unwrap();
        std::fs::set_permissions(&state_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::FileSecurityViolation
                    && v.message.contains("bundle-state.json")),
            "Expected violation for bundle-state.json with wrong permissions"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_unreadable_directory() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp_check = tempfile::tempdir().unwrap();
        let check_meta = std::fs::metadata(tmp_check.path()).unwrap();
        if check_meta.uid() == 0 {
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets", "testproj"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");
        std::fs::write(secrets_dir.join("token"), "secret").unwrap();
        std::fs::set_permissions(&secrets_dir, std::fs::Permissions::from_mode(0o000)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::FileSecurityViolation
                    && v.message.contains("0o000")),
            "Directory with 0o000 should be flagged"
        );

        std::fs::set_permissions(&secrets_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_ide_bridge() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let ide_dir = data_dir.join("ide-bridge");
        std::fs::create_dir_all(&ide_dir).unwrap();
        std::fs::set_permissions(&ide_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let lock_file = ide_dir.join("4000.lock");
        std::fs::write(&lock_file, "{}").unwrap();
        std::fs::set_permissions(&lock_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert_eq!(
            violations
                .iter()
                .filter(|v| v.rule == SecurityRule::FileSecurityViolation)
                .count(),
            2,
            "Expected 2 violations: directory + lock file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_snapshots() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["snapshots"]);
        let snap_dir = data_dir.join("snapshots").join("testproj");
        std::fs::create_dir(&snap_dir).unwrap();
        std::fs::set_permissions(&snap_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let snap_file = snap_dir.join("update-snapshot-testproj.json");
        std::fs::write(&snap_file, "{}").unwrap();
        std::fs::set_permissions(&snap_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert_eq!(
            violations
                .iter()
                .filter(|v| v.rule == SecurityRule::FileSecurityViolation)
                .count(),
            2,
            "Expected 2 violations: snapshots/testproj dir + snapshot file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_oauth_tree() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let oauth_dir = data_dir.join("oauth");
        std::fs::create_dir_all(oauth_dir.join("testproj")).unwrap();
        std::fs::set_permissions(&oauth_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(
            oauth_dir.join("testproj"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let oauth_json = oauth_dir.join("testproj").join("sharepoint.json");
        std::fs::write(&oauth_json, "{}").unwrap();
        std::fs::set_permissions(&oauth_json, std::fs::Permissions::from_mode(0o644)).unwrap();

        let audit = oauth_dir.join("testproj").join("audit.log");
        std::fs::write(&audit, "x").unwrap();
        std::fs::set_permissions(&audit, std::fs::Permissions::from_mode(0o644)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        let file_violations = violations
            .iter()
            .filter(|v| v.rule == SecurityRule::FileSecurityViolation)
            .count();
        assert_eq!(
            file_violations, 4,
            "Expected 4 violations (oauth/, oauth/testproj/, sharepoint.json, audit.log); got: {violations:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_oauth_tree_passes_when_correct() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let oauth_dir = data_dir.join("oauth");
        std::fs::create_dir_all(oauth_dir.join("testproj")).unwrap();
        std::fs::set_permissions(&oauth_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(
            oauth_dir.join("testproj"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();

        for name in &[
            "sharepoint.json",
            ".bearer-map.json",
            "bearer-sharepoint",
            "auth-token",
            "port",
            "pid",
            "audit.log",
            "audit.log.1",
        ] {
            let p = oauth_dir.join("testproj").join(name);
            std::fs::write(&p, "x").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations.is_empty(),
            "No violations expected for correctly-permed oauth tree; got: {violations:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_tokens_only_no_secrets() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["tokens", "testproj", "myplugin"]);
        let token_dir = data_dir.join("tokens").join("testproj").join("myplugin");

        let token_file = token_dir.join("api_key");
        std::fs::write(&token_file, "key123").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        assert!(
            violations.is_empty(),
            "No violations expected when only tokens exist with correct permissions"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_uid_mismatch() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        secure_mkdir(data_dir, &["secrets", "testproj"]);
        let secrets_dir = data_dir.join("secrets").join("testproj");

        let token_file = secrets_dir.join("slack.access_token.enc");
        std::fs::write(&token_file, "secret").unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        let real_uid = std::fs::metadata(&secrets_dir).unwrap().uid();
        let fake_uid = real_uid + 1;
        let violations = SecurityCheck::check_file_security_with_uid(data_dir, fake_uid);
        assert!(
            violations.iter().any(|v| {
                v.rule == SecurityRule::FileSecurityViolation && v.message.contains("owned by uid")
            }),
            "Expected ownership violation when expected UID doesn't match file owner"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_security_token_directory_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let token_service_dir = data_dir.join("tokens").join("testproj").join("slack");
        std::fs::create_dir_all(&token_service_dir).unwrap();
        let tokens_project_dir = data_dir.join("tokens").join("testproj");
        std::fs::set_permissions(&tokens_project_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(&token_service_dir, std::fs::Permissions::from_mode(0o755))
            .unwrap();

        let violations = SecurityCheck::check_file_security(data_dir);
        let dir_violations: Vec<_> = violations
            .iter()
            .filter(|v| {
                v.rule == SecurityRule::FileSecurityViolation && v.message.contains("0o755")
            })
            .collect();
        assert!(
            dir_violations.len() >= 2,
            "Expected violations for tokens/<project>/ and tokens/<project>/slack/ directories"
        );
    }

    #[test]
    fn test_inject_host_timezone_adds_tz_to_every_service() {
        let yaml = "services:\n  \
                    claude:\n    environment:\n      - PORT=3000\n  \
                    mcp-hub:\n    environment:\n      - PORT=4000\n  \
                    mcp-slack:\n    environment:\n      - PORT=5000\n";
        let result = inject_host_timezone(yaml, "Europe/Warsaw").unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
        for service_name in ["claude", "mcp-hub", "mcp-slack"] {
            let env = doc
                .get("services")
                .and_then(|s| s.get(service_name))
                .and_then(|s| s.get("environment"))
                .and_then(|e| e.as_sequence())
                .unwrap_or_else(|| panic!("missing environment sequence for {}", service_name));
            assert!(
                env.iter().any(|v| v.as_str() == Some("TZ=Europe/Warsaw")),
                "service {} missing TZ entry; got {:?}",
                service_name,
                env
            );
        }
    }

    #[test]
    fn test_inject_host_timezone_idempotent() {
        let yaml = "services:\n  claude:\n    environment:\n      - PORT=3000\n";
        let once = inject_host_timezone(yaml, "Europe/Warsaw").unwrap();
        let twice = inject_host_timezone(&once, "Europe/Warsaw").unwrap();
        let count = twice.matches("TZ=Europe/Warsaw").count();
        assert_eq!(count, 1, "TZ entry duplicated; got:\n{}", twice);
    }

    #[test]
    fn test_inject_host_timezone_does_not_overwrite_existing() {
        let yaml = "services:\n  claude:\n    environment:\n      - TZ=America/New_York\n";
        let result = inject_host_timezone(yaml, "Europe/Warsaw").unwrap();
        assert!(
            result.contains("TZ=America/New_York"),
            "existing TZ value clobbered; got:\n{}",
            result
        );
        assert!(
            !result.contains("TZ=Europe/Warsaw"),
            "duplicate TZ entry added; got:\n{}",
            result
        );
    }

    #[test]
    fn test_inject_host_timezone_preserves_existing_env() {
        let yaml = "services:\n  claude:\n    environment:\n      - PORT=3000\n      - DEBUG=1\n";
        let result = inject_host_timezone(yaml, "Europe/Warsaw").unwrap();
        assert!(result.contains("PORT=3000"));
        assert!(result.contains("DEBUG=1"));
        assert!(result.contains("TZ=Europe/Warsaw"));
    }

    #[test]
    fn test_inject_host_timezone_creates_environment_when_missing() {
        let yaml = "services:\n  claude:\n    image: foo\n";
        let result = inject_host_timezone(yaml, "Europe/Warsaw").unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
        let env = doc
            .get("services")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("environment"))
            .and_then(|e| e.as_sequence())
            .expect("environment sequence should be created");
        assert!(env.iter().any(|v| v.as_str() == Some("TZ=Europe/Warsaw")));
    }

    #[test]
    fn test_inject_host_timezone_handles_no_services_key() {
        let yaml = "version: '3'\n";
        let result = inject_host_timezone(yaml, "Europe/Warsaw");
        assert!(
            result.is_ok(),
            "should not error on compose without services"
        );
    }

    #[test]
    fn test_inject_host_timezone_propagates_parse_error() {
        let bad = "this is: not: yaml: : :";
        let result = inject_host_timezone(bad, "Europe/Warsaw");
        assert!(result.is_err());
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.contains("failed to parse compose YAML"),
            "expected parse error message, got: {}",
            msg
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_propagates_tz_to_all_services() {
        let data_dir = tempfile::tempdir().unwrap();
        let config = ResolvedClaudeConfig {
            env: crate::defaults::base_env(),
            flags: default_flags(),
            llm: configured_anthropic_llm(),
            ..Default::default()
        };
        let yaml = render_compose_isolated(
            data_dir.path(),
            "test-project",
            tmp_project_dir(),
            &config,
            &ResolvedIntegrationsConfig::default(),
            None,
            &HostBridgesInfo::default(),
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let services = doc
            .get("services")
            .and_then(|s| s.as_mapping())
            .expect("services mapping");
        assert!(!services.is_empty(), "expected at least one service");
        for (name, service) in services {
            let service_name = name.as_str().unwrap_or("<non-string>");
            let env = service
                .get("environment")
                .and_then(|e| e.as_sequence())
                .unwrap_or_else(|| panic!("service {} has no environment sequence", service_name));
            assert!(
                env.iter()
                    .any(|v| { v.as_str().is_some_and(|s| s.starts_with("TZ=")) }),
                "service {} missing TZ env entry; got {:?}",
                service_name,
                env
            );
        }
    }

    fn auth_test_yaml() -> &'static str {
        r#"
services:
  claude:
    image: speedwave-claude:latest
    environment:
      - CLAUDE_VERSION=1.0.3
"#
    }

    #[test]
    fn apply_auth_config_in_api_key_only() {
        let tmp = tempfile::tempdir().unwrap();
        write_api_key_in(tmp.path(), "test", "sk-ant-api-1234");

        let result = apply_auth_config_in(auth_test_yaml(), "test", tmp.path()).unwrap();
        assert!(
            !result.contains("sk-ant-api-1234") && !result.contains("ANTHROPIC_API_KEY"),
            "the stored key never reaches the rendered env: {result}"
        );
        assert_eq!(
            llm::anthropic_api_key_in(tmp.path(), "test")
                .unwrap()
                .as_deref(),
            Some("sk-ant-api-1234"),
            "the stored key is the one staged for claude"
        );
    }

    #[test]
    fn apply_auth_config_in_drops_the_attribution_switch_once_a_key_is_injected() {
        let tmp = tempfile::tempdir().unwrap();
        write_api_key_in(tmp.path(), "test", "sk-ant-api-1234");
        let yaml = r#"
services:
  claude:
    image: speedwave-claude:latest
    environment:
      - CLAUDE_VERSION=1.0.3
      - CLAUDE_CODE_ATTRIBUTION_HEADER=0
"#;

        let result = apply_auth_config_in(yaml, "test", tmp.path()).unwrap();
        assert!(!result.contains("sk-ant-api-1234"));
        assert!(
            !result.contains("CLAUDE_CODE_ATTRIBUTION_HEADER"),
            "a container billed by an API key must send the attribution block: {result}"
        );
        assert!(result.contains("CLAUDE_VERSION=1.0.3"));
    }

    #[test]
    fn apply_auth_config_in_keeps_the_attribution_switch_without_a_key() {
        let tmp = tempfile::tempdir().unwrap();
        let yaml = r#"
services:
  claude:
    image: speedwave-claude:latest
    environment:
      - CLAUDE_CODE_ATTRIBUTION_HEADER=0
"#;

        let result = apply_auth_config_in(yaml, "test", tmp.path()).unwrap();
        assert!(result.contains("CLAUDE_CODE_ATTRIBUTION_HEADER=0"));
    }

    #[test]
    fn apply_auth_config_in_neither_present() {
        let tmp = tempfile::tempdir().unwrap();
        let result = apply_auth_config_in(auth_test_yaml(), "test", tmp.path()).unwrap();
        assert!(!result.contains("ANTHROPIC_API_KEY="));
        assert_eq!(llm::anthropic_api_key_in(tmp.path(), "test").unwrap(), None);
    }

    #[test]
    fn apply_auth_config_in_empty_api_key_returns_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        write_api_key_in(tmp.path(), "test", "");
        let result = apply_auth_config_in(auth_test_yaml(), "test", tmp.path()).unwrap();
        assert!(!result.contains("ANTHROPIC_API_KEY="));
        assert_eq!(llm::anthropic_api_key_in(tmp.path(), "test").unwrap(), None);
    }

    #[test]
    fn test_security_check_oauth_token_allowed() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - CLAUDE_CODE_OAUTH_TOKEN=sk-ant-oat01-aaaaaaaaaaaaaaaaaaaa
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            !violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoTokensClaude),
            "CLAUDE_CODE_OAUTH_TOKEN must be allowlisted in claude container; got {:?}",
            violations
        );
    }

    #[test]
    fn test_security_check_other_token_still_blocked() {
        let data_dir = tempfile::tempdir().unwrap();
        let yaml = r#"
version: "3"
services:
  claude:
    image: speedwave-claude:latest
    read_only: true
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    tmpfs:
      - /tmp:noexec,nosuid,size=512m
    environment:
      - CLAUDE_VERSION=1.0.3
      - MCP_OS_AUTH_TOKEN=secret-uuid
"#;
        let violations = SecurityCheck::run_with_data_dir(
            yaml,
            "test",
            &[],
            &test_expected_paths(),
            data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::NoTokensClaude),
            "MCP_OS_AUTH_TOKEN must still trigger NoTokensClaude violation"
        );
    }

    #[test]
    fn test_ensure_resources_dir_safe_accepts_real_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = tmp.path().join("plug");
        let resources = plugin.join("claude-resources");
        std::fs::create_dir_all(resources.join("skills")).unwrap();
        std::fs::write(resources.join("skills").join("ok.md"), b"hi").unwrap();
        super::ensure_resources_dir_safe(&plugin, &resources)
            .expect("real directory tree must be accepted");
    }

    #[cfg(unix)]
    #[test]
    fn test_ensure_resources_dir_safe_rejects_root_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = tmp.path().join("plug");
        std::fs::create_dir_all(&plugin).unwrap();
        let resources = plugin.join("claude-resources");
        std::os::unix::fs::symlink("/etc", &resources).unwrap();

        let err = super::ensure_resources_dir_safe(&plugin, &resources)
            .expect_err("symlinked claude-resources must be rejected");
        assert!(err.to_string().contains("symlink"));
    }

    #[cfg(unix)]
    #[test]
    fn test_ensure_resources_dir_safe_rejects_nested_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = tmp.path().join("plug");
        let resources = plugin.join("claude-resources");
        let skills = resources.join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", skills.join("evil.md")).unwrap();

        let err = super::ensure_resources_dir_safe(&plugin, &resources)
            .expect_err("nested symlink in claude-resources must be rejected");
        assert!(err.to_string().contains("symlink"));
    }

    #[test]
    fn test_ensure_resources_dir_safe_rejects_non_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = tmp.path().join("plug");
        std::fs::create_dir_all(&plugin).unwrap();
        let resources = plugin.join("claude-resources");
        std::fs::write(&resources, b"not a dir").unwrap();

        let err = super::ensure_resources_dir_safe(&plugin, &resources)
            .expect_err("non-directory claude-resources must be rejected");
        assert!(err.to_string().contains("not a directory"));
    }

    #[test]
    fn plugin_digests_env_reflects_tree_digest_and_keeps_slug_list_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("digplug");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let vp = fixture_verified_plugin("digplug", Some("digplug"), &plugin_dir, None);
        let mut integrations = crate::config::ResolvedIntegrationsConfig::default();
        integrations.plugins.insert("digplug".to_string(), true);
        let ctx = ApplyPluginsCtx {
            project_name: "proj",
            project_dir: "/tmp/proj",
            integrations: &integrations,
            network_name: "net",
            bridges: &Default::default(),
        };
        let out = apply_plugins_from_verified(VALID_COMPOSE, &ctx, &[vp]).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&out).unwrap();
        let env = get_service_env_seq(&doc, "claude");
        assert!(env.iter().any(|v| v == "SPEEDWAVE_PLUGINS=digplug"));
        assert!(env
            .iter()
            .any(|v| v == "SPW_PLUGIN_DIGESTS=digplug:f00ddeadbeefcafe"));
    }

    #[test]
    fn plugin_service_env_carries_speedwave_version() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("verplug");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let vp = fixture_verified_plugin("verplug", Some("verplug"), &plugin_dir, None);
        let integrations = fixture_integrations_with_enabled("verplug");
        let ctx = ApplyPluginsCtx {
            project_name: "proj",
            project_dir: "/tmp/proj",
            integrations: &integrations,
            network_name: "net",
            bridges: &Default::default(),
        };
        let out = apply_plugins_from_verified(VALID_COMPOSE, &ctx, &[vp]).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&out).unwrap();
        let env = get_service_env_seq(&doc, &plugin::derive_compose_name("verplug"));
        let expected = format!("SPEEDWAVE_VERSION={}", env!("SPEEDWAVE_VERSION"));
        assert!(
            env.iter().any(|v| v == &expected),
            "plugin service must receive the app version. Got: {env:?}"
        );
    }

    #[test]
    fn plugin_with_reserved_speedwave_version_extra_env_fails_render() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("staleplug");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("Containerfile"), b"FROM scratch").unwrap();
        let manifest = plugin::PluginManifest {
            name: "staleplug".into(),
            service_id: Some("staleplug".into()),
            slug: "staleplug".into(),
            version: "1.0.0".into(),
            description: "fixture".into(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(std::collections::HashMap::from([(
                "SPEEDWAVE_VERSION".to_string(),
                "9.9.9".to_string(),
            )])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let vp = plugin::VerifiedPlugin::new(
            manifest,
            plugin_dir,
            "f00ddeadbeefcafe0123456789abcdef".to_string(),
        );
        let integrations = fixture_integrations_with_enabled("staleplug");
        let ctx = ApplyPluginsCtx {
            project_name: "proj",
            project_dir: "/tmp/proj",
            integrations: &integrations,
            network_name: "net",
            bridges: &Default::default(),
        };
        let err = apply_plugins_from_verified(VALID_COMPOSE, &ctx, &[vp])
            .expect_err("reserved extra_env key must fail the render");
        assert!(
            err.to_string().contains("reserved"),
            "expected reserved-key rejection, got: {err}"
        );
    }

    fn fixture_compose_yaml() -> &'static str {
        r#"
services:
  claude:
    image: speedwave-claude:test
    environment: []
    volumes: []
  mcp-hub:
    image: speedwave-mcp-hub:test
    environment: []
"#
    }

    fn fixture_integrations_with_enabled(slug: &str) -> ResolvedIntegrationsConfig {
        let mut cfg = ResolvedIntegrationsConfig::default();
        cfg.plugins.insert(slug.to_string(), true);
        cfg
    }

    fn fixture_verified_plugin(
        slug: &str,
        service_id: Option<&str>,
        plugin_dir: &Path,
        mem_limit: Option<&str>,
    ) -> plugin::VerifiedPlugin {
        fixture_verified_plugin_full(slug, service_id, plugin_dir, mem_limit, None)
    }

    fn fixture_plugin_manifest(slug: &str, service_id: Option<&str>) -> plugin::PluginManifest {
        plugin::PluginManifest {
            name: slug.into(),
            service_id: service_id.map(String::from),
            slug: slug.into(),
            version: "1.0.0".into(),
            description: "fixture".into(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: plugin::TokenMount::ReadOnly,
            auth_fields: vec![],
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

    fn fixture_verified_plugin_full(
        slug: &str,
        service_id: Option<&str>,
        plugin_dir: &Path,
        mem_limit: Option<&str>,
        host_bridge: Option<plugin::HostBridgeManifest>,
    ) -> plugin::VerifiedPlugin {
        if service_id.is_some() {
            std::fs::create_dir_all(plugin_dir).ok();
            std::fs::write(plugin_dir.join("Containerfile"), b"FROM scratch").ok();
        }
        let mut manifest = fixture_plugin_manifest(slug, service_id);
        manifest.mem_limit = mem_limit.map(String::from);
        manifest.host_bridge = host_bridge;
        plugin::VerifiedPlugin::new(
            manifest,
            plugin_dir.to_path_buf(),
            "f00ddeadbeefcafe0123456789abcdef".to_string(),
        )
    }

    fn fixture_host_bridge_manifest(url_env: &str, token_env: &str) -> plugin::HostBridgeManifest {
        let roles = std::collections::HashMap::from([(
            "worker".to_string(),
            plugin::HostBridgeRoleAuth::Header {
                name: "x-bridge-auth".to_string(),
            },
        )]);
        plugin::HostBridgeManifest {
            url_env: url_env.into(),
            token_env: token_env.into(),
            roles,
            origin_policy: plugin::HostBridgeOriginPolicy::default(),
            max_frame_bytes: None,
            collision_policy: plugin::HostBridgeCollisionPolicy::default(),
            pending_slot_timeout_secs: None,
            display_name: "Fixture".into(),
            preferred_port: None,
            persistent_token: false,
        }
    }

    fn manifest_for_bridge_tests(
        slug: &str,
        host_bridge: Option<plugin::HostBridgeManifest>,
    ) -> plugin::PluginManifest {
        let mut manifest = fixture_plugin_manifest(slug, Some(slug));
        manifest.host_bridge = host_bridge;
        manifest
    }

    fn bridge_lock(port: u16, token: &str) -> plugin_bridge::LiveBridge {
        plugin_bridge::LiveBridge {
            port,
            auth_token: token.to_string(),
        }
    }

    fn manifest_with_bridge(slug: &str) -> plugin::PluginManifest {
        let host_bridge = fixture_host_bridge_manifest(
            "EXAMPLE_PLUGIN_BRIDGE_URL",
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
        );
        manifest_for_bridge_tests(slug, Some(host_bridge))
    }

    #[test]
    fn build_host_bridge_registration_takes_port_and_token_from_the_lock() {
        let m = manifest_with_bridge("example-plugin");
        let reg = build_host_bridge_registration(&m, Some(bridge_lock(53107, "tok-123")))
            .expect("a lock must produce a registration");
        assert_eq!(reg.plugin_slug, "example-plugin");
        assert_eq!(reg.port, 53107);
        assert_eq!(reg.auth_token, "tok-123");
        assert_eq!(reg.url_env, "EXAMPLE_PLUGIN_BRIDGE_URL");
        assert_eq!(reg.token_env, "EXAMPLE_PLUGIN_BRIDGE_TOKEN");
    }

    #[test]
    fn build_host_bridge_registration_skips_a_missing_lock_and_a_missing_bridge() {
        let m = manifest_with_bridge("example-plugin");
        assert!(build_host_bridge_registration(&m, None).is_none());

        let no_bridge = manifest_for_bridge_tests("example-plugin", None);
        assert!(
            build_host_bridge_registration(&no_bridge, Some(bridge_lock(53107, "t"))).is_none()
        );
    }

    #[test]
    fn collect_host_bridges_keeps_the_plugins_with_a_lock_sorted_by_slug() {
        let first = manifest_with_bridge("zeta-plugin");
        let second = manifest_with_bridge("alpha-plugin");
        let no_lock = manifest_with_bridge("beta-plugin");

        let info = collect_host_bridges([
            (&first, Some(bridge_lock(53111, "tok-a"))),
            (&no_lock, None),
            (&second, Some(bridge_lock(53107, "tok-b"))),
        ]);
        assert_eq!(info.bridges.len(), 2);
        assert_eq!(info.bridges[0].plugin_slug, "alpha-plugin");
        assert_eq!(info.bridges[0].port, 53107);
        assert_eq!(info.bridges[1].plugin_slug, "zeta-plugin");
        assert_eq!(info.bridges[1].port, 53111);
    }

    #[test]
    fn host_bridges_from_disk_in_returns_empty_when_plugins_dir_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let info = host_bridges_from_disk_in(tmp.path(), "resql");
        assert!(info.bridges.is_empty());
    }

    #[test]
    fn host_bridges_from_disk_in_degrades_to_empty_on_list_error() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("plugins"), b"not a directory").unwrap();
        let info = host_bridges_from_disk_in(tmp.path(), "resql");
        assert!(info.bridges.is_empty());
    }

    #[test]
    fn host_bridge_registration_debug_redacts_auth_token() {
        let m = manifest_with_bridge("example-plugin");
        let token = "11111111-2222-3333-4444-555555555555";
        let reg = build_host_bridge_registration(&m, Some(bridge_lock(60123, token)))
            .expect("a lock must produce a registration");
        let dbg = format!("{reg:?}");
        assert!(
            !dbg.contains(token),
            "auth token must not appear in Debug output: {dbg}"
        );
        assert!(dbg.contains("REDACTED"));
        assert!(dbg.contains("example-plugin"));
        assert!(dbg.contains("60123"));
    }

    #[test]
    fn test_apply_plugins_revalidates_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("evil");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let vp = fixture_verified_plugin("evil", Some("evil"), &plugin_dir, Some("999g"));
        let cfg = fixture_integrations_with_enabled("evil");
        let result = super::apply_plugins_from_verified(
            fixture_compose_yaml(),
            &super::ApplyPluginsCtx {
                project_name: "test-project",
                project_dir: tmp_project_dir(),
                integrations: &cfg,
                network_name: "test-net",
                bridges: &super::HostBridgesInfo::default(),
            },
            &[vp],
        );
        let err = result.expect_err("oversized mem_limit must be rejected at render");
        assert!(err.to_string().contains("exceeds maximum"));
    }

    #[test]
    fn test_apply_plugins_rejects_compose_name_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("decoy");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let yaml = r#"
services:
  claude:
    image: speedwave-claude:test
    environment: []
    volumes: []
  mcp-hub:
    image: speedwave-mcp-hub:test
    environment: []
  mcp-decoy:
    image: pre-existing:test
"#;
        let cfg = fixture_integrations_with_enabled("decoy");
        let vp = fixture_verified_plugin("decoy", Some("decoy"), &plugin_dir, None);
        let err = super::apply_plugins_from_verified(
            yaml,
            &super::ApplyPluginsCtx {
                project_name: "test-project",
                project_dir: tmp_project_dir(),
                integrations: &cfg,
                network_name: "test-net",
                bridges: &super::HostBridgesInfo::default(),
            },
            &[vp],
        )
        .expect_err("collision must abort the render");
        assert!(
            err.to_string().contains("would overwrite"),
            "expected collision rejection, got: {err}"
        );
    }

    #[test]
    fn test_apply_plugins_renders_enabled_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("ok-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let cfg = fixture_integrations_with_enabled("ok-plugin");
        let vp = fixture_verified_plugin("ok-plugin", Some("ok-plugin"), &plugin_dir, None);
        let yaml = super::apply_plugins_from_verified(
            fixture_compose_yaml(),
            &super::ApplyPluginsCtx {
                project_name: "test-project",
                project_dir: tmp_project_dir(),
                integrations: &cfg,
                network_name: "test-net",
                bridges: &super::HostBridgesInfo::default(),
            },
            &[vp],
        )
        .expect("happy path must render");
        assert!(
            yaml.contains("mcp-ok-plugin"),
            "rendered YAML must contain plugin service"
        );
        assert!(yaml.contains("SPEEDWAVE_PLUGINS=ok-plugin"));
    }

    #[test]
    fn test_ensure_resources_dir_safe_accepts_deep_nesting() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin = tmp.path().join("plug");
        let deep = plugin.join("claude-resources/skills/sub/deeper");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("ok.md"), b"hi").unwrap();
        super::ensure_resources_dir_safe(&plugin, &plugin.join("claude-resources"))
            .expect("deep real-directory tree must be accepted");
    }

    #[test]
    fn plugin_render_emits_claude_resources_mount_and_passes_security_check() {
        let tmp_data_dir = tempfile::tempdir().unwrap();
        let (yaml, manifest) =
            render_presalefix_plugin_mount(tmp_data_dir.path(), Some("presalefix"), true);
        assert!(
            yaml.contains(":/speedwave/plugins/presalefix:ro"),
            "regression surface not exercised — claude-resources mount missing"
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[manifest],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(violations.is_empty(), "got: {violations:?}");
    }

    #[test]
    fn resource_only_plugin_render_mounts_resources_and_passes_security_check() {
        let tmp_data_dir = tempfile::tempdir().unwrap();
        let (yaml, manifest) = render_presalefix_plugin_mount(tmp_data_dir.path(), None, false);
        assert!(
            yaml.contains(":/speedwave/plugins/presalefix:ro"),
            "regression surface not exercised — claude-resources mount missing"
        );
        let violations = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[manifest],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(violations.is_empty(), "got: {violations:?}");
    }

    #[test]
    fn plugin_render_with_retargeted_mount_fails_security_check() {
        let tmp = tempfile::tempdir().unwrap();
        let (yaml, manifest) = render_presalefix_plugin_mount(tmp.path(), Some("presalefix"), true);
        let tampered = yaml.replace("/speedwave/plugins/presalefix", "/etc/evil");
        let tmp_data_dir = tempfile::tempdir().unwrap();
        let violations = SecurityCheck::run_with_data_dir(
            &tampered,
            "test",
            &[manifest],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(
            !violations.is_empty(),
            "retargeted plugin mount must fail SecurityCheck"
        );
    }

    fn render_presalefix_plugin_mount(
        data_dir: &std::path::Path,
        service_id: Option<&str>,
        with_containerfile: bool,
    ) -> (String, plugin::PluginManifest) {
        let plugin_dir = data_dir.join("plugins").join("presalefix");
        std::fs::create_dir_all(plugin_dir.join("claude-resources")).unwrap();
        std::fs::write(plugin_dir.join("claude-resources").join("s.md"), "x").unwrap();
        if with_containerfile {
            std::fs::write(plugin_dir.join("Containerfile"), b"FROM scratch").unwrap();
        }
        let manifest = fixture_plugin_manifest("presalefix", service_id);
        let plugin = plugin::VerifiedPlugin::new(
            manifest.clone(),
            plugin_dir.to_path_buf(),
            "f00ddeadbeefcafe0123456789abcdef".to_string(),
        );
        let cfg = fixture_integrations_with_enabled("presalefix");
        let ctx = ApplyPluginsCtx {
            project_name: "test",
            project_dir: "/test/project",
            integrations: &cfg,
            network_name: "test-net",
            bridges: &HostBridgesInfo::default(),
        };
        let base = with_hub_policy_and_audit_mounts(&valid_compose_yaml(), data_dir, "test");
        let yaml = apply_plugins_from_verified(&base, &ctx, &[plugin]).unwrap();
        (yaml, manifest)
    }

    #[test]
    fn plugin_mount_with_foreign_source_fails_security_check() {
        let tmp_data_dir = tempfile::tempdir().unwrap();
        let (yaml, _) = render_presalefix_plugin_mount(tmp_data_dir.path(), None, false);
        assert!(yaml.contains("claude-resources:/speedwave/plugins/presalefix:ro"));
        let baseline = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(baseline.is_empty(), "valid render must pass: {baseline:?}");
        let tampered = yaml.replace(
            "claude-resources:/speedwave/plugins/presalefix:ro",
            "/etc:/speedwave/plugins/presalefix:ro",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &tampered,
            "test",
            &[],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ClaudeWorkspaceMount
                    && v.message.contains("presalefix")),
            "foreign plugin mount source must be rejected, got: {violations:?}"
        );
    }

    #[test]
    fn plugin_mount_with_traversal_slug_fails_security_check() {
        let tmp_data_dir = tempfile::tempdir().unwrap();
        let (yaml, _) = render_presalefix_plugin_mount(tmp_data_dir.path(), None, false);
        assert!(yaml.contains("claude-resources:/speedwave/plugins/presalefix:ro"));
        let traversal_source = tmp_data_dir
            .path()
            .join("plugins")
            .join("legit/../evil")
            .join("claude-resources");
        let traversal_source = traversal_source.to_string_lossy();
        let original_line = yaml
            .lines()
            .find(|l| l.contains("claude-resources:/speedwave/plugins/presalefix:ro"))
            .unwrap()
            .trim_start()
            .trim_start_matches("- ");
        let tampered = yaml.replace(
            original_line,
            &format!("{traversal_source}:/speedwave/plugins/legit/../evil:ro"),
        );
        let violations = SecurityCheck::run_with_data_dir(
            &tampered,
            "test",
            &[],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ClaudeWorkspaceMount
                    && v.message.contains("evil")),
            "traversal plugin slug must be rejected before any path is built from it, got: {violations:?}"
        );
    }

    #[test]
    fn plugin_mount_without_ro_fails_security_check() {
        let tmp_data_dir = tempfile::tempdir().unwrap();
        let (yaml, _) = render_presalefix_plugin_mount(tmp_data_dir.path(), None, false);
        assert!(yaml.contains(":/speedwave/plugins/presalefix:ro"));
        let baseline = SecurityCheck::run_with_data_dir(
            &yaml,
            "test",
            &[],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(baseline.is_empty(), "valid render must pass: {baseline:?}");
        let tampered = yaml.replace(
            ":/speedwave/plugins/presalefix:ro",
            ":/speedwave/plugins/presalefix:rw",
        );
        let violations = SecurityCheck::run_with_data_dir(
            &tampered,
            "test",
            &[],
            &test_expected_paths(),
            tmp_data_dir.path(),
        );
        assert!(
            violations
                .iter()
                .any(|v| v.rule == SecurityRule::ClaudeWorkspaceMount
                    && v.message.contains("presalefix")),
            "writable plugin mount must be rejected, got: {violations:?}"
        );
    }

    fn render_with_host_bridge_plugin(
        slug: &str,
        url_env: &str,
        token_env: &str,
        bridges: &super::HostBridgesInfo,
    ) -> anyhow::Result<String> {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join(slug);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let vp = fixture_verified_plugin_full(
            slug,
            Some(slug),
            &plugin_dir,
            None,
            Some(fixture_host_bridge_manifest(url_env, token_env)),
        );
        let cfg = fixture_integrations_with_enabled(slug);
        super::apply_plugins_from_verified(
            fixture_compose_yaml(),
            &super::ApplyPluginsCtx {
                project_name: "test-project",
                project_dir: tmp_project_dir(),
                integrations: &cfg,
                network_name: "test-net",
                bridges,
            },
            &[vp],
        )
    }

    #[test]
    fn test_render_compose_default_bridges_omits_host_bridge_env() {
        let yaml = render_with_host_bridge_plugin(
            "example-plugin",
            "EXAMPLE_PLUGIN_BRIDGE_URL",
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
            &super::HostBridgesInfo::default(),
        )
        .unwrap();
        assert!(
            !yaml.contains("EXAMPLE_PLUGIN_BRIDGE_URL"),
            "host-bridge env must NOT be injected when bridges is empty, got:\n{yaml}"
        );
        assert!(!yaml.contains("EXAMPLE_PLUGIN_BRIDGE_TOKEN"));
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_with_host_bridge_registration_injects_url_and_token() {
        let _guard = super::pin_direct_addressing(consts::LIMA_VZ_HOST_IP);
        let bridges = super::HostBridgesInfo {
            bridges: vec![super::HostBridgeRegistration {
                plugin_slug: "example-plugin".to_string(),
                port: 54321,
                auth_token: "test-token-abc".to_string(),
                url_env: "EXAMPLE_PLUGIN_BRIDGE_URL".to_string(),
                token_env: "EXAMPLE_PLUGIN_BRIDGE_TOKEN".to_string(),
            }],
        };
        let yaml = render_with_host_bridge_plugin(
            "example-plugin",
            "EXAMPLE_PLUGIN_BRIDGE_URL",
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
            &bridges,
        )
        .unwrap();
        assert!(
            yaml.contains("EXAMPLE_PLUGIN_BRIDGE_URL"),
            "EXAMPLE_PLUGIN_BRIDGE_URL must be injected"
        );
        assert!(
            yaml.contains("EXAMPLE_PLUGIN_BRIDGE_TOKEN"),
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN must be injected"
        );
        assert!(yaml.contains("54321"), "port must appear in URL");
        assert!(yaml.contains("test-token-abc"), "token must appear in env");
    }

    #[test]
    fn llm_provider_key_is_sealed_in_the_secret_store_not_in_the_tokens_tree() {
        let dir = tempfile::tempdir().unwrap();
        store_provider_key(dir.path(), "myproj", "openrouter", "sk-test-1");

        let sealed = dir.path().join("secrets/myproj/llm.openrouter_api_key.enc");
        assert!(sealed.is_file());
        assert!(!std::fs::read_to_string(&sealed)
            .unwrap()
            .contains("sk-test-1"));
        assert!(!dir.path().join("tokens").exists());
        store_provider_key(dir.path(), "myproj", "my-anthropic", "sk-test-2");
        let name =
            speedwave_secret_store::SecretName::llm_provider_key("myproj", "my-anthropic").unwrap();
        let stored = speedwave_secret_store::SecretStore::open(dir.path())
            .unwrap()
            .read(&name)
            .unwrap()
            .unwrap();
        assert_eq!(stored.as_str(), "sk-test-2");
    }

    #[test]
    fn local_llm_secrets_are_read_from_the_store_by_allow_listed_file() {
        let dir = tempfile::tempdir().unwrap();
        write_local_llm_secret(dir.path(), "myproj", "api_key", "sk-local\n");
        write_local_llm_secret(dir.path(), "myproj", "custom_headers", "X-A: b");

        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "myproj", "api_key").as_deref(),
            Some("sk-local")
        );
        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "myproj", "custom_headers").as_deref(),
            Some("X-A: b")
        );
        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "myproj", "random"),
            None
        );
        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "myproj", "../passwd"),
            None
        );
        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "../etc", "api_key"),
            None
        );
        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "empty", "api_key"),
            None
        );
    }

    #[test]
    fn local_llm_secret_that_cannot_be_read_falls_back_to_none() {
        let dir = tempfile::tempdir().unwrap();
        write_local_llm_secret(dir.path(), "myproj", "api_key", "sk-local");
        std::fs::write(
            dir.path().join("secrets/myproj/local-llm.api_key.enc"),
            "garbage\n",
        )
        .unwrap();

        assert_eq!(
            read_local_llm_token_opt_in(dir.path(), "myproj", "api_key"),
            None
        );
    }

    #[test]
    fn apply_llm_config_local_provider_renders_with_dummy_when_no_key() {
        let data_dir = tempfile::tempdir().unwrap();
        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("my-model".to_string()),
            base_url: Some("http://host.docker.internal:8080/anthropic".to_string()),
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm.proxy_enabled = Some(false);
        let wiring = llm::claude_llm_env_in(data_dir.path(), &llm, "test-project").unwrap();
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);

        assert_eq!(
            wiring.auth_token.as_deref(),
            Some("sk-no-key-required"),
            "Expected the dummy token to be staged as a secret"
        );
        assert!(
            !env.iter().any(|e| e.starts_with("ANTHROPIC_AUTH_TOKEN=")),
            "the token is never rendered into env, got env: {env:?}"
        );
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_BASE_URL=http://host.docker.internal:8080/anthropic"),
            "Base URL with path prefix lost, got env: {env:?}"
        );
        assert!(
            env.iter()
                .any(|e| e == "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME=my-model (Local)"),
            "Expected 'Local' display label, got env: {env:?}"
        );
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_CUSTOM_HEADERS=")),
            "Custom headers must not be injected when flag is false, got env: {env:?}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_host_bridge_url_uses_host_docker_internal() {
        let _guard = super::pin_direct_addressing(consts::LIMA_VZ_HOST_IP);
        let bridges = super::HostBridgesInfo {
            bridges: vec![super::HostBridgeRegistration {
                plugin_slug: "example-plugin".to_string(),
                port: 54321,
                auth_token: "tok".to_string(),
                url_env: "EXAMPLE_PLUGIN_BRIDGE_URL".to_string(),
                token_env: "EXAMPLE_PLUGIN_BRIDGE_TOKEN".to_string(),
            }],
        };
        let yaml = render_with_host_bridge_plugin(
            "example-plugin",
            "EXAMPLE_PLUGIN_BRIDGE_URL",
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
            &bridges,
        )
        .unwrap();
        assert!(
            yaml.contains("ws://host.docker.internal:54321/"),
            "URL must use host.docker.internal alias"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn test_render_compose_host_bridge_url_uses_relay_port_under_mirrored() {
        let _guard = super::pin_mirrored_addressing();
        let bridges = super::HostBridgesInfo {
            bridges: vec![super::HostBridgeRegistration {
                plugin_slug: "example-plugin".to_string(),
                port: 54321,
                auth_token: "tok".to_string(),
                url_env: "EXAMPLE_PLUGIN_BRIDGE_URL".to_string(),
                token_env: "EXAMPLE_PLUGIN_BRIDGE_TOKEN".to_string(),
            }],
        };
        let yaml = render_with_host_bridge_plugin(
            "example-plugin",
            "EXAMPLE_PLUGIN_BRIDGE_URL",
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
            &bridges,
        )
        .unwrap();
        let relay = 54321u16 ^ 0x4000;
        assert!(
            yaml.contains(&format!("ws://host.docker.internal:{relay}/")),
            "container URL must use the relay port {relay}, not the bind port"
        );
        assert!(
            !yaml.contains("host.docker.internal:54321"),
            "must not use the raw bind port under mirrored mode"
        );
    }

    #[test]
    fn apply_llm_config_local_uses_default_base_url_when_none() {
        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("foo".to_string()),
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm.proxy_enabled = Some(false);
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);
        let expected = format!("ANTHROPIC_BASE_URL={}", default_base_url("local").unwrap());
        assert!(
            env.iter().any(|e| e == &expected),
            "Expected default base_url for 'local', got: {env:?}"
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn test_render_compose_host_bridge_adds_extra_hosts_for_plugin_service() {
        let bridges = super::HostBridgesInfo {
            bridges: vec![super::HostBridgeRegistration {
                plugin_slug: "example-plugin".to_string(),
                port: 54321,
                auth_token: "tok".to_string(),
                url_env: "EXAMPLE_PLUGIN_BRIDGE_URL".to_string(),
                token_env: "EXAMPLE_PLUGIN_BRIDGE_TOKEN".to_string(),
            }],
        };
        let yaml = render_with_host_bridge_plugin(
            "example-plugin",
            "EXAMPLE_PLUGIN_BRIDGE_URL",
            "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
            &bridges,
        )
        .unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let services = doc.get("services").and_then(|v| v.as_mapping()).unwrap();
        let mcp_example_plugin = services
            .get(serde_yaml_ng::Value::String(
                "mcp-example-plugin".to_string(),
            ))
            .and_then(|v| v.as_mapping())
            .expect("mcp-example-plugin service must be present");
        let extra_hosts = mcp_example_plugin
            .get(serde_yaml_ng::Value::String("extra_hosts".to_string()))
            .expect("mcp-example-plugin needs extra_hosts for host.docker.internal");
        let entries: Vec<String> = extra_hosts
            .as_sequence()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert!(
            entries
                .iter()
                .any(|e| e.starts_with("host.docker.internal:")),
            "extra_hosts must include host.docker.internal entry, got: {entries:?}"
        );
    }

    #[test]
    fn test_apply_plugins_from_verified_skips_bridge_for_plugins_without_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("notbridge");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let vp = fixture_verified_plugin("notbridge", Some("notbridge"), &plugin_dir, None);
        let bridges = super::HostBridgesInfo {
            bridges: vec![super::HostBridgeRegistration {
                plugin_slug: "notbridge".to_string(),
                port: 54321,
                auth_token: "tok".to_string(),
                url_env: "SOMETHING_URL".to_string(),
                token_env: "SOMETHING_TOKEN".to_string(),
            }],
        };
        let cfg = fixture_integrations_with_enabled("notbridge");
        let yaml = super::apply_plugins_from_verified(
            fixture_compose_yaml(),
            &super::ApplyPluginsCtx {
                project_name: "test-project",
                project_dir: tmp_project_dir(),
                integrations: &cfg,
                network_name: "test-net",
                bridges: &bridges,
            },
            &[vp],
        )
        .unwrap();
        assert!(
            !yaml.contains("SOMETHING_URL"),
            "plugin without host_bridge manifest must NOT receive bridge env"
        );
    }

    #[test]
    fn test_apply_plugins_from_verified_skips_bridge_when_no_registration_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("example-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let vp = fixture_verified_plugin_full(
            "example-plugin",
            Some("example-plugin"),
            &plugin_dir,
            None,
            Some(fixture_host_bridge_manifest(
                "EXAMPLE_PLUGIN_BRIDGE_URL",
                "EXAMPLE_PLUGIN_BRIDGE_TOKEN",
            )),
        );
        let bridges = super::HostBridgesInfo {
            bridges: vec![super::HostBridgeRegistration {
                plugin_slug: "other".to_string(),
                port: 54322,
                auth_token: "x".to_string(),
                url_env: "OTHER_URL".to_string(),
                token_env: "OTHER_TOKEN".to_string(),
            }],
        };
        let cfg = fixture_integrations_with_enabled("example-plugin");
        let yaml = super::apply_plugins_from_verified(
            fixture_compose_yaml(),
            &super::ApplyPluginsCtx {
                project_name: "test-project",
                project_dir: tmp_project_dir(),
                integrations: &cfg,
                network_name: "test-net",
                bridges: &bridges,
            },
            &[vp],
        )
        .unwrap();
        assert!(
            !yaml.contains("EXAMPLE_PLUGIN_BRIDGE_URL"),
            "example-plugin declares host_bridge but no registration matches its slug"
        );
    }

    #[test]
    fn default_base_url_for_local_matches_ollama() {
        assert_eq!(default_base_url("local"), default_base_url("ollama"));
    }

    #[test]
    fn provider_display_label_local_returns_local() {
        assert_eq!(provider_display_label("local"), "Local");
    }

    #[test]
    fn apply_llm_config_ignores_orphaned_token_when_flag_is_false() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("crash-recovery-{}", std::process::id());
        write_local_llm_secret(
            data_dir.path(),
            &project,
            "api_key",
            "leaked-secret-from-crash",
        );

        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("test-model".to_string()),
            base_url: Some("http://host.docker.internal:8080".to_string()),
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        llm.proxy_enabled = Some(false);
        let wiring = llm::claude_llm_env_in(data_dir.path(), &llm, &project).unwrap();
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let env = get_claude_env(&rendered);

        assert_eq!(
            wiring.auth_token.as_deref(),
            Some("sk-no-key-required"),
            "Orphaned token file MUST NOT leak when has_api_key=false"
        );
        assert!(
            !env.iter().any(|e| e.contains("leaked-secret-from-crash")),
            "Leaked secret must not appear in rendered YAML: {env:?}"
        );
    }

    #[test]
    fn apply_llm_config_multiline_custom_headers_survives_yaml_roundtrip() {
        let data_dir = tempfile::tempdir().unwrap();
        let project = format!("custom-headers-roundtrip-{}", std::process::id());
        let multiline = "X-Foo: bar\nX-Tenant-ID: acme\nOcp-Apim-Subscription-Key: secret-123";
        write_local_llm_secret(data_dir.path(), &project, "custom_headers", multiline);

        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("test-model".to_string()),
            base_url: Some("http://host.docker.internal:8080".to_string()),
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: true,
            ..Default::default()
        };
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::None);
        let rendered = apply_llm_config(COMPOSE_TEMPLATE, &llm).unwrap();
        let wiring = llm::claude_llm_env_in(data_dir.path(), &llm, &project).unwrap();

        let env = get_claude_env(&rendered);
        assert!(
            !env.iter()
                .any(|e| e.starts_with("ANTHROPIC_CUSTOM_HEADERS=")),
            "custom headers are staged as a secret file, never rendered: {env:?}"
        );
        let value = wiring
            .custom_headers
            .as_deref()
            .expect("custom headers must be staged");

        assert!(
            !value.contains('\n'),
            "the headers file holds the single-line flattened form, got: {value:?}"
        );
        for header in multiline.split('\n') {
            assert!(
                value.contains(header),
                "header {header:?} missing after flattening, got: {value:?}"
            );
        }
        let _: serde_yaml_ng::Value = serde_yaml_ng::from_str(&rendered)
            .expect("rendered compose must re-parse — block-literal regression?");
    }

    #[test]
    fn validate_network_refs_accepts_valid_topology() {
        let yaml = r#"
services:
  claude:
    networks:
      - speedwave_net
  hub:
    networks:
      - speedwave_net
      - speedwave_net_office
networks:
  speedwave_net:
    driver: bridge
  speedwave_net_office:
    name: speedwave_net_office
    external: true
"#;
        validate_compose_network_refs(yaml).unwrap();
    }

    #[test]
    fn validate_network_refs_rejects_undefined_reference() {
        let yaml = r#"
services:
  claude:
    networks:
      - speedwave_speedwave_network
networks:
  speedwave_network:
    driver: bridge
"#;
        let err = validate_compose_network_refs(yaml).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("'claude'"), "missing service name: {msg}");
        assert!(
            msg.contains("'speedwave_speedwave_network'"),
            "missing offending ref: {msg}"
        );
        assert!(
            msg.contains("speedwave_network"),
            "missing declared-list: {msg}"
        );
    }

    #[test]
    fn validate_network_refs_handles_no_networks_block() {
        let yaml = r#"
services:
  claude:
    image: example
"#;
        validate_compose_network_refs(yaml).unwrap();
    }

    #[test]
    fn validate_network_refs_rejects_truncated_name() {
        let yaml = r#"
services:
  claude:
    networks:
      - speedwave_
networks:
  speedwave_speedwave_network:
    driver: bridge
"#;
        let err = validate_compose_network_refs(yaml).unwrap_err();
        assert!(err.to_string().contains("'speedwave_'"));
    }

    #[test]
    fn validate_network_refs_handles_services_without_networks_field() {
        let yaml = r#"
services:
  claude: {}
  hub:
    networks:
      - net1
networks:
  net1:
    driver: bridge
"#;
        validate_compose_network_refs(yaml).unwrap();
    }

    #[test]
    fn validate_network_refs_accepts_map_form_networks_in_service() {
        let yaml = r#"
services:
  claude:
    networks:
      net1:
        aliases:
          - claude.local
networks:
  net1:
    driver: bridge
"#;
        validate_compose_network_refs(yaml).unwrap();
    }

    #[test]
    fn validate_network_refs_accepts_null_networks() {
        let yaml = r#"
services:
  claude:
    networks: null
networks:
  net1:
    driver: bridge
"#;
        validate_compose_network_refs(yaml).unwrap();
    }

    #[test]
    fn validate_network_refs_bails_on_unknown_yaml_shape() {
        let yaml = r#"
services:
  claude:
    networks: just-a-string
networks:
  net1:
    driver: bridge
"#;
        let err = validate_compose_network_refs(yaml).unwrap_err();
        assert!(
            err.to_string().contains("neither a sequence nor a mapping"),
            "unknown shape must bail with descriptive error, got: {err}"
        );
    }

    #[test]
    fn save_compose_bails_on_invalid_in_memory_yaml() {
        let project = format!("save-validate-{}", std::process::id());
        let yaml = r#"
services:
  claude:
    networks:
      - bogus
networks:
  speedwave_net:
    driver: bridge
"#;
        let data_dir = tempfile::tempdir().unwrap();
        let err = super::save_compose_in(data_dir.path(), &project, yaml).unwrap_err();
        assert!(
            err.to_string().contains("in-memory YAML failed validation"),
            "expected in-memory diagnostic: {err}"
        );

        let path = super::compose_output_path_in(data_dir.path(), &project).unwrap();
        assert!(
            !path.exists(),
            "compose.yml must not exist after pre-write bail"
        );
    }

    #[test]
    fn save_compose_bails_when_disk_content_diverges_from_memory() {
        let project = format!("save-disk-divergence-{}", std::process::id());
        let valid_yaml = r#"
services:
  claude:
    networks:
      - speedwave_net
networks:
  speedwave_net:
    driver: bridge
"#;
        let corrupt_yaml = r#"
services:
  claude:
    networks:
      - speedwave_
networks:
  speedwave_net:
    driver: bridge
"#;
        let data_dir = tempfile::tempdir().unwrap();
        super::FORCE_DISK_GARBAGE.with(|c| *c.borrow_mut() = Some(corrupt_yaml.to_string()));
        let err = super::save_compose_in(data_dir.path(), &project, valid_yaml).unwrap_err();
        assert!(
            err.to_string().contains("disk content failed validation"),
            "expected disk-corruption diagnostic, got: {err}"
        );
        assert!(
            err.to_string().contains("in-memory length"),
            "expected length diagnostic, got: {err}"
        );
    }

    #[test]
    fn save_compose_read_back_io_error_has_actionable_context() {
        let project = format!("save-readback-ok-{}", std::process::id());
        let valid_yaml = r#"
services:
  claude:
    networks:
      - speedwave_net
networks:
  speedwave_net:
    driver: bridge
"#;
        let data_dir = tempfile::tempdir().unwrap();
        super::FORCE_DISK_GARBAGE.with(|c| *c.borrow_mut() = Some(valid_yaml.to_string()));
        super::save_compose_in(data_dir.path(), &project, valid_yaml).unwrap();
    }
}
