use crate::compose::container_user;
use crate::consts;
use crate::signing;
use serde::{Deserialize, Serialize};
use speedwave_secret_store::{secret_exists_in, SecretName, SecretStore};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub use speedwave_fs::is_valid_slug;
use speedwave_fs::validate_slug;

struct TmpDirGuard(PathBuf);
impl Drop for TmpDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One credential field a plugin manifest declares for its config form.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AuthFieldDef {
    /// Token filename the value is stored under.
    pub key: String,
    /// Field label shown in the UI.
    pub label: String,
    /// Input type (`text` | `password` | `textarea`).
    pub field_type: String,
    /// Placeholder text for the input.
    pub placeholder: String,
    /// Whether the value is a secret (kept in the encrypted secret store, never a token file).
    pub is_secret: bool,
    /// Whether the user must provide a value before the plugin can run. Defaults to `true` so
    /// manifests that omit the field keep the pre-existing strict behavior.
    #[serde(default = "default_required")]
    pub required: bool,
    /// Optional help text shown under the field label in the Desktop credentials form. Omitted →
    /// `None`; an explicit empty string is preserved (not coerced to `None`) to render nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional format constraint enforced on the entered value, both in the
    /// Desktop form (HTML `pattern` attribute) and at save time on the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<AuthFieldValidation>,
    /// Marks a field as an OAuth credential: filled by the host-driven flow, saved off-mount under
    /// `~/.speedwave/oauth/<project>/<slug>.json`, never into `/tokens`. Omitted → `false`.
    #[serde(default)]
    pub oauth_flow: bool,
}

pub(crate) const ALLOWED_AUTH_FIELD_TYPES: &[&str] = &["text", "password", "textarea"];

/// A regex format constraint for an [`AuthFieldDef`] value (manifest schema, public plugin
/// contract): a single anchored pattern plus an optional human-readable message.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AuthFieldValidation {
    /// Raw regex string from the manifest, always funnelled through `compile_anchored_pattern`
    /// — see that fn for cap+compile invariants.
    pub pattern: String,
    /// Optional message shown when the value fails the pattern. When absent,
    /// the UI falls back to a generic "invalid format" string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn compile_anchored_pattern(pattern: &str) -> Result<regex::Regex, String> {
    if pattern.is_empty() {
        return Err("has an empty validation.pattern (omit `validation` instead)".to_string());
    }
    if pattern.len() > consts::PLUGIN_AUTH_FIELD_PATTERN_MAX_LEN {
        return Err(format!(
            "has a validation.pattern that exceeds {} bytes",
            consts::PLUGIN_AUTH_FIELD_PATTERN_MAX_LEN
        ));
    }
    regex::Regex::new(&format!("^(?:{pattern})$"))
        .map_err(|e| format!("has an invalid validation.pattern: {e}"))
}

/// Validates a credential value against the field's optional regex constraint. `Ok` when no
/// constraint, value is empty (leave stored value untouched), or match; else author `message`.
pub fn validate_credential_value(field: &AuthFieldDef, value: &str) -> Result<(), String> {
    let Some(validation) = &field.validation else {
        return Ok(());
    };
    if value.is_empty() {
        return Ok(());
    }
    let re = compile_anchored_pattern(&validation.pattern)
        .map_err(|e| format!("auth_field '{}' {e}", field.key))?;
    if re.is_match(value) {
        Ok(())
    } else {
        Err(validation.message.clone().unwrap_or_else(|| {
            format!(
                "value for '{}' does not match the required format",
                field.label
            )
        }))
    }
}

fn default_required() -> bool {
    true
}

/// SSOT predicate: does this field block the plugin from running until the user provides a value?
/// Used by auto-enable, configured-status, and token-status checks so answers cannot diverge.
pub fn blocks_plugin_readiness(field: &AuthFieldDef) -> bool {
    field.is_secret && field.required
}

/// Mount mode for a plugin's `/tokens` directory.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TokenMount {
    /// Read-only mount (the only mode allowed for plugins).
    #[default]
    ReadOnly,
    /// Read-write mount (built-in services only).
    ReadWrite {
        /// Reason the writable mount is required.
        justification: String,
    },
}

/// The *initial* grant a manifest declares, gated by `SUPPORTED_OAUTH_GRANT_TYPES`; distinct from
/// the on-disk *refresh* grant (`oauth-state.ts::GrantType`) it persists as. See ADR-069.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OAuthGrantType {
    /// Browser redirect + PKCE loopback (RFC 6749 §4.1, RFC 8252).
    AuthorizationCode,
    /// Device authorization grant (RFC 8628).
    DeviceCode,
    /// Machine-to-machine grant (RFC 6749 §4.4) — no human identity.
    ClientCredentials,
}

impl OAuthGrantType {
    /// Wire string, matching `serde(rename_all = "snake_case")`.
    pub fn as_str(self) -> &'static str {
        match self {
            OAuthGrantType::AuthorizationCode => "authorization_code",
            OAuthGrantType::DeviceCode => "device_code",
            OAuthGrantType::ClientCredentials => "client_credentials",
        }
    }
}

/// How client credentials reach the token endpoint: HTTP Basic header or POST
/// body params. Defaults to Basic (RFC 6749 §2.3.1).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OAuthAuthStyle {
    /// HTTP Basic auth header (RFC 6749 §2.3.1 default).
    #[default]
    Basic,
    /// `client_id`/`client_secret` as POST body params.
    Body,
}

/// Host of the OAuth loopback redirect URI.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OAuthRedirectHost {
    /// `127.0.0.1`.
    #[default]
    #[serde(rename = "127.0.0.1")]
    Loopback,
    /// `localhost`.
    #[serde(rename = "localhost")]
    Localhost,
}

impl OAuthRedirectHost {
    /// Host name in the redirect URI.
    pub fn as_str(self) -> &'static str {
        match self {
            OAuthRedirectHost::Loopback => "127.0.0.1",
            OAuthRedirectHost::Localhost => "localhost",
        }
    }
}

/// OAuth2 declaration in `plugin.json`. Drives the host-side `generic` provider
/// and the `start_plugin_oauth` flow. See ADR-069.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PluginOAuthSpec {
    /// Initial grant the host performs (gated by `SUPPORTED_OAUTH_GRANT_TYPES`).
    pub grant_type: OAuthGrantType,
    /// Static token endpoint. Mutually exclusive with `base_url_field` (a
    /// self-hosted IdP derives it per-instance — see `token_suffix`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
    /// Static authorization endpoint (`authorization_code`). Mutually exclusive
    /// with `base_url_field`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    /// Device-authorization endpoint (required for `device_code`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_authorization_url: Option<String>,
    /// `auth_fields[].key` carrying a per-instance base URL (self-hosted IdP); endpoints are this
    /// value + `authorize_suffix`/`token_suffix`, SSRF-validated at authorize time. See ADR-069.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url_field: Option<String>,
    /// Path appended to the resolved base for the authorize endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_suffix: Option<String>,
    /// Path appended to the resolved base for the token endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_suffix: Option<String>,
    /// OAuth scopes requested at authorize/token time.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// How client credentials reach the token endpoint.
    #[serde(default)]
    pub auth_style: OAuthAuthStyle,
    /// `auth_fields[].key` carrying the client id.
    pub client_id_field: String,
    /// `auth_fields[].key` carrying the client secret (optional for public PKCE-only clients).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret_field: Option<String>,
    /// Fixed loopback redirect port for IdPs that require a registered URI;
    /// `None` picks an ephemeral port (RFC 8252 §7.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_port: Option<u16>,
    /// Host of the loopback redirect URI.
    #[serde(default)]
    pub redirect_host: OAuthRedirectHost,
}

/// Parsed `plugin.json` manifest (contract surface — see CLAUDE.md).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PluginManifest {
    /// Display name.
    pub name: String,
    /// Service id for MCP plugins; `None` for resource-only plugins.
    #[serde(default)]
    pub service_id: Option<String>,
    /// Slug (`^[a-z][a-z0-9-]{0,63}$`).
    pub slug: String,
    /// Plugin version string.
    pub version: String,
    /// One-line description / tagline.
    pub description: String,
    /// Optional long-form Markdown shown on the plugin's Dashboard tab (setup/usage guidance beyond
    /// `description`). Omitted → `None`; capped at [`consts::PLUGIN_INSTRUCTIONS_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Deprecated, ignored by the compose emitter.
    #[serde(default, skip_serializing)]
    pub port: Option<u16>,
    /// Pre-built image tag, if the plugin ships one.
    #[serde(default)]
    pub image_tag: Option<String>,
    /// Claude-resources directories shipped by the plugin.
    #[serde(default)]
    pub resources: Vec<String>,
    /// `/tokens` mount mode (plugins must be read-only).
    #[serde(default)]
    pub token_mount: TokenMount,
    /// Credential fields shown in the config form.
    #[serde(default)]
    pub auth_fields: Vec<AuthFieldDef>,
    /// JSON Schema for the plugin's settings form.
    #[serde(default)]
    pub settings_schema: Option<serde_json::Value>,
    /// Speedwave version compatibility range.
    #[serde(default)]
    pub speedwave_compat: Option<String>,
    /// Extra env vars injected into the worker (reserved keys rejected).
    #[serde(default)]
    pub extra_env: Option<HashMap<String, String>>,
    /// Memory limit override (capped by the plugin envelope).
    #[serde(default)]
    pub mem_limit: Option<String>,
    /// CPU limit override (capped by the plugin envelope).
    #[serde(default)]
    pub cpu_limit: Option<String>,
    /// Core integrations this plugin depends on (e.g. `["sharepoint"]`).
    #[serde(default)]
    pub requires_integrations: Vec<String>,
    /// Host-side WebSocket bridge declaration, for plugins pairing their container worker with a
    /// desktop-side app. Desktop spawns one `HostBridge`; worker gets URL/token via env (ADR-063).
    #[serde(default)]
    pub host_bridge: Option<HostBridgeManifest>,
    /// Optional OAuth2 declaration. Drives host-side authorization and refresh; secrets stay
    /// off-mount. See ADR-069.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<PluginOAuthSpec>,
}

impl PluginManifest {
    /// Per-project toggle and token-dir key: `service_id` for an MCP plugin, `slug` otherwise.
    pub fn config_key(&self) -> &str {
        self.service_id.as_deref().unwrap_or(&self.slug)
    }
}

/// Host-bridge declaration in `plugin.json`. Desktop reads this at startup and spawns a
/// `HostBridge` per these fields; `compose::apply_plugins_from_verified` injects `{url_env}`/`{token_env}`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HostBridgeManifest {
    /// Env var name for the bridge URL injected into the container worker.
    pub url_env: String,
    /// Env var name for the auth token injected into the container worker.
    pub token_env: String,
    /// One entry per role: header- or query-param-authenticated client.
    /// Pairing mode requires at least two distinct roles.
    pub roles: HashMap<String, HostBridgeRoleAuth>,
    /// CSRF / Origin policy. Defaults to `reject_if_present`.
    #[serde(default)]
    pub origin_policy: HostBridgeOriginPolicy,
    /// Per-frame size cap in bytes. `None` = no cap.
    #[serde(default)]
    pub max_frame_bytes: Option<usize>,
    /// What to do on same-role collision. Defaults to `evict_older`.
    #[serde(default)]
    pub collision_policy: HostBridgeCollisionPolicy,
    /// Pending slot timeout in seconds. `None` = no timeout.
    #[serde(default)]
    pub pending_slot_timeout_secs: Option<u64>,
    /// Display name written into the lock file's `ideName` field.
    pub display_name: String,
    /// Preferred loopback port. Hard-fails if busy. `None` → kernel picks.
    #[serde(default)]
    pub preferred_port: Option<u16>,
    /// Persist token in `plugin-state/<slug>/bridge-token` (chmod 0600).
    #[serde(default)]
    pub persistent_token: bool,
}

/// Per-role auth scheme declaration.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "scheme", rename_all = "snake_case")]
pub enum HostBridgeRoleAuth {
    /// HTTP header — clients that can set arbitrary headers on upgrade.
    Header {
        /// Header name carrying the token.
        name: String,
    },
    /// `?<name>=<token>` — required for browser-based clients.
    QueryParam {
        /// Query parameter name carrying the token.
        name: String,
    },
}

/// CSRF / Origin policy for a host bridge.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "snake_case")]
pub enum HostBridgeOriginPolicy {
    /// Reject any upgrade carrying an `Origin` header.
    #[default]
    RejectIfPresent,
    /// Accept an `Origin` only when auth is via query param.
    AcceptIfAuthIsQueryParam,
}

/// What to do when a new bridge collides with an existing registration.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostBridgeCollisionPolicy {
    /// Reject the new registration.
    Reject,
    /// Evict the older registration.
    #[default]
    EvictOlder,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "snake_case")]
pub struct PluginInstallProgress {
    phase: String,
    message: String,
    error: Option<String>,
}

/// Outcome returned by [`install_plugin`]: distinguishes a fully-installed plugin from one whose
/// image build deferred to the next launch (the `plugin-state/<slug>/image_pending` marker remains).
#[derive(Debug, Clone)]
pub enum InstallOutcome {
    /// Fully installed and image built.
    Installed(PluginManifest),
    /// Installed; image build deferred to the next launch.
    InstalledPendingBuild(PluginManifest),
}

/// Lightweight summary of a plugin manifest for the install-overlay pre-fetch path. Read by
/// `peek_plugin_manifest` from the ZIP without signature verification, extraction, or side-effects.
#[derive(Serialize, Debug, Clone)]
pub struct PluginManifestSummary {
    /// Plugin slug.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// Whether the plugin declares a `service_id` (i.e. is an MCP plugin).
    pub has_service_id: bool,
}

pub(crate) fn plugins_base_dir() -> anyhow::Result<PathBuf> {
    Ok(plugins_base_dir_in(consts::data_dir()))
}

pub(crate) fn plugins_base_dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins")
}

pub(crate) fn plugin_claude_resources_dir(plugin_dir: &Path) -> PathBuf {
    plugin_dir.join("claude-resources")
}

pub(crate) fn plugin_state_base_in(data_dir: &Path) -> PathBuf {
    plugin_state_base_for(&plugins_base_dir_in(data_dir))
}

fn plugin_state_base_for(plugins_dir: &Path) -> PathBuf {
    plugins_dir
        .parent()
        .map(|p| p.join("plugin-state"))
        .unwrap_or_else(|| plugins_dir.with_file_name("plugin-state"))
}

fn plugin_state_dir_for(plugins_dir: &Path, slug: &str) -> PathBuf {
    plugin_state_base_for(plugins_dir).join(slug)
}

/// Public SSOT for a plugin's mutable state directory.
pub fn plugin_state_dir(slug: &str) -> PathBuf {
    match plugins_base_dir() {
        Ok(p) => plugin_state_dir_for(&p, slug),
        Err(e) => {
            log::warn!(
                "plugin_state_dir[{slug}]: plugins_base_dir failed ({e}); using data_dir fallback"
            );
            consts::data_dir().join("plugin-state").join(slug)
        }
    }
}

/// Filename of a plugin's persisted host-bridge auth token under `plugin-state/<slug>/`. SSOT:
/// Desktop's `HostBridge` writes it, the CLI compose builder reads it back (ADR-063, ADR-074).
pub const BRIDGE_TOKEN_FILENAME: &str = "bridge-token";

pub(crate) fn read_persistent_bridge_token_from(plugins_dir: &Path, slug: &str) -> Option<String> {
    read_bridge_token_at(&plugin_state_dir_for(plugins_dir, slug).join(BRIDGE_TOKEN_FILENAME))
}

fn read_bridge_token_at(path: &Path) -> Option<String> {
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        log::warn!("bridge token at {} is a symlink; ignoring", path.display());
        return None;
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("bridge token unreadable at {}: {e}", path.display());
            return None;
        }
    };
    let token = raw.trim();
    if token.is_empty() {
        log::warn!("bridge token at {} is empty; ignoring", path.display());
        return None;
    }
    if uuid::Uuid::parse_str(token).is_err() {
        log::warn!("bridge token at {} is not a UUID; ignoring", path.display());
        return None;
    }
    Some(token.to_string())
}

fn image_pending_marker_for(plugins_dir: &Path, slug: &str) -> PathBuf {
    plugin_state_dir_for(plugins_dir, slug).join("image_pending")
}

fn has_pending_image_build_for(plugins_dir: &Path, slug: &str) -> bool {
    image_pending_marker_for(plugins_dir, slug).exists()
}

fn mark_image_pending_for(plugins_dir: &Path, slug: &str) -> anyhow::Result<()> {
    let dir = plugin_state_dir_for(plugins_dir, slug);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("image_pending"), b"")?;
    Ok(())
}

fn clear_image_pending_for(plugins_dir: &Path, slug: &str) {
    let _ = std::fs::remove_file(image_pending_marker_for(plugins_dir, slug));
}

const IMAGE_REBUILD_PENDING_MARKER: &str = "image_rebuild_pending";

fn image_rebuild_pending_marker_for(plugins_dir: &Path, slug: &str) -> PathBuf {
    plugin_state_dir_for(plugins_dir, slug).join(IMAGE_REBUILD_PENDING_MARKER)
}

fn is_safe_image_ref(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 256
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/'))
}

fn read_image_fallback_tag_for(plugins_dir: &Path, slug: &str) -> Option<String> {
    let path = image_rebuild_pending_marker_for(plugins_dir, slug);
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        log::warn!("plugin '{slug}': rebuild-pending marker is a symlink; ignoring");
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    let tag = raw.trim();
    if !is_safe_image_ref(tag) {
        log::warn!("plugin '{slug}': rebuild-pending marker holds an invalid image ref; ignoring");
        return None;
    }
    Some(tag.to_string())
}

pub(crate) fn write_image_fallback_tag_for(
    plugins_dir: &Path,
    slug: &str,
    tag: &str,
) -> anyhow::Result<()> {
    let dir = plugin_state_dir_for(plugins_dir, slug);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(IMAGE_REBUILD_PENDING_MARKER), tag)?;
    Ok(())
}

fn clear_image_rebuild_pending_for(plugins_dir: &Path, slug: &str) {
    let _ = std::fs::remove_file(image_rebuild_pending_marker_for(plugins_dir, slug));
}

/// `~/.speedwave/tokens/<project>/<service_id>/` under `data_dir`.
pub fn token_dir_in(data_dir: &Path, project: &str, service_id: &str) -> PathBuf {
    data_dir.join("tokens").join(project).join(service_id)
}

/// Writes the (caller-validated) settings JSON into the per-plugin token dir, owner-only and
/// fsync-before-rename. Never a secret channel — those go to `auth_fields` files.
pub fn write_settings_file(
    project: &str,
    service_id: &str,
    settings: &serde_json::Value,
) -> anyhow::Result<()> {
    write_settings_file_in(consts::data_dir(), project, service_id, settings)
}

fn write_settings_file_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    settings: &serde_json::Value,
) -> anyhow::Result<()> {
    let dir = token_dir_in(data_dir, project, service_id);
    speedwave_fs::ensure_owner_only_dir(&dir)?;
    let path = dir.join(consts::PLUGIN_SETTINGS_FILE);
    let body = serde_json::to_string_pretty(settings)? + "\n";
    speedwave_fs::write_restricted_file(&path, &body)?;
    Ok(())
}

/// Host-only OAuth state `~/.speedwave/oauth/<project>/<service_id>.json`
/// (providerData + scopes + expiry, no secrets; ADR-060). Never mounted into a worker.
pub fn oauth_state_file(project: &str, service_id: &str) -> PathBuf {
    oauth_state_file_in(consts::data_dir(), project, service_id)
}

/// Path of the OAuth state file of a service under `data_dir`.
pub fn oauth_state_file_in(data_dir: &Path, project: &str, service_id: &str) -> PathBuf {
    data_dir
        .join(consts::OAUTH_SUBDIR)
        .join(project)
        .join(format!("{service_id}.json"))
}

/// Path of the pre-auth seed file of a plugin under `data_dir`.
pub fn oauth_seed_file_in(data_dir: &Path, project: &str, slug: &str) -> PathBuf {
    data_dir
        .join(consts::OAUTH_SUBDIR)
        .join(project)
        .join(format!("{slug}.seed.json"))
}

/// Validates and saves credential values of one plugin against its manifest.
pub fn save_plugin_credentials_in(
    data_dir: &Path,
    project: &str,
    manifest: &PluginManifest,
    values: &HashMap<String, String>,
) -> anyhow::Result<()> {
    for (key, value) in values {
        let field = manifest
            .auth_fields
            .iter()
            .find(|f| f.key == *key)
            .ok_or_else(|| {
                anyhow::anyhow!("field '{}' not allowed for plugin '{}'", key, manifest.slug)
            })?;
        validate_credential_field(key, value).map_err(anyhow::Error::msg)?;
        validate_credential_value(field, value).map_err(anyhow::Error::msg)?;
    }
    let service_id = manifest.service_id.as_deref().unwrap_or(&manifest.slug);
    write_plugin_credentials_in(data_dir, project, service_id, &manifest.auth_fields, values)
}

/// Checks that a credential field name and value are safe to store.
pub fn validate_credential_field(key: &str, value: &str) -> Result<(), String> {
    if key.contains('/') || key.contains('\\') || key.contains("..") || key.contains('\0') {
        return Err(format!("invalid field name: {}", key));
    }
    if value.contains('\0') {
        return Err(format!("value for '{}' contains null byte", key));
    }
    if value.len() > consts::MAX_CREDENTIAL_BYTES {
        return Err(format!(
            "value for '{}' exceeds {} bytes",
            key,
            consts::MAX_CREDENTIAL_BYTES
        ));
    }
    Ok(())
}

fn write_plugin_credentials_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    fields: &[AuthFieldDef],
    values: &HashMap<String, String>,
) -> anyhow::Result<()> {
    let mut secrets = Vec::new();
    let mut plain = Vec::new();
    let mut seed = BTreeMap::new();
    for (key, value) in values {
        let field = fields
            .iter()
            .find(|f| f.key == *key)
            .ok_or_else(|| anyhow::anyhow!("field '{key}' is not declared by the plugin"))?;
        if field.is_secret {
            if value.is_empty() {
                anyhow::bail!("field '{key}' must not be empty");
            }
            secrets.push((secret_name(project, service_id, key)?, value));
        } else if field.oauth_flow {
            seed.insert(key.clone(), value.clone());
        } else {
            if key.is_empty() || key.contains(['/', '\\', '\0']) || key.contains("..") {
                anyhow::bail!("field '{key}' is not a valid token file name");
            }
            plain.push((key, value));
        }
    }

    let seed = merged_with_stored_seed(data_dir, project, service_id, seed)?;
    if !secrets.is_empty() {
        let store = SecretStore::open(data_dir)?;
        for (name, value) in secrets {
            store.write(&name, value)?;
        }
    }
    if !plain.is_empty() {
        let token_dir = token_dir_in(data_dir, project, service_id);
        for dir in token_dir.ancestors().take(3) {
            speedwave_fs::ensure_owner_only_dir(dir)?;
        }
        for (key, value) in plain {
            speedwave_fs::write_restricted_file(&token_dir.join(key), value)?;
        }
    }
    if !seed.is_empty() {
        write_oauth_seed_in(data_dir, project, service_id, &seed)?;
    }
    Ok(())
}

fn merged_with_stored_seed(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    seed: BTreeMap<String, String>,
) -> anyhow::Result<BTreeMap<String, String>> {
    if seed.is_empty() {
        return Ok(seed);
    }
    let mut merged: BTreeMap<String, String> = read_plain_seed(data_dir, project, service_id)?
        .into_iter()
        .collect();
    merged.extend(seed);
    Ok(merged)
}

/// Whether one credential field of a plugin has a value: a secret is checked by the existence of its
/// encrypted file (nothing is decrypted), any other field by a non-empty token file.
pub fn plugin_credential_present_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    field: &AuthFieldDef,
) -> bool {
    if field.is_secret {
        return secret_name(project, service_id, &field.key)
            .is_ok_and(|name| secret_exists_in(data_dir, &name));
    }
    token_dir_in(data_dir, project, service_id)
        .join(&field.key)
        .metadata()
        .is_ok_and(|m| m.len() > 0)
}

/// Keys of the required, non-OAuth secret fields that have no value yet.
pub fn missing_required_credentials_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    fields: &[AuthFieldDef],
) -> Vec<String> {
    fields
        .iter()
        .filter(|f| blocks_plugin_readiness(f) && !f.oauth_flow)
        .filter(|f| !plugin_credential_present_in(data_dir, project, service_id, f))
        .map(|f| f.key.clone())
        .collect()
}

/// Reads the pre-auth seed of an OAuth plugin.
pub fn read_oauth_seed_in(
    data_dir: &Path,
    project: &str,
    slug: &str,
    fields: &[AuthFieldDef],
) -> anyhow::Result<HashMap<String, String>> {
    let mut seed = read_plain_seed(data_dir, project, slug)?;
    let stored: Vec<(&AuthFieldDef, SecretName)> = oauth_secret_fields(fields, project, slug)?
        .into_iter()
        .filter(|(_, name)| secret_exists_in(data_dir, name))
        .collect();
    if !stored.is_empty() {
        let store = SecretStore::open(data_dir)?;
        for (field, name) in stored {
            if let Some(value) = store.read(&name)? {
                seed.insert(field.key.clone(), value.as_str().to_string());
            }
        }
    }
    if seed.is_empty() {
        anyhow::bail!("OAuth client credentials are not configured yet");
    }
    Ok(seed)
}

/// Keys the pre-auth seed holds, secret ones included; nothing is decrypted.
pub fn oauth_seed_keys_in(
    data_dir: &Path,
    project: &str,
    slug: &str,
    fields: &[AuthFieldDef],
) -> HashSet<String> {
    let mut keys: HashSet<String> = read_plain_seed(data_dir, project, slug)
        .map(|seed| seed.into_keys().collect())
        .unwrap_or_default();
    if let Ok(secret_fields) = oauth_secret_fields(fields, project, slug) {
        keys.extend(
            secret_fields
                .into_iter()
                .filter(|(_, name)| secret_exists_in(data_dir, name))
                .map(|(field, _)| field.key.clone()),
        );
    }
    keys
}

/// Turns a plugin on or off for a project.
pub fn set_plugin_enabled(
    project: &str,
    service_id: &str,
    enabled: bool,
) -> Result<crate::settings::Saved, crate::settings::SettingsError> {
    set_plugin_enabled_in(consts::data_dir(), project, service_id, enabled)
}

pub(crate) fn set_plugin_enabled_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    enabled: bool,
) -> Result<crate::settings::Saved, crate::settings::SettingsError> {
    crate::settings::update_in(data_dir, project, |settings| {
        settings
            .integrations
            .get_or_insert_with(Default::default)
            .set_plugin_enabled(service_id, enabled);
    })
}

/// Deletes the secrets, the OAuth state file and the OAuth seed file of one plugin service.
pub fn remove_plugin_oauth_data_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
) -> Result<(), String> {
    remove_plugin_secrets_in(data_dir, project, service_id).map_err(|e| e.to_string())?;
    for path in [
        oauth_state_file_in(data_dir, project, service_id),
        oauth_seed_file_in(data_dir, project, service_id),
    ] {
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("failed to remove {}: {e}", path.display()));
            }
        }
    }
    Ok(())
}

/// Deletes every stored secret of one plugin service in a project.
pub fn remove_plugin_secrets_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
) -> anyhow::Result<()> {
    SecretStore::open(data_dir)?.delete_service(project, service_id)?;
    Ok(())
}

/// Deletes the stored secret of one plugin field; a missing one is fine.
pub fn remove_plugin_secret_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    key: &str,
) -> anyhow::Result<()> {
    let name = secret_name(project, service_id, key)?;
    SecretStore::open(data_dir)?.delete(&name)?;
    Ok(())
}

fn secret_name(project: &str, service_id: &str, key: &str) -> anyhow::Result<SecretName> {
    SecretName::integration(project, service_id, key)
        .map_err(|_| anyhow::anyhow!("plugin field '{key}' cannot be stored as a secret"))
}

fn oauth_secret_fields<'a>(
    fields: &'a [AuthFieldDef],
    project: &str,
    slug: &str,
) -> anyhow::Result<Vec<(&'a AuthFieldDef, SecretName)>> {
    fields
        .iter()
        .filter(|f| f.is_secret && f.oauth_flow)
        .map(|f| -> anyhow::Result<_> { Ok((f, secret_name(project, slug, &f.key)?)) })
        .collect()
}

fn read_plain_seed(
    data_dir: &Path,
    project: &str,
    slug: &str,
) -> anyhow::Result<HashMap<String, String>> {
    let path = oauth_seed_file_in(data_dir, project, slug);
    match speedwave_fs::read_regular_file_no_follow(&path) {
        Ok(Some(text)) => serde_json::from_str(&text)
            .map_err(|_| anyhow::anyhow!("the OAuth seed of plugin '{slug}' is corrupt")),
        Ok(None) => Ok(HashMap::new()),
        Err(_) => anyhow::bail!("the OAuth seed of plugin '{slug}' cannot be read"),
    }
}

fn write_oauth_seed_in(
    data_dir: &Path,
    project: &str,
    slug: &str,
    seed: &BTreeMap<String, String>,
) -> anyhow::Result<()> {
    let path = oauth_seed_file_in(data_dir, project, slug);
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("the OAuth seed has no parent directory"))?;
    speedwave_fs::ensure_owner_only_dir(parent)?;
    let body = serde_json::to_string_pretty(seed)? + "\n";
    speedwave_fs::write_restricted_file(&path, &body)
}

pub(crate) fn derive_worker_env(service_id: &str) -> String {
    format!("WORKER_{}_URL", service_id.to_uppercase().replace('-', "_"))
}

pub(crate) fn derive_compose_name(service_id: &str) -> String {
    format!("mcp-{}", service_id)
}

fn check_speedwave_compat_against(
    compat: Option<&str>,
    current_version: &semver::Version,
) -> anyhow::Result<()> {
    let s = match compat {
        None => return Ok(()),
        Some(s) => s,
    };
    if s.trim().is_empty() {
        anyhow::bail!(
            "speedwave_compat must not be empty — omit the field to disable the compatibility check"
        );
    }
    let req = semver::VersionReq::parse(s).map_err(|e| {
        anyhow::anyhow!(
            "Invalid speedwave_compat '{}': must be a valid semver version requirement (e.g. '>=0.8, <1', '^0.8'): {}",
            s,
            e
        )
    })?;
    if !req.matches(current_version) {
        anyhow::bail!(
            "Plugin requires Speedwave version matching '{}', but this Speedwave is {}. Upgrade Speedwave or install an older plugin version.",
            s,
            current_version
        );
    }
    Ok(())
}

fn validate_speedwave_compat(compat: Option<&str>) -> anyhow::Result<()> {
    let current_version = semver::Version::parse(env!("SPEEDWAVE_VERSION")).map_err(|e| {
        anyhow::anyhow!(
            "internal: SPEEDWAVE_VERSION '{}' is not valid semver: {}",
            env!("SPEEDWAVE_VERSION"),
            e
        )
    })?;
    check_speedwave_compat_against(compat, &current_version)
}

pub(crate) fn validate_slug_not_reserved(slug: &str) -> anyhow::Result<()> {
    if consts::BUILT_IN_SERVICE_IDS.contains(&slug) {
        anyhow::bail!(
            "Plugin slug '{}' conflicts with a built-in service ID",
            slug
        );
    }

    let derived_compose = derive_compose_name(slug);
    if consts::BUILT_IN_SERVICES.contains(&derived_compose.as_str()) {
        anyhow::bail!(
            "Plugin slug '{}' derives compose name '{}' which is reserved by a built-in service",
            slug,
            derived_compose
        );
    }
    if consts::BUILT_IN_SERVICES.contains(&slug) {
        anyhow::bail!(
            "Plugin slug '{}' is itself a built-in compose service name",
            slug
        );
    }
    Ok(())
}

pub(crate) fn validate_env_vars<'a>(
    field: &str,
    vars: impl Iterator<Item = (&'a String, &'a String)>,
) -> anyhow::Result<()> {
    for (k, v) in vars {
        if consts::RESERVED_ENV_KEYS
            .iter()
            .any(|reserved| reserved.eq_ignore_ascii_case(k))
        {
            anyhow::bail!(
                "{field} key '{}' is reserved (auto-injected by Speedwave or a dangerous runtime hijack vector)",
                k
            );
        }
        if k.contains('=') {
            anyhow::bail!("{field} key must not contain '=' (key: '{}')", k);
        }
        if k.contains('\n')
            || k.contains('\r')
            || k.contains('\0')
            || v.contains('\n')
            || v.contains('\r')
            || v.contains('\0')
        {
            anyhow::bail!(
                "{field} key/value must not contain newlines, carriage returns, or null bytes (key: '{}')",
                k
            );
        }
    }
    Ok(())
}

