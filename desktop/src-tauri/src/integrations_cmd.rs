use crate::types::{
    check_project, get_allowed_fields, get_auth_fields, is_secret_field, IntegrationStatusEntry,
    IntegrationsResponse, OsIntegrationStatusEntry,
};
use speedwave_runtime::config;
use speedwave_runtime::plugin;
use speedwave_runtime::secret_store::{
    builtin_secret_fields, is_builtin_secret_field, secret_exists_in, SecretName, SecretStore,
};

/// Re-auth banner trigger (SharePoint, Slack). ScopeMismatch, Stale, and an
/// expired Slack refresh token all collapse to one UI code.
fn detect_oauth_action_required(project: &str, service: &str) -> Option<String> {
    detect_oauth_action_required_in(speedwave_runtime::consts::data_dir(), project, service)
}

/// Required scopes per OAuth-refresh service (lowercase). `None` = service has
/// no banner logic yet — better no banner than a permanently wrong one.
fn required_scopes_for(service: &str) -> Option<Vec<String>> {
    match service {
        "sharepoint" => Some(sharepoint_required_scopes()),
        "slack" => Some(
            speedwave_runtime::consts::SLACK_OAUTH_BASE_SCOPES
                .iter()
                .map(|s| s.to_lowercase())
                .collect(),
        ),
        _ => None,
    }
}

/// Slack PKCE refresh tokens expire after 30 days (ADR-071) — past that, the
/// stored state cannot refresh and only a new sign-in helps.
const SLACK_REFRESH_TOKEN_MAX_AGE_DAYS: i64 = 30;

/// True when `lastRefreshAt` is older than the Slack refresh-token lifetime.
/// Malformed JSON / missing field return false — the Stale path covers those.
fn slack_refresh_token_expired(oauth_json_raw: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    let json: serde_json::Value = match serde_json::from_str(oauth_json_raw) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let Some(last_raw) = json.get("lastRefreshAt").and_then(|v| v.as_str()) else {
        return false;
    };
    let Ok(last) = chrono::DateTime::parse_from_rfc3339(last_raw) else {
        return false;
    };
    now.signed_duration_since(last) > chrono::Duration::days(SLACK_REFRESH_TOKEN_MAX_AGE_DAYS)
}

/// Parameterised by `data_dir` so unit tests avoid the `consts::data_dir()`
/// `OnceLock` cache. Production callers go through `detect_oauth_action_required`.
fn detect_oauth_action_required_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
) -> Option<String> {
    match speedwave_runtime::consts::find_mcp_service(service) {
        Some(d) if d.uses_oauth_refresh => {}
        _ => return None,
    }
    let required = required_scopes_for(service)?;
    let oauth_path = plugin::oauth_state_file_in(data_dir, project, service);
    let raw = match std::fs::read_to_string(&oauth_path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!(
                "cannot read OAuth state file {} ({e}) — treating as stale",
                oauth_path.display()
            );
            return Some("scope_mismatch".to_string());
        }
    };
    if service == "slack" && slack_refresh_token_expired(&raw, chrono::Utc::now()) {
        return Some("scope_mismatch".to_string());
    }
    match detect_scope_mismatch_or_stale(&raw, &required) {
        ReauthorizeReason::Ok => None,
        ReauthorizeReason::ScopeMismatch | ReauthorizeReason::Stale => {
            Some("scope_mismatch".to_string())
        }
    }
}

/// Outcome of inspecting `oauth.json` for re-consent triggers.
#[derive(Debug, PartialEq, Eq)]
enum ReauthorizeReason {
    /// State is well-formed and covers the required scopes.
    Ok,
    /// State is well-formed but granted scopes ⊊ required scopes.
    ScopeMismatch,
    /// State cannot be interpreted — corrupted JSON, wrong root type, missing
    /// `providerData` (pre-refactor file), or no `grantedScopes` array.
    Stale,
}

/// Pure helper for `detect_oauth_action_required`. Extracted so unit tests do not round-trip
/// through the filesystem and the `consts::data_dir()` `OnceLock` cache.
fn detect_scope_mismatch_or_stale(oauth_json_raw: &str, required: &[String]) -> ReauthorizeReason {
    let json: serde_json::Value = match serde_json::from_str(oauth_json_raw) {
        Ok(v) => v,
        Err(_) => return ReauthorizeReason::Stale,
    };
    let obj = match json.as_object() {
        Some(o) => o,
        None => return ReauthorizeReason::Stale,
    };
    if !obj.get("providerData").is_some_and(|v| v.is_object()) {
        return ReauthorizeReason::Stale;
    }
    let granted_arr = match obj.get("grantedScopes").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return ReauthorizeReason::Stale,
    };
    let granted: Vec<String> = granted_arr
        .iter()
        .filter_map(|s| s.as_str().map(|s| s.to_lowercase()))
        .collect();
    let covers = required
        .iter()
        .filter(|r| r.as_str() != OFFLINE_ACCESS_SCOPE)
        .all(|r| granted.contains(r));
    if covers {
        ReauthorizeReason::Ok
    } else {
        ReauthorizeReason::ScopeMismatch
    }
}

/// OIDC control scope (lowercase) excluded from the response-scope coverage
/// check — Microsoft does not return it in the token-response `scope` field.
const OFFLINE_ACCESS_SCOPE: &str = "offline_access";

fn sharepoint_required_scopes() -> Vec<String> {
    speedwave_runtime::consts::SHAREPOINT_OAUTH_SCOPES
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .collect()
}

/// "Connected to <team> · <user>" for services persisting workspace identity
/// in providerData (Slack). Best-effort: any read/parse failure yields `None`.
fn oauth_identity_for(project: &str, service: &str) -> Option<String> {
    oauth_identity_for_in(speedwave_runtime::consts::data_dir(), project, service)
}

/// `data_dir`-parameterised variant for tests (cf. `detect_oauth_action_required_in`).
fn oauth_identity_for_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
) -> Option<String> {
    if service != "slack" {
        return None;
    }
    let raw =
        std::fs::read_to_string(plugin::oauth_state_file_in(data_dir, project, service)).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let pd = json.get("providerData")?;
    let team = pd.get("teamName").and_then(|v| v.as_str());
    let user = pd
        .get("authedUserName")
        .and_then(|v| v.as_str())
        .or_else(|| pd.get("authedUserId").and_then(|v| v.as_str()));
    match (team, user) {
        (Some(t), Some(u)) => Some(format!("{t} · {u}")),
        (Some(t), None) => Some(t.to_string()),
        _ => None,
    }
}

/// Returns the field keys that Redmine stores in config.json (derived from SSOT in consts).
fn redmine_config_json_fields() -> Vec<&'static str> {
    speedwave_runtime::consts::find_mcp_service("redmine")
        .map(|svc| {
            svc.auth_fields
                .iter()
                .filter(|f| f.stored_in_config_json)
                .map(|f| f.key)
                .collect()
        })
        .unwrap_or_default()
}

fn has_any_credential_file(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    files: &[&str],
) -> bool {
    let svc_token_dir = plugin::token_dir_in(data_dir, project, service);
    files.iter().any(|name| {
        if is_builtin_secret_field(service, name) {
            return secret_present(data_dir, project, service, name);
        }
        std::fs::metadata(svc_token_dir.join(name))
            .map(|m| m.len() > 0)
            .unwrap_or(false)
    })
}

fn secret_present(data_dir: &std::path::Path, project: &str, service: &str, field: &str) -> bool {
    SecretName::integration(project, service, field)
        .is_ok_and(|name| secret_exists_in(data_dir, &name))
}

fn read_service_config(svc_token_dir: &std::path::Path) -> serde_json::Value {
    let config_path = svc_token_dir.join("config.json");
    std::fs::read_to_string(&config_path)
        .ok()
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Reads current values for Redmine-specific fields from config.json and
/// extracts mappings. Called by `get_integrations` for the redmine service.
fn read_redmine_current_values(
    svc_token_dir: &std::path::Path,
    auth_fields: &[crate::types::AuthField],
) -> (
    std::collections::HashMap<String, String>,
    Option<std::collections::HashMap<String, serde_json::Value>>,
) {
    let config_json = read_service_config(svc_token_dir);

    let mut current_values = std::collections::HashMap::new();
    for field in auth_fields {
        if is_secret_field(&field.key) {
            continue;
        }
        if redmine_config_json_fields().contains(&field.key.as_str()) {
            if let Some(val) = config_json.get(&field.key).and_then(|v| v.as_str()) {
                current_values.insert(field.key.clone(), val.to_string());
            }
        } else {
            let path = svc_token_dir.join(&field.key);
            if let Ok(content) = std::fs::read_to_string(&path) {
                let trimmed = content.trim().to_string();
                if !trimmed.is_empty() {
                    current_values.insert(field.key.clone(), trimmed);
                }
            }
        }
    }

    let mappings = config_json
        .get("mappings")
        .cloned()
        .and_then(|m| serde_json::from_value(m).ok());

    (current_values, mappings)
}

fn save_redmine_credentials(
    data_dir: &std::path::Path,
    project: &str,
    credentials: &std::collections::HashMap<String, String>,
    allowed: &[&str],
) -> Result<(), String> {
    let svc_dir = plugin::token_dir_in(data_dir, project, "redmine");
    let config_fields = redmine_config_json_fields();
    for (key, value) in credentials {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("field '{}' not allowed for service 'redmine'", key));
        }
        validate_credential_field(key, value)?;
        if key == "host_url" {
            crate::redmine_api_cmd::validate_redmine_host_url(value)?;
        }
    }

    let has_config_fields = credentials
        .keys()
        .any(|k| config_fields.contains(&k.as_str()));
    let config_path = svc_dir.join("config.json");
    let mut config_obj = if has_config_fields {
        if let Ok(content) = std::fs::read_to_string(&config_path) {
            serde_json::from_str::<serde_json::Value>(&content)
                .map_err(|e| format!("existing config.json is corrupted: {e}"))?
        } else {
            serde_json::json!({})
        }
    } else {
        serde_json::json!({})
    };

    let mut secrets: Vec<(&str, &str)> = Vec::new();
    let mut plain: Vec<(&str, &str)> = Vec::new();
    for (key, value) in credentials {
        if is_builtin_secret_field("redmine", key) {
            secrets.push((key.as_str(), value.as_str()));
        } else if config_fields.contains(&key.as_str()) {
            config_obj[key] = serde_json::Value::String(value.clone());
        } else {
            plain.push((key.as_str(), value.as_str()));
        }
    }

    write_secret_fields(data_dir, project, "redmine", &secrets)?;
    write_plain_token_files(&svc_dir, &plain)?;

    if has_config_fields {
        std::fs::create_dir_all(&svc_dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(&config_obj).map_err(|e| e.to_string())?;
        speedwave_runtime::fs_perms::write_restricted_file(&config_path, &json)
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

fn write_secret_fields(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    secrets: &[(&str, &str)],
) -> Result<(), String> {
    if secrets.is_empty() {
        return Ok(());
    }
    let store = SecretStore::open(data_dir).map_err(|e| e.to_string())?;
    for (field, value) in secrets {
        let name = SecretName::integration(project, service, field).map_err(|e| e.to_string())?;
        let written = if value.is_empty() {
            store.delete(&name)
        } else {
            store.write(&name, value)
        };
        written.map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_plain_token_files(
    svc_dir: &std::path::Path,
    files: &[(&str, &str)],
) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(svc_dir).map_err(|e| e.to_string())?;
    for (key, value) in files {
        speedwave_runtime::fs_perms::write_restricted_file(&svc_dir.join(key), value)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Validates a credential field name and value.
fn validate_credential_field(key: &str, value: &str) -> Result<(), String> {
    if key.contains('/') || key.contains('\\') || key.contains("..") || key.contains('\0') {
        return Err(format!("invalid field name: {}", key));
    }
    if value.contains('\0') {
        return Err(format!("value for '{}' contains null byte", key));
    }
    if value.len() > crate::types::MAX_CREDENTIAL_BYTES {
        return Err(format!(
            "value for '{}' exceeds {} bytes",
            key,
            crate::types::MAX_CREDENTIAL_BYTES
        ));
    }
    Ok(())
}

#[tauri::command]
pub fn get_integrations(project: String) -> Result<IntegrationsResponse, String> {
    check_project(&project)?;
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    let project_dir = user_config
        .find_project(&project)
        .map(|p| p.dir.as_str())
        .ok_or_else(|| format!("project '{}' not found in config", project))?;
    let integrations =
        config::resolve_integrations(std::path::Path::new(project_dir), &user_config, &project);

    let tokens_dir = speedwave_runtime::consts::data_dir()
        .join("tokens")
        .join(&project);

    let mut service_entries = Vec::new();

    for svc_desc in speedwave_runtime::consts::TOGGLEABLE_MCP_SERVICES {
        let svc = svc_desc.config_key;
        let display_name = svc_desc.display_name;
        let description = svc_desc.description;
        let enabled = integrations.is_service_enabled(svc).unwrap_or(false);

        let svc_token_dir = tokens_dir.join(svc);
        let auth_fields = get_auth_fields(svc);

        let configured = is_service_configured(&project, svc);

        let (current_values, mappings) = if svc == "redmine" {
            read_redmine_current_values(&svc_token_dir, &auth_fields)
        } else {
            let mut values = std::collections::HashMap::new();
            let oauth_state_json: Option<serde_json::Value> =
                if svc_desc.oauth_state_fields.is_some() {
                    std::fs::read_to_string(plugin::oauth_state_file(&project, svc))
                        .ok()
                        .and_then(|s| serde_json::from_str(&s).ok())
                } else {
                    None
                };
            for field in &auth_fields {
                if is_builtin_secret_field(svc, &field.key) {
                    continue;
                }
                let descriptor = svc_desc
                    .auth_fields
                    .iter()
                    .find(|f| f.key == field.key)
                    .map(|f| f.storage);
                match descriptor {
                    Some(
                        storage @ (speedwave_runtime::consts::FieldStorage::OAuthState
                        | speedwave_runtime::consts::FieldStorage::OAuthStateProviderData),
                    ) => {
                        if let Some(json) = &oauth_state_json {
                            if let Some(v) = get_oauth_field(json, storage, &field.key) {
                                if !v.is_empty() {
                                    values.insert(field.key.clone(), v.to_string());
                                }
                            }
                        }
                    }
                    _ => {
                        let path = svc_token_dir.join(&field.key);
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            let trimmed = content.trim().to_string();
                            if !trimmed.is_empty() {
                                values.insert(field.key.clone(), trimmed);
                            }
                        }
                    }
                }
            }
            (values, None)
        };

        let oauth_action_required = detect_oauth_action_required(&project, svc);

        let all_optional =
            !svc_desc.auth_fields.is_empty() && svc_desc.auth_fields.iter().all(|f| f.optional);
        let badge = if all_optional
            && configured
            && has_any_credential_file(
                speedwave_runtime::consts::data_dir(),
                &project,
                svc,
                svc_desc.credential_files,
            ) {
            None
        } else {
            svc_desc.badge.map(|b| b.to_string())
        };

        service_entries.push(IntegrationStatusEntry {
            service: svc.to_string(),
            enabled,
            configured,
            display_name: display_name.to_string(),
            description: description.to_string(),
            auth_fields: auth_fields.clone(),
            current_values,
            mappings,
            badge,
            oauth_action_required,
            oauth_identity: oauth_identity_for(&project, svc),
            oauth_provider_label: svc_desc.oauth_provider_label.map(str::to_string),
        });
    }

    let os = if cfg!(target_os = "macos") {
        speedwave_runtime::consts::TOGGLEABLE_OS_SERVICES
            .iter()
            .map(|svc| OsIntegrationStatusEntry {
                service: svc.config_key.to_string(),
                enabled: integrations
                    .is_os_service_enabled(svc.config_key)
                    .unwrap_or(false),
                display_name: svc.display_name.to_string(),
                description: svc.description.to_string(),
            })
            .collect()
    } else {
        vec![]
    };

    Ok(IntegrationsResponse {
        services: service_entries,
        os,
    })
}

pub(crate) fn is_service_configured(project: &str, service: &str) -> bool {
    is_service_configured_in(speedwave_runtime::consts::data_dir(), project, service)
}

/// `data_dir`-parameterised variant (see `plugin_oauth_expires_at_in` in `plugin_cmd.rs`).
pub(crate) fn is_service_configured_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
) -> bool {
    let svc_desc = match speedwave_runtime::consts::find_mcp_service(service) {
        Some(d) => d,
        None => return false,
    };
    if svc_desc.auth_fields.is_empty() {
        return true;
    }
    let svc_token_dir = data_dir.join("tokens").join(project).join(service);

    let has_config_fields = svc_desc.auth_fields.iter().any(|f| f.stored_in_config_json);
    let config_json = if has_config_fields {
        read_service_config(&svc_token_dir)
    } else {
        serde_json::json!({})
    };

    let oauth_state_json: Option<serde_json::Value> = if svc_desc.oauth_state_fields.is_some() {
        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, project, service);
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    } else {
        None
    };

    svc_desc
        .auth_fields
        .iter()
        .filter(|f| !f.optional)
        .all(|f| {
            if f.is_secret {
                return secret_present(data_dir, project, service, f.key);
            }
            match f.storage {
                speedwave_runtime::consts::FieldStorage::OAuthState
                | speedwave_runtime::consts::FieldStorage::OAuthStateProviderData => {
                    oauth_state_json
                        .as_ref()
                        .and_then(|j| get_oauth_field(j, f.storage, f.key))
                        .map(|s| !s.is_empty())
                        .unwrap_or(false)
                }
                speedwave_runtime::consts::FieldStorage::WorkerMountedConfig => config_json
                    .get(f.key)
                    .and_then(|v| v.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false),
                speedwave_runtime::consts::FieldStorage::WorkerMountedToken => {
                    let path = svc_token_dir.join(f.key);
                    std::fs::metadata(&path)
                        .map(|m| m.len() > 0)
                        .unwrap_or(false)
                }
            }
        })
}

/// snake_case descriptor key → camelCase property name used in oauth.json.
/// Delegates to the runtime SSOT so the mapping lives in one place.
fn snake_to_oauth_json_key(key: &str) -> &str {
    speedwave_runtime::oauth_persist::oauth_json_key_for(key)
}

fn get_oauth_field<'a>(
    json: &'a serde_json::Value,
    storage: speedwave_runtime::consts::FieldStorage,
    key: &str,
) -> Option<&'a str> {
    use speedwave_runtime::consts::FieldStorage;
    let value = match storage {
        FieldStorage::OAuthStateProviderData => {
            let prop = snake_to_oauth_json_key(key);
            json.get("providerData").and_then(|p| p.get(prop))
        }
        FieldStorage::OAuthState => json.get(snake_to_oauth_json_key(key)),
        _ => return None,
    };
    value.and_then(|v| v.as_str())
}

