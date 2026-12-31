//! Security validation framework over rendered compose YAML + host filesystem.
//! Gate that blocks `compose_up` on any hardening/token/volume violation.

use crate::claude_managed::{file_sets_proxy_address, proxy_address, ProxyAddress};
use crate::config::ResolvedClaudeConfig;
use crate::consts;
use crate::engine_path::{str_to_engine_path, to_engine_path, vm_path_join};
use crate::git_allowlist::GitForgeService;
use crate::plugin::{self, PluginManifest};
use strum::EnumProperty;

use super::container_user;
use super::prepare::ide_lock_dir;
use super::secret_slots::{
    claude_secrets_mount, expected_slot_mounts, hub_policy_mount, hub_secrets_mount,
    is_under_secrets_root, proxy_config_mount, proxy_git_mount, proxy_policy_mount,
    proxy_tokens_mount, worker_auth_mount, worker_tokens_mount, CLAUDE_SECRETS_TARGET, HUB_SERVICE,
    PROXY_SERVICE, WORKER_AUTH_TARGET,
};

const IDE_LOCK_TARGET: &str = "/home/speedwave/.claude/ide";

/// Expected engine paths for security validation.
/// Single source of truth — used by both render_compose() and SecurityCheck.
pub struct SecurityExpectedPaths {
    project_engine_path: String,
    telemetry_locked: bool,
    proxy_address: ProxyAddress,
}

impl SecurityExpectedPaths {
    /// Returns the engine-format project directory path.
    pub fn project_engine_path(&self) -> &str {
        &self.project_engine_path
    }

    /// Computes what `SecurityCheck::run` expects of a project.
    pub fn compute(project_dir: &str, resolved: &ResolvedClaudeConfig) -> anyhow::Result<Self> {
        let project_engine_path = to_engine_path(std::path::Path::new(project_dir))?;
        Ok(Self::from_raw(&project_engine_path).with_config(resolved))
    }

    /// Create from explicit paths (for tests in this crate and downstream crates).
    pub fn from_raw(project_engine_path: &str) -> Self {
        Self {
            project_engine_path: project_engine_path.to_string(),
            telemetry_locked: false,
            proxy_address: ProxyAddress::NotUsed,
        }
    }

    fn with_config(mut self, resolved: &ResolvedClaudeConfig) -> Self {
        self.telemetry_locked = resolved.telemetry.any_locked;
        self.proxy_address = proxy_address(resolved);
        self
    }
}

/// Parses a short-form `host:/target[:mode]` volume string into (host, target, mode);
/// None when no `:/`-separated absolute target exists (anonymous/named volume).
pub(crate) fn parse_short_form_volume(vol: &str) -> Option<(&str, &str, Option<&str>)> {
    let mut search_from = 0;
    let sep = loop {
        let pos = vol[search_from..].find(":/")? + search_from;
        if pos == 1 && vol.as_bytes()[0].is_ascii_alphabetic() {
            search_from = pos + 1;
            continue;
        }
        break pos;
    };
    let host = &vol[..sep];
    let rest = &vol[sep + 1..];
    match rest.rfind(':') {
        Some(pos) if pos > 0 && !rest[pos + 1..].contains('/') => {
            Some((host, &rest[..pos], Some(&rest[pos + 1..])))
        }
        _ => Some((host, rest, None)),
    }
}

/// Extracts (host_path, mode) for `target` from a short-form volume string;
/// None when the entry does not parse or its target differs.
pub(crate) fn extract_volume_for_target(
    vol: &str,
    target: &str,
) -> Option<(String, Option<String>)> {
    let (host, parsed_target, mode) = parse_short_form_volume(vol)?;
    (parsed_target == target).then(|| (host.to_string(), mode.map(str::to_string)))
}

/// Normalizes a compose mount path (container target or host source):
/// collapses `//` and trailing `/`, drops `.` and resolves `..` segments.
fn normalize_mount_target(target: &str) -> String {
    let mut segs: Vec<&str> = Vec::new();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    format!("/{}", segs.join("/"))
}

/// Extracts a volume entry's host source from either compose form: short-form
/// `host:target[:mode]` (a Windows drive letter stays part of the host; an
/// entry without an absolute target yields everything before the first `:`) or
/// map/long-form `{type: bind, source, target}`. A map-form entry whose
/// `type` is present and not `bind` (e.g. a named volume) has no host
/// filesystem path, so it is skipped rather than compared.
fn mount_source(vol: &serde_yaml_ng::Value) -> Option<String> {
    if let Some(s) = vol.as_str() {
        let host = parse_short_form_volume(s)
            .map(|(host, _, _)| host)
            .unwrap_or_else(|| s.split(':').next().unwrap_or(""));
        return Some(host.to_string());
    }
    match vol.get("type").and_then(|t| t.as_str()) {
        None | Some("bind") => vol
            .get("source")
            .and_then(|s| s.as_str())
            .map(str::to_string),
        Some(_) => None,
    }
}

fn engine_form_source(source: &str) -> String {
    str_to_engine_path(source).unwrap_or_else(|_| source.to_string())
}

fn names_a_volume(source: &str) -> bool {
    let bytes = source.as_bytes();
    let windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    !source.is_empty() && !source.starts_with(['.', '/', '~', '\\']) && !windows_drive
}

/// True when a normalized mount target equals `area` or is nested below it
/// (e.g. `area = "/policy"` matches `/policy` and `/policy/x`).
fn is_mount_area_target(normalized: &str, area: &str) -> bool {
    normalized == area || normalized.starts_with(&format!("{area}/"))
}

/// True when a short-form volume entry's container target resolves into
/// `area`; with >3 `:` fields every field is checked (conservative).
fn short_form_targets_area(entry: &str, area: &str) -> bool {
    let fields: Vec<&str> = entry.split(':').collect();
    let candidates: &[&str] = match fields.len() {
        0 => &[],
        1 => &fields[..1],
        2 | 3 => &fields[1..2],
        _ => &fields[..],
    };
    candidates
        .iter()
        .any(|t| is_mount_area_target(&normalize_mount_target(t), area))
}

fn service_env_names(service: &serde_yaml_ng::Value) -> Vec<String> {
    match service.get("environment") {
        Some(serde_yaml_ng::Value::Sequence(seq)) => seq
            .iter()
            .filter_map(|v| v.as_str())
            .map(|entry| entry.split('=').next().unwrap_or("").to_string())
            .collect(),
        Some(serde_yaml_ng::Value::Mapping(map)) => map
            .keys()
            .filter_map(|key| key.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// Collects a service's env values for `key`, from sequence and map env forms.
fn service_env_values(service: &serde_yaml_ng::Value, key: &str) -> Vec<String> {
    let Some(env) = service.get("environment") else {
        return Vec::new();
    };
    if let Some(seq) = env.as_sequence() {
        return seq
            .iter()
            .filter_map(|v| v.as_str())
            .filter_map(|s| s.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
            .map(str::to_string)
            .collect();
    }
    if env.as_mapping().is_some() {
        return env
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| vec![s.to_string()])
            .unwrap_or_default();
    }
    Vec::new()
}

/// Validates a rendered compose file against Speedwave's security invariants.
pub struct SecurityCheck;

/// Compile-time enumeration of every security rule enforced by [`SecurityCheck`].
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    strum_macros::Display,
    strum_macros::EnumIter,
    strum_macros::EnumProperty,
)]
pub enum SecurityRule {
    /// Compose YAML is parseable.
    #[strum(to_string = "YAML_PARSE_ERROR")]
    #[strum(props(description = "Compose YAML is parseable"))]
    YamlParseError,

    /// All containers have `cap_drop: [ALL]`.
    #[strum(to_string = "CAP_DROP_ALL")]
    #[strum(props(description = "All containers have cap_drop: [ALL]"))]
    CapDropAll,
    /// All containers have `no-new-privileges`.
    #[strum(to_string = "NO_NEW_PRIVS")]
    #[strum(props(description = "All containers have no-new-privileges"))]
    NoNewPrivs,
    /// Core containers have a read-only filesystem.
    #[strum(to_string = "READ_ONLY_FS")]
    #[strum(props(description = "Core containers have read-only filesystem"))]
    ReadOnlyFs,
    /// Core containers mount `/tmp` as tmpfs with `noexec`.
    #[strum(to_string = "TMPFS_NOEXEC")]
    #[strum(props(description = "Core containers have /tmp as tmpfs with noexec"))]
    TmpfsNoexec,

    /// Claude container has no token/key/secret env vars.
    #[strum(to_string = "NO_TOKENS_CLAUDE")]
    #[strum(props(description = "Claude container has no token/key/secret env vars"))]
    NoTokensClaude,
    /// Hub has no token env vars (only `WORKER_*_URL`).
    #[strum(to_string = "NO_TOKENS_HUB")]
    #[strum(props(description = "Hub has no token env vars (only WORKER_*_URL)"))]
    NoTokensHub,

    /// All exposed ports bind to 127.0.0.1.
    #[strum(to_string = "PORTS_LOCALHOST")]
    #[strum(props(description = "All exposed ports bind to 127.0.0.1"))]
    PortsLocalhost,
    /// Claude container has no docker/nerdctl socket.
    #[strum(to_string = "NO_SOCKET_CLAUDE")]
    #[strum(props(description = "Claude container has no docker/nerdctl socket"))]
    NoSocketClaude,
    /// Claude container has no external LLM API keys.
    #[strum(to_string = "NO_EXTERNAL_LLM_KEYS_CLAUDE")]
    #[strum(props(description = "Claude container has no external LLM API keys"))]
    NoExternalLlmKeysClaude,
    /// Built-in workers do not expose ports.
    #[strum(to_string = "NO_PORTS_WORKERS")]
    #[strum(props(description = "Built-in workers do not expose ports"))]
    NoPortsWorkers,

    /// All containers use the correct platform user.
    #[strum(to_string = "CONTAINER_USER")]
    #[strum(props(description = "All containers use correct platform user"))]
    ContainerUser,

    /// Built-in services carry no worker bearer in env.
    #[strum(to_string = "NO_TOKENS_WORKERS")]
    #[strum(props(description = "Built-in services carry no MCP_<SVC>_AUTH_TOKEN env"))]
    NoTokensWorkers,

    /// Plugin containers are not privileged.
    #[strum(to_string = "PLUGIN_NO_PRIVILEGED")]
    #[strum(props(description = "Plugin containers are not privileged"))]
    PluginNoPrivileged,
    /// Plugin containers do not use host network.
    #[strum(to_string = "PLUGIN_NO_HOST_NETWORK")]
    #[strum(props(description = "Plugin containers do not use host network"))]
    PluginNoHostNetwork,
    /// All plugin services have signed manifests.
    #[strum(to_string = "PLUGIN_MANIFEST_MISSING")]
    #[strum(props(description = "All plugin services have signed manifests"))]
    PluginManifestMissing,
    /// Plugin volumes use short-form only.
    #[strum(to_string = "PLUGIN_VOLUME_LONG_FORM")]
    #[strum(props(description = "Plugin volumes use short-form only"))]
    PluginVolumeLongForm,
    /// Plugin token mount paths match expected.
    #[strum(to_string = "PLUGIN_TOKEN_PATH_MISMATCH")]
    #[strum(props(description = "Plugin token mount paths match expected"))]
    PluginTokenPathMismatch,
    /// Plugin token mount modes match the manifest.
    #[strum(to_string = "PLUGIN_TOKEN_MOUNT_MODE")]
    #[strum(props(description = "Plugin token mount modes match manifest"))]
    PluginTokenMountMode,
    /// Plugin workspace paths match expected.
    #[strum(to_string = "PLUGIN_WORKSPACE_PATH_MISMATCH")]
    #[strum(props(description = "Plugin workspace paths match expected"))]
    PluginWorkspacePathMismatch,
    /// Plugin workspace mount mode is `:rw`.
    #[strum(to_string = "PLUGIN_WORKSPACE_MOUNT_MODE")]
    #[strum(props(description = "Plugin workspace mount mode is :rw"))]
    PluginWorkspaceMountMode,
    /// Plugin containers have no extra volumes.
    #[strum(to_string = "PLUGIN_NO_EXTRA_VOLUMES")]
    #[strum(props(description = "Plugin containers have no extra volumes"))]
    PluginNoExtraVolumes,
    /// Plugin containers have a `/tokens` mount.
    #[strum(to_string = "PLUGIN_MISSING_TOKENS_MOUNT")]
    #[strum(props(description = "Plugin containers have /tokens mount"))]
    PluginMissingTokensMount,
    /// Plugin containers have a `/workspace` mount.
    #[strum(to_string = "PLUGIN_MISSING_WORKSPACE_MOUNT")]
    #[strum(props(description = "Plugin containers have /workspace mount"))]
    PluginMissingWorkspaceMount,

    /// SharePoint volumes use short-form only.
    #[strum(to_string = "SHAREPOINT_VOLUME_LONG_FORM")]
    #[strum(props(description = "SharePoint volumes use short-form only"))]
    SharepointVolumeLongForm,
    /// SharePoint token path matches expected.
    #[strum(to_string = "SHAREPOINT_TOKEN_PATH_MISMATCH")]
    #[strum(props(description = "SharePoint token path matches expected"))]
    SharepointTokenPathMismatch,
    /// SharePoint workspace path matches expected.
    #[strum(to_string = "SHAREPOINT_WORKSPACE_PATH_MISMATCH")]
    #[strum(props(description = "SharePoint workspace path matches expected"))]
    SharepointWorkspacePathMismatch,
    /// SharePoint workspace mount mode is `:rw`.
    #[strum(to_string = "SHAREPOINT_WORKSPACE_MOUNT_MODE")]
    #[strum(props(description = "SharePoint workspace mount mode is :rw"))]
    SharepointWorkspaceMountMode,
    /// SharePoint has no extra volumes.
    #[strum(to_string = "SHAREPOINT_NO_EXTRA_VOLUMES")]
    #[strum(props(description = "SharePoint has no extra volumes"))]
    SharepointNoExtraVolumes,
    /// SharePoint has a `/tokens` mount.
    #[strum(to_string = "SHAREPOINT_MISSING_TOKENS_MOUNT")]
    #[strum(props(description = "SharePoint has /tokens mount"))]
    SharepointMissingTokensMount,
    /// SharePoint has a `/workspace` mount.
    #[strum(to_string = "SHAREPOINT_MISSING_WORKSPACE_MOUNT")]
    #[strum(props(description = "SharePoint has /workspace mount"))]
    SharepointMissingWorkspaceMount,

    /// Slack volumes use short-form only.
    #[strum(to_string = "SLACK_VOLUME_LONG_FORM")]
    #[strum(props(description = "Slack volumes use short-form only"))]
    SlackVolumeLongForm,
    /// Slack token path matches expected.
    #[strum(to_string = "SLACK_TOKEN_PATH_MISMATCH")]
    #[strum(props(description = "Slack token path matches expected"))]
    SlackTokenPathMismatch,
    /// Slack workspace path matches expected.
    #[strum(to_string = "SLACK_WORKSPACE_PATH_MISMATCH")]
    #[strum(props(description = "Slack workspace path matches expected"))]
    SlackWorkspacePathMismatch,
    /// Slack workspace mount mode is `:rw`.
    #[strum(to_string = "SLACK_WORKSPACE_MOUNT_MODE")]
    #[strum(props(description = "Slack workspace mount mode is :rw"))]
    SlackWorkspaceMountMode,
    /// Slack has no extra volumes.
    #[strum(to_string = "SLACK_NO_EXTRA_VOLUMES")]
    #[strum(props(description = "Slack has no extra volumes"))]
    SlackNoExtraVolumes,
    /// Slack has a `/tokens` mount.
    #[strum(to_string = "SLACK_MISSING_TOKENS_MOUNT")]
    #[strum(props(description = "Slack has /tokens mount"))]
    SlackMissingTokensMount,
    /// Slack has a `/workspace` mount.
    #[strum(to_string = "SLACK_MISSING_WORKSPACE_MOUNT")]
    #[strum(props(description = "Slack has /workspace mount"))]
    SlackMissingWorkspaceMount,

    /// Atlassian volumes use short-form only.
    #[strum(to_string = "ATLASSIAN_VOLUME_LONG_FORM")]
    #[strum(props(description = "Atlassian volumes use short-form only"))]
    AtlassianVolumeLongForm,
    /// Atlassian token path matches expected.
    #[strum(to_string = "ATLASSIAN_TOKEN_PATH_MISMATCH")]
    #[strum(props(description = "Atlassian token path matches expected"))]
    AtlassianTokenPathMismatch,
    /// Atlassian workspace path matches expected.
    #[strum(to_string = "ATLASSIAN_WORKSPACE_PATH_MISMATCH")]
    #[strum(props(description = "Atlassian workspace path matches expected"))]
    AtlassianWorkspacePathMismatch,
    /// Atlassian workspace mount mode is `:rw`.
    #[strum(to_string = "ATLASSIAN_WORKSPACE_MOUNT_MODE")]
    #[strum(props(description = "Atlassian workspace mount mode is :rw"))]
    AtlassianWorkspaceMountMode,
    /// Atlassian has no extra volumes.
    #[strum(to_string = "ATLASSIAN_NO_EXTRA_VOLUMES")]
    #[strum(props(description = "Atlassian has no extra volumes"))]
    AtlassianNoExtraVolumes,
    /// Atlassian has a `/tokens` mount.
    #[strum(to_string = "ATLASSIAN_MISSING_TOKENS_MOUNT")]
    #[strum(props(description = "Atlassian has /tokens mount"))]
    AtlassianMissingTokensMount,
    /// Atlassian has a `/workspace` mount.
    #[strum(to_string = "ATLASSIAN_MISSING_WORKSPACE_MOUNT")]
    #[strum(props(description = "Atlassian has /workspace mount"))]
    AtlassianMissingWorkspaceMount,

    /// Redmine volumes use short-form only.
    #[strum(to_string = "REDMINE_VOLUME_LONG_FORM")]
    #[strum(props(description = "Redmine volumes use short-form only"))]
    RedmineVolumeLongForm,
    /// Redmine token path matches expected.
    #[strum(to_string = "REDMINE_TOKEN_PATH_MISMATCH")]
    #[strum(props(description = "Redmine token path matches expected"))]
    RedmineTokenPathMismatch,
    /// Redmine workspace path matches expected.
    #[strum(to_string = "REDMINE_WORKSPACE_PATH_MISMATCH")]
    #[strum(props(description = "Redmine workspace path matches expected"))]
    RedmineWorkspacePathMismatch,
    /// Redmine workspace mount mode is `:rw`.
    #[strum(to_string = "REDMINE_WORKSPACE_MOUNT_MODE")]
    #[strum(props(description = "Redmine workspace mount mode is :rw"))]
    RedmineWorkspaceMountMode,
    /// Redmine has no extra volumes.
    #[strum(to_string = "REDMINE_NO_EXTRA_VOLUMES")]
    #[strum(props(description = "Redmine has no extra volumes"))]
    RedmineNoExtraVolumes,
    /// Redmine has a `/tokens` mount.
    #[strum(to_string = "REDMINE_MISSING_TOKENS_MOUNT")]
    #[strum(props(description = "Redmine has /tokens mount"))]
    RedmineMissingTokensMount,
    /// Redmine has a `/workspace` mount.
    #[strum(to_string = "REDMINE_MISSING_WORKSPACE_MOUNT")]
    #[strum(props(description = "Redmine has /workspace mount"))]
    RedmineMissingWorkspaceMount,

    /// Speedwave proxy mounts exactly config:ro, tokens:ro, usage:rw and the optional
    /// git token mounts, with no host network (ADR-073).
    #[strum(to_string = "PROXY_VOLUMES")]
    #[strum(props(
        description = "Speedwave proxy mounts are config:ro, tokens:ro, usage:rw and the optional github/gitlab git token mounts only"
    ))]
    SpeedwaveProxyVolumes,

    /// The detector URL rendered for the proxy (`SPW_NER_URL`, the `ner.url` of its config), when
    /// present, is exactly `http://<gateway alias>:<port>` (ADR-096): request text goes only to
    /// the host-side detector, never elsewhere.
    #[strum(to_string = "PROXY_NER_URL")]
    #[strum(props(
        description = "the proxy detector URL targets the host gateway alias over http with no path"
    ))]
    SpeedwaveProxyNerUrl,

    /// Every mount sourced from the secrets tmpfs is one of the slots its container owns, `:ro`,
    /// inside the project's own tree (ADR-115): no container reads another one's secrets.
    #[strum(to_string = "SECRET_SLOT_MOUNT")]
    #[strum(props(
        description = "Secrets tmpfs mounts are read-only slots the container owns, from its own project"
    ))]
    SecretSlotMount,

    /// The native managed-settings.json mount on claude is :ro from the per-project managed dir
    /// at the exact `/etc/claude-code/` target, and claude gets the proxy address from it or
    /// from its environment.
    #[strum(to_string = "MANAGED_SETTINGS_MOUNT")]
    #[strum(props(
        description = "claude managed-settings.json mount is :ro from the managed dir at the exact path, and claude gets the proxy address from it or from its environment"
    ))]
    ManagedSettingsMount,

    /// The resolved PII policy mount on mcp-hub is present, `:ro`, sourced from
    /// the `mcp-hub/policy` tmpfs slot, and not shadowed or repointed.
    #[strum(to_string = "HUB_POLICY_MOUNT")]
    #[strum(props(
        description = "mcp-hub policy.json mount is present, :ro, and sourced from its policy slot"
    ))]
    HubPolicyMount,

    /// Mirrors `HubPolicyMount` for the proxy service: same target, mode, env pin,
    /// and hardening against nested/map-form/normalization dodges, sourced from
    /// the `proxy/policy` tmpfs slot.
    #[strum(to_string = "PROXY_POLICY_MOUNT")]
    #[strum(props(
        description = "proxy policy.json mount is present, :ro, and sourced from its policy slot"
    ))]
    ProxyPolicyMount,

    /// The PII audit directory mount on proxy/mcp-hub is present, `:rw`, sourced
    /// from `<data_dir>/audit/<project>/`, and not shadowed or repointed.
    #[strum(to_string = "AUDIT_MOUNT")]
    #[strum(props(
        description = "proxy/mcp-hub audit directory mount is present, :rw, and sourced from the audit dir"
    ))]
    AuditMount,

    /// claude must never receive the PII policy or audit directories as a
    /// mount source, at any target (unlike proxy/mcp-hub, which scan with them).
    #[strum(to_string = "NO_POLICY_OR_AUDIT_MOUNT_CLAUDE")]
    #[strum(props(description = "claude has no PII policy or audit directory mount"))]
    NoPolicyOrAuditMountClaude,

    /// No mount reaches the browser bridge locks or the browser data.
    #[strum(to_string = "NO_BROWSER_BRIDGE_MOUNT")]
    #[strum(props(
        description = "no service mounts the browser bridge locks or the browser data directory"
    ))]
    NoBrowserBridgeMount,

    /// Every claude volume is an allowlisted renderer target with the expected
    /// source and mode (/workspace = exactly the project dir; plugin claude-resources :ro).
    #[strum(to_string = "CLAUDE_WORKSPACE_MOUNT")]
    #[strum(props(
        description = "claude volumes match the renderer target allowlist (sources and modes; plugin claude-resources :ro)"
    ))]
    ClaudeWorkspaceMount,

    /// The project's egress-less networks are `external: true` under their own names (pre-created
    /// `--internal`; compose ignores `internal:`); only their worker and the hub join one.
    #[strum(to_string = "EGRESS_LESS_NETWORK_EXTERNAL")]
    #[strum(props(
        description = "The project's egress-less networks are external (pre-created --internal) and only their worker and the hub join them"
    ))]
    EgressLessNetworkExternal,

    #[strum(to_string = "FILE_SECURITY_VIOLATION")]
    #[strum(props(description = "Host file permissions and ownership are correct"))]
    /// Host file/dir has wrong mode bits or UID (Unix-only, skipped on Windows).
    FileSecurityViolation,
}