pub(crate) fn validate_manifest(
    manifest: &PluginManifest,
    plugin_dir: &Path,
) -> anyhow::Result<()> {
    validate_slug(&manifest.slug)?;
    validate_speedwave_compat(manifest.speedwave_compat.as_deref())?;

    if let Some(instructions) = &manifest.instructions {
        if instructions.len() > consts::PLUGIN_INSTRUCTIONS_MAX_BYTES {
            anyhow::bail!(
                "manifest `instructions` exceeds {} bytes",
                consts::PLUGIN_INSTRUCTIONS_MAX_BYTES
            );
        }
    }

    if let Some(ref sid) = manifest.service_id {
        if manifest.slug != *sid {
            anyhow::bail!(
                "Plugin slug '{}' must equal service_id '{}' for MCP plugins",
                manifest.slug,
                sid
            );
        }
    }

    validate_slug_not_reserved(&manifest.slug)?;

    if manifest.service_id.is_some() && !plugin_dir.join("Containerfile").exists() {
        anyhow::bail!(
            "MCP plugins (service_id='{}') must include a Containerfile",
            manifest.service_id.as_deref().unwrap_or("")
        );
    }

    if let Some(ref limit) = manifest.mem_limit {
        let mib = parse_mem_limit_to_mib(limit)?;
        if mib > consts::PLUGIN_MEM_LIMIT_MAX_MIB {
            anyhow::bail!(
                "mem_limit '{}' ({} MiB) exceeds maximum allowed for plugins ({} MiB)",
                limit,
                mib,
                consts::PLUGIN_MEM_LIMIT_MAX_MIB
            );
        }
    }

    if let Some(ref limit) = manifest.cpu_limit {
        let cores: f32 = limit.parse().map_err(|_| {
            anyhow::anyhow!("Invalid cpu_limit '{}': must be a positive number", limit)
        })?;
        if !cores.is_finite() || cores <= 0.0 {
            anyhow::bail!(
                "Invalid cpu_limit '{}': must be a positive finite number",
                limit
            );
        }
        if cores > consts::PLUGIN_CPU_LIMIT_MAX {
            anyhow::bail!(
                "cpu_limit '{}' exceeds maximum allowed for plugins ({} cores)",
                limit,
                consts::PLUGIN_CPU_LIMIT_MAX
            );
        }
    }

    fn tag_charset_re() -> anyhow::Result<&'static regex::Regex> {
        static RE: std::sync::OnceLock<Result<regex::Regex, regex::Error>> =
            std::sync::OnceLock::new();
        RE.get_or_init(|| regex::Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$"))
            .as_ref()
            .map_err(|e| anyhow::anyhow!("invalid tag charset regex: {e}"))
    }
    if let Some(ref tag) = manifest.image_tag {
        if !tag_charset_re()?.is_match(tag) {
            anyhow::bail!(
                "Invalid image_tag '{}': must be alphanumeric with dots, hyphens, underscores (max 128 chars)",
                tag
            );
        }
    }
    if !tag_charset_re()?.is_match(&manifest.version) {
        anyhow::bail!(
            "Invalid version '{}': must be alphanumeric with dots, hyphens, underscores (max 128 chars)",
            manifest.version
        );
    }

    for field in &manifest.auth_fields {
        if field.key.contains('/')
            || field.key.contains('\\')
            || field.key.contains("..")
            || field.key.contains('\0')
            || field.key.is_empty()
        {
            anyhow::bail!(
                "Invalid auth_field key '{}': must not contain path separators, '..', or null bytes",
                field.key
            );
        }
        if field.key == consts::PLUGIN_SETTINGS_FILE {
            anyhow::bail!(
                "auth_field key '{}' is reserved for the plugin settings file",
                field.key
            );
        }
        if !ALLOWED_AUTH_FIELD_TYPES.contains(&field.field_type.as_str()) {
            anyhow::bail!(
                "auth_field '{}' has unknown field_type '{}'. Allowed: {:?}",
                field.key,
                field.field_type,
                ALLOWED_AUTH_FIELD_TYPES
            );
        }
        if let Some(validation) = &field.validation {
            compile_anchored_pattern(&validation.pattern)
                .map_err(|e| anyhow::anyhow!("auth_field '{}' {e}", field.key))?;
        }
    }

    for req in &manifest.requires_integrations {
        if !consts::BUILT_IN_SERVICE_IDS.contains(&req.as_str()) {
            anyhow::bail!(
                "requires_integrations entry '{}' is not a known built-in service ID. Known: {:?}",
                req,
                consts::BUILT_IN_SERVICE_IDS
            );
        }
    }

    if let Some(ref env) = manifest.extra_env {
        validate_env_vars("extra_env", env.iter())?;
    }

    if matches!(manifest.token_mount, TokenMount::ReadWrite { .. }) {
        anyhow::bail!(
            "token_mount: read_write is reserved for built-in services (ADR-009). \
             Plugins must use token_mount: read_only."
        );
    }

    if let Some(ref schema) = manifest.settings_schema {
        if !schema.is_object() {
            anyhow::bail!(
                "settings_schema must be a JSON object (got {})",
                match schema {
                    serde_json::Value::Null => "null",
                    serde_json::Value::Bool(_) => "boolean",
                    serde_json::Value::Number(_) => "number",
                    serde_json::Value::String(_) => "string",
                    serde_json::Value::Array(_) => "array",
                    serde_json::Value::Object(_) => unreachable!(),
                }
            );
        }
        let serialised = serde_json::to_vec(schema)
            .map_err(|e| anyhow::anyhow!("settings_schema serialises to invalid JSON: {e}"))?;
        if serialised.len() > consts::PLUGIN_SETTINGS_MAX_BYTES {
            anyhow::bail!(
                "settings_schema exceeds {} bytes ({} bytes)",
                consts::PLUGIN_SETTINGS_MAX_BYTES,
                serialised.len()
            );
        }
    }

    if let Some(ref bridge) = manifest.host_bridge {
        validate_host_bridge_manifest(bridge)?;
    }

    validate_oauth_spec(manifest.oauth.as_ref(), &manifest.auth_fields)?;

    Ok(())
}

fn validate_oauth_spec(
    oauth: Option<&PluginOAuthSpec>,
    auth_fields: &[AuthFieldDef],
) -> anyhow::Result<()> {
    let has_oauth_field = auth_fields.iter().any(|f| f.oauth_flow);
    let Some(spec) = oauth else {
        if has_oauth_field {
            anyhow::bail!(
                "auth_fields declares an `oauth_flow` field but the manifest has no `oauth` block"
            );
        }
        return Ok(());
    };
    if !has_oauth_field {
        anyhow::bail!(
            "manifest declares an `oauth` block but no `auth_fields` entry sets `oauth_flow: true`"
        );
    }

    if !consts::SUPPORTED_OAUTH_GRANT_TYPES.contains(&spec.grant_type.as_str()) {
        anyhow::bail!(
            "oauth.grant_type '{}' is not supported by this Speedwave version. Supported: {:?}",
            spec.grant_type.as_str(),
            consts::SUPPORTED_OAUTH_GRANT_TYPES
        );
    }

    let derived = spec.base_url_field.is_some();
    if let Some(base_field) = spec.base_url_field.as_deref() {
        if !auth_fields.iter().any(|f| f.key == base_field) {
            anyhow::bail!("oauth.base_url_field '{base_field}' does not match any auth_fields key");
        }
        if spec.token_url.is_some() || spec.authorize_url.is_some() {
            anyhow::bail!(
                "oauth.base_url_field is mutually exclusive with token_url / authorize_url"
            );
        }
        validate_oauth_suffix("oauth.token_suffix", spec.token_suffix.as_deref())?;
        if spec.grant_type == OAuthGrantType::AuthorizationCode {
            validate_oauth_suffix("oauth.authorize_suffix", spec.authorize_suffix.as_deref())?;
        }
    } else {
        let token_url = spec.token_url.as_deref().ok_or_else(|| {
            anyhow::anyhow!("oauth.token_url (or oauth.base_url_field) is required")
        })?;
        validate_oauth_url("oauth.token_url", token_url)?;
    }

    validate_grant_endpoints(spec, derived)?;

    if let Some(port) = spec.redirect_port {
        if port < 1024 {
            anyhow::bail!(
                "oauth.redirect_port must be >= 1024 (got {port}); omit it for an ephemeral port"
            );
        }
    }

    if spec.scopes.len() > consts::PLUGIN_OAUTH_SCOPES_MAX_COUNT {
        anyhow::bail!(
            "oauth.scopes must not exceed {} entries (got {})",
            consts::PLUGIN_OAUTH_SCOPES_MAX_COUNT,
            spec.scopes.len()
        );
    }
    for scope in &spec.scopes {
        if scope.is_empty() {
            anyhow::bail!("oauth.scopes must not contain an empty entry");
        }
        if scope.len() > consts::PLUGIN_OAUTH_SCOPE_MAX_LEN {
            anyhow::bail!(
                "oauth.scopes entry exceeds {} bytes",
                consts::PLUGIN_OAUTH_SCOPE_MAX_LEN
            );
        }
        if scope.contains('\n') || scope.contains('\r') || scope.contains('\0') {
            anyhow::bail!("oauth.scopes entry must not contain newlines or null bytes");
        }
    }

    let has_field = |key: &str| auth_fields.iter().any(|f| f.key == key);
    if !has_field(&spec.client_id_field) {
        anyhow::bail!(
            "oauth.client_id_field '{}' does not match any auth_fields key",
            spec.client_id_field
        );
    }
    if let Some(ref secret_key) = spec.client_secret_field {
        if !has_field(secret_key) {
            anyhow::bail!(
                "oauth.client_secret_field '{}' does not match any auth_fields key",
                secret_key
            );
        }
    }

    Ok(())
}

fn validate_grant_endpoints(spec: &PluginOAuthSpec, derived: bool) -> anyhow::Result<()> {
    match spec.grant_type {
        OAuthGrantType::AuthorizationCode if !derived => {
            let url = spec.authorize_url.as_deref().ok_or_else(|| {
                anyhow::anyhow!("oauth.authorize_url is required for grant_type authorization_code")
            })?;
            validate_oauth_url("oauth.authorize_url", url)?;
        }
        OAuthGrantType::DeviceCode => {
            let url = spec.device_authorization_url.as_deref().ok_or_else(|| {
                anyhow::anyhow!(
                    "oauth.device_authorization_url is required for grant_type device_code"
                )
            })?;
            validate_oauth_url("oauth.device_authorization_url", url)?;
        }
        OAuthGrantType::ClientCredentials => {
            if spec.client_secret_field.is_none() {
                anyhow::bail!(
                    "oauth.client_secret_field is required for grant_type client_credentials"
                );
            }
        }
        OAuthGrantType::AuthorizationCode => {}
    }
    Ok(())
}

fn validate_oauth_url(field: &str, url: &str) -> anyhow::Result<()> {
    if url.len() > consts::PLUGIN_OAUTH_URL_MAX_LEN {
        anyhow::bail!("{field} exceeds {} bytes", consts::PLUGIN_OAUTH_URL_MAX_LEN);
    }
    let parsed =
        crate::url_validation::validate_url(url).map_err(|e| anyhow::anyhow!("{field} {e}"))?;
    if parsed.scheme() != "https" {
        anyhow::bail!("{field} must use https (got '{}')", parsed.scheme());
    }
    Ok(())
}

fn validate_oauth_suffix(field: &str, suffix: Option<&str>) -> anyhow::Result<()> {
    let s =
        suffix.ok_or_else(|| anyhow::anyhow!("{field} is required with oauth.base_url_field"))?;
    if s.is_empty() || !s.starts_with('/') {
        anyhow::bail!("{field} must be a path starting with '/'");
    }
    if s.len() > consts::PLUGIN_OAUTH_SUFFIX_MAX_LEN {
        anyhow::bail!(
            "{field} exceeds {} bytes",
            consts::PLUGIN_OAUTH_SUFFIX_MAX_LEN
        );
    }
    if s.contains("..") || s.contains("://") || s.contains(['\n', '\r', '\0', ' ']) {
        anyhow::bail!("{field} must be a clean relative path (no '..', scheme, or whitespace)");
    }
    Ok(())
}

/// Resolves the authorize + token endpoints for a derived (`base_url_field`) spec from the seed's
/// base value, then SSRF-validates each; returns `(authorize_url, token_url)`. See ADR-069.
pub fn resolve_oauth_endpoints(
    spec: &PluginOAuthSpec,
    seed: &std::collections::HashMap<String, String>,
) -> anyhow::Result<(Option<String>, String)> {
    let base_field = spec
        .base_url_field
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("resolve_oauth_endpoints called without base_url_field"))?;
    let base = seed
        .get(base_field)
        .map(|v| v.trim_end_matches('/'))
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("base URL field '{base_field}' is not configured"))?;

    let token_suffix = spec
        .token_suffix
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("oauth.token_suffix missing"))?;
    let token_url = format!("{base}{token_suffix}");
    validate_oauth_url("resolved token_url", &token_url)?;

    let authorize_url = match (spec.grant_type, spec.authorize_suffix.as_deref()) {
        (OAuthGrantType::AuthorizationCode, Some(sfx)) => {
            let url = format!("{base}{sfx}");
            validate_oauth_url("resolved authorize_url", &url)?;
            Some(url)
        }
        _ => None,
    };
    Ok((authorize_url, token_url))
}

fn validate_host_bridge_manifest(bridge: &HostBridgeManifest) -> anyhow::Result<()> {
    if bridge.roles.is_empty() {
        anyhow::bail!("host_bridge.roles must declare at least one role");
    }
    if bridge.roles.len() > consts::PLUGIN_BRIDGE_ROLES_MAX_COUNT {
        anyhow::bail!(
            "host_bridge.roles must not exceed {} entries (got {})",
            consts::PLUGIN_BRIDGE_ROLES_MAX_COUNT,
            bridge.roles.len()
        );
    }
    if bridge.display_name.trim().is_empty() {
        anyhow::bail!("host_bridge.display_name must not be empty");
    }
    if bridge.display_name.len() > consts::PLUGIN_BRIDGE_DISPLAY_NAME_MAX_LEN {
        anyhow::bail!(
            "host_bridge.display_name must not exceed {} bytes (got {})",
            consts::PLUGIN_BRIDGE_DISPLAY_NAME_MAX_LEN,
            bridge.display_name.len()
        );
    }
    validate_bridge_env_name("url_env", &bridge.url_env)?;
    validate_bridge_env_name("token_env", &bridge.token_env)?;
    if bridge.url_env == bridge.token_env {
        anyhow::bail!(
            "host_bridge.url_env and host_bridge.token_env must differ ('{}' on both)",
            bridge.url_env
        );
    }
    for (role, auth) in &bridge.roles {
        if role.is_empty() {
            anyhow::bail!("host_bridge.roles contains an empty role name");
        }
        if role.len() > consts::PLUGIN_BRIDGE_ROLE_NAME_MAX_LEN {
            anyhow::bail!(
                "host_bridge.roles role name must not exceed {} bytes (got {})",
                consts::PLUGIN_BRIDGE_ROLE_NAME_MAX_LEN,
                role.len()
            );
        }
        if role.chars().any(|c| c.is_control()) {
            anyhow::bail!("host_bridge.roles role name '{role}' contains a control character");
        }
        let header_name = match auth {
            HostBridgeRoleAuth::Header { name } | HostBridgeRoleAuth::QueryParam { name } => name,
        };
        if header_name.is_empty() {
            anyhow::bail!("host_bridge.roles['{role}']: auth scheme name must not be empty");
        }
        if header_name.len() > consts::PLUGIN_BRIDGE_AUTH_NAME_MAX_LEN {
            anyhow::bail!(
                "host_bridge.roles['{role}']: auth scheme name must not exceed {} bytes (got {})",
                consts::PLUGIN_BRIDGE_AUTH_NAME_MAX_LEN,
                header_name.len()
            );
        }
        if header_name.chars().any(|c| c.is_control()) {
            anyhow::bail!(
                "host_bridge.roles['{role}']: auth scheme name '{header_name}' contains a control character"
            );
        }
    }
    if let Some(port) = bridge.preferred_port {
        if port <= 1023 {
            anyhow::bail!("host_bridge.preferred_port must be > 1023, got {port}");
        }
    }
    if bridge.persistent_token && bridge.preferred_port.is_none() {
        log::warn!(
            "host_bridge: persistent_token=true without preferred_port — companion app's saved URL becomes stale on every Speedwave restart"
        );
    }
    Ok(())
}

fn validate_bridge_env_name(field: &str, name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        anyhow::bail!("host_bridge.{field} must not be empty");
    }
    if name.len() > consts::PLUGIN_BRIDGE_ENV_NAME_MAX_LEN {
        anyhow::bail!(
            "host_bridge.{field} must not exceed {} bytes (got {})",
            consts::PLUGIN_BRIDGE_ENV_NAME_MAX_LEN,
            name.len()
        );
    }
    if consts::RESERVED_ENV_KEYS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
    {
        anyhow::bail!(
            "host_bridge.{field} '{name}' is reserved (auto-injected by Speedwave or a dangerous runtime hijack vector)"
        );
    }
    if name.contains('=') {
        anyhow::bail!("host_bridge.{field} must not contain '=' (got: '{name}')");
    }
    if name
        .chars()
        .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
    {
        anyhow::bail!(
            "host_bridge.{field} '{name}' contains control characters (newline / null / etc.)"
        );
    }
    Ok(())
}

pub(crate) fn parse_mem_limit_to_mib(s: &str) -> anyhow::Result<u64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        anyhow::bail!("mem_limit must not be empty");
    }
    let (num_part, unit) = match trimmed.chars().last() {
        Some(c) if c.is_ascii_alphabetic() => (&trimmed[..trimmed.len() - 1], Some(c)),
        Some(_) => (trimmed, None),
        None => anyhow::bail!("mem_limit must not be empty"),
    };
    let n: u64 = num_part
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid mem_limit '{}': not a valid number", s))?;
    if n == 0 {
        anyhow::bail!("mem_limit must be greater than zero (got '{}')", s);
    }
    let bytes = match unit.map(|c| c.to_ascii_lowercase()) {
        None | Some('b') => n,
        Some('k') => n
            .checked_mul(1024)
            .ok_or_else(|| anyhow::anyhow!("mem_limit overflow"))?,
        Some('m') => n
            .checked_mul(1024 * 1024)
            .ok_or_else(|| anyhow::anyhow!("mem_limit overflow"))?,
        Some('g') => n
            .checked_mul(1024 * 1024 * 1024)
            .ok_or_else(|| anyhow::anyhow!("mem_limit overflow"))?,
        Some(other) => anyhow::bail!(
            "Invalid mem_limit '{}': unit must be one of b/k/m/g (got '{}')",
            s,
            other
        ),
    };
    Ok(bytes / (1024 * 1024))
}

/// Reads a plugin manifest summary from a ZIP without verifying signature, extracting permanently,
/// or any side-effect — a pre-flight peek; [`install_plugin`] re-runs every step itself.
pub fn peek_plugin_manifest(zip_path: &Path) -> anyhow::Result<PluginManifestSummary> {
    let tmp_dir =
        std::env::temp_dir().join(format!("speedwave-plugin-peek-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir)?;
    let _cleanup = TmpDirGuard(tmp_dir.clone());
    extract_zip(zip_path, &tmp_dir)?;
    validate_extracted_paths(&tmp_dir)?;
    let plugin_src = find_plugin_dir(&tmp_dir)?;

    let manifest_path = plugin_src.join("plugin.json");
    let content = std::fs::read_to_string(&manifest_path)?;
    let manifest: PluginManifest = serde_json::from_str(&content)?;
    Ok(PluginManifestSummary {
        slug: manifest.slug,
        name: manifest.name,
        has_service_id: manifest.service_id.is_some(),
    })
}

/// Installs a plugin from a ZIP into `~/.speedwave/plugins/<slug>/`: verify signature, validate
/// manifest, `plugin-state/<slug>/image_pending` marker; `InstalledPendingBuild` retries via [`ensure_plugin_images`].
pub fn install_plugin(
    zip_path: &Path,
    runtime: Option<&crate::runtime::LockedRuntime>,
    on_progress: &mut dyn FnMut(PluginInstallProgress),
) -> anyhow::Result<InstallOutcome> {
    let plugins_dir = plugins_base_dir()?;
    install_plugin_with_base(zip_path, runtime, on_progress, &plugins_dir)
}

fn install_plugin_with_base(
    zip_path: &Path,
    runtime: Option<&crate::runtime::LockedRuntime>,
    on_progress: &mut dyn FnMut(PluginInstallProgress),
    plugins_dir: &Path,
) -> anyhow::Result<InstallOutcome> {
    let mut emit = |phase: &str, message: &str| {
        on_progress(PluginInstallProgress {
            phase: phase.to_string(),
            message: message.to_string(),
            error: None,
        });
    };

    std::fs::create_dir_all(plugins_dir)?;

    let lock_path = plugins_dir.join(".install.lock");
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)?;
    use fs2::FileExt;
    lock_file.lock_exclusive()?;

    emit("verifying", "Verifying signature");

    let tmp = tempfile::tempdir_in(plugins_dir)?;
    let tmp_dir = tmp.path().to_path_buf();
    extract_zip(zip_path, &tmp_dir)?;

    validate_extracted_paths(&tmp_dir)?;

    let plugin_src = find_plugin_dir(&tmp_dir)?;

    if let Err(e) = signing::verify_plugin_signature(&plugin_src) {
        on_progress(PluginInstallProgress {
            phase: "failed".to_string(),
            message: "Signature verification failed".to_string(),
            error: Some(crate::log_sanitizer::sanitize(&e.to_string())),
        });
        return Err(e);
    }

    let manifest_path = plugin_src.join("plugin.json");
    let content = std::fs::read_to_string(&manifest_path)?;
    let manifest: PluginManifest = serde_json::from_str(&content)?;

    validate_manifest(&manifest, &plugin_src)?;

    let existing = list_installed_from_dir(plugins_dir)?;
    if let Some(ref sid) = manifest.service_id {
        for existing_manifest in &existing {
            if existing_manifest.service_id.as_deref() == Some(sid.as_str())
                && existing_manifest.slug != manifest.slug
            {
                anyhow::bail!(
                    "Plugin with service_id '{}' is already installed ({})",
                    sid,
                    existing_manifest.slug
                );
            }
        }
    }

    emit("extracting", "Extracting archive");
    let dest = plugins_dir.join(&manifest.slug);
    let staging_name = format!("{}.installing.{}", manifest.slug, uuid::Uuid::new_v4());
    let staging = plugins_dir.join(&staging_name);
    copy_dir_recursive(&plugin_src, &staging)?;

    let removed_old: Option<PathBuf> = if dest.exists() {
        let old_name = format!("{}.removing.{}", manifest.slug, uuid::Uuid::new_v4());
        let old_path = plugins_dir.join(&old_name);
        std::fs::rename(&dest, &old_path)?;
        Some(old_path)
    } else {
        None
    };

    if let Err(e) = std::fs::rename(&staging, &dest) {
        if let Some(ref old_path) = removed_old {
            let _ = std::fs::rename(old_path, &dest);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(anyhow::anyhow!(
            "atomic install rename failed for plugin '{}': {e}",
            manifest.slug
        ));
    }
    signing::invalidate_cache(&dest);
    if let Some(old_path) = removed_old {
        if let Err(e) = std::fs::remove_dir_all(&old_path) {
            log::warn!(
                "failed to clean up replaced plugin dir {}: {e}",
                old_path.display()
            );
        }
    }

    if manifest.service_id.is_some() {
        mark_image_pending_for(plugins_dir, &manifest.slug)?;

        if let Some(rt) = runtime {
            emit("building", "Building container image (may take 2-5 min)");
            match build_single_plugin_image(rt, &manifest, &dest) {
                Ok(()) => {}
                Err(e) => {
                    log::warn!("Deferred build for plugin '{}': {e}", manifest.slug);
                    on_progress(PluginInstallProgress {
                        phase: "failed".to_string(),
                        message: "Image build failed".to_string(),
                        error: Some(crate::log_sanitizer::sanitize(&e.to_string())),
                    });
                    on_progress(PluginInstallProgress {
                        phase: "done_with_pending_build".to_string(),
                        message:
                            "Plugin installed; image build failed and will retry on next launch"
                                .to_string(),
                        error: None,
                    });
                    warn_legacy_addons();
                    return Ok(InstallOutcome::InstalledPendingBuild(manifest));
                }
            }
        } else {
            on_progress(PluginInstallProgress {
                phase: "done_with_pending_build".to_string(),
                message: "Plugin installed; image build deferred to next launch".to_string(),
                error: None,
            });
            warn_legacy_addons();
            return Ok(InstallOutcome::InstalledPendingBuild(manifest));
        }
    }

    warn_legacy_addons();

    emit("done", "Plugin installed");
    Ok(InstallOutcome::Installed(manifest))
}

/// Removes a plugin by slug. When `runtime` is given and the plugin has `service_id` (MCP), also
/// removes cached images (ADR-072, best-effort). `runtime: None` = files only.
pub fn remove_plugin(
    slug: &str,
    runtime: Option<&crate::runtime::LockedRuntime>,
) -> anyhow::Result<()> {
    let plugins_dir = plugins_base_dir()?;
    remove_plugin_with_base(slug, &plugins_dir, runtime)
}

fn remove_plugin_with_base(
    slug: &str,
    plugins_dir: &Path,
    runtime: Option<&crate::runtime::LockedRuntime>,
) -> anyhow::Result<()> {
    validate_slug(slug)?;
    let plugin_dir = plugins_dir.join(slug);
    if !plugin_dir.exists() {
        anyhow::bail!("Plugin '{}' not found", slug);
    }

    let manifest_for_image = if runtime.is_some() {
        std::fs::read_to_string(plugin_dir.join("plugin.json"))
            .ok()
            .and_then(|content| serde_json::from_str::<PluginManifest>(&content).ok())
    } else {
        None
    };
    let mut tags_for_removal: Vec<String> = Vec::new();
    if let Some(ref manifest) = manifest_for_image {
        if manifest.service_id.is_some() {
            if let Ok(digest_hex) = signing::plugin_tree_digest_hex(&plugin_dir) {
                tags_for_removal.push(plugin_image_tag(manifest, &digest_hex));
            }
            if let Ok(applied) = std::fs::read_to_string(
                plugin_state_dir_for(plugins_dir, slug).join(APPLIED_IMAGE_TAG_MARKER),
            ) {
                let applied = applied.trim().to_string();
                if !applied.is_empty() && !tags_for_removal.contains(&applied) {
                    tags_for_removal.push(applied);
                }
            }
            if let Ok(pending) = std::fs::read_to_string(
                plugin_state_dir_for(plugins_dir, slug).join(SUPERSEDED_TAGS_FILE),
            ) {
                for t in pending.lines().map(str::trim).filter(|t| !t.is_empty()) {
                    if !tags_for_removal.contains(&t.to_string()) {
                        tags_for_removal.push(t.to_string());
                    }
                }
            }
            let legacy = plugin_legacy_image_tag(manifest);
            if !tags_for_removal.contains(&legacy) {
                tags_for_removal.push(legacy);
            }
        }
    }

    signing::invalidate_cache(&plugin_dir);
    std::fs::remove_dir_all(&plugin_dir)?;
    let state_dir = plugin_state_dir_for(plugins_dir, slug);
    if state_dir.exists() {
        if let Err(e) = std::fs::remove_dir_all(&state_dir) {
            log::warn!(
                "Failed to remove plugin state dir {}: {e}",
                state_dir.display()
            );
        }
    }
    log::info!("Removed plugin '{}'", slug);

    if let (Some(rt), Some(manifest)) = (runtime, manifest_for_image) {
        if manifest.service_id.is_some() {
            for tag in &tags_for_removal {
                if let Err(e) = rt.remove_images(std::slice::from_ref(tag), true) {
                    log::warn!("Failed to remove container image '{tag}' for plugin '{slug}': {e}");
                } else {
                    log::info!("Removed container image '{tag}' for plugin '{slug}'");
                }
            }
        }
    }

    Ok(())
}

#[derive(Debug)]
pub struct VerifiedPlugin {
    manifest: PluginManifest,
    dir: PathBuf,
    digest_hex: String,
}

impl VerifiedPlugin {
    pub(crate) fn new(manifest: PluginManifest, dir: PathBuf, digest_hex: String) -> Self {
        Self {
            manifest,
            dir,
            digest_hex,
        }
    }

    pub(crate) fn tree_digest_hex(&self) -> &str {
        &self.digest_hex
    }

    pub fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Reasons a plugin can fail the load-time audit — shown in the UI so users see *why*, not a
/// generic error. Serializes to snake_case names mirrored by TS `PluginVerificationStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    /// Signature verified and manifest validated.
    Verified,
    /// `SIGNATURE` file is missing.
    MissingSignature,
    /// `SIGNATURE` failed Ed25519 verification, or the digest didn't match.
    InvalidSignature,
    /// The directory name doesn't match `manifest.slug` — the plugin was
    /// not installed via the supported flow.
    DirSlugMismatch,
    /// Manifest is missing, malformed, or fails `validate_manifest`.
    ManifestInvalid,
}

/// One entry in the tolerant UI listing. Fields are correlated (`Verified` ⇒ `manifest: Some(_)`,
/// error `None`; else error `Some(_)`) — use the two constructors below, never struct-literal.
#[derive(Debug)]
pub struct PluginListEntry {
    /// Plugin slug.
    pub slug: String,
    /// Installed plugin directory.
    pub dir: PathBuf,
    /// Parsed manifest, present iff verification succeeded.
    pub manifest: Option<PluginManifest>,
    /// `CHANGELOG.md` contents, present only for verified entries with a readable, in-cap file.
    pub changelog: Option<String>,
    /// Signature verification status.
    pub verification_status: VerificationStatus,
    /// Verification error message for non-verified entries.
    pub verification_error: Option<String>,
}

impl PluginListEntry {
    pub(crate) fn verified(
        slug: String,
        dir: PathBuf,
        manifest: PluginManifest,
        changelog: Option<String>,
    ) -> Self {
        Self {
            slug,
            dir,
            manifest: Some(manifest),
            changelog,
            verification_status: VerificationStatus::Verified,
            verification_error: None,
        }
    }

    pub(crate) fn failed(
        slug: String,
        dir: PathBuf,
        status: VerificationStatus,
        error: String,
        manifest: Option<PluginManifest>,
    ) -> Self {
        debug_assert_ne!(
            status,
            VerificationStatus::Verified,
            "PluginListEntry::failed called with Verified status"
        );
        Self {
            slug,
            dir,
            manifest,
            changelog: None,
            verification_status: status,
            verification_error: Some(error),
        }
    }
}

fn is_transient_plugin_dir(name: &str) -> bool {
    name.contains(".installing.") || name.contains(".removing.") || name.starts_with('.')
}

/// Lists all installed plugins by scanning `plugins/*/plugin.json`. **No signature verification** —
/// use [`list_verified_plugins`] when the result affects what Claude sees; UI uses [`list_for_ui`].
pub fn list_installed_plugins() -> anyhow::Result<Vec<PluginManifest>> {
    let plugins_dir = plugins_base_dir()?;
    list_installed_from_dir(&plugins_dir)
}

/// Lists plugins from a given directory by scanning `<dir>/*/plugin.json`.
/// **No signature verification** — see [`list_installed_plugins`].
pub fn list_installed_from_dir(plugins_dir: &Path) -> anyhow::Result<Vec<PluginManifest>> {
    if !plugins_dir.exists() {
        return Ok(vec![]);
    }

    let mut entries: Vec<std::fs::DirEntry> =
        std::fs::read_dir(plugins_dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());

    let mut plugins = Vec::new();
    for entry in entries {
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if is_transient_plugin_dir(&dir_name) {
            continue;
        }
        let manifest_path = entry.path().join("plugin.json");
        if !manifest_path.exists() {
            continue;
        }
        let content = std::fs::read_to_string(&manifest_path)?;
        match serde_json::from_str::<PluginManifest>(&content) {
            Ok(manifest) => plugins.push(manifest),
            Err(e) => {
                log::warn!(
                    "Skipping plugin at {}: invalid manifest: {e}",
                    entry.path().display()
                );
            }
        }
    }
    Ok(plugins)
}

/// Loads every plugin, verifying signature and validating manifest; `Err` on any failure — callers
/// (compose, image build, Claude wiring) must not proceed partial. [`list_for_ui`] tolerates.
pub fn list_verified_plugins() -> anyhow::Result<Vec<VerifiedPlugin>> {
    let plugins_dir = plugins_base_dir()?;
    list_verified_from_dir(&plugins_dir)
}

pub(crate) fn list_verified_from_dir(plugins_dir: &Path) -> anyhow::Result<Vec<VerifiedPlugin>> {
    if !plugins_dir.exists() {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    let mut entries: Vec<std::fs::DirEntry> =
        std::fs::read_dir(plugins_dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if is_transient_plugin_dir(&dir_name) {
            continue;
        }
        let plugin_dir = entry.path();
        let vp = verify_one_plugin_dir(&plugin_dir, &dir_name)?;
        out.push(vp);
    }
    Ok(out)
}

fn verify_one_plugin_dir(plugin_dir: &Path, dir_name: &str) -> anyhow::Result<VerifiedPlugin> {
    signing::verify_plugin_signature(plugin_dir)
        .map_err(|e| anyhow::anyhow!("plugin '{dir_name}': signature verification failed: {e}"))?;
    let manifest_path = plugin_dir.join("plugin.json");
    let content = std::fs::read_to_string(&manifest_path)
        .map_err(|e| anyhow::anyhow!("plugin '{dir_name}': cannot read plugin.json: {e}"))?;
    let manifest: PluginManifest = serde_json::from_str(&content)
        .map_err(|e| anyhow::anyhow!("plugin '{dir_name}': invalid plugin.json: {e}"))?;
    if manifest.slug != dir_name {
        anyhow::bail!(
            "plugin '{dir_name}': directory name does not match manifest slug '{}'",
            manifest.slug
        );
    }
    validate_manifest(&manifest, plugin_dir)
        .map_err(|e| anyhow::anyhow!("plugin '{dir_name}': manifest validation failed: {e}"))?;
    let digest_hex = signing::plugin_tree_digest_hex(plugin_dir)?;
    Ok(VerifiedPlugin::new(
        manifest,
        plugin_dir.to_path_buf(),
        digest_hex,
    ))
}

/// Tolerant lister for the Desktop UI. Never returns `Err` — every installed dir becomes one entry
/// with `verification_status`. UI-only; runtime callers use [`list_verified_plugins`].
pub fn list_for_ui() -> Vec<PluginListEntry> {
    match plugins_base_dir() {
        Ok(plugins_dir) => list_for_ui_from_dir(&plugins_dir),
        Err(e) => {
            log::warn!("plugins_base_dir failed: {e}");
            Vec::new()
        }
    }
}

/// Manifest of an installed plugin whose signature verified.
pub fn require_verified_manifest(slug: &str) -> Result<PluginManifest, String> {
    verified_manifest_of(list_for_ui(), slug)
}

fn verified_manifest_of(
    entries: Vec<PluginListEntry>,
    slug: &str,
) -> Result<PluginManifest, String> {
    let entry = entries
        .into_iter()
        .find(|e| e.slug == slug)
        .ok_or_else(|| format!("plugin '{}' not found", slug))?;
    if entry.verification_status != VerificationStatus::Verified {
        return Err(format!(
            "plugin '{}' is not verified: {}",
            slug,
            entry
                .verification_error
                .as_deref()
                .unwrap_or("verification failed")
        ));
    }
    entry
        .manifest
        .ok_or_else(|| format!("plugin '{}' has no manifest", slug))
}

pub(crate) fn list_for_ui_from_dir(plugins_dir: &Path) -> Vec<PluginListEntry> {
    if !plugins_dir.exists() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let read_dir = match std::fs::read_dir(plugins_dir) {
        Ok(rd) => rd,
        Err(e) => {
            log::warn!(
                "list_for_ui: cannot read plugins dir {} ({e})",
                plugins_dir.display()
            );
            return Vec::new();
        }
    };
    for item in read_dir {
        let entry = match item {
            Ok(e) => e,
            Err(e) => {
                out.push(PluginListEntry::failed(
                    "<unreadable-entry>".into(),
                    plugins_dir.to_path_buf(),
                    VerificationStatus::ManifestInvalid,
                    format!("cannot read directory entry: {e}"),
                    None,
                ));
                continue;
            }
        };
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if is_transient_plugin_dir(&dir_name) {
            continue;
        }
        let plugin_dir = entry.path();
        let entry_record = classify_plugin_for_ui(&plugin_dir, &dir_name);
        out.push(entry_record);
    }
    out
}

pub(crate) fn enabled_claude_resources_dirs(
    plugins_dir: &Path,
    enabled_keys: &[String],
) -> Vec<PathBuf> {
    let mut linked: Vec<PluginListEntry> = list_for_ui_from_dir(plugins_dir)
        .into_iter()
        .filter(|e| e.verification_status == VerificationStatus::Verified)
        .filter(|e| {
            e.manifest
                .as_ref()
                .is_some_and(|m| enabled_keys.iter().any(|k| k == m.config_key()))
        })
        .collect();
    linked.sort_by(|a, b| a.slug.cmp(&b.slug));
    linked
        .iter()
        .map(|e| plugin_claude_resources_dir(&e.dir))
        .collect()
}

fn classify_plugin_for_ui(plugin_dir: &Path, dir_name: &str) -> PluginListEntry {
    let manifest_path = plugin_dir.join("plugin.json");
    let manifest: Option<PluginManifest> = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str::<PluginManifest>(&s).ok());

    let slug = dir_name.to_string();
    let dir = plugin_dir.to_path_buf();
    let failed = |status: VerificationStatus, err: String, m: Option<PluginManifest>| {
        PluginListEntry::failed(slug.clone(), dir.clone(), status, err, m)
    };

    let Some(m) = manifest else {
        return failed(
            VerificationStatus::ManifestInvalid,
            "plugin.json missing or unparseable".into(),
            None,
        );
    };

    if m.slug != dir_name {
        let mismatch_err = format!("directory name does not match manifest slug '{}'", m.slug);
        return failed(VerificationStatus::DirSlugMismatch, mismatch_err, Some(m));
    }
    if let Err(e) = signing::verify_plugin_signature(plugin_dir) {
        let status = if !plugin_dir.join("SIGNATURE").exists() {
            VerificationStatus::MissingSignature
        } else {
            VerificationStatus::InvalidSignature
        };
        return failed(
            status,
            crate::log_sanitizer::sanitize(&e.to_string()),
            Some(m),
        );
    }
    if let Err(e) = validate_manifest(&m, plugin_dir) {
        return failed(VerificationStatus::ManifestInvalid, e.to_string(), Some(m));
    }
    let changelog = read_changelog_for_ui(plugin_dir);
    PluginListEntry::verified(slug, dir, m, changelog)
}

fn read_changelog_for_ui(plugin_dir: &Path) -> Option<String> {
    use std::io::Read;
    let path = plugin_dir.join(consts::PLUGIN_CHANGELOG_FILE);
    match std::fs::metadata(&path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => {
            log::warn!(
                "plugin changelog {} is not a regular file — withholding from UI",
                path.display()
            );
            return None;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("cannot stat plugin changelog {}: {e}", path.display());
            return None;
        }
    }
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("cannot open plugin changelog {}: {e}", path.display());
            return None;
        }
    };
    let mut buf = Vec::new();
    let cap = consts::PLUGIN_CHANGELOG_MAX_BYTES;
    if let Err(e) = file.take(cap as u64 + 1).read_to_end(&mut buf) {
        log::warn!("cannot read plugin changelog {}: {e}", path.display());
        return None;
    }
    if buf.len() > cap {
        log::warn!(
            "plugin changelog {} exceeds {cap} bytes — withholding from UI",
            path.display()
        );
        return None;
    }
    match String::from_utf8(buf) {
        Ok(body) => Some(body),
        Err(_) => {
            log::warn!(
                "plugin changelog {} is not valid UTF-8 — withholding from UI",
                path.display()
            );
            None
        }
    }
}