#[cfg(test)]
fn is_service_configured_with_home(home: &std::path::Path, project: &str, service: &str) -> bool {
    let data_dir = home.join(speedwave_runtime::consts::DATA_DIR);
    is_service_configured_in(&data_dir, project, service)
}

#[tauri::command]
pub fn set_integration_enabled(
    project: String,
    service: String,
    enabled: bool,
) -> Result<(), String> {
    check_project(&project)?;
    log::info!(
        "setting integration enabled state project={project} service={service} enabled={enabled}"
    );

    if enabled && !is_service_configured(&project, &service) {
        return Err(format!("{service} has no credentials configured"));
    }

    config::with_config_lock(|| {
        let mut user_config = config::load_user_config()?;

        let entry = user_config
            .find_project_mut(&project)
            .ok_or_else(|| anyhow::anyhow!("project '{}' not found in config", project))?;

        let integrations = entry.integrations.get_or_insert_with(Default::default);
        let cfg = config::IntegrationConfig {
            enabled: Some(enabled),
            ..Default::default()
        };

        if !integrations.set_service(&service, cfg) {
            return Err(anyhow::anyhow!("unknown service: {}", service));
        }

        config::save_user_config(&user_config)
    })
    .map_err(|e| e.to_string())
}

/// Resolves the absolute path to a native macOS CLI binary. `resources_dir` `Some` selects the
/// bundle dir; `None` selects the dev fallback under `native/macos/<pkg>/.build/release/<binary>`.
fn resolve_native_cli_binary_in(
    service: &str,
    resources_dir: Option<&std::path::Path>,
) -> Result<std::path::PathBuf, String> {
    let (binary_name, pkg_dir) = match service {
        "reminders" => ("reminders-cli", "reminders"),
        "calendar" => ("calendar-cli", "calendar"),
        "mail" => ("mail-cli", "mail"),
        "notes" => ("notes-cli", "notes"),
        _ => return Err(format!("unknown OS service: {service}")),
    };

    if let Some(dir) = resources_dir {
        return Ok(dir.join(binary_name));
    }

    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    Ok(std::path::PathBuf::from(manifest_dir)
        .join("../../native/macos")
        .join(pkg_dir)
        .join(".build/release")
        .join(binary_name))
}

const TARGET_NOT_RUNNING_STATUS: &str = "targetNotRunning";

#[derive(Debug, PartialEq)]
struct PermissionRefusal {
    status: Option<String>,
    reason: String,
}

impl From<String> for PermissionRefusal {
    fn from(reason: String) -> Self {
        Self {
            status: None,
            reason,
        }
    }
}

/// Parses `check_permission` JSON `{"granted": bool, "status": str, "error": str}`. `Ok(())` if
/// `granted` is boolean `true`; otherwise the refusal, with the CLI's status when it gave one.
fn parse_permission_output(stdout: &str) -> Result<(), PermissionRefusal> {
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("Failed to parse permission check output: {e}"))?;

    let granted = parsed
        .get("granted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if granted {
        return Ok(());
    }

    let raw_error = parsed
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("Permission denied");

    Err(PermissionRefusal {
        status: parsed
            .get("status")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        reason: speedwave_runtime::log_sanitizer::sanitize(raw_error),
    })
}

/// Checks macOS TCC/Automation permission for the given OS service.
/// Spawns the native CLI with `check_permission` and parses the JSON output.
fn check_os_permission(service: &str, launch_if_needed: bool) -> Result<(), PermissionRefusal> {
    check_os_permission_with_timeout(
        service,
        launch_if_needed,
        std::time::Duration::from_secs(60),
    )
}

/// Inner implementation with configurable timeout for testability. `launch_if_needed=true`
/// auto-launches the target app; `false` keeps the check passive.
fn check_os_permission_with_timeout(
    service: &str,
    launch_if_needed: bool,
    timeout: std::time::Duration,
) -> Result<(), PermissionRefusal> {
    let resources_dir = std::env::var(speedwave_runtime::consts::BUNDLE_RESOURCES_ENV)
        .ok()
        .map(std::path::PathBuf::from);
    check_os_permission_with_timeout_in(
        service,
        launch_if_needed,
        timeout,
        resources_dir.as_deref(),
    )
}

/// Parameterised by `resources_dir` so unit tests pass a tempdir directly
/// instead of mutating the global `BUNDLE_RESOURCES_ENV`.
fn check_os_permission_with_timeout_in(
    service: &str,
    launch_if_needed: bool,
    timeout: std::time::Duration,
    resources_dir: Option<&std::path::Path>,
) -> Result<(), PermissionRefusal> {
    let binary_path = resolve_native_cli_binary_in(service, resources_dir)?;
    log::info!(
        "spawning {service}-cli check_permission launch={launch_if_needed} (binary={})",
        binary_path.display()
    );
    let spawn_started = std::time::Instant::now();

    let mut cmd = std::process::Command::new(&binary_path);
    cmd.arg("check_permission");
    if launch_if_needed {
        cmd.arg("--launch");
    }
    let output =
        speedwave_runtime::binary::run_with_timeout_capture(&mut cmd, timeout).map_err(|e| {
            if e.to_string().contains("timed out after") {
                log::warn!(
                    "{service}-cli run failed: {e} (binary={})",
                    binary_path.display()
                );
            } else {
                log::error!(
                    "{service}-cli run failed: {e} (binary={})",
                    binary_path.display()
                );
            }
            format!(
                "Failed to run permission check for {service}: {e}. Binary: {}",
                binary_path.display()
            )
        })?;
    let status = output.status;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    let elapsed_ms = spawn_started.elapsed().as_millis();
    log::debug!(
        "{service}-cli exited code={} elapsed_ms={elapsed_ms} stdout_len={} stderr_len={}",
        status.code().unwrap_or(-1),
        stdout.len(),
        stderr.len()
    );

    if !stderr.trim().is_empty() {
        for line in stderr.lines() {
            log::info!("{service}-cli stderr: {line}");
        }
    }

    if !status.success() {
        let detail = if stderr.trim().is_empty() {
            format!("exit code {}", status.code().unwrap_or(-1))
        } else {
            stderr.trim().to_string()
        };
        log::warn!(
            "{service}-cli exited non-zero (code={}): {detail}",
            status.code().unwrap_or(-1)
        );
        return Err(format!("Permission check failed: {detail}").into());
    }

    let parse_result = parse_permission_output(&stdout);
    match &parse_result {
        Ok(()) => log::info!("{service} permission GRANTED"),
        Err(refusal) => log::warn!("{service} permission NOT GRANTED — {}", refusal.reason),
    }
    parse_result
}

#[tauri::command]
pub fn set_os_integration_enabled(
    project: String,
    service: String,
    enabled: bool,
) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("OS integrations are only available on macOS".to_string());
    }
    check_project(&project)?;
    log::info!(
        "setting OS integration enabled state project={project} service={service} enabled={enabled}"
    );

    if enabled {
        if let Err(refusal) = check_os_permission(&service, true) {
            log::warn!(
                "rejecting enable for {service} (project={project}) — {}",
                refusal.reason
            );
            return Err(refusal.reason);
        }
    }

    let result = config::with_config_lock(|| {
        let mut user_config = config::load_user_config()?;

        let entry = user_config
            .find_project_mut(&project)
            .ok_or_else(|| anyhow::anyhow!("project '{}' not found in config", project))?;

        let integrations = entry.integrations.get_or_insert_with(Default::default);
        let os = integrations.os.get_or_insert_with(Default::default);
        let cfg = config::IntegrationConfig {
            enabled: Some(enabled),
            ..Default::default()
        };

        if !os.set_service(&service, cfg) {
            return Err(anyhow::anyhow!("unknown OS service: {}", service));
        }

        config::save_user_config(&user_config)
    })
    .map_err(|e| e.to_string());

    match &result {
        Ok(()) => log::info!(
            "persisted OS integration state project={project} service={service} enabled={enabled}"
        ),
        Err(e) => log::error!(
            "failed to persist OS integration state project={project} service={service} enabled={enabled} — {e}"
        ),
    }
    result
}

/// Result of validating one OS integration against the actual macOS TCC state. Returned per-service
/// to the frontend so the UI can render a toast for each integration that was auto-disabled.
#[derive(serde::Serialize, Debug, Clone, PartialEq)]
pub struct OsIntegrationValidation {
    pub service: String,
    pub previous_enabled: bool,
    pub new_enabled: bool,
    pub reason: String,
}

/// Reconcile enabled OS integrations with live macOS TCC state — auto-disable any whose
/// permission no longer holds. No-op on non-macOS. Embedded-Info.plist ID migration: ADR-049.
#[tauri::command]
pub fn validate_os_integrations_on_startup(
    project: String,
) -> Result<Vec<OsIntegrationValidation>, String> {
    if !cfg!(target_os = "macos") {
        log::debug!("skipping OS integration validation on non-macOS host (project={project})");
        return Ok(Vec::new());
    }
    check_project(&project)?;
    log::info!("validating OS integrations on startup project={project} — start");

    let os_services: Vec<&'static str> = speedwave_runtime::consts::TOGGLEABLE_OS_SERVICES
        .iter()
        .map(|s| s.config_key)
        .collect();

    let prev_state: std::collections::HashMap<&'static str, bool> =
        config::with_config_lock(|| {
            let user_config = config::load_user_config()?;
            let entry = user_config
                .find_project(&project)
                .ok_or_else(|| anyhow::anyhow!("project '{}' not found in config", project))?;
            let os_cfg = entry.integrations.as_ref().and_then(|i| i.os.as_ref());
            Ok(os_services
                .iter()
                .map(|svc| {
                    let enabled = os_cfg
                        .and_then(|os| os.get_service(svc))
                        .and_then(|cfg| cfg.enabled)
                        .unwrap_or(false);
                    (*svc, enabled)
                })
                .collect())
        })
        .map_err(|e: anyhow::Error| {
            log::error!("OS integration config snapshot failed for project={project}: {e}");
            e.to_string()
        })?;

    let to_check: Vec<&'static str> = os_services
        .iter()
        .filter(|svc| *prev_state.get(*svc).unwrap_or(&false))
        .copied()
        .collect();
    let already_disabled = os_services.len() - to_check.len();
    let checked = to_check.len();
    for svc in &os_services {
        if !*prev_state.get(svc).unwrap_or(&false) {
            log::debug!("skipping {svc} (already disabled in config)");
        }
    }

    let handles: Vec<(
        &'static str,
        std::thread::JoinHandle<Result<(), PermissionRefusal>>,
    )> = to_check
        .into_iter()
        .map(|svc| {
            log::info!("checking {svc} (currently enabled in config)");
            let handle = std::thread::spawn(move || check_os_permission(svc, false));
            (svc, handle)
        })
        .collect();

    let mut validations: Vec<OsIntegrationValidation> = Vec::new();
    let mut to_disable: Vec<&'static str> = Vec::new();
    for (svc, handle) in handles {
        let result = handle
            .join()
            .unwrap_or_else(|_| Err(format!("validate worker thread for {svc} panicked").into()));
        if let Some(validation) = startup_validation(svc, result) {
            to_disable.push(svc);
            validations.push(validation);
        }
    }

    if !to_disable.is_empty() {
        config::with_config_lock(|| {
            let mut user_config = config::load_user_config()?;
            let entry = user_config
                .find_project_mut(&project)
                .ok_or_else(|| anyhow::anyhow!("project '{}' not found in config", project))?;
            let integrations = entry.integrations.get_or_insert_with(Default::default);
            let os = integrations.os.get_or_insert_with(Default::default);
            for svc in &to_disable {
                os.set_service(
                    svc,
                    config::IntegrationConfig {
                        enabled: Some(false),
                        ..Default::default()
                    },
                );
            }
            config::save_user_config(&user_config)
        })
        .map_err(|e| {
            log::error!("OS integration config persist failed for project={project}: {e}");
            e.to_string()
        })?;
    }

    log::info!(
        "OS integration validation done for project={project} — total_services={} checked={checked} skipped_already_disabled={already_disabled} auto_disabled={} services=[{}]",
        os_services.len(),
        validations.len(),
        validations.iter().map(|v| v.service.as_str()).collect::<Vec<_>>().join(",")
    );

    Ok(validations)
}