impl SecurityRule {
    /// Returns `true` for SharePoint-specific rules.
    pub fn is_sharepoint(self) -> bool {
        matches!(
            self,
            Self::SharepointVolumeLongForm
                | Self::SharepointTokenPathMismatch
                | Self::SharepointWorkspacePathMismatch
                | Self::SharepointWorkspaceMountMode
                | Self::SharepointNoExtraVolumes
                | Self::SharepointMissingTokensMount
                | Self::SharepointMissingWorkspaceMount
        )
    }

    /// Returns `true` for Slack-specific rules (ADR-071 — same volume
    /// profile as SharePoint: /tokens:ro + /workspace:rw).
    pub fn is_slack(self) -> bool {
        matches!(
            self,
            Self::SlackVolumeLongForm
                | Self::SlackTokenPathMismatch
                | Self::SlackWorkspacePathMismatch
                | Self::SlackWorkspaceMountMode
                | Self::SlackNoExtraVolumes
                | Self::SlackMissingTokensMount
                | Self::SlackMissingWorkspaceMount
        )
    }

    /// Returns `true` for Atlassian-specific rules.
    pub fn is_atlassian(self) -> bool {
        matches!(
            self,
            Self::AtlassianVolumeLongForm
                | Self::AtlassianTokenPathMismatch
                | Self::AtlassianWorkspacePathMismatch
                | Self::AtlassianWorkspaceMountMode
                | Self::AtlassianNoExtraVolumes
                | Self::AtlassianMissingTokensMount
                | Self::AtlassianMissingWorkspaceMount
        )
    }

    /// Returns `true` for Redmine-specific rules.
    pub fn is_redmine(self) -> bool {
        matches!(
            self,
            Self::RedmineVolumeLongForm
                | Self::RedmineTokenPathMismatch
                | Self::RedmineWorkspacePathMismatch
                | Self::RedmineWorkspaceMountMode
                | Self::RedmineNoExtraVolumes
                | Self::RedmineMissingTokensMount
                | Self::RedmineMissingWorkspaceMount
        )
    }

    /// Human-readable description for verbose check output.
    pub fn description(self) -> &'static str {
        self.get_str("description")
            .unwrap_or("(missing description — update SecurityRule props)")
    }
}

/// A single security-rule violation found in a rendered compose file.
#[derive(Debug)]
pub struct SecurityViolation {
    /// Container the violation was found in.
    pub container: String,
    /// Rule that was violated.
    pub rule: SecurityRule,
    /// Human-readable description of the violation.
    pub message: String,
    /// Actionable remediation steps.
    pub remediation: &'static str,
}

impl SecurityViolation {
    /// Builds a violation for `container` against `rule`.
    pub fn new(
        container: impl Into<String>,
        rule: SecurityRule,
        message: impl Into<String>,
        remediation: &'static str,
    ) -> Self {
        Self {
            container: container.into(),
            rule,
            message: message.into(),
            remediation,
        }
    }
}

impl std::fmt::Display for SecurityViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {} -- {}\n  Fix: {}",
            self.container, self.rule, self.message, self.remediation
        )
    }
}

impl SecurityCheck {
    /// Verifies all invariants on compose YAML + host fs (non-empty MUST block
    /// compose_up); `plugin_manifests` give signed token modes. Uses `data_dir()`.
    pub fn run(
        compose_yml: &str,
        project: &str,
        plugin_manifests: &[PluginManifest],
        expected_paths: &SecurityExpectedPaths,
    ) -> Vec<SecurityViolation> {
        Self::run_with_data_dir(
            compose_yml,
            project,
            plugin_manifests,
            expected_paths,
            crate::consts::data_dir(),
        )
    }