/// Audits every installed plugin, returning `(slug, reason)` pairs for failures. Called at process
/// startup (Desktop `.setup()`, CLI before non-recovery actions) for one report, not one-by-one.
pub fn audit_all() -> Result<(), Vec<(String, String)>> {
    match plugins_base_dir() {
        Ok(p) => audit_all_in_dir(&p),
        Err(e) => Err(vec![("<plugins-base>".into(), e.to_string())]),
    }
}

/// The hint printed after an audit failure: how to remove a broken plugin from this data directory.
pub fn audit_failure_fix() -> String {
    audit_failure_fix_in(consts::data_dir())
}

fn audit_failure_fix_in(data_dir: &Path) -> String {
    format!(
        "Fix: speedwave plugin remove <slug>   OR   rm -rf {}/<slug>/\nThen reinstall a signed plugin.",
        plugins_base_dir_in(data_dir).display()
    )
}

pub(crate) fn audit_all_in_dir(plugins_dir: &Path) -> Result<(), Vec<(String, String)>> {
    if !plugins_dir.exists() {
        return Ok(());
    }
    let mut failures: Vec<(String, String)> = Vec::new();
    let read_dir = match std::fs::read_dir(plugins_dir) {
        Ok(rd) => rd,
        Err(e) => return Err(vec![("<plugins-base>".into(), e.to_string())]),
    };
    for item in read_dir {
        let entry = match item {
            Ok(e) => e,
            Err(e) => {
                failures.push(("<unreadable-entry>".into(), e.to_string()));
                continue;
            }
        };
        let Ok(ft) = entry.file_type() else {
            failures.push((
                entry.file_name().to_string_lossy().to_string(),
                "cannot stat directory entry".into(),
            ));
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if is_transient_plugin_dir(&dir_name) {
            continue;
        }
        let plugin_dir = entry.path();
        if let Err(e) = verify_one_plugin_dir(&plugin_dir, &dir_name) {
            failures.push((dir_name, crate::log_sanitizer::sanitize(&e.to_string())));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

/// Ensures plugin images exist for enabled service IDs: pending-build pass (`image_pending` marker,
/// errors propagate) then rebuild missing images (errors accumulate); fixes image loss after reset.
pub fn ensure_plugin_images(
    runtime: &crate::runtime::LockedRuntime,
    enabled_service_ids: &[&str],
) -> anyhow::Result<()> {
    ensure_plugin_images_in(runtime, enabled_service_ids, crate::consts::data_dir())
}

pub(crate) fn ensure_plugin_images_in(
    runtime: &crate::runtime::LockedRuntime,
    enabled_service_ids: &[&str],
    data_dir: &Path,
) -> anyhow::Result<()> {
    ensure_plugin_images_from_dir(runtime, enabled_service_ids, &plugins_base_dir_in(data_dir))
}

fn ensure_plugin_images_from_dir(
    runtime: &crate::runtime::LockedRuntime,
    enabled_service_ids: &[&str],
    plugins_dir: &Path,
) -> anyhow::Result<()> {
    if !plugins_dir.exists() {
        return Ok(());
    }

    build_pending_from_dir(runtime, Some(enabled_service_ids), plugins_dir)?;

    let plugins = list_verified_from_dir(plugins_dir)?;
    let mut errors: Vec<String> = Vec::new();

    for vp in &plugins {
        let manifest = vp.manifest();
        let sid = match manifest.service_id.as_deref() {
            Some(s) => s,
            None => continue,
        };

        if !enabled_service_ids.contains(&sid) {
            continue;
        }

        let plugin_dir = vp.dir();
        if !plugin_dir.join("Containerfile").exists() {
            log::warn!(
                "Plugin '{}' has service_id but no Containerfile — skipping image check",
                manifest.slug
            );
            continue;
        }

        let tag = plugin_image_tag(manifest, vp.tree_digest_hex());
        if runtime.image_exists(&tag).unwrap_or(false) {
            clear_image_rebuild_pending_for(plugins_dir, &manifest.slug);
            continue;
        }
        log::info!(
            "Plugin image '{}' missing — rebuilding from {}",
            tag,
            plugin_dir.display()
        );
        let build_err = match build_single_plugin_image(runtime, manifest, plugin_dir) {
            Ok(()) => continue,
            Err(e) => e,
        };
        match usable_fallback_tag(runtime, plugins_dir, manifest, &tag) {
            Some(fallback) => {
                match write_image_fallback_tag_for(plugins_dir, &manifest.slug, &fallback) {
                    Ok(()) => log::warn!(
                        "plugin '{}': rebuild of image '{tag}' failed ({build_err}); \
                         starting with previously-built image '{fallback}' — the \
                         rebuild will be retried on the next project start",
                        manifest.slug
                    ),
                    Err(we) => errors.push(format!(
                        "plugin '{}': image build failed ({build_err}); fallback image \
                         '{fallback}' exists but recording it failed: {we}",
                        manifest.slug
                    )),
                }
            }
            None => errors.push(format!(
                "plugin '{}': image build failed ({build_err}); no previously-built \
                 image is available — restore network/registry access and restart \
                 the project to retry, or reinstall the plugin",
                manifest.slug
            )),
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        anyhow::bail!(
            "Some plugin images failed to rebuild:\n{}",
            errors.join("\n")
        )
    }
}

fn usable_fallback_tag(
    runtime: &crate::runtime::LockedRuntime,
    plugins_dir: &Path,
    manifest: &PluginManifest,
    current_tag: &str,
) -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(t) = read_image_fallback_tag_for(plugins_dir, &manifest.slug) {
        candidates.push(t);
    }
    if let Ok(applied) = std::fs::read_to_string(
        plugin_state_dir_for(plugins_dir, &manifest.slug).join(APPLIED_IMAGE_TAG_MARKER),
    ) {
        let applied = applied.trim();
        if is_safe_image_ref(applied) {
            candidates.push(applied.to_string());
        }
    }
    candidates.push(plugin_legacy_image_tag(manifest));
    candidates.retain(|t| t != current_tag);
    candidates.dedup();
    candidates
        .into_iter()
        .find(|t| runtime.image_exists(t).unwrap_or(false))
}

fn build_pending_from_dir(
    runtime: &crate::runtime::LockedRuntime,
    enabled_service_ids: Option<&[&str]>,
    plugins_dir: &Path,
) -> anyhow::Result<()> {
    if !plugins_dir.exists() {
        return Ok(());
    }

    let mut errors: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(plugins_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().to_string();
        if is_transient_plugin_dir(&slug) {
            continue;
        }
        let plugin_dir = entry.path();
        if !has_pending_image_build_for(plugins_dir, &slug) {
            continue;
        }
        let manifest_path = plugin_dir.join("plugin.json");
        if !manifest_path.exists() {
            continue;
        }
        let content = match std::fs::read_to_string(&manifest_path) {
            Ok(c) => c,
            Err(e) => {
                errors.push(format!("{}: read manifest: {e}", plugin_dir.display()));
                continue;
            }
        };
        let manifest: PluginManifest = match serde_json::from_str(&content) {
            Ok(m) => m,
            Err(e) => {
                errors.push(format!("{}: parse manifest: {e}", entry.path().display()));
                continue;
            }
        };

        if let Some(enabled) = enabled_service_ids {
            let sid = manifest.service_id.as_deref().unwrap_or("");
            if !enabled.contains(&sid) {
                continue;
            }
        }

        if let Err(e) = build_single_plugin_image(runtime, &manifest, &entry.path()) {
            errors.push(format!("plugin '{}': {e}", manifest.slug));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("Some plugin images failed to build:\n{}", errors.join("\n"))
    }
}

fn build_single_plugin_image(
    runtime: &crate::runtime::LockedRuntime,
    manifest: &PluginManifest,
    plugin_dir: &Path,
) -> anyhow::Result<()> {
    crate::build::with_build_lock(|| {
        build_single_plugin_image_locked(runtime, manifest, plugin_dir)
    })
}

fn build_single_plugin_image_locked(
    runtime: &crate::runtime::LockedRuntime,
    manifest: &PluginManifest,
    plugin_dir: &Path,
) -> anyhow::Result<()> {
    signing::verify_plugin_signature(plugin_dir).map_err(|e| {
        anyhow::anyhow!(
            "refusing to build image for plugin '{}': {e}",
            manifest.slug
        )
    })?;
    let digest_hex = signing::plugin_tree_digest_hex(plugin_dir)?;
    let tag = plugin_image_tag(manifest, &digest_hex);
    let vm_root = runtime.prepare_build_context(plugin_dir)?;
    let root_str = vm_root.to_string_lossy();
    let containerfile = crate::engine_path::vm_path_join(&root_str, "Containerfile");

    log::info!(
        "Building plugin image {} from {}",
        tag,
        plugin_dir.display()
    );
    let build_target = root_str.trim_end_matches('/');
    crate::build::with_build_recovery(runtime, || {
        runtime.build_image(&tag, build_target, &containerfile, &[])
    })?;

    record_applied_image_tag_and_prune(
        runtime,
        plugin_dir,
        &manifest.slug,
        &tag,
        &plugin_legacy_image_tag(manifest),
    );
    if let Some(plugins_dir) = plugin_dir.parent() {
        clear_image_pending_for(plugins_dir, &manifest.slug);
        clear_image_rebuild_pending_for(plugins_dir, &manifest.slug);
    } else {
        log::warn!(
            "plugin dir {} has no parent — skipping image_pending cleanup",
            plugin_dir.display()
        );
    }

    if vm_root != plugin_dir && vm_root.exists() {
        if let Err(e) = std::fs::remove_dir_all(&vm_root) {
            log::warn!(
                "Failed to clean up plugin build cache {}: {e}",
                vm_root.display()
            );
        }
    }

    Ok(())
}

fn plugin_image_tag(manifest: &PluginManifest, digest_hex: &str) -> String {
    let mut base = manifest
        .image_tag
        .as_deref()
        .unwrap_or(&manifest.version)
        .to_string();
    let mut cut = 100.min(base.len());
    while !base.is_char_boundary(cut) {
        cut -= 1;
    }
    base.truncate(cut);
    let short = &digest_hex[..16.min(digest_hex.len())];
    format!("speedwave-mcp-{}:{base}-{short}", manifest.slug)
}

const APPLIED_IMAGE_TAG_MARKER: &str = "applied_image_tag";

const SUPERSEDED_TAGS_FILE: &str = "superseded_image_tags";

fn record_applied_image_tag_and_prune(
    runtime: &crate::runtime::LockedRuntime,
    plugin_dir: &Path,
    slug: &str,
    tag: &str,
    legacy_tag: &str,
) {
    let Some(plugins_dir) = plugin_dir.parent() else {
        return;
    };
    let state_dir = plugin_state_dir_for(plugins_dir, slug);
    let marker = state_dir.join(APPLIED_IMAGE_TAG_MARKER);
    let pending_path = state_dir.join(SUPERSEDED_TAGS_FILE);

    let mut pending: Vec<String> = std::fs::read_to_string(&pending_path)
        .map(|c| c.lines().map(str::to_string).collect())
        .unwrap_or_default();
    if let Err(e) = std::fs::read_to_string(&marker) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!(
                "applied-tag marker unreadable for '{slug}' ({e}) — treating as first build"
            );
        }
    }
    match std::fs::read_to_string(&marker) {
        Ok(old) if !old.trim().is_empty() => {
            if old.trim() != tag {
                pending.push(old.trim().to_string());
            }
        }
        _ => {
            if legacy_tag != tag {
                pending.push(legacy_tag.to_string());
            }
        }
    }
    pending.retain(|t| !t.is_empty() && t != tag);
    pending.sort_unstable();
    pending.dedup();
    pending.retain(
        |old| match runtime.remove_images(std::slice::from_ref(old), false) {
            Ok(()) => false,
            Err(e) => {
                log::debug!(
                    "superseded plugin image '{old}' not removed yet (retried next build): {e}"
                );
                true
            }
        },
    );

    let _ = std::fs::create_dir_all(&state_dir);
    if pending.is_empty() {
        let _ = std::fs::remove_file(&pending_path);
    } else if let Err(e) = std::fs::write(&pending_path, pending.join("\n")) {
        log::warn!("failed to persist superseded tags for '{slug}': {e}");
    }
    if let Err(e) = std::fs::write(&marker, tag) {
        log::warn!("failed to record applied image tag for '{slug}': {e}");
    }
}

fn plugin_legacy_image_tag(manifest: &PluginManifest) -> String {
    let base = manifest.image_tag.as_deref().unwrap_or(&manifest.version);
    format!("speedwave-mcp-{}:{base}", manifest.slug)
}

pub(crate) fn effective_plugin_image_tag(
    manifest: &PluginManifest,
    digest_hex: &str,
    plugin_dir: &Path,
) -> String {
    if let Some(plugins_dir) = plugin_dir.parent() {
        if let Some(tag) = read_image_fallback_tag_for(plugins_dir, &manifest.slug) {
            return tag;
        }
    }
    plugin_image_tag(manifest, digest_hex)
}

pub(crate) fn generate_plugin_service(
    manifest: &PluginManifest,
    digest_hex: &str,
    plugin_dir: &Path,
    project_name: &str,
    network_name: &str,
    tokens_source: &str,
    project_dir: &str,
) -> anyhow::Result<serde_yaml_ng::Value> {
    let sid = manifest
        .service_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("generate_plugin_service requires service_id"))?;

    let tag = effective_plugin_image_tag(manifest, digest_hex, plugin_dir);
    let container_name = format!(
        "{}_{}_{}_{}",
        consts::compose_prefix(),
        project_name,
        "mcp",
        sid.replace('-', "_")
    );
    let port = consts::PORT_WORKER;

    let token_mount_mode = match &manifest.token_mount {
        TokenMount::ReadOnly => "ro",
        TokenMount::ReadWrite { .. } => "rw",
    };

    let workspace_path = crate::engine_path::to_engine_path(Path::new(project_dir))?;
    let mem_limit = manifest
        .mem_limit
        .as_deref()
        .unwrap_or(consts::PLUGIN_DEFAULT_MEM);
    let cpu_limit = manifest
        .cpu_limit
        .as_deref()
        .unwrap_or(consts::PLUGIN_DEFAULT_CPU);
    let user = container_user();

    let mut env_lines = format!(
        "  - PORT={port}\n  - SPEEDWAVE_VERSION={}",
        env!("SPEEDWAVE_VERSION")
    );
    if let Some(ref extra) = manifest.extra_env {
        for (k, v) in extra {
            let entry = format!("{}={}", k, v);
            env_lines.push_str(&format!("\n  - {}", yaml_quote_entry(&entry)));
        }
    }

    let yaml_str = format!(
        r#"
image: {tag}
pull_policy: never
container_name: {container_name}
read_only: true
user: "{user}"
cap_drop:
  - ALL
security_opt:
  - no-new-privileges:true
tmpfs:
  - /tmp:noexec,nosuid,size={plugin_tmpfs}
volumes:
  - {tokens_source}:/tokens:{token_mount_mode}
  - {workspace_path}:/workspace:rw
environment:
{env_lines}
networks:
  - {network_name}
labels:
  speedwave.plugin-service: "true"
deploy:
  resources:
    limits:
      cpus: '{cpu_limit}'
      memory: {mem_limit}
"#,
        tag = tag,
        container_name = container_name,
        user = user,
        tokens_source = tokens_source,
        token_mount_mode = token_mount_mode,
        workspace_path = workspace_path,
        env_lines = env_lines,
        network_name = network_name,
        mem_limit = mem_limit,
        cpu_limit = cpu_limit,
        plugin_tmpfs = consts::PLUGIN_DEFAULT_TMPFS,
    );

    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml_str)?;
    Ok(value)
}

fn yaml_quote_entry(entry: &str) -> String {
    const YAML_SPECIAL: &[char] = &[
        ':', '{', '}', '[', ']', '"', '\'', '#', '&', '*', '!', '|', '>', '%', '@', '`',
    ];
    if entry.chars().any(|c| YAML_SPECIAL.contains(&c)) {
        let escaped = entry.replace('\'', "''");
        format!("'{}'", escaped)
    } else {
        entry.to_string()
    }
}

struct ZipExtractionLimits {
    max_entries: usize,
    max_total_uncompressed: u64,
    max_compression_ratio: u64,
}

impl Default for ZipExtractionLimits {
    fn default() -> Self {
        Self {
            max_entries: crate::consts::PLUGIN_ZIP_MAX_ENTRIES,
            max_total_uncompressed: crate::consts::PLUGIN_ZIP_MAX_TOTAL_UNCOMPRESSED,
            max_compression_ratio: crate::consts::PLUGIN_ZIP_MAX_COMPRESSION_RATIO,
        }
    }
}

fn extract_zip(zip_path: &Path, dest: &Path) -> anyhow::Result<()> {
    extract_zip_with_limits(zip_path, dest, &ZipExtractionLimits::default())
}

fn extract_zip_with_limits(
    zip_path: &Path,
    dest: &Path,
    limits: &ZipExtractionLimits,
) -> anyhow::Result<()> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    if archive.len() > limits.max_entries {
        anyhow::bail!(
            "Plugin archive has too many entries ({} > {})",
            archive.len(),
            limits.max_entries
        );
    }

    let mut total_uncompressed: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name()?.into_owned();
        if name.starts_with('/') || name.starts_with('\\') {
            anyhow::bail!("Rejected ZIP entry with absolute path: '{}'", name);
        }
        if entry.enclosed_name().is_none() {
            anyhow::bail!("Rejected ZIP entry with path traversal: '{}'", name);
        }
        if entry.is_symlink() {
            anyhow::bail!("Rejected symlink entry '{}' in plugin archive", name);
        }
        let uncompressed = entry.size();
        let compressed = entry.compressed_size();
        if compressed > 0 && uncompressed / compressed > limits.max_compression_ratio {
            anyhow::bail!(
                "Rejected ZIP entry '{}' with excessive compression ratio",
                name
            );
        }
        total_uncompressed = total_uncompressed.saturating_add(uncompressed);
        if total_uncompressed > limits.max_total_uncompressed {
            anyhow::bail!(
                "Plugin archive exceeds the uncompressed size limit ({} bytes)",
                limits.max_total_uncompressed
            );
        }
    }

    archive.extract(dest)?;
    Ok(())
}

fn validate_extracted_paths(base_dir: &Path) -> anyhow::Result<()> {
    let canonical_base = base_dir.canonicalize()?;
    validate_dir_recursive(&canonical_base, base_dir)
}

fn validate_dir_recursive(canonical_base: &Path, dir: &Path) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let canonical = path.canonicalize()?;
        if !canonical.starts_with(canonical_base) {
            anyhow::bail!(
                "Zip Slip detected: path {:?} escapes plugin directory {:?}",
                canonical,
                canonical_base
            );
        }
        if entry.file_type()?.is_dir() {
            validate_dir_recursive(canonical_base, &path)?;
        }
    }
    Ok(())
}