fn startup_validation(
    service: &str,
    check: Result<(), PermissionRefusal>,
) -> Option<OsIntegrationValidation> {
    match check {
        Ok(()) => {
            log::info!("{service} VALID (TCC granted, keeping enabled)");
            None
        }
        Err(refusal) if refusal.status.as_deref() == Some(TARGET_NOT_RUNNING_STATUS) => {
            log::info!(
                "keeping {service} enabled, its permission cannot be read now: {}",
                refusal.reason
            );
            None
        }
        Err(refusal) => {
            log::warn!(
                "auto-disabling {service} (was enabled, TCC reports: {})",
                refusal.reason
            );
            Some(OsIntegrationValidation {
                service: service.to_string(),
                previous_enabled: true,
                new_enabled: false,
                reason: refusal.reason,
            })
        }
    }
}

#[tauri::command]
pub fn save_integration_credentials(
    project: String,
    service: String,
    credentials: std::collections::HashMap<String, String>,
) -> Result<(), String> {
    check_project(&project)?;
    log::info!("saving integration credentials project={project} service={service}");
    let allowed =
        get_allowed_fields(&service).ok_or_else(|| format!("unknown service: {}", service))?;

    let data_dir = speedwave_runtime::consts::data_dir();
    if service == "redmine" {
        save_redmine_credentials(data_dir, &project, &credentials, allowed)?;
    } else {
        save_with_field_storage(data_dir, &project, &service, &credentials)?;
    }
    restage_container_secrets(&project);
    Ok(())
}

fn save_with_field_storage(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    credentials: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    use std::collections::HashMap;
    let svc_desc = speedwave_runtime::consts::find_mcp_service(service)
        .ok_or_else(|| format!("unknown service: {}", service))?;

    let mut to_oauth_json: HashMap<&str, (speedwave_runtime::consts::FieldStorage, &str)> =
        HashMap::new();
    let mut to_tokens_dir: Vec<(&str, &str)> = Vec::new();
    let mut to_store: Vec<(&str, &str)> = Vec::new();
    for (key, value) in credentials {
        if !crate::types::is_allowed_field(service, key) {
            return Err(format!(
                "field '{}' not allowed for service '{}'",
                key, service
            ));
        }
        validate_credential_field(key, value)?;
        if is_builtin_secret_field(service, key) {
            to_store.push((key.as_str(), value.as_str()));
            continue;
        }
        match crate::types::field_storage(service, key) {
            Some(s @ speedwave_runtime::consts::FieldStorage::OAuthState)
            | Some(s @ speedwave_runtime::consts::FieldStorage::OAuthStateProviderData) => {
                to_oauth_json.insert(key.as_str(), (s, value.as_str()));
            }
            _ => to_tokens_dir.push((key.as_str(), value.as_str())),
        }
    }
    if !to_oauth_json.is_empty() && svc_desc.oauth_state_fields.is_none() {
        return Err(format!(
            "service '{}' has no oauth_state_fields but received OAuth-state values",
            service
        ));
    }

    write_secret_fields(data_dir, project, service, &to_store)?;
    write_plain_token_files(
        &plugin::token_dir_in(data_dir, project, service),
        &to_tokens_dir,
    )?;
    if !to_oauth_json.is_empty() {
        merge_oauth_state_json_in(data_dir, project, service, &to_oauth_json)?;
    }
    Ok(())
}

fn merge_oauth_state_json_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    fields: &std::collections::HashMap<&str, (speedwave_runtime::consts::FieldStorage, &str)>,
) -> Result<(), String> {
    use speedwave_runtime::consts::FieldStorage;
    if let Some(secret) = fields
        .keys()
        .find(|key| is_builtin_secret_field(service, key))
    {
        return Err(format!(
            "field '{secret}' is a secret and not stored in the OAuth state"
        ));
    }
    let provider = provider_id_for_service(service)
        .ok_or_else(|| format!("service '{service}' has no provider id mapping"))?;
    let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, project, service);
    let parent = path.parent().ok_or_else(|| "no parent".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    speedwave_runtime::fs_perms::set_owner_only_dir(parent)?;
    let mut state: serde_json::Value = read_existing_oauth_state(&path, provider)?;
    let obj = state
        .as_object_mut()
        .ok_or_else(|| "oauth state must be a JSON object".to_string())?;
    speedwave_runtime::oauth_persist::ensure_provider_data_object(obj);
    for (key, (storage, value)) in fields {
        let prop = snake_to_oauth_json_key(key).to_string();
        match storage {
            FieldStorage::OAuthStateProviderData => {
                if let Some(pd) = obj.get_mut("providerData").and_then(|v| v.as_object_mut()) {
                    pd.insert(prop, serde_json::json!(value));
                }
            }
            FieldStorage::OAuthState => {
                obj.insert(prop, serde_json::json!(value));
            }
            _ => {
                return Err(format!("field '{key}' is not an OAuth-state storage tier"));
            }
        }
    }
    let body = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())? + "\n";
    speedwave_runtime::fs_perms::write_restricted_file(&path, &body).map_err(|e| e.to_string())
}

/// Corrupt JSON: warn + fresh skeleton (silent loss would orphan the user).
fn read_existing_oauth_state(
    path: &std::path::Path,
    provider: &str,
) -> Result<serde_json::Value, String> {
    if !path.exists() {
        return Ok(fresh_oauth_skeleton(provider));
    }
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    match serde_json::from_str(&raw) {
        Ok(v) => Ok(v),
        Err(e) => {
            log::warn!(
                "OAuth state at {} is corrupt — replacing with a fresh skeleton, losing pre-existing fields ({e})",
                path.display()
            );
            Ok(fresh_oauth_skeleton(provider))
        }
    }
}

fn fresh_oauth_skeleton(provider: &str) -> serde_json::Value {
    serde_json::json!({ "provider": provider, "providerData": {} })
}

fn provider_id_for_service(service: &str) -> Option<&'static str> {
    match service {
        "sharepoint" => Some(crate::oauth_providers::MICROSOFT_PROVIDER_ID),
        "slack" => Some(crate::oauth_providers::SLACK_PROVIDER_ID),
        _ => None,
    }
}

#[tauri::command]
pub fn save_redmine_mappings(
    project: String,
    mappings: std::collections::HashMap<String, serde_json::Value>,
) -> Result<(), String> {
    check_project(&project)?;
    log::info!("saving Redmine mappings project={project}");
    let config_path = speedwave_runtime::consts::data_dir()
        .join("tokens")
        .join(&project)
        .join("redmine")
        .join("config.json");

    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut config_obj = if let Ok(content) = std::fs::read_to_string(&config_path) {
        serde_json::from_str::<serde_json::Value>(&content)
            .map_err(|e| format!("existing config.json is corrupted: {e}"))?
    } else {
        serde_json::json!({})
    };

    for key in mappings.keys() {
        if key.contains('/') || key.contains('\\') || key.contains("..") || key.len() > 255 {
            return Err(format!("invalid mapping key: {}", key));
        }
    }

    for (key, value) in &mappings {
        if !value.is_number() && !value.is_null() {
            return Err(format!(
                "mapping value for '{}' must be a number, got: {}",
                key, value
            ));
        }
    }
    config_obj["mappings"] = serde_json::Value::Object(mappings.into_iter().collect());

    let json = serde_json::to_string_pretty(&config_obj).map_err(|e| e.to_string())?;
    speedwave_runtime::fs_perms::write_restricted_file(&config_path, &json)
        .map_err(|e| e.to_string())?;
    restage_container_secrets(&project);

    Ok(())
}