    /// Testable version that accepts an explicit data_dir for host filesystem checks.
    pub(crate) fn run_with_data_dir(
        compose_yml: &str,
        project: &str,
        plugin_manifests: &[PluginManifest],
        expected_paths: &SecurityExpectedPaths,
        data_dir: &std::path::Path,
    ) -> Vec<SecurityViolation> {
        let doc: serde_yaml_ng::Value = match serde_yaml_ng::from_str(compose_yml) {
            Ok(v) => v,
            Err(e) => {
                return vec![SecurityViolation {
                    container: "*".into(),
                    rule: SecurityRule::YamlParseError,
                    message: format!("Cannot parse compose YAML: {e}"),
                    remediation: "Run render_compose() again to regenerate the file.",
                }];
            }
        };

        [
            Self::check_cap_drop(&doc),
            Self::check_no_new_privileges(&doc),
            Self::check_read_only(&doc),
            Self::check_tmpfs_noexec(&doc),
            Self::check_no_tokens_in_claude(&doc),
            Self::check_no_tokens_in_hub(&doc),
            Self::check_no_bearer_env_on_builtin_services(&doc, plugin_manifests),
            Self::check_ports_localhost_only(&doc),
            Self::check_claude_no_socket(&doc),
            Self::check_no_external_llm_keys_claude(&doc),
            Self::check_no_ports_on_workers(&doc),
            Self::check_container_user(&doc),
            Self::check_plugin_no_privileged(&doc),
            Self::check_plugin_no_host_network(&doc),
            Self::check_plugin_volumes(&doc, expected_paths, project, plugin_manifests),
            Self::check_builtin_sharepoint_volumes(&doc, expected_paths, project),
            Self::check_builtin_slack_volumes(&doc, expected_paths, project),
            Self::check_builtin_atlassian_volumes(&doc, expected_paths, project),
            Self::check_builtin_redmine_volumes(&doc, expected_paths, project),
            Self::check_proxy_volumes(&doc, project),
            Self::check_proxy_ner_url(&doc),
            Self::check_secret_slot_mounts(&doc, project),
            Self::check_claude_managed_settings(&doc, data_dir, project, expected_paths),
            Self::check_claude_proxy_address(&doc, data_dir, project, expected_paths.proxy_address),
            Self::check_hub_policy_mount(&doc, project),
            Self::check_hub_secrets_mount(&doc, project),
            Self::check_proxy_policy_mount(&doc, project),
            Self::check_audit_mount(&doc, data_dir, project, "proxy"),
            Self::check_audit_mount(&doc, data_dir, project, "mcp-hub"),
            Self::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, project),
            Self::check_no_browser_bridge_mount(&doc, data_dir),
            Self::check_claude_workspace_mount(&doc, expected_paths, data_dir, project),
            Self::check_egress_less_networks(&doc, project),
            Self::check_file_security(data_dir),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// All containers must have cap_drop: [ALL]
    fn check_cap_drop(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        for (name, service) in services {
            let has_cap_drop_all = service
                .get("cap_drop")
                .and_then(|v| v.as_sequence())
                .map(|seq| {
                    seq.iter()
                        .any(|item| item.as_str().is_some_and(|s| s.eq_ignore_ascii_case("all")))
                })
                .unwrap_or(false);

            if !has_cap_drop_all {
                violations.push(SecurityViolation {
                    container: name.clone(),
                    rule: SecurityRule::CapDropAll,
                    message: "Missing cap_drop: [ALL]".into(),
                    remediation: "Add 'cap_drop: [ALL]' to the service definition.",
                });
            }
        }
        violations
    }

    /// All containers must have security_opt: [no-new-privileges:true]
    fn check_no_new_privileges(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        for (name, service) in services {
            let has_no_new_privs = service
                .get("security_opt")
                .and_then(|v| v.as_sequence())
                .map(|seq| {
                    seq.iter()
                        .any(|item| item.as_str().is_some_and(|s| s == "no-new-privileges:true"))
                })
                .unwrap_or(false);

            if !has_no_new_privs {
                violations.push(SecurityViolation {
                    container: name.clone(),
                    rule: SecurityRule::NoNewPrivs,
                    message: "Missing security_opt: [no-new-privileges:true]".into(),
                    remediation:
                        "Add 'security_opt: [no-new-privileges:true]' to the service definition.",
                });
            }
        }
        violations
    }

    /// claude and mcp-hub must have read_only: true
    fn check_read_only(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        let read_only_required = ["claude", "mcp-hub", "proxy"];
        for required in &read_only_required {
            if let Some((name, service)) = services.iter().find(|(n, _)| n == required) {
                let is_read_only = service
                    .get("read_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                if !is_read_only {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::ReadOnlyFs,
                        message: "Missing read_only: true".into(),
                        remediation: "Add 'read_only: true' to the service definition.",
                    });
                }
            }
        }
        violations
    }

    /// claude and mcp-hub must have /tmp as tmpfs with noexec,nosuid
    fn check_tmpfs_noexec(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        let tmpfs_required = ["claude", "mcp-hub", "proxy"];
        for required in &tmpfs_required {
            if let Some((name, service)) = services.iter().find(|(n, _)| n == required) {
                let has_tmpfs_noexec = service
                    .get("tmpfs")
                    .and_then(|v| v.as_sequence())
                    .map(|seq| {
                        seq.iter().any(|item| {
                            item.as_str().is_some_and(|s| {
                                s.starts_with("/tmp")
                                    && s.contains("noexec")
                                    && s.contains("nosuid")
                            })
                        })
                    })
                    .unwrap_or(false);

                if !has_tmpfs_noexec {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::TmpfsNoexec,
                        message: "Missing tmpfs /tmp with noexec,nosuid".into(),
                        remediation:
                            "Add 'tmpfs: [\"/tmp:noexec,nosuid\"]' to the service definition.",
                    });
                }
            }
        }
        violations
    }

    /// claude container must not have any TOKEN, KEY, or SECRET env vars
    fn check_no_tokens_in_claude(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        if let Some((_name, service)) = services.iter().find(|(n, _)| n == "claude") {
            let forbidden_patterns = ["TOKEN", "KEY", "SECRET"];
            let forbidden_names = [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_CUSTOM_HEADERS",
                "SPEEDWAVE_CALLER_TOKEN",
            ];
            let allowed = [
                "CLAUDE_CODE_OAUTH_TOKEN",
                "DISABLE_AUTOUPDATER",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
            ];

            for var_name in service_env_names(service) {
                let upper = var_name.to_uppercase();
                let matches_pattern = forbidden_patterns
                    .iter()
                    .any(|pattern| upper.contains(pattern))
                    && !allowed.iter().any(|a| upper == *a);
                let delivered_by_slot = forbidden_names.contains(&upper.as_str());
                if matches_pattern || delivered_by_slot {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::NoTokensClaude,
                        message: format!("env contains forbidden variable: {}", var_name),
                        remediation: if delivered_by_slot {
                            "This variable comes from 'claude.env' in the user config; remove it there. Speedwave delivers it through the secrets slot."
                        } else {
                            "Claude container must have zero service tokens. Remove from compose."
                        },
                    });
                }
            }
        }
        violations
    }

    fn check_no_bearer_env_on_builtin_services(
        doc: &serde_yaml_ng::Value,
        plugin_manifests: &[PluginManifest],
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        for (name, service) in services {
            let is_installed_plugin = plugin_manifests.iter().any(|manifest| {
                manifest
                    .service_id
                    .as_deref()
                    .is_some_and(|sid| plugin::derive_compose_name(sid) == name)
            });
            if is_installed_plugin {
                continue;
            }
            for var_name in service_env_names(service) {
                let upper = var_name.to_uppercase();
                if upper.starts_with("MCP_") && upper.ends_with("_AUTH_TOKEN") {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::NoTokensWorkers,
                        message: format!("env contains a worker bearer: {var_name}"),
                        remediation:
                            "Built-in services read the bearer from '<ENV>_FILE' pointing into the auth slot, never from env.",
                    });
                }
            }
        }
        violations
    }

    /// mcp-hub must not have TOKEN/KEY/SECRET env vars (tokens come via
    /// /secrets/* mounts); only WORKER_*_URL and PORT are allowed.
    pub(crate) fn check_no_tokens_in_hub(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        if let Some((_name, service)) = services.iter().find(|(n, _)| n == "mcp-hub") {
            if let Some(env_seq) = service.get("environment").and_then(|v| v.as_sequence()) {
                let forbidden_patterns = ["TOKEN", "KEY", "SECRET"];
                let allowed_prefixes = ["WORKER_", "PORT"];

                for item in env_seq {
                    if let Some(env_str) = item.as_str() {
                        let var_name = env_str.split('=').next().unwrap_or("");
                        let upper = var_name.to_uppercase();

                        if forbidden_patterns
                            .iter()
                            .any(|pattern| upper.contains(pattern))
                            && !allowed_prefixes
                                .iter()
                                .any(|prefix| upper.starts_with(prefix))
                        {
                            violations.push(SecurityViolation {
                                container: "mcp-hub".into(),
                                rule: SecurityRule::NoTokensHub,
                                message: format!(
                                    "env contains forbidden variable: {}",
                                    var_name
                                ),
                                remediation:
                                    "Hub must have zero tokens in env vars. Use /secrets/ file mounts instead.",
                            });
                        }
                    }
                }
            }
        }
        violations
    }

    /// All ports must bind to 127.0.0.1, not 0.0.0.0
    fn check_ports_localhost_only(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        for (name, service) in services {
            if let Some(ports_seq) = service.get("ports").and_then(|v| v.as_sequence()) {
                for port in ports_seq {
                    if let Some(port_str) = port.as_str() {
                        if !port_str.starts_with("127.0.0.1:") {
                            violations.push(SecurityViolation {
                                container: name.clone(),
                                rule: SecurityRule::PortsLocalhost,
                                message: format!(
                                    "Port bound to non-localhost address: {}",
                                    port_str
                                ),
                                remediation:
                                    "All ports must bind to 127.0.0.1 only. Change to 127.0.0.1:host:container.",
                            });
                        }
                    } else if port.as_mapping().is_some() {
                        let host_ip = port.get("host_ip").and_then(|v| v.as_str()).unwrap_or("");
                        if port.get("published").is_some() && host_ip != "127.0.0.1" {
                            violations.push(SecurityViolation {
                                container: name.clone(),
                                rule: SecurityRule::PortsLocalhost,
                                message: "Port mapping missing host_ip: 127.0.0.1 (long-form)".to_string(),
                                remediation:
                                    "All ports must bind to 127.0.0.1 only. Add host_ip: 127.0.0.1 to the port mapping.",
                            });
                        }
                    } else if port.as_i64().is_some() || port.as_f64().is_some() {
                        violations.push(SecurityViolation {
                            container: name.clone(),
                            rule: SecurityRule::PortsLocalhost,
                            message: "Port specified as bare integer (binds to 0.0.0.0)".into(),
                            remediation:
                                "All ports must bind to 127.0.0.1 only. Change to \"127.0.0.1:host:container\".",
                        });
                    }
                }
            }
        }
        violations
    }

    /// claude container must not mount docker.sock or nerdctl.sock
    fn check_claude_no_socket(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        if let Some((_name, service)) = services.iter().find(|(n, _)| n == "claude") {
            if let Some(vols_seq) = service.get("volumes").and_then(|v| v.as_sequence()) {
                let forbidden_sockets = ["docker.sock", "nerdctl.sock", "podman.sock"];
                for vol in vols_seq {
                    if let Some(vol_str) = vol.as_str() {
                        for socket in &forbidden_sockets {
                            if vol_str.contains(socket) {
                                violations.push(SecurityViolation {
                                    container: "claude".into(),
                                    rule: SecurityRule::NoSocketClaude,
                                    message: format!(
                                        "Volume mounts container socket: {}",
                                        vol_str
                                    ),
                                    remediation:
                                        "Claude container must not have access to any container runtime socket.",
                                });
                            }
                        }
                    }
                }
            }
        }
        violations
    }

    /// claude container must not have external LLM API keys (OPENAI_*, GEMINI_*,
    /// OPENROUTER_*, …); only the dummy ANTHROPIC_AUTH_TOKEN is permitted.
    fn check_no_external_llm_keys_claude(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        if let Some((_name, service)) = services.iter().find(|(n, _)| n == "claude") {
            if let Some(env_seq) = service.get("environment").and_then(|v| v.as_sequence()) {
                let forbidden_prefixes = [
                    "OPENAI_",
                    "AZURE_OPENAI_",
                    "GEMINI_",
                    "DEEPSEEK_",
                    "OPENROUTER_",
                    "COHERE_",
                    "MISTRAL_",
                    "TOGETHER_",
                    "GROQ_",
                ];

                for item in env_seq {
                    if let Some(env_str) = item.as_str() {
                        let var_name = env_str.split('=').next().unwrap_or("");
                        let upper = var_name.to_uppercase();

                        if forbidden_prefixes
                            .iter()
                            .any(|prefix| upper.starts_with(prefix))
                        {
                            violations.push(SecurityViolation {
                                container: "claude".into(),
                                rule: SecurityRule::NoExternalLlmKeysClaude,
                                message: format!(
                                    "env contains external LLM key: {}",
                                    var_name
                                ),
                                remediation:
                                    "External LLM API keys must not be injected into the claude container. Use a local model provider instead.",
                            });
                        }
                    }
                }
            }
        }
        violations
    }

    /// MCP workers and hub must NOT expose host ports (only addons may); all
    /// inter-container communication uses Docker DNS.
    fn check_no_ports_on_workers(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        for (name, service) in services {
            if !consts::BUILT_IN_SERVICES.contains(&name.as_str()) {
                continue;
            }
            if service
                .get("ports")
                .and_then(|v| v.as_sequence())
                .is_some_and(|s| !s.is_empty())
            {
                violations.push(SecurityViolation {
                    container: name.clone(),
                    rule: SecurityRule::NoPortsWorkers,
                    message: format!(
                        "{} must not expose ports to host — use Docker DNS for inter-container communication",
                        name
                    ),
                    remediation:
                        "Remove the 'ports:' section. Hub and workers communicate over the internal Docker network.",
                });
            }
        }
        violations
    }

    fn check_egress_less_networks(
        doc: &serde_yaml_ng::Value,
        project: &str,
    ) -> Vec<SecurityViolation> {
        const REMEDIATION: &str = "Run render_compose() again: egress-less networks are declared \
             `external: true` and pre-created by the runtime with `nerdctl network create --internal`.";
        let owners = super::networks::egress_less_network_owners(project);
        let is_own = |net: &str| owners.iter().any(|(name, _)| name == net);
        let mut violations = Vec::new();
        let declared = doc.get("networks").and_then(|n| n.as_mapping());
        let mut egress_less_keys: Vec<String> = Vec::new();

        for (key, decl) in declared.into_iter().flatten() {
            let Some(key) = key.as_str() else {
                continue;
            };
            let name = decl.get("name").and_then(|n| n.as_str());
            let egress_less = [Some(key), name]
                .into_iter()
                .flatten()
                .any(|net| is_own(net) || super::networks::is_egress_less_network(net));
            if !egress_less {
                continue;
            }
            egress_less_keys.push(key.to_string());
            if !is_own(key) {
                violations.push(SecurityViolation::new(
                    key,
                    SecurityRule::EgressLessNetworkExternal,
                    format!(
                        "network '{key}' refers to an egress-less network that is not one of \
                         project {project}'s: expected one of {:?}",
                        owners.iter().map(|(name, _)| name).collect::<Vec<_>>()
                    ),
                    REMEDIATION,
                ));
                continue;
            }
            if !super::networks::declares_external(decl) {
                violations.push(SecurityViolation::new(
                    key,
                    SecurityRule::EgressLessNetworkExternal,
                    format!(
                        "egress-less network '{key}' is not declared `external: true`; nerdctl \
                         compose ignores `internal:` and would create it with a gateway"
                    ),
                    REMEDIATION,
                ));
            }
            if let Some(name) = decl.get("name").filter(|n| n.as_str() != Some(key)) {
                violations.push(SecurityViolation::new(
                    key,
                    SecurityRule::EgressLessNetworkExternal,
                    format!("egress-less network '{key}' points at another network: {name:?}"),
                    REMEDIATION,
                ));
            }
        }

        let services = get_services(doc).unwrap_or_default();
        for (service_name, service) in &services {
            for net in service_network_refs(service) {
                let egress_less = egress_less_keys.contains(&net)
                    || is_own(&net)
                    || super::networks::is_egress_less_network(&net);
                let owner = owners
                    .iter()
                    .find(|(name, _)| *name == net)
                    .map(|(_, o)| *o);
                let may_join = owner == Some(service_name.as_str())
                    || (service_name == "mcp-hub" && is_own(&net));
                if egress_less && !may_join {
                    violations.push(SecurityViolation::new(
                        service_name,
                        SecurityRule::EgressLessNetworkExternal,
                        format!(
                            "{service_name} is attached to the egress-less network '{net}', \
                             which only its own worker and mcp-hub may join"
                        ),
                        REMEDIATION,
                    ));
                }
            }
        }

        for (network, worker) in &owners {
            let Some((_, service)) = services.iter().find(|(n, _)| n == worker) else {
                continue;
            };
            let attached = service_network_refs(service);
            let declared_external = declared
                .and_then(|m| m.get(network.as_str()))
                .is_some_and(super::networks::declares_external);
            let escapes = attached.iter().any(|net| net != network);
            if attached.is_empty() || escapes || !declared_external {
                violations.push(SecurityViolation::new(
                    *worker,
                    SecurityRule::EgressLessNetworkExternal,
                    format!(
                        "{worker} must be attached only to its external egress-less network \
                         '{network}'; attached: {attached:?}"
                    ),
                    REMEDIATION,
                ));
            }
        }
        violations
    }

    /// Plugin services (identified by label) must not have privileged: true
    fn check_plugin_no_privileged(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };
        for (name, service) in services {
            if !is_plugin_service(service) {
                continue;
            }
            if service
                .get("privileged")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                violations.push(SecurityViolation {
                    container: name,
                    rule: SecurityRule::PluginNoPrivileged,
                    message: "Plugin service must not have privileged: true".into(),
                    remediation: "Remove 'privileged: true' from the plugin service.",
                });
            }
        }
        violations
    }

    /// Plugin services must not have network_mode: host
    fn check_plugin_no_host_network(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };
        for (name, service) in services {
            if !is_plugin_service(service) {
                continue;
            }
            if let Some(mode) = service.get("network_mode").and_then(|v| v.as_str()) {
                if mode == "host" {
                    violations.push(SecurityViolation {
                        container: name,
                        rule: SecurityRule::PluginNoHostNetwork,
                        message: "Plugin service must not use network_mode: host".into(),
                        remediation: "Remove 'network_mode: host' from the plugin service.",
                    });
                }
            }
        }
        violations
    }

    /// Validates plugin volumes: /tokens path+mode per manifest, /workspace :rw,
    /// both required, no other/long-form mounts allowed.
    fn check_plugin_volumes(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        project: &str,
        manifests: &[PluginManifest],
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };
        for (name, service) in services {
            if !is_plugin_service(service) {
                continue;
            }
            let sid = name.strip_prefix("mcp-").unwrap_or(&name);
            let manifest = manifests
                .iter()
                .find(|m| m.service_id.as_deref() == Some(sid));
            let manifest = match manifest {
                Some(m) => m,
                None => {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::PluginManifestMissing,
                        message: format!(
                            "Plugin service '{}' has no matching manifest — cannot validate mounts",
                            name
                        ),
                        remediation: "Ensure plugin manifests are loaded before security check.",
                    });
                    continue;
                }
            };

            let expected_token_mode = match manifest.token_mount {
                plugin::TokenMount::ReadOnly => "ro",
                plugin::TokenMount::ReadWrite { .. } => "rw",
            };
            let extra_allowed: Vec<String> = if manifest.oauth.is_some() {
                vec![format!("/secrets/oauth-auth-token-{sid}")]
            } else {
                Vec::new()
            };
            let expected_tokens_path = match expected_tokens_source(&name, project) {
                Ok(path) => path,
                Err(e) => {
                    violations.push(unresolvable_slot(&name, &e));
                    continue;
                }
            };
            let params = VolumeCheckParams {
                container_name: &name,
                expected_tokens_path,
                expected_auth_path: None,
                expected_workspace_path: expected_paths.project_engine_path(),
                expected_token_mode,
                expected_workspace_mode: "rw",
                extra_allowed_ro_targets: &extra_allowed,
                rules: VolumeCheckRules::PLUGIN,
            };
            let (base_violations, _) = validate_service_volume_mounts(service, &params);
            violations.extend(base_violations);
        }
        violations
    }

    fn check_proxy_volumes(doc: &serde_yaml_ng::Value, project: &str) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };
        let (name, service) = match services.iter().find(|(n, _)| n == PROXY_SERVICE) {
            Some(pair) => pair,
            None => return violations,
        };

        if service.get("network_mode").is_some() {
            violations.push(SecurityViolation {
                container: name.clone(),
                rule: SecurityRule::SpeedwaveProxyVolumes,
                message: "proxy must not set network_mode".into(),
                remediation: "Remove 'network_mode' — proxy joins only the per-project network.",
            });
        }

        let volumes: Vec<String> = service
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        let expected_config = proxy_config_mount().map(|m| m.source(project));
        let expected_tokens = proxy_tokens_mount().map(|m| m.source(project));
        let mut matched = 0usize;
        for vol in &volumes {
            if let Some((host, mode)) = extract_volume_for_target(vol, "/config") {
                if mode.as_deref() != Some("ro") {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SpeedwaveProxyVolumes,
                        message: format!("proxy /config mount must be ro: {vol}"),
                        remediation: "Mount the proxy config slot ':ro'.",
                    });
                }
                if expected_config.as_ref().ok() != Some(&host) {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SpeedwaveProxyVolumes,
                        message: format!(
                            "proxy /config host path must be the proxy config slot, got: {vol}"
                        ),
                        remediation: "Mount '<secrets root>/<project>/proxy/config' at /config.",
                    });
                }
                matched += 1;
            } else if let Some((host, mode)) = extract_volume_for_target(vol, "/tokens") {
                if mode.as_deref() != Some("ro") {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SpeedwaveProxyVolumes,
                        message: format!("proxy /tokens mount must be ro: {vol}"),
                        remediation: "Mount the llm token slot ':ro'.",
                    });
                }
                if expected_tokens.as_ref().ok() != Some(&host) {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SpeedwaveProxyVolumes,
                        message: format!(
                            "proxy /tokens host path must be the proxy llm token slot, got: {vol}"
                        ),
                        remediation: "Mount '<secrets root>/<project>/proxy/tokens' at /tokens.",
                    });
                }
                matched += 1;
            } else if let Some((_, mode)) = extract_volume_for_target(vol, "/usage") {
                if mode.as_deref() != Some("rw") {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SpeedwaveProxyVolumes,
                        message: format!("proxy /usage mount must be rw: {vol}"),
                        remediation: "Mount the usage sink ':rw'.",
                    });
                }
                matched += 1;
            } else if let Some((kind, host, mode)) = GitForgeService::ALL.iter().find_map(|kind| {
                extract_volume_for_target(vol, &kind.token_mount_target())
                    .map(|(host, mode)| (*kind, host, mode))
            }) {
                let expected_git_tokens = proxy_git_mount(kind).map(|m| m.source(project));
                if mode.as_deref() != Some("ro") || expected_git_tokens.as_ref().ok() != Some(&host)
                {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SpeedwaveProxyVolumes,
                        message: format!(
                            "proxy {} mount must be its own git token slot mounted ro, got: {vol}",
                            kind.token_mount_target()
                        ),
                        remediation:
                            "Mount '<secrets root>/<project>/proxy/git-<github|gitlab>' read-only at /git-tokens/<github|gitlab>.",
                    });
                }
            } else if extract_volume_for_target(vol, "/policy").is_some()
                || extract_volume_for_target(vol, "/audit").is_some()
            {
            } else {
                violations.push(SecurityViolation {
                    container: name.clone(),
                    rule: SecurityRule::SpeedwaveProxyVolumes,
                    message: format!("proxy has an unexpected volume: {vol}"),
                    remediation:
                        "proxy mounts exactly /config:ro, /tokens:ro, /usage:rw, /policy:ro, /audit:rw and the optional /git-tokens/github:ro and /git-tokens/gitlab:ro.",
                });
            }
        }
        if matched != 3 {
            violations.push(SecurityViolation {
                container: name.clone(),
                rule: SecurityRule::SpeedwaveProxyVolumes,
                message: format!(
                    "proxy must mount exactly /config, /tokens and /usage (found {matched})"
                ),
                remediation: "Restore the three canonical mounts in compose.template.yml.",
            });
        }
        violations
    }

    fn check_claude_managed_settings(
        doc: &serde_yaml_ng::Value,
        data_dir: &std::path::Path,
        project: &str,
        expected_paths: &SecurityExpectedPaths,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        let Some((_n, claude)) = services.iter().find(|(n, _)| n == "claude") else {
            return violations;
        };
        let vols = claude
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        let target = managed_settings_target();
        let expected_source = match to_engine_path(&crate::claude_managed::managed_settings_path(
            data_dir,
            project,
            expected_paths.proxy_address,
        )) {
            Ok(p) => p,
            Err(e) => {
                violations.push(SecurityViolation {
                    container: "claude".into(),
                    rule: SecurityRule::ManagedSettingsMount,
                    message: format!("cannot resolve expected managed-settings source: {e}"),
                    remediation:
                        "Ensure the data directory path is resolvable by the container engine.",
                });
                return violations;
            }
        };
        let mut found = false;
        for vol in &vols {
            let Some(s) = vol.as_str() else { continue };
            if let Some((host, mode)) = extract_volume_for_target(s, &target) {
                found = true;
                if mode.as_deref() != Some("ro") {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ManagedSettingsMount,
                        message: "managed-settings.json mount must be :ro".into(),
                        remediation: "The MDM managed-settings mount must be read-only.",
                    });
                }
                if host != expected_source {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ManagedSettingsMount,
                        message: format!(
                            "managed-settings source '{host}' != expected '{expected_source}'"
                        ),
                        remediation:
                            "managed-settings must come from <data_dir>/claude-managed/<project>/.",
                    });
                }
            }
        }
        if !found && expected_paths.telemetry_locked {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ManagedSettingsMount,
                message:
                    "MDM policy locks telemetry but the managed-settings.json mount is missing"
                        .into(),
                remediation: "Re-render compose so the managed-settings.json mount is applied.",
            });
        }
        violations
    }

    fn check_claude_proxy_address(
        doc: &serde_yaml_ng::Value,
        data_dir: &std::path::Path,
        project: &str,
        expected: ProxyAddress,
    ) -> Vec<SecurityViolation> {
        let claude_without_address = get_services(doc)
            .unwrap_or_default()
            .into_iter()
            .find(|(name, _)| name == "claude")
            .map(|(_, claude)| claude)
            .filter(|claude| {
                !service_env_names(claude)
                    .iter()
                    .any(|name| name == consts::ANTHROPIC_BASE_URL_ENV)
            });
        let Some(claude) = claude_without_address else {
            return Vec::new();
        };
        let message = match expected {
            ProxyAddress::ManagedSettings
                if mounts_managed_settings(claude)
                    && file_sets_proxy_address(data_dir, project) =>
            {
                None
            }
            ProxyAddress::ManagedSettings => Some(
                "claude has no ANTHROPIC_BASE_URL and managed-settings.json does not set the \
                 proxy address",
            ),
            ProxyAddress::Environment => Some(
                "claude has no ANTHROPIC_BASE_URL and this project must not take organization \
                 settings",
            ),
            ProxyAddress::NotUsed => None,
        };
        message
            .map(|message| {
                SecurityViolation::new(
                    "claude",
                    SecurityRule::ManagedSettingsMount,
                    message,
                    "Re-render compose so claude gets the proxy address.",
                )
            })
            .into_iter()
            .collect()
    }

    /// Presence-mandatory mount profile shared by Hub/ProxyPolicyMount and AuditMount: exactly
    /// `<expected_source>:<area>:<mode>` on `service`, no nested/map-form/wrong-mode variant either.
    fn check_mount_area_profile(
        doc: &serde_yaml_ng::Value,
        service: &str,
        area: &str,
        mode: &str,
        rule: SecurityRule,
        expected_source: anyhow::Result<String>,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        let Some((_n, svc)) = services.iter().find(|(n, _)| n == service) else {
            return violations;
        };
        let expected_source = match expected_source {
            Ok(p) => p,
            Err(e) => {
                violations.push(SecurityViolation {
                    container: service.into(),
                    rule,
                    message: format!("cannot resolve the expected {area} mount source: {e}"),
                    remediation: "Fix the data directory path and re-render the compose file.",
                });
                return violations;
            }
        };
        let canonical = format!("{expected_source}:{area}:{mode}");
        let vols = svc.get("volumes").and_then(|v| v.as_sequence());
        let mut found = false;
        for vol in vols.into_iter().flatten() {
            match vol.as_str() {
                Some(s) if s == canonical => found = true,
                Some(s) if short_form_targets_area(s, area) => {
                    violations.push(SecurityViolation {
                        container: service.into(),
                        rule,
                        message: format!("non-canonical volume targets the {area} area: {s}"),
                        remediation: "Only the canonical mount may target this area.",
                    });
                }
                Some(_) => {}
                None => {
                    let target = vol.get("target").and_then(|t| t.as_str()).unwrap_or("");
                    if is_mount_area_target(&normalize_mount_target(target), area) {
                        violations.push(SecurityViolation {
                            container: service.into(),
                            rule,
                            message: format!("map-form volume targets the {area} area: {target}"),
                            remediation: "Use only the canonical short-form mount.",
                        });
                    }
                }
            }
        }
        if !found {
            violations.push(SecurityViolation {
                container: service.into(),
                rule,
                message: format!("{service} is missing the canonical {area} mount"),
                remediation: "Render compose again; the mount is unconditional.",
            });
        }
        violations
    }

    /// Pins `POLICY_FILE=/policy/policy.json` on `service` — env repoint or
    /// absence is a `rule` violation (shared by hub and proxy).
    fn check_policy_file_env_pin(
        doc: &serde_yaml_ng::Value,
        service: &str,
        rule: SecurityRule,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        let Some((_n, svc)) = services.iter().find(|(n, _)| n == service) else {
            return violations;
        };
        let policy_files = service_env_values(svc, "POLICY_FILE");
        if policy_files.is_empty() {
            violations.push(SecurityViolation {
                container: service.into(),
                rule,
                message: format!("{service} env is missing POLICY_FILE"),
                remediation: "Set POLICY_FILE=/policy/policy.json.",
            });
        }
        for value in policy_files {
            if value != "/policy/policy.json" {
                violations.push(SecurityViolation {
                    container: service.into(),
                    rule,
                    message: format!("POLICY_FILE repointed to '{value}'"),
                    remediation: "POLICY_FILE must be exactly /policy/policy.json.",
                });
            }
        }
        violations
    }

    fn check_hub_policy_mount(doc: &serde_yaml_ng::Value, project: &str) -> Vec<SecurityViolation> {
        let mut violations = Self::check_mount_area_profile(
            doc,
            HUB_SERVICE,
            "/policy",
            "ro",
            SecurityRule::HubPolicyMount,
            hub_policy_mount().map(|m| m.source(project)),
        );
        violations.extend(Self::check_policy_file_env_pin(
            doc,
            HUB_SERVICE,
            SecurityRule::HubPolicyMount,
        ));
        violations
    }

    fn check_hub_secrets_mount(
        doc: &serde_yaml_ng::Value,
        project: &str,
    ) -> Vec<SecurityViolation> {
        Self::check_mount_area_profile(
            doc,
            HUB_SERVICE,
            "/secrets",
            "ro",
            SecurityRule::SecretSlotMount,
            hub_secrets_mount().map(|m| m.source(project)),
        )
    }

    fn check_proxy_ner_url(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let Some(services) = get_services(doc) else {
            return Vec::new();
        };
        let Some((_, proxy)) = services.iter().find(|(n, _)| n == PROXY_SERVICE) else {
            return Vec::new();
        };
        service_env_values(proxy, super::pii_ner::NER_URL_ENV)
            .iter()
            .filter_map(|url| super::pii_ner::validate_ner_url(url).err())
            .map(|reason| SecurityViolation {
                container: PROXY_SERVICE.into(),
                rule: SecurityRule::SpeedwaveProxyNerUrl,
                message: format!("the proxy detector URL is not the host detector endpoint: {reason}"),
                remediation: "Re-render the compose so the proxy config is regenerated from the live pii-ner lock; never hand-edit the compose.",
            })
            .collect()
    }

    fn check_proxy_policy_mount(
        doc: &serde_yaml_ng::Value,
        project: &str,
    ) -> Vec<SecurityViolation> {
        let mut violations = Self::check_mount_area_profile(
            doc,
            PROXY_SERVICE,
            "/policy",
            "ro",
            SecurityRule::ProxyPolicyMount,
            proxy_policy_mount().map(|m| m.source(project)),
        );
        violations.extend(Self::check_policy_file_env_pin(
            doc,
            PROXY_SERVICE,
            SecurityRule::ProxyPolicyMount,
        ));
        violations
    }

    fn check_secret_slot_mounts(
        doc: &serde_yaml_ng::Value,
        project: &str,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        for (name, service) in services {
            let allowed: Vec<(String, String)> =
                match expected_slot_mounts(&name, is_plugin_service(service)) {
                    Ok(mounts) => mounts
                        .into_iter()
                        .map(|mount| (mount.source(project), mount.target))
                        .collect(),
                    Err(e) => {
                        violations.push(unresolvable_slot(&name, &e));
                        continue;
                    }
                };
            let Some(vols) = service.get("volumes").and_then(|v| v.as_sequence()) else {
                continue;
            };
            for vol in vols {
                let Some(source) = mount_source(vol) else {
                    continue;
                };
                if !is_under_secrets_root(&normalize_mount_target(&source)) {
                    continue;
                }
                let canonical = vol.as_str().and_then(parse_short_form_volume).is_some_and(
                    |(host, target, mode)| {
                        mode == Some("ro")
                            && allowed.iter().any(|(slot, slot_target)| {
                                host == slot.as_str() && target == slot_target.as_str()
                            })
                    },
                );
                if !canonical {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::SecretSlotMount,
                        message: format!(
                            "mount from the secrets tmpfs is not a read-only slot this container owns: {source}"
                        ),
                        remediation:
                            "A container mounts only its own '<secrets root>/<project>/<service>/<purpose>' slots, read-only, in short form.",
                    });
                }
            }
        }
        violations
    }

    /// The PII audit directory mount on `service` (proxy or mcp-hub) is
    /// presence-mandatory: exactly `<data_dir>/audit/<project>/:/audit:rw`.
    fn check_audit_mount(
        doc: &serde_yaml_ng::Value,
        data_dir: &std::path::Path,
        project: &str,
        service: &str,
    ) -> Vec<SecurityViolation> {
        let expected_source = to_engine_path(&crate::audit::audit_dir_in(data_dir, project));
        Self::check_mount_area_profile(
            doc,
            service,
            "/audit",
            "rw",
            SecurityRule::AuditMount,
            expected_source,
        )
    }

    fn check_no_policy_or_audit_mount_on_claude(
        doc: &serde_yaml_ng::Value,
        data_dir: &std::path::Path,
        project: &str,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        let Some((_n, claude)) = services.iter().find(|(n, _)| n == "claude") else {
            return violations;
        };
        let Some(vols) = claude.get("volumes").and_then(|v| v.as_sequence()) else {
            return violations;
        };
        let forbidden: [(&str, anyhow::Result<String>); 4] = [
            (
                "policy",
                to_engine_path(&crate::pii_policy::policy_config_dir_in(data_dir, project)),
            ),
            (
                "policies parent (exposes every project's policy)",
                to_engine_path(&data_dir.join("policies")),
            ),
            (
                "audit",
                to_engine_path(&crate::audit::audit_dir_in(data_dir, project)),
            ),
            (
                "audit parent (exposes every project's data)",
                to_engine_path(&data_dir.join("audit")),
            ),
        ];
        for vol in vols {
            let Some(host) = mount_source(vol) else {
                continue;
            };
            let normalized_host = normalize_mount_target(&host);
            for (label, expected) in &forbidden {
                let Ok(expected) = expected else { continue };
                let normalized_expected = normalize_mount_target(expected);
                if is_mount_area_target(&normalized_host, &normalized_expected) {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::NoPolicyOrAuditMountClaude,
                        message: format!("claude mounts the {label} directory: {host}"),
                        remediation:
                            "Claude must never receive the PII policy or audit directories.",
                    });
                }
            }
        }
        violations
    }

    fn check_no_browser_bridge_mount(
        doc: &serde_yaml_ng::Value,
        data_dir: &std::path::Path,
    ) -> Vec<SecurityViolation> {
        let data_root = to_engine_path(data_dir)
            .ok()
            .filter(|root| root.starts_with('/'));
        Self::browser_mount_violations(doc, data_root.as_deref())
    }

    fn browser_mount_violations(
        doc: &serde_yaml_ng::Value,
        engine_data_root: Option<&str>,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        let data_root = engine_data_root.map(|root| normalize_mount_target(root).to_lowercase());
        let areas: Vec<String> = data_root
            .iter()
            .flat_map(|root| {
                [
                    speedwave_browser_protocol::BRIDGE_LOCK_SUBDIR,
                    speedwave_browser_protocol::BROWSER_SUBDIR,
                ]
                .map(|sub| vm_path_join(root, &sub.to_lowercase()))
            })
            .collect();
        for (name, service) in services {
            let Some(vols) = service.get("volumes").and_then(|v| v.as_sequence()) else {
                continue;
            };
            for vol in vols {
                let Some(host) = mount_source(vol) else {
                    continue;
                };
                if vol.is_string() && names_a_volume(&host) {
                    continue;
                }
                let engine_source = engine_form_source(&host);
                let reason = match &data_root {
                    None => Some("the data directory has no engine path to compare it with"),
                    Some(_) if !engine_source.starts_with('/') => Some(
                        "a relative or home-relative source resolves outside the checked paths",
                    ),
                    Some(root) => {
                        let normalized = normalize_mount_target(&engine_source).to_lowercase();
                        let exposes = *root == normalized
                            || areas
                                .iter()
                                .any(|area| is_mount_area_target(&normalized, area));
                        exposes.then_some("it mounts the browser bridge or browser data")
                    }
                };
                if let Some(reason) = reason {
                    violations.push(SecurityViolation::new(
                        name.clone(),
                        SecurityRule::NoBrowserBridgeMount,
                        format!("{name} mounts {host}: {reason}"),
                        "No container may receive the browser bridge token locks or the browser data directory; every bind source must be an absolute path outside them.",
                    ));
                }
            }
        }
        violations
    }

    /// Fail-closed allowlist over every claude volume: only renderer-known targets,
    /// each validated for host source and mode (where the template fixes one).
    fn check_claude_workspace_mount(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        data_dir: &std::path::Path,
        project: &str,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let Some(services) = get_services(doc) else {
            return violations;
        };
        let Some((_n, claude)) = services.iter().find(|(n, _)| n == "claude") else {
            return violations;
        };
        let vols = claude
            .get("volumes")
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        let expected = expected_paths.project_engine_path();
        let managed_target = format!("/etc/claude-code/{}", crate::consts::MANAGED_SETTINGS_FILE);
        let claude_home_suffix = format!("/{}/{project}", crate::consts::CLAUDE_HOME_SUBDIR);
        let usage_suffix = format!("/usage/{project}/proxy");
        let fixed_targets: [(&str, &str, &str); 3] = [
            ("/home/speedwave", claude_home_suffix.as_str(), "rw"),
            ("/speedwave/resources", "/claude-resources", "ro"),
            ("/usage", usage_suffix.as_str(), "ro"),
        ];
        let expected_secrets = claude_secrets_mount().map(|m| m.source(project));
        let mut matches = 0;
        let mut secrets_matches = 0;
        for vol in &vols {
            let Some(s) = vol.as_str() else {
                violations.push(SecurityViolation {
                    container: "claude".into(),
                    rule: SecurityRule::ClaudeWorkspaceMount,
                    message: "claude volume uses long-form YAML mapping; only short-form strings are rendered"
                        .into(),
                    remediation: "Re-render compose; the renderer emits only short-form claude volumes.",
                });
                continue;
            };
            let Some((host, target, mode)) = parse_short_form_volume(s) else {
                violations.push(SecurityViolation {
                    container: "claude".into(),
                    rule: SecurityRule::ClaudeWorkspaceMount,
                    message: format!(
                        "claude volume entry '{s}' is not a parseable host:/target[:mode] mount"
                    ),
                    remediation: "Re-render compose; every claude mount is a short-form host:/target[:mode] string.",
                });
                continue;
            };
            if target == "/workspace" {
                matches += 1;
                if host != expected {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ClaudeWorkspaceMount,
                        message: format!("/workspace source '{host}' != expected '{expected}'"),
                        remediation:
                            "The claude /workspace mount must come from exactly the project directory.",
                    });
                }
                if mode.is_some_and(|m| m != "rw") {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ClaudeWorkspaceMount,
                        message: format!("/workspace mount must be :rw, got: {s}"),
                        remediation: "Re-render compose; /workspace is the writable project mount.",
                    });
                }
                continue;
            }
            if target == CLAUDE_SECRETS_TARGET {
                secrets_matches += 1;
                if expected_secrets.as_ref().ok().map(String::as_str) != Some(host)
                    || mode != Some("ro")
                {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ClaudeWorkspaceMount,
                        message: format!(
                            "claude {CLAUDE_SECRETS_TARGET} must be its own secrets slot mounted :ro, got: {s}"
                        ),
                        remediation: "Re-render compose; claude mounts exactly its own secrets slot read-only.",
                    });
                }
                continue;
            }
            if let Some(slug) = target.strip_prefix("/speedwave/plugins/") {
                violations.extend(Self::check_plugin_resources_mount(
                    slug, host, mode, data_dir,
                ));
                continue;
            }
            if target == managed_target {
                continue;
            }
            if target == IDE_LOCK_TARGET {
                violations.extend(Self::check_ide_lock_mount(s, host, mode, data_dir, project));
                continue;
            }
            if let Some((_, suffix, want_mode)) =
                fixed_targets.iter().find(|(t, _, _)| target == *t)
            {
                if !host.ends_with(suffix) {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ClaudeWorkspaceMount,
                        message: format!(
                            "claude {target} mount source '{host}' does not end with the renderer's '{suffix}' directory"
                        ),
                        remediation: "Re-render compose; this mount must come from its canonical data-dir subdirectory.",
                    });
                }
                if mode != Some(want_mode) {
                    violations.push(SecurityViolation {
                        container: "claude".into(),
                        rule: SecurityRule::ClaudeWorkspaceMount,
                        message: format!("claude {target} mount must be :{want_mode}, got: {s}"),
                        remediation: "Re-render compose; the template fixes this mount's mode.",
                    });
                }
                continue;
            }
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!("claude mounts an unexpected target '{target}'"),
                remediation:
                    "Re-render compose; a control char in the project path can inject extra mounts.",
            });
        }
        if matches != 1 {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!("claude must have exactly one /workspace mount, found {matches}"),
                remediation: "Re-render compose; a control char in the project path can inject extra mounts.",
            });
        }
        if secrets_matches != 1 {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!(
                    "claude must have exactly one {CLAUDE_SECRETS_TARGET} mount, found {secrets_matches}"
                ),
                remediation: "Re-render compose; the secrets slot mount is unconditional.",
            });
        }
        violations
    }

    fn check_ide_lock_mount(
        mount: &str,
        host: &str,
        mode: Option<&str>,
        data_dir: &std::path::Path,
        project: &str,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let expected = to_engine_path(&ide_lock_dir(data_dir, project)).ok();
        if expected.as_deref() != Some(host) {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!(
                    "claude {IDE_LOCK_TARGET} mount source '{host}' is not the IDE lock directory of project '{project}'"
                ),
                remediation: "Re-render compose; claude mounts only the IDE lock directory of its own project.",
            });
        }
        if mode != Some("ro") {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!("claude {IDE_LOCK_TARGET} mount must be :ro, got: {mount}"),
                remediation: "Re-render compose; the template fixes this mount's mode.",
            });
        }
        violations
    }

    /// Validates one `/speedwave/plugins/<slug>` claude-resources mount: valid slug,
    /// `:ro`, and sourced from exactly the plugin's own claude-resources dir.
    fn check_plugin_resources_mount(
        slug: &str,
        host: &str,
        mode: Option<&str>,
        data_dir: &std::path::Path,
    ) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        if !plugin::is_valid_slug(slug) {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!("plugin claude-resources mount has a malformed slug '{slug}'"),
                remediation: "Re-render compose; plugin slug is malformed.",
            });
            return violations;
        }
        if mode != Some("ro") {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!("plugin '{slug}' claude-resources mount must be :ro"),
                remediation: "Re-render compose; plugin claude-resources mounts are read-only.",
            });
        }
        let plugin_dir = plugin::plugins_base_dir_in(data_dir).join(slug);
        let resources_dir = plugin::plugin_claude_resources_dir(&plugin_dir);
        let expected_source = match to_engine_path(&resources_dir) {
            Ok(p) => p,
            Err(e) => {
                violations.push(SecurityViolation {
                    container: "claude".into(),
                    rule: SecurityRule::ClaudeWorkspaceMount,
                    message: format!(
                        "cannot resolve expected claude-resources source for plugin '{slug}': {e}"
                    ),
                    remediation:
                        "Ensure the data directory path is resolvable by the container engine.",
                });
                return violations;
            }
        };
        if host != expected_source {
            violations.push(SecurityViolation {
                container: "claude".into(),
                rule: SecurityRule::ClaudeWorkspaceMount,
                message: format!(
                    "plugin '{slug}' claude-resources source '{host}' != expected '{expected_source}'"
                ),
                remediation:
                    "Re-render compose; a plugin mount must come from its own claude-resources dir.",
            });
        }
        violations
    }

    /// Validates volumes for built-in mcp-sharepoint service (not a plugin).
    fn check_builtin_sharepoint_volumes(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        project: &str,
    ) -> Vec<SecurityViolation> {
        Self::check_builtin_workspace_worker_volumes(
            doc,
            expected_paths,
            project,
            "sharepoint",
            "rw",
            VolumeCheckRules::SHAREPOINT,
        )
    }

    /// Validates volumes for built-in mcp-slack service (ADR-071: same
    /// /tokens:ro + /workspace:rw profile as SharePoint).
    fn check_builtin_slack_volumes(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        project: &str,
    ) -> Vec<SecurityViolation> {
        Self::check_builtin_workspace_worker_volumes(
            doc,
            expected_paths,
            project,
            "slack",
            "rw",
            VolumeCheckRules::SLACK,
        )
    }

    fn check_builtin_atlassian_volumes(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        project: &str,
    ) -> Vec<SecurityViolation> {
        Self::check_builtin_workspace_worker_volumes(
            doc,
            expected_paths,
            project,
            "atlassian",
            "rw",
            VolumeCheckRules::ATLASSIAN,
        )
    }

    fn check_builtin_redmine_volumes(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        project: &str,
    ) -> Vec<SecurityViolation> {
        Self::check_builtin_workspace_worker_volumes(
            doc,
            expected_paths,
            project,
            "redmine",
            "rw",
            VolumeCheckRules::REDMINE,
        )
    }

    /// Shared check for built-in workspace workers (ADR-060): /tokens:ro,
    /// /workspace at the given mode, nothing else.
    fn check_builtin_workspace_worker_volumes(
        doc: &serde_yaml_ng::Value,
        expected_paths: &SecurityExpectedPaths,
        project: &str,
        service_id: &str,
        expected_workspace_mode: &str,
        rules: VolumeCheckRules,
    ) -> Vec<SecurityViolation> {
        let services = match get_services(doc) {
            Some(s) => s,
            None => return Vec::new(),
        };

        let compose_name = format!("mcp-{service_id}");
        let (name, service) = match services.iter().find(|(n, _)| n == &compose_name) {
            Some(pair) => pair,
            None => return Vec::new(),
        };

        let (expected_tokens_path, expected_auth_path) =
            match expected_worker_sources(name, project) {
                Ok((tokens, auth)) => (tokens, Some(auth)),
                Err(e) => return vec![unresolvable_slot(name, &e)],
            };
        let params = VolumeCheckParams {
            container_name: name,
            expected_tokens_path,
            expected_auth_path,
            expected_workspace_path: expected_paths.project_engine_path(),
            expected_token_mode: "ro",
            expected_workspace_mode,
            extra_allowed_ro_targets: &[],
            rules,
        };
        let (violations, _) = validate_service_volume_mounts(service, &params);
        violations
    }

    /// All services must have a valid `user:` field matching the platform-expected value.
    /// This prevents plugins from overriding the container user to gain elevated access.
    fn check_container_user(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        let mut violations = Vec::new();
        let services = match get_services(doc) {
            Some(s) => s,
            None => return violations,
        };

        let expected = container_user();
        for (name, service) in services {
            match service.get("user").and_then(|v| v.as_str()) {
                Some(user) if user == expected => {}
                Some(user) => {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::ContainerUser,
                        message: format!(
                            "user: \"{}\" does not match expected \"{}\" for this platform",
                            user, expected
                        ),
                        remediation: "Use user: \"${CONTAINER_USER}\" in compose fragments. \
                                      Do not hardcode user values.",
                    });
                }
                None => {
                    violations.push(SecurityViolation {
                        container: name.clone(),
                        rule: SecurityRule::ContainerUser,
                        message: "Missing user: field — container would run as image default user"
                            .into(),
                        remediation: "Add user: \"${CONTAINER_USER}\" to the service definition.",
                    });
                }
            }
        }
        violations
    }

    #[cfg(unix)]
    pub(crate) fn check_file_security(data_dir: &std::path::Path) -> Vec<SecurityViolation> {
        use std::os::unix::fs::MetadataExt;
        let expected_uid = match std::fs::metadata(data_dir) {
            Ok(m) => m.uid(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                log::warn!(
                    "check_file_security: cannot read data_dir {}: {e}",
                    data_dir.display()
                );
                return Vec::new();
            }
        };
        Self::check_file_security_with_uid(data_dir, expected_uid)
    }

    #[cfg(unix)]
    pub(crate) fn check_file_security_with_uid(
        data_dir: &std::path::Path,
        expected_uid: u32,
    ) -> Vec<SecurityViolation> {
        use speedwave_fs::{check_tree, TreePolicy};

        let policy = TreePolicy::owner_only(expected_uid);
        let tree = crate::fs_security::protected_trees(data_dir, expected_uid)
            .into_iter()
            .flat_map(|(root, root_policy)| check_tree(&root, &root_policy))
            .map(|v| Self::violation_of(&v.path.display().to_string(), v.is_dir, &v.kind));
        let store = speedwave_secret_store::check_store_permissions(data_dir, &policy)
            .into_iter()
            .map(|v| Self::violation_of(&v.location, v.is_dir, &v.kind));
        tree.chain(store).collect()
    }

    #[cfg(not(unix))]
    pub(crate) fn check_file_security(_data_dir: &std::path::Path) -> Vec<SecurityViolation> {
        Vec::new()
    }

    #[cfg(unix)]
    fn violation_of(
        location: &str,
        is_dir: bool,
        kind: &speedwave_fs::ViolationKind,
    ) -> SecurityViolation {
        use speedwave_fs::ViolationKind;

        let (message, remediation) = match kind {
            ViolationKind::WrongOwner { actual, expected } => (
                format!("{location} owned by uid {actual}, expected uid {expected}"),
                if is_dir {
                    "Run: chown -R $(id -u) on the directory shown above"
                } else {
                    "Run: chown $(id -u) on the file shown above"
                },
            ),
            ViolationKind::WrongMode { actual, expected } => (
                format!("{location} has mode {actual:#05o}, expected {expected:#05o}"),
                match (is_dir, *expected) {
                    (true, speedwave_fs::OWNER_ONLY_DIR_MODE) => {
                        "Run: chmod 700 on the directory shown above"
                    }
                    (false, speedwave_fs::OWNER_ONLY_FILE_MODE) => {
                        "Run: chmod 600 on the file shown above"
                    }
                    (true, _) => "Run: chmod to the expected mode on the directory shown above",
                    (false, _) => "Run: chmod to the expected mode on the file shown above",
                },
            ),
        };
        SecurityViolation {
            container: "host".into(),
            rule: SecurityRule::FileSecurityViolation,
            message,
            remediation,
        }
    }
}