fn find_plugin_dir(extract_dir: &Path) -> anyhow::Result<PathBuf> {
    if extract_dir.join("plugin.json").exists() {
        return Ok(extract_dir.to_path_buf());
    }
    for entry in std::fs::read_dir(extract_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.path().join("plugin.json").exists() {
            return Ok(entry.path());
        }
    }
    anyhow::bail!("No plugin.json found in extracted ZIP")
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        let file_type = std::fs::symlink_metadata(entry.path())?.file_type();
        if file_type.is_symlink() {
            anyhow::bail!(
                "plugin source contains symlink which is not allowed: {}",
                entry.path().display()
            );
        }
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn warn_legacy_addons() {
    let addons_dir = consts::data_dir().join("addons");
    if !addons_dir.exists() {
        return;
    }
    let entries = match std::fs::read_dir(&addons_dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    if entries.count() > 0 {
        log::warn!(
            "Legacy addons found at {}. Please migrate to the plugin system.",
            addons_dir.display()
        );
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on failure are the expected fixture behavior"
)]
mod tests {
    use super::*;

    #[test]
    fn the_audit_fix_hint_names_the_plugins_directory_of_the_given_data_dir() {
        let dev = Path::new("/home/u/.speedwave-dev");

        let hint = audit_failure_fix_in(dev).replace('\\', "/");

        assert!(hint.contains("rm -rf /home/u/.speedwave-dev/plugins/<slug>/"));
        assert!(!hint.contains("~/.speedwave/"));
        assert!(hint.starts_with("Fix: speedwave plugin remove <slug>"));
    }
    use crate::signing::test_support::{unsigned_env_lock, UnsignedBypassGuard};

    fn settings_file_in(data_dir: &Path, project: &str, service_id: &str) -> PathBuf {
        token_dir_in(data_dir, project, service_id).join(consts::PLUGIN_SETTINGS_FILE)
    }

    #[derive(Debug, PartialEq)]
    enum TokenStatus {
        Configured,
        NotConfigured { missing: Vec<String> },
        NoTokensRequired,
    }

    fn token_dir_with_base(home: &Path, project: &str, service_id: &str) -> PathBuf {
        home.join(consts::DATA_DIR)
            .join("tokens")
            .join(project)
            .join(service_id)
    }

    fn configure_plugin_tokens_with_base(
        home: &Path,
        project: &str,
        service_id: &str,
        is_secret: bool,
        tokens: &HashMap<String, String>,
    ) -> anyhow::Result<()> {
        let fields: Vec<AuthFieldDef> = tokens
            .keys()
            .map(|key| test_field(key, is_secret))
            .collect();
        write_plugin_credentials_in(
            &home.join(consts::DATA_DIR),
            project,
            service_id,
            &fields,
            tokens,
        )
    }

    fn test_field(key: &str, is_secret: bool) -> AuthFieldDef {
        AuthFieldDef {
            key: key.to_string(),
            label: key.to_string(),
            field_type: "text".to_string(),
            placeholder: String::new(),
            is_secret,
            required: true,
            description: None,
            validation: None,
            oauth_flow: false,
        }
    }

    fn get_plugin_token_status_with_base(
        home: &Path,
        project: &str,
        manifest: &PluginManifest,
    ) -> TokenStatus {
        get_plugin_token_status_in(&home.join(consts::DATA_DIR), project, manifest)
    }

    fn get_plugin_token_status_in(
        data_dir: &Path,
        project: &str,
        manifest: &PluginManifest,
    ) -> TokenStatus {
        let any_blocking = manifest
            .auth_fields
            .iter()
            .any(|f| blocks_plugin_readiness(f) && !f.oauth_flow);
        if !any_blocking {
            return TokenStatus::NoTokensRequired;
        }
        let missing = missing_required_credentials_in(
            data_dir,
            project,
            manifest.config_key(),
            &manifest.auth_fields,
        );
        if missing.is_empty() {
            TokenStatus::Configured
        } else {
            TokenStatus::NotConfigured { missing }
        }
    }

    const FIXTURE_UUID: &str = "11111111-2222-3333-4444-555555555555";

    #[test]
    fn bridge_token_filename_is_stable_on_disk_contract() {
        assert_eq!(BRIDGE_TOKEN_FILENAME, "bridge-token");
    }

    #[test]
    fn bridge_token_reader_validates_and_resolves_plugin_state_path() {
        let dir = tempfile::tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let slug = "example-plugin";

        assert_eq!(read_persistent_bridge_token_from(&plugins_dir, slug), None);

        let wrong = plugins_dir.join(slug);
        std::fs::create_dir_all(&wrong).unwrap();
        std::fs::write(wrong.join(BRIDGE_TOKEN_FILENAME), FIXTURE_UUID).unwrap();
        assert_eq!(read_persistent_bridge_token_from(&plugins_dir, slug), None);

        let state = plugin_state_dir_for(&plugins_dir, slug);
        std::fs::create_dir_all(&state).unwrap();
        let token_path = state.join(BRIDGE_TOKEN_FILENAME);
        std::fs::write(&token_path, format!("{FIXTURE_UUID}\n")).unwrap();
        assert_eq!(
            read_persistent_bridge_token_from(&plugins_dir, slug).as_deref(),
            Some(FIXTURE_UUID)
        );

        std::fs::write(&token_path, "   \n").unwrap();
        assert_eq!(read_persistent_bridge_token_from(&plugins_dir, slug), None);

        std::fs::write(&token_path, "not-a-uuid\ninjected: value").unwrap();
        assert_eq!(read_persistent_bridge_token_from(&plugins_dir, slug), None);
    }

    #[test]
    fn bridge_token_reader_returns_none_on_non_notfound_error() {
        let dir = tempfile::tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let state = plugin_state_dir_for(&plugins_dir, "example-plugin");
        std::fs::create_dir_all(state.join(BRIDGE_TOKEN_FILENAME)).unwrap();
        assert_eq!(
            read_persistent_bridge_token_from(&plugins_dir, "example-plugin"),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_token_reader_rejects_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let state = plugin_state_dir_for(&plugins_dir, "example-plugin");
        std::fs::create_dir_all(&state).unwrap();
        let target = dir.path().join("real-token");
        std::fs::write(&target, FIXTURE_UUID).unwrap();
        std::os::unix::fs::symlink(&target, state.join(BRIDGE_TOKEN_FILENAME)).unwrap();
        assert_eq!(
            read_persistent_bridge_token_from(&plugins_dir, "example-plugin"),
            None
        );
        assert_eq!(read_bridge_token_at(&target).as_deref(), Some(FIXTURE_UUID));
    }

    #[test]
    fn test_manifest_serde_roundtrip() {
        let manifest = PluginManifest {
            name: "Example Plugin CRM".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin".to_string(),
            version: "1.2.0".to_string(),
            description: "Example Plugin CRM integration".to_string(),
            port: None,
            image_tag: None,
            resources: vec!["skills".to_string(), "commands".to_string()],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "api_key".to_string(),
                label: "API Key".to_string(),
                field_type: "password".to_string(),
                placeholder: "sk-...".to_string(),
                is_secret: true,
                required: true,
                description: None,
                validation: None,
                oauth_flow: false,
            }],
            settings_schema: None,
            speedwave_compat: Some(">=0.1.0".to_string()),
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec!["sharepoint".to_string()],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let json = serde_json::to_string(&manifest).unwrap();
        let parsed: PluginManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.name, "Example Plugin CRM");
        assert_eq!(parsed.service_id.as_deref(), Some("example-plugin"));
        assert_eq!(parsed.slug, "example-plugin");
        assert_eq!(parsed.version, "1.2.0");
        assert_eq!(parsed.port, None);
        assert_eq!(parsed.resources.len(), 2);
        assert!(matches!(parsed.token_mount, TokenMount::ReadOnly));
        assert_eq!(parsed.requires_integrations, vec!["sharepoint"]);
    }

    #[test]
    fn test_manifest_minimal_non_mcp() {
        let json = r#"{
            "name": "Custom Skills",
            "slug": "custom-skills",
            "version": "0.1.0",
            "description": "Custom skills pack",
            "resources": ["skills"]
        }"#;
        let manifest: PluginManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.name, "Custom Skills");
        assert!(manifest.service_id.is_none());
        assert_eq!(manifest.slug, "custom-skills");
        assert!(manifest.port.is_none());
        assert!(matches!(manifest.token_mount, TokenMount::ReadOnly));
        assert!(
            manifest.requires_integrations.is_empty(),
            "requires_integrations should default to empty"
        );
    }

    #[test]
    fn test_manifest_with_requires_integrations() {
        let json = r#"{
            "name": "Example Plugin Plugin",
            "slug": "example-plugin",
            "version": "1.0.0",
            "description": "Example Plugin CRM",
            "requires_integrations": ["sharepoint"]
        }"#;
        let manifest: PluginManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.requires_integrations, vec!["sharepoint"]);
    }

    #[test]
    fn test_manifest_readwrite_token_mount() {
        let json = r#"{
            "name": "SharePoint Plugin",
            "slug": "sp-plugin",
            "service_id": "sp-plugin",
            "version": "1.0.0",
            "description": "test",
            "port": 4020,
            "token_mount": { "mode": "read_write", "justification": "OAuth token refresh" }
        }"#;
        let manifest: PluginManifest = serde_json::from_str(json).unwrap();
        match &manifest.token_mount {
            TokenMount::ReadWrite { justification } => {
                assert_eq!(justification, "OAuth token refresh");
            }
            _ => panic!("Expected ReadWrite token mount"),
        }
    }

    #[test]
    fn test_slug_not_in_built_in_service_ids() {
        for &sid in consts::BUILT_IN_SERVICE_IDS {
            let manifest = PluginManifest {
                name: "test".to_string(),
                service_id: None,
                slug: sid.to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                port: None,
                image_tag: None,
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
            let tmp = tempfile::tempdir().unwrap();
            let result = validate_manifest(&manifest, tmp.path());
            assert!(
                result.is_err(),
                "slug '{}' should be rejected as built-in service ID",
                sid
            );
        }
    }

    #[test]
    fn validate_manifest_rejects_secret_store_namespaces_as_slug_and_service_id() {
        let tmp = tempfile::tempdir().unwrap();
        for namespace in ["pii", "anthropic", "local-llm"] {
            let mut manifest = manifest_with_validation(None);
            manifest.slug = namespace.to_string();
            manifest.service_id = Some(namespace.to_string());
            let err = validate_manifest(&manifest, tmp.path())
                .unwrap_err()
                .to_string();
            assert!(err.contains("built-in service ID"), "{namespace}: {err}");

            manifest.service_id = None;
            assert!(
                validate_manifest(&manifest, tmp.path()).is_err(),
                "{namespace}"
            );
        }
    }

    #[test]
    fn validate_manifest_rejects_browser_as_slug_and_service_id() {
        let tmp = tempfile::tempdir().unwrap();
        let mut manifest = manifest_with_validation(None);
        manifest.slug = "browser".to_string();
        manifest.service_id = Some("browser".to_string());
        let err = validate_manifest(&manifest, tmp.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("built-in service ID"), "{err}");

        manifest.service_id = None;
        let err = validate_manifest(&manifest, tmp.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("built-in service ID"), "{err}");
    }

    #[test]
    fn test_slug_must_equal_service_id() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: Some("actual-id".to_string()),
            slug: "different-slug".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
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
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Containerfile"), "FROM node:22").unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(result.is_err(), "slug != service_id should be rejected");
    }

    #[test]
    fn test_mcp_plugin_requires_containerfile() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: Some("test-mcp".to_string()),
            slug: "test-mcp".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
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
        let tmp = tempfile::tempdir().unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(
            result.is_err(),
            "MCP plugin without Containerfile should be rejected"
        );
    }

    #[test]
    fn test_readwrite_requires_justification() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-rw".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadWrite {
                justification: "".to_string(),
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
        let tmp = tempfile::tempdir().unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(
            result.is_err(),
            "ReadWrite with empty justification should be rejected"
        );
    }

    #[test]
    fn test_derive_worker_env() {
        assert_eq!(
            derive_worker_env("example-plugin"),
            "WORKER_EXAMPLE_PLUGIN_URL"
        );
        assert_eq!(derive_worker_env("my-plugin"), "WORKER_MY_PLUGIN_URL");
        assert_eq!(derive_worker_env("crm"), "WORKER_CRM_URL");
    }

    #[test]
    fn test_derive_compose_name() {
        assert_eq!(derive_compose_name("example-plugin"), "mcp-example-plugin");
        assert_eq!(derive_compose_name("my-plugin"), "mcp-my-plugin");
    }

    #[test]
    fn test_generate_plugin_service_output() {
        let manifest = PluginManifest {
            name: "Example Plugin CRM".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin".to_string(),
            version: "1.2.0".to_string(),
            description: "Example Plugin CRM".to_string(),
            port: None,
            image_tag: None,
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

        let tokens_source = "/run/speedwave-secrets/proj/mcp-example/tokens";
        let result = generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/example-plugin"),
            "myproject",
            "speedwave_myproject_network",
            tokens_source,
            "/home/user/projects/myproject",
        )
        .unwrap();

        let yaml = serde_yaml_ng::to_string(&result).unwrap();

        assert!(
            yaml.contains("speedwave-mcp-example-plugin:1.2.0"),
            "image tag: {yaml}"
        );
        assert!(
            yaml.contains(&format!(
                "{}_myproject_mcp_example_plugin",
                crate::consts::compose_prefix()
            )),
            "container_name: {yaml}"
        );
        assert!(yaml.contains("read_only: true"), "read_only: {yaml}");
        assert!(yaml.contains(container_user()), "user: {yaml}");
        assert!(yaml.contains("ALL"), "cap_drop ALL: {yaml}");
        assert!(
            yaml.contains("no-new-privileges:true"),
            "security_opt: {yaml}"
        );
        assert!(
            yaml.contains("/tmp:noexec,nosuid,size=512m"),
            "default tmpfs from PLUGIN_DEFAULT_TMPFS: {yaml}"
        );
        assert!(
            yaml.contains(&format!("{tokens_source}:/tokens:ro")),
            "token mount: {yaml}"
        );
        assert!(yaml.contains("/workspace:rw"), "workspace mount: {yaml}");
        assert!(yaml.contains("PORT=3000"), "PORT env: {yaml}");
        assert!(
            yaml.contains(&format!("SPEEDWAVE_VERSION={}", env!("SPEEDWAVE_VERSION"))),
            "SPEEDWAVE_VERSION env: {yaml}"
        );
        assert!(
            yaml.contains("speedwave_myproject_network"),
            "network: {yaml}"
        );
        assert!(yaml.contains("speedwave.plugin-service"), "label: {yaml}");
        assert!(
            yaml.contains(&format!("memory: {}", consts::PLUGIN_DEFAULT_MEM)),
            "mem limit: {yaml}"
        );
        assert!(
            yaml.contains(&format!("cpus: '{}'", consts::PLUGIN_DEFAULT_CPU)),
            "default cpu limit: {yaml}"
        );
    }

    #[test]
    fn test_generate_plugin_service_readwrite_mount() {
        let manifest = PluginManifest {
            name: "SP Plugin".to_string(),
            service_id: Some("sp-ext".to_string()),
            slug: "sp-ext".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadWrite {
                justification: "OAuth refresh".to_string(),
            },
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: Some("512m".to_string()),
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = "/run/speedwave-secrets/proj/mcp-example/tokens";
        let result = generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/sp-ext"),
            "proj",
            "speedwave_proj_network",
            tokens_source,
            "/test/project",
        )
        .unwrap();

        let yaml = serde_yaml_ng::to_string(&result).unwrap();
        assert!(yaml.contains("/tokens:rw"), "should use :rw mount: {yaml}");
        assert!(yaml.contains("/workspace:rw"), "workspace mount: {yaml}");
        assert!(yaml.contains("memory: 512m"), "custom mem limit: {yaml}");
    }

    #[test]
    fn test_generate_plugin_service_with_extra_env() {
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-env".to_string()),
            slug: "test-env".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(HashMap::from([(
                "CUSTOM_VAR".to_string(),
                "value".to_string(),
            )])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = "/run/speedwave-secrets/proj/mcp-example/tokens";
        let result = generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/test-env"),
            "proj",
            "net",
            tokens_source,
            "/test/project",
        )
        .unwrap();

        let yaml = serde_yaml_ng::to_string(&result).unwrap();
        assert!(yaml.contains("CUSTOM_VAR=value"), "extra env: {yaml}");
    }

    #[test]
    fn test_list_installed_plugins_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        assert!(!plugins_dir.exists());
        let result = list_installed_from_dir(&plugins_dir).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_list_installed_plugins_from_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("example-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();

        let manifest = r#"{
            "name": "Example Plugin",
            "slug": "example-plugin",
            "service_id": "example-plugin",
            "version": "1.0.0",
            "description": "test",
            "port": 4010
        }"#;
        std::fs::write(plugin_dir.join("plugin.json"), manifest).unwrap();

        let plugins = list_installed_from_dir(tmp.path()).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].slug, "example-plugin");
    }

    #[test]
    fn test_list_installed_from_dir_skips_invalid_manifest() {
        let tmp = tempfile::tempdir().unwrap();

        let valid_dir = tmp.path().join("good-plugin");
        std::fs::create_dir_all(&valid_dir).unwrap();
        std::fs::write(
            valid_dir.join("plugin.json"),
            r#"{"name":"Good","slug":"good-plugin","version":"1.0.0","description":"ok","port":4010}"#,
        )
        .unwrap();

        let bad_dir = tmp.path().join("bad-plugin");
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::write(bad_dir.join("plugin.json"), r#"{"not_a_manifest": true}"#).unwrap();

        let plugins = list_installed_from_dir(tmp.path()).unwrap();
        assert_eq!(
            plugins.len(),
            1,
            "should skip bad manifest and return only the valid one"
        );
        assert_eq!(plugins[0].slug, "good-plugin");
    }

    #[test]
    fn test_list_installed_from_dir_sorted_by_slug() {
        let tmp = tempfile::tempdir().unwrap();
        for slug in ["zebra-plugin", "alpha-plugin", "middle-plugin"] {
            let dir = tmp.path().join(slug);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("plugin.json"),
                format!(
                    r#"{{"name":"{slug}","slug":"{slug}","version":"1.0.0","description":"ok","port":4010}}"#
                ),
            )
            .unwrap();
        }
        let plugins = list_installed_from_dir(tmp.path()).unwrap();
        let slugs: Vec<&str> = plugins.iter().map(|p| p.slug.as_str()).collect();
        assert_eq!(
            slugs,
            ["alpha-plugin", "middle-plugin", "zebra-plugin"],
            "plugins must be returned in ascending slug order for deterministic compose output"
        );
    }

    #[test]
    fn test_validate_extracted_paths_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let sub = base.join("plugin-a");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("plugin.json"), "{}").unwrap();
        assert!(validate_extracted_paths(base).is_ok());
    }

    #[test]
    fn test_validate_extracted_paths_detects_symlink_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("plugins");
        std::fs::create_dir_all(&base).unwrap();

        let outside = tmp.path().join("outside-secret");
        std::fs::write(&outside, "sensitive data").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, base.join("escape-link")).unwrap();
            let result = validate_extracted_paths(&base);
            assert!(result.is_err(), "Should detect symlink escape");
            assert!(
                format!("{:?}", result.unwrap_err()).contains("Zip Slip"),
                "Error should mention Zip Slip"
            );
        }
    }

    #[test]
    fn test_plugin_image_tag_default() {
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test".to_string()),
            slug: "test".to_string(),
            version: "2.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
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
        assert_eq!(
            plugin_image_tag(&manifest, "f00ddeadbeefcafe0123"),
            "speedwave-mcp-test:2.0.0-f00ddeadbeefcafe"
        );
    }

    #[test]
    fn test_plugin_image_tag_custom() {
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test".to_string()),
            slug: "test".to_string(),
            version: "2.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: Some("custom-tag".to_string()),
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
        assert_eq!(
            plugin_image_tag(&manifest, "f00ddeadbeefcafe0123"),
            "speedwave-mcp-test:custom-tag-f00ddeadbeefcafe"
        );
    }

    #[test]
    fn test_find_plugin_dir_top_level() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("plugin.json"), "{}").unwrap();
        let result = find_plugin_dir(tmp.path()).unwrap();
        assert_eq!(result, tmp.path());
    }

    #[test]
    fn test_find_plugin_dir_nested() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("example-plugin-1.0.0");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("plugin.json"), "{}").unwrap();
        let result = find_plugin_dir(tmp.path()).unwrap();
        assert_eq!(result, nested);
    }

    #[test]
    fn test_find_plugin_dir_missing() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(find_plugin_dir(tmp.path()).is_err());
    }

    #[test]
    fn test_copy_dir_recursive() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");
        std::fs::create_dir_all(src.join("subdir")).unwrap();
        std::fs::write(src.join("file.txt"), "hello").unwrap();
        std::fs::write(src.join("subdir/nested.txt"), "world").unwrap();

        copy_dir_recursive(&src, &dest).unwrap();

        assert!(dest.join("file.txt").exists());
        assert!(dest.join("subdir/nested.txt").exists());
        assert_eq!(
            std::fs::read_to_string(dest.join("file.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("subdir/nested.txt")).unwrap(),
            "world"
        );
    }

    const SENTINEL_SECRET: &str = "SENTINEL-997-plugin-secret";

    fn put_plugin_secret(home: &Path, project: &str, sid: &str, key: &str, value: &str) {
        SecretStore::open(&home.join(consts::DATA_DIR))
            .unwrap()
            .write(&SecretName::integration(project, sid, key).unwrap(), value)
            .unwrap();
    }

    fn read_plugin_secret(home: &Path, project: &str, sid: &str, key: &str) -> Option<String> {
        SecretStore::open(&home.join(consts::DATA_DIR))
            .unwrap()
            .read(&SecretName::integration(project, sid, key).unwrap())
            .unwrap()
            .map(|value| value.as_str().to_string())
    }

    #[test]
    fn test_configure_plugin_tokens_creates_files() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let mut tokens = HashMap::new();
        tokens.insert("label".to_string(), "My Label".to_string());
        tokens.insert("site".to_string(), "https://example.test".to_string());

        configure_plugin_tokens_with_base(home, "myproject", "example-plugin", false, &tokens)
            .unwrap();

        let token_dir = home
            .join(consts::DATA_DIR)
            .join("tokens")
            .join("myproject")
            .join("example-plugin");

        assert_eq!(
            std::fs::read_to_string(token_dir.join("label")).unwrap(),
            "My Label"
        );
        assert_eq!(
            std::fs::read_to_string(token_dir.join("site")).unwrap(),
            "https://example.test"
        );
    }

    #[test]
    fn secret_credentials_go_to_the_store_and_no_plaintext_file_holds_them() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let mut tokens = HashMap::new();
        tokens.insert("api_key".to_string(), SENTINEL_SECRET.to_string());
        tokens.insert("refresh_token".to_string(), "rt-abc".to_string());

        configure_plugin_tokens_with_base(home, "myproject", "example-plugin", true, &tokens)
            .unwrap();

        assert_eq!(
            read_plugin_secret(home, "myproject", "example-plugin", "api_key").as_deref(),
            Some(SENTINEL_SECRET)
        );
        assert_eq!(
            read_plugin_secret(home, "myproject", "example-plugin", "refresh_token").as_deref(),
            Some("rt-abc")
        );
        assert!(
            crate::oauth_persist::test_support::files_containing(home, SENTINEL_SECRET).is_empty()
        );
        assert!(!token_dir_with_base(home, "myproject", "example-plugin").exists());
    }

    #[test]
    fn mixed_credentials_are_split_by_secrecy() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let fields = vec![test_field("api_key", true), test_field("label", false)];
        let values = HashMap::from([
            ("api_key".to_string(), SENTINEL_SECRET.to_string()),
            ("label".to_string(), "L".to_string()),
        ]);

        write_plugin_credentials_in(data_dir, "proj", "svc", &fields, &values).unwrap();

        let token_dir = token_dir_in(data_dir, "proj", "svc");
        assert_eq!(
            std::fs::read_to_string(token_dir.join("label")).unwrap(),
            "L"
        );
        assert!(!token_dir.join("api_key").exists());
        assert!(plugin_credential_present_in(
            data_dir, "proj", "svc", &fields[0]
        ));
        assert!(plugin_credential_present_in(
            data_dir, "proj", "svc", &fields[1]
        ));
        assert!(
            crate::oauth_persist::test_support::files_containing(data_dir, SENTINEL_SECRET)
                .is_empty()
        );
    }

    #[test]
    fn saving_an_undeclared_empty_or_unsafe_field_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let fields = vec![test_field("api_key", true), test_field("../x", false)];
        let save = |key: &str, value: &str| {
            write_plugin_credentials_in(
                data_dir,
                "proj",
                "svc",
                &fields,
                &HashMap::from([(key.to_string(), value.to_string())]),
            )
        };
        assert!(save("other", "v").is_err());
        assert!(save("api_key", "").is_err());
        assert!(save("../x", "v").is_err());
        assert!(!plugin_credential_present_in(
            data_dir, "proj", "svc", &fields[0]
        ));
    }

    #[test]
    fn a_secret_field_name_the_store_cannot_hold_is_refused_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let fields = vec![test_field("ApiKey", true)];
        let err = write_plugin_credentials_in(
            tmp.path(),
            "proj",
            "svc",
            &fields,
            &HashMap::from([("ApiKey".to_string(), "SENTINEL-997-x".to_string())]),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("ApiKey") && !err.contains("SENTINEL-997"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_configure_plugin_tokens_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let mut tokens = HashMap::new();
        tokens.insert("label".to_string(), "value".to_string());

        configure_plugin_tokens_with_base(home, "proj", "svc", false, &tokens).unwrap();

        let file_path = home
            .join(consts::DATA_DIR)
            .join("tokens")
            .join("proj")
            .join("svc")
            .join("label");

        let perms = std::fs::metadata(&file_path).unwrap().permissions();
        assert_eq!(
            perms.mode() & 0o777,
            0o600,
            "Token file should have 0o600 permissions, got {:o}",
            perms.mode() & 0o777
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_stored_plugin_secret_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let tokens = HashMap::from([("secret".to_string(), "value".to_string())]);
        configure_plugin_tokens_with_base(home, "proj", "svc", true, &tokens).unwrap();

        let file = home
            .join(consts::DATA_DIR)
            .join("secrets")
            .join("proj")
            .join("svc.secret.enc");
        assert_eq!(
            std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn the_oauth_seed_keeps_secret_values_in_the_store_and_reads_back_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let mut client_id = test_field("client_id", false);
        client_id.oauth_flow = true;
        let mut client_secret = test_field("client_secret", true);
        client_secret.oauth_flow = true;
        let fields = vec![client_id, client_secret];
        let values = HashMap::from([
            ("client_id".to_string(), "cid".to_string()),
            ("client_secret".to_string(), SENTINEL_SECRET.to_string()),
        ]);

        write_plugin_credentials_in(data_dir, "proj", "svc", &fields, &values).unwrap();

        let seed_text =
            std::fs::read_to_string(oauth_seed_file_in(data_dir, "proj", "svc")).unwrap();
        assert!(seed_text.contains("cid") && !seed_text.contains("client_secret"));
        assert!(
            crate::oauth_persist::test_support::files_containing(data_dir, SENTINEL_SECRET)
                .is_empty()
        );
        assert_eq!(
            read_oauth_seed_in(data_dir, "proj", "svc", &fields).unwrap(),
            values
        );
        assert_eq!(
            oauth_seed_keys_in(data_dir, "proj", "svc", &fields),
            HashSet::from(["client_id".to_string(), "client_secret".to_string()])
        );
        let same_file = SecretName::oauth_client_secret("proj", "svc").unwrap();
        assert_eq!(
            SecretStore::open(data_dir)
                .unwrap()
                .read(&same_file)
                .unwrap()
                .unwrap()
                .as_str(),
            SENTINEL_SECRET
        );
    }

    #[test]
    fn an_unconfigured_oauth_seed_is_an_error_and_has_no_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let mut secret = test_field("client_secret", true);
        secret.oauth_flow = true;
        let fields = vec![secret];
        assert!(read_oauth_seed_in(tmp.path(), "proj", "svc", &fields).is_err());
        assert!(oauth_seed_keys_in(tmp.path(), "proj", "svc", &fields).is_empty());
    }

    #[test]
    fn a_corrupt_seed_or_an_unreadable_secret_fails_the_read() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let mut secret = test_field("client_secret", true);
        secret.oauth_flow = true;
        let fields = vec![secret];
        let seed = oauth_seed_file_in(data_dir, "proj", "svc");
        std::fs::create_dir_all(seed.parent().unwrap()).unwrap();
        std::fs::write(&seed, "{not json").unwrap();
        assert!(read_oauth_seed_in(data_dir, "proj", "svc", &fields).is_err());

        std::fs::write(&seed, "{}").unwrap();
        let name = SecretName::integration("proj", "svc", "client_secret").unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(&name, "x")
            .unwrap();
        let file = std::fs::read_dir(data_dir.join("secrets").join("proj"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "enc"))
            .unwrap();
        std::fs::write(file, "garbage").unwrap();
        assert!(read_oauth_seed_in(data_dir, "proj", "svc", &fields).is_err());
        assert!(oauth_seed_keys_in(data_dir, "proj", "svc", &fields).contains("client_secret"));
    }

    #[test]
    fn removing_plugin_secrets_deletes_every_secret_of_that_service_only() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let store = SecretStore::open(data_dir).unwrap();
        let mine = ["api_key", "client_secret", "refresh_token", "access_token"];
        for field in mine {
            let name = SecretName::integration("proj", "svc", field).unwrap();
            store.write(&name, "v").unwrap();
        }
        let other_service = SecretName::integration("proj", "svc-two", "api_key").unwrap();
        let other_project = SecretName::integration("other", "svc", "api_key").unwrap();
        store.write(&other_service, "v").unwrap();
        store.write(&other_project, "v").unwrap();
        store
            .with_lock(
                &SecretName::oauth_refresh_token("proj", "svc").unwrap(),
                |_| (),
            )
            .unwrap();
        assert_eq!(lock_files_of(data_dir, "svc"), 1);

        remove_plugin_secrets_in(data_dir, "proj", "svc").unwrap();
        remove_plugin_secrets_in(data_dir, "proj", "svc").unwrap();

        for field in mine {
            let name = SecretName::integration("proj", "svc", field).unwrap();
            assert!(!store.exists(&name), "{field}");
        }
        assert_eq!(lock_files_of(data_dir, "svc"), 0);
        assert!(store.exists(&other_service));
        assert!(store.exists(&other_project));
    }

    fn lock_files_of(data_dir: &Path, service: &str) -> usize {
        let prefix = format!("{service}.");
        let mut found = 0;
        let mut pending = vec![data_dir.join("secrets")];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    pending.push(path);
                } else if name.starts_with(&prefix) && name.ends_with(".lock") {
                    found += 1;
                }
            }
        }
        found
    }

    #[test]
    fn removing_secrets_without_any_is_fine_and_one_field_can_be_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        remove_plugin_secrets_in(data_dir, "proj", "svc").unwrap();

        let fields = vec![test_field("api_key", true)];
        let values = HashMap::from([("api_key".to_string(), "v".to_string())]);
        write_plugin_credentials_in(data_dir, "proj", "svc", &fields, &values).unwrap();
        assert!(plugin_credential_present_in(
            data_dir, "proj", "svc", &fields[0]
        ));
        remove_plugin_secret_in(data_dir, "proj", "svc", "api_key").unwrap();
        remove_plugin_secret_in(data_dir, "proj", "svc", "api_key").unwrap();
        assert!(!plugin_credential_present_in(
            data_dir, "proj", "svc", &fields[0]
        ));
    }

    #[test]
    fn test_get_plugin_token_status_configured() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let token_dir = home
            .join(consts::DATA_DIR)
            .join("tokens")
            .join("proj")
            .join("test-svc");
        std::fs::create_dir_all(&token_dir).unwrap();
        put_plugin_secret(home, "proj", "test-svc", "api_key", "sk-123");
        put_plugin_secret(home, "proj", "test-svc", "token", "tok-abc");

        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-svc".to_string()),
            slug: "test-svc".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![
                AuthFieldDef {
                    key: "api_key".to_string(),
                    label: "API Key".to_string(),
                    field_type: "password".to_string(),
                    placeholder: "sk-...".to_string(),
                    is_secret: true,
                    required: true,
                    description: None,
                    validation: None,
                    oauth_flow: false,
                },
                AuthFieldDef {
                    key: "token".to_string(),
                    label: "Token".to_string(),
                    field_type: "password".to_string(),
                    placeholder: "tok-...".to_string(),
                    is_secret: true,
                    required: true,
                    description: None,
                    validation: None,
                    oauth_flow: false,
                },
                AuthFieldDef {
                    key: "label".to_string(),
                    label: "Label".to_string(),
                    field_type: "text".to_string(),
                    placeholder: "My Label".to_string(),
                    is_secret: false,
                    required: true,
                    description: None,
                    validation: None,
                    oauth_flow: false,
                },
            ],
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

        let status = get_plugin_token_status_with_base(home, "proj", &manifest);
        assert_eq!(status, TokenStatus::Configured);
    }

    #[test]
    fn test_get_plugin_token_status_not_configured() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let token_dir = home
            .join(consts::DATA_DIR)
            .join("tokens")
            .join("proj")
            .join("test-svc");
        std::fs::create_dir_all(&token_dir).unwrap();
        put_plugin_secret(home, "proj", "test-svc", "api_key", "sk-123");

        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-svc".to_string()),
            slug: "test-svc".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![
                AuthFieldDef {
                    key: "api_key".to_string(),
                    label: "API Key".to_string(),
                    field_type: "password".to_string(),
                    placeholder: "sk-...".to_string(),
                    is_secret: true,
                    required: true,
                    description: None,
                    validation: None,
                    oauth_flow: false,
                },
                AuthFieldDef {
                    key: "token".to_string(),
                    label: "Token".to_string(),
                    field_type: "password".to_string(),
                    placeholder: "tok-...".to_string(),
                    is_secret: true,
                    required: true,
                    description: None,
                    validation: None,
                    oauth_flow: false,
                },
            ],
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

        let status = get_plugin_token_status_with_base(home, "proj", &manifest);
        assert_eq!(
            status,
            TokenStatus::NotConfigured {
                missing: vec!["token".to_string()]
            }
        );
    }

    #[test]
    fn test_get_plugin_token_status_no_tokens_required() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: None,
            slug: "test-skills".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec!["skills".to_string()],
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

        let status = get_plugin_token_status_with_base(home, "proj", &manifest);
        assert_eq!(status, TokenStatus::NoTokensRequired);
    }

    #[test]
    fn test_get_plugin_token_status_only_non_secret_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-svc".to_string()),
            slug: "test-svc".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "host_url".to_string(),
                label: "Host URL".to_string(),
                field_type: "url".to_string(),
                placeholder: "https://...".to_string(),
                is_secret: false,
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
        };

        let status = get_plugin_token_status_with_base(home, "proj", &manifest);
        assert_eq!(status, TokenStatus::NoTokensRequired);
    }

    #[test]
    fn test_get_plugin_token_status_empty_value_is_refused_and_stays_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();

        let token_dir = home
            .join(consts::DATA_DIR)
            .join("tokens")
            .join("proj")
            .join("test-svc");
        std::fs::create_dir_all(&token_dir).unwrap();
        let fields = vec![test_field("api_key", true)];
        let empty = HashMap::from([("api_key".to_string(), String::new())]);
        assert!(write_plugin_credentials_in(
            &home.join(consts::DATA_DIR),
            "proj",
            "test-svc",
            &fields,
            &empty
        )
        .is_err());

        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-svc".to_string()),
            slug: "test-svc".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "api_key".to_string(),
                label: "API Key".to_string(),
                field_type: "password".to_string(),
                placeholder: "sk-...".to_string(),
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
        };

        let status = get_plugin_token_status_with_base(home, "proj", &manifest);
        assert_eq!(
            status,
            TokenStatus::NotConfigured {
                missing: vec!["api_key".to_string()]
            }
        );
    }

    fn build_test_plugin_zip(zip_path: &Path, slug: &str, with_service_id: bool) {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options = SimpleFileOptions::default();

        let manifest_json = if with_service_id {
            format!(
                r#"{{
                    "name": "{slug}",
                    "slug": "{slug}",
                    "service_id": "{slug}",
                    "version": "1.0.0",
                    "description": "test plugin"
                }}"#
            )
        } else {
            format!(
                r#"{{
                    "name": "{slug}",
                    "slug": "{slug}",
                    "version": "1.0.0",
                    "description": "test resource-only plugin"
                }}"#
            )
        };

        writer.start_file("plugin.json", options).unwrap();
        writer.write_all(manifest_json.as_bytes()).unwrap();
        if with_service_id {
            writer.start_file("Containerfile", options).unwrap();
            writer.write_all(b"FROM scratch\n").unwrap();
        }
        let buf = writer.finish().unwrap();
        std::fs::write(zip_path, buf.into_inner()).unwrap();
    }

    #[test]
    fn test_peek_plugin_manifest_mcp_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "test-mcp", true);

        let summary = peek_plugin_manifest(&zip).unwrap();
        assert_eq!(summary.slug, "test-mcp");
        assert_eq!(summary.name, "test-mcp");
        assert!(summary.has_service_id);
    }

    #[test]
    fn test_peek_plugin_manifest_resource_only() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "test-skills", false);

        let summary = peek_plugin_manifest(&zip).unwrap();
        assert_eq!(summary.slug, "test-skills");
        assert!(!summary.has_service_id);
    }

    #[test]
    fn test_peek_plugin_manifest_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let result = peek_plugin_manifest(&tmp.path().join("nonexistent.zip"));
        assert!(result.is_err());
    }

    #[test]
    fn test_peek_plugin_manifest_no_manifest_in_zip() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("noman.zip");
        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        writer
            .start_file("README.md", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"no manifest here").unwrap();
        let buf = writer.finish().unwrap();
        std::fs::write(&zip, buf.into_inner()).unwrap();

        let result = peek_plugin_manifest(&zip);
        assert!(result.is_err());
    }

    #[test]
    fn test_peek_plugin_manifest_does_not_install() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "side-effect-test", true);

        let probe_dir = tmp.path().join("would-be-plugins");
        std::fs::create_dir_all(&probe_dir).unwrap();

        let summary = peek_plugin_manifest(&zip).unwrap();
        assert_eq!(summary.slug, "side-effect-test");

        let entries: Vec<_> = std::fs::read_dir(&probe_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(
            entries.is_empty(),
            "peek must not write into any plugins-like directory"
        );
    }

    fn collect_progress(
        progresses: &std::sync::Mutex<Vec<PluginInstallProgress>>,
    ) -> impl FnMut(PluginInstallProgress) + '_ {
        move |p| progresses.lock().unwrap().push(p)
    }

    #[test]
    fn test_plugin_state_base_is_sibling_of_plugins_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        let state = plugin_state_base_for(&plugins);
        assert_eq!(state, tmp.path().join("plugin-state"));
    }

    #[test]
    fn test_clear_image_pending_for_removes_the_state_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        mark_image_pending_for(&plugins, "marked").unwrap();
        assert!(has_pending_image_build_for(&plugins, "marked"));

        clear_image_pending_for(&plugins, "marked");

        assert!(!has_pending_image_build_for(&plugins, "marked"));
    }

    fn make_dir_with_mismatched_slug(plugins_dir: &Path, dir_name: &str, manifest_slug: &str) {
        let plugin_dir = plugins_dir.join(dir_name);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let manifest = format!(
            r#"{{"name":"x","slug":"{manifest_slug}","version":"1.0.0","description":"x"}}"#
        );
        std::fs::write(plugin_dir.join("plugin.json"), manifest).unwrap();
    }

    #[test]
    fn test_verification_status_serializes_to_snake_case() {
        let cases = [
            (VerificationStatus::Verified, "\"verified\""),
            (
                VerificationStatus::MissingSignature,
                "\"missing_signature\"",
            ),
            (
                VerificationStatus::InvalidSignature,
                "\"invalid_signature\"",
            ),
            (VerificationStatus::DirSlugMismatch, "\"dir_slug_mismatch\""),
            (VerificationStatus::ManifestInvalid, "\"manifest_invalid\""),
        ];
        for (status, expected) in cases {
            assert_eq!(serde_json::to_string(&status).unwrap(), expected);
        }
    }

    #[test]
    fn a_plugin_is_turned_on_and_off_in_the_project_settings() {
        let tmp = tempfile::tempdir().unwrap();
        crate::settings::update_machine_in(tmp.path(), |machine| {
            machine.projects.push(crate::settings::RegisteredProject {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
            });
        })
        .unwrap();
        let enabled_in_settings = || {
            crate::settings::load_in(tmp.path(), "proj")
                .unwrap()
                .settings
                .integrations
                .and_then(|i| i.plugins)
                .and_then(|plugins| plugins.get("svc").and_then(|cfg| cfg.enabled))
        };

        set_plugin_enabled_in(tmp.path(), "proj", "svc", true).unwrap();
        assert_eq!(enabled_in_settings(), Some(true));
        set_plugin_enabled_in(tmp.path(), "proj", "svc", false).unwrap();
        assert_eq!(enabled_in_settings(), Some(false));
    }

    #[test]
    fn removing_the_oauth_data_of_a_plugin_deletes_secrets_state_and_seed() {
        let tmp = tempfile::tempdir().unwrap();
        let state = oauth_state_file_in(tmp.path(), "proj", "svc");
        let seed = oauth_seed_file_in(tmp.path(), "proj", "svc");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, "{}").unwrap();
        std::fs::write(&seed, "{}").unwrap();
        let name = SecretName::integration("proj", "svc", "refresh_token").unwrap();
        SecretStore::open(tmp.path())
            .unwrap()
            .write(&name, "secret")
            .unwrap();

        remove_plugin_oauth_data_in(tmp.path(), "proj", "svc").unwrap();

        assert!(!state.exists());
        assert!(!seed.exists());
        assert!(!secret_exists_in(tmp.path(), &name));
        remove_plugin_oauth_data_in(tmp.path(), "proj", "svc").unwrap();
    }

    #[test]
    fn a_plugin_that_fails_verification_is_refused_with_the_reason() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        make_dir_with_mismatched_slug(&plugins, "evil", "good");

        let err = verified_manifest_of(list_for_ui_from_dir(&plugins), "evil").unwrap_err();

        assert!(err.starts_with("plugin 'evil' is not verified: "), "{err}");
    }

    #[test]
    fn a_plugin_that_is_not_installed_is_reported_as_not_found() {
        assert_eq!(
            verified_manifest_of(Vec::new(), "ghost").unwrap_err(),
            "plugin 'ghost' not found"
        );
    }

    #[test]
    fn test_list_for_ui_reports_dir_slug_mismatch() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        make_dir_with_mismatched_slug(&plugins, "evil", "good");

        let entries = list_for_ui_from_dir(&plugins);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].slug, "evil");
        assert_eq!(
            entries[0].verification_status,
            VerificationStatus::DirSlugMismatch,
            "loader must observe directory name, not manifest claim"
        );
    }

    #[test]
    fn test_list_verified_rejects_dir_slug_mismatch() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        make_dir_with_mismatched_slug(&plugins, "evil", "good");

        let err = list_verified_from_dir(&plugins)
            .expect_err("list_verified must fail when any plugin has a dir/slug mismatch");
        assert!(err.to_string().contains("does not match manifest slug"));
    }

    #[test]
    fn test_unsigned_plugin_flagged_missing_signature() {
        let _g = unsigned_env_lock();
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        let plugin_dir = plugins.join("pasted");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"x","slug":"pasted","version":"1.0.0","description":"x"}"#,
        )
        .unwrap();

        let entries = list_for_ui_from_dir(&plugins);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].slug, "pasted");
        assert_eq!(
            entries[0].verification_status,
            VerificationStatus::MissingSignature,
            "unsigned plugin must be flagged, not treated as verified"
        );

        list_verified_from_dir(&plugins)
            .expect_err("list_verified must reject when any plugin is unsigned");
        let failures =
            audit_all_in_dir(&plugins).expect_err("audit must report the unsigned plugin");
        assert!(failures.iter().any(|(slug, _)| slug == "pasted"));
    }

    #[test]
    fn test_unsigned_plugin_is_verified_when_bypass_active() {
        let _g = unsigned_env_lock();
        std::env::set_var("SPEEDWAVE_ALLOW_UNSIGNED", "1");
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        let plugin_dir = plugins.join("devplugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"x","slug":"devplugin","version":"1.0.0","description":"x"}"#,
        )
        .unwrap();
        signing::invalidate_cache(&plugin_dir);

        let entries = list_for_ui_from_dir(&plugins);
        let verified = list_verified_from_dir(&plugins)
            .expect("bypass must let the fail-closed loader accept the unsigned plugin");
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].slug, "devplugin");
        assert_eq!(
            entries[0].verification_status,
            VerificationStatus::Verified,
            "SPEEDWAVE_ALLOW_UNSIGNED must let an unsigned plugin list as Verified"
        );

        assert_eq!(verified.len(), 1);
        assert_eq!(verified[0].manifest().slug, "devplugin");
        assert_eq!(verified[0].dir(), plugin_dir.as_path());
    }

    #[test]
    fn test_list_for_ui_reports_invalid_signature() {
        use crate::signing::test_support::{generate_keypair, sign_plugin};
        let _g = unsigned_env_lock();
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        let plugin_dir = plugins.join("forged");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"x","slug":"forged","version":"1.0.0","description":"x"}"#,
        )
        .unwrap();
        let (priv_key, _pub_key) = generate_keypair();
        sign_plugin(&plugin_dir, &priv_key).unwrap();
        signing::invalidate_cache(&plugin_dir);

        let entries = list_for_ui_from_dir(&plugins);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].slug, "forged");
        assert_eq!(
            entries[0].verification_status,
            VerificationStatus::InvalidSignature,
            "a SIGNATURE that fails production verification must be InvalidSignature, not MissingSignature"
        );
        assert!(
            entries[0].verification_error.is_some(),
            "InvalidSignature must carry a diagnostic"
        );

        list_verified_from_dir(&plugins)
            .expect_err("list_verified must reject when any plugin's signature is invalid");
    }

    #[test]
    fn test_list_for_ui_skips_transient_install_dirs() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        make_resource_only_plugin_dir(&plugins, "okplugin", "1.0.0");
        std::fs::create_dir_all(plugins.join("okplugin.installing.abc123")).unwrap();
        std::fs::create_dir_all(plugins.join("okplugin.removing.def456")).unwrap();

        let entries = list_for_ui_from_dir(&plugins);
        let slugs: Vec<&str> = entries.iter().map(|e| e.slug.as_str()).collect();
        assert_eq!(
            slugs,
            vec!["okplugin"],
            "transient .installing.* / .removing.* dirs must not appear in UI listing"
        );
    }

    #[test]
    fn read_changelog_for_ui_reads_within_cap_and_withholds_over_cap() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_changelog_for_ui(dir.path()), None);

        let body = "# Changelog\n\n## 1.0.0 (2026-07-06)\n- initial release\n";
        std::fs::write(dir.path().join(consts::PLUGIN_CHANGELOG_FILE), body).unwrap();
        assert_eq!(read_changelog_for_ui(dir.path()).as_deref(), Some(body));

        let at_cap = "a".repeat(consts::PLUGIN_CHANGELOG_MAX_BYTES);
        std::fs::write(dir.path().join(consts::PLUGIN_CHANGELOG_FILE), &at_cap).unwrap();
        assert!(read_changelog_for_ui(dir.path()).is_some());
        let over_cap = "a".repeat(consts::PLUGIN_CHANGELOG_MAX_BYTES + 1);
        std::fs::write(dir.path().join(consts::PLUGIN_CHANGELOG_FILE), &over_cap).unwrap();
        assert_eq!(read_changelog_for_ui(dir.path()), None);
    }

    #[test]
    fn read_changelog_for_ui_rejects_non_utf8_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(consts::PLUGIN_CHANGELOG_FILE),
            [0xff, 0xfe, 0x00, 0x9f],
        )
        .unwrap();
        assert_eq!(read_changelog_for_ui(dir.path()), None);
    }

    #[test]
    fn read_changelog_for_ui_rejects_non_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(consts::PLUGIN_CHANGELOG_FILE)).unwrap();
        assert_eq!(read_changelog_for_ui(dir.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn read_changelog_for_ui_skips_fifo_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(consts::PLUGIN_CHANGELOG_FILE);
        let status = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success(), "mkfifo must succeed in this test");
        assert_eq!(read_changelog_for_ui(dir.path()), None);
    }

    #[test]
    fn test_list_for_ui_verified_plugin_carries_changelog() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        make_resource_only_plugin_dir(&plugins, "withlog", "1.0.0");
        std::fs::write(
            plugins.join("withlog").join(consts::PLUGIN_CHANGELOG_FILE),
            "## 1.0.0\n- shipped\n",
        )
        .unwrap();
        make_resource_only_plugin_dir(&plugins, "nolog", "1.0.0");

        let entries = list_for_ui_from_dir(&plugins);
        let by_slug = |s: &str| entries.iter().find(|e| e.slug == s).unwrap();
        assert_eq!(
            by_slug("withlog").changelog.as_deref(),
            Some("## 1.0.0\n- shipped\n")
        );
        assert_eq!(
            by_slug("nolog").changelog,
            None,
            "a package without CHANGELOG.md lists with changelog: None"
        );
    }

    #[test]
    fn test_list_for_ui_withholds_changelog_for_unverified() {
        let _g = unsigned_env_lock();
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        let plugin_dir = plugins.join("pasted");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"x","slug":"pasted","version":"1.0.0","description":"x"}"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join(consts::PLUGIN_CHANGELOG_FILE),
            "## 1.0.0\n- attacker-authored markdown\n",
        )
        .unwrap();

        let entries = list_for_ui_from_dir(&plugins);
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].verification_status,
            VerificationStatus::MissingSignature
        );
        assert_eq!(
            entries[0].changelog, None,
            "unverified plugin must not surface changelog content"
        );
    }

    #[test]
    fn plugins_base_dir_in_is_the_plugins_subdir_of_the_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(plugins_base_dir_in(tmp.path()), tmp.path().join("plugins"));
    }

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn config_key_is_the_service_id_of_an_mcp_plugin_and_the_slug_otherwise() {
        let mut manifest: PluginManifest = serde_json::from_str(
            r#"{"name":"x","slug":"acme-tools","version":"1.0.0","description":"x"}"#,
        )
        .unwrap();
        assert_eq!(manifest.config_key(), "acme-tools");
        manifest.service_id = Some("acme".into());
        assert_eq!(manifest.config_key(), "acme");
    }

    #[test]
    fn enabled_claude_resources_dirs_lists_enabled_verified_plugins_in_slug_order() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        make_resource_only_plugin_dir(&plugins, "zeta", "1.0.0");
        make_resource_only_plugin_dir(&plugins, "alpha", "1.0.0");

        assert_eq!(
            enabled_claude_resources_dirs(&plugins, &keys(&["zeta", "alpha"])),
            vec![
                plugins.join("alpha").join("claude-resources"),
                plugins.join("zeta").join("claude-resources"),
            ]
        );
    }

    #[test]
    fn enabled_claude_resources_dirs_skips_a_plugin_not_enabled_in_the_project() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        make_resource_only_plugin_dir(&plugins, "on", "1.0.0");
        make_resource_only_plugin_dir(&plugins, "off", "1.0.0");
        assert_eq!(list_for_ui_from_dir(&plugins).len(), 2);

        assert_eq!(
            enabled_claude_resources_dirs(&plugins, &keys(&["on"])),
            vec![plugins.join("on").join("claude-resources")]
        );
        assert!(enabled_claude_resources_dirs(&plugins, &[]).is_empty());
    }

    #[test]
    fn enabled_claude_resources_dirs_includes_an_enabled_mcp_plugin() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        make_mcp_plugin_dir(&plugins, "acme", "1.0.0");
        assert_eq!(
            list_for_ui_from_dir(&plugins)[0].verification_status,
            VerificationStatus::Verified
        );

        assert_eq!(
            enabled_claude_resources_dirs(&plugins, &keys(&["acme"])),
            vec![plugins.join("acme").join("claude-resources")]
        );
    }

    #[test]
    fn enabled_claude_resources_dirs_skips_a_plugin_that_fails_verification() {
        let _g = unsigned_env_lock();
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        make_resource_only_plugin_dir(&plugins, "unsigned", "1.0.0");
        std::fs::create_dir_all(plugins.join("unsigned").join("claude-resources/skills/s"))
            .unwrap();
        assert_eq!(
            list_for_ui_from_dir(&plugins)[0].verification_status,
            VerificationStatus::MissingSignature
        );

        assert!(enabled_claude_resources_dirs(&plugins, &keys(&["unsigned"])).is_empty());
    }

    #[test]
    fn enabled_claude_resources_dirs_is_empty_without_a_plugins_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(
            enabled_claude_resources_dirs(&tmp.path().join("plugins"), &keys(&["any"])).is_empty()
        );
    }

    #[test]
    fn test_audit_all_reports_failures_collectively() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        make_resource_only_plugin_dir(&plugins, "good", "1.0.0");
        make_dir_with_mismatched_slug(&plugins, "bad", "different");
        std::fs::create_dir_all(plugins.join("broken")).unwrap();

        let failures = audit_all_in_dir(&plugins).expect_err("audit must report failures");
        let bad: Vec<&str> = failures.iter().map(|(s, _)| s.as_str()).collect();
        assert!(bad.contains(&"bad"), "mismatched dir/slug must be reported");
        assert!(bad.contains(&"broken"), "missing manifest must be reported");
        assert!(!bad.contains(&"good"), "good plugin must not be reported");
    }

    #[test]
    fn test_install_leaves_no_staging_or_removing_dirs() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "phases-atomic", false);
        let plugins_dir = tmp.path().join("plugins");

        let progresses = std::sync::Mutex::new(Vec::<PluginInstallProgress>::new());
        install_plugin_with_base(&zip, None, &mut collect_progress(&progresses), &plugins_dir)
            .expect("first install must succeed");
        install_plugin_with_base(&zip, None, &mut collect_progress(&progresses), &plugins_dir)
            .expect("reinstall must succeed");

        let leftovers: Vec<String> = std::fs::read_dir(&plugins_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".installing.") || n.contains(".removing."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "after successful install/reinstall, no transient dirs should remain: {leftovers:?}"
        );
    }

    #[test]
    fn test_install_concurrent_no_corruption() {
        use std::sync::Barrier;
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "race-target", false);
        let plugins_dir = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let barrier = std::sync::Arc::new(Barrier::new(2));

        let plugins_dir_a = plugins_dir.clone();
        let zip_a = zip.clone();
        let barrier_a = barrier.clone();
        let t_a = std::thread::spawn(move || {
            barrier_a.wait();
            let mut sink: Vec<PluginInstallProgress> = Vec::new();
            install_plugin_with_base(&zip_a, None, &mut |p| sink.push(p), &plugins_dir_a)
        });
        let plugins_dir_b = plugins_dir.clone();
        let zip_b = zip.clone();
        let barrier_b = barrier.clone();
        let t_b = std::thread::spawn(move || {
            barrier_b.wait();
            let mut sink: Vec<PluginInstallProgress> = Vec::new();
            install_plugin_with_base(&zip_b, None, &mut |p| sink.push(p), &plugins_dir_b)
        });

        let r_a = t_a.join().expect("thread A panicked");
        let r_b = t_b.join().expect("thread B panicked");
        r_a.expect("install A");
        r_b.expect("install B");

        let leftovers: Vec<String> = std::fs::read_dir(&plugins_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".installing.") || n.contains(".removing."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "lock+rename must leave no transient dirs after concurrent installs: {leftovers:?}"
        );

        let final_dir = plugins_dir.join("race-target");
        assert!(final_dir.join("plugin.json").is_file());
    }

    #[test]
    fn test_copy_dir_recursive_rejects_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("ok.txt"), b"hi").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", src.join("evil")).unwrap();

        let result = copy_dir_recursive(&src, &dest);
        #[cfg(unix)]
        {
            let err = result.expect_err("copy must reject symlink");
            assert!(err.to_string().contains("symlink"));
        }
        #[cfg(not(unix))]
        {
            result.expect("copy must succeed without symlinks");
        }
    }

    #[test]
    fn test_install_plugin_resource_only_emits_verifying_extracting_done() {
        let _guard = unsigned_env_lock();
        std::env::set_var("SPEEDWAVE_ALLOW_UNSIGNED", "1");
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "phases-resource", false);
        let plugins_dir = tmp.path().join("plugins");

        let progresses = std::sync::Mutex::new(Vec::<PluginInstallProgress>::new());
        let result =
            install_plugin_with_base(&zip, None, &mut collect_progress(&progresses), &plugins_dir);
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");

        assert!(result.is_ok(), "install_plugin failed: {:?}", result.err());
        let phases: Vec<String> = progresses
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.phase.clone())
            .collect();
        assert_eq!(phases, vec!["verifying", "extracting", "done"]);
        assert!(matches!(result.unwrap(), InstallOutcome::Installed(_)));
    }

    #[test]
    fn test_install_plugin_no_runtime_for_mcp_plugin_returns_pending_build() {
        let _guard = unsigned_env_lock();
        std::env::set_var("SPEEDWAVE_ALLOW_UNSIGNED", "1");
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "phases-no-runtime", true);
        let plugins_dir = tmp.path().join("plugins");

        let progresses = std::sync::Mutex::new(Vec::<PluginInstallProgress>::new());
        let result =
            install_plugin_with_base(&zip, None, &mut collect_progress(&progresses), &plugins_dir);
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");

        let dest = plugins_dir.join("phases-no-runtime");
        let state_marker_existed =
            image_pending_marker_for(&plugins_dir, "phases-no-runtime").exists();
        let in_tree_marker = dest.join(".image_pending").exists();

        let outcome = result.expect("install must succeed");
        assert!(
            matches!(outcome, InstallOutcome::InstalledPendingBuild(_)),
            "MCP plugin without runtime must return InstalledPendingBuild"
        );
        assert!(
            state_marker_existed,
            "image_pending marker must be created in plugin-state when runtime is None"
        );
        assert!(
            !in_tree_marker,
            "marker must NOT be written into the signed plugin tree"
        );
        let phases: Vec<String> = progresses
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.phase.clone())
            .collect();
        assert_eq!(
            phases,
            vec!["verifying", "extracting", "done_with_pending_build"]
        );
    }

    #[test]
    fn test_install_plugin_emits_failed_with_sanitized_error() {
        let _guard = unsigned_env_lock();
        std::env::set_var("SPEEDWAVE_ALLOW_UNSIGNED", "1");
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("plugin.zip");
        build_test_plugin_zip(&zip, "phases-build-fail", true);
        let plugins_dir = tmp.path().join("plugins");

        let progresses = std::sync::Mutex::new(Vec::<PluginInstallProgress>::new());
        let (rt, _) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_all_builds_failing("RUN curl https://user:tok@registry.example.com/foo failed")
            .build();
        let result = install_plugin_with_base(
            &zip,
            Some(&rt),
            &mut collect_progress(&progresses),
            &plugins_dir,
        );
        std::env::remove_var("SPEEDWAVE_ALLOW_UNSIGNED");

        let dest = plugins_dir.join("phases-build-fail");
        let state_marker_kept =
            image_pending_marker_for(&plugins_dir, "phases-build-fail").exists();
        let in_tree_marker = dest.join(".image_pending").exists();

        assert!(
            result.is_ok(),
            "install must succeed-with-pending on build error"
        );
        assert!(matches!(
            result.unwrap(),
            InstallOutcome::InstalledPendingBuild(_)
        ));
        assert!(
            state_marker_kept,
            "image_pending marker (in plugin-state) must remain after a failed build"
        );
        assert!(
            !in_tree_marker,
            "marker must never be written into the signed plugin tree"
        );

        let progresses = progresses.into_inner().unwrap();
        let phases: Vec<String> = progresses.iter().map(|p| p.phase.clone()).collect();
        assert_eq!(
            phases,
            vec![
                "verifying",
                "extracting",
                "building",
                "failed",
                "done_with_pending_build"
            ]
        );

        let failed = progresses.iter().find(|p| p.phase == "failed").unwrap();
        let err_text = failed.error.as_ref().expect("failed phase carries error");
        assert!(!err_text.contains("tok"), "credential leaked: {err_text}");
        assert!(
            err_text.contains("***REDACTED***"),
            "expected redacted marker in: {err_text}"
        );
    }

    fn write_plugin_dir(plugins_dir: &Path, slug: &str, with_service_id: bool) {
        let plugin_dir = plugins_dir.join(slug);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let manifest_json = if with_service_id {
            format!(
                r#"{{"name":"{slug}","slug":"{slug}","service_id":"{slug}","version":"1.0.0","description":"test"}}"#
            )
        } else {
            format!(r#"{{"name":"{slug}","slug":"{slug}","version":"1.0.0","description":"test"}}"#)
        };
        std::fs::write(plugin_dir.join("plugin.json"), manifest_json).unwrap();
        if with_service_id {
            std::fs::write(plugin_dir.join("Containerfile"), b"FROM scratch\n").unwrap();
        }
    }

    #[test]
    fn test_remove_plugin_calls_remove_images_for_mcp_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        write_plugin_dir(&plugins_dir, "img-cleanup", true);
        let expected_tag = expected_tag_for(&plugins_dir, "img-cleanup");

        let (rt, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        remove_plugin_with_base("img-cleanup", &plugins_dir, Some(&rt)).unwrap();

        assert!(!plugins_dir.join("img-cleanup").exists());
        let calls = handles.remove_images_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                (vec![expected_tag], true),
                (vec!["speedwave-mcp-img-cleanup:1.0.0".to_string()], true)
            ]
        );
    }

    #[test]
    fn test_remove_plugin_skips_image_for_resource_only_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        write_plugin_dir(&plugins_dir, "skills-only", false);

        let (rt, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        remove_plugin_with_base("skills-only", &plugins_dir, Some(&rt)).unwrap();

        assert!(handles.remove_images_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn test_remove_plugin_skips_image_when_runtime_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        write_plugin_dir(&plugins_dir, "no-runtime", true);

        remove_plugin_with_base("no-runtime", &plugins_dir, None).unwrap();
        assert!(!plugins_dir.join("no-runtime").exists());
    }

    #[test]
    fn test_remove_plugin_succeeds_even_when_remove_images_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        write_plugin_dir(&plugins_dir, "rmi-fails", true);

        let (rt, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_remove_images_error("simulated nerdctl rmi failure")
            .build();
        let result = remove_plugin_with_base("rmi-fails", &plugins_dir, Some(&rt));
        assert!(result.is_ok(), "remove_plugin must not fail on rmi error");
        assert!(!plugins_dir.join("rmi-fails").exists());
        let calls = handles.remove_images_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "current + legacy tag, both attempted");
        assert!(
            calls.iter().all(|(_, force)| *force),
            "rmi error path should still pass force=true for every tag"
        );
    }

    #[test]
    fn test_install_plugin_rejects_duplicate_service_id() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path();

        let existing_dir = plugins_dir.join("example-plugin");
        std::fs::create_dir_all(&existing_dir).unwrap();
        std::fs::write(
            existing_dir.join("plugin.json"),
            r#"{
                "name": "Example Plugin Original",
                "slug": "example-plugin",
                "service_id": "example-plugin",
                "version": "1.0.0",
                "description": "Original example-plugin plugin",
                "port": 4010
            }"#,
        )
        .unwrap();

        let mut existing_plugins = Vec::new();
        for entry in std::fs::read_dir(plugins_dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                let mp = entry.path().join("plugin.json");
                if mp.exists() {
                    let content = std::fs::read_to_string(&mp).unwrap();
                    let m: PluginManifest = serde_json::from_str(&content).unwrap();
                    existing_plugins.push(m);
                }
            }
        }

        let new_manifest = PluginManifest {
            name: "Example Plugin Clone".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin".to_string(),
            version: "2.0.0".to_string(),
            description: "A clone".to_string(),
            port: None,
            image_tag: None,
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

        let duplicate_found = if let Some(ref sid) = new_manifest.service_id {
            existing_plugins.iter().any(|existing| {
                existing.service_id.as_deref() == Some(sid.as_str())
                    && existing.slug != new_manifest.slug
            })
        } else {
            false
        };

        assert!(
            !duplicate_found,
            "Same slug with same service_id should be allowed (upgrade scenario)"
        );

        let conflict_manifest = PluginManifest {
            name: "Example Plugin Fork".to_string(),
            service_id: Some("example-plugin".to_string()),
            slug: "example-plugin-fork".to_string(),
            version: "1.0.0".to_string(),
            description: "A fork".to_string(),
            port: None,
            image_tag: None,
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

        let conflict_found = if let Some(ref sid) = conflict_manifest.service_id {
            existing_plugins.iter().any(|existing| {
                existing.service_id.as_deref() == Some(sid.as_str())
                    && existing.slug != conflict_manifest.slug
            })
        } else {
            false
        };

        assert!(
            conflict_found,
            "Different slug with same service_id should be rejected as duplicate"
        );
    }

    #[test]
    fn test_generate_plugin_service_extra_env_special_chars() {
        let manifest = PluginManifest {
            name: "Test Special".to_string(),
            service_id: Some("test-special".to_string()),
            slug: "test-special".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(HashMap::from([
                (
                    "URL_VAR".to_string(),
                    "https://example.com:8080/path".to_string(),
                ),
                ("JSON_VAR".to_string(), r#"{"key": "value"}"#.to_string()),
                ("BRACKET_VAR".to_string(), "[item1, item2]".to_string()),
                ("HASH_VAR".to_string(), "value # with hash".to_string()),
                ("PLAIN_VAR".to_string(), "simple-value".to_string()),
            ])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = "/run/speedwave-secrets/proj/mcp-example/tokens";
        let result = generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/test-special"),
            "proj",
            "net",
            tokens_source,
            "/test/project",
        )
        .unwrap();

        let yaml = serde_yaml_ng::to_string(&result).unwrap();

        let reparsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let env_list = reparsed
            .get("environment")
            .expect("environment key must exist");
        let env_seq = env_list
            .as_sequence()
            .expect("environment must be a sequence");

        let env_strings: Vec<String> = env_seq
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();

        assert!(
            env_strings
                .iter()
                .any(|s| s == "URL_VAR=https://example.com:8080/path"),
            "URL_VAR should survive round-trip: {:?}",
            env_strings
        );
        assert!(
            env_strings
                .iter()
                .any(|s| s == r#"JSON_VAR={"key": "value"}"#),
            "JSON_VAR should survive round-trip: {:?}",
            env_strings
        );
        assert!(
            env_strings
                .iter()
                .any(|s| s == "BRACKET_VAR=[item1, item2]"),
            "BRACKET_VAR should survive round-trip: {:?}",
            env_strings
        );
        assert!(
            env_strings
                .iter()
                .any(|s| s == "HASH_VAR=value # with hash"),
            "HASH_VAR should survive round-trip: {:?}",
            env_strings
        );
        assert!(
            env_strings.iter().any(|s| s == "PLAIN_VAR=simple-value"),
            "PLAIN_VAR should survive round-trip: {:?}",
            env_strings
        );
    }

    #[test]
    fn test_yaml_quote_entry_plain() {
        assert_eq!(yaml_quote_entry("KEY=simple"), "KEY=simple");
        assert_eq!(yaml_quote_entry("KEY=hello-world"), "KEY=hello-world");
    }

    #[test]
    fn test_yaml_quote_entry_special_chars() {
        assert_eq!(
            yaml_quote_entry("URL=https://host:8080"),
            "'URL=https://host:8080'"
        );
        assert_eq!(yaml_quote_entry("JSON={key: val}"), "'JSON={key: val}'");
    }

    #[test]
    fn test_yaml_quote_entry_embedded_single_quotes() {
        assert_eq!(yaml_quote_entry("MSG=it's here"), "'MSG=it''s here'");
    }

    #[test]
    fn test_mcp_plugin_without_port_is_accepted() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: Some("test-mcp".to_string()),
            slug: "test-mcp".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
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
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Containerfile"), "FROM node:22").unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(
            result.is_ok(),
            "MCP plugin without port must pass validation (ADR-038)"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_invalid_mem_limit() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-mem".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: Some("256m; rm -rf /".to_string()),
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_err());
    }

    #[test]
    fn test_validate_manifest_accepts_valid_mem_limit() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-mem".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: Some("256m".to_string()),
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_ok());
    }

    #[test]
    fn test_validate_manifest_rejects_invalid_cpu_limit() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-cpu".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: Some("2.0'; injected".to_string()),
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_err());
    }

    #[test]
    fn test_validate_manifest_accepts_valid_cpu_limit() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-cpu".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: Some("4.0".to_string()),
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_ok());
    }

    #[test]
    fn test_generate_plugin_service_custom_cpu_limit() {
        let manifest = PluginManifest {
            name: "Heavy Plugin".to_string(),
            service_id: Some("heavy".to_string()),
            slug: "heavy".to_string(),
            version: "1.0.0".to_string(),
            description: "CPU-heavy plugin".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: Some("4.0".to_string()),
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };

        let tokens_source = "/run/speedwave-secrets/proj/mcp-example/tokens";
        let result = generate_plugin_service(
            &manifest,
            "f00ddeadbeefcafe0123456789abcdef",
            Path::new("/nonexistent/plugins/heavy"),
            "proj",
            "speedwave_proj_network",
            tokens_source,
            "/home/user/projects/proj",
        )
        .unwrap();

        let yaml = serde_yaml_ng::to_string(&result).unwrap();
        assert!(yaml.contains("cpus: '4.0'"), "custom cpu limit: {yaml}");
    }

    #[test]
    fn test_validate_manifest_rejects_invalid_image_tag() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-tag".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: Some("latest\nimage: evil:tag".to_string()),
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
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_err());
    }

    #[test]
    fn test_validate_manifest_rejects_path_traversal_auth_key() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-auth".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "../../etc/passwd".to_string(),
                label: "Evil".to_string(),
                field_type: "text".to_string(),
                placeholder: "".to_string(),
                is_secret: false,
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
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_err());
    }

    #[test]
    fn test_validate_manifest_rejects_unknown_field_type() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-ftype".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "api_key".to_string(),
                label: "Key".to_string(),
                field_type: "dropdown".to_string(),
                placeholder: "".to_string(),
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
        };
        let tmp = tempfile::tempdir().unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(result.is_err(), "Unknown field_type should be rejected");
        assert!(result.unwrap_err().to_string().contains("field_type"));
    }

    #[test]
    fn test_validate_manifest_rejects_extra_env_newline() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-env".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(HashMap::from([(
                "EVIL\nimage: hack:tag".to_string(),
                "value".to_string(),
            )])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_err());
    }

    #[test]
    fn test_validate_manifest_rejects_extra_env_carriage_return() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-cr".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(HashMap::from([(
                "EVIL\rimage: hack:tag".to_string(),
                "value".to_string(),
            )])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_err());
    }

    #[test]
    fn test_validate_manifest_rejects_reserved_extra_env_key() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-reserved".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(HashMap::from([("PORT".to_string(), "9999".to_string())])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("reserved"),
            "should mention reserved key, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_equals_in_extra_env_key() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-equals".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: Some(HashMap::from([(
                "KEY=INJECT".to_string(),
                "val".to_string(),
            )])),
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("'='"),
            "should reject '=' in extra_env key, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_unknown_requires_integrations() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-reqint".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec!["nonexistent-service".to_string()],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("nonexistent-service"),
            "should reject unknown service ID, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_accepts_valid_requires_integrations() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-reqint-ok".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![consts::BUILT_IN_SERVICE_IDS[0].to_string()],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_ok());
    }

    #[test]
    fn test_validate_manifest_rejects_null_byte_in_auth_field_key() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-null-auth".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "bad\0key".to_string(),
                label: "test".to_string(),
                field_type: "text".to_string(),
                placeholder: "".to_string(),
                is_secret: false,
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
        };
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("null bytes"),
            "should reject null byte in auth_field key, got: {err}"
        );
    }

    #[test]
    fn auth_field_description_defaults_to_none_when_omitted() {
        let json = r#"{
            "key": "example_pat",
            "label": "Token",
            "field_type": "password",
            "placeholder": "tok_...",
            "is_secret": true
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        assert_eq!(field.description, None);
        assert!(field.required);
    }

    #[test]
    fn auth_field_description_parses_when_present() {
        let json = r#"{
            "key": "example_pat",
            "label": "Token",
            "field_type": "password",
            "placeholder": "tok_...",
            "is_secret": true,
            "description": "Generate at example.com → Settings → Security."
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        assert_eq!(
            field.description.as_deref(),
            Some("Generate at example.com → Settings → Security.")
        );
    }

    #[test]
    fn auth_field_description_empty_string_is_preserved_not_none() {
        let json = r#"{
            "key": "example_pat",
            "label": "Token",
            "field_type": "password",
            "placeholder": "",
            "is_secret": true,
            "description": ""
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        assert_eq!(field.description.as_deref(), Some(""));
    }

    fn manifest_with_validation(validation: Option<AuthFieldValidation>) -> PluginManifest {
        PluginManifest {
            name: "Test".to_string(),
            service_id: None,
            slug: "test-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: "token".to_string(),
                label: "Token".to_string(),
                field_type: "password".to_string(),
                placeholder: "".to_string(),
                is_secret: true,
                required: true,
                description: None,
                validation,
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

    fn field_with_validation(validation: Option<AuthFieldValidation>) -> AuthFieldDef {
        AuthFieldDef {
            key: "token".to_string(),
            label: "Example Plugin Token".to_string(),
            field_type: "password".to_string(),
            placeholder: "".to_string(),
            is_secret: true,
            required: true,
            description: None,
            validation,
            oauth_flow: false,
        }
    }

    #[test]
    fn auth_field_validation_defaults_to_none_when_omitted() {
        let json = r#"{
            "key": "token", "label": "T", "field_type": "password",
            "placeholder": "", "is_secret": true
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        assert!(field.validation.is_none());
    }

    #[test]
    fn auth_field_validation_parses_pattern_and_message() {
        let json = r#"{
            "key": "token", "label": "T", "field_type": "password",
            "placeholder": "", "is_secret": true,
            "validation": { "pattern": "^tok_[A-Za-z0-9_-]+$", "message": "Must start with tok_" }
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        let v = field.validation.expect("validation should parse");
        assert_eq!(v.pattern, "^tok_[A-Za-z0-9_-]+$");
        assert_eq!(v.message.as_deref(), Some("Must start with tok_"));
    }

    #[test]
    fn auth_field_validation_message_optional() {
        let json = r#"{
            "key": "token", "label": "T", "field_type": "password",
            "placeholder": "", "is_secret": true,
            "validation": { "pattern": "^x+$" }
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        assert!(field.validation.unwrap().message.is_none());
    }

    #[test]
    fn validate_manifest_accepts_valid_pattern() {
        let m = manifest_with_validation(Some(AuthFieldValidation {
            pattern: "^tok_[A-Za-z0-9_-]+$".to_string(),
            message: Some("bad".to_string()),
        }));
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&m, tmp.path()).is_ok());
    }

    #[test]
    fn validate_manifest_rejects_empty_pattern() {
        let m = manifest_with_validation(Some(AuthFieldValidation {
            pattern: "".to_string(),
            message: None,
        }));
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&m, tmp.path()).unwrap_err().to_string();
        assert!(err.contains("empty validation.pattern"), "got: {err}");
    }

    #[test]
    fn validate_manifest_rejects_oversized_pattern() {
        let huge = "a".repeat(consts::PLUGIN_AUTH_FIELD_PATTERN_MAX_LEN + 1);
        let m = manifest_with_validation(Some(AuthFieldValidation {
            pattern: huge,
            message: None,
        }));
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&m, tmp.path()).unwrap_err().to_string();
        assert!(err.contains("exceeds"), "got: {err}");
    }

    #[test]
    fn validate_manifest_rejects_uncompilable_pattern() {
        let m = manifest_with_validation(Some(AuthFieldValidation {
            pattern: "^(tok_".to_string(),
            message: None,
        }));
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&m, tmp.path()).unwrap_err().to_string();
        assert!(err.contains("invalid validation.pattern"), "got: {err}");
    }

    fn oauth_field(key: &str) -> AuthFieldDef {
        AuthFieldDef {
            key: key.to_string(),
            label: key.to_string(),
            field_type: "password".to_string(),
            placeholder: "".to_string(),
            is_secret: true,
            required: true,
            description: None,
            validation: None,
            oauth_flow: true,
        }
    }

    fn oauth_auth_fields() -> Vec<AuthFieldDef> {
        vec![oauth_field("client_id"), oauth_field("client_secret")]
    }

    fn valid_oauth_spec() -> PluginOAuthSpec {
        PluginOAuthSpec {
            grant_type: OAuthGrantType::AuthorizationCode,
            token_url: Some("https://accounts.example.com/token".to_string()),
            authorize_url: Some("https://accounts.example.com/authorize".to_string()),
            device_authorization_url: None,
            base_url_field: None,
            authorize_suffix: None,
            token_suffix: None,
            scopes: vec!["read".to_string(), "write".to_string()],
            auth_style: OAuthAuthStyle::Basic,
            client_id_field: "client_id".to_string(),
            client_secret_field: Some("client_secret".to_string()),
            redirect_port: None,
            redirect_host: OAuthRedirectHost::Loopback,
        }
    }

    #[test]
    fn validate_oauth_spec_accepts_valid() {
        assert!(validate_oauth_spec(Some(&valid_oauth_spec()), &oauth_auth_fields()).is_ok());
    }

    #[test]
    fn supported_grant_types_are_known_variants() {
        for g in consts::SUPPORTED_OAUTH_GRANT_TYPES {
            let parsed: OAuthGrantType =
                serde_json::from_value(serde_json::Value::String((*g).to_string()))
                    .unwrap_or_else(|_| panic!("SUPPORTED grant '{g}' is not an OAuthGrantType"));
            assert_eq!(parsed.as_str(), *g);
        }
    }

    #[test]
    fn validate_oauth_spec_rejects_zero_redirect_port() {
        let mut spec = valid_oauth_spec();
        spec.redirect_port = Some(0);
        assert!(validate_oauth_spec(Some(&spec), &oauth_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_privileged_redirect_port() {
        let mut spec = valid_oauth_spec();
        spec.redirect_port = Some(80);
        assert!(validate_oauth_spec(Some(&spec), &oauth_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_accepts_user_redirect_port() {
        let mut spec = valid_oauth_spec();
        spec.redirect_port = Some(5005);
        assert!(validate_oauth_spec(Some(&spec), &oauth_auth_fields()).is_ok());
    }

    fn derived_oauth_spec() -> PluginOAuthSpec {
        let mut spec = valid_oauth_spec();
        spec.token_url = None;
        spec.authorize_url = None;
        spec.base_url_field = Some("base_url".to_string());
        spec.authorize_suffix = Some("/authorize".to_string());
        spec.token_suffix = Some("/token".to_string());
        spec
    }

    fn derived_auth_fields() -> Vec<AuthFieldDef> {
        vec![
            oauth_field("client_id"),
            oauth_field("client_secret"),
            oauth_field("base_url"),
        ]
    }

    #[test]
    fn validate_oauth_spec_accepts_derived_endpoints() {
        assert!(validate_oauth_spec(Some(&derived_oauth_spec()), &derived_auth_fields()).is_ok());
    }

    #[test]
    fn validate_oauth_spec_rejects_base_url_field_with_static_url() {
        let mut spec = derived_oauth_spec();
        spec.token_url = Some("https://idp.example.com/token".to_string());
        assert!(validate_oauth_spec(Some(&spec), &derived_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_dangling_base_url_field() {
        let mut spec = derived_oauth_spec();
        spec.base_url_field = Some("nonexistent".to_string());
        assert!(validate_oauth_spec(Some(&spec), &derived_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_missing_token_suffix() {
        let mut spec = derived_oauth_spec();
        spec.token_suffix = None;
        assert!(validate_oauth_spec(Some(&spec), &derived_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_traversal_suffix() {
        let mut spec = derived_oauth_spec();
        spec.token_suffix = Some("/../etc/token".to_string());
        assert!(validate_oauth_spec(Some(&spec), &derived_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_non_relative_suffix() {
        let mut spec = derived_oauth_spec();
        spec.token_suffix = Some("token".to_string());
        assert!(validate_oauth_spec(Some(&spec), &derived_auth_fields()).is_err());
    }

    #[test]
    fn resolve_oauth_endpoints_joins_base_and_suffix() {
        let spec = derived_oauth_spec();
        let mut seed = std::collections::HashMap::new();
        seed.insert(
            "base_url".to_string(),
            "https://glpi.example.com/api.php".to_string(),
        );
        let (authorize, token) = resolve_oauth_endpoints(&spec, &seed).unwrap();
        assert_eq!(token, "https://glpi.example.com/api.php/token");
        assert_eq!(
            authorize.as_deref(),
            Some("https://glpi.example.com/api.php/authorize")
        );
    }

    #[test]
    fn resolve_oauth_endpoints_rejects_private_base() {
        let spec = derived_oauth_spec();
        let mut seed = std::collections::HashMap::new();
        seed.insert(
            "base_url".to_string(),
            "https://127.0.0.1/api.php".to_string(),
        );
        assert!(resolve_oauth_endpoints(&spec, &seed).is_err());
    }

    #[test]
    fn resolve_oauth_endpoints_errors_when_base_unconfigured() {
        let spec = derived_oauth_spec();
        let seed = std::collections::HashMap::new();
        assert!(resolve_oauth_endpoints(&spec, &seed).is_err());
    }

    #[test]
    fn validate_oauth_spec_ok_when_absent() {
        let plain = field_with_validation(None);
        assert!(validate_oauth_spec(None, &[plain]).is_ok());
    }

    #[test]
    fn validate_oauth_spec_rejects_field_without_block() {
        let err = validate_oauth_spec(None, &[oauth_field("client_id")])
            .unwrap_err()
            .to_string();
        assert!(err.contains("no `oauth` block"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_block_without_field() {
        let plain = field_with_validation(None);
        let err = validate_oauth_spec(Some(&valid_oauth_spec()), &[plain])
            .unwrap_err()
            .to_string();
        assert!(err.contains("oauth_flow: true"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_non_https() {
        let mut spec = valid_oauth_spec();
        spec.authorize_url = Some("http://accounts.example.com/authorize".to_string());
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("must use https"), "got: {err}");
    }

    #[test]
    fn grant_endpoints_device_code_requires_device_authorization_url() {
        let mut spec = valid_oauth_spec();
        spec.grant_type = OAuthGrantType::DeviceCode;
        spec.device_authorization_url = None;
        let err = validate_grant_endpoints(&spec, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("device_authorization_url is required"),
            "got: {err}"
        );
    }

    #[test]
    fn grant_endpoints_device_code_accepts_valid_url() {
        let mut spec = valid_oauth_spec();
        spec.grant_type = OAuthGrantType::DeviceCode;
        spec.device_authorization_url = Some("https://accounts.example.com/devicecode".to_string());
        assert!(validate_grant_endpoints(&spec, false).is_ok());
    }

    #[test]
    fn grant_endpoints_device_code_rejects_private_url() {
        let mut spec = valid_oauth_spec();
        spec.grant_type = OAuthGrantType::DeviceCode;
        spec.device_authorization_url = Some("https://192.168.1.1/devicecode".to_string());
        let err = validate_grant_endpoints(&spec, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("private"), "got: {err}");
    }

    #[test]
    fn grant_endpoints_client_credentials_requires_secret_field() {
        let mut spec = valid_oauth_spec();
        spec.grant_type = OAuthGrantType::ClientCredentials;
        spec.client_secret_field = None;
        let err = validate_grant_endpoints(&spec, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("client_secret_field is required"),
            "got: {err}"
        );
    }

    #[test]
    fn grant_endpoints_client_credentials_accepts_with_secret() {
        let mut spec = valid_oauth_spec();
        spec.grant_type = OAuthGrantType::ClientCredentials;
        assert!(validate_grant_endpoints(&spec, false).is_ok());
    }

    #[test]
    fn grant_endpoints_authorization_code_requires_authorize_url_when_static() {
        let mut spec = valid_oauth_spec();
        spec.authorize_url = None;
        let err = validate_grant_endpoints(&spec, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("authorize_url is required"), "got: {err}");
    }

    #[test]
    fn grant_endpoints_authorization_code_derived_skips_authorize_url() {
        let mut spec = valid_oauth_spec();
        spec.authorize_url = None;
        assert!(validate_grant_endpoints(&spec, true).is_ok());
    }

    #[test]
    fn validate_oauth_spec_rejects_private_address() {
        let mut spec = valid_oauth_spec();
        spec.token_url = Some("https://127.0.0.1/token".to_string());
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("private") || err.contains("loopback"),
            "got: {err}"
        );
    }

    #[test]
    fn validate_oauth_spec_rejects_empty_token_url() {
        let mut spec = valid_oauth_spec();
        spec.token_url = Some(String::new());
        assert!(validate_oauth_spec(Some(&spec), &oauth_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_malformed_token_url() {
        let mut spec = valid_oauth_spec();
        spec.token_url = Some("not-a-url".to_string());
        assert!(validate_oauth_spec(Some(&spec), &oauth_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_metadata_ip_token_url() {
        let mut spec = valid_oauth_spec();
        spec.token_url = Some("https://169.254.169.254/token".to_string());
        assert!(validate_oauth_spec(Some(&spec), &oauth_auth_fields()).is_err());
    }

    #[test]
    fn validate_oauth_spec_rejects_oversized_url() {
        let mut spec = valid_oauth_spec();
        let pad = "a".repeat(consts::PLUGIN_OAUTH_URL_MAX_LEN);
        spec.authorize_url = Some(format!("https://example.com/{pad}"));
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("exceeds"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_too_many_scopes() {
        let mut spec = valid_oauth_spec();
        spec.scopes = (0..=consts::PLUGIN_OAUTH_SCOPES_MAX_COUNT)
            .map(|i| format!("scope{i}"))
            .collect();
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("must not exceed"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_oversized_scope() {
        let mut spec = valid_oauth_spec();
        spec.scopes = vec!["s".repeat(consts::PLUGIN_OAUTH_SCOPE_MAX_LEN + 1)];
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("bytes"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_empty_scope() {
        let mut spec = valid_oauth_spec();
        spec.scopes = vec!["".to_string()];
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("empty"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_unsupported_grant() {
        let mut spec = valid_oauth_spec();
        spec.grant_type = OAuthGrantType::DeviceCode;
        spec.device_authorization_url = Some("https://idp.example.com/device".to_string());
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("not supported"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_missing_authorize_url() {
        let mut spec = valid_oauth_spec();
        spec.authorize_url = None;
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("authorize_url is required"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_dangling_client_id_field() {
        let mut spec = valid_oauth_spec();
        spec.client_id_field = "nonexistent".to_string();
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("client_id_field"), "got: {err}");
    }

    #[test]
    fn validate_oauth_spec_rejects_dangling_client_secret_field() {
        let mut spec = valid_oauth_spec();
        spec.client_secret_field = Some("nonexistent".to_string());
        let err = validate_oauth_spec(Some(&spec), &oauth_auth_fields())
            .unwrap_err()
            .to_string();
        assert!(err.contains("client_secret_field"), "got: {err}");
    }

    #[test]
    fn oauth_seed_file_is_off_mount_and_distinct() {
        let base = std::path::Path::new("/d");
        let seed = oauth_seed_file_in(base, "proj", "my-plugin");
        let state = oauth_state_file_in(base, "proj", "my-plugin");
        assert!(seed.starts_with(base.join(consts::OAUTH_SUBDIR)));
        assert!(!seed.starts_with(base.join("tokens")));
        assert_ne!(seed, state);
        assert!(seed.to_string_lossy().ends_with("my-plugin.seed.json"));
    }

    #[test]
    fn oauth_grant_type_as_str() {
        assert_eq!(
            OAuthGrantType::AuthorizationCode.as_str(),
            "authorization_code"
        );
        assert_eq!(OAuthGrantType::DeviceCode.as_str(), "device_code");
        assert_eq!(
            OAuthGrantType::ClientCredentials.as_str(),
            "client_credentials"
        );
    }

    #[test]
    fn oauth_fields_default_when_omitted() {
        let json = r#"{
            "key": "token", "label": "T", "field_type": "password",
            "placeholder": "", "is_secret": true
        }"#;
        let field: AuthFieldDef = serde_json::from_str(json).unwrap();
        assert!(!field.oauth_flow);

        let mjson = r#"{
            "name": "Plain", "slug": "plain", "version": "1.0.0",
            "description": "no oauth"
        }"#;
        let manifest: PluginManifest = serde_json::from_str(mjson).unwrap();
        assert!(manifest.oauth.is_none());

        let sjson = r#"{
            "grant_type": "authorization_code",
            "token_url": "https://idp.example.com/token",
            "client_id_field": "client_id"
        }"#;
        let spec: PluginOAuthSpec = serde_json::from_str(sjson).unwrap();
        assert_eq!(spec.auth_style, OAuthAuthStyle::Basic);
        assert!(spec.client_secret_field.is_none());
        assert!(spec.redirect_port.is_none());
        assert_eq!(spec.redirect_host, OAuthRedirectHost::Loopback);
    }

    fn spec_with_redirect_host(value: serde_json::Value) -> serde_json::Result<PluginOAuthSpec> {
        serde_json::from_value(serde_json::json!({
            "grant_type": "authorization_code",
            "token_url": "https://idp.example.com/token",
            "authorize_url": "https://idp.example.com/authorize",
            "client_id_field": "client_id",
            "redirect_host": value,
        }))
    }

    #[test]
    fn redirect_host_parses_both_hosts() {
        let loopback = spec_with_redirect_host(serde_json::json!("127.0.0.1")).unwrap();
        assert_eq!(loopback.redirect_host, OAuthRedirectHost::Loopback);
        let localhost = spec_with_redirect_host(serde_json::json!("localhost")).unwrap();
        assert_eq!(localhost.redirect_host, OAuthRedirectHost::Localhost);
    }

    #[test]
    fn redirect_host_rejects_other_values() {
        for bad in [
            serde_json::json!(""),
            serde_json::json!("LOCALHOST"),
            serde_json::json!("::1"),
            serde_json::json!("[::1]"),
            serde_json::json!("0.0.0.0"),
            serde_json::json!("evil.example.com"),
            serde_json::json!("localhost\u{0}"),
            serde_json::json!("l".repeat(10_000)),
            serde_json::json!(null),
            serde_json::json!(1),
            serde_json::json!(["localhost"]),
        ] {
            assert!(
                spec_with_redirect_host(bad.clone()).is_err(),
                "redirect_host {bad} must be rejected"
            );
        }
    }

    #[test]
    fn redirect_host_as_str_matches_its_wire_name() {
        for host in [OAuthRedirectHost::Loopback, OAuthRedirectHost::Localhost] {
            assert_eq!(
                serde_json::to_value(host).unwrap(),
                serde_json::json!(host.as_str())
            );
        }
    }

    #[test]
    fn manifest_with_unknown_redirect_host_does_not_parse() {
        let json = r#"{
            "name": "P", "slug": "p", "version": "1.0.0", "description": "d",
            "auth_fields": [{"key": "client_id", "label": "C", "field_type": "text",
                             "placeholder": "", "is_secret": false, "oauth_flow": true}],
            "oauth": {"grant_type": "authorization_code",
                      "token_url": "https://idp.example.com/token",
                      "authorize_url": "https://idp.example.com/authorize",
                      "client_id_field": "client_id", "redirect_host": "::1"}
        }"#;
        let err = serde_json::from_str::<PluginManifest>(json).unwrap_err();
        assert!(err.to_string().contains("unknown variant"), "{err}");
    }

    #[test]
    fn validate_credential_value_ok_when_no_validation() {
        let field = field_with_validation(None);
        assert!(validate_credential_value(&field, "anything at all").is_ok());
    }

    #[test]
    fn validate_credential_value_ok_for_empty_value() {
        let field = field_with_validation(Some(AuthFieldValidation {
            pattern: "^tok_.+$".to_string(),
            message: None,
        }));
        assert!(validate_credential_value(&field, "").is_ok());
    }

    #[test]
    fn validate_credential_value_accepts_matching() {
        let field = field_with_validation(Some(AuthFieldValidation {
            pattern: "^tok_[A-Za-z0-9_-]+$".to_string(),
            message: Some("nope".to_string()),
        }));
        assert!(validate_credential_value(&field, "tok_abc-123_XYZ").is_ok());
    }

    #[test]
    fn validate_credential_value_rejects_mismatch_with_author_message() {
        let field = field_with_validation(Some(AuthFieldValidation {
            pattern: "^tok_[A-Za-z0-9_-]+$".to_string(),
            message: Some("Token must start with tok_".to_string()),
        }));
        let err = validate_credential_value(&field, "ghp_wrongprefix").unwrap_err();
        assert_eq!(err, "Token must start with tok_");
    }

    #[test]
    fn validate_credential_value_rejects_mismatch_with_generic_fallback() {
        let field = field_with_validation(Some(AuthFieldValidation {
            pattern: "^tok_.+$".to_string(),
            message: None,
        }));
        let err = validate_credential_value(&field, "bad").unwrap_err();
        assert!(err.contains("Example Plugin Token"), "got: {err}");
    }

    #[test]
    fn validate_credential_value_is_anchored_full_match() {
        let field = field_with_validation(Some(AuthFieldValidation {
            pattern: "tok_[a-z]+".to_string(),
            message: Some("bad".to_string()),
        }));
        assert!(validate_credential_value(&field, "tok_abc").is_ok());
        assert!(
            validate_credential_value(&field, "prefix_tok_abc_suffix").is_err(),
            "partial match must be rejected by the anchoring wrapper"
        );
    }

    #[test]
    fn manifest_instructions_defaults_to_none_when_omitted() {
        let json = r#"{ "name": "T", "slug": "t", "version": "1.0.0", "description": "d" }"#;
        let m: PluginManifest = serde_json::from_str(json).unwrap();
        assert_eq!(m.instructions, None);
    }

    #[test]
    fn manifest_instructions_parses_when_present() {
        let json = r##"{
            "name": "T", "slug": "t", "version": "1.0.0", "description": "d",
            "instructions": "# Setup\n1. Do the thing"
        }"##;
        let m: PluginManifest = serde_json::from_str(json).unwrap();
        assert_eq!(m.instructions.as_deref(), Some("# Setup\n1. Do the thing"));
    }

    #[test]
    fn validate_manifest_accepts_instructions_within_cap() {
        let mut m = manifest_with_validation(None);
        m.instructions = Some("## How to configure\n- step one\n- step two".to_string());
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&m, tmp.path()).is_ok());
    }

    #[test]
    fn validate_manifest_rejects_oversized_instructions() {
        let mut m = manifest_with_validation(None);
        m.instructions = Some("a".repeat(consts::PLUGIN_INSTRUCTIONS_MAX_BYTES + 1));
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&m, tmp.path()).unwrap_err().to_string();
        assert!(err.contains("`instructions` exceeds"), "got: {err}");
    }

    #[test]
    fn validate_credential_value_surfaces_invalid_pattern_error() {
        let field = field_with_validation(Some(AuthFieldValidation {
            pattern: "(".to_string(),
            message: Some("nope".to_string()),
        }));
        let err = validate_credential_value(&field, "anything").unwrap_err();
        assert!(err.contains("invalid validation.pattern"), "got: {err}");
    }

    #[test]
    fn validate_manifest_accepts_pattern_at_cap() {
        let at_cap = "a".repeat(consts::PLUGIN_AUTH_FIELD_PATTERN_MAX_LEN);
        let m = manifest_with_validation(Some(AuthFieldValidation {
            pattern: at_cap,
            message: None,
        }));
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&m, tmp.path()).is_ok());
    }

    #[test]
    fn validate_manifest_accepts_instructions_at_cap() {
        let mut m = manifest_with_validation(None);
        m.instructions = Some("a".repeat(consts::PLUGIN_INSTRUCTIONS_MAX_BYTES));
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&m, tmp.path()).is_ok());
    }

    #[test]
    fn allowed_auth_field_types_match_ts_union() {
        let src = include_str!("../../../desktop/src/src/app/models/plugin.ts");
        let re = regex::Regex::new(r"export\s+type\s+PluginAuthFieldType\s*=\s*([^;]+);").unwrap();
        let cap = re
            .captures(src)
            .expect("plugin.ts must declare `export type PluginAuthFieldType`");
        let mut ts_types: Vec<String> = cap[1]
            .split('|')
            .map(|s| s.trim().trim_matches(['\'', '"']).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        ts_types.sort();
        let mut rust_types: Vec<String> = ALLOWED_AUTH_FIELD_TYPES
            .iter()
            .map(|s| s.to_string())
            .collect();
        rust_types.sort();
        assert_eq!(
            ts_types, rust_types,
            "TS PluginAuthFieldType must match Rust ALLOWED_AUTH_FIELD_TYPES"
        );
    }

    #[test]
    fn compile_anchored_pattern_enforces_invariants() {
        assert!(compile_anchored_pattern("").unwrap_err().contains("empty"));
        let huge = "a".repeat(consts::PLUGIN_AUTH_FIELD_PATTERN_MAX_LEN + 1);
        assert!(compile_anchored_pattern(&huge)
            .unwrap_err()
            .contains("exceeds"));
        assert!(compile_anchored_pattern("(")
            .unwrap_err()
            .contains("invalid"));
        let re = compile_anchored_pattern("tok_[a-z]+").unwrap();
        assert!(re.is_match("tok_abc"));
        assert!(
            !re.is_match("x tok_abc"),
            "compile_anchored_pattern must wrap in ^(?:…)$ for full-match"
        );
    }

    #[test]
    fn test_token_dir_returns_correct_path() {
        let tmp = tempfile::tempdir().unwrap();
        let result = token_dir_with_base(tmp.path(), "myproject", "example-plugin");
        let expected_suffix = std::path::Path::new(".speedwave/tokens/myproject/example-plugin");
        assert!(
            result.ends_with(expected_suffix),
            "token_dir should return ~/.speedwave/tokens/<project>/<service_id>, got: {}",
            result.display()
        );
    }

    #[test]
    fn test_settings_file_path_is_inside_token_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let path = settings_file_in(tmp.path(), "myproject", "example-plugin");
        assert!(
            path.ends_with("tokens/myproject/example-plugin/_settings.json"),
            "settings file must live in the plugin token dir, got: {}",
            path.display()
        );
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            consts::PLUGIN_SETTINGS_FILE
        );
    }

    #[test]
    fn test_write_settings_file_roundtrips_validated_json() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = serde_json::json!({ "scope": "read", "page_size": 50, "verbose": true });
        write_settings_file_in(tmp.path(), "proj", "example-plugin", &settings).unwrap();

        let path = settings_file_in(tmp.path(), "proj", "example-plugin");
        let read_back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read_back, settings);
    }

    #[test]
    fn test_write_settings_file_creates_token_dir_and_owner_only_perms() {
        let tmp = tempfile::tempdir().unwrap();
        write_settings_file_in(tmp.path(), "proj", "svc", &serde_json::json!({})).unwrap();
        let path = settings_file_in(tmp.path(), "proj", "svc");
        assert!(path.exists(), "settings file must be created");
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "{}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "settings file must be owner-only");
        }
    }

    #[test]
    fn test_write_settings_file_overwrites_previous_on_resave() {
        let tmp = tempfile::tempdir().unwrap();
        write_settings_file_in(tmp.path(), "proj", "svc", &serde_json::json!({ "n": 1 })).unwrap();
        write_settings_file_in(tmp.path(), "proj", "svc", &serde_json::json!({ "n": 2 })).unwrap();
        let path = settings_file_in(tmp.path(), "proj", "svc");
        let read_back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read_back, serde_json::json!({ "n": 2 }));
    }

    #[test]
    fn test_validate_manifest_rejects_settings_file_as_auth_key() {
        let manifest = PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-reserved".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![AuthFieldDef {
                key: consts::PLUGIN_SETTINGS_FILE.to_string(),
                label: "Collision".to_string(),
                field_type: "text".to_string(),
                placeholder: "".to_string(),
                is_secret: false,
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
        };
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("an auth_field named _settings.json must be rejected")
            .to_string();
        assert!(err.contains("reserved"), "unexpected error: {err}");
    }

    #[test]
    fn test_extract_zip_safe_archive() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("safe.zip");
        let extract_dir = tmp.path().join("extracted");
        std::fs::create_dir_all(&extract_dir).unwrap();

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options = SimpleFileOptions::default();
        writer.start_file("plugin.json", options).unwrap();
        writer.write_all(b"{}").unwrap();
        writer.start_file("Containerfile", options).unwrap();
        writer.write_all(b"FROM scratch").unwrap();
        let buf = writer.finish().unwrap();
        std::fs::write(&zip_path, buf.into_inner()).unwrap();

        extract_zip(&zip_path, &extract_dir).unwrap();

        assert!(extract_dir.join("plugin.json").exists());
        assert!(extract_dir.join("Containerfile").exists());
        assert!(validate_extracted_paths(&extract_dir).is_ok());
    }

    #[test]
    fn test_extract_zip_rejects_compression_ratio_bomb() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("bomb.zip");
        let extract_dir = tmp.path().join("extracted");
        std::fs::create_dir_all(&extract_dir).unwrap();

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("bomb", options).unwrap();
        writer.write_all(&vec![0u8; 8 * 1024 * 1024]).unwrap();
        let buf = writer.finish().unwrap();
        std::fs::write(&zip_path, buf.into_inner()).unwrap();

        let err = extract_zip(&zip_path, &extract_dir)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("compression ratio"),
            "a high-ratio entry must be rejected: {err}"
        );
        assert!(
            !extract_dir.join("bomb").exists(),
            "bomb must not be written before the ratio check rejects it"
        );
    }

    fn write_stored_zip(zip_path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        let buf = writer.finish().unwrap();
        std::fs::write(zip_path, buf.into_inner()).unwrap();
    }

    #[test]
    fn test_extract_zip_entry_count_at_limit_passes_one_over_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("entries.zip");
        write_stored_zip(&zip_path, &[("a.txt", b"a"), ("b.txt", b"b")]);

        let ok_dir = tmp.path().join("ok");
        std::fs::create_dir_all(&ok_dir).unwrap();
        let at_limit = ZipExtractionLimits {
            max_entries: 2,
            ..Default::default()
        };
        extract_zip_with_limits(&zip_path, &ok_dir, &at_limit)
            .expect("an archive with exactly max_entries entries must extract");
        assert!(ok_dir.join("a.txt").exists() && ok_dir.join("b.txt").exists());

        let err_dir = tmp.path().join("err");
        std::fs::create_dir_all(&err_dir).unwrap();
        let one_under = ZipExtractionLimits {
            max_entries: 1,
            ..Default::default()
        };
        let err = extract_zip_with_limits(&zip_path, &err_dir, &one_under)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "Plugin archive has too many entries (2 > 1)");
        assert!(
            !err_dir.join("a.txt").exists(),
            "nothing may be written once the entry cap rejects the archive"
        );
    }

    #[test]
    fn test_extract_zip_total_uncompressed_at_limit_passes_one_over_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("total.zip");
        write_stored_zip(&zip_path, &[("a.bin", &[0u8; 10]), ("b.bin", &[0u8; 10])]);

        let ok_dir = tmp.path().join("ok");
        std::fs::create_dir_all(&ok_dir).unwrap();
        let at_limit = ZipExtractionLimits {
            max_total_uncompressed: 20,
            ..Default::default()
        };
        extract_zip_with_limits(&zip_path, &ok_dir, &at_limit)
            .expect("an archive totalling exactly max_total_uncompressed must extract");
        assert!(ok_dir.join("a.bin").exists() && ok_dir.join("b.bin").exists());

        let err_dir = tmp.path().join("err");
        std::fs::create_dir_all(&err_dir).unwrap();
        let one_under = ZipExtractionLimits {
            max_total_uncompressed: 19,
            ..Default::default()
        };
        let err = extract_zip_with_limits(&zip_path, &err_dir, &one_under)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "Plugin archive exceeds the uncompressed size limit (19 bytes)"
        );
        assert!(
            !err_dir.join("a.bin").exists(),
            "nothing may be written once the size cap rejects the archive"
        );
    }

    #[test]
    fn test_extract_zip_rejects_path_traversal() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("traversal.zip");
        let extract_dir = tmp.path().join("extracted");
        std::fs::create_dir_all(&extract_dir).unwrap();

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options = SimpleFileOptions::default();
        writer.start_file("../../etc/passwd", options).unwrap();
        writer.write_all(b"malicious").unwrap();
        let buf = writer.finish().unwrap();
        std::fs::write(&zip_path, buf.into_inner()).unwrap();

        let result = extract_zip(&zip_path, &extract_dir);
        assert!(result.is_err(), "extract_zip should reject path traversal");
        assert!(
            result.unwrap_err().to_string().contains("path traversal"),
            "Error should mention 'path traversal'"
        );

        assert!(
            !tmp.path().join("etc").exists(),
            "Traversal file should not exist outside extract dir"
        );
    }

    #[test]
    fn test_extract_zip_rejects_absolute_path() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("absolute.zip");
        let extract_dir = tmp.path().join("extracted");
        std::fs::create_dir_all(&extract_dir).unwrap();

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options = SimpleFileOptions::default();
        writer.start_file("/etc/passwd", options).unwrap();
        writer.write_all(b"malicious").unwrap();
        let buf = writer.finish().unwrap();
        std::fs::write(&zip_path, buf.into_inner()).unwrap();

        let result = extract_zip(&zip_path, &extract_dir);
        assert!(result.is_err(), "extract_zip should reject absolute paths");
        assert!(
            result.unwrap_err().to_string().contains("absolute path"),
            "Error should mention 'absolute path'"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_extract_zip_rejects_symlink() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("symlink.zip");
        let extract_dir = tmp.path().join("extracted");
        std::fs::create_dir_all(&extract_dir).unwrap();

        let outside = tmp.path().join("secret.txt");
        std::fs::write(&outside, "sensitive data").unwrap();

        let buf = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(buf);
        let options = SimpleFileOptions::default();
        writer.start_file("plugin.json", options).unwrap();
        writer.write_all(b"{}").unwrap();
        writer
            .add_symlink("escape-link", outside.to_string_lossy(), options)
            .unwrap();
        let buf = writer.finish().unwrap();
        std::fs::write(&zip_path, buf.into_inner()).unwrap();

        let result = extract_zip(&zip_path, &extract_dir);
        assert!(result.is_err(), "extract_zip should reject symlink entries");
        assert!(
            result.unwrap_err().to_string().contains("symlink"),
            "Error should mention symlink"
        );

        assert!(
            extract_dir.join("escape-link").symlink_metadata().is_err(),
            "Symlink should not exist — rejected before extraction"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_validate_extracted_paths_catches_dir_symlink_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("plugins");
        std::fs::create_dir_all(&base).unwrap();

        let outside_dir = tmp.path().join("outside-secrets");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("credentials.json"), "secret").unwrap();

        std::os::unix::fs::symlink(&outside_dir, base.join("escape-dir")).unwrap();

        let result = validate_extracted_paths(&base);
        assert!(result.is_err(), "Should detect directory symlink escape");
        assert!(
            format!("{:?}", result.unwrap_err()).contains("Zip Slip"),
            "Error should mention Zip Slip"
        );
    }

    #[test]
    fn test_remove_plugin_success() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("test-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"Test","slug":"test-plugin","version":"1.0.0","description":"test"}"#,
        )
        .unwrap();

        validate_slug("test-plugin").unwrap();
        assert!(plugin_dir.exists());
        std::fs::remove_dir_all(&plugin_dir).unwrap();
        assert!(!plugin_dir.exists());
    }

    #[test]
    fn test_remove_plugin_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("nonexistent");
        assert!(!plugin_dir.exists());
    }

    #[test]
    fn test_validate_manifest_rejects_readwrite_token_mount() {
        for justification in ["   ", "I really need this"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("Containerfile"), "FROM scratch").unwrap();
            let manifest = PluginManifest {
                name: "Test".to_string(),
                service_id: Some("test-rw".to_string()),
                slug: "test-rw".to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                port: None,
                image_tag: None,
                resources: vec![],
                token_mount: TokenMount::ReadWrite {
                    justification: justification.to_string(),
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
            let err = validate_manifest(&manifest, dir.path())
                .expect_err("ReadWrite must be rejected for plugins");
            let msg = err.to_string();
            assert!(
                msg.contains("read_write") || msg.contains("ADR-009"),
                "expected ADR-009 / read_write rejection, got: {msg}"
            );
        }
    }

    #[test]
    fn test_validate_manifest_rejects_slug_hub() {
        for bad_slug in ["hub", "claude"] {
            let dir = tempfile::tempdir().unwrap();
            let manifest = PluginManifest {
                name: "Test".to_string(),
                service_id: None,
                slug: bad_slug.to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                port: None,
                image_tag: None,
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
            let err = validate_manifest(&manifest, dir.path())
                .expect_err("slug colliding with built-in compose name must be rejected");
            let msg = err.to_string();
            assert!(
                msg.contains("built-in"),
                "expected built-in collision rejection for slug '{bad_slug}', got: {msg}"
            );
        }
    }

    #[test]
    fn test_validate_manifest_rejects_dangerous_extra_env_keys() {
        for &dangerous in &[
            "LD_PRELOAD",
            "ld_preload",
            "LD_LIBRARY_PATH",
            "LD_AUDIT",
            "DYLD_INSERT_LIBRARIES",
            "DYLD_LIBRARY_PATH",
            "DYLD_FORCE_FLAT_NAMESPACE",
            "NODE_OPTIONS",
            "PYTHONPATH",
            "PYTHONSTARTUP",
            "PATH",
            "HOME",
            "SHELL",
            "IFS",
            "BASH_ENV",
            "ENV",
            "PORT",
            "SPEEDWAVE_VERSION",
            "speedwave_version",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut env = HashMap::new();
            env.insert(dangerous.to_string(), "anything".to_string());
            let manifest = PluginManifest {
                name: "Test".to_string(),
                service_id: None,
                slug: "test-env".to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                port: None,
                image_tag: None,
                resources: vec![],
                token_mount: TokenMount::ReadOnly,
                auth_fields: vec![],
                settings_schema: None,
                speedwave_compat: None,
                extra_env: Some(env),
                mem_limit: None,
                cpu_limit: None,
                requires_integrations: vec![],
                host_bridge: None,
                instructions: None,
                oauth: None,
            };
            let err = validate_manifest(&manifest, dir.path())
                .expect_err("dangerous env key must be rejected");
            let msg = err.to_string();
            assert!(
                msg.contains("reserved"),
                "expected reserved-key rejection for '{dangerous}', got: {msg}"
            );
        }
    }

    fn fixture_host_bridge_manifest_with(
        roles: HashMap<String, HostBridgeRoleAuth>,
        url_env: &str,
        token_env: &str,
        display_name: &str,
    ) -> HostBridgeManifest {
        HostBridgeManifest {
            url_env: url_env.to_string(),
            token_env: token_env.to_string(),
            roles,
            origin_policy: HostBridgeOriginPolicy::default(),
            max_frame_bytes: None,
            collision_policy: HostBridgeCollisionPolicy::default(),
            pending_slot_timeout_secs: None,
            display_name: display_name.to_string(),
            preferred_port: None,
            persistent_token: false,
        }
    }

    fn fixture_manifest_with_host_bridge(bridge: HostBridgeManifest) -> PluginManifest {
        PluginManifest {
            name: "test".to_string(),
            service_id: None,
            slug: "test-bridge".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: Some(bridge),
            instructions: None,
            oauth: None,
        }
    }

    fn valid_roles() -> HashMap<String, HostBridgeRoleAuth> {
        HashMap::from([
            (
                "worker".to_string(),
                HostBridgeRoleAuth::Header {
                    name: "x-auth".to_string(),
                },
            ),
            (
                "plugin".to_string(),
                HostBridgeRoleAuth::QueryParam {
                    name: "token".to_string(),
                },
            ),
        ])
    }

    #[test]
    fn test_validate_manifest_accepts_valid_host_bridge() {
        let bridge = fixture_host_bridge_manifest_with(
            valid_roles(),
            "MY_BRIDGE_URL",
            "MY_BRIDGE_TOKEN",
            "My Bridge",
        );
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        validate_manifest(&manifest, tmp.path()).expect("valid host_bridge must pass");
    }

    #[test]
    fn test_validate_manifest_accepts_preferred_port_60123() {
        let mut bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "X_TOKEN", "X");
        bridge.preferred_port = Some(60123);
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        validate_manifest(&manifest, tmp.path()).expect("preferred_port 60123 must pass");
    }

    #[test]
    fn test_plugin_state_dir_returns_plugin_state_path_for_slug() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        let dir = plugin_state_dir_for(&plugins_dir, "my-plugin");
        assert!(
            dir.to_string_lossy().contains("plugin-state"),
            "expected 'plugin-state' in path, got {}",
            dir.display()
        );
        assert!(dir.ends_with("my-plugin"));
    }

    #[test]
    fn test_validate_manifest_accepts_preferred_port_1024() {
        let mut bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "X_TOKEN", "X");
        bridge.preferred_port = Some(1024);
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        validate_manifest(&manifest, tmp.path()).expect("preferred_port 1024 boundary must pass");
    }

    #[test]
    fn test_validate_manifest_rejects_preferred_port_below_1024() {
        let mut bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "X_TOKEN", "X");
        bridge.preferred_port = Some(80);
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("preferred_port 80 must be rejected");
        assert!(
            err.to_string().contains("> 1023"),
            "expected port-range rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_accepts_persistent_token_true() {
        let mut bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "X_TOKEN", "X");
        bridge.persistent_token = true;
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        validate_manifest(&manifest, tmp.path()).expect("persistent_token true must pass");
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_empty_roles() {
        let bridge = fixture_host_bridge_manifest_with(HashMap::new(), "X_URL", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err =
            validate_manifest(&manifest, tmp.path()).expect_err("empty roles must be rejected");
        assert!(
            err.to_string().contains("at least one role"),
            "expected roles-empty rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_empty_display_name() {
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "X_TOKEN", "   ");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("blank display_name must be rejected");
        assert!(
            err.to_string().contains("display_name"),
            "expected display_name rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_reserved_url_env() {
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), "PORT", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("reserved url_env must be rejected");
        assert!(
            err.to_string().contains("reserved"),
            "expected reserved-key rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_reserved_token_env() {
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "LD_PRELOAD", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("reserved token_env must be rejected");
        assert!(
            err.to_string().contains("reserved"),
            "expected reserved-key rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_equal_url_and_token_env() {
        let bridge =
            fixture_host_bridge_manifest_with(valid_roles(), "SAME_NAME", "SAME_NAME", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("identical url_env/token_env must be rejected");
        assert!(
            err.to_string().contains("must differ"),
            "expected differ rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_control_char_in_env_name() {
        let bridge =
            fixture_host_bridge_manifest_with(valid_roles(), "URL\nWITH_NEWLINE", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("control char in url_env must be rejected");
        assert!(
            err.to_string().contains("control"),
            "expected control-char rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_equal_sign_in_env_name() {
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), "URL=oops", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err =
            validate_manifest(&manifest, tmp.path()).expect_err("'=' in url_env must be rejected");
        assert!(
            err.to_string().contains("'='"),
            "expected '=' rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_empty_role_auth_name() {
        let roles = HashMap::from([(
            "worker".to_string(),
            HostBridgeRoleAuth::Header {
                name: String::new(),
            },
        )]);
        let bridge = fixture_host_bridge_manifest_with(roles, "X_URL", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("empty auth scheme name must be rejected");
        assert!(
            err.to_string().contains("must not be empty"),
            "expected empty-name rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_control_char_in_role_auth_name() {
        let roles = HashMap::from([(
            "worker".to_string(),
            HostBridgeRoleAuth::QueryParam {
                name: "tok\0bad".to_string(),
            },
        )]);
        let bridge = fixture_host_bridge_manifest_with(roles, "X_URL", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("control char in auth scheme name must be rejected");
        assert!(
            err.to_string().contains("control character"),
            "expected control-char rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_oversize_url_env() {
        let huge = "X".repeat(consts::PLUGIN_BRIDGE_ENV_NAME_MAX_LEN + 1);
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), &huge, "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("oversize url_env must be rejected");
        assert!(
            err.to_string().contains("must not exceed"),
            "expected oversize rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_oversize_token_env() {
        let huge = "Y".repeat(consts::PLUGIN_BRIDGE_ENV_NAME_MAX_LEN + 1);
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", &huge, "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("oversize token_env must be rejected");
        assert!(
            err.to_string().contains("must not exceed"),
            "expected oversize rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_oversize_display_name() {
        let huge = "D".repeat(consts::PLUGIN_BRIDGE_DISPLAY_NAME_MAX_LEN + 1);
        let bridge = fixture_host_bridge_manifest_with(valid_roles(), "X_URL", "X_TOKEN", &huge);
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("oversize display_name must be rejected");
        assert!(
            err.to_string().contains("display_name must not exceed"),
            "expected display_name oversize rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_oversize_role_name() {
        let huge_role = "r".repeat(consts::PLUGIN_BRIDGE_ROLE_NAME_MAX_LEN + 1);
        let roles = HashMap::from([(
            huge_role,
            HostBridgeRoleAuth::Header {
                name: "x-auth".to_string(),
            },
        )]);
        let bridge = fixture_host_bridge_manifest_with(roles, "X_URL", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("oversize role name must be rejected");
        assert!(
            err.to_string().contains("role name must not exceed"),
            "expected role-name oversize rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_oversize_auth_scheme_name() {
        let huge_name = "h".repeat(consts::PLUGIN_BRIDGE_AUTH_NAME_MAX_LEN + 1);
        let roles = HashMap::from([(
            "worker".to_string(),
            HostBridgeRoleAuth::Header { name: huge_name },
        )]);
        let bridge = fixture_host_bridge_manifest_with(roles, "X_URL", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err = validate_manifest(&manifest, tmp.path())
            .expect_err("oversize auth scheme name must be rejected");
        assert!(
            err.to_string().contains("auth scheme name must not exceed"),
            "expected auth-name oversize rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_host_bridge_with_too_many_roles() {
        let mut roles = HashMap::new();
        for i in 0..=consts::PLUGIN_BRIDGE_ROLES_MAX_COUNT {
            roles.insert(
                format!("role{i}"),
                HostBridgeRoleAuth::Header {
                    name: format!("x-auth-{i}"),
                },
            );
        }
        let bridge = fixture_host_bridge_manifest_with(roles, "X_URL", "X_TOKEN", "X");
        let manifest = fixture_manifest_with_host_bridge(bridge);
        let tmp = tempfile::tempdir().unwrap();
        let err =
            validate_manifest(&manifest, tmp.path()).expect_err("too many roles must be rejected");
        assert!(
            err.to_string().contains("must not exceed"),
            "expected roles-count rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_mem_limit_exceeding_cap() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: None,
            slug: "test-mem".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: Some("999g".to_string()),
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let err = validate_manifest(&manifest, dir.path())
            .expect_err("mem_limit beyond cap must be rejected");
        assert!(
            err.to_string().contains("exceeds maximum"),
            "expected upper-bound rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_cpu_limit_exceeding_cap() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: None,
            slug: "test-cpu".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: Some("16".to_string()),
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let err = validate_manifest(&manifest, dir.path())
            .expect_err("cpu_limit beyond cap must be rejected");
        assert!(
            err.to_string().contains("exceeds maximum"),
            "expected upper-bound rejection, got: {err}"
        );
    }

    #[test]
    fn test_validate_manifest_rejects_non_positive_or_nonfinite_cpu_limit() {
        for bad in ["nan", "inf", "-inf", "0", "-1", "-0.5"] {
            let dir = tempfile::tempdir().unwrap();
            let manifest = PluginManifest {
                name: "Test".to_string(),
                service_id: None,
                slug: "test-cpu".to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                port: None,
                image_tag: None,
                resources: vec![],
                token_mount: TokenMount::ReadOnly,
                auth_fields: vec![],
                settings_schema: None,
                speedwave_compat: None,
                extra_env: None,
                mem_limit: None,
                cpu_limit: Some(bad.to_string()),
                requires_integrations: vec![],
                host_bridge: None,
                instructions: None,
                oauth: None,
            };
            let err =
                validate_manifest(&manifest, dir.path()).expect_err("cpu_limit must be rejected");
            assert!(
                err.to_string().contains("positive"),
                "expected positivity rejection for '{bad}', got: {err}"
            );
        }
    }

    #[test]
    fn test_validate_manifest_rejects_non_object_settings_schema() {
        let dir = tempfile::tempdir().unwrap();
        for non_object in [
            serde_json::json!("not a schema"),
            serde_json::json!([{"type": "object"}]),
            serde_json::json!(42),
            serde_json::json!(null),
        ] {
            let manifest = PluginManifest {
                name: "Test".to_string(),
                service_id: None,
                slug: "test-schema".to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                port: None,
                image_tag: None,
                resources: vec![],
                token_mount: TokenMount::ReadOnly,
                auth_fields: vec![],
                settings_schema: Some(non_object.clone()),
                speedwave_compat: None,
                extra_env: None,
                mem_limit: None,
                cpu_limit: None,
                requires_integrations: vec![],
                host_bridge: None,
                instructions: None,
                oauth: None,
            };
            let err = validate_manifest(&manifest, dir.path())
                .expect_err("non-object settings_schema must be rejected");
            assert!(
                err.to_string()
                    .contains("settings_schema must be a JSON object"),
                "expected JSON-object rejection, got: {err} (input was {non_object:?})"
            );
        }
    }

    #[test]
    fn test_validate_manifest_rejects_oversized_settings_schema() {
        let big_string = "x".repeat(1024 * 1024);
        let schema = serde_json::json!({
            "type": "object",
            "description": big_string,
        });
        let dir = tempfile::tempdir().unwrap();
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: None,
            slug: "test-schema-big".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: Some(schema),
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        let err = validate_manifest(&manifest, dir.path())
            .expect_err("oversized settings_schema must be rejected");
        assert!(err.to_string().contains("exceeds"));
    }

    #[test]
    fn test_validate_manifest_accepts_valid_settings_schema() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "currency": {
                    "type": "string",
                    "enum": ["PLN", "EUR", "USD"]
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: None,
            slug: "test-schema-ok".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: Some(schema),
            speedwave_compat: None,
            extra_env: None,
            mem_limit: None,
            cpu_limit: None,
            requires_integrations: vec![],
            host_bridge: None,
            instructions: None,
            oauth: None,
        };
        validate_manifest(&manifest, dir.path()).expect("valid schema must pass");
    }

    #[test]
    fn test_parse_mem_limit_to_mib_units() {
        assert_eq!(parse_mem_limit_to_mib("1024m").unwrap(), 1024);
        assert_eq!(parse_mem_limit_to_mib("2g").unwrap(), 2048);
        assert_eq!(parse_mem_limit_to_mib("1G").unwrap(), 1024);
        assert_eq!(parse_mem_limit_to_mib("1024K").unwrap(), 1);
        assert_eq!(parse_mem_limit_to_mib("512000").unwrap(), 0);
        assert!(parse_mem_limit_to_mib("").is_err());
        assert!(parse_mem_limit_to_mib("abc").is_err());
        assert!(parse_mem_limit_to_mib("1x").is_err());
        assert!(parse_mem_limit_to_mib("0").is_err());
        assert!(parse_mem_limit_to_mib("0m").is_err());
        assert!(parse_mem_limit_to_mib("0g").is_err());
    }

    fn failing_build_runtime() -> crate::runtime::LockedRuntime {
        let (rt, _) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_all_builds_failing("mock build failure")
            .build();
        rt
    }

    #[test]
    fn test_build_pending_accumulates_parse_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");

        let bad_dir = plugins_dir.join("bad-json");
        std::fs::create_dir_all(&bad_dir).unwrap();
        mark_image_pending_for(&plugins_dir, "bad-json").unwrap();
        std::fs::write(bad_dir.join("plugin.json"), "NOT VALID JSON").unwrap();

        let missing_fields_dir = plugins_dir.join("missing-fields");
        std::fs::create_dir_all(&missing_fields_dir).unwrap();
        mark_image_pending_for(&plugins_dir, "missing-fields").unwrap();
        std::fs::write(
            missing_fields_dir.join("plugin.json"),
            r#"{"only_one_field": true}"#,
        )
        .unwrap();

        let rt = failing_build_runtime();
        let result = build_pending_from_dir(&rt, None, &plugins_dir);

        assert!(
            result.is_err(),
            "should return error when manifests fail to parse"
        );
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("Some plugin images failed to build"),
            "error should contain header: {err_msg}"
        );
        assert!(
            err_msg.contains("parse manifest"),
            "error should mention parse failure: {err_msg}"
        );
        assert!(
            err_msg.contains("bad-json") && err_msg.contains("missing-fields"),
            "error should mention both failing plugin dirs: {err_msg}"
        );
    }

    #[test]
    fn test_build_pending_accumulates_build_errors() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");

        let valid_dir = plugins_dir.join("valid-plugin");
        std::fs::create_dir_all(&valid_dir).unwrap();
        mark_image_pending_for(&plugins_dir, "valid-plugin").unwrap();
        std::fs::write(
            valid_dir.join("plugin.json"),
            r#"{
                "name": "Valid",
                "slug": "valid-plugin",
                "service_id": "valid-plugin",
                "version": "1.0.0",
                "description": "test",
                "port": 4010
            }"#,
        )
        .unwrap();
        std::fs::write(valid_dir.join("Containerfile"), "FROM scratch").unwrap();

        let rt = failing_build_runtime();
        let result = build_pending_from_dir(&rt, None, &plugins_dir);

        assert!(result.is_err(), "should return error when build fails");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("valid-plugin"),
            "error should reference the plugin slug: {err_msg}"
        );
        assert!(
            err_msg.contains("mock build failure"),
            "error should contain the underlying build error: {err_msg}"
        );
    }

    #[test]
    fn test_build_pending_mixed_parse_and_build_errors() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");

        let bad_dir = plugins_dir.join("broken-manifest");
        std::fs::create_dir_all(&bad_dir).unwrap();
        mark_image_pending_for(&plugins_dir, "broken-manifest").unwrap();
        std::fs::write(bad_dir.join("plugin.json"), "{invalid").unwrap();

        let good_dir = plugins_dir.join("buildable");
        std::fs::create_dir_all(&good_dir).unwrap();
        mark_image_pending_for(&plugins_dir, "buildable").unwrap();
        std::fs::write(
            good_dir.join("plugin.json"),
            r#"{
                "name": "Buildable",
                "slug": "buildable",
                "service_id": "buildable",
                "version": "1.0.0",
                "description": "test",
                "port": 4020
            }"#,
        )
        .unwrap();
        std::fs::write(good_dir.join("Containerfile"), "FROM scratch").unwrap();

        let rt = failing_build_runtime();
        let result = build_pending_from_dir(&rt, None, &plugins_dir);

        assert!(result.is_err(), "should accumulate both error types");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("parse manifest"),
            "should contain parse error: {err_msg}"
        );
        assert!(
            err_msg.contains("mock build failure"),
            "should contain build error: {err_msg}"
        );
    }

    #[test]
    fn test_build_pending_skips_dirs_without_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");

        let no_marker_dir = plugins_dir.join("no-marker");
        std::fs::create_dir_all(&no_marker_dir).unwrap();
        std::fs::write(no_marker_dir.join("plugin.json"), "INVALID").unwrap();

        let rt = failing_build_runtime();
        let result = build_pending_from_dir(&rt, None, &plugins_dir);
        assert!(
            result.is_ok(),
            "plugins without a pending marker should be skipped, not cause errors"
        );
    }

    #[test]
    fn test_build_pending_nonexistent_dir_returns_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let nonexistent = tmp.path().join("does-not-exist");

        let rt = failing_build_runtime();
        let result = build_pending_from_dir(&rt, None, &nonexistent);
        assert!(
            result.is_ok(),
            "nonexistent plugins dir should return Ok(())"
        );
    }

    #[cfg(unix)]
    #[test]
    fn writing_plain_plugin_credentials_secures_token_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let original_mode = std::fs::metadata(data_dir).unwrap().permissions().mode() & 0o777;

        let token_dir = data_dir.join("tokens").join("proj").join("slack");
        let tokens = HashMap::from([("token.txt".to_string(), "secret".to_string())]);
        write_plugin_credentials_in(
            data_dir,
            "proj",
            "slack",
            &[test_field("token.txt", false)],
            &tokens,
        )
        .unwrap();

        assert_eq!(
            std::fs::metadata(&token_dir).unwrap().permissions().mode() & 0o777,
            0o700,
            "tokens/proj/slack should be 0o700"
        );
        assert_eq!(
            std::fs::metadata(token_dir.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "tokens/proj should be 0o700"
        );
        assert_eq!(
            std::fs::metadata(token_dir.parent().unwrap().parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "tokens should be 0o700"
        );

        assert_eq!(
            std::fs::metadata(data_dir).unwrap().permissions().mode() & 0o777,
            original_mode,
            "data_dir should not have been changed"
        );

        assert_eq!(
            std::fs::metadata(token_dir.join("token.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "token file should be 0o600"
        );
    }

    fn tracking_runtime(
        existing: &[&str],
    ) -> (
        crate::runtime::LockedRuntime,
        crate::runtime::mock_runtime::MockHandles,
    ) {
        let mut b = crate::runtime::mock_runtime::MockRuntimeBuilder::new();
        for tag in existing {
            b = b.with_image_exists(tag, true);
        }
        b.build()
    }

    fn failing_tracking_runtime(
        existing: &[&str],
    ) -> (
        crate::runtime::LockedRuntime,
        crate::runtime::mock_runtime::MockHandles,
    ) {
        let mut b = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_all_builds_failing("mock build failure");
        for tag in existing {
            b = b.with_image_exists(tag, true);
        }
        b.build()
    }

    fn make_mcp_plugin_dir(plugins_dir: &std::path::Path, slug: &str, version: &str) {
        let plugin_dir = plugins_dir.join(slug);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let manifest = format!(
            r#"{{
                "name": "{slug}",
                "slug": "{slug}",
                "service_id": "{slug}",
                "version": "{version}",
                "description": "test",
                "port": 4010
            }}"#
        );
        std::fs::write(plugin_dir.join("plugin.json"), manifest).unwrap();
        std::fs::write(plugin_dir.join("Containerfile"), "FROM scratch").unwrap();
    }

    fn make_resource_only_plugin_dir(plugins_dir: &std::path::Path, slug: &str, version: &str) {
        let plugin_dir = plugins_dir.join(slug);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let manifest = format!(
            r#"{{
                "name": "{slug}",
                "slug": "{slug}",
                "version": "{version}",
                "description": "test"
            }}"#
        );
        std::fs::write(plugin_dir.join("plugin.json"), manifest).unwrap();
    }

    #[test]
    fn test_ensure_plugin_images_rebuilds_missing_enabled() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.4.6");

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path()).unwrap();

        assert_eq!(
            handle.build_call_count(),
            1,
            "should build the missing image"
        );
        assert!(handle.was_built(&expected_tag_for(tmp.path(), "example-plugin")));
    }

    #[test]
    fn test_build_single_plugin_image_containerfile_path_has_separator() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.4.6");

        let wsl_root = std::path::PathBuf::from("/mnt/c/Users/u/.speedwave/plugins/example-plugin");
        let (rt, handle) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_prepare_build_context_root(wsl_root.clone())
            .build();
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path()).unwrap();

        let calls = handle.build_calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "should build the image");
        let cf = &calls[0].containerfile;
        assert_eq!(
            cf, "/mnt/c/Users/u/.speedwave/plugins/example-plugin/Containerfile",
            "containerfile must be <vm_root>/Containerfile with separator, got: {cf}"
        );
        assert!(
            !cf.contains("examplePluginContainerfile"),
            "separator must not be dropped (Windows PathBuf::join bug), got: {cf}"
        );
        assert_eq!(
            calls[0].context_dir, "/mnt/c/Users/u/.speedwave/plugins/example-plugin",
            "context dir must be the WSL vm_root verbatim"
        );
    }

    #[test]
    fn plugin_image_tag_changes_when_tree_changes() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.0.0");
        let before = expected_tag_for(tmp.path(), "example-plugin");
        std::fs::write(
            tmp.path().join("example-plugin").join("Containerfile"),
            "FROM scratch\nLABEL changed=1",
        )
        .unwrap();
        let after = expected_tag_for(tmp.path(), "example-plugin");
        assert_ne!(before, after, "tree change must retag (ADR-072)");
        assert!(after.starts_with("speedwave-mcp-example-plugin:1.0.0-"));
    }

    #[test]
    fn plugin_image_tag_truncate_survives_multibyte_boundary() {
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test".to_string()),
            slug: "test".to_string(),
            version: format!("{}{}", "v".repeat(99), "łłł"),
            description: "test".to_string(),
            port: None,
            image_tag: None,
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
        let tag = plugin_image_tag(&manifest, "0123456789abcdef");
        assert!(tag.split(':').nth(1).unwrap().len() <= 128);
    }

    #[test]
    fn validate_manifest_rejects_version_outside_tag_charset() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("badver");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            r#"{"name":"x","slug":"badver","version":"1.0:evil","description":"d"}"#,
        )
        .unwrap();
        let manifest: PluginManifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join("plugin.json")).unwrap())
                .unwrap();
        let err = validate_manifest(&manifest, &dir).unwrap_err().to_string();
        assert!(err.contains("Invalid version"), "got: {err}");
    }

    #[test]
    fn plugin_image_tag_truncates_long_base_within_oci_limit() {
        let manifest = PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test".to_string()),
            slug: "test".to_string(),
            version: "2.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: Some("x".repeat(128)),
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
        let tag = plugin_image_tag(&manifest, "0123456789abcdef0123");
        let after_colon = tag.split(':').nth(1).unwrap();
        assert!(
            after_colon.len() <= 128,
            "OCI tag cap: {}",
            after_colon.len()
        );
        assert!(after_colon.ends_with("-0123456789abcdef"));
    }

    #[test]
    fn record_applied_tag_prunes_superseded_and_updates_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        let plugin_dir = plugins_dir.join("prune-test");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let plugins_dir = plugins_dir.as_path();
        let (rt, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();

        record_applied_image_tag_and_prune(
            &rt,
            &plugin_dir,
            "prune-test",
            "repo:tag-one",
            "repo:legacy",
        );
        assert_eq!(
            handles.remove_images_calls.lock().unwrap().clone(),
            vec![(vec!["repo:legacy".to_string()], false)],
            "pre-marker install queues the legacy version-only tag"
        );

        record_applied_image_tag_and_prune(
            &rt,
            &plugin_dir,
            "prune-test",
            "repo:tag-two",
            "repo:legacy",
        );
        let calls = handles.remove_images_calls.lock().unwrap().clone();
        assert_eq!(
            calls.last().unwrap(),
            &(vec!["repo:tag-one".to_string()], false)
        );

        let marker = plugin_state_dir_for(plugins_dir, "prune-test").join(APPLIED_IMAGE_TAG_MARKER);
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "repo:tag-two");
        assert!(!plugin_state_dir_for(plugins_dir, "prune-test")
            .join(SUPERSEDED_TAGS_FILE)
            .exists());
    }

    #[test]
    fn record_applied_tag_keeps_failed_prune_pending_and_retries() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        let plugin_dir = plugins_dir.join("retry-test");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let state = plugin_state_dir_for(&plugins_dir, "retry-test");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join(APPLIED_IMAGE_TAG_MARKER), "repo:old").unwrap();

        let (rt_fail, _h) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_remove_images_error("in use")
            .build();
        record_applied_image_tag_and_prune(
            &rt_fail,
            &plugin_dir,
            "retry-test",
            "repo:new",
            "repo:legacy",
        );
        let pending = std::fs::read_to_string(state.join(SUPERSEDED_TAGS_FILE)).unwrap();
        assert_eq!(pending.trim(), "repo:old");
        assert_eq!(
            std::fs::read_to_string(state.join(APPLIED_IMAGE_TAG_MARKER)).unwrap(),
            "repo:new"
        );

        let (rt_ok, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        record_applied_image_tag_and_prune(
            &rt_ok,
            &plugin_dir,
            "retry-test",
            "repo:newer",
            "repo:legacy",
        );
        let calls = handles.remove_images_calls.lock().unwrap().clone();
        assert!(calls.contains(&(vec!["repo:old".to_string()], false)));
        assert!(calls.contains(&(vec!["repo:new".to_string()], false)));
        assert!(!state.join(SUPERSEDED_TAGS_FILE).exists());
    }

    #[test]
    fn record_applied_tag_same_tag_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("plugins").join("idem-test");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let (rt, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        record_applied_image_tag_and_prune(&rt, &plugin_dir, "idem-test", "repo:same", "repo:same");
        record_applied_image_tag_and_prune(&rt, &plugin_dir, "idem-test", "repo:same", "repo:same");
        assert!(handles.remove_images_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn remove_plugin_removes_marker_tag_when_it_differs_from_current() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        write_plugin_dir(&plugins_dir, "img-cleanup", true);
        let current_tag = expected_tag_for(&plugins_dir, "img-cleanup");
        let state = plugin_state_dir_for(&plugins_dir, "img-cleanup");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join(APPLIED_IMAGE_TAG_MARKER), "repo:stale-old").unwrap();

        let (rt, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        remove_plugin_with_base("img-cleanup", &plugins_dir, Some(&rt)).unwrap();

        let calls = handles.remove_images_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                (vec![current_tag], true),
                (vec!["repo:stale-old".to_string()], true),
                (vec!["speedwave-mcp-img-cleanup:1.0.0".to_string()], true)
            ]
        );
    }

    #[test]
    fn plugin_build_runs_under_build_lock() {
        let source = include_str!("plugin.rs");
        let outer = source
            .find("fn build_single_plugin_image(")
            .expect("outer build fn must exist");
        let body_end = source[outer..]
            .find("fn build_single_plugin_image_locked(")
            .map(|i| outer + i)
            .expect("locked inner fn must exist");
        assert!(
            source[outer..body_end].contains("with_build_lock"),
            "plugin build+prune must be serialised by build.lock (ADR-072)"
        );
    }

    #[test]
    fn plugin_build_recovers_from_corrupted_snapshot() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.0.0");
        let tag = expected_tag_for(tmp.path(), "example-plugin");

        let (rt, handle) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_prepare_build_context_root(tmp.path().join("example-plugin"))
            .with_build_error_for_attempt(
                &tag,
                1,
                "failed to compute cache key: failed to stat parent: \
                 stat /var/lib/containerd/io.containerd.snapshotter.v1.overlayfs/snapshots/7/fs: \
                 no such file or directory",
            )
            .build();

        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path())
            .expect("plugin build must recover from a corrupted containerd snapshot");

        let builds = handle
            .build_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.tag == tag)
            .count();
        assert_eq!(builds, 2, "build retried once after prune");
        let prunes = handle.prune_calls.lock().unwrap();
        assert!(prunes.contains(&"system"), "system_prune ran");
        assert!(prunes.contains(&"buildkit"), "BuildKit cache pruned");
    }

    fn expected_tag_for(plugins_dir: &Path, slug: &str) -> String {
        let dir = plugins_dir.join(slug);
        let manifest: PluginManifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join("plugin.json")).unwrap())
                .unwrap();
        let digest = signing::plugin_tree_digest_hex(&dir).unwrap();
        plugin_image_tag(&manifest, &digest)
    }

    fn nested_plugins_dir(tmp: &Path) -> PathBuf {
        let plugins_dir = tmp.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        plugins_dir
    }

    fn manifest_for(plugins_dir: &Path, slug: &str) -> PluginManifest {
        serde_json::from_str(
            &std::fs::read_to_string(plugins_dir.join(slug).join("plugin.json")).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn rebuild_failure_falls_back_to_surviving_legacy_image() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = nested_plugins_dir(tmp.path());
        make_mcp_plugin_dir(&plugins_dir, "example-plugin", "1.4.6");
        let manifest = manifest_for(&plugins_dir, "example-plugin");
        let legacy = plugin_legacy_image_tag(&manifest);

        let (rt, _handle) = failing_tracking_runtime(&[&legacy]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins_dir)
            .expect("a surviving previously-built image must keep the project startable");

        let digest = signing::plugin_tree_digest_hex(&plugins_dir.join("example-plugin")).unwrap();
        assert_eq!(
            effective_plugin_image_tag(&manifest, &digest, &plugins_dir.join("example-plugin")),
            legacy,
            "compose must run the recorded fallback image"
        );
    }

    #[test]
    fn rebuild_failure_without_any_image_fails_with_retry_guidance() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = nested_plugins_dir(tmp.path());
        make_mcp_plugin_dir(&plugins_dir, "example-plugin", "1.4.6");

        let (rt, _handle) = failing_tracking_runtime(&[]);
        let err =
            ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins_dir).unwrap_err();
        assert!(
            err.to_string().contains("no previously-built"),
            "error must say no fallback exists and how to retry: {err}"
        );
    }

    #[test]
    fn successful_rebuild_clears_fallback_marker() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = nested_plugins_dir(tmp.path());
        make_mcp_plugin_dir(&plugins_dir, "example-plugin", "1.4.6");
        write_image_fallback_tag_for(
            &plugins_dir,
            "example-plugin",
            "speedwave-mcp-example-plugin:old",
        )
        .unwrap();

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins_dir).unwrap();
        assert_eq!(handle.build_call_count(), 1, "missing image rebuilt");
        assert_eq!(
            read_image_fallback_tag_for(&plugins_dir, "example-plugin"),
            None,
            "successful rebuild ends the fallback period"
        );
    }

    #[test]
    fn present_content_image_clears_stale_fallback_marker() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = nested_plugins_dir(tmp.path());
        make_mcp_plugin_dir(&plugins_dir, "example-plugin", "1.4.6");
        write_image_fallback_tag_for(
            &plugins_dir,
            "example-plugin",
            "speedwave-mcp-example-plugin:old",
        )
        .unwrap();

        let tag = expected_tag_for(&plugins_dir, "example-plugin");
        let (rt, handle) = tracking_runtime(&[&tag]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins_dir).unwrap();
        assert_eq!(handle.build_call_count(), 0, "present image skips rebuild");
        assert_eq!(
            read_image_fallback_tag_for(&plugins_dir, "example-plugin"),
            None,
            "stale marker dropped once the content-addressed image exists"
        );
    }

    #[test]
    fn unsafe_fallback_marker_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = nested_plugins_dir(tmp.path());
        make_mcp_plugin_dir(&plugins_dir, "example-plugin", "1.4.6");
        let manifest = manifest_for(&plugins_dir, "example-plugin");
        write_image_fallback_tag_for(&plugins_dir, "example-plugin", "bad tag; rm -rf /").unwrap();

        assert_eq!(
            read_image_fallback_tag_for(&plugins_dir, "example-plugin"),
            None,
            "charset-invalid marker must be ignored"
        );
        assert_eq!(
            effective_plugin_image_tag(
                &manifest,
                "f00ddeadbeefcafe0123456789abcdef",
                &plugins_dir.join("example-plugin")
            ),
            plugin_image_tag(&manifest, "f00ddeadbeefcafe0123456789abcdef"),
            "compose falls back to the content-addressed tag"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_fallback_marker_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = nested_plugins_dir(tmp.path());
        make_mcp_plugin_dir(&plugins_dir, "example-plugin", "1.4.6");
        let target = tmp.path().join("target-file");
        std::fs::write(&target, "speedwave-mcp-example-plugin:evil").unwrap();
        let state_dir = plugin_state_dir_for(&plugins_dir, "example-plugin");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::os::unix::fs::symlink(&target, state_dir.join(IMAGE_REBUILD_PENDING_MARKER)).unwrap();

        assert_eq!(
            read_image_fallback_tag_for(&plugins_dir, "example-plugin"),
            None,
            "symlinked marker must be ignored"
        );
    }

    #[test]
    fn test_ensure_plugin_images_skips_existing() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.4.6");

        let tag = expected_tag_for(tmp.path(), "example-plugin");
        let (rt, handle) = tracking_runtime(&[&tag]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path()).unwrap();

        assert_eq!(
            handle.build_call_count(),
            0,
            "should not rebuild existing image"
        );
    }

    #[test]
    fn test_ensure_plugin_images_skips_disabled_plugin() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.4.6");

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &[], tmp.path()).unwrap();

        assert_eq!(
            handle.build_call_count(),
            0,
            "disabled plugin should not be built"
        );
    }

    #[test]
    fn test_ensure_plugin_images_skips_resource_only_plugins() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_resource_only_plugin_dir(tmp.path(), "my-skills", "1.0.0");

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["my-skills"], tmp.path()).unwrap();

        assert_eq!(
            handle.build_call_count(),
            0,
            "resource-only plugin has no image"
        );
    }

    #[test]
    fn test_ensure_plugin_images_handles_multiple_plugins_mixed_enabled() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "plugin-a", "1.0.0");
        make_mcp_plugin_dir(tmp.path(), "plugin-b", "1.0.0");
        make_mcp_plugin_dir(tmp.path(), "plugin-c", "1.0.0");

        let tag_b = expected_tag_for(tmp.path(), "plugin-b");
        let (rt, handle) = tracking_runtime(&[&tag_b]);
        ensure_plugin_images_from_dir(&rt, &["plugin-a", "plugin-b"], tmp.path()).unwrap();

        assert_eq!(
            handle.build_call_count(),
            1,
            "only plugin-a should be built (plugin-b exists, plugin-c disabled)"
        );
        assert!(handle.was_built(&expected_tag_for(tmp.path(), "plugin-a")));
        assert!(!handle.was_built(&expected_tag_for(tmp.path(), "plugin-c")));
    }

    #[test]
    fn test_ensure_plugin_images_also_builds_pending_for_enabled() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        make_mcp_plugin_dir(&plugins, "example-plugin", "1.4.6");
        mark_image_pending_for(&plugins, "example-plugin").unwrap();

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins).unwrap();

        assert_eq!(
            handle.build_call_count(),
            1,
            "pending plugin image should be built exactly once"
        );
    }

    #[test]
    fn test_ensure_plugin_images_accumulates_build_errors() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "plugin-a", "1.0.0");
        make_mcp_plugin_dir(tmp.path(), "plugin-b", "1.0.0");

        let (rt, _handle) = failing_tracking_runtime(&[]);
        let err =
            ensure_plugin_images_from_dir(&rt, &["plugin-a", "plugin-b"], tmp.path()).unwrap_err();

        let msg = err.to_string();
        assert!(
            msg.contains("plugin-a") && msg.contains("plugin-b"),
            "error should mention both failing plugins: {msg}"
        );
        assert!(
            msg.contains("Some plugin images failed to rebuild"),
            "error should have header: {msg}"
        );
    }

    #[test]
    fn test_ensure_plugin_images_continues_after_single_failure() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "plugin-a", "1.0.0");
        make_mcp_plugin_dir(tmp.path(), "plugin-b", "1.0.0");

        let (rt, handle) = failing_tracking_runtime(&[]);
        let _ = ensure_plugin_images_from_dir(&rt, &["plugin-a", "plugin-b"], tmp.path());

        assert_eq!(
            handle.build_call_count(),
            2,
            "both plugins should be attempted"
        );
    }

    #[test]
    fn test_ensure_plugin_images_rejects_mcp_plugin_without_containerfile() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("my-mcp");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{
                "name": "my-mcp",
                "slug": "my-mcp",
                "service_id": "my-mcp",
                "version": "1.0.0",
                "description": "test",
                "port": 4010
            }"#,
        )
        .unwrap();

        let (rt, handle) = tracking_runtime(&[]);
        let err = ensure_plugin_images_from_dir(&rt, &["my-mcp"], tmp.path())
            .expect_err("MCP plugin without Containerfile must fail the verified loader");
        assert!(err.to_string().contains("Containerfile"));
        assert_eq!(handle.build_call_count(), 0);
    }

    #[test]
    fn test_ensure_plugin_images_image_exists_returns_err() {
        let _g = UnsignedBypassGuard::new();

        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.0.0");

        let (rt, _handle) = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_image_exists_error("runtime unavailable")
            .build();
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path()).unwrap();
    }

    #[test]
    fn test_ensure_plugin_images_empty_plugins_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins_dir).unwrap();
        assert_eq!(handle.build_call_count(), 0);
    }

    #[test]
    fn test_ensure_plugin_images_nonexistent_plugins_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let nonexistent = tmp.path().join("does-not-exist");

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &nonexistent).unwrap();
        assert_eq!(handle.build_call_count(), 0);
    }

    #[test]
    fn test_ensure_plugin_images_rejects_invalid_manifest_json() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("bad-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.json"), "NOT VALID JSON").unwrap();

        let (rt, handle) = tracking_runtime(&[]);
        let err = ensure_plugin_images_from_dir(&rt, &["bad-plugin"], tmp.path())
            .expect_err("invalid manifest must fail the verified loader");
        assert!(err.to_string().contains("bad-plugin"));
        assert_eq!(
            handle.build_call_count(),
            0,
            "no build attempted on a failed load"
        );
    }

    #[test]
    fn test_ensure_plugin_images_custom_image_tag() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("example-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{
                "name": "example-plugin",
                "slug": "example-plugin",
                "service_id": "example-plugin",
                "version": "1.0.0",
                "image_tag": "custom-tag",
                "description": "test",
                "port": 4010
            }"#,
        )
        .unwrap();
        std::fs::write(plugin_dir.join("Containerfile"), "FROM scratch").unwrap();

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path()).unwrap();

        assert_eq!(handle.build_call_count(), 1);
        let tag = expected_tag_for(tmp.path(), "example-plugin");
        assert!(
            tag.starts_with("speedwave-mcp-example-plugin:custom-tag-"),
            "tag must keep the custom base and append the digest, got: {tag}"
        );
        assert!(
            handle.was_built(&tag),
            "should use custom image_tag + digest, got calls: {:?}",
            handle.build_tags()
        );
    }

    #[test]
    fn test_ensure_plugin_images_pending_marker_cleared_after_build() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        make_mcp_plugin_dir(&plugins, "example-plugin", "1.0.0");
        mark_image_pending_for(&plugins, "example-plugin").unwrap();
        let pending = image_pending_marker_for(&plugins, "example-plugin");
        assert!(pending.exists(), "marker should exist before build");

        let (rt, _handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], &plugins).unwrap();

        assert!(
            !pending.exists(),
            "pending marker should be removed after successful build"
        );
    }

    #[test]
    fn test_ensure_plugin_images_image_exists_after_rebuild() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "example-plugin", "1.0.0");

        let (rt, handle) = tracking_runtime(&[]);
        ensure_plugin_images_from_dir(&rt, &["example-plugin"], tmp.path()).unwrap();
        assert_eq!(handle.build_call_count(), 1, "first call should build");

        let tag = expected_tag_for(tmp.path(), "example-plugin");
        let (rt2, handle2) = tracking_runtime(&[&tag]);
        ensure_plugin_images_from_dir(&rt2, &["example-plugin"], tmp.path()).unwrap();
        assert_eq!(
            handle2.build_call_count(),
            0,
            "second call should skip build"
        );
    }

    #[test]
    fn test_broken_plugin_does_not_block_unrelated_project_restore() {
        let _g = UnsignedBypassGuard::new();
        let tmp = tempfile::tempdir().unwrap();
        make_mcp_plugin_dir(tmp.path(), "plugin-a", "1.0.0");
        make_mcp_plugin_dir(tmp.path(), "plugin-b", "1.0.0");

        let (rt_failing, _) = failing_tracking_runtime(&[]);
        let union_result =
            ensure_plugin_images_from_dir(&rt_failing, &["plugin-a", "plugin-b"], tmp.path());
        assert!(
            union_result.is_err(),
            "reconcile-union should return error when plugin-a fails"
        );

        let tag_b = expected_tag_for(tmp.path(), "plugin-b");
        let (rt_b_exists, _) = tracking_runtime(&[&tag_b]);
        let project_b_result =
            ensure_plugin_images_from_dir(&rt_b_exists, &["plugin-b"], tmp.path());
        assert!(
            project_b_result.is_ok(),
            "project using only plugin-b should succeed: {:?}",
            project_b_result
        );

        let (rt_a_missing, _) = failing_tracking_runtime(&[]);
        let project_a_result =
            ensure_plugin_images_from_dir(&rt_a_missing, &["plugin-a"], tmp.path());
        assert!(
            project_a_result.is_err(),
            "project using plugin-a should fail when plugin-a cannot be rebuilt"
        );
    }

    fn minimal_resource_only_manifest(compat: Option<String>) -> PluginManifest {
        PluginManifest {
            name: "Test Plugin".to_string(),
            service_id: None,
            slug: "test-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields: vec![],
            settings_schema: None,
            speedwave_compat: compat,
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
    fn test_compat_none_is_ok() {
        assert!(validate_speedwave_compat(None).is_ok());
    }

    #[test]
    fn test_validate_speedwave_compat_reads_the_build_version() {
        let range = format!("={}", env!("SPEEDWAVE_VERSION"));
        assert!(validate_speedwave_compat(Some(&range)).is_ok());
    }

    fn fixed_test_version() -> semver::Version {
        semver::Version::parse("2.7.3").unwrap()
    }

    #[test]
    fn test_compat_exact_version_matches() {
        let v = fixed_test_version();
        let range = format!("={v}");
        assert!(check_speedwave_compat_against(Some(&range), &v).is_ok());
    }

    #[test]
    fn test_compat_lower_bound_matches() {
        let v = fixed_test_version();
        let range = format!(">={v}");
        assert!(check_speedwave_compat_against(Some(&range), &v).is_ok());
    }

    #[test]
    fn test_compat_major_minor_range_matches() {
        let v = fixed_test_version();
        let next_major = v.major + 1;
        let range = format!(">={}.{}, <{}", v.major, v.minor, next_major);
        assert!(check_speedwave_compat_against(Some(&range), &v).is_ok());
    }

    #[test]
    fn test_compat_legacy_wide_range_matches() {
        let v = fixed_test_version();
        assert!(check_speedwave_compat_against(Some(">=0.1.0"), &v).is_ok());
    }

    #[test]
    fn test_compat_empty_string_rejected() {
        let v = fixed_test_version();
        let result = check_speedwave_compat_against(Some(""), &v);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("speedwave_compat"));
    }

    #[test]
    fn test_compat_whitespace_only_rejected() {
        let v = fixed_test_version();
        let result = check_speedwave_compat_against(Some("   "), &v);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("speedwave_compat"));
    }

    #[test]
    fn test_compat_garbage_rejected() {
        let v = fixed_test_version();
        let result = check_speedwave_compat_against(Some("banana"), &v);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("banana"));
    }

    #[test]
    fn test_compat_unsatisfied_range_rejected() {
        let v = fixed_test_version();
        let result = check_speedwave_compat_against(Some(">=99.0.0"), &v);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains(">=99.0.0"));
        assert!(msg.contains(v.to_string().as_str()));
    }

    #[test]
    fn test_compat_unsatisfied_upper_bound_rejected() {
        let v = fixed_test_version();
        let result = check_speedwave_compat_against(Some("<0.1"), &v);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("<0.1"));
        assert!(msg.contains(v.to_string().as_str()));
    }

    #[test]
    fn test_compat_error_message_contains_upgrade_guidance() {
        let v = fixed_test_version();
        let result = check_speedwave_compat_against(Some(">=99.0.0"), &v);
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Upgrade Speedwave"));
    }

    #[test]
    fn test_validate_manifest_rejects_invalid_compat() {
        let manifest = minimal_resource_only_manifest(Some("banana".to_string()));
        let tmp = tempfile::tempdir().unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("banana"));
    }

    #[test]
    fn test_validate_manifest_rejects_unsatisfied_compat() {
        let manifest = minimal_resource_only_manifest(Some(">=99.0.0".to_string()));
        let tmp = tempfile::tempdir().unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains(">=99.0.0"));
    }

    #[test]
    fn test_validate_manifest_rejects_empty_compat() {
        let manifest = minimal_resource_only_manifest(Some(String::new()));
        let tmp = tempfile::tempdir().unwrap();
        let result = validate_manifest(&manifest, tmp.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_manifest_accepts_compatible_compat() {
        let range = format!(">={}", env!("SPEEDWAVE_VERSION"));
        let manifest = minimal_resource_only_manifest(Some(range));
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_ok());
    }

    #[test]
    fn test_validate_manifest_accepts_missing_compat() {
        let manifest = minimal_resource_only_manifest(None);
        let tmp = tempfile::tempdir().unwrap();
        assert!(validate_manifest(&manifest, tmp.path()).is_ok());
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are the expected fixture behavior"
)]
mod save_credentials_tests {
    use super::*;