fn remove_credential_files(svc_dir: &std::path::Path, files: &[&str]) -> Result<(), String> {
    for &file in files {
        let path = svc_dir.join(file);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn remove_integration_credentials_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    files: &[&str],
) -> Result<(), String> {
    remove_integration_secrets_in(data_dir, project, service)?;
    remove_credential_files(&plugin::token_dir_in(data_dir, project, service), files)?;
    let svc_desc = speedwave_runtime::consts::find_mcp_service(service);
    if svc_desc.is_some_and(|d| d.oauth_state_fields.is_some()) {
        let oauth_path = plugin::oauth_state_file_in(data_dir, project, service);
        if oauth_path.exists() {
            std::fs::remove_file(&oauth_path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn remove_integration_secrets_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
) -> Result<(), String> {
    let mut names = Vec::new();
    for field in builtin_secret_fields(service) {
        names.push(SecretName::integration(project, service, field));
    }
    if speedwave_runtime::consts::find_mcp_service(service)
        .is_some_and(|d| d.oauth_state_fields.is_some())
    {
        names.push(SecretName::oauth_client_secret(project, service));
    }
    if names.is_empty() {
        return Ok(());
    }
    let store = SecretStore::open(data_dir).map_err(|e| e.to_string())?;
    for name in names {
        let name = name.map_err(|e| e.to_string())?;
        store.delete(&name).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn delete_integration_credentials(project: String, service: String) -> Result<(), String> {
    check_project(&project)?;
    log::info!("deleting integration credentials project={project} service={service}");
    let allowed =
        get_allowed_fields(&service).ok_or_else(|| format!("unknown service: {}", service))?;

    remove_integration_credentials_in(
        speedwave_runtime::consts::data_dir(),
        &project,
        &service,
        allowed,
    )?;

    let svc_desc = speedwave_runtime::consts::find_mcp_service(&service);
    let all_optional = svc_desc
        .map(|d| !d.auth_fields.is_empty() && d.auth_fields.iter().all(|f| f.optional))
        .unwrap_or(false);

    if !all_optional {
        config::with_config_lock(|| {
            let mut user_config = config::load_user_config()?;
            if let Some(entry) = user_config.find_project_mut(&project) {
                let integrations = entry.integrations.get_or_insert_with(Default::default);
                let cfg = config::IntegrationConfig {
                    enabled: Some(false),
                    ..Default::default()
                };
                integrations.set_service(&service, cfg);
                config::save_user_config(&user_config)?;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    }

    restage_container_secrets(&project);
    Ok(())
}

pub(crate) fn restage_container_secrets(project: &str) {
    let project = project.to_string();
    let spawned = std::thread::Builder::new()
        .name("restage-secrets".to_string())
        .spawn(move || {
            let _ = restage_secrets(&speedwave_runtime::runtime::detect_runtime(), &project);
        });
    if spawned.is_err() {
        log::warn!("failed to start the container secrets update");
    }
}

pub(crate) fn restage_container_secrets_now(project: &str) -> Result<(), String> {
    let data_dir = speedwave_runtime::consts::data_dir();
    if project_has_no_llm_provider_in(data_dir, project)? {
        return Ok(());
    }
    restage_secrets(&speedwave_runtime::runtime::detect_runtime(), project)
}

pub(crate) fn restage_container_secrets_after_key_deletion(project: &str) -> Result<(), String> {
    restage_after_key_deletion_in(
        speedwave_runtime::consts::data_dir(),
        project,
        restage_container_secrets_now,
    )
}

fn restage_after_key_deletion_in(
    data_dir: &std::path::Path,
    project: &str,
    restage: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    if project_has_no_llm_provider_in(data_dir, project)? {
        return Err("The key is deleted on this computer, but the running containers still hold it until the project restarts. Restart the project to remove it.".to_string());
    }
    restage(project)
}

fn project_has_no_llm_provider_in(
    data_dir: &std::path::Path,
    project: &str,
) -> Result<bool, String> {
    let user_config =
        speedwave_runtime::config::load_user_config_from(&data_dir.join("config.json"))
            .map_err(|e| e.to_string())?;
    let entry = user_config
        .require_project(project)
        .map_err(|e| e.to_string())?;
    let (resolved, _) = speedwave_runtime::config::resolve_project_config_in(
        data_dir,
        std::path::Path::new(&entry.dir),
        &user_config,
        project,
    );
    Ok(resolved.llm.is_unconfigured())
}

fn restage_secrets(
    rt: &speedwave_runtime::runtime::LockedRuntime,
    project: &str,
) -> Result<(), String> {
    if !rt.is_available() {
        return Ok(());
    }
    rt.stage_project_secrets(project).map_err(|e| {
        log::warn!("could not update the container secrets of project {project}: {e:#}");
        format!(
            "The change is saved on this computer, but the running containers could not be updated ({}). Restart the project to apply it.",
            speedwave_runtime::build::user_facing_engine_error(&e)
        )
    })
}

/// Builds missing worker images for `project`. Returns sanitized error on failure.
pub fn ensure_project_images_built(
    rt: &speedwave_runtime::runtime::LockedRuntime,
    project: &str,
) -> Result<(), String> {
    let user_config = speedwave_runtime::config::load_user_config()
        .map_err(|e| format!("failed to load user config: {e}"))?;
    let dir = user_config
        .require_project(project)
        .map_err(|e| e.to_string())?
        .dir
        .clone();
    let integrations = speedwave_runtime::config::resolve_integrations(
        std::path::Path::new(&dir),
        &user_config,
        project,
    );
    let manifest = speedwave_runtime::bundle::load_current_bundle_manifest()
        .map_err(|e| format!("failed to load bundle manifest: {e:#}"))?;
    let enabled = speedwave_runtime::build::enabled_images(&integrations);
    speedwave_runtime::build::build_missing_images_locked(rt, &enabled, &manifest)
        .map_err(|e| speedwave_runtime::build::user_facing_engine_error(&e))?;

    let enabled_plugin_ids = integrations.enabled_plugin_service_ids();
    speedwave_runtime::plugin::ensure_plugin_images(rt, &enabled_plugin_ids)
        .map_err(|e| speedwave_runtime::build::user_facing_engine_error(&e))?;
    Ok(())
}

/// Removes worker images that `project` no longer enables. Per-project scope (ADR-057): switching
/// to a project that needs a pruned image triggers a lazy build. Warn-only — never blocks restart.
fn prune_unused_worker_images(rt: &speedwave_runtime::runtime::LockedRuntime, project: &str) {
    let user_config = match speedwave_runtime::config::load_user_config() {
        Ok(c) => c,
        Err(e) => {
            log::warn!("failed to load user config while pruning worker images: {e}");
            return;
        }
    };
    let dir = match user_config.find_project(project) {
        Some(p) => p.dir.clone(),
        None => {
            log::warn!("project '{project}' not in config — skipping worker image prune");
            return;
        }
    };
    let integrations = speedwave_runtime::config::resolve_integrations(
        std::path::Path::new(&dir),
        &user_config,
        project,
    );
    let keep = speedwave_runtime::build::enabled_images(&integrations);
    let manifest = match speedwave_runtime::bundle::load_current_bundle_manifest() {
        Ok(m) => m,
        Err(e) => {
            log::warn!("failed to load bundle manifest while pruning worker images: {e:#}");
            return;
        }
    };
    if let Err(e) =
        speedwave_runtime::build::prune_orphan_current_bundle_images_locked(rt, &manifest, &keep)
    {
        log::warn!("failed to prune unused worker images: {e}");
    }
}

/// Rolls a service back to `enabled: false`; called when on-demand build fails.
fn rollback_integration_to_disabled(project: &str, service: &str) {
    let result = config::with_config_lock(|| {
        let mut user_config = config::load_user_config()?;
        let entry = user_config
            .find_project_mut(project)
            .ok_or_else(|| anyhow::anyhow!("project '{project}' not found"))?;
        let integrations = entry.integrations.get_or_insert_with(Default::default);
        let cfg = config::IntegrationConfig {
            enabled: Some(false),
            ..Default::default()
        };
        if !integrations.set_service(service, cfg) {
            let is_installed_plugin = speedwave_runtime::plugin::list_installed_plugins()
                .unwrap_or_default()
                .iter()
                .any(|m| m.service_id.as_deref() == Some(service) || m.slug == service);
            if !is_installed_plugin {
                return Err(anyhow::anyhow!("unknown service: {service}"));
            }
            integrations.set_plugin_enabled(service, false);
        }
        config::save_user_config(&user_config)
    });
    if let Err(e) = result {
        log::warn!("rollback of '{service}' to disabled failed: {e}");
    }
}

#[tauri::command]
pub async fn restart_integration_containers(
    project: String,
    just_enabled: Option<String>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        crate::secret_store_cmd::ensure_ready_for_start()?;
        crate::containers_cmd::ensure_images_ready()?;
        check_project(&project)?;
        if let Ok(cfg) = speedwave_runtime::config::load_user_config() {
            if let Some(p) = cfg.find_project(&project) {
                speedwave_runtime::cloudstorage::check_project_readable_or_err(
                    std::path::Path::new(&p.dir),
                )?;
            }
        }
        log::info!(
            "restarting integration containers project={project} just_enabled={just_enabled:?}"
        );
        let rt = speedwave_runtime::runtime::detect_runtime();
        rt.ensure_ready().map_err(|e| e.to_string())?;

        if let Err(sanitized) = ensure_project_images_built(&rt, &project) {
            log::error!("image build failed while restarting integration containers: {sanitized}");
            if let Some(svc) = just_enabled.as_deref() {
                rollback_integration_to_disabled(&project, svc);
            }
            return Err(format!(
                "Image build failed: {sanitized}. Containers are still running with the previous configuration."
            ));
        }

        rt.transaction(&project, |rt| -> anyhow::Result<()> {
            speedwave_runtime::update::save_snapshot(&project).map_err(|e| {
                anyhow::anyhow!(
                    "Cannot safely restart: failed to write rollback snapshot ({e})"
                )
            })?;

            use crate::types::IntoAnyhow;
            crate::containers_cmd::render_and_save_compose(&project).into_anyhow()?;

            let up_result =
                speedwave_runtime::runtime::compose_validate_with_retry(rt, &project)
                    .and_then(|()| rt.compose_up(&project));

            if let Err(e) = up_result {
                log::error!("compose up failed while restarting integration containers: {e}, attempting rollback");
                if let Some(svc) = just_enabled.as_deref() {
                    rollback_integration_to_disabled(&project, svc);
                }
                if let Err(rb_err) = speedwave_runtime::update::rollback_containers(rt, &project) {
                    log::error!("rollback also failed after restart failure: {rb_err}");
                    anyhow::bail!(
                        "Restart failed: {e}. Rollback also failed: {rb_err}. Containers may be in an inconsistent state. Run speedwave to restart manually."
                    );
                }
                log::warn!("restart of '{project}' failed and its containers were rolled back to the previous configuration");
                anyhow::bail!("Restart failed: {e}. Rolled back to previous configuration.");
            }

            Ok(())
        })
        .map_err(|e| e.to_string())?;

        prune_unused_worker_images(&rt, &project);

        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test-only assertions"
)]
mod tests {
    use super::*;

    const SENTINEL: &str = "SENTINEL-997-integrations";

    fn data_dir_of(home: &std::path::Path) -> std::path::PathBuf {
        home.join(speedwave_runtime::consts::DATA_DIR)
    }

    fn plant_secret(
        data_dir: &std::path::Path,
        project: &str,
        service: &str,
        field: &str,
        value: &str,
    ) {
        std::fs::create_dir_all(data_dir).unwrap();
        let name = SecretName::integration(project, service, field).unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(&name, value)
            .unwrap();
    }

    fn plant_secret_without_install_key(
        data_dir: &std::path::Path,
        project: &str,
        service: &str,
        field: &str,
        value: &str,
    ) {
        std::fs::create_dir_all(data_dir).unwrap();
        let name = SecretName::integration(project, service, field).unwrap();
        let elsewhere = data_dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let source = speedwave_runtime::secret_store::FileKeySource::new(elsewhere.join("k"));
        SecretStore::open_with(data_dir, Box::new(source))
            .unwrap()
            .write(&name, value)
            .unwrap();
    }

    fn read_secret(
        data_dir: &std::path::Path,
        project: &str,
        service: &str,
        field: &str,
    ) -> Option<String> {
        let name = SecretName::integration(project, service, field).unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .read(&name)
            .unwrap()
            .map(|value| value.as_str().to_string())
    }

    fn secret_file_exists(
        data_dir: &std::path::Path,
        project: &str,
        service: &str,
        field: &str,
    ) -> bool {
        let name = SecretName::integration(project, service, field).unwrap();
        secret_exists_in(data_dir, &name)
    }

    fn no_plaintext_secret(data_dir: &std::path::Path, value: &str) {
        let leaks = crate::types::test_support::files_containing(data_dir, value);
        assert!(leaks.is_empty(), "a secret is stored as plaintext");
    }

    /// Drift guard: the camelCase keys derived from `OAuthStateProviderData` descriptors must
    /// equal the runtime `IDENTITY_KEYS` nested under `providerData`.
    #[test]
    fn provider_data_descriptor_keys_match_runtime_identity_keys() {
        let mut got: Vec<&str> = speedwave_runtime::consts::TOGGLEABLE_MCP_SERVICES
            .iter()
            .flat_map(|svc| svc.auth_fields.iter())
            .filter(|f| {
                f.storage == speedwave_runtime::consts::FieldStorage::OAuthStateProviderData
            })
            .map(|f| snake_to_oauth_json_key(f.key))
            .collect();
        got.sort_unstable();
        got.dedup();

        let mut expected: Vec<&str> = speedwave_runtime::oauth_persist::IDENTITY_KEYS.to_vec();
        expected.sort_unstable();

        assert_eq!(
            got, expected,
            "Desktop providerData descriptor keys drifted from runtime IDENTITY_KEYS"
        );
    }

    #[test]
    fn set_service_known_key_returns_true() {
        let mut cfg = config::IntegrationsConfig::default();
        let ic = config::IntegrationConfig {
            enabled: Some(true),
            ..Default::default()
        };
        assert!(cfg.set_service("slack", ic));
        assert_eq!(cfg.slack.unwrap().enabled, Some(true));
    }

    #[test]
    fn set_service_all_known_keys() {
        for key in &[
            "slack",
            "sharepoint",
            "redmine",
            "gitlab",
            "github",
            "atlassian",
            "office",
            "playwright",
        ] {
            let mut cfg = config::IntegrationsConfig::default();
            let ic = config::IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            };
            assert!(
                cfg.set_service(key, ic),
                "set_service should accept '{}'",
                key
            );
        }
    }

    #[test]
    fn set_service_unknown_key_returns_false() {
        let mut cfg = config::IntegrationsConfig::default();
        let ic = config::IntegrationConfig {
            enabled: Some(true),
            ..Default::default()
        };
        assert!(!cfg.set_service("unknown", ic));
        assert!(!cfg.set_service(
            "os",
            config::IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
    }

    fn well_formed_state(granted: &[&str]) -> String {
        serde_json::json!({
            "provider": "microsoft",
            "providerData": { "clientId": "cid", "tenantId": "tid" },
            "grantedScopes": granted,
        })
        .to_string()
    }

    #[test]
    fn detect_scope_mismatch_returns_mismatch_when_granted_is_empty() {
        let raw = well_formed_state(&[]);
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::ScopeMismatch
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_mismatch_when_granted_is_strict_subset() {
        let raw = well_formed_state(&["user.read"]);
        let required = vec!["sites.manage.all".to_string(), "user.read".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::ScopeMismatch
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_ok_when_granted_covers_required() {
        let raw = well_formed_state(&[
            "sites.manage.all",
            "user.read",
            "files.readwrite.all",
            "offline_access",
        ]);
        let required = vec!["sites.manage.all".to_string(), "user.read".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::Ok
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_ok_when_granted_matches_with_different_case() {
        let raw = well_formed_state(&["Sites.Manage.All", "User.Read"]);
        let required = vec!["sites.manage.all".to_string(), "user.read".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::Ok
        );
    }

    const GRAPH_RESOURCE_SCOPES: &[&str] = &[
        "https://graph.microsoft.com/sites.manage.all",
        "https://graph.microsoft.com/files.readwrite.all",
        "https://graph.microsoft.com/user.read",
    ];

    #[test]
    fn detect_scope_mismatch_ok_when_all_resource_scopes_granted_but_offline_access_absent() {
        let raw = well_formed_state(GRAPH_RESOURCE_SCOPES);
        let required = sharepoint_required_scopes();
        assert!(required.iter().any(|r| r == OFFLINE_ACCESS_SCOPE));
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::Ok
        );
    }

    #[test]
    fn detect_scope_mismatch_still_trips_when_a_real_resource_scope_is_missing() {
        let raw = well_formed_state(&[
            "https://graph.microsoft.com/files.readwrite.all",
            "https://graph.microsoft.com/user.read",
        ]);
        let required = sharepoint_required_scopes();
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::ScopeMismatch
        );
    }

    #[test]
    fn detect_scope_mismatch_ok_when_offline_access_also_present() {
        let mut granted: Vec<&str> = GRAPH_RESOURCE_SCOPES.to_vec();
        granted.push("offline_access");
        let raw = well_formed_state(&granted);
        let required = sharepoint_required_scopes();
        assert_eq!(
            detect_scope_mismatch_or_stale(&raw, &required),
            ReauthorizeReason::Ok
        );
    }

    #[test]
    fn detect_scope_mismatch_stale_guard_unaffected_by_offline_access_filter() {
        let raw = r#"{"provider":"microsoft","providerData":{"clientId":"c"}}"#;
        let required = sharepoint_required_scopes();
        assert_eq!(
            detect_scope_mismatch_or_stale(raw, &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_stale_on_malformed_json() {
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale("not-json", &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_stale_on_non_object_root() {
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale("[1,2,3]", &required),
            ReauthorizeReason::Stale
        );
        assert_eq!(
            detect_scope_mismatch_or_stale("null", &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_stale_when_provider_data_missing() {
        let raw = r#"{"provider":"microsoft","grantedScopes":["sites.manage.all","user.read","files.readwrite.all","offline_access"]}"#;
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(raw, &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_stale_on_empty_object() {
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale("{}", &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_stale_when_provider_data_is_not_object() {
        let raw = r#"{"provider":"microsoft","providerData":"oops","grantedScopes":["sites.manage.all"]}"#;
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(raw, &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_scope_mismatch_returns_stale_when_grantedscopes_missing() {
        let raw = r#"{"provider":"microsoft","providerData":{"clientId":"cid","tenantId":"tid"}}"#;
        let required = vec!["sites.manage.all".to_string()];
        assert_eq!(
            detect_scope_mismatch_or_stale(raw, &required),
            ReauthorizeReason::Stale
        );
    }

    #[test]
    fn detect_oauth_action_required_only_acts_on_oauth_refresh_services() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(detect_oauth_action_required_in(tmp.path(), "any-project", "redmine").is_none());
        assert!(detect_oauth_action_required_in(tmp.path(), "any-project", "gitlab").is_none());
        assert!(detect_oauth_action_required_in(tmp.path(), "any-project", "github").is_none());
    }

    /// Writes a slack oauth.json for detect tests; scopes/lastRefreshAt knobs.
    fn write_slack_state_for_detect(
        data_dir: &std::path::Path,
        granted: &[&str],
        last_refresh_at: &str,
    ) {
        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "slack");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "slack",
                "providerData": { "clientId": "1.2" },
                "grantedScopes": granted,
                "lastRefreshAt": last_refresh_at,
            })
            .to_string(),
        )
        .unwrap();
    }

    /// Every currently-required slack scope, as Slack echoes them (SSOT-derived).
    fn all_slack_scopes() -> Vec<&'static str> {
        speedwave_runtime::consts::SLACK_OAUTH_BASE_SCOPES.to_vec()
    }

    /// The pre-DM grant (8 scopes, shipped before im/mpim support). Deliberately
    /// hardcoded — NOT SSOT-derived — so the upgrade-path test below can fail.
    const LEGACY_PRE_DM_SLACK_SCOPES: &[&str] = &[
        "chat:write",
        "channels:read",
        "groups:read",
        "channels:history",
        "groups:history",
        "users:read",
        "users:read.email",
        "files:read",
    ];

    #[test]
    fn detect_oauth_action_required_slack_none_when_file_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(detect_oauth_action_required_in(tmp.path(), "p", "slack").is_none());
    }

    #[test]
    fn detect_oauth_action_required_slack_none_when_scopes_cover_and_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        write_slack_state_for_detect(tmp.path(), &all_slack_scopes(), &now);
        assert!(detect_oauth_action_required_in(tmp.path(), "p", "slack").is_none());
    }

    #[test]
    fn detect_oauth_action_required_slack_none_for_grant_without_any_feature_scope() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let granted = all_slack_scopes();
        assert!(!granted.contains(&"files:write"));
        write_slack_state_for_detect(tmp.path(), &granted, &now);
        assert!(detect_oauth_action_required_in(tmp.path(), "p", "slack").is_none());
    }

    #[test]
    fn detect_oauth_action_required_slack_none_when_a_feature_is_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let mut granted = all_slack_scopes();
        granted.push("files:write");
        write_slack_state_for_detect(tmp.path(), &granted, &now);
        assert!(detect_oauth_action_required_in(tmp.path(), "p", "slack").is_none());
    }

    #[test]
    fn detect_oauth_action_required_slack_some_when_a_base_scope_is_missing_despite_a_feature() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let mut granted = all_slack_scopes();
        granted.retain(|s| *s != "im:write");
        granted.push("files:write");
        write_slack_state_for_detect(tmp.path(), &granted, &now);
        assert_eq!(
            detect_oauth_action_required_in(tmp.path(), "p", "slack"),
            Some("scope_mismatch".to_string())
        );
    }

    #[test]
    fn detect_oauth_action_required_slack_some_on_scope_subset() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        write_slack_state_for_detect(tmp.path(), &["chat:write"], &now);
        assert_eq!(
            detect_oauth_action_required_in(tmp.path(), "p", "slack"),
            Some("scope_mismatch".to_string())
        );
    }

    #[test]
    fn detect_oauth_action_required_slack_some_when_grant_predates_dm_scopes() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        write_slack_state_for_detect(tmp.path(), LEGACY_PRE_DM_SLACK_SCOPES, &now);
        assert_eq!(
            detect_oauth_action_required_in(tmp.path(), "p", "slack"),
            Some("scope_mismatch".to_string())
        );
    }

    #[test]
    fn detect_oauth_action_required_slack_some_on_stale_shape() {
        let tmp = tempfile::tempdir().unwrap();
        let path = speedwave_runtime::plugin::oauth_state_file_in(tmp.path(), "p", "slack");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"provider":"slack"}"#).unwrap();
        assert_eq!(
            detect_oauth_action_required_in(tmp.path(), "p", "slack"),
            Some("scope_mismatch".to_string())
        );
    }

    #[test]
    fn detect_oauth_action_required_slack_some_when_refresh_token_aged_out() {
        let tmp = tempfile::tempdir().unwrap();
        let old = (chrono::Utc::now() - chrono::Duration::days(31)).to_rfc3339();
        write_slack_state_for_detect(tmp.path(), &all_slack_scopes(), &old);
        assert_eq!(
            detect_oauth_action_required_in(tmp.path(), "p", "slack"),
            Some("scope_mismatch".to_string())
        );
    }

    #[test]
    fn slack_refresh_token_expired_handles_malformed_inputs() {
        let now = chrono::Utc::now();
        assert!(!slack_refresh_token_expired("not json", now));
        assert!(!slack_refresh_token_expired(r#"{"provider":"slack"}"#, now));
        assert!(!slack_refresh_token_expired(
            r#"{"lastRefreshAt":"not-a-date"}"#,
            now
        ));
    }

    #[test]
    fn oauth_identity_built_from_provider_data() {
        let tmp = tempfile::tempdir().unwrap();
        let path = speedwave_runtime::plugin::oauth_state_file_in(tmp.path(), "p", "slack");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "slack",
                "providerData": {"clientId": "1.2", "teamName": "Speednet", "authedUserId": "U1"},
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            oauth_identity_for_in(tmp.path(), "p", "slack").as_deref(),
            Some("Speednet · U1")
        );
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "slack",
                "providerData": {
                    "clientId": "1.2",
                    "teamName": "Speednet",
                    "authedUserId": "U1",
                    "authedUserName": "Jan Kowalski"
                },
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            oauth_identity_for_in(tmp.path(), "p", "slack").as_deref(),
            Some("Speednet · Jan Kowalski")
        );
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "slack",
                "providerData": {"clientId": "1.2", "teamName": "Speednet"},
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            oauth_identity_for_in(tmp.path(), "p", "slack").as_deref(),
            Some("Speednet")
        );
    }

    #[test]
    fn oauth_identity_none_for_other_services_and_missing_state() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(oauth_identity_for_in(tmp.path(), "p", "sharepoint").is_none());
        assert!(oauth_identity_for_in(tmp.path(), "p", "slack").is_none());
    }

    #[test]
    fn detect_oauth_action_required_none_when_file_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(detect_oauth_action_required_in(tmp.path(), "p", "sharepoint").is_none());
    }

    #[test]
    fn detect_oauth_action_required_some_when_present_but_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let path = speedwave_runtime::plugin::oauth_state_file_in(tmp.path(), "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"provider":"microsoft","clientId":"cid","tenantId":"tid"}"#,
        )
        .unwrap();

        assert_eq!(
            detect_oauth_action_required_in(tmp.path(), "p", "sharepoint"),
            Some("scope_mismatch".to_string())
        );
    }

    #[test]
    fn detect_oauth_action_required_none_when_well_formed_and_scopes_cover() {
        let tmp = tempfile::tempdir().unwrap();
        let path = speedwave_runtime::plugin::oauth_state_file_in(tmp.path(), "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let granted: Vec<String> = sharepoint_required_scopes();
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "microsoft",
                "providerData": { "clientId": "cid", "tenantId": "tid" },
                "grantedScopes": granted,
            })
            .to_string(),
        )
        .unwrap();

        assert!(detect_oauth_action_required_in(tmp.path(), "p", "sharepoint").is_none());
    }

    #[test]
    fn sharepoint_required_scopes_matches_ssot_lowercased() {
        let scopes = sharepoint_required_scopes();
        let expected: Vec<String> = speedwave_runtime::consts::SHAREPOINT_OAUTH_SCOPES
            .split_whitespace()
            .map(|s| s.to_lowercase())
            .collect();
        assert_eq!(scopes, expected);
        assert!(scopes.iter().any(|s| s.contains("sites.manage.all")));
    }

    #[test]
    fn set_service_overwrite() {
        let mut cfg = config::IntegrationsConfig::default();
        cfg.set_service(
            "slack",
            config::IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            },
        );
        cfg.set_service(
            "slack",
            config::IntegrationConfig {
                enabled: Some(false),
                ..Default::default()
            },
        );
        assert_eq!(cfg.slack.unwrap().enabled, Some(false));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn set_os_integration_enabled_rejects_on_windows() {
        let result = set_os_integration_enabled("test".into(), "reminders".into(), true);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("only available on macOS"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn validate_os_integrations_returns_empty_on_windows() {
        let result = validate_os_integrations_on_startup("test".into());
        assert!(result.is_ok(), "expected Ok on non-macOS, got {result:?}");
        assert_eq!(
            result.unwrap(),
            Vec::<OsIntegrationValidation>::new(),
            "non-macOS host must return empty validation list, not auto-disable anything"
        );
    }

    #[test]
    fn os_integration_validation_serializes_to_camel_case_for_frontend() {
        let v = OsIntegrationValidation {
            service: "calendar".to_string(),
            previous_enabled: true,
            new_enabled: false,
            reason: "tccutil reset Calendar pl.speedwave.desktop".to_string(),
        };
        let json = serde_json::to_string(&v).unwrap();
        assert!(json.contains(r#""service":"calendar""#));
        assert!(json.contains(r#""previous_enabled":true"#));
        assert!(json.contains(r#""new_enabled":false"#));
        assert!(json.contains(r#""reason":"tccutil reset Calendar pl.speedwave.desktop""#));
    }

    #[test]
    fn os_integrations_config_get_service_covers_every_toggleable_service() {
        use speedwave_runtime::config::{IntegrationConfig, OsIntegrationsConfig};
        let mut cfg = OsIntegrationsConfig::default();
        for svc in speedwave_runtime::consts::TOGGLEABLE_OS_SERVICES {
            assert!(
                cfg.set_service(
                    svc.config_key,
                    IntegrationConfig {
                        enabled: Some(true),
                        ..Default::default()
                    }
                ),
                "set_service must accept '{}'",
                svc.config_key
            );
            let got = cfg.get_service(svc.config_key);
            assert!(
                got.is_some(),
                "get_service must round-trip '{}'",
                svc.config_key
            );
            assert_eq!(got.and_then(|c| c.enabled), Some(true));
        }
    }

    #[test]
    fn os_integrations_config_get_service_rejects_unknown() {
        use speedwave_runtime::config::OsIntegrationsConfig;
        let cfg = OsIntegrationsConfig::default();
        assert!(cfg.get_service("contacts").is_none());
        assert!(cfg.get_service("").is_none());
    }

    #[test]
    fn validate_credential_field_accepts_normal_key() {
        assert!(validate_credential_field("api_key", "some-value").is_ok());
    }

    #[test]
    fn validate_credential_field_rejects_slash() {
        assert!(validate_credential_field("../escape", "value").is_err());
    }

    #[test]
    fn validate_credential_field_rejects_backslash() {
        assert!(validate_credential_field("key\\bad", "value").is_err());
    }

    #[test]
    fn validate_credential_field_rejects_dotdot() {
        assert!(validate_credential_field("foo..bar", "value").is_err());
    }

    #[test]
    fn validate_credential_field_rejects_null_byte_in_key() {
        assert!(validate_credential_field("api\x00key", "value").is_err());
    }

    #[test]
    fn validate_credential_field_rejects_null_byte_in_value() {
        assert!(validate_credential_field("key", "val\x00ue").is_err());
    }

    #[test]
    fn validate_credential_field_rejects_oversized_value() {
        let big_value = "x".repeat(4097);
        assert!(validate_credential_field("key", &big_value).is_err());
    }

    #[test]
    fn validate_credential_field_accepts_max_size_value() {
        let max_value = "x".repeat(4096);
        assert!(validate_credential_field("key", &max_value).is_ok());
    }

    #[test]
    fn read_service_config_returns_empty_for_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let result = read_service_config(tmp.path());
        assert_eq!(result, serde_json::json!({}));
    }

    #[test]
    fn read_service_config_parses_valid_json() {
        let tmp = tempfile::tempdir().unwrap();
        let config_path = tmp.path().join("config.json");
        std::fs::write(
            &config_path,
            r#"{"host_url":"https://redmine.example.com","project_id":"my-proj"}"#,
        )
        .unwrap();
        let result = read_service_config(tmp.path());
        assert_eq!(
            result.get("host_url").unwrap().as_str().unwrap(),
            "https://redmine.example.com"
        );
    }

    #[test]
    fn read_service_config_returns_empty_for_invalid_json() {
        let tmp = tempfile::tempdir().unwrap();
        let config_path = tmp.path().join("config.json");
        std::fs::write(&config_path, "not json").unwrap();
        let result = read_service_config(tmp.path());
        assert_eq!(result, serde_json::json!({}));
    }

    #[test]
    fn save_redmine_credentials_writes_config_fields_to_json_and_the_key_to_the_store() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "redmine");
        let mut creds = std::collections::HashMap::new();
        creds.insert("host_url".to_string(), "https://r.test".to_string());
        creds.insert("project_id".to_string(), "proj1".to_string());
        creds.insert("api_key".to_string(), SENTINEL.to_string());

        let allowed = &["api_key", "host_url", "project_id", "config.json"];
        save_redmine_credentials(data_dir, "proj", &creds, allowed).unwrap();

        assert_eq!(
            read_secret(data_dir, "proj", "redmine", "api_key").as_deref(),
            Some(SENTINEL)
        );
        assert!(!svc_dir.join("api_key").exists());
        no_plaintext_secret(data_dir, SENTINEL);

        let config_content = std::fs::read_to_string(svc_dir.join("config.json")).unwrap();
        let config_json: serde_json::Value = serde_json::from_str(&config_content).unwrap();
        assert_eq!(config_json["host_url"], "https://r.test");
        assert_eq!(config_json["project_id"], "proj1");

        assert!(!svc_dir.join("host_url").exists());
    }

    #[test]
    fn save_redmine_credentials_rejects_disallowed_field() {
        let tmp = tempfile::tempdir().unwrap();
        let mut creds = std::collections::HashMap::new();
        creds.insert("evil_field".to_string(), "value".to_string());

        let allowed = &["api_key", "host_url"];
        let result = save_redmine_credentials(tmp.path(), "proj", &creds, allowed);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("not allowed"));
    }

    #[test]
    fn save_redmine_credentials_rejects_ssrf_host_url() {
        let allowed = &["api_key", "host_url", "project_id", "config.json"];
        for bad in [
            "http://127.0.0.1/",
            "http://169.254.169.254/latest/meta-data/",
            "file:///etc/passwd",
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let mut creds = std::collections::HashMap::new();
            creds.insert("host_url".to_string(), bad.to_string());
            let result = save_redmine_credentials(tmp.path(), "proj", &creds, allowed);
            assert!(result.is_err(), "must reject host_url {bad}");
            assert!(
                !plugin::token_dir_in(tmp.path(), "proj", "redmine")
                    .join("config.json")
                    .exists(),
                "no config.json must be written for a rejected host_url {bad}"
            );
        }
    }

    #[test]
    fn save_redmine_credentials_skips_config_json_when_only_secret_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "redmine");
        let mut creds = std::collections::HashMap::new();
        creds.insert("api_key".to_string(), SENTINEL.to_string());

        let allowed = &["api_key", "host_url", "project_id", "config.json"];
        save_redmine_credentials(data_dir, "proj", &creds, allowed).unwrap();

        assert!(secret_file_exists(data_dir, "proj", "redmine", "api_key"));
        assert!(!svc_dir.join("api_key").exists());
        assert!(
            !svc_dir.join("config.json").exists(),
            "config.json should not be written when only secret fields are saved"
        );
    }

    #[test]
    fn save_redmine_credentials_writes_nothing_when_one_field_is_invalid() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let mut creds = std::collections::HashMap::new();
        creds.insert("api_key".to_string(), SENTINEL.to_string());
        creds.insert("host_url".to_string(), "http://127.0.0.1/".to_string());

        let allowed = &["api_key", "host_url", "project_id", "config.json"];
        assert!(save_redmine_credentials(data_dir, "proj", &creds, allowed).is_err());

        assert!(!secret_file_exists(data_dir, "proj", "redmine", "api_key"));
        assert!(!data_dir.join("tokens").exists());
    }

    #[test]
    fn saving_credentials_leaves_no_secret_in_a_plaintext_file() {
        let cases: [(&str, &[(&str, &str)]); 5] = [
            (
                "gitlab",
                &[
                    ("token", SENTINEL),
                    ("host_url", "https://gitlab.example.com"),
                ],
            ),
            ("github", &[("token", SENTINEL)]),
            (
                "atlassian",
                &[
                    ("api_token", SENTINEL),
                    ("email", "dev@example.test"),
                    ("site_url", "https://x.atlassian.net"),
                ],
            ),
            ("context7", &[("api_key", SENTINEL)]),
            (
                "sharepoint",
                &[
                    ("client_id", "cid"),
                    ("tenant_id", "tid"),
                    ("site_id", "site"),
                ],
            ),
        ];
        for (service, fields) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let data_dir = tmp.path();
            let creds: std::collections::HashMap<String, String> = fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();

            save_with_field_storage(data_dir, "proj", service, &creds).unwrap();

            no_plaintext_secret(data_dir, SENTINEL);
            let svc_dir = plugin::token_dir_in(data_dir, "proj", service);
            for (key, value) in fields {
                if is_builtin_secret_field(service, key) {
                    assert_eq!(
                        read_secret(data_dir, "proj", service, key).as_deref(),
                        Some(*value),
                        "{service}.{key} must be in the store"
                    );
                    assert!(!svc_dir.join(key).exists());
                } else if *key == "client_id" || *key == "tenant_id" {
                    let state = std::fs::read_to_string(plugin::oauth_state_file_in(
                        data_dir, "proj", service,
                    ))
                    .unwrap();
                    assert!(state.contains(value));
                } else {
                    assert_eq!(std::fs::read_to_string(svc_dir.join(key)).unwrap(), *value);
                }
            }
        }
    }

    #[test]
    fn saving_a_refresh_token_goes_to_the_store_and_never_to_the_state_json() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let creds: std::collections::HashMap<String, String> = [
            ("client_id".to_string(), "cid".to_string()),
            ("refresh_token".to_string(), SENTINEL.to_string()),
        ]
        .into_iter()
        .collect();

        save_with_field_storage(data_dir, "proj", "sharepoint", &creds).unwrap();

        let name = SecretName::oauth_refresh_token("proj", "sharepoint").unwrap();
        assert!(secret_exists_in(data_dir, &name));
        let state: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(plugin::oauth_state_file_in(data_dir, "proj", "sharepoint"))
                .unwrap(),
        )
        .unwrap();
        assert!(state.get("refreshToken").is_none());
        assert_eq!(state["providerData"]["clientId"], "cid");
        no_plaintext_secret(data_dir, SENTINEL);
    }

    #[test]
    fn saving_an_empty_secret_removes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        plant_secret(data_dir, "proj", "github", "token", SENTINEL);
        let creds: std::collections::HashMap<String, String> =
            [("token".to_string(), String::new())].into_iter().collect();

        save_with_field_storage(data_dir, "proj", "github", &creds).unwrap();

        assert!(!secret_file_exists(data_dir, "proj", "github", "token"));
        assert!(!is_service_configured_in(data_dir, "proj", "github"));
    }

    #[test]
    fn saving_rejects_a_field_the_service_does_not_allow_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let creds: std::collections::HashMap<String, String> = [
            ("token".to_string(), SENTINEL.to_string()),
            ("evil".to_string(), "x".to_string()),
        ]
        .into_iter()
        .collect();

        let err = save_with_field_storage(data_dir, "proj", "github", &creds).unwrap_err();

        assert!(err.contains("not allowed"));
        assert!(!secret_file_exists(data_dir, "proj", "github", "token"));
    }

    #[test]
    fn merge_oauth_state_json_refuses_a_secret_field() {
        let tmp = tempfile::tempdir().unwrap();
        let fields: std::collections::HashMap<_, _> = [merge_field("refresh_token", SENTINEL)]
            .into_iter()
            .collect();

        let err = merge_oauth_state_json_in(tmp.path(), "p", "sharepoint", &fields).unwrap_err();

        assert!(err.contains("refresh_token"));
        assert!(!err.contains(SENTINEL));
        assert!(!plugin::oauth_state_file_in(tmp.path(), "p", "sharepoint").exists());
    }

    fn restage_runtime(
        available: bool,
        exit: i32,
        data_dir: &std::path::Path,
    ) -> (
        speedwave_runtime::runtime::LockedRuntime,
        speedwave_runtime::runtime::mock_runtime::MockHandles,
    ) {
        let config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "acme".to_string(),
                dir: data_dir.join("project").to_string_lossy().into_owned(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            ..Default::default()
        };
        config::save_user_config_to(&config, &data_dir.join("config.json")).unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(
                &SecretName::anthropic_api_key("acme").unwrap(),
                "sk-ant-test",
            )
            .unwrap();
        speedwave_runtime::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_is_available(available)
            .with_vm_exec_as_root_exit(exit, "")
            .with_data_dir(data_dir)
            .build()
    }

    fn data_dir_with_llm(llm: Option<serde_json::Value>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut project = serde_json::json!({ "name": "acme", "dir": "/tmp/acme" });
        if let Some(llm) = llm {
            project["claude"] = serde_json::json!({ "llm": llm });
        }
        let config = serde_json::json!({ "projects": [project], "active_project": "acme" });
        std::fs::write(dir.path().join("config.json"), config.to_string()).unwrap();
        dir
    }

    #[test]
    fn a_project_without_an_llm_section_has_no_provider() {
        let dir = data_dir_with_llm(None);

        assert_eq!(project_has_no_llm_provider_in(dir.path(), "acme"), Ok(true));
    }

    #[test]
    fn a_project_with_an_active_provider_has_one() {
        let dir = data_dir_with_llm(Some(serde_json::json!({
            "schema_version": 3,
            "providers": [{ "id": "anthropic", "kind": "anthropic_oauth" }],
            "active": { "provider_id": "anthropic" }
        })));

        assert_eq!(
            project_has_no_llm_provider_in(dir.path(), "acme"),
            Ok(false)
        );
    }

    #[test]
    fn a_config_before_the_provider_list_with_a_local_provider_has_one() {
        let dir = data_dir_with_llm(Some(serde_json::json!({
            "provider": "local",
            "base_url": "http://localhost:8080"
        })));

        assert_eq!(
            project_has_no_llm_provider_in(dir.path(), "acme"),
            Ok(false)
        );
    }

    #[test]
    fn deleting_a_key_without_a_provider_asks_for_a_restart_instead_of_restaging() {
        let dir = data_dir_with_llm(None);
        let restaged = std::cell::Cell::new(false);

        let result = restage_after_key_deletion_in(dir.path(), "acme", |_| {
            restaged.set(true);
            Ok(())
        });

        assert!(result.unwrap_err().contains("Restart the project"));
        assert!(!restaged.get());
    }

    #[test]
    fn deleting_a_key_with_a_provider_restages_the_project() {
        let dir = data_dir_with_llm(Some(serde_json::json!({
            "schema_version": 3,
            "providers": [{ "id": "anthropic", "kind": "anthropic_oauth" }],
            "active": { "provider_id": "anthropic" }
        })));
        let restaged = std::cell::RefCell::new(Vec::new());

        let result = restage_after_key_deletion_in(dir.path(), "acme", |p| {
            restaged.borrow_mut().push(p.to_string());
            Ok(())
        });

        assert_eq!(result, Ok(()));
        assert_eq!(*restaged.borrow(), vec!["acme".to_string()]);
    }

    #[test]
    fn a_project_missing_from_the_config_is_an_error() {
        let dir = data_dir_with_llm(None);

        assert!(project_has_no_llm_provider_in(dir.path(), "other").is_err());
    }

    #[test]
    fn an_unreadable_config_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), "{ not json").unwrap();

        assert!(project_has_no_llm_provider_in(dir.path(), "acme").is_err());
    }

    #[test]
    fn restaging_skips_an_engine_that_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let (rt, handles) = restage_runtime(false, 0, dir.path());

        restage_secrets(&rt, "acme").unwrap();

        assert!(handles.vm_exec_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn restaging_a_running_engine_syncs_the_project_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let (rt, handles) = restage_runtime(true, 0, dir.path());

        restage_secrets(&rt, "acme").unwrap();

        let calls = handles.vm_exec_calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            2,
            "one read of the staged caller token, one sync"
        );
        assert!(calls[1].stdin.starts_with(b"sync acme\n"));
    }

    #[test]
    fn a_failed_restage_is_reported_after_one_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let (rt, handles) = restage_runtime(true, 1, dir.path());

        let err = restage_secrets(&rt, "acme").unwrap_err();

        assert!(err.contains("could not be updated"), "{err}");
        assert_eq!(handles.vm_exec_calls.lock().unwrap().len(), 1);
    }

    // -- restart_integration_containers structural tests --

    #[test]
    fn restart_rebuilds_images_before_compose_up() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn restart_integration_containers(")
            .expect("restart_integration_containers function must exist");
        let fn_body = &source[fn_start..];

        let build_pos = fn_body.find("ensure_project_images_built").expect(
            "ensure_project_images_built call must exist in restart_integration_containers",
        );
        let render_pos = fn_body
            .find("render_and_save_compose")
            .expect("render_and_save_compose call must exist");
        assert!(
            build_pos < render_pos,
            "ensure_project_images_built (offset {build_pos}) must appear before render (offset {render_pos}) — builds stay outside the compose lock (ADR-066)"
        );
    }

    #[test]
    fn restart_rolls_back_just_enabled_on_up_failure_too() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn restart_integration_containers(")
            .expect("restart_integration_containers must exist");
        let body = &source[fn_start..];
        let up_err = body
            .find("up failed while restarting integration containers: {e}, attempting rollback")
            .expect("up-failure arm must exist");
        let window = &body[up_err..up_err + 600];
        assert!(
            window.contains("rollback_integration_to_disabled"),
            "up-failure arm must roll the just-enabled toggle back"
        );
    }

    #[test]
    fn restart_logs_a_rolled_back_failure_before_returning_it() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn restart_integration_containers(")
            .expect("restart_integration_containers must exist");
        let fn_len = source[fn_start..]
            .find("#[cfg(test)]")
            .expect("the test module must follow restart_integration_containers");
        let body = &source[fn_start..fn_start + fn_len];
        let after_rollback_failure = &body[body
            .find("Rollback also failed")
            .expect("rollback-failure arm must exist")..];
        let arm = &after_rollback_failure[..after_rollback_failure
            .find("Rolled back to previous configuration.")
            .expect("rolled-back arm must follow the rollback-failure arm")];
        assert!(
            arm.contains("log::warn!(")
                && arm.contains("rolled back to the previous configuration"),
            "a restart that rolled back must be logged before its error returns"
        );
    }

    #[test]
    fn rollback_helper_handles_plugin_keys() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn rollback_integration_to_disabled(")
            .expect("rollback helper must exist");
        let body = &source[fn_start..fn_start + 1600];
        assert!(
            body.contains("set_plugin_enabled"),
            "plugin enable failure must be rollback-able (set_service has no plugin arm)"
        );
    }

    #[test]
    fn restart_rolls_back_just_enabled_on_build_failure() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn restart_integration_containers(")
            .expect("restart_integration_containers function must exist");
        let fn_body = &source[fn_start..];
        let build_pos = fn_body
            .find("ensure_project_images_built")
            .expect("ensure_project_images_built must exist");
        let err_block = &fn_body[build_pos..build_pos.saturating_add(800)];
        assert!(
            err_block.contains("rollback_integration_to_disabled"),
            "build failure must call rollback_integration_to_disabled, context: {err_block}"
        );
    }

    #[test]
    fn restart_uses_idempotent_up_without_down() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn restart_integration_containers(")
            .expect("restart_integration_containers function must exist");
        let fn_end = source[fn_start..]
            .find("\n#[cfg(test)]")
            .map(|e| fn_start + e)
            .expect("test module boundary must exist after restart_integration_containers");
        let fn_body = &source[fn_start..fn_end];

        assert!(
            !fn_body.contains("compose_up_recreate"),
            "toggle must use idempotent compose_up (ADR-072 convergence), not force-recreate"
        );
        assert!(
            !fn_body.contains("compose_down"),
            "toggle must not down the project — config-hash convergence touches only changed containers"
        );
        assert!(
            fn_body.contains("rt.compose_up(&project)"),
            "toggle must call idempotent compose_up"
        );
    }

    #[test]
    fn restart_integration_containers_waits_for_image_readiness() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn restart_integration_containers(")
            .expect("restart_integration_containers function must exist");
        let fn_body = &source[fn_start..];

        let ensure_pos = fn_body
            .find("ensure_images_ready")
            .expect("restart_integration_containers must call ensure_images_ready");
        let up_pos = fn_body
            .find("rt.compose_up(&project)")
            .expect("compose_up must exist in restart_integration_containers");
        assert!(
            ensure_pos < up_pos,
            "ensure_images_ready must come BEFORE compose_up"
        );
    }

    /// Helper: creates the token directory for a service under a fake home.
    fn make_svc_token_dir(
        home: &std::path::Path,
        project: &str,
        service: &str,
    ) -> std::path::PathBuf {
        let dir = home
            .join(speedwave_runtime::consts::DATA_DIR)
            .join("tokens")
            .join(project)
            .join(service);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn is_service_configured_returns_false_when_only_secrets_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        plant_secret(&data_dir, "proj", "sharepoint", "access_token", "tok");
        plant_secret(&data_dir, "proj", "sharepoint", "refresh_token", "ref");

        assert!(
            !is_service_configured_with_home(tmp.path(), "proj", "sharepoint"),
            "should be false when non-secret fields (client_id etc.) are missing"
        );
    }

    #[test]
    fn is_service_configured_returns_true_when_all_fields_present() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        let svc_dir = make_svc_token_dir(tmp.path(), "proj", "sharepoint");
        plant_secret(&data_dir, "proj", "sharepoint", "access_token", "tok");
        plant_secret(&data_dir, "proj", "sharepoint", "refresh_token", "ref");
        std::fs::write(svc_dir.join("site_id"), "my-site").unwrap();

        let oauth_dir = tmp.path().join(".speedwave").join("oauth").join("proj");
        std::fs::create_dir_all(&oauth_dir).unwrap();
        std::fs::write(
            oauth_dir.join("sharepoint.json"),
            serde_json::json!({
                "provider": "microsoft",
                "providerData": {
                    "clientId": "550e8400-e29b-41d4-a716-446655440000",
                    "tenantId": "common",
                },
            })
            .to_string(),
        )
        .unwrap();

        assert!(
            is_service_configured_with_home(tmp.path(), "proj", "sharepoint"),
            "should be true when all auth_fields are present"
        );
    }

    #[test]
    fn is_service_configured_does_not_need_the_install_key() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        plant_secret_without_install_key(&data_dir, "proj", "github", "token", SENTINEL);

        assert!(SecretStore::open(&data_dir).is_err());
        assert!(is_service_configured_in(&data_dir, "proj", "github"));
        assert!(has_any_credential_file(
            &data_dir,
            "proj",
            "github",
            &["token"]
        ));
    }

    #[test]
    fn has_any_credential_file_checks_secrets_in_the_store_and_the_rest_in_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        assert!(!has_any_credential_file(
            data_dir,
            "proj",
            "gitlab",
            &["token", "host_url"]
        ));

        let svc_dir = plugin::token_dir_in(data_dir, "proj", "gitlab");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("token"), "legacy plaintext").unwrap();
        assert!(
            !has_any_credential_file(data_dir, "proj", "gitlab", &["token"]),
            "a plaintext file does not count as a secret"
        );

        plant_secret(data_dir, "proj", "gitlab", "token", SENTINEL);
        assert!(has_any_credential_file(
            data_dir,
            "proj",
            "gitlab",
            &["token"]
        ));

        std::fs::write(svc_dir.join("host_url"), "https://g.example.com").unwrap();
        assert!(has_any_credential_file(
            data_dir,
            "proj",
            "gitlab",
            &["host_url"]
        ));
    }

    #[test]
    fn is_service_configured_returns_false_for_pre_provider_data_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        let svc_dir = make_svc_token_dir(tmp.path(), "proj", "sharepoint");
        plant_secret(&data_dir, "proj", "sharepoint", "access_token", "tok");
        plant_secret(&data_dir, "proj", "sharepoint", "refresh_token", "ref");
        std::fs::write(svc_dir.join("site_id"), "site").unwrap();

        let oauth_dir = tmp.path().join(".speedwave").join("oauth").join("proj");
        std::fs::create_dir_all(&oauth_dir).unwrap();
        std::fs::write(
            oauth_dir.join("sharepoint.json"),
            serde_json::json!({
                "provider": "microsoft",
                "clientId": "550e8400-e29b-41d4-a716-446655440000",
                "tenantId": "common",
            })
            .to_string(),
        )
        .unwrap();

        assert!(
            !is_service_configured_with_home(tmp.path(), "proj", "sharepoint"),
            "pre-OAuthProvider layout (clientId/tenantId at top level) must surface as unconfigured"
        );
    }

    #[test]
    fn is_service_configured_checks_stored_in_config_json_for_redmine() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        let svc_dir = make_svc_token_dir(tmp.path(), "proj", "redmine");

        plant_secret(&data_dir, "proj", "redmine", "api_key", "secret");
        assert!(
            !is_service_configured_with_home(tmp.path(), "proj", "redmine"),
            "should be false when required config.json field (host_url) is missing"
        );

        let config = serde_json::json!({
            "host_url": "https://redmine.example.com"
        });
        std::fs::write(
            svc_dir.join("config.json"),
            serde_json::to_string(&config).unwrap(),
        )
        .unwrap();
        assert!(
            is_service_configured_with_home(tmp.path(), "proj", "redmine"),
            "should be true when required fields are present (optional fields absent)"
        );

        let config = serde_json::json!({
            "host_url": "https://redmine.example.com",
            "project_id": "my-proj"
        });
        std::fs::write(
            svc_dir.join("config.json"),
            serde_json::to_string(&config).unwrap(),
        )
        .unwrap();
        assert!(
            is_service_configured_with_home(tmp.path(), "proj", "redmine"),
            "should be true when all fields (including optional) are present"
        );
    }

    #[test]
    fn is_service_configured_ignores_a_plaintext_secret_file() {
        let tmp = tempfile::tempdir().unwrap();
        let svc_dir = make_svc_token_dir(tmp.path(), "proj", "redmine");
        std::fs::write(svc_dir.join("api_key"), "legacy").unwrap();
        std::fs::write(
            svc_dir.join("config.json"),
            r#"{"host_url":"https://r.test"}"#,
        )
        .unwrap();

        assert!(!is_service_configured_with_home(
            tmp.path(),
            "proj",
            "redmine"
        ));
    }

    fn write_slack_oauth_state(home: &std::path::Path, project: &str) {
        let data_dir = home.join(speedwave_runtime::consts::DATA_DIR);
        let path = speedwave_runtime::plugin::oauth_state_file_in(&data_dir, project, "slack");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "slack",
                "grantType": "refresh_token",
                "providerData": {"clientId": "1.2"},
                "grantedScopes": [],
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn is_service_configured_slack_needs_both_stored_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        write_slack_oauth_state(tmp.path(), "proj");

        plant_secret(&data_dir, "proj", "slack", "refresh_token", "rt");
        assert!(
            !is_service_configured_with_home(tmp.path(), "proj", "slack"),
            "should be false without an access token"
        );

        plant_secret(&data_dir, "proj", "slack", "access_token", "at");
        assert!(
            is_service_configured_with_home(tmp.path(), "proj", "slack"),
            "should be true when both tokens are stored"
        );

        let refresh = SecretName::oauth_refresh_token("proj", "slack").unwrap();
        SecretStore::open(&data_dir)
            .unwrap()
            .delete(&refresh)
            .unwrap();
        assert!(
            !is_service_configured_with_home(tmp.path(), "proj", "slack"),
            "should be false without a refresh token"
        );
    }

    #[test]
    fn is_service_configured_slack_false_without_oauth_state() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        plant_secret(&data_dir, "proj", "slack", "access_token", "at");
        assert!(!is_service_configured_with_home(
            tmp.path(),
            "proj",
            "slack"
        ));
    }

    #[test]
    fn is_service_configured_returns_false_for_empty_config_json_values() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = data_dir_of(tmp.path());
        let svc_dir = make_svc_token_dir(tmp.path(), "proj", "redmine");
        plant_secret(&data_dir, "proj", "redmine", "api_key", "secret");
        let config = serde_json::json!({
            "host_url": "",
            "project_id": "proj"
        });
        std::fs::write(
            svc_dir.join("config.json"),
            serde_json::to_string(&config).unwrap(),
        )
        .unwrap();

        assert!(
            !is_service_configured_with_home(tmp.path(), "proj", "redmine"),
            "should be false when required config.json field (host_url) is empty"
        );
    }

    #[test]
    fn is_service_configured_returns_true_for_credential_less_service() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(
            is_service_configured_with_home(tmp.path(), "proj", "playwright"),
            "credential-less service (playwright) should be always-configured"
        );
    }

    #[test]
    fn read_service_config_returns_empty_for_missing_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let nonexistent = tmp.path().join("does-not-exist");
        let result = read_service_config(&nonexistent);
        assert_eq!(result, serde_json::json!({}));
    }

    #[test]
    fn parse_permission_output_granted() {
        assert!(parse_permission_output(r#"{"granted": true}"#).is_ok());
    }

    #[test]
    fn parse_permission_output_denied() {
        let result = parse_permission_output(r#"{"granted": false, "error": "denied"}"#);
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("denied"));
    }

    #[test]
    fn parse_permission_output_denied_no_error_field() {
        let result = parse_permission_output(r#"{"granted": false}"#);
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("Permission denied"));
    }

    #[test]
    fn parse_permission_output_malformed_json() {
        let result = parse_permission_output("not json");
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("Failed to parse"));
    }

    #[test]
    fn parse_permission_output_empty() {
        let result = parse_permission_output("");
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("Failed to parse"));
    }

    #[test]
    fn parse_permission_output_missing_granted_key() {
        let result = parse_permission_output(r#"{"error": "something"}"#);
        assert!(result.is_err());
    }

    #[test]
    fn parse_permission_output_granted_wrong_type_string() {
        let result = parse_permission_output(r#"{"granted": "yes"}"#);
        assert!(result.is_err());
    }

    #[test]
    fn parse_permission_output_granted_wrong_type_number() {
        let result = parse_permission_output(r#"{"granted": 1}"#);
        assert!(result.is_err());
    }

    #[test]
    fn parse_permission_output_granted_with_status() {
        assert!(parse_permission_output(r#"{"granted": true, "status": "granted"}"#).is_ok());
    }

    #[test]
    fn parse_permission_output_denied_with_status_and_error() {
        let result = parse_permission_output(
            r#"{"granted": false, "status": "denied", "error": "tccutil reset Calendar pl.speedwave.desktop"}"#,
        );
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(
            err.contains("tccutil reset Calendar pl.speedwave.desktop"),
            "error must keep the tccutil command, got: {err}"
        );
    }

    #[test]
    fn parse_permission_output_reminders_keeps_the_reset_command() {
        let result = parse_permission_output(
            r#"{"granted": false, "status": "denied", "error": "tccutil reset Reminders pl.speedwave.desktop"}"#,
        );
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .reason
            .contains("tccutil reset Reminders pl.speedwave.desktop"));
    }

    #[test]
    fn parse_permission_output_mail_uses_apple_events_service() {
        let result = parse_permission_output(
            r#"{"granted": false, "status": "denied", "error": "tccutil reset AppleEvents pl.speedwave.desktop"}"#,
        );
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(
            err.contains("tccutil reset AppleEvents pl.speedwave.desktop"),
            "Mail must use AppleEvents service in tccutil command, got: {err}"
        );
        assert!(
            !err.contains("tccutil reset Mail "),
            "Mail must NOT use 'tccutil reset Mail' (no such TCC service), got: {err}"
        );
    }

    #[test]
    fn parse_permission_output_notes_uses_apple_events_service() {
        let result = parse_permission_output(
            r#"{"granted": false, "status": "denied", "error": "tccutil reset AppleEvents pl.speedwave.desktop"}"#,
        );
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(err.contains("tccutil reset AppleEvents pl.speedwave.desktop"));
        assert!(!err.contains("tccutil reset Notes "));
    }

    #[test]
    fn parse_permission_output_target_not_running_omits_tccutil() {
        let result = parse_permission_output(
            r#"{"granted": false, "status": "targetNotRunning", "error": "Mail.app is not running. Open Mail.app and try again — this is not a permission problem."}"#,
        );
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(err.contains("Mail.app is not running"));
        assert!(
            !err.to_lowercase().contains("tccutil"),
            "targetNotRunning must NOT recommend tccutil, got: {err}"
        );
    }

    #[test]
    fn parse_permission_output_status_field_does_not_affect_message() {
        let result = parse_permission_output(
            r#"{"granted": false, "status": "completely_made_up", "error": "real error"}"#,
        );
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().reason, "real error");
    }

    #[test]
    fn parse_permission_output_sanitizes_error() {
        let input =
            r#"{"granted": false, "error": "failed with Bearer eyJhbGciOiJIUzI1NiJ9.test.sig"}"#;
        let result = parse_permission_output(input);
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(
            !err.contains("eyJhbGciOiJIUzI1NiJ9.test.sig"),
            "Bearer token must be redacted, got: {err}"
        );
    }

    #[test]
    fn parse_permission_output_legacy_old_swift_shape_unchanged() {
        let result = parse_permission_output(
            r#"{"granted": false, "error": "Calendar access denied: foo"}"#,
        );
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .reason
            .contains("Calendar access denied: foo"));
    }

    #[test]
    fn parse_permission_output_keeps_the_cli_status() {
        let refusal = parse_permission_output(
            r#"{"granted": false, "status": "targetNotRunning", "error": "Mail.app is not running."}"#,
        )
        .unwrap_err();
        assert_eq!(refusal.status.as_deref(), Some("targetNotRunning"));
        assert_eq!(refusal.reason, "Mail.app is not running.");
    }

    #[test]
    fn startup_validation_keeps_a_granted_integration() {
        assert_eq!(startup_validation("calendar", Ok(())), None);
    }

    #[test]
    fn startup_validation_keeps_an_integration_whose_app_is_not_running() {
        let check = parse_permission_output(
            r#"{"granted": false, "status": "targetNotRunning", "error": "Mail.app is not running. Open Mail.app and try again — this is not a permission problem."}"#,
        );
        assert_eq!(startup_validation("mail", check), None);
    }

    #[test]
    fn startup_validation_disables_an_integration_tcc_refuses() {
        let check = parse_permission_output(
            r#"{"granted": false, "status": "denied", "error": "Notes access is turned off for Speedwave."}"#,
        );
        assert_eq!(
            startup_validation("notes", check),
            Some(OsIntegrationValidation {
                service: "notes".to_string(),
                previous_enabled: true,
                new_enabled: false,
                reason: "Notes access is turned off for Speedwave.".to_string(),
            })
        );
    }

    #[test]
    fn startup_validation_disables_when_the_check_could_not_run() {
        let check = Err(PermissionRefusal::from(
            "Failed to run permission check for mail: no such file".to_string(),
        ));
        assert!(startup_validation("mail", check).is_some_and(|v| !v.new_enabled));
    }

    #[test]
    fn target_not_running_status_matches_the_swift_permission_status() {
        let swift = include_str!("../../../native/macos/shared/Sources/SharedCLI/Utilities.swift");
        let start = swift
            .find("public enum PermissionStatus: String {")
            .expect("SharedCLI must declare PermissionStatus");
        let end = start
            + swift[start..]
                .find('}')
                .expect("PermissionStatus must close");
        let expected = format!("case {TARGET_NOT_RUNNING_STATUS}");
        assert!(
            swift[start..end]
                .lines()
                .any(|line| line.trim() == expected),
            "PermissionStatus must carry `{expected}`, the status startup validation keeps enabled"
        );
    }

    #[test]
    fn resolve_native_cli_binary_maps_known_services() {
        for (service, expected_binary) in [
            ("reminders", "reminders-cli"),
            ("calendar", "calendar-cli"),
            ("mail", "mail-cli"),
            ("notes", "notes-cli"),
        ] {
            let path = resolve_native_cli_binary_in(service, None).unwrap();
            assert!(
                path.to_string_lossy().contains(expected_binary),
                "path for {service} should contain {expected_binary}, got: {}",
                path.display()
            );
        }
    }

    #[test]
    fn resolve_native_cli_binary_rejects_unknown() {
        assert!(resolve_native_cli_binary_in("unknown", None).is_err());
    }

    #[test]
    fn resolve_native_cli_binary_covers_all_os_services() {
        let os_services: std::collections::HashSet<&str> =
            speedwave_runtime::consts::TOGGLEABLE_OS_SERVICES
                .iter()
                .map(|s| s.config_key)
                .collect();

        for service in &os_services {
            assert!(
                resolve_native_cli_binary_in(service, None).is_ok(),
                "resolve_native_cli_binary_in must handle OS service '{service}'"
            );
        }

        let known = ["reminders", "calendar", "mail", "notes"]
            .iter()
            .copied()
            .collect::<std::collections::HashSet<&str>>();
        assert_eq!(
            os_services, known,
            "TOGGLEABLE_OS_SERVICES must match the known services in resolve_native_cli_binary"
        );
    }

    #[test]
    fn resolve_native_cli_binary_dev_fallback_path_exists() {
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let native_dir = std::path::Path::new(manifest_dir).join("../../native/macos/reminders");
        assert!(
            native_dir.exists(),
            "dev fallback path ../../native/macos/reminders from CARGO_MANIFEST_DIR should exist: {}",
            native_dir.display()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn check_os_permission_handles_binary_not_found() {
        let dir = std::path::Path::new("/nonexistent/path");
        let result = check_os_permission_with_timeout_in(
            "reminders",
            false,
            std::time::Duration::from_secs(60),
            Some(dir),
        );
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(
            err.contains("Failed to run") || err.contains("No such file"),
            "expected 'Failed to run' or 'No such file', got: {err}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn check_os_permission_handles_non_executable_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let binary_path = tmp.path().join("reminders-cli");
        std::fs::write(&binary_path, "not executable").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary_path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let result = check_os_permission_with_timeout_in(
            "reminders",
            false,
            std::time::Duration::from_secs(60),
            Some(tmp.path()),
        );
        assert!(result.is_err());
        let err = result.unwrap_err().reason;
        assert!(
            err.contains("Permission denied") || err.contains("Failed to run"),
            "expected permission error, got: {err}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn check_os_permission_handles_nonzero_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("reminders-cli");
        std::fs::write(&script, "#!/bin/sh\necho 'crash info' >&2\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = check_os_permission_with_timeout_in(
            "reminders",
            false,
            std::time::Duration::from_secs(60),
            Some(tmp.path()),
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("crash info"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn check_os_permission_handles_exit_0_garbage_stdout() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("reminders-cli");
        std::fs::write(&script, "#!/bin/sh\necho 'debug line'\necho 'not json'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = check_os_permission_with_timeout_in(
            "reminders",
            false,
            std::time::Duration::from_secs(60),
            Some(tmp.path()),
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("Failed to parse"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn check_os_permission_timeout_kills_child() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("reminders-cli");
        std::fs::write(&script, "#!/bin/sh\nsleep 60\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = check_os_permission_with_timeout_in(
            "reminders",
            false,
            std::time::Duration::from_secs(2),
            Some(tmp.path()),
        );
        assert!(result.is_err());
        assert!(
            result.unwrap_err().reason.contains("timed out"),
            "should report timeout"
        );
    }

    #[test]
    fn check_os_permission_run_failure_logs_error_not_just_warn() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn check_os_permission_with_timeout_in(")
            .expect("check_os_permission_with_timeout_in must exist");
        let fn_end = source[fn_start..]
            .find("#[tauri::command]")
            .map(|i| fn_start + i)
            .unwrap_or(source.len());
        let fn_body = &source[fn_start..fn_end];
        assert!(
            fn_body.contains("log::error!"),
            "check_os_permission_with_timeout_in must log::error! on a hard run failure"
        );
        assert!(
            fn_body.contains("contains(\"timed out after\")"),
            "check_os_permission_with_timeout_in must distinguish timeout from other run failures"
        );
    }

    #[test]
    fn set_os_integration_enabled_calls_check_before_config_lock() {
        let source = include_str!("integrations_cmd.rs");
        let fn_start = source
            .find("fn set_os_integration_enabled(")
            .expect("set_os_integration_enabled function must exist");
        let fn_body = &source[fn_start..];

        let check_pos = fn_body
            .find("check_os_permission")
            .expect("check_os_permission call must exist in set_os_integration_enabled");
        let lock_pos = fn_body
            .find("with_config_lock")
            .expect("with_config_lock call must exist in set_os_integration_enabled");

        assert!(
            check_pos < lock_pos,
            "check_os_permission (offset {check_pos}) must appear before with_config_lock (offset {lock_pos})"
        );
    }

    #[test]
    fn badge_propagated_for_playwright() {
        let svc_desc = speedwave_runtime::consts::find_mcp_service("playwright")
            .expect("playwright must exist");
        assert_eq!(
            svc_desc.badge,
            Some("BETA"),
            "playwright must have BETA badge"
        );
    }

    #[test]
    fn badge_none_for_credential_services() {
        for key in &[
            "slack",
            "sharepoint",
            "redmine",
            "gitlab",
            "github",
            "atlassian",
        ] {
            let svc_desc = speedwave_runtime::consts::find_mcp_service(key)
                .unwrap_or_else(|| panic!("service '{}' must exist", key));
            assert_eq!(
                svc_desc.badge, None,
                "service '{}' should have no badge",
                key
            );
        }
    }

    #[test]
    fn disconnecting_slack_removes_the_features_file_with_the_access_token() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "slack");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("features.json"), "{}").unwrap();
        plant_secret(data_dir, "proj", "slack", "access_token", SENTINEL);
        plant_secret(data_dir, "proj", "slack", "refresh_token", SENTINEL);
        let client = SecretName::oauth_client_secret("proj", "slack").unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(&client, SENTINEL)
            .unwrap();
        let state = plugin::oauth_state_file_in(data_dir, "proj", "slack");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, "{}").unwrap();
        plant_secret(data_dir, "proj", "sharepoint", "access_token", "other");

        remove_integration_credentials_in(
            data_dir,
            "proj",
            "slack",
            get_allowed_fields("slack").unwrap(),
        )
        .unwrap();

        assert!(!svc_dir.join("features.json").exists());
        assert!(!state.exists());
        assert!(!secret_file_exists(
            data_dir,
            "proj",
            "slack",
            "access_token"
        ));
        assert!(!secret_file_exists(
            data_dir,
            "proj",
            "slack",
            "refresh_token"
        ));
        assert!(!secret_exists_in(data_dir, &client));
        assert!(
            secret_file_exists(data_dir, "proj", "sharepoint", "access_token"),
            "another service keeps its secrets"
        );
    }

    #[test]
    fn disconnecting_is_idempotent_and_needs_no_store_when_nothing_is_stored() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        for _ in 0..2 {
            remove_integration_credentials_in(
                data_dir,
                "proj",
                "github",
                get_allowed_fields("github").unwrap(),
            )
            .unwrap();
        }
        assert!(!data_dir.join("secrets").exists());
    }

    #[test]
    fn disconnecting_with_a_missing_install_key_reports_the_error_and_keeps_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        plant_secret_without_install_key(data_dir, "proj", "github", "token", SENTINEL);
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "github");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("token"), "legacy").unwrap();

        let err = remove_integration_credentials_in(
            data_dir,
            "proj",
            "github",
            get_allowed_fields("github").unwrap(),
        )
        .unwrap_err();

        assert!(!err.contains(SENTINEL));
        assert!(secret_file_exists(data_dir, "proj", "github", "token"));
        assert!(svc_dir.join("token").exists());
    }

    #[test]
    fn credential_files_allowlist_covers_legacy_project_name_file() {
        let svc = speedwave_runtime::consts::find_mcp_service("redmine").unwrap();

        assert!(
            svc.credential_files.contains(&"project_name"),
            "credential_files must still contain 'project_name' for backward compat"
        );
        assert!(
            !svc.auth_fields.iter().any(|f| f.key == "project_name"),
            "project_name must not appear in auth_fields (removed from UI)"
        );

        let tmp = tempfile::tempdir().unwrap();
        let svc_dir = tmp.path();
        std::fs::write(svc_dir.join("project_name"), "Legacy Project").unwrap();
        std::fs::write(svc_dir.join("api_key"), "secret").unwrap();
        std::fs::write(
            svc_dir.join("config.json"),
            r#"{"host_url":"https://r.test"}"#,
        )
        .unwrap();

        for &field in svc.credential_files {
            let path = svc_dir.join(field);
            if path.exists() {
                std::fs::remove_file(&path).unwrap();
            }
        }

        assert!(
            !svc_dir.join("project_name").exists(),
            "legacy project_name file should be cleaned up via credential_files allowlist"
        );
        assert!(
            !svc_dir.join("api_key").exists(),
            "api_key should also be cleaned up"
        );
        assert!(
            !svc_dir.join("config.json").exists(),
            "config.json should also be cleaned up"
        );
    }

    #[test]
    fn get_oauth_field_routes_provider_specific_through_provider_data() {
        use speedwave_runtime::consts::FieldStorage;
        let json = serde_json::json!({
            "provider": "microsoft",
            "providerData": { "clientId": "cid", "tenantId": "tid" },
            "refreshToken": "rt",
            "grantedScopes": ["a"],
        });
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthStateProviderData, "client_id"),
            Some("cid")
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthStateProviderData, "tenant_id"),
            Some("tid")
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthState, "refresh_token"),
            Some("rt")
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthState, "missing"),
            None
        );
    }

    #[test]
    fn get_oauth_field_returns_none_when_provider_data_absent() {
        use speedwave_runtime::consts::FieldStorage;
        let json = serde_json::json!({ "provider": "microsoft", "refreshToken": "rt" });
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthStateProviderData, "client_id"),
            None
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthStateProviderData, "tenant_id"),
            None
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthState, "refresh_token"),
            Some("rt")
        );
    }

    #[test]
    fn get_oauth_field_returns_none_when_value_not_string() {
        use speedwave_runtime::consts::FieldStorage;
        let json = serde_json::json!({
            "providerData": { "clientId": 42 },
            "refreshToken": ["arr"],
        });
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthStateProviderData, "client_id"),
            None
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::OAuthState, "refresh_token"),
            None
        );
    }

    #[test]
    fn get_oauth_field_returns_none_for_non_oauth_storage_tiers() {
        use speedwave_runtime::consts::FieldStorage;
        let json = serde_json::json!({ "refreshToken": "rt" });
        assert_eq!(
            get_oauth_field(&json, FieldStorage::WorkerMountedToken, "refresh_token"),
            None
        );
        assert_eq!(
            get_oauth_field(&json, FieldStorage::WorkerMountedConfig, "host_url"),
            None
        );
    }

    fn merge_field(
        key: &'static str,
        value: &'static str,
    ) -> (
        &'static str,
        (speedwave_runtime::consts::FieldStorage, &'static str),
    ) {
        use speedwave_runtime::consts::FieldStorage;
        let storage = match key {
            "client_id" | "tenant_id" => FieldStorage::OAuthStateProviderData,
            _ => FieldStorage::OAuthState,
        };
        (key, (storage, value))
    }

    #[test]
    fn merge_oauth_state_json_initializes_with_provider_data_object() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let fields: std::collections::HashMap<_, _> = [
            merge_field("client_id", "cid"),
            merge_field("tenant_id", "tid"),
        ]
        .into_iter()
        .collect();
        merge_oauth_state_json_in(data_dir, "p", "sharepoint", &fields).unwrap();

        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "sharepoint");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["provider"], "microsoft");
        assert_eq!(json["providerData"]["clientId"], "cid");
        assert_eq!(json["providerData"]["tenantId"], "tid");
        assert!(json.get("refreshToken").is_none());
        assert!(json.get("clientId").is_none());
        assert!(json.get("tenantId").is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "oauth.json must be created with chmod 600");

            let parent_mode = std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(parent_mode, 0o700, "oauth-state dir must be chmod 700");
        }
    }

    #[test]
    fn merge_oauth_state_json_merges_into_existing_provider_data() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "microsoft",
                "providerData": { "clientId": "old-cid" },
                "expiresAt": "old-expiry",
            })
            .to_string(),
        )
        .unwrap();

        let fields: std::collections::HashMap<_, _> =
            [merge_field("tenant_id", "new-tid")].into_iter().collect();
        merge_oauth_state_json_in(data_dir, "p", "sharepoint", &fields).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["providerData"]["clientId"], "old-cid");
        assert_eq!(json["providerData"]["tenantId"], "new-tid");
        assert!(json.get("tenantId").is_none());
        assert_eq!(json["expiresAt"], "old-expiry");
        assert!(json.get("refreshToken").is_none());
        assert_eq!(json["provider"], "microsoft");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "oauth.json must remain chmod 600 across merges"
            );
        }
    }

    #[test]
    fn merge_oauth_state_json_repairs_scalar_provider_data() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({ "provider": "microsoft", "providerData": "oops" }).to_string(),
        )
        .unwrap();

        let fields: std::collections::HashMap<_, _> =
            [merge_field("client_id", "cid")].into_iter().collect();
        merge_oauth_state_json_in(data_dir, "p", "sharepoint", &fields).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(json["providerData"].is_object());
        assert_eq!(json["providerData"]["clientId"], "cid");
    }

    #[test]
    fn merge_oauth_state_json_preserves_existing_fields_on_corrupt_json() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not json at all").unwrap();

        let fields: std::collections::HashMap<_, _> =
            [merge_field("client_id", "cid")].into_iter().collect();
        merge_oauth_state_json_in(data_dir, "p", "sharepoint", &fields).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["provider"], "microsoft");
        assert_eq!(json["providerData"]["clientId"], "cid");
    }

    #[test]
    fn merge_oauth_state_json_repairs_missing_provider_data_node() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({ "provider": "microsoft", "expiresAt": "old" }).to_string(),
        )
        .unwrap();

        let fields: std::collections::HashMap<_, _> =
            [merge_field("client_id", "cid")].into_iter().collect();
        merge_oauth_state_json_in(data_dir, "p", "sharepoint", &fields).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["providerData"]["clientId"], "cid");
        assert_eq!(json["expiresAt"], "old");
    }

    #[test]
    fn merge_oauth_state_json_lifts_legacy_top_level_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let path = speedwave_runtime::plugin::oauth_state_file_in(data_dir, "p", "sharepoint");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({
                "provider": "microsoft",
                "clientId": "legacy-cid",
                "tenantId": "legacy-tid",
                "expiresAt": "x"
            })
            .to_string(),
        )
        .unwrap();

        let fields: std::collections::HashMap<_, _> =
            [merge_field("tenant_id", "new-tid")].into_iter().collect();
        merge_oauth_state_json_in(data_dir, "p", "sharepoint", &fields).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["providerData"]["clientId"], "legacy-cid");
        assert_eq!(json["providerData"]["tenantId"], "new-tid");
        assert!(json.get("clientId").is_none());
        assert!(json.get("tenantId").is_none());
        assert_eq!(json["expiresAt"], "x");
    }
}