/// Per-rule names and remediation strings for volume validation.
struct VolumeCheckRules {
    volume_long_form: SecurityRule,
    volume_long_form_msg: &'static str,
    volume_long_form_rem: &'static str,
    token_path_mismatch: SecurityRule,
    token_path_mismatch_rem: &'static str,
    token_mount_mode: SecurityRule,
    token_mount_mode_msg: &'static str,
    token_mount_mode_rem: &'static str,
    workspace_path_mismatch: SecurityRule,
    workspace_mount_mode: SecurityRule,
    workspace_mount_mode_msg: &'static str,
    workspace_mount_mode_rem: &'static str,
    no_extra_volumes: SecurityRule,
    no_extra_volumes_msg_prefix: &'static str,
    no_extra_volumes_rem: &'static str,
    missing_tokens: SecurityRule,
    missing_tokens_msg: &'static str,
    missing_tokens_rem: &'static str,
    missing_workspace: SecurityRule,
    missing_workspace_msg: &'static str,
    missing_workspace_rem: &'static str,
}

impl VolumeCheckRules {
    const PLUGIN: Self = Self {
        volume_long_form: SecurityRule::PluginVolumeLongForm,
        volume_long_form_msg: "Plugin volume uses long-form YAML mapping \
                               — only short-form strings allowed",
        volume_long_form_rem: "Use short-form volume strings: 'host:container:mode'.",
        token_path_mismatch: SecurityRule::PluginTokenPathMismatch,
        token_path_mismatch_rem: "Token mount must use the project-specific tokens directory.",
        token_mount_mode: SecurityRule::PluginTokenMountMode,
        token_mount_mode_msg: "Token mount mode does not match expected mode",
        token_mount_mode_rem: "Ensure the token volume mount mode matches the expected mode.",
        workspace_path_mismatch: SecurityRule::PluginWorkspacePathMismatch,
        workspace_mount_mode: SecurityRule::PluginWorkspaceMountMode,
        workspace_mount_mode_msg: "Workspace mount must be :rw",
        workspace_mount_mode_rem: "Change the workspace volume mount to :rw.",
        no_extra_volumes: SecurityRule::PluginNoExtraVolumes,
        no_extra_volumes_msg_prefix: "Plugin service has unauthorized volume mount:",
        no_extra_volumes_rem: "Plugin services may only mount /tokens and /workspace.",
        missing_tokens: SecurityRule::PluginMissingTokensMount,
        missing_tokens_msg: "Plugin service is missing required /tokens mount",
        missing_tokens_rem: "Plugin services must mount /tokens.",
        missing_workspace: SecurityRule::PluginMissingWorkspaceMount,
        missing_workspace_msg: "Plugin service is missing required /workspace mount",
        missing_workspace_rem: "Plugin services must mount /workspace:rw.",
    };