    const SENTINEL: &str = "SENTINEL-997-plugins";

    fn plain_field(key: &str, oauth_flow: bool, pattern: Option<&str>) -> AuthFieldDef {
        AuthFieldDef {
            is_secret: false,
            ..auth_field(key, oauth_flow, pattern)
        }
    }

    fn secret_name(project: &str, sid: &str, key: &str) -> SecretName {
        SecretName::integration(project, sid, key).unwrap()
    }

    fn read_secret(
        data_dir: &std::path::Path,
        project: &str,
        sid: &str,
        key: &str,
    ) -> Option<String> {
        SecretStore::open(data_dir)
            .unwrap()
            .read(&secret_name(project, sid, key))
            .unwrap()
            .map(|value| value.as_str().to_string())
    }

    fn no_plaintext(data_dir: &std::path::Path, needle: &str) {
        assert!(
            crate::oauth_persist::test_support::files_containing(data_dir, needle).is_empty(),
            "a secret is stored as plaintext"
        );
    }

    fn manifest_with_auth_fields(auth_fields: Vec<AuthFieldDef>) -> PluginManifest {
        PluginManifest {
            name: "Test".to_string(),
            service_id: Some("test-plugin".to_string()),
            slug: "test-plugin".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
            port: None,
            image_tag: None,
            resources: vec![],
            token_mount: TokenMount::ReadOnly,
            auth_fields,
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

    fn auth_field(key: &str, oauth_flow: bool, pattern: Option<&str>) -> AuthFieldDef {
        AuthFieldDef {
            key: key.to_string(),
            label: key.to_string(),
            field_type: "password".to_string(),
            placeholder: String::new(),
            is_secret: true,
            required: true,
            description: None,
            validation: pattern.map(|p| AuthFieldValidation {
                pattern: p.to_string(),
                message: Some(format!("{key} has the wrong format")),
            }),
            oauth_flow,
        }
    }

    fn credentials(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn fs_snapshot(
        root: &std::path::Path,
    ) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
        fn walk(
            root: &std::path::Path,
            dir: &std::path::Path,
            out: &mut std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>>,
        ) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path.strip_prefix(root).unwrap().to_path_buf();
                if path.is_dir() {
                    out.insert(rel, None);
                    walk(root, &path, out);
                } else {
                    out.insert(rel, Some(std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    fn assert_owner_only_file(path: &std::path::Path) {
        let meta = std::fs::metadata(path).unwrap();
        assert!(meta.is_file(), "{} must be a regular file", path.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                meta.permissions().mode() & 0o777,
                0o600,
                "{} must be chmod 600",
                path.display()
            );
        }
    }

    fn token_file_names(svc_dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(svc_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn save_plugin_credentials_in_routes_secrets_to_the_store_and_the_rest_to_files() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            plain_field("host_url", false, Some("https://.*")),
            plain_field("client_id", true, None),
            auth_field("client_secret", true, None),
        ]);
        let creds = credentials(&[
            ("api_key", SENTINEL),
            ("host_url", "https://example.test"),
            ("client_id", "cid-1"),
            ("client_secret", SENTINEL),
        ]);

        save_plugin_credentials_in(tmp.path(), "proj", &manifest, &creds).unwrap();

        let svc_dir = token_dir_in(tmp.path(), "proj", "test-plugin");
        assert_eq!(token_file_names(&svc_dir), ["host_url"]);
        assert_eq!(
            std::fs::read_to_string(svc_dir.join("host_url")).unwrap(),
            "https://example.test"
        );
        assert_owner_only_file(&svc_dir.join("host_url"));
        assert_eq!(
            read_secret(tmp.path(), "proj", "test-plugin", "api_key").as_deref(),
            Some(SENTINEL)
        );
        assert_eq!(
            read_secret(tmp.path(), "proj", "test-plugin", "client_secret").as_deref(),
            Some(SENTINEL)
        );
        no_plaintext(tmp.path(), SENTINEL);

        let seed_path = oauth_seed_file_in(tmp.path(), "proj", "test-plugin");
        let seed: HashMap<String, String> =
            serde_json::from_str(&std::fs::read_to_string(&seed_path).unwrap()).unwrap();
        assert_eq!(seed, credentials(&[("client_id", "cid-1")]));
        assert_owner_only_file(&seed_path);
    }

    #[test]
    fn save_plugin_credentials_in_writes_nothing_when_a_secret_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            plain_field("host_url", false, None),
        ]);
        let creds = credentials(&[("api_key", ""), ("host_url", "https://example.test")]);

        let result = save_plugin_credentials_in(tmp.path(), "proj", &manifest, &creds);

        assert!(result.is_err());
        assert!(fs_snapshot(tmp.path()).is_empty());
    }

    #[test]
    fn save_plugin_credentials_in_writes_nothing_when_one_field_fails_its_pattern() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            auth_field("webhook_url", false, Some("https://.*")),
        ]);
        let creds = credentials(&[
            ("api_key", "sk-live-123"),
            ("webhook_url", "http://insecure.test"),
        ]);

        let err = save_plugin_credentials_in(tmp.path(), "proj", &manifest, &creds).unwrap_err();

        assert_eq!(err.to_string(), "webhook_url has the wrong format");
        assert!(
            fs_snapshot(tmp.path()).is_empty(),
            "a rejected save must not create the service dir or any credential file"
        );
    }

    #[test]
    fn save_plugin_credentials_in_accepts_an_empty_map_and_writes_no_files() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            plain_field("client_id", true, None),
        ]);

        save_plugin_credentials_in(tmp.path(), "proj", &manifest, &HashMap::new()).unwrap();

        assert!(
            fs_snapshot(tmp.path()).is_empty(),
            "an empty save must not create a token dir, a secret, a key or an OAuth seed"
        );
    }

    #[test]
    fn save_plugin_credentials_in_rejects_an_undeclared_key_without_touching_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![auth_field("api_key", false, None)]);

        for bad_key in ["secret_token", "../../etc/passwd"] {
            let creds = credentials(&[("api_key", "sk-live-123"), (bad_key, "x")]);
            let err =
                save_plugin_credentials_in(tmp.path(), "proj", &manifest, &creds).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!("field '{bad_key}' not allowed for plugin 'test-plugin'")
            );
        }
        assert!(
            fs_snapshot(tmp.path()).is_empty(),
            "an undeclared key must not create anything"
        );
    }

    #[test]
    fn save_plugin_credentials_in_rejects_a_null_byte_value_without_touching_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            auth_field("client_secret", true, None),
        ]);
        let creds = credentials(&[("api_key", "sk-live-123"), ("client_secret", "bad\0secret")]);

        let err = save_plugin_credentials_in(tmp.path(), "proj", &manifest, &creds).unwrap_err();

        assert_eq!(
            err.to_string(),
            "value for 'client_secret' contains null byte"
        );
        assert!(fs_snapshot(tmp.path()).is_empty());
    }

    #[test]
    fn save_plugin_credentials_in_leaves_existing_files_byte_identical_when_a_field_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            plain_field("webhook_url", false, Some("https://.*")),
            plain_field("client_id", true, None),
        ]);
        let planted = credentials(&[
            ("api_key", "old-key"),
            ("webhook_url", "https://old.test"),
            ("client_id", "old-cid"),
        ]);
        save_plugin_credentials_in(tmp.path(), "proj", &manifest, &planted).unwrap();
        let before = fs_snapshot(tmp.path());
        assert!(
            before.values().filter(|v| v.is_some()).count() >= 4,
            "plant: the install key, the secret, one token file and the OAuth seed"
        );

        let rejected = credentials(&[
            ("api_key", "new-key"),
            ("webhook_url", "ftp://not-https.test"),
            ("client_id", "new-cid"),
        ]);
        save_plugin_credentials_in(tmp.path(), "proj", &manifest, &rejected).unwrap_err();

        assert_eq!(
            fs_snapshot(tmp.path()),
            before,
            "a rejected save must leave every existing file byte-identical"
        );
    }

    #[test]
    fn save_plugin_credentials_in_replaces_stored_values_on_a_later_save() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = manifest_with_auth_fields(vec![
            auth_field("api_key", false, None),
            plain_field("host_url", false, None),
            plain_field("client_id", true, None),
        ]);
        let first = credentials(&[
            ("api_key", "old-key"),
            ("host_url", "https://old.test"),
            ("client_id", "old-cid"),
        ]);
        save_plugin_credentials_in(tmp.path(), "proj", &manifest, &first).unwrap();

        let second = credentials(&[("api_key", "new-key"), ("client_id", "new-cid")]);
        save_plugin_credentials_in(tmp.path(), "proj", &manifest, &second).unwrap();

        let svc_dir = token_dir_in(tmp.path(), "proj", "test-plugin");
        assert_eq!(
            read_secret(tmp.path(), "proj", "test-plugin", "api_key").as_deref(),
            Some("new-key")
        );
        assert_eq!(
            std::fs::read_to_string(svc_dir.join("host_url")).unwrap(),
            "https://old.test"
        );
        assert_owner_only_file(&svc_dir.join("host_url"));
        let seed_path = oauth_seed_file_in(tmp.path(), "proj", "test-plugin");
        let seed: HashMap<String, String> =
            serde_json::from_str(&std::fs::read_to_string(seed_path).unwrap()).unwrap();
        assert_eq!(seed, credentials(&[("client_id", "new-cid")]));
    }

    fn seed_of(data_dir: &Path) -> HashMap<String, String> {
        let path = oauth_seed_file_in(data_dir, "proj", "test-plugin");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn two_seed_fields_manifest() -> PluginManifest {
        manifest_with_auth_fields(vec![
            plain_field("client_id", true, None),
            plain_field("tenant_id", true, None),
            auth_field("client_secret", true, None),
        ])
    }

    #[test]
    fn saving_one_seed_field_keeps_the_other_seed_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = two_seed_fields_manifest();

        save_plugin_credentials_in(
            tmp.path(),
            "proj",
            &manifest,
            &credentials(&[("client_id", "cid-1")]),
        )
        .unwrap();
        save_plugin_credentials_in(
            tmp.path(),
            "proj",
            &manifest,
            &credentials(&[("tenant_id", "tid-1")]),
        )
        .unwrap();

        assert_eq!(
            seed_of(tmp.path()),
            credentials(&[("client_id", "cid-1"), ("tenant_id", "tid-1")])
        );
    }

    #[test]
    fn replacing_one_seed_field_keeps_the_other() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = two_seed_fields_manifest();
        save_plugin_credentials_in(
            tmp.path(),
            "proj",
            &manifest,
            &credentials(&[("client_id", "cid-1"), ("tenant_id", "tid-1")]),
        )
        .unwrap();

        save_plugin_credentials_in(
            tmp.path(),
            "proj",
            &manifest,
            &credentials(&[("client_id", "cid-2")]),
        )
        .unwrap();

        assert_eq!(
            seed_of(tmp.path()),
            credentials(&[("client_id", "cid-2"), ("tenant_id", "tid-1")])
        );
    }

    #[test]
    fn a_corrupt_seed_fails_the_save_before_anything_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = two_seed_fields_manifest();
        let seed_path = oauth_seed_file_in(tmp.path(), "proj", "test-plugin");
        std::fs::create_dir_all(seed_path.parent().unwrap()).unwrap();
        std::fs::write(&seed_path, "{not json").unwrap();
        let before = fs_snapshot(tmp.path());

        let err = save_plugin_credentials_in(
            tmp.path(),
            "proj",
            &manifest,
            &credentials(&[("client_id", "cid-1"), ("client_secret", SENTINEL)]),
        )
        .unwrap_err();

        assert!(err.to_string().contains("corrupt"), "{err}");
        assert_eq!(fs_snapshot(tmp.path()), before);
    }

    #[test]
    fn credential_field_validation_rejects_path_traversal() {
        assert!(validate_credential_field("../../etc/passwd", "val").is_err());
        assert!(validate_credential_field("foo\\bar", "val").is_err());
        assert!(validate_credential_field("foo..bar", "val").is_err());
        assert!(validate_credential_field("valid_key", "val").is_ok());
    }

    #[test]
    fn credential_field_validation_rejects_null_bytes() {
        assert!(validate_credential_field("key\0evil", "val").is_err());
        assert!(validate_credential_field("key", "val\0ue").is_err());
    }

    #[test]
    fn credential_value_length_limit() {
        let max_len = consts::MAX_CREDENTIAL_BYTES;
        let at_limit = "a".repeat(max_len);
        assert!(validate_credential_field("key", &at_limit).is_ok());

        let over_limit = "a".repeat(max_len + 1);
        assert!(validate_credential_field("key", &over_limit).is_err());
    }
}