    const SHAREPOINT: Self = Self {
        volume_long_form: SecurityRule::SharepointVolumeLongForm,
        volume_long_form_msg: "SharePoint volume uses long-form YAML mapping",
        volume_long_form_rem: "Use short-form volume strings.",
        token_path_mismatch: SecurityRule::SharepointTokenPathMismatch,
        token_path_mismatch_rem:
            "SharePoint token mount must use the project-specific tokens directory.",
        token_mount_mode: SecurityRule::PluginTokenMountMode,
        token_mount_mode_msg: "SharePoint token mount must be :ro (ADR-060)",
        token_mount_mode_rem: "SharePoint /tokens must be :ro like every other worker.",
        workspace_path_mismatch: SecurityRule::SharepointWorkspacePathMismatch,
        workspace_mount_mode: SecurityRule::SharepointWorkspaceMountMode,
        workspace_mount_mode_msg: "SharePoint workspace mount must be :rw",
        workspace_mount_mode_rem: "Change the SharePoint workspace volume mount to :rw.",
        no_extra_volumes: SecurityRule::SharepointNoExtraVolumes,
        no_extra_volumes_msg_prefix: "SharePoint service has unauthorized volume mount:",
        no_extra_volumes_rem: "SharePoint may mount /tokens and /workspace.",
        missing_tokens: SecurityRule::SharepointMissingTokensMount,
        missing_tokens_msg: "SharePoint service is missing required /tokens mount",
        missing_tokens_rem: "SharePoint must mount /tokens:ro.",
        missing_workspace: SecurityRule::SharepointMissingWorkspaceMount,
        missing_workspace_msg: "SharePoint service is missing required /workspace mount",
        missing_workspace_rem: "SharePoint must mount /workspace:rw.",
    };

    const SLACK: Self = Self {
        volume_long_form: SecurityRule::SlackVolumeLongForm,
        volume_long_form_msg: "Slack volume uses long-form YAML mapping",
        volume_long_form_rem: "Use short-form volume strings.",
        token_path_mismatch: SecurityRule::SlackTokenPathMismatch,
        token_path_mismatch_rem:
            "Slack token mount must use the project-specific tokens directory.",
        token_mount_mode: SecurityRule::PluginTokenMountMode,
        token_mount_mode_msg: "Slack token mount must be :ro (ADR-071)",
        token_mount_mode_rem: "Slack /tokens must be :ro like every other worker.",
        workspace_path_mismatch: SecurityRule::SlackWorkspacePathMismatch,
        workspace_mount_mode: SecurityRule::SlackWorkspaceMountMode,
        workspace_mount_mode_msg: "Slack workspace mount must be :rw",
        workspace_mount_mode_rem: "Change the Slack workspace volume mount to :rw.",
        no_extra_volumes: SecurityRule::SlackNoExtraVolumes,
        no_extra_volumes_msg_prefix: "Slack service has unauthorized volume mount:",
        no_extra_volumes_rem: "Slack may mount /tokens and /workspace.",
        missing_tokens: SecurityRule::SlackMissingTokensMount,
        missing_tokens_msg: "Slack service is missing required /tokens mount",
        missing_tokens_rem: "Slack must mount /tokens:ro.",
        missing_workspace: SecurityRule::SlackMissingWorkspaceMount,
        missing_workspace_msg: "Slack service is missing required /workspace mount",
        missing_workspace_rem: "Slack must mount /workspace:rw (ADR-071 file downloads).",
    };

    const ATLASSIAN: Self = Self {
        volume_long_form: SecurityRule::AtlassianVolumeLongForm,
        volume_long_form_msg: "Atlassian volume uses long-form YAML mapping",
        volume_long_form_rem: "Use short-form volume strings.",
        token_path_mismatch: SecurityRule::AtlassianTokenPathMismatch,
        token_path_mismatch_rem:
            "Atlassian token mount must use the project-specific tokens directory.",
        token_mount_mode: SecurityRule::PluginTokenMountMode,
        token_mount_mode_msg: "Atlassian token mount must be :ro",
        token_mount_mode_rem:
            "Atlassian uses a static API token; /tokens must be :ro like every other worker.",
        workspace_path_mismatch: SecurityRule::AtlassianWorkspacePathMismatch,
        workspace_mount_mode: SecurityRule::AtlassianWorkspaceMountMode,
        workspace_mount_mode_msg: "Atlassian workspace mount must be :rw",
        workspace_mount_mode_rem: "downloadAttachment writes files into the workspace; \
             change the workspace volume mount to :rw.",
        no_extra_volumes: SecurityRule::AtlassianNoExtraVolumes,
        no_extra_volumes_msg_prefix: "Atlassian service has unauthorized volume mount:",
        no_extra_volumes_rem: "Atlassian may mount /tokens and /workspace.",
        missing_tokens: SecurityRule::AtlassianMissingTokensMount,
        missing_tokens_msg: "Atlassian service is missing required /tokens mount",
        missing_tokens_rem: "Atlassian must mount /tokens:ro.",
        missing_workspace: SecurityRule::AtlassianMissingWorkspaceMount,
        missing_workspace_msg: "Atlassian service is missing required /workspace mount",
        missing_workspace_rem:
            "Atlassian must mount /workspace:rw (needed for downloadAttachment).",
    };
    const REDMINE: Self = Self {
        volume_long_form: SecurityRule::RedmineVolumeLongForm,
        volume_long_form_msg: "Redmine volume uses long-form YAML mapping",
        volume_long_form_rem: "Use short-form volume strings.",
        token_path_mismatch: SecurityRule::RedmineTokenPathMismatch,
        token_path_mismatch_rem:
            "Redmine token mount must use the project-specific tokens directory.",
        token_mount_mode: SecurityRule::PluginTokenMountMode,
        token_mount_mode_msg: "Redmine token mount must be :ro",
        token_mount_mode_rem:
            "Redmine uses a static API key; /tokens must be :ro like every other worker.",
        workspace_path_mismatch: SecurityRule::RedmineWorkspacePathMismatch,
        workspace_mount_mode: SecurityRule::RedmineWorkspaceMountMode,
        workspace_mount_mode_msg: "Redmine workspace mount must be :rw",
        workspace_mount_mode_rem: "Change the Redmine workspace volume mount to :rw.",
        no_extra_volumes: SecurityRule::RedmineNoExtraVolumes,
        no_extra_volumes_msg_prefix: "Redmine service has unauthorized volume mount:",
        no_extra_volumes_rem: "Redmine may mount /tokens and /workspace.",
        missing_tokens: SecurityRule::RedmineMissingTokensMount,
        missing_tokens_msg: "Redmine service is missing required /tokens mount",
        missing_tokens_rem: "Redmine must mount /tokens:ro.",
        missing_workspace: SecurityRule::RedmineMissingWorkspaceMount,
        missing_workspace_msg: "Redmine service is missing required /workspace mount",
        missing_workspace_rem:
            "Redmine must mount /workspace:rw (attachment uploads and downloads).",
    };
}

/// Parameters for shared volume mount validation.
struct VolumeCheckParams<'a> {
    container_name: &'a str,
    expected_tokens_path: String,
    expected_auth_path: Option<String>,
    expected_workspace_path: &'a str,
    /// Expected token mount mode: "ro" or "rw"
    expected_token_mode: &'a str,
    /// Expected workspace mount mode: "ro" or "rw"
    expected_workspace_mode: &'a str,
    /// Additional read-only mount targets permitted on this service (OAuth compat
    /// bearer of a plugin). Each entry is matched as an exact `target`; the mount must be `:ro`.
    extra_allowed_ro_targets: &'a [String],
    rules: VolumeCheckRules,
}

fn expected_tokens_source(compose_name: &str, project: &str) -> anyhow::Result<String> {
    Ok(worker_tokens_mount(compose_name)?.source(project))
}

fn expected_worker_sources(compose_name: &str, project: &str) -> anyhow::Result<(String, String)> {
    Ok((
        expected_tokens_source(compose_name, project)?,
        worker_auth_mount(compose_name)?.source(project),
    ))
}

fn unresolvable_slot(container: &str, error: &anyhow::Error) -> SecurityViolation {
    SecurityViolation {
        container: container.to_string(),
        rule: SecurityRule::SecretSlotMount,
        message: format!("the secrets slots of this container cannot be resolved: {error:#}"),
        remediation: "Use a compose service name that is a valid secrets slot component.",
    }
}

/// Validates volume mounts on one service; returns violations plus the actual
/// /tokens mode string (for callers' manifest-specific checks), if mounted.
fn validate_service_volume_mounts(
    service: &serde_yaml_ng::Value,
    params: &VolumeCheckParams,
) -> (Vec<SecurityViolation>, Option<String>) {
    let mut violations = Vec::new();
    let mut found_tokens = false;
    let mut found_workspace = false;
    let mut token_mode: Option<String> = None;

    if let Some(vols) = service.get("volumes").and_then(|v| v.as_sequence()) {
        for vol in vols {
            let vol_str = match vol.as_str() {
                Some(s) => s,
                None => {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.volume_long_form,
                        message: params.rules.volume_long_form_msg.to_string(),
                        remediation: params.rules.volume_long_form_rem,
                    });
                    continue;
                }
            };

            if let Some((host_path, mode)) = extract_volume_for_target(vol_str, "/tokens") {
                found_tokens = true;
                if host_path != params.expected_tokens_path {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.token_path_mismatch,
                        message: format!(
                            "Token host path '{}' does not match expected '{}'",
                            host_path, params.expected_tokens_path
                        ),
                        remediation: params.rules.token_path_mismatch_rem,
                    });
                }
                let actual = mode.as_deref().unwrap_or("ro");
                if actual != params.expected_token_mode {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.token_mount_mode,
                        message: params.rules.token_mount_mode_msg.to_string(),
                        remediation: params.rules.token_mount_mode_rem,
                    });
                }
                token_mode = Some(actual.to_string());
            } else if let Some((host_path, mode)) = extract_volume_for_target(vol_str, "/workspace")
            {
                found_workspace = true;
                if host_path != params.expected_workspace_path {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.workspace_path_mismatch,
                        message: format!(
                            "Workspace host path '{}' does not match expected '{}'",
                            host_path, params.expected_workspace_path
                        ),
                        remediation: "Workspace mount must use the project directory.",
                    });
                }
                if mode.as_deref() != Some(params.expected_workspace_mode) {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.workspace_mount_mode,
                        message: params.rules.workspace_mount_mode_msg.to_string(),
                        remediation: params.rules.workspace_mount_mode_rem,
                    });
                }
            } else if let Some((host_path, mode)) = params
                .expected_auth_path
                .as_ref()
                .and_then(|_| extract_volume_for_target(vol_str, WORKER_AUTH_TARGET))
            {
                if params.expected_auth_path.as_deref() != Some(host_path.as_str()) {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.token_path_mismatch,
                        message: format!(
                            "Auth host path '{host_path}' does not match the container's own auth slot"
                        ),
                        remediation: params.rules.token_path_mismatch_rem,
                    });
                }
                if mode.as_deref() != Some("ro") {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.no_extra_volumes,
                        message: format!(
                            "{} {} (must be :ro)",
                            params.rules.no_extra_volumes_msg_prefix, vol_str
                        ),
                        remediation: params.rules.no_extra_volumes_rem,
                    });
                }
            } else if let Some(extra) = params
                .extra_allowed_ro_targets
                .iter()
                .find_map(|t| extract_volume_for_target(vol_str, t).map(|hp_mode| (t, hp_mode)))
            {
                let (_target, (_host_path, mode)) = extra;
                let actual = mode.as_deref().unwrap_or("ro");
                if actual != "ro" {
                    violations.push(SecurityViolation {
                        container: params.container_name.to_string(),
                        rule: params.rules.no_extra_volumes,
                        message: format!(
                            "{} {} (must be :ro)",
                            params.rules.no_extra_volumes_msg_prefix, vol_str
                        ),
                        remediation: params.rules.no_extra_volumes_rem,
                    });
                }
            } else {
                violations.push(SecurityViolation {
                    container: params.container_name.to_string(),
                    rule: params.rules.no_extra_volumes,
                    message: format!("{} {}", params.rules.no_extra_volumes_msg_prefix, vol_str),
                    remediation: params.rules.no_extra_volumes_rem,
                });
            }
        }
    }

    if !found_tokens {
        violations.push(SecurityViolation {
            container: params.container_name.to_string(),
            rule: params.rules.missing_tokens,
            message: params.rules.missing_tokens_msg.to_string(),
            remediation: params.rules.missing_tokens_rem,
        });
    }
    if !found_workspace {
        violations.push(SecurityViolation {
            container: params.container_name.to_string(),
            rule: params.rules.missing_workspace,
            message: params.rules.missing_workspace_msg.to_string(),
            remediation: params.rules.missing_workspace_rem,
        });
    }

    (violations, token_mode)
}

/// Checks if a service has the `speedwave.plugin-service: "true"` label.
fn is_plugin_service(service: &serde_yaml_ng::Value) -> bool {
    service
        .get("labels")
        .and_then(|l| l.get("speedwave.plugin-service"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| s == "true")
}

fn service_network_refs(service: &serde_yaml_ng::Value) -> Vec<String> {
    match service.get("networks") {
        Some(serde_yaml_ng::Value::Sequence(seq)) => seq
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(serde_yaml_ng::Value::Mapping(map)) => map
            .keys()
            .filter_map(|k| k.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

fn mounts_managed_settings(claude: &serde_yaml_ng::Value) -> bool {
    let target = managed_settings_target();
    claude
        .get("volumes")
        .and_then(|volumes| volumes.as_sequence())
        .is_some_and(|volumes| {
            volumes
                .iter()
                .filter_map(|volume| volume.as_str())
                .any(|volume| extract_volume_for_target(volume, &target).is_some())
        })
}

fn managed_settings_target() -> String {
    format!("/etc/claude-code/{}", consts::MANAGED_SETTINGS_FILE)
}

/// Helper: extract services as Vec<(name, &Value)> from a compose YAML doc
pub(crate) fn get_services(
    doc: &serde_yaml_ng::Value,
) -> Option<Vec<(String, &serde_yaml_ng::Value)>> {
    let services = doc.get("services")?.as_mapping()?;
    Some(
        services
            .iter()
            .filter_map(|(key, value)| key.as_str().map(|name| (name.to_string(), value)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test-only module: unwraps assert setup succeeded"
    )]
    use super::*;
    use crate::claude_managed::test_support::{
        anthropic_login_without_policies, with_locked_telemetry, with_pii_policy,
    };

    #[test]
    fn proxy_volumes_variant_renders_expected_code() {
        assert_eq!(
            SecurityRule::SpeedwaveProxyVolumes.to_string(),
            "PROXY_VOLUMES",
        );
    }

    fn proxy_volume_violations(git_mounts: &[&str]) -> Vec<SecurityViolation> {
        let mut volumes = vec![
            "/run/speedwave-secrets/p/proxy/config:/config:ro".to_string(),
            "/run/speedwave-secrets/p/proxy/tokens:/tokens:ro".to_string(),
            "/host/.speedwave/usage/p/proxy:/usage:rw".to_string(),
        ];
        volumes.extend(git_mounts.iter().map(|m| m.to_string()));
        let refs: Vec<&str> = volumes.iter().map(String::as_str).collect();
        let doc = service_doc("proxy", &refs, &[]);
        SecurityCheck::check_proxy_volumes(&doc, "p")
    }

    #[test]
    fn proxy_volumes_accept_no_git_mounts_and_both_canonical_git_mounts() {
        assert!(proxy_volume_violations(&[]).is_empty());
        let v = proxy_volume_violations(&[
            "/run/speedwave-secrets/p/proxy/git-github:/git-tokens/github:ro",
            "/run/speedwave-secrets/p/proxy/git-gitlab:/git-tokens/gitlab:ro",
        ]);
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn proxy_volumes_reject_git_mounts_with_wrong_source_or_mode() {
        for bad in [
            "/run/speedwave-secrets/p/proxy/git-gitlab:/git-tokens/github:ro",
            "/run/speedwave-secrets/other/proxy/git-github:/git-tokens/github:ro",
            "/run/speedwave-secrets/p/proxy/git-github:/git-tokens/github:rw",
            "/run/speedwave-secrets/p/proxy/git-github:/git-tokens/github",
            "/run/speedwave-secrets/p/proxy/tokens:/git-tokens/gitlab:ro",
            "/host/.speedwave/tokens/p/github:/git-tokens/github:ro",
        ] {
            let v = proxy_volume_violations(&[bad]);
            assert!(
                v.iter()
                    .any(|x| x.rule == SecurityRule::SpeedwaveProxyVolumes),
                "'{bad}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn proxy_volumes_reject_any_other_git_tokens_target() {
        for bad in [
            "/run/speedwave-secrets/p/proxy/git-github:/git-tokens:ro",
            "/run/speedwave-secrets/p/proxy/git-github:/git-tokens/github/sub:ro",
            "/run/speedwave-secrets/p/proxy/git-slack:/git-tokens/slack:ro",
        ] {
            let v = proxy_volume_violations(&[bad]);
            assert!(
                v.iter().any(|x| x.message.contains("unexpected volume")),
                "'{bad}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn proxy_volumes_reject_config_or_tokens_from_another_slot() {
        let config = "/run/speedwave-secrets/p/proxy/config:/config:ro";
        let tokens = "/run/speedwave-secrets/p/proxy/tokens:/tokens:ro";
        let usage = "/host/.speedwave/usage/p/proxy:/usage:rw";
        for (bad_config, bad_tokens) in [
            (
                "/run/speedwave-secrets/p/mcp-hub/secrets:/config:ro",
                tokens,
            ),
            (
                "/run/speedwave-secrets/other/proxy/config:/config:ro",
                tokens,
            ),
            ("/host/.speedwave/proxy/p:/config:ro", tokens),
            ("/run/speedwave-secrets/p/proxy/config:/config:rw", tokens),
            (
                config,
                "/run/speedwave-secrets/p/mcp-slack/tokens:/tokens:ro",
            ),
            (
                config,
                "/run/speedwave-secrets/other/proxy/tokens:/tokens:ro",
            ),
            (config, "/host/.speedwave/tokens/p/llm:/tokens:ro"),
            (config, "/run/speedwave-secrets/p/proxy/tokens:/tokens:rw"),
        ] {
            let doc = service_doc("proxy", &[bad_config, bad_tokens, usage], &[]);
            let v = SecurityCheck::check_proxy_volumes(&doc, "p");
            assert!(
                v.iter()
                    .any(|x| x.rule == SecurityRule::SpeedwaveProxyVolumes),
                "'{bad_config}' with '{bad_tokens}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn managed_settings_mount_variant_renders_expected_code() {
        assert_eq!(
            SecurityRule::ManagedSettingsMount.to_string(),
            "MANAGED_SETTINGS_MOUNT",
        );
    }

    const CLAUDE_SECRETS_MOUNT: &str =
        "/run/speedwave-secrets/p/claude/secrets:/run/speedwave/secrets:ro";

    /// Builds a compose doc whose claude service carries a single given volume.
    fn claude_doc_with_volume(mount: &str) -> serde_yaml_ng::Value {
        let yaml = format!("services:\n  claude:\n    volumes:\n      - {mount}\n");
        serde_yaml_ng::from_str(&yaml).unwrap()
    }

    fn managed_source(data_dir: &std::path::Path, file: &str) -> String {
        to_engine_path(&data_dir.join("claude-managed").join("p").join(file)).unwrap()
    }

    fn unlocked() -> SecurityExpectedPaths {
        SecurityExpectedPaths::from_raw("/p")
    }

    fn locked() -> SecurityExpectedPaths {
        unlocked().with_config(&with_locked_telemetry(anthropic_login_without_policies()))
    }

    #[test]
    fn managed_settings_ro_at_exact_path_passes() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!(
            "{}:/etc/claude-code/managed-settings.json:ro",
            managed_source(data_dir, "managed-settings.json")
        );
        let doc = claude_doc_with_volume(&mount);
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &unlocked());
        assert!(v.is_empty(), "correct mount must pass, got: {v:?}");
    }

    #[test]
    fn managed_settings_rw_fails() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!(
            "{}:/etc/claude-code/managed-settings.json:rw",
            managed_source(data_dir, "managed-settings.json")
        );
        let doc = claude_doc_with_volume(&mount);
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &unlocked());
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            ":rw managed-settings mount must fail"
        );
    }

    #[test]
    fn managed_settings_wrong_source_fails() {
        let data_dir = std::path::Path::new("/data");
        let bad = to_engine_path(
            &data_dir
                .join("claude-home")
                .join("p")
                .join("managed-settings.json"),
        )
        .unwrap();
        let mount = format!("{bad}:/etc/claude-code/managed-settings.json:ro");
        let doc = claude_doc_with_volume(&mount);
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &unlocked());
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            "source outside claude-managed must fail"
        );
    }

    /// The check compares against its own join+convert of `data_dir` — mirror that
    /// construction (a hand-written literal diverges on Windows separators).
    fn plugin_resources_source(data_dir: &std::path::Path, slug: &str) -> String {
        to_engine_path(&data_dir.join("plugins").join(slug).join("claude-resources")).unwrap()
    }

    #[test]
    fn claude_plugin_resources_mount_is_allowed() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = format!(
            "services:\n  claude:\n    volumes:\n      \
             - /proj:/workspace:rw\n      \
             - {CLAUDE_SECRETS_MOUNT}\n      \
             - {}:/speedwave/plugins/figma:ro\n",
            plugin_resources_source(data_dir, "figma")
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "p");
        assert!(
            v.is_empty(),
            "plugin claude-resources mount must be allowed, got: {v:?}"
        );
    }

    #[test]
    fn claude_plugin_resources_mount_from_foreign_root_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - /tmp/foreign/plugins/presalefix/claude-resources:/speedwave/plugins/presalefix:ro\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message
                        .contains("/tmp/foreign/plugins/presalefix/claude-resources")),
            "a plugin mount sourced from a foreign root must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn claude_unexpected_mount_target_still_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - /host/evil:/etc/cron.d:ro\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("/etc/cron.d")),
            "an unexpected mount target must still be rejected, got: {v:?}"
        );
    }

    #[test]
    fn parse_short_form_volume_with_and_without_mode() {
        assert_eq!(
            parse_short_form_volume("/host/dir:/tokens:ro"),
            Some(("/host/dir", "/tokens", Some("ro")))
        );
        assert_eq!(
            parse_short_form_volume("/host/dir:/workspace"),
            Some(("/host/dir", "/workspace", None))
        );
    }

    #[test]
    fn parse_short_form_volume_windows_backslash_host() {
        assert_eq!(
            parse_short_form_volume(r"C:\Users\x:/workspace:rw"),
            Some((r"C:\Users\x", "/workspace", Some("rw")))
        );
        assert_eq!(
            parse_short_form_volume(r"C:\Users\x:/workspace"),
            Some((r"C:\Users\x", "/workspace", None))
        );
    }

    #[test]
    fn parse_short_form_volume_windows_forward_slash_host() {
        assert_eq!(
            parse_short_form_volume("C:/Users/x:/workspace:rw"),
            Some(("C:/Users/x", "/workspace", Some("rw")))
        );
        assert_eq!(
            parse_short_form_volume("C:/Users/x:/workspace"),
            Some(("C:/Users/x", "/workspace", None))
        );
    }

    #[test]
    fn parse_short_form_volume_anonymous_and_named_forms() {
        assert_eq!(parse_short_form_volume("cache-vol"), None);
        assert_eq!(parse_short_form_volume("/data"), None);
        assert_eq!(parse_short_form_volume(""), None);
        assert_eq!(
            parse_short_form_volume("myvol:/data"),
            Some(("myvol", "/data", None))
        );
    }

    #[test]
    fn parse_short_form_volume_mode_tail_with_slash_is_not_a_mode() {
        assert_eq!(
            parse_short_form_volume("/h:/target:/odd"),
            Some(("/h", "/target:/odd", None))
        );
    }

    #[test]
    fn claude_long_form_volume_entry_fails_closed() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - type: bind\n        source: /evil\n        target: /usage\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("long-form")),
            "a long-form claude volume entry must fail closed, got: {v:?}"
        );
    }

    #[test]
    fn claude_anonymous_volume_entry_fails_closed() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - cache-vol\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("not a parseable")),
            "an anonymous claude volume must fail closed, got: {v:?}"
        );
    }

    #[test]
    fn claude_usage_mount_with_foreign_source_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - /evil:/usage:ro\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("does not end with")
                    && x.message.contains("/usage/test/proxy")),
            "a /usage mount from a foreign source must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn claude_fixed_target_wrong_mode_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - /host/.speedwave/usage/test/proxy:/usage:rw\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("must be :ro")),
            "a :rw mount on the ro-fixed /usage target must be rejected, got: {v:?}"
        );
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - /host/.speedwave/claude-resources:/speedwave/resources\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("must be :ro")),
            "a modeless mount on the ro-fixed /speedwave/resources target must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn claude_workspace_wrong_mode_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:ro\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("must be :rw")),
            "a :ro /workspace mount must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn claude_bare_plugins_prefix_target_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /proj:/workspace:rw\n      \
                    - /host:/speedwave/plugins:rw\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("unexpected target '/speedwave/plugins'")),
            "the bare /speedwave/plugins target must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn claude_missing_workspace_mount_rejected() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = "services:\n  claude:\n    volumes:\n      \
                    - /host/.speedwave/claude-resources:/speedwave/resources:ro\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "test");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("found 0")),
            "a claude service without a /workspace mount must be rejected, got: {v:?}"
        );
    }

    fn ide_lock_source(data_dir: &std::path::Path, project: &str) -> String {
        to_engine_path(&ide_lock_dir(data_dir, project)).unwrap()
    }

    fn ide_mount_violations(source: &str, mode: &str) -> Vec<SecurityViolation> {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let yaml = format!(
            "services:\n  claude:\n    volumes:\n      \
             - {source}:/home/speedwave/.claude/ide:{mode}\n"
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "resql")
            .into_iter()
            .filter(|v| v.message.contains("/home/speedwave/.claude/ide"))
            .collect()
    }

    #[test]
    fn the_ide_lock_directory_of_the_project_mounted_read_only_passes() {
        let source = ide_lock_source(std::path::Path::new("/host/.speedwave"), "resql");
        assert!(ide_mount_violations(&source, "ro").is_empty());
    }

    #[test]
    fn the_shared_ide_lock_directory_is_rejected_with_the_project_in_the_message() {
        let source = to_engine_path(std::path::Path::new("/host/.speedwave/ide-bridge")).unwrap();

        let v = ide_mount_violations(&source, "ro");

        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].rule, SecurityRule::ClaudeWorkspaceMount);
        assert_eq!(
            v[0].message,
            format!(
                "claude /home/speedwave/.claude/ide mount source '{source}' is not the IDE lock directory of project 'resql'"
            )
        );
    }

    #[test]
    fn the_ide_lock_directory_of_another_project_is_rejected() {
        let source = ide_lock_source(std::path::Path::new("/host/.speedwave"), "beta");

        let v = ide_mount_violations(&source, "ro");

        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0]
            .message
            .contains("is not the IDE lock directory of project 'resql'"));
    }

    #[test]
    fn the_ide_lock_directory_of_the_project_mounted_read_write_is_rejected() {
        let source = ide_lock_source(std::path::Path::new("/host/.speedwave"), "resql");

        let v = ide_mount_violations(&source, "rw");

        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0].message.contains("must be :ro"));
    }

    #[test]
    fn claude_full_renderer_volume_set_passes() {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let managed = managed_source(data_dir, "managed-settings.json");
        let plugin_resources = plugin_resources_source(data_dir, "figma");
        let ide_lock = ide_lock_source(data_dir, "p");
        let yaml = format!(
            "services:\n  claude:\n    volumes:\n      \
             - /host/.speedwave/claude-home/p:/home/speedwave:rw\n      \
             - /proj:/workspace\n      \
             - /host/.speedwave/claude-resources:/speedwave/resources:ro\n      \
             - {ide_lock}:/home/speedwave/.claude/ide:ro\n      \
             - /host/.speedwave/usage/p/proxy:/usage:ro\n      \
             - {CLAUDE_SECRETS_MOUNT}\n      \
             - {managed}:/etc/claude-code/managed-settings.json:ro\n      \
             - {plugin_resources}:/speedwave/plugins/figma:ro\n"
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let expected = SecurityExpectedPaths::from_raw("/proj");
        let v = SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "p");
        assert!(
            v.is_empty(),
            "the renderer's own claude volume set must pass, got: {v:?}"
        );
    }

    #[test]
    fn managed_settings_absent_is_ok_when_not_locked() {
        let data_dir = std::path::Path::new("/data");
        let doc = claude_doc_with_volume("/data/foo:/workspace:rw");
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &unlocked());
        assert!(
            v.is_empty(),
            "no managed-settings mount = no violation when policy doesn't lock"
        );
    }

    #[test]
    fn managed_settings_absent_fails_when_locked() {
        let data_dir = std::path::Path::new("/data");
        let doc = claude_doc_with_volume("/data/foo:/workspace:rw");
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &locked());
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            "MDM-locked telemetry with no mount must fail"
        );
    }

    #[test]
    fn managed_settings_no_volumes_key_fails_when_locked() {
        let data_dir = std::path::Path::new("/data");
        let doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  claude:\n    image: x\n").unwrap();
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &locked());
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            "MDM-locked telemetry with no volumes key at all must fail, got: {v:?}"
        );
    }

    #[test]
    fn managed_settings_present_and_locked_passes() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!(
            "{}:/etc/claude-code/managed-settings.json:ro",
            managed_source(data_dir, "managed-settings.json")
        );
        let doc = claude_doc_with_volume(&mount);
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &locked());
        assert!(
            v.is_empty(),
            "correct mount under lock must pass, got: {v:?}"
        );
    }

    fn proxy_doc_with_ner_url(url: &str) -> serde_yaml_ng::Value {
        let env = format!("{}={url}", super::super::pii_ner::NER_URL_ENV);
        service_doc("proxy", &[], &[env.as_str()])
    }

    #[test]
    fn proxy_ner_url_rule_is_silent_without_a_proxy_or_the_env() {
        let no_proxy: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  claude:\n    image: x\n").unwrap();
        assert!(SecurityCheck::check_proxy_ner_url(&no_proxy).is_empty());
        let no_env = service_doc("proxy", &[], &["OTHER=1"]);
        assert!(SecurityCheck::check_proxy_ner_url(&no_env).is_empty());
        let valid = proxy_doc_with_ner_url("http://host.docker.internal:50123");
        assert!(SecurityCheck::check_proxy_ner_url(&valid).is_empty());
    }

    #[test]
    fn proxy_ner_url_rule_rejects_foreign_hosts_schemes_and_paths() {
        for url in [
            "http://10.0.0.5:50123",
            "https://host.docker.internal:50123",
            "http://host.docker.internal:50123/v1/detect",
            "http://host.docker.internal",
        ] {
            let v = SecurityCheck::check_proxy_ner_url(&proxy_doc_with_ner_url(url));
            assert_eq!(v.len(), 1, "{url}");
            assert_eq!(v[0].rule, SecurityRule::SpeedwaveProxyNerUrl);
            assert_eq!(v[0].container, "proxy");
        }
    }

    #[test]
    fn proxy_ner_url_rule_reads_the_map_form_env() {
        let yaml =
            "services:\n  proxy:\n    environment:\n      SPW_NER_URL: http://evil.example:50123\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let v = SecurityCheck::check_proxy_ner_url(&doc);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, SecurityRule::SpeedwaveProxyNerUrl);
    }

    #[test]
    fn run_reports_a_bad_proxy_ner_url_against_the_proxy_container() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = "services:\n  proxy:\n    environment:\n      - SPW_NER_URL=http://evil.example:50123\n";
        let expected = SecurityExpectedPaths::from_raw("/p");
        let v = SecurityCheck::run_with_data_dir(doc, "p", &[], &expected, tmp.path());
        assert!(v
            .iter()
            .any(|x| x.rule == SecurityRule::SpeedwaveProxyNerUrl && x.container == "proxy"));
    }

    #[test]
    fn run_requires_managed_settings_mount_when_expected_paths_lock_telemetry() {
        let doc = "services:\n  claude:\n    environment: [ANTHROPIC_BASE_URL=x]\n";
        let data_dir = std::path::Path::new("/data");
        let v = SecurityCheck::run_with_data_dir(doc, "p", &[], &locked(), data_dir);
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            "SecurityCheck::run must require the mount when SecurityExpectedPaths locks telemetry, \
             got: {v:?}"
        );
    }

    #[test]
    fn run_does_not_require_managed_settings_mount_by_default() {
        let doc = "services:\n  claude:\n    volumes: []\n";
        let data_dir = std::path::Path::new("/data");
        let expected = SecurityExpectedPaths::from_raw("/p");
        let v = SecurityCheck::run_with_data_dir(doc, "p", &[], &expected, data_dir);
        assert!(
            !v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            "an unlocked policy must not require the mount, got: {v:?}"
        );
    }

    fn managed_settings_violations(
        resolved: &ResolvedClaudeConfig,
        claude: serde_yaml_ng::Value,
        data_dir: &std::path::Path,
    ) -> Vec<String> {
        let doc =
            serde_yaml_ng::to_string(&serde_json::json!({ "services": { "claude": claude } }))
                .unwrap();
        let expected = SecurityExpectedPaths::from_raw("/p").with_config(resolved);
        SecurityCheck::run_with_data_dir(&doc, "p", &[], &expected, data_dir)
            .into_iter()
            .filter(|violation| violation.rule == SecurityRule::ManagedSettingsMount)
            .map(|violation| violation.message)
            .collect()
    }

    fn write_address_file(data_dir: &std::path::Path, content: &str) {
        let dir = data_dir.join("claude-managed").join("p");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("proxy-address.json"), content).unwrap();
    }

    fn claude_with_managed_mount(data_dir: &std::path::Path, file: &str) -> serde_yaml_ng::Value {
        let mount = format!(
            "{}:/etc/claude-code/managed-settings.json:ro",
            managed_source(data_dir, file)
        );
        serde_yaml_ng::to_value(serde_json::json!({ "volumes": [mount] })).unwrap()
    }

    const ADDRESS_FILE_CONTENT: &str =
        r#"{ "env": { "ANTHROPIC_BASE_URL": "http://proxy:4000" } }"#;
    const NO_PROXY_ADDRESS: &str =
        "claude has no ANTHROPIC_BASE_URL and managed-settings.json does not set the proxy address";

    #[test]
    fn a_managed_file_with_the_proxy_address_replaces_the_environment_variable() {
        let tmp = tempfile::tempdir().unwrap();
        write_address_file(tmp.path(), ADDRESS_FILE_CONTENT);

        let messages = managed_settings_violations(
            &anthropic_login_without_policies(),
            claude_with_managed_mount(tmp.path(), "proxy-address.json"),
            tmp.path(),
        );

        assert!(messages.is_empty(), "{messages:?}");
    }

    #[test]
    fn a_managed_file_without_the_proxy_address_is_a_violation() {
        for content in [
            None,
            Some("not json"),
            Some(r#"{ "env": {} }"#),
            Some(r#"{ "env": { "ANTHROPIC_BASE_URL": "http://elsewhere" } }"#),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            if let Some(content) = content {
                write_address_file(tmp.path(), content);
            }

            let messages = managed_settings_violations(
                &anthropic_login_without_policies(),
                claude_with_managed_mount(tmp.path(), "proxy-address.json"),
                tmp.path(),
            );

            assert_eq!(messages, [NO_PROXY_ADDRESS], "{content:?}");
        }
    }

    #[test]
    fn a_mount_of_the_file_of_the_other_mode_is_a_violation() {
        let tmp = tempfile::tempdir().unwrap();
        write_address_file(tmp.path(), ADDRESS_FILE_CONTENT);
        let login = anthropic_login_without_policies();
        let locked = with_locked_telemetry(anthropic_login_without_policies());
        for (resolved, mounted, expected) in [
            (&login, "managed-settings.json", "proxy-address.json"),
            (&locked, "proxy-address.json", "managed-settings.json"),
        ] {
            let mut claude = claude_with_managed_mount(tmp.path(), mounted);
            claude["environment"] =
                serde_yaml_ng::from_str("[ANTHROPIC_BASE_URL=http://proxy:4000]").unwrap();

            assert_eq!(
                managed_settings_violations(resolved, claude, tmp.path()),
                [format!(
                    "managed-settings source '{}' != expected '{}'",
                    managed_source(tmp.path(), mounted),
                    managed_source(tmp.path(), expected)
                )]
            );
        }
    }

    #[test]
    fn a_missing_managed_mount_without_the_environment_variable_is_a_violation() {
        let tmp = tempfile::tempdir().unwrap();
        write_address_file(tmp.path(), ADDRESS_FILE_CONTENT);
        let claude = serde_yaml_ng::from_str("volumes: []").unwrap();

        let messages =
            managed_settings_violations(&anthropic_login_without_policies(), claude, tmp.path());

        assert_eq!(messages, [NO_PROXY_ADDRESS]);
    }

    #[test]
    fn a_protected_project_needs_the_address_in_the_environment() {
        let tmp = tempfile::tempdir().unwrap();
        write_address_file(tmp.path(), ADDRESS_FILE_CONTENT);
        let protected = with_pii_policy(anthropic_login_without_policies());

        let without_variable = managed_settings_violations(
            &protected,
            claude_with_managed_mount(tmp.path(), "proxy-address.json"),
            tmp.path(),
        );
        assert_eq!(
            without_variable,
            [
                format!(
                    "managed-settings source '{}' != expected '{}'",
                    managed_source(tmp.path(), "proxy-address.json"),
                    managed_source(tmp.path(), "managed-settings.json")
                ),
                "claude has no ANTHROPIC_BASE_URL and this project must not take organization settings"
                    .to_string(),
            ]
        );

        for environment in [
            "environment: [ANTHROPIC_BASE_URL=http://proxy:4000]",
            "environment: { ANTHROPIC_BASE_URL: http://proxy:4000 }",
        ] {
            let claude = serde_yaml_ng::from_str(environment).unwrap();
            assert!(
                managed_settings_violations(&protected, claude, tmp.path()).is_empty(),
                "{environment}"
            );
        }
    }

    #[test]
    fn a_route_without_the_proxy_needs_no_proxy_address() {
        let tmp = tempfile::tempdir().unwrap();
        let mut direct = anthropic_login_without_policies();
        direct.llm.proxy_enabled = Some(false);
        let claude = serde_yaml_ng::from_str("volumes: []").unwrap();

        assert!(managed_settings_violations(&direct, claude, tmp.path()).is_empty());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn managed_settings_unresolvable_source_fails_closed() {
        let data_dir = std::path::Path::new(r"\\fileserver\share");
        let doc = claude_doc_with_volume("/data/foo:/workspace:rw");
        let v = SecurityCheck::check_claude_managed_settings(&doc, data_dir, "p", &unlocked());
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ManagedSettingsMount),
            "an unresolvable expected source must fail closed, got: {v:?}"
        );
    }

    #[test]
    fn hub_policy_mount_variant_renders_expected_code() {
        assert_eq!(SecurityRule::HubPolicyMount.to_string(), "HUB_POLICY_MOUNT",);
    }

    const PINNED_POLICY_ENV: &str = "POLICY_FILE=/policy/policy.json";

    /// Builds a single-service compose doc from short-form volume and env line lists.
    fn service_doc(service: &str, volumes: &[&str], env: &[&str]) -> serde_yaml_ng::Value {
        let mut yaml = format!("services:\n  {service}:\n    image: x\n");
        if !volumes.is_empty() {
            yaml.push_str("    volumes:\n");
            for v in volumes {
                yaml.push_str(&format!("      - {v}\n"));
            }
        }
        if !env.is_empty() {
            yaml.push_str("    environment:\n");
            for e in env {
                yaml.push_str(&format!("      - {e}\n"));
            }
        }
        serde_yaml_ng::from_str(&yaml).unwrap()
    }

    /// Builds an mcp-hub compose doc from short-form volume and env line lists.
    fn hub_doc(volumes: &[&str], env: &[&str]) -> serde_yaml_ng::Value {
        service_doc("mcp-hub", volumes, env)
    }

    fn policy_source(service: &str, project: &str) -> String {
        format!("/run/speedwave-secrets/{project}/{service}/policy")
    }

    fn host_policy_source(data_dir: &std::path::Path, project: &str) -> String {
        to_engine_path(&crate::pii_policy::policy_config_dir_in(data_dir, project)).unwrap()
    }

    fn audit_source(data_dir: &std::path::Path, project: &str) -> String {
        to_engine_path(&crate::audit::audit_dir_in(data_dir, project)).unwrap()
    }

    #[test]
    fn hub_policy_mount_canonical_with_pinned_env_passes() {
        let mount = format!("{}:/policy:ro", policy_source("mcp-hub", "p"));
        let doc = hub_doc(&[&mount], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(v.is_empty(), "correct mount + env must pass, got: {v:?}");
    }

    #[test]
    fn hub_policy_mount_rw_fails() {
        let mount = format!("{}:/policy:rw", policy_source("mcp-hub", "p"));
        let doc = hub_doc(&[&mount], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            ":rw policy mount must fail"
        );
    }

    #[test]
    fn hub_policy_mount_wrong_source_fails() {
        let bad = "/run/speedwave-secrets/p/proxy/policy";
        let mount = format!("{bad}:/policy:ro");
        let doc = hub_doc(&[&mount], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "source outside policies/<project>/ must fail"
        );
    }

    #[test]
    fn hub_policy_mount_missing_fails() {
        let doc = hub_doc(&[], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "missing policy mount must fail (unconditional, unlike managed-settings)"
        );
    }

    #[test]
    fn hub_policy_mount_nested_target_overlay_fails() {
        let canonical = format!("{}:/policy:ro", policy_source("mcp-hub", "p"));
        for overlay in ["/evil:/policy/policy.json:ro", "/evil:/policy/policy.json"] {
            let doc = hub_doc(&[&canonical, overlay], &[PINNED_POLICY_ENV]);
            let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
            assert!(
                v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
                "nested-target overlay '{overlay}' must fail even beside the canonical mount"
            );
        }
    }

    #[test]
    fn hub_policy_mount_map_form_policy_target_fails() {
        let yaml = format!(
            "services:\n  mcp-hub:\n    volumes:\n      - {}:/policy:ro\n      \
             - type: bind\n        source: /evil\n        target: /policy/policy.json\n        \
             read_only: true\n    environment:\n      - {PINNED_POLICY_ENV}\n",
            policy_source("mcp-hub", "p")
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "map-form volume targeting the policy area must fail, not be skipped"
        );
    }

    #[test]
    fn normalize_mount_target_collapses_dot_and_slash_noise() {
        assert_eq!(normalize_mount_target("/policy"), "/policy");
        assert_eq!(normalize_mount_target("//policy"), "/policy");
        assert_eq!(normalize_mount_target("/./policy"), "/policy");
        assert_eq!(normalize_mount_target("/policy/."), "/policy");
        assert_eq!(normalize_mount_target("/policy//sub"), "/policy/sub");
        assert_eq!(normalize_mount_target("/foo/../policy"), "/policy");
        assert_eq!(normalize_mount_target("/policyx"), "/policyx");
        assert_eq!(normalize_mount_target(""), "/");
    }

    #[test]
    fn hub_policy_mount_normalization_dodges_fail() {
        let canonical = format!("{}:/policy:ro", policy_source("mcp-hub", "p"));
        for dodge in ["evil://policy:ro", "evil:/./policy:ro", "evil://policy"] {
            let doc = hub_doc(&[&canonical, dodge], &[PINNED_POLICY_ENV]);
            let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
            assert!(
                v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
                "normalization dodge '{dodge}' must fail even beside the canonical mount"
            );
        }
        let doc = hub_doc(&[&canonical], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(v.is_empty(), "canonical mount must still pass, got: {v:?}");
    }

    #[test]
    fn hub_policy_mount_map_form_normalized_target_fails() {
        let yaml = format!(
            "services:\n  mcp-hub:\n    volumes:\n      - {}:/policy:ro\n      \
             - type: bind\n        source: /evil\n        target: /policy/.\n        \
             read_only: true\n    environment:\n      - {PINNED_POLICY_ENV}\n",
            policy_source("mcp-hub", "p")
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "map-form 'target: /policy/.' must fail after normalization"
        );
    }

    #[test]
    fn hub_policy_mount_repointed_policy_file_env_fails() {
        let mount = format!("{}:/policy:ro", policy_source("mcp-hub", "p"));
        let doc = hub_doc(&[&mount], &["POLICY_FILE=/pol2/policy.json"]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "repointed POLICY_FILE must fail"
        );
    }

    #[test]
    fn hub_policy_mount_missing_policy_file_env_fails() {
        let mount = format!("{}:/policy:ro", policy_source("mcp-hub", "p"));
        let doc = hub_doc(&[&mount], &[]);
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "missing POLICY_FILE env must fail"
        );
    }

    #[test]
    fn hub_policy_mount_map_form_env_repoint_fails() {
        let yaml = format!(
            "services:\n  mcp-hub:\n    volumes:\n      - {}:/policy:ro\n    \
             environment:\n      POLICY_FILE: /pol2/policy.json\n",
            policy_source("mcp-hub", "p")
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::HubPolicyMount),
            "map-form env repoint must fail"
        );
    }

    #[test]
    fn hub_policy_mount_absent_hub_service_is_ok() {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str("services:\n  claude:\n").unwrap();
        let v = SecurityCheck::check_hub_policy_mount(&doc, "p");
        assert!(v.is_empty(), "no mcp-hub service = no violation");
    }

    #[test]
    fn proxy_policy_mount_variant_renders_expected_code() {
        assert_eq!(
            SecurityRule::ProxyPolicyMount.to_string(),
            "PROXY_POLICY_MOUNT",
        );
    }

    #[test]
    fn proxy_policy_mount_canonical_with_pinned_env_passes() {
        let mount = format!("{}:/policy:ro", policy_source("proxy", "p"));
        let doc = service_doc("proxy", &[&mount], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(v.is_empty(), "correct mount + env must pass, got: {v:?}");
    }

    #[test]
    fn proxy_policy_mount_rw_fails() {
        let mount = format!("{}:/policy:rw", policy_source("proxy", "p"));
        let doc = service_doc("proxy", &[&mount], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::ProxyPolicyMount),
            ":rw policy mount on proxy must fail"
        );
    }

    #[test]
    fn proxy_policy_mount_wrong_source_fails() {
        let bad = "/run/speedwave-secrets/p/mcp-hub/policy";
        let mount = format!("{bad}:/policy:ro");
        let doc = service_doc("proxy", &[&mount], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::ProxyPolicyMount),
            "source outside policies/<project>/ must fail"
        );
    }

    #[test]
    fn proxy_policy_mount_missing_fails() {
        let doc = service_doc("proxy", &[], &[PINNED_POLICY_ENV]);
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::ProxyPolicyMount),
            "missing policy mount on proxy must fail (unconditional)"
        );
    }

    #[test]
    fn proxy_policy_mount_nested_target_overlay_fails() {
        let canonical = format!("{}:/policy:ro", policy_source("proxy", "p"));
        let doc = service_doc(
            "proxy",
            &[&canonical, "/evil:/policy/policy.json:ro"],
            &[PINNED_POLICY_ENV],
        );
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::ProxyPolicyMount),
            "nested-target overlay must fail even beside the canonical mount"
        );
    }

    #[test]
    fn proxy_policy_mount_repointed_policy_file_env_fails() {
        let mount = format!("{}:/policy:ro", policy_source("proxy", "p"));
        let doc = service_doc("proxy", &[&mount], &["POLICY_FILE=/pol2/policy.json"]);
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::ProxyPolicyMount),
            "repointed POLICY_FILE on proxy must fail"
        );
    }

    #[test]
    fn proxy_policy_mount_missing_policy_file_env_fails() {
        let mount = format!("{}:/policy:ro", policy_source("proxy", "p"));
        let doc = service_doc("proxy", &[&mount], &[]);
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::ProxyPolicyMount),
            "missing POLICY_FILE env on proxy must fail"
        );
    }

    #[test]
    fn proxy_policy_mount_absent_proxy_service_is_ok() {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str("services:\n  claude:\n").unwrap();
        let v = SecurityCheck::check_proxy_policy_mount(&doc, "p");
        assert!(v.is_empty(), "no proxy service = no violation");
    }

    #[test]
    fn audit_mount_variant_renders_expected_code() {
        assert_eq!(SecurityRule::AuditMount.to_string(), "AUDIT_MOUNT");
    }

    #[test]
    fn audit_mount_canonical_passes_on_proxy_and_hub() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!("{}:/audit:rw", audit_source(data_dir, "p"));
        for service in ["proxy", "mcp-hub"] {
            let doc = service_doc(service, &[&mount], &[]);
            let v = SecurityCheck::check_audit_mount(&doc, data_dir, "p", service);
            assert!(
                v.is_empty(),
                "{service}: correct mount must pass, got: {v:?}"
            );
        }
    }

    #[test]
    fn audit_mount_ro_fails_on_proxy_and_hub() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!("{}:/audit:ro", audit_source(data_dir, "p"));
        for service in ["proxy", "mcp-hub"] {
            let doc = service_doc(service, &[&mount], &[]);
            let v = SecurityCheck::check_audit_mount(&doc, data_dir, "p", service);
            assert!(
                v.iter().any(|x| x.rule == SecurityRule::AuditMount),
                "{service}: :ro audit mount must fail"
            );
        }
    }

    #[test]
    fn audit_mount_wrong_source_fails() {
        let data_dir = std::path::Path::new("/data");
        let bad = to_engine_path(&data_dir.join("policies").join("p")).unwrap();
        let mount = format!("{bad}:/audit:rw");
        let doc = service_doc("proxy", &[&mount], &[]);
        let v = SecurityCheck::check_audit_mount(&doc, data_dir, "p", "proxy");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::AuditMount),
            "source outside audit/<project>/ must fail"
        );
    }

    #[test]
    fn audit_mount_missing_fails() {
        let data_dir = std::path::Path::new("/data");
        let doc = service_doc("mcp-hub", &[], &[]);
        let v = SecurityCheck::check_audit_mount(&doc, data_dir, "p", "mcp-hub");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::AuditMount),
            "missing audit mount must fail (unconditional)"
        );
    }

    #[test]
    fn audit_mount_nested_target_overlay_fails() {
        let data_dir = std::path::Path::new("/data");
        let canonical = format!("{}:/audit:rw", audit_source(data_dir, "p"));
        let doc = service_doc(
            "mcp-hub",
            &[&canonical, "/evil:/audit/audit-hub.jsonl:rw"],
            &[],
        );
        let v = SecurityCheck::check_audit_mount(&doc, data_dir, "p", "mcp-hub");
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::AuditMount),
            "nested-target overlay must fail even beside the canonical mount"
        );
    }

    #[test]
    fn audit_mount_absent_service_is_ok() {
        let data_dir = std::path::Path::new("/data");
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str("services:\n  claude:\n").unwrap();
        let v = SecurityCheck::check_audit_mount(&doc, data_dir, "p", "proxy");
        assert!(v.is_empty(), "no proxy service = no violation");
    }

    #[test]
    fn no_policy_or_audit_mount_claude_variant_renders_expected_code() {
        assert_eq!(
            SecurityRule::NoPolicyOrAuditMountClaude.to_string(),
            "NO_POLICY_OR_AUDIT_MOUNT_CLAUDE",
        );
    }

    #[test]
    fn claude_rejects_policy_dir_mount() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!("{}:/whatever:ro", host_policy_source(data_dir, "p"));
        let doc = service_doc("claude", &[&mount], &[]);
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "claude must never mount the policy directory, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_audit_dir_mount() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!("{}:/whatever:rw", audit_source(data_dir, "p"));
        let doc = service_doc("claude", &[&mount], &[]);
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "claude must never mount the audit directory, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_map_form_policy_dir_mount() {
        let data_dir = std::path::Path::new("/data");
        let yaml = format!(
            "services:\n  claude:\n    volumes:\n      - type: bind\n        source: {}\n        \
             target: /whatever\n",
            host_policy_source(data_dir, "p")
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "map-form policy dir mount on claude must not be skipped, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_map_form_audit_dir_mount() {
        let data_dir = std::path::Path::new("/data");
        let yaml = format!(
            "services:\n  claude:\n    volumes:\n      - type: bind\n        source: {}\n        \
             target: /whatever\n",
            audit_source(data_dir, "p")
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "map-form audit dir mount on claude must not be skipped, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_policy_dir_mount_with_trailing_slash() {
        let data_dir = std::path::Path::new("/data");
        let mount = format!("{}/:/whatever:ro", host_policy_source(data_dir, "p"));
        let doc = service_doc("claude", &[&mount], &[]);
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "a trailing slash on the policy source must not dodge the check, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_policy_dir_mount_with_dot_segment() {
        let data_dir = std::path::Path::new("/data");
        let policies_dir = to_engine_path(&data_dir.join("policies")).unwrap();
        let mount = format!("{policies_dir}/./p:/whatever:ro");
        let doc = service_doc("claude", &[&mount], &[]);
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "a '/./' segment in the policy source must not dodge the check, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_policies_parent_dir_mount() {
        let data_dir = std::path::Path::new("/data");
        let parent = to_engine_path(&data_dir.join("policies")).unwrap();
        let mount = format!("{parent}:/whatever:ro");
        let doc = service_doc("claude", &[&mount], &[]);
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::NoPolicyOrAuditMountClaude),
            "mounting the policies parent dir (all projects' policies) must be a violation, got: {v:?}"
        );
    }

    #[test]
    fn claude_unrelated_mount_passes() {
        let data_dir = std::path::Path::new("/data");
        let doc = service_doc("claude", &["/home/user/project:/workspace:rw"], &[]);
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(v.is_empty(), "unrelated mount must pass, got: {v:?}");
    }

    #[test]
    fn claude_policy_or_audit_mount_absent_claude_service_is_ok() {
        let data_dir = std::path::Path::new("/data");
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str("services:\n  mcp-hub:\n").unwrap();
        let v = SecurityCheck::check_no_policy_or_audit_mount_on_claude(&doc, data_dir, "p");
        assert!(v.is_empty(), "no claude service = no violation");
    }

    #[test]
    fn secret_slot_mount_variant_renders_expected_code() {
        assert_eq!(
            SecurityRule::SecretSlotMount.to_string(),
            "SECRET_SLOT_MOUNT"
        );
    }

    fn slot_doc(service: &str, plugin: bool, volumes: &[&str]) -> serde_yaml_ng::Value {
        let mut yaml = format!("services:\n  {service}:\n    image: x\n");
        if plugin {
            yaml.push_str("    labels:\n      speedwave.plugin-service: \"true\"\n");
        }
        yaml.push_str("    volumes:\n");
        for v in volumes {
            yaml.push_str(&format!("      - {v}\n"));
        }
        serde_yaml_ng::from_str(&yaml).unwrap()
    }

    fn slot_violations(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        SecurityCheck::check_secret_slot_mounts(doc, "p")
    }

    #[test]
    fn secret_slot_mounts_accept_the_canonical_mounts_of_every_container() {
        let claude = slot_doc(
            "claude",
            false,
            &[
                CLAUDE_SECRETS_MOUNT,
                "/proj:/workspace:rw",
                "/host/.speedwave/usage/p/proxy:/usage:ro",
            ],
        );
        let hub = slot_doc(
            "mcp-hub",
            false,
            &[
                "/run/speedwave-secrets/p/mcp-hub/secrets:/secrets:ro",
                "/run/speedwave-secrets/p/mcp-hub/policy:/policy:ro",
                "/host/.speedwave/audit/p:/audit:rw",
            ],
        );
        let proxy = slot_doc(
            "proxy",
            false,
            &[
                "/run/speedwave-secrets/p/proxy/config:/config:ro",
                "/run/speedwave-secrets/p/proxy/tokens:/tokens:ro",
                "/run/speedwave-secrets/p/proxy/policy:/policy:ro",
                "/run/speedwave-secrets/p/proxy/git-github:/git-tokens/github:ro",
                "/run/speedwave-secrets/p/proxy/git-gitlab:/git-tokens/gitlab:ro",
                "/host/.speedwave/usage/p/proxy:/usage:rw",
            ],
        );
        let worker = slot_doc(
            "mcp-slack",
            false,
            &[
                "/run/speedwave-secrets/p/mcp-slack/tokens:/tokens:ro",
                "/run/speedwave-secrets/p/mcp-slack/auth:/run/speedwave/auth:ro",
                "/proj:/workspace:rw",
            ],
        );
        let plugin = slot_doc(
            "mcp-example",
            true,
            &[
                "/run/speedwave-secrets/p/mcp-example/tokens:/tokens:ro",
                "/proj:/workspace:rw",
            ],
        );
        for (label, doc) in [
            ("claude", claude),
            ("hub", hub),
            ("proxy", proxy),
            ("worker", worker),
            ("plugin", plugin),
        ] {
            let v = slot_violations(&doc);
            assert!(
                v.is_empty(),
                "{label}: canonical mounts must pass, got: {v:?}"
            );
        }
    }

    #[test]
    fn secret_slot_mounts_reject_slots_a_container_does_not_own() {
        let cases = [
            (
                "claude",
                false,
                "/run/speedwave-secrets/p/mcp-slack/tokens:/tokens:ro",
            ),
            (
                "mcp-slack",
                false,
                "/run/speedwave-secrets/p/mcp-sharepoint/tokens:/tokens:ro",
            ),
            (
                "mcp-slack",
                false,
                "/run/speedwave-secrets/p/mcp-sharepoint/auth:/run/speedwave/auth:ro",
            ),
            (
                "mcp-example",
                true,
                "/run/speedwave-secrets/p/mcp-slack/auth:/run/speedwave/auth:ro",
            ),
            (
                "mcp-example",
                true,
                "/run/speedwave-secrets/p/mcp-example/auth:/run/speedwave/auth:ro",
            ),
            (
                "mcp-hub",
                false,
                "/run/speedwave-secrets/p/proxy/tokens:/tokens:ro",
            ),
            (
                "proxy",
                false,
                "/run/speedwave-secrets/p/mcp-hub/secrets:/secrets:ro",
            ),
        ];
        for (service, plugin, mount) in cases {
            let doc = slot_doc(service, plugin, &[mount]);
            let v = slot_violations(&doc);
            assert!(
                v.iter()
                    .any(|x| x.rule == SecurityRule::SecretSlotMount && x.container == service),
                "{service} mounting '{mount}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn secret_slot_mounts_reject_read_write_and_modeless_mounts() {
        for mount in [
            "/run/speedwave-secrets/p/mcp-slack/tokens:/tokens:rw",
            "/run/speedwave-secrets/p/mcp-slack/tokens:/tokens",
        ] {
            let doc = slot_doc("mcp-slack", false, &[mount]);
            let v = slot_violations(&doc);
            assert!(
                v.iter().any(|x| x.rule == SecurityRule::SecretSlotMount),
                "'{mount}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn secret_slot_mounts_reject_another_projects_slot_and_wrong_targets() {
        for mount in [
            "/run/speedwave-secrets/other/mcp-slack/tokens:/tokens:ro",
            "/run/speedwave-secrets/p/mcp-slack/tokens:/elsewhere:ro",
            "/run/speedwave-secrets/p/mcp-slack/../mcp-sharepoint/tokens:/tokens:ro",
            "/run/speedwave-secrets/p/mcp-slack:/tokens:ro",
            "/run/speedwave-secrets:/tokens:ro",
        ] {
            let doc = slot_doc("mcp-slack", false, &[mount]);
            let v = slot_violations(&doc);
            assert!(
                v.iter().any(|x| x.rule == SecurityRule::SecretSlotMount),
                "'{mount}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn secret_slot_mounts_reject_a_long_form_volume_from_the_secrets_root() {
        let yaml = "services:\n  mcp-slack:\n    image: x\n    volumes:\n      \
                    - type: bind\n        source: /run/speedwave-secrets/p/mcp-slack/tokens\n        \
                    target: /tokens\n        read_only: true\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let v = slot_violations(&doc);
        assert!(
            v.iter().any(|x| x.rule == SecurityRule::SecretSlotMount),
            "a map-form mount from the secrets root must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn secret_slot_mounts_ignore_a_lookalike_root_and_foreign_sources() {
        let doc = slot_doc(
            "mcp-slack",
            false,
            &[
                "/run/speedwave-secrets-evil/p/mcp-slack/tokens:/tokens:ro",
                "/host/.speedwave/tokens/p/mcp-slack:/other:ro",
                "/proj:/workspace:rw",
            ],
        );
        let v = slot_violations(&doc);
        assert!(v.is_empty(), "not under the secrets root, got: {v:?}");
    }

    #[test]
    fn secret_slot_mounts_skip_services_without_volumes() {
        let doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("services:\n  claude:\n    image: x\n").unwrap();
        assert!(slot_violations(&doc).is_empty());
    }

    #[test]
    fn run_reports_a_worker_slot_mounted_on_claude() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = "services:\n  claude:\n    volumes:\n      \
                   - /run/speedwave-secrets/p/mcp-slack/tokens:/tokens:ro\n";
        let expected = SecurityExpectedPaths::from_raw("/p");
        let v = SecurityCheck::run_with_data_dir(doc, "p", &[], &expected, tmp.path());
        assert!(v
            .iter()
            .any(|x| x.rule == SecurityRule::SecretSlotMount && x.container == "claude"));
    }

    fn slack_doc(volumes: &[&str]) -> serde_yaml_ng::Value {
        service_doc("mcp-slack", volumes, &[])
    }

    const SLACK_TOKENS: &str = "/run/speedwave-secrets/p/mcp-slack/tokens:/tokens:ro";
    const SLACK_AUTH: &str = "/run/speedwave-secrets/p/mcp-slack/auth:/run/speedwave/auth:ro";

    fn slack_violations(volumes: &[&str]) -> Vec<SecurityViolation> {
        let expected = SecurityExpectedPaths::from_raw("/proj");
        SecurityCheck::check_builtin_slack_volumes(&slack_doc(volumes), &expected, "p")
    }

    #[test]
    fn worker_profile_accepts_its_own_tokens_and_auth_slots() {
        let v = slack_violations(&[SLACK_TOKENS, "/proj:/workspace:rw"]);
        assert!(v.is_empty(), "{v:?}");
        let v = slack_violations(&[SLACK_TOKENS, SLACK_AUTH, "/proj:/workspace:rw"]);
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn worker_profile_rejects_tokens_from_another_workers_slot() {
        for tokens in [
            "/run/speedwave-secrets/p/mcp-sharepoint/tokens:/tokens:ro",
            "/run/speedwave-secrets/other/mcp-slack/tokens:/tokens:ro",
            "/host/.speedwave/tokens/p/slack:/tokens:ro",
        ] {
            let v = slack_violations(&[tokens, "/proj:/workspace:rw"]);
            assert!(
                v.iter()
                    .any(|x| x.rule == SecurityRule::SlackTokenPathMismatch),
                "'{tokens}' must be rejected, got: {v:?}"
            );
        }
    }

    #[test]
    fn worker_profile_rejects_a_read_write_or_foreign_auth_slot() {
        let v = slack_violations(&[
            SLACK_TOKENS,
            "/run/speedwave-secrets/p/mcp-slack/auth:/run/speedwave/auth:rw",
            "/proj:/workspace:rw",
        ]);
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::SlackNoExtraVolumes),
            "a :rw auth mount must be rejected, got: {v:?}"
        );
        let v = slack_violations(&[
            SLACK_TOKENS,
            "/run/speedwave-secrets/p/mcp-sharepoint/auth:/run/speedwave/auth:ro",
            "/proj:/workspace:rw",
        ]);
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::SlackTokenPathMismatch),
            "another worker's auth slot must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn hub_secrets_mount_missing_reports_the_secret_slot_rule() {
        let doc = hub_doc(&[], &[]);
        let v = SecurityCheck::check_hub_secrets_mount(&doc, "p");
        assert!(v.iter().all(|x| x.rule == SecurityRule::SecretSlotMount));
        assert!(!v.is_empty());
    }

    #[test]
    fn hub_secrets_mount_canonical_passes() {
        let doc = hub_doc(
            &["/run/speedwave-secrets/p/mcp-hub/secrets:/secrets:ro"],
            &[],
        );
        let v = SecurityCheck::check_hub_secrets_mount(&doc, "p");
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn hub_secrets_mount_fails_when_missing_read_write_or_from_another_slot() {
        for volumes in [
            vec![],
            vec!["/run/speedwave-secrets/p/mcp-hub/secrets:/secrets:rw"],
            vec!["/run/speedwave-secrets/p/mcp-hub/secrets:/secrets"],
            vec!["/run/speedwave-secrets/p/mcp-hub/policy:/secrets:ro"],
            vec!["/run/speedwave-secrets/other/mcp-hub/secrets:/secrets:ro"],
            vec![
                "/run/speedwave-secrets/p/mcp-hub/secrets:/secrets:ro",
                "/evil:/secrets/extra:ro",
            ],
        ] {
            let doc = hub_doc(&volumes, &[]);
            let v = SecurityCheck::check_hub_secrets_mount(&doc, "p");
            assert!(
                v.iter().any(|x| x.rule == SecurityRule::SecretSlotMount),
                "{volumes:?} must fail, got: {v:?}"
            );
        }
    }

    #[test]
    fn hub_secrets_mount_absent_hub_service_is_ok() {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str("services:\n  claude:\n").unwrap();
        assert!(SecurityCheck::check_hub_secrets_mount(&doc, "p").is_empty());
    }

    fn claude_secrets_violations(secrets: &[&str]) -> Vec<SecurityViolation> {
        let data_dir = std::path::Path::new("/host/.speedwave");
        let mut volumes = vec!["/proj:/workspace:rw"];
        volumes.extend_from_slice(secrets);
        let doc = service_doc("claude", &volumes, &[]);
        let expected = SecurityExpectedPaths::from_raw("/proj");
        SecurityCheck::check_claude_workspace_mount(&doc, &expected, data_dir, "p")
    }

    #[test]
    fn claude_requires_exactly_one_read_only_own_secrets_mount() {
        let v = claude_secrets_violations(&[CLAUDE_SECRETS_MOUNT]);
        assert!(v.is_empty(), "{v:?}");

        let v = claude_secrets_violations(&[]);
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("/run/speedwave/secrets mount, found 0")),
            "a missing secrets mount must be rejected, got: {v:?}"
        );

        let v = claude_secrets_violations(&[CLAUDE_SECRETS_MOUNT, CLAUDE_SECRETS_MOUNT]);
        assert!(
            v.iter()
                .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                    && x.message.contains("/run/speedwave/secrets mount, found 2")),
            "a duplicated secrets mount must be rejected, got: {v:?}"
        );
    }

    #[test]
    fn claude_rejects_a_read_write_or_foreign_secrets_mount() {
        for mount in [
            "/run/speedwave-secrets/p/claude/secrets:/run/speedwave/secrets:rw",
            "/run/speedwave-secrets/p/claude/secrets:/run/speedwave/secrets",
            "/run/speedwave-secrets/p/mcp-slack/tokens:/run/speedwave/secrets:ro",
            "/run/speedwave-secrets/other/claude/secrets:/run/speedwave/secrets:ro",
            "/host/.speedwave/claude-secrets/p:/run/speedwave/secrets:ro",
        ] {
            let v = claude_secrets_violations(&[mount]);
            assert!(
                v.iter()
                    .any(|x| x.rule == SecurityRule::ClaudeWorkspaceMount
                        && x.message.contains("own secrets slot")),
                "'{mount}' must be rejected, got: {v:?}"
            );
        }
    }

    fn engine_source_under(data_dir: &std::path::Path, sub: &str) -> String {
        vm_path_join(&to_engine_path(data_dir).unwrap(), sub)
    }

    fn browser_bridge_source(data_dir: &std::path::Path) -> String {
        engine_source_under(data_dir, speedwave_browser_protocol::BRIDGE_LOCK_SUBDIR)
    }

    fn host_form_data_dir() -> &'static std::path::Path {
        if cfg!(target_os = "windows") {
            std::path::Path::new(r"C:\Users\u\.speedwave")
        } else {
            std::path::Path::new("/Users/u/.speedwave")
        }
    }

    fn browser_bridge_violations(doc: &serde_yaml_ng::Value) -> Vec<SecurityViolation> {
        SecurityCheck::check_no_browser_bridge_mount(doc, std::path::Path::new("/data"))
            .into_iter()
            .filter(|x| x.rule == SecurityRule::NoBrowserBridgeMount)
            .collect()
    }

    #[test]
    fn no_browser_bridge_mount_variant_renders_expected_code() {
        assert_eq!(
            SecurityRule::NoBrowserBridgeMount.to_string(),
            "NO_BROWSER_BRIDGE_MOUNT",
        );
    }

    #[test]
    fn claude_rejects_browser_bridge_mount_under_any_target() {
        let source = browser_bridge_source(std::path::Path::new("/data"));
        for target in ["/home/speedwave/.claude/ide", "/workspace", "/x"] {
            let mount = format!("{source}:{target}:ro");
            let doc = service_doc("claude", &[&mount], &[]);
            assert_eq!(browser_bridge_violations(&doc).len(), 1, "{mount}");
        }
    }

    #[test]
    fn worker_rejects_browser_data_mount() {
        let source = engine_source_under(
            std::path::Path::new("/data"),
            speedwave_browser_protocol::BROWSER_SUBDIR,
        );
        let mount = format!("{source}:/tokens:ro");
        let doc = service_doc("mcp-slack", &[&mount], &[]);
        let v = browser_bridge_violations(&doc);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].container, "mcp-slack");
    }

    #[test]
    fn long_form_browser_bridge_mount_is_rejected() {
        let yaml = format!(
            "services:\n  mcp-hub:\n    volumes:\n      - type: bind\n        source: {}\n        \
             target: /secrets\n",
            browser_bridge_source(std::path::Path::new("/data"))
        );
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        assert_eq!(browser_bridge_violations(&doc).len(), 1);
    }

    #[test]
    fn browser_bridge_mount_with_dot_segment_is_rejected() {
        let data = to_engine_path(std::path::Path::new("/data")).unwrap();
        for source in [
            format!("{data}/./browser-bridge"),
            format!("{data}/x/../browser"),
            format!("{data}/browser-bridge/"),
            format!("{data}/browser-bridge/1234.lock"),
        ] {
            let mount = format!("{source}:/x:ro");
            let doc = service_doc("claude", &[&mount], &[]);
            assert_eq!(browser_bridge_violations(&doc).len(), 1, "{mount}");
        }
    }

    #[test]
    fn data_dir_mount_is_rejected_as_an_ancestor_of_the_browser_locks() {
        let data = to_engine_path(std::path::Path::new("/data")).unwrap();
        let mount = format!("{data}:/x:ro");
        let doc = service_doc("proxy", &[&mount], &[]);
        assert_eq!(browser_bridge_violations(&doc).len(), 1);
    }

    #[test]
    fn mount_source_keeps_the_drive_letter_of_a_short_form_source() {
        for (vol, host) in [
            (r"C:\Users\x:/workspace:rw", r"C:\Users\x"),
            ("C:/Users/x:/workspace", "C:/Users/x"),
            ("/host/dir:/tokens:ro", "/host/dir"),
            ("cache-vol", "cache-vol"),
        ] {
            let value = serde_yaml_ng::Value::String(vol.to_string());
            assert_eq!(mount_source(&value).as_deref(), Some(host), "{vol}");
        }
    }

    #[test]
    fn rendered_browser_area_sources_are_rejected_for_a_host_data_dir() {
        let data_dir = host_form_data_dir();
        for sub in [
            speedwave_browser_protocol::BRIDGE_LOCK_SUBDIR,
            speedwave_browser_protocol::BROWSER_SUBDIR,
        ] {
            let source = to_engine_path(&data_dir.join(sub)).unwrap();
            assert!(!source.contains('\\'), "{source}");
            let doc = service_doc("claude", &[&format!("{source}:/x:ro")], &[]);
            let v = SecurityCheck::check_no_browser_bridge_mount(&doc, data_dir);
            assert_eq!(v.len(), 1, "{source}: {v:?}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn host_form_browser_sources_are_rejected_on_windows() {
        let data_dir = host_form_data_dir();
        for mount in [
            r"C:\Users\u\.speedwave\browser-bridge:/x:ro",
            r"c:\Users\u\.speedwave\browser\profile:/x:ro",
            "C:/Users/u/.speedwave/browser-bridge:/x:ro",
            r"\\?\C:\Users\u\.speedwave\browser:/x:ro",
            r"C:\Users\u\.speedwave:/x:ro",
        ] {
            let doc = service_doc("mcp-hub", &[mount], &[]);
            let v = SecurityCheck::check_no_browser_bridge_mount(&doc, data_dir);
            assert_eq!(v.len(), 1, "{mount}: {v:?}");
        }
        let yaml = "services:\n  mcp-hub:\n    volumes:\n      - type: bind\n        \
                    source: 'C:\\Users\\u\\.speedwave\\browser-bridge'\n        target: /x\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let v = SecurityCheck::check_no_browser_bridge_mount(&doc, data_dir);
        assert_eq!(v.len(), 1, "{v:?}");
    }

    #[test]
    fn without_an_engine_data_root_every_bind_source_is_a_violation() {
        let yaml = "services:\n  claude:\n    volumes:\n      - /home/user/project:/workspace\n      \
                    - cache:/cache\n      - type: volume\n        source: cache2\n        target: /c\n      \
                    - type: bind\n        source: /opt/x\n        target: /x\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let v = SecurityCheck::browser_mount_violations(&doc, None);
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v
            .iter()
            .all(|x| x.rule == SecurityRule::NoBrowserBridgeMount
                && x.message.contains("no engine path")));
        let relative = SecurityCheck::check_no_browser_bridge_mount(
            &service_doc("claude", &["/home/user/project:/workspace"], &[]),
            std::path::Path::new("data"),
        );
        assert_eq!(
            relative.len(),
            1,
            "a relative data dir is not compared: {relative:?}"
        );
    }

    #[test]
    fn relative_and_home_relative_bind_sources_are_violations() {
        for mount in [
            "../../browser-bridge:/x:ro",
            "./browser:/x",
            "..:/x",
            ".:/x",
            "~/.speedwave/browser-bridge:/x:ro",
            "~:/x",
        ] {
            let doc = service_doc("mcp-hub", &[mount], &[]);
            let v = browser_bridge_violations(&doc);
            assert_eq!(v.len(), 1, "{mount}: {v:?}");
            assert!(v[0].message.contains("relative"), "{v:?}");
        }
        let yaml = "services:\n  mcp-hub:\n    volumes:\n      - type: bind\n        \
                    source: ../../browser-bridge\n        target: /x\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        assert_eq!(browser_bridge_violations(&doc).len(), 1);
    }

    #[test]
    fn named_volumes_are_not_bind_sources() {
        let yaml = "services:\n  mcp-hub:\n    volumes:\n      - cache:/cache\n      \
                    - browser-bridge:/x:ro\n      - type: volume\n        source: browser\n        \
                    target: /y\n";
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        assert!(browser_bridge_violations(&doc).is_empty());
        for source in ["cache", "browser-bridge", "a_b.c"] {
            assert!(names_a_volume(source), "{source}");
        }
        for source in [
            "",
            ".",
            "./x",
            "../x",
            "/x",
            "~",
            "~/x",
            r"C:\x",
            "c:/x",
            r"\\?\C:\x",
        ] {
            assert!(!names_a_volume(source), "{source}");
        }
    }

    #[test]
    fn browser_areas_are_compared_without_case() {
        let data = to_engine_path(std::path::Path::new("/data")).unwrap();
        for source in [
            format!("{}/Browser-Bridge", data.to_uppercase()),
            format!("{data}/BROWSER/profile"),
            data.to_uppercase(),
        ] {
            let mount = format!("{source}:/x:ro");
            let doc = service_doc("claude", &[&mount], &[]);
            assert_eq!(browser_bridge_violations(&doc).len(), 1, "{mount}");
        }
        let upper = SecurityCheck::browser_mount_violations(
            &service_doc("claude", &["/users/u/.speedwave/browser-bridge:/x"], &[]),
            Some("/Users/U/.Speedwave"),
        );
        assert_eq!(upper.len(), 1, "{upper:?}");
    }

    #[test]
    fn sibling_and_lookalike_mounts_pass_the_browser_rule() {
        let data = to_engine_path(std::path::Path::new("/data")).unwrap();
        for source in [
            format!("{data}/ide-bridge"),
            format!("{data}/browser-bridge-old"),
            format!("{data}/browsers"),
            "/home/user/project".to_string(),
        ] {
            let mount = format!("{source}:/x:ro");
            let doc = service_doc("claude", &[&mount], &[]);
            assert!(browser_bridge_violations(&doc).is_empty(), "{mount}");
        }
    }
}
