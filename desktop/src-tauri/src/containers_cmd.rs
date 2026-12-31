use speedwave_runtime::api::config;
use speedwave_runtime::api::settings::{self, Effective, Limits, ProjectSettings, SettingsError};

use crate::project_cmd::{
    begin_project_list_change, check_registered_project, hold_project_for_apply,
    hold_registered_project,
};
use crate::reconcile::{SharedIdeBridge, SharedMcpOs};
use crate::setup_wizard;
use crate::types::{
    check_project, CustomPolicyDto, LlmConfigResponse, PiiRuleInfo, SecurityPolicyResponse,
    SecurityPolicyTemplateInfo, SecurityPolicyUpdate, TelemetryConfigResponse,
    TelemetryConfigUpdate, TelemetryLocks,
};

const MAX_API_KEY_BYTES: usize = 64 * 1024;
const MAX_CUSTOM_HEADERS_BYTES: usize = 16 * 1024;

const FORBIDDEN_HEADER_NAMES: &[&str] = &[
    "authorization",
    "cookie",
    "host",
    "content-length",
    "transfer-encoding",
];

pub(crate) fn validate_api_key(value: &str) -> Result<String, String> {
    if value.len() > MAX_API_KEY_BYTES {
        return Err(format!("api_key exceeds {} byte limit", MAX_API_KEY_BYTES));
    }
    if value.contains('\r') || value.contains('\n') {
        return Err("api_key must not contain newline characters".to_string());
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.eq_ignore_ascii_case("bearer") {
        return Err("api_key must not be empty after stripping the 'Bearer ' prefix".to_string());
    }
    crate::llm_cmd::strip_bearer_prefix(value)
        .ok_or_else(|| "api_key must not be empty after stripping the 'Bearer ' prefix".to_string())
}

pub(crate) fn validate_custom_headers(value: &str) -> Result<String, String> {
    use reqwest::header::{HeaderName, HeaderValue};

    if value.len() > MAX_CUSTOM_HEADERS_BYTES {
        return Err(format!(
            "custom_headers exceeds {} byte limit",
            MAX_CUSTOM_HEADERS_BYTES
        ));
    }
    if value.contains('\r') {
        return Err("custom_headers must not contain carriage returns".to_string());
    }
    for (idx, line) in value.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (name, rest) = trimmed
            .split_once(':')
            .ok_or_else(|| format!("line {}: header must be `Name: Value`", idx + 1))?;
        let name = name.trim();
        HeaderName::from_bytes(name.as_bytes())
            .map_err(|e| format!("line {}: invalid header name '{}': {e}", idx + 1, name))?;
        if FORBIDDEN_HEADER_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(format!(
                "line {}: header '{}' is reserved (set api_key instead, or remove)",
                idx + 1,
                name
            ));
        }
        let val = rest.trim();
        if val.is_empty() {
            return Err(format!("line {}: empty header value", idx + 1));
        }
        HeaderValue::from_str(val)
            .map_err(|e| format!("line {}: invalid header value for '{}': {e}", idx + 1, name))?;
    }
    Ok(value.to_string())
}

const RECONCILE_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

pub(crate) fn ensure_images_ready() -> Result<(), String> {
    crate::reconcile::wait_for_images_ready(RECONCILE_WAIT_TIMEOUT)
}

#[tauri::command]
pub(crate) fn retry_bundle_reconcile(app_handle: tauri::AppHandle) -> bool {
    crate::reconcile::retry_bundle_reconcile_if_failed(&app_handle)
}

pub(crate) fn apply_to_stack(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    intent: settings::Intent,
    stop: settings::Stop,
) -> Result<(), settings::ApplyError> {
    let input = settings::ApplyInput::new(intent.clone()).stopping(stop);
    apply_holding(
        rt,
        project,
        &intent,
        hold_project_for_apply,
        prepare_for_apply,
        start_stack_bridges,
        || apply_prepared(rt, project, input).map(|_| ()),
    )
}

pub(crate) fn apply_converging(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    expected: Option<settings::PlanId>,
) -> Result<settings::Applied, settings::ApplyError> {
    let intent = settings::Intent::Converge;
    let input = settings::ApplyInput::new(intent.clone()).expecting(expected);
    apply_holding(
        rt,
        project,
        &intent,
        hold_project_for_apply,
        |project| {
            prepare_running_stack(project);
            Ok(())
        },
        start_stack_bridges,
        || apply_prepared(rt, project, input),
    )
}

fn apply_holding<G, T>(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    intent: &settings::Intent,
    hold: impl FnOnce(&str) -> Result<G, String>,
    prepare: impl FnOnce(&str) -> Result<(), String>,
    start_bridges: impl FnOnce(&str),
    apply: impl FnOnce() -> Result<T, settings::ApplyError>,
) -> Result<T, settings::ApplyError> {
    let _held = hold(project).map_err(prepare_error)?;
    prepare(project).map_err(prepare_error)?;
    start_bridges_with_stack(rt, project, intent, start_bridges);
    apply()
}

fn start_bridges_with_stack(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    intent: &settings::Intent,
    start: impl FnOnce(&str),
) {
    let starts_stack = match intent {
        settings::Intent::Start | settings::Intent::Recreate | settings::Intent::Service(_) => true,
        settings::Intent::Converge | settings::Intent::Selected(_) => false,
    };
    if starts_stack || speedwave_runtime::api::runtime::project_stack_runs(rt, project) {
        start(project);
    }
}

pub(crate) fn start_stack_bridges(project: &str) {
    crate::ide_bridges::ensure_for_stack_start(project);
    crate::bridges::plugin_bridge_manager::ensure_for_stack_start(project);
}

fn apply_prepared(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    input: settings::ApplyInput<'_>,
) -> Result<settings::Applied, settings::ApplyError> {
    let bridges = crate::reconcile::current_bridges_info(project);
    let applied = settings::apply_with(rt, project, &input.with_bridges(&bridges))?;
    crate::pending_changes_cmd::clear_last_apply_error(project);
    Ok(applied)
}

pub(crate) fn prepare_error(message: String) -> settings::ApplyError {
    settings::ApplyError::Prepare(anyhow::Error::msg(message))
}

pub(crate) fn ensure_exec_healthy(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    container: &str,
) -> anyhow::Result<()> {
    ensure_exec_healthy_holding(rt, project, container, hold_project_for_apply)
}

fn ensure_exec_healthy_holding<G>(
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    project: &str,
    container: &str,
    hold: impl FnOnce(&str) -> Result<G, String>,
) -> anyhow::Result<()> {
    let bridges = crate::reconcile::current_bridges_info(project);
    let recovery = settings::ApplyInput::new(settings::Intent::Recreate).with_bridges(&bridges);
    speedwave_runtime::api::runtime::ensure_exec_healthy_guarded(
        rt,
        project,
        container,
        &recovery,
        || hold(project).map_err(anyhow::Error::msg),
    )
}

fn prepare_for_apply(project: &str) -> Result<(), String> {
    crate::secret_store_cmd::ensure_ready_for_start()?;
    prepare_running_stack(project);
    ensure_project_dir_readable(project)
}

fn prepare_running_stack(project: &str) {
    crate::pii_ner_service::ensure_for_start(project);
    crate::browser::sync_with_default_project();
}

pub(crate) fn ensure_project_dir_readable(project: &str) -> Result<(), String> {
    let project_dir = registered_project_dir(project)?;
    speedwave_runtime::api::cloudstorage::check_project_readable_or_err(std::path::Path::new(
        &project_dir,
    ))
}

fn registered_project_dir(project: &str) -> Result<String, String> {
    let machine = settings::load_machine().map_err(|e| e.to_string())?;
    machine
        .settings
        .require_project(project)
        .map(|p| p.dir.clone())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn run_system_check() -> Result<(), String> {
    let (violations, warnings) = tokio::task::spawn_blocking(|| {
        let v = speedwave_runtime::api::os_prereqs::check_os_prereqs();
        let w = speedwave_runtime::api::os_prereqs::check_os_warnings();
        (v, w)
    })
    .await
    .map_err(|e| e.to_string())?;

    for w in &warnings {
        log::warn!("OS warning: {w}");
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
}

#[tauri::command]
pub async fn check_runtime() -> Result<String, String> {
    tokio::task::spawn_blocking(|| {
        log::info!("checking runtime status");
        let status = setup_wizard::check_runtime().map_err(|e| {
            log::error!("failed to check runtime status: {e}");
            e.to_string()
        })?;
        match status {
            setup_wizard::RuntimeStatus::Ready => {
                log::info!("runtime status is Ready");
                Ok("Ready".to_string())
            }
            setup_wizard::RuntimeStatus::NotInstalled => {
                log::info!("runtime status is NotInstalled");
                Ok("NotInstalled".to_string())
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn init_vm() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        log::info!("initializing VM");
        setup_wizard::init_vm().map_err(|e| {
            log::error!("failed to initialize VM: {e}");
            e.to_string()
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn create_project(name: String, dir: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        log::info!("creating project name={name}, dir={dir}");
        setup_wizard::create_project(&name, &dir).map_err(|e| {
            log::error!("failed to create project: {e}");
            e.to_string()
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn link_cli() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        log::info!("linking CLI");
        setup_wizard::link_cli().map_err(|e| {
            log::error!("failed to link CLI: {e}");
            e.to_string()
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn add_project(name: String, dir: String) -> Result<(), String> {
    let _list_change = begin_project_list_change()?;
    tokio::task::spawn_blocking(move || {
        speedwave_runtime::api::cloudstorage::check_project_readable_or_err(std::path::Path::new(
            &dir,
        ))?;
        log::info!("adding project name={name}, dir={dir}");
        speedwave_runtime::api::project::add_project(&name, &dir).map_err(|e| {
            log::error!("failed to add project: {e}");
            e.to_string()
        })?;
        crate::browser::sync_with_default_project();
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn remove_project_core(
    name: &str,
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    check_fn: &dyn Fn(&str) -> Result<(), String>,
    close_tabs_fn: &dyn Fn(&str),
    remove_fn: &dyn Fn(&str) -> Result<(), String>,
    sync_fn: &dyn Fn(),
) -> Result<(), String> {
    check_fn(name)?;
    close_tabs_fn(name);
    rt.ensure_ready().map_err(|e| {
        log::error!("ensure_ready before removing '{name}' failed: {e:#}");
        format!(
            "Failed to start the container engine to clean up '{name}': {}",
            speedwave_runtime::api::build::user_facing_engine_error(&e)
        )
    })?;
    rt.compose_down(name).map_err(|e| {
        log::error!("compose_down('{name}') failed: {e:#}");
        format!(
            "Failed to stop containers for '{name}': {}",
            speedwave_runtime::api::build::user_facing_engine_error(&e)
        )
    })?;
    rt.remove_egress_less_networks(name).map_err(|e| {
        log::error!("removing the egress-less networks of '{name}' failed: {e:#}");
        format!(
            "Failed to remove the networks of '{name}': {}",
            speedwave_runtime::api::build::user_facing_engine_error(&e)
        )
    })?;
    log::info!("removing project name={name}");
    let removed = remove_fn(name);
    if removed.is_ok() {
        sync_fn();
    }
    removed
}

#[tauri::command]
pub async fn remove_project(
    name: String,
    chat_state: tauri::State<'_, crate::chat_registry::SharedChatSessions>,
    ide_bridge: tauri::State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    let _list_change = begin_project_list_change()?;
    let registry = chat_state.inner().clone();
    let ide_bridge = ide_bridge.inner().clone();
    tokio::task::spawn_blocking(move || {
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        remove_project_core(
            &name,
            &rt,
            &check_registered_project,
            &|n| crate::chat_registry::close_project_chat_sessions(&registry, n),
            &|n| {
                remove_project_and_bridge_state(
                    n,
                    &|n| {
                        crate::ide_bridges::stop_project_ide_bridge(&ide_bridge, n);
                        crate::bridges::plugin_bridge_manager::stop_for_project(n);
                    },
                    &|n| {
                        speedwave_runtime::api::project::remove_project(n).map_err(|e| {
                            log::error!("failed to remove project: {e}");
                            e.to_string()
                        })
                    },
                    &speedwave_runtime::api::plugin::remove_project_bridge_state,
                )
            },
            &crate::browser::sync_with_default_project,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

fn remove_project_and_bridge_state(
    name: &str,
    stop_bridges: &dyn Fn(&str),
    remove_project: &dyn Fn(&str) -> Result<(), String>,
    remove_bridge_state: &dyn Fn(&str) -> anyhow::Result<()>,
) -> Result<(), String> {
    stop_bridges(name);
    let removed = remove_project(name);
    if removed.is_ok() {
        if remove_bridge_state(name).is_err() {
            log::warn!("the bridge state of a removed project was not removed completely");
        }
        stop_bridges(name);
    }
    removed
}

#[tauri::command]
pub async fn is_setup_complete() -> Result<bool, String> {
    Ok(setup_wizard::is_setup_complete())
}

#[tauri::command]
pub async fn build_images(project: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        log::info!("building images");
        check_registered_project(&project)?;
        setup_wizard::build_images(&project).map_err(|e| {
            log::error!("failed to build images: {e:#}");
            format!("{e:#}")
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn start_containers(
    project: String,
    app: tauri::AppHandle,
    mcp_os: tauri::State<'_, SharedMcpOs>,
) -> Result<(), String> {
    let _registered = hold_registered_project(&project).await?;
    crate::ensure_mcp_os_running(&mcp_os, &app);
    crate::session_refresh::start_sync(app.clone());

    tokio::task::spawn_blocking(move || {
        crate::secret_store_cmd::ensure_ready_for_start()?;
        ensure_images_ready()?;
        crate::pii_ner_service::ensure_for_start(&project);
        crate::browser::sync_with_default_project();
        if let Ok(loaded) = settings::load_machine() {
            if let Some(p) = loaded.settings.find_project(&project) {
                speedwave_runtime::api::cloudstorage::check_project_readable_or_err(
                    std::path::Path::new(&p.dir),
                )?;
            }
        }
        log::info!("starting containers for project={project}");
        setup_wizard::start_containers(&project).map_err(|e| {
            log::error!("failed to start containers: {e:#}");
            speedwave_runtime::api::build::user_facing_engine_error(&e)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn check_containers_running(project: String) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        log::info!("checking whether containers are running for project={project}");
        if !crate::reconcile::wait_for_image_check(RECONCILE_WAIT_TIMEOUT) {
            log::warn!(
                "container engine check still running after {}s, reading the engine as it is",
                RECONCILE_WAIT_TIMEOUT.as_secs()
            );
        }
        if !crate::reconcile::wait_for_compose_port_reconcile(RECONCILE_WAIT_TIMEOUT) {
            log::warn!(
                "compose host URL reconcile still running after {}s, reading the engine as it is",
                RECONCILE_WAIT_TIMEOUT.as_secs()
            );
        }
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        if !rt.is_available() {
            log::warn!("runtime not available");
            return Ok(false);
        }
        if !speedwave_runtime::api::runtime::project_has_compose_file(&project) {
            log::info!("no compose.yml yet for '{project}'");
            return Ok(false);
        }
        let containers = rt.compose_ps(&project).map_err(|e| {
            log::error!("failed to check containers running: {e}");
            e.to_string()
        })?;
        log::info!("found {} running containers", containers.len());
        Ok(!containers.is_empty())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn factory_reset(
    app: tauri::AppHandle,
    ide_bridge: tauri::State<'_, SharedIdeBridge>,
    mcp_os: tauri::State<'_, SharedMcpOs>,
    clipboard: tauri::State<'_, crate::clipboard_bridge::SharedClipboardBridge>,
) -> Result<(), String> {
    speedwave_runtime::api::runtime::begin_engine_teardown();
    crate::WATCHDOG_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::session_refresh::stop_sync();

    crate::ide_bridges::stop_all_ide_bridges(&ide_bridge);
    crate::bridges::plugin_bridge_manager::stop_all();

    if let Ok(mut guard) = mcp_os.lock() {
        if let Some(mut proc) = guard.take() {
            if let Err(e) = proc.stop() {
                log::warn!("failed to stop mcp-os during factory reset: {e}");
            }
            proc.cleanup_files();
        }
    }

    if let Ok(mut guard) = clipboard.lock() {
        drop(guard.take());
    }

    crate::pii_ner_service::stop_service();
    crate::browser::stop_service();
    crate::browser::unregister_native_host();

    let wipe = tokio::task::spawn_blocking(|| {
        log::info!("starting factory reset wipe");
        setup_wizard::factory_reset()
    })
    .await;

    match wipe {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::error!("factory reset wipe failed ({e:#}), restarting to recover"),
        Err(e) => log::error!("factory reset wipe did not finish ({e}), restarting to recover"),
    }
    app.restart();
}

#[tauri::command]
pub fn get_llm_config(project: String) -> Result<LlmConfigResponse, String> {
    let stored = loaded_project(&project)?
        .map(|loaded| loaded.settings)
        .unwrap_or_default();
    Ok(llm_config_response(
        speedwave_runtime::api::consts::data_dir(),
        &project,
        &stored,
        &crate::llm_cmd::load_limits()?,
    ))
}

fn llm_config_response(
    data_dir: &std::path::Path,
    project: &str,
    stored: &ProjectSettings,
    limits: &Limits,
) -> LlmConfigResponse {
    let mut llm = stored.llm_view().unwrap_or_default();
    llm.sync_has_api_key_from_disk_in(data_dir, project);
    let managed_by_policy = speedwave_runtime::api::llm_policy::restrict_llm(&mut llm, limits);
    let default_base_url = llm
        .provider
        .as_deref()
        .and_then(speedwave_runtime::api::compose::default_base_url);

    if let Some(ref url) = llm.base_url {
        let normalized = speedwave_runtime::api::compose::strip_trailing_v1(url);
        if let Err(e) = crate::llm_cmd::validate_llm_base_url(&normalized) {
            log::warn!("stored base_url '{url}' fails current SSRF policy: {e}");
        }
    }

    LlmConfigResponse {
        llm,
        default_base_url,
        managed_by_policy,
    }
}

#[derive(serde::Serialize, Debug)]
pub struct ActiveProviderSummary {
    pub provider_id: String,
    pub kind: config::LlmProviderKind,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub effort_levels: &'static [&'static str],
}

pub(crate) fn active_provider_summary_from(
    project_settings: &ProjectSettings,
) -> Result<ActiveProviderSummary, String> {
    let llm = project_settings.llm_view().unwrap_or_default();
    let entry = llm
        .active_provider()
        .ok_or("no active provider configured")?;
    Ok(ActiveProviderSummary {
        provider_id: entry.id.clone(),
        kind: entry.kind,
        model: llm.effective_active_model(),
        base_url: entry.base_url.clone(),
        effort_levels: speedwave_runtime::api::defaults::EFFORT_LEVELS,
    })
}

#[tauri::command]
pub fn get_active_provider_summary(project: String) -> Result<ActiveProviderSummary, String> {
    let mut loaded = settings::load(&project)
        .map_err(|e| e.to_string())?
        .settings;
    crate::llm_cmd::restrict_to_llm_policy(&mut loaded)?;
    active_provider_summary_from(&loaded)
}

#[tauri::command]
pub fn get_default_base_url(provider: String) -> Result<Option<String>, String> {
    Ok(speedwave_runtime::api::compose::default_base_url(&provider))
}

#[tauri::command]
pub fn get_openrouter_default_model() -> &'static str {
    speedwave_runtime::api::consts::OPENROUTER_DEFAULT_MODEL
}

#[tauri::command]
pub fn list_anthropic_models() -> &'static [speedwave_runtime::api::defaults::AnthropicModelInfo] {
    speedwave_runtime::api::defaults::ANTHROPIC_MODELS
}

fn build_telemetry_response(
    resolved: &config::ResolvedTelemetry,
    has_headers: bool,
) -> TelemetryConfigResponse {
    use speedwave_runtime::api::telemetry_env::TelemetryField as F;
    let locks = TelemetryLocks {
        enabled: resolved.is_field_locked(F::Enabled),
        endpoint: resolved.is_field_locked(F::Endpoint),
        protocol: resolved.is_field_locked(F::Protocol),
        export_metrics: resolved.is_field_locked(F::ExportMetrics),
        export_logs: resolved.is_field_locked(F::ExportLogs),
        headers: resolved.is_field_locked(F::Headers),
        resource_attributes: resolved.is_field_locked(F::ResourceAttributes),
        include_account_uuid: resolved.is_field_locked(F::IncludeAccountUuid),
        log_user_prompts: resolved.is_field_locked(F::LogUserPrompts),
        log_assistant_responses: resolved.is_field_locked(F::LogAssistantResponses),
        log_tool_details: resolved.is_field_locked(F::LogToolDetails),
        log_raw_api_bodies: resolved.is_field_locked(F::LogRawApiBodies),
        log_tool_names: resolved.is_field_locked(F::LogToolNames),
        metric_export_interval_ms: resolved.is_field_locked(F::MetricExportInterval),
        logs_export_interval_ms: resolved.is_field_locked(F::LogsExportInterval),
    };
    TelemetryConfigResponse {
        enabled: resolved.enabled,
        endpoint: resolved.endpoint.clone(),
        protocol: resolved.protocol,
        export_metrics: resolved.export_metrics,
        export_logs: resolved.export_logs,
        has_headers,
        resource_attributes: resolved.resource_attributes.clone(),
        include_account_uuid: resolved.include_account_uuid,
        log_user_prompts: resolved.log_user_prompts,
        log_assistant_responses: resolved.log_assistant_responses,
        log_tool_details: resolved.log_tool_details,
        log_raw_api_bodies: resolved.log_raw_api_bodies,
        log_tool_names: resolved.log_tool_names,
        metric_export_interval_ms: resolved.metric_export_interval_ms,
        logs_export_interval_ms: resolved.logs_export_interval_ms,
        locks,
        any_locked: resolved.any_locked,
        kill_switch: resolved.kill_switch,
    }
}

fn apply_telemetry_update_with(
    user: &mut config::TelemetryConfig,
    update: TelemetryConfigUpdate,
    resolved: &config::ResolvedTelemetry,
) -> Vec<&'static str> {
    use speedwave_runtime::api::telemetry_env::TelemetryField as F;
    let mut rejected: Vec<&'static str> = Vec::new();
    macro_rules! set_field {
        ($name:literal, $field:expr, $present:expr, $unchanged:expr, $assign:expr) => {
            if $present {
                if resolved.is_field_locked($field) {
                    if !$unchanged {
                        rejected.push($name);
                    }
                } else {
                    $assign;
                }
            }
        };
    }
    set_field!(
        "enabled",
        F::Enabled,
        update.enabled.is_some(),
        update.enabled == Some(resolved.enabled),
        user.enabled = update.enabled
    );
    if let Some(e) = update.endpoint {
        set_field!(
            "endpoint",
            F::Endpoint,
            true,
            e == resolved.endpoint,
            user.endpoint = e
        );
    }
    set_field!(
        "protocol",
        F::Protocol,
        update.protocol.is_some(),
        update.protocol == Some(resolved.protocol),
        user.protocol = update.protocol
    );
    set_field!(
        "export_metrics",
        F::ExportMetrics,
        update.export_metrics.is_some(),
        update.export_metrics == Some(resolved.export_metrics),
        user.export_metrics = update.export_metrics
    );
    set_field!(
        "export_logs",
        F::ExportLogs,
        update.export_logs.is_some(),
        update.export_logs == Some(resolved.export_logs),
        user.export_logs = update.export_logs
    );
    if let Some(h) = update.headers {
        set_field!(
            "headers",
            F::Headers,
            true,
            h == resolved.headers,
            user.headers = h
        );
    }
    if let Some(ra) = update.resource_attributes {
        set_field!(
            "resource_attributes",
            F::ResourceAttributes,
            true,
            ra == resolved.resource_attributes,
            user.resource_attributes = ra
        );
    }
    set_field!(
        "include_account_uuid",
        F::IncludeAccountUuid,
        update.include_account_uuid.is_some(),
        update.include_account_uuid == Some(resolved.include_account_uuid),
        user.include_account_uuid = update.include_account_uuid
    );
    set_field!(
        "log_user_prompts",
        F::LogUserPrompts,
        update.log_user_prompts.is_some(),
        update.log_user_prompts == Some(resolved.log_user_prompts),
        user.log_user_prompts = update.log_user_prompts
    );
    set_field!(
        "log_assistant_responses",
        F::LogAssistantResponses,
        update.log_assistant_responses.is_some(),
        update.log_assistant_responses == Some(resolved.log_assistant_responses),
        user.log_assistant_responses = update.log_assistant_responses
    );
    set_field!(
        "log_tool_details",
        F::LogToolDetails,
        update.log_tool_details.is_some(),
        update.log_tool_details == Some(resolved.log_tool_details),
        user.log_tool_details = update.log_tool_details
    );
    set_field!(
        "log_raw_api_bodies",
        F::LogRawApiBodies,
        update.log_raw_api_bodies.is_some(),
        update.log_raw_api_bodies == Some(resolved.log_raw_api_bodies),
        user.log_raw_api_bodies = update.log_raw_api_bodies
    );
    set_field!(
        "log_tool_names",
        F::LogToolNames,
        update.log_tool_names.is_some(),
        update.log_tool_names == Some(resolved.log_tool_names),
        user.log_tool_names = update.log_tool_names
    );
    if let Some(v) = update.metric_export_interval_ms {
        set_field!(
            "metric_export_interval_ms",
            F::MetricExportInterval,
            true,
            v == resolved.metric_export_interval_ms,
            user.metric_export_interval_ms = v
        );
    }
    if let Some(v) = update.logs_export_interval_ms {
        set_field!(
            "logs_export_interval_ms",
            F::LogsExportInterval,
            true,
            v == resolved.logs_export_interval_ms,
            user.logs_export_interval_ms = v
        );
    }
    rejected
}

fn compute_has_headers(
    user: Option<&config::TelemetryConfig>,
    managed: Option<&speedwave_runtime::api::config::ManagedTelemetryConfig>,
) -> bool {
    let non_empty = |h: &String| !h.is_empty();
    user.and_then(|t| t.headers.as_ref()).is_some_and(non_empty)
        || managed
            .and_then(|m| m.headers.as_ref())
            .is_some_and(non_empty)
}

#[tauri::command]
pub fn get_telemetry_config() -> Result<TelemetryConfigResponse, String> {
    let layers = settings::load_telemetry().map_err(|e| e.to_string())?;
    let resolved =
        config::resolve_telemetry(layers.user(), layers.managed()).map_err(|e| e.to_string())?;
    let has_headers = compute_has_headers(layers.user(), layers.managed());
    Ok(build_telemetry_response(&resolved, has_headers))
}

#[tauri::command]
pub fn update_telemetry_config(update: TelemetryConfigUpdate) -> Result<(), String> {
    let layers = settings::load_telemetry().map_err(|e| e.to_string())?;
    let managed = layers.managed();
    let resolved = config::resolve_telemetry(layers.user(), managed).map_err(|e| e.to_string())?;
    crate::settings_edit::edit_machine(|stored| {
        let mut telemetry = stored.telemetry.take().unwrap_or_default();
        telemetry_update_applied(&mut telemetry, update, &resolved, managed)?;
        stored.telemetry = Some(telemetry);
        Ok(())
    })
}

fn telemetry_update_applied(
    telemetry: &mut config::TelemetryConfig,
    update: TelemetryConfigUpdate,
    resolved: &config::ResolvedTelemetry,
    managed: Option<&config::ManagedTelemetryConfig>,
) -> Result<(), String> {
    let rejected = apply_telemetry_update_with(telemetry, update, resolved);
    if rejected.is_empty() {
        config::resolve_telemetry(Some(telemetry), managed)
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        Err(format!(
            "cannot change organization-managed telemetry field(s): {}",
            rejected.join(", ")
        ))
    }
}

#[tauri::command]
pub async fn probe_otlp_endpoint(endpoint: String) -> Result<bool, String> {
    let validated = crate::url_validation::validate_collector_url(
        &endpoint,
        crate::url_validation::PrivatePolicy::AllowLoopback,
    )?;
    let client = crate::http_util::build_hardened_client(None)?;
    match client.head(validated).send().await {
        Ok(_) => Ok(true),
        Err(e) => {
            log::debug!("OTLP collector unreachable: {e}");
            Ok(false)
        }
    }
}

fn build_security_policy_response(
    resolved: &speedwave_runtime::api::pii_policy::ResolvedPiiPolicy,
    raw: Option<&config::PiiPolicyUserConfig>,
    pii_ner_enabled: bool,
) -> SecurityPolicyResponse {
    let custom_policies = raw
        .map(|r| {
            r.custom_policies
                .iter()
                .map(|d| CustomPolicyDto {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    categories: d.categories.clone(),
                    rules: d.rules.clone(),
                    keywords: d.keywords.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    SecurityPolicyResponse {
        enabled_policies: resolved.source.policies.clone(),
        forced_policies: resolved.source.forced.clone(),
        effective_rules: resolved.rules.clone(),
        custom_policies,
        pii_ner_enabled,
    }
}

#[tauri::command]
pub fn get_security_policy(project: String) -> Result<SecurityPolicyResponse, String> {
    let loaded = loaded_project(&project)?;
    let policies_locked = loaded.as_ref().is_some_and(|l| l.pii_policies_locked());
    let policy = loaded.and_then(|l| l.settings.policy);
    security_policy_response(policy.as_ref(), policies_locked)
}

fn loaded_project(project: &str) -> Result<Option<Effective<ProjectSettings>>, String> {
    match settings::load(project) {
        Ok(loaded) => Ok(Some(loaded)),
        Err(SettingsError::UnknownProject(_)) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn security_policy_response(
    policy: Option<&config::PiiPolicyUserConfig>,
    policies_locked: bool,
) -> Result<SecurityPolicyResponse, String> {
    let resolved = speedwave_runtime::api::pii_policy::resolve_pii_policy(policy, policies_locked)?;
    let pii_ner_enabled = speedwave_runtime::api::pii_policy::resolve_pii_ner(policy);
    Ok(build_security_policy_response(
        &resolved,
        policy,
        pii_ner_enabled,
    ))
}

#[tauri::command]
pub fn list_security_policy_templates() -> Result<Vec<SecurityPolicyTemplateInfo>, String> {
    let templates =
        speedwave_runtime::api::pii_policy::builtin_templates().map_err(|e| e.to_string())?;
    Ok(templates
        .iter()
        .map(|t| SecurityPolicyTemplateInfo {
            id: t.id.clone(),
            name: t.name.clone(),
            description: t.description.clone(),
            categories: t.categories.clone(),
        })
        .collect())
}

#[tauri::command]
pub fn list_pii_rules() -> Result<Vec<PiiRuleInfo>, String> {
    let library = speedwave_runtime::api::pii_policy::rule_library().map_err(|e| e.to_string())?;
    Ok(library
        .iter()
        .map(|r| PiiRuleInfo {
            id: r.id.clone(),
            display_name: r.display_name.clone(),
        })
        .collect())
}

fn derive_custom_policy_id(name: &str) -> Result<String, String> {
    let mut id = String::new();
    let mut prev_sep = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep {
            id.push('-');
            prev_sep = true;
        }
    }
    while id.ends_with('-') {
        id.pop();
    }
    if id.is_empty() {
        return Err("policy name must contain at least one letter or digit".to_string());
    }
    if id.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        id = format!("policy-{id}");
    }
    if id.len() > 64 {
        id.truncate(64);
        while id.ends_with('-') {
            id.pop();
        }
    }
    Ok(id)
}

fn derive_own_rule_id(name: &str) -> Result<String, String> {
    let mut id = String::new();
    let mut prev_sep = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_uppercase());
            prev_sep = false;
        } else if !prev_sep {
            id.push('_');
            prev_sep = true;
        }
    }
    while id.ends_with('_') {
        id.pop();
    }
    if id.is_empty() {
        return Err("pattern name must contain at least one letter or digit".to_string());
    }
    if id.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        id = format!("RULE_{id}");
    }
    if id.len() > 64 {
        id.truncate(64);
        while id.ends_with('_') {
            id.pop();
        }
    }
    Ok(id)
}

fn build_pii_policy_user_config(
    update: &SecurityPolicyUpdate,
) -> anyhow::Result<config::PiiPolicyUserConfig> {
    use speedwave_runtime::api::pii_policy;

    let mut policies = update.policies.clone();
    let mut custom_policies = Vec::with_capacity(update.custom_policies.len());
    for input in &update.custom_policies {
        let name = input.name.trim();
        let id = derive_custom_policy_id(name)
            .map_err(|e| anyhow::anyhow!("custom policy \"{name}\": {e}"))?;

        let mut rules = Vec::with_capacity(input.custom_patterns.len());
        for pattern in &input.custom_patterns {
            let pattern_name = pattern.display_name.trim();
            let rule_id = derive_own_rule_id(pattern_name)
                .map_err(|e| anyhow::anyhow!("custom pattern \"{pattern_name}\": {e}"))?;
            rules.push(pii_policy::OwnRuleV3 {
                id: rule_id,
                display_name: pattern_name.to_string(),
                patterns: vec![pattern.pattern.clone()],
                validator: None,
                case_sensitive: !pattern.case_insensitive,
                tokenize: true,
                log: false,
            });
        }

        if input.enabled && !policies.contains(&id) {
            policies.push(id.clone());
        }
        custom_policies.push(config::PiiPolicyDefinition {
            id,
            name: name.to_string(),
            categories: input.categories.clone(),
            rules,
            keywords: input.keywords.clone(),
        });
    }

    let cfg = config::PiiPolicyUserConfig {
        policies,
        custom_policies,
        pii_ner_enabled: Some(update.pii_ner_enabled),
    };
    pii_policy::validate_user_policy_config(&cfg).map_err(|e| anyhow::anyhow!(e))?;
    Ok(cfg)
}

#[tauri::command]
pub fn update_security_policy(update: SecurityPolicyUpdate, project: String) -> Result<(), String> {
    update_security_policy_in(speedwave_runtime::api::consts::data_dir(), update, &project)
}

fn update_security_policy_in(
    data_dir: &std::path::Path,
    update: SecurityPolicyUpdate,
    project: &str,
) -> Result<(), String> {
    let submitted = build_pii_policy_user_config(&update).map_err(|e| e.to_string())?;
    let loaded = settings::load_in(data_dir, project).map_err(|e| e.to_string())?;
    let policies_locked = loaded.pii_policies_locked();
    let forced: &[String] = match &loaded.settings.policy {
        Some(policy) if policies_locked => &policy.policies,
        _ => &[],
    };
    let rejected =
        speedwave_runtime::api::pii_policy::rejected_forced_policies(&submitted.policies, forced);
    if rejected.is_empty() {
        crate::settings_edit::edit_project_in(data_dir, project, |stored| {
            stored.policy = Some(speedwave_runtime::api::pii_policy::policy_to_store(
                submitted,
                stored.policy.as_ref(),
                policies_locked,
            ));
            Ok(())
        })
    } else {
        Err(format!(
            "cannot disable organization-managed security policy: {}",
            rejected.join(", ")
        ))
    }
}

fn apply_set_provider_model(
    project: &mut ProjectSettings,
    provider_id: &str,
    model: &str,
    context_tokens: Option<u32>,
) -> anyhow::Result<()> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return Err(anyhow::anyhow!("model must not be empty"));
    }
    let mut llm = project
        .llm_view()
        .ok_or_else(|| anyhow::anyhow!("provider '{provider_id}' not in config"))?;
    let entry = llm
        .providers
        .iter_mut()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| anyhow::anyhow!("provider '{provider_id}' not in config"))?;
    if entry.kind.is_anthropic() {
        return Err(anyhow::anyhow!(
            "'{provider_id}' is Anthropic - model changes are session-only via /model, not saved"
        ));
    }
    let window = context_tokens.filter(|&n| n > 0);
    if window.is_some() || entry.model.as_deref() != Some(trimmed) {
        entry.context_tokens = window;
    }
    entry.model = Some(trimmed.to_string());
    if llm
        .active
        .as_ref()
        .is_some_and(|a| a.provider_id == provider_id)
    {
        if let Some(active) = llm.active.as_mut() {
            active.model = Some(trimmed.to_string());
        }
    }
    config::sync_llm_legacy_fields(&mut llm);
    project.set_llm_view(&llm);
    Ok(())
}

#[tauri::command]
pub fn set_provider_model(
    project_id: String,
    provider_id: String,
    model: String,
    context_tokens: Option<u32>,
) -> Result<(), String> {
    log::info!(
        "setting provider model project_id={project_id} provider_id={provider_id} context_tokens={context_tokens:?}"
    );
    crate::settings_edit::edit_project(&project_id, |stored| {
        apply_set_provider_model(stored, &provider_id, &model, context_tokens)
            .map_err(|e| e.to_string())
    })
}

#[tauri::command]
pub async fn set_llm_provider_key(
    provider_id: String,
    key: Option<String>,
    project: String,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        let limits = crate::llm_cmd::load_limits()?;
        set_llm_provider_key_then(
            speedwave_runtime::api::consts::data_dir(),
            &provider_id,
            key.as_deref(),
            &project,
            &limits,
            crate::integrations_cmd::restage_container_secrets_now,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

fn set_llm_provider_key_then(
    data_dir: &std::path::Path,
    provider_id: &str,
    key: Option<&str>,
    project: &str,
    limits: &Limits,
    restage: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    set_llm_provider_key_in(data_dir, provider_id, key, project, limits)?;
    Ok(restage(project).err())
}

fn set_llm_provider_key_in(
    data_dir: &std::path::Path,
    provider_id: &str,
    key: Option<&str>,
    project: &str,
    limits: &Limits,
) -> Result<(), String> {
    speedwave_runtime::api::llm_policy::ensure_provider_allowed(limits, provider_id)?;
    log::info!(
        "setting LLM provider key provider_id={provider_id} action={}",
        if key.is_some_and(|k| !k.trim().is_empty()) {
            "write"
        } else {
            "delete"
        }
    );
    crate::settings_edit::edit_project_in(data_dir, project, |stored| {
        let has_key = store_provider_key(data_dir, project, provider_id, key)?;
        mark_provider_key(stored, provider_id, has_key);
        Ok(())
    })
}

fn store_provider_key(
    data_dir: &std::path::Path,
    project: &str,
    provider_id: &str,
    key: Option<&str>,
) -> Result<bool, String> {
    match key.map(str::trim) {
        Some(value) if !value.is_empty() => {
            speedwave_runtime::api::compose::write_llm_provider_key_in(
                data_dir,
                project,
                provider_id,
                value,
            )
            .map_err(|e| e.to_string())?;
            Ok(true)
        }
        _ => {
            speedwave_runtime::api::compose::remove_llm_provider_key_in(
                data_dir,
                project,
                provider_id,
            )
            .map_err(|e| e.to_string())?;
            Ok(false)
        }
    }
}

fn mark_provider_key(stored: &mut ProjectSettings, provider_id: &str, has_key: bool) {
    stored.edit_llm_view(|llm| {
        if let Some(provider) = llm.providers.iter_mut().find(|p| p.id == provider_id) {
            provider.has_api_key = has_key;
        } else {
            log::warn!("provider '{provider_id}' not in config — has_api_key not updated");
        }
    });
}

#[tauri::command]
pub fn clear_active_llm_provider(project: String) -> Result<(), String> {
    log::info!("clearing active LLM provider");
    crate::settings_edit::edit_project(&project, |stored| {
        stored.edit_llm_view(|llm| llm.active = None);
        Ok(())
    })
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;
    use crate::types::{CustomPolicyDtoInput, SecurityPolicyCustomPatternInput};
    use config::{ClaudeOverrides, LlmConfig};
    use speedwave_secret_store::{SecretName, SecretStore};

    #[test]
    fn list_anthropic_models_serves_the_whole_catalog_without_a_1m_row_flag() {
        let models = list_anthropic_models();
        assert_eq!(models, speedwave_runtime::api::defaults::ANTHROPIC_MODELS);

        let json = serde_json::to_value(models).expect("catalog must serialize");
        let fable_json = json
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "claude-fable-5")
            .expect("claude-fable-5 must be present in the JSON payload");
        assert_eq!(fable_json["family"], "Fable 5");
        assert_eq!(fable_json["one_million_context"], "native");
        assert!(fable_json.get("has_1m").is_none());
        assert!(fable_json.get("selectable").is_none());
    }

    fn alpha_settings() -> ProjectSettings {
        ProjectSettings::default()
    }

    fn llm_of(project: &ProjectSettings) -> LlmConfig {
        project.llm_view().unwrap()
    }

    fn claude_with_local_model(model: &str) -> ClaudeOverrides {
        ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(LlmConfig {
                schema_version: Some(config::LLM_SCHEMA_VERSION),
                providers: vec![speedwave_runtime::api::config::LlmProviderEntry {
                    id: "local".to_string(),
                    kind: speedwave_runtime::api::config::LlmProviderKind::Local,
                    base_url: Some("http://localhost:11434".to_string()),
                    model: Some(model.to_string()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                }],
                active: Some(speedwave_runtime::api::config::LlmActive {
                    provider_id: "local".to_string(),
                    model: Some(model.to_string()),
                }),
                ..Default::default()
            }),
        }
    }

    fn local_model_settings(model: &str) -> ProjectSettings {
        ProjectSettings {
            claude: Some(claude_with_local_model(model)),
            ..Default::default()
        }
    }

    #[test]
    fn the_llm_form_reads_key_presence_from_its_own_projects_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        speedwave_runtime::api::compose::write_llm_provider_key_in(
            tmp.path(),
            "beta",
            "local",
            "sk-b",
        )
        .unwrap();
        let stored = local_model_settings("llama-beta");

        let named = llm_config_response(tmp.path(), "beta", &stored, &Limits::default());
        let other = llm_config_response(tmp.path(), "alpha", &stored, &Limits::default());

        assert!(named.llm.providers[0].has_api_key);
        assert!(!other.llm.providers[0].has_api_key);
    }

    #[test]
    fn the_llm_form_of_a_project_without_llm_settings_loads_empty() {
        let tmp = tempfile::tempdir().unwrap();

        let empty = llm_config_response(
            tmp.path(),
            "gamma",
            &ProjectSettings::default(),
            &Limits::default(),
        );

        assert!(empty.llm.providers.is_empty());
        assert!(empty.llm.active.is_none());
    }

    #[test]
    fn the_policy_getter_reports_the_detector_opt_in() {
        let opted_in = config::PiiPolicyUserConfig {
            policies: Vec::new(),
            custom_policies: Vec::new(),
            pii_ner_enabled: Some(true),
        };
        assert!(
            security_policy_response(Some(&opted_in), false)
                .unwrap()
                .pii_ner_enabled
        );
        assert!(
            !security_policy_response(None, false)
                .unwrap()
                .pii_ner_enabled
        );
    }

    #[test]
    fn the_policy_getter_resolves_the_stored_policy() {
        let strict = config::PiiPolicyUserConfig {
            policies: vec!["strict".to_string()],
            custom_policies: Vec::new(),
            pii_ner_enabled: None,
        };

        let with = security_policy_response(Some(&strict), false).unwrap();
        let without = security_policy_response(None, false).unwrap();

        assert!(with.enabled_policies.contains(&"strict".to_string()));
        assert!(!without.enabled_policies.contains(&"strict".to_string()));
    }

    #[test]
    fn a_provider_key_is_written_for_the_named_project_only() {
        let tmp = two_registered_projects();

        set_llm_provider_key_in(
            tmp.path(),
            "openrouter",
            Some("sk-or-typed"),
            "beta",
            &Limits::default(),
        )
        .unwrap();

        let store = SecretStore::open(tmp.path()).unwrap();
        assert!(store
            .read(&SecretName::llm_provider_key("beta", "openrouter").unwrap())
            .unwrap()
            .is_some());
        assert!(store
            .read(&SecretName::llm_provider_key("alpha", "openrouter").unwrap())
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_security_policy_save_lands_in_the_named_project_only() {
        let tmp = two_registered_projects();

        update_security_policy_in(tmp.path(), strict_policy_update(), "beta").unwrap();

        let saved = stored_in(tmp.path(), "beta").policy.unwrap();
        assert_eq!(saved.policies, vec!["strict".to_string()]);
        assert!(stored_in(tmp.path(), "alpha").policy.is_none());
    }

    #[test]
    fn a_security_policy_save_for_an_unregistered_project_is_refused() {
        let tmp = two_registered_projects();

        let err =
            update_security_policy_in(tmp.path(), strict_policy_update(), "nope").unwrap_err();

        assert!(err.contains("nope"), "{err}");
        assert!(stored_in(tmp.path(), "alpha").policy.is_none());
        assert!(stored_in(tmp.path(), "beta").policy.is_none());
    }

    fn two_registered_projects() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["alpha", "beta"] {
            speedwave_runtime::api::settings::register_project_in(
                tmp.path(),
                name,
                &format!("/tmp/{name}"),
            )
            .unwrap();
        }
        tmp
    }

    fn strict_policy_update() -> SecurityPolicyUpdate {
        SecurityPolicyUpdate {
            policies: vec!["strict".to_string()],
            custom_policies: Vec::new(),
            pii_ner_enabled: false,
        }
    }

    fn stored_in(data_dir: &std::path::Path, project: &str) -> ProjectSettings {
        settings::load_in(data_dir, project).unwrap().settings
    }

    fn provider_key_exists(data_dir: &std::path::Path, project: &str, provider: &str) -> bool {
        speedwave_secret_store::secret_exists_in(
            data_dir,
            &SecretName::llm_provider_key(project, provider).unwrap(),
        )
    }

    #[test]
    fn a_provider_key_is_written_encrypted_and_flagged() {
        let tmp = tempfile::tempdir().unwrap();
        let mut stored = local_model_settings("llama");

        let has_key = store_provider_key(tmp.path(), "alpha", "local", Some("sk-local")).unwrap();
        mark_provider_key(&mut stored, "local", has_key);

        assert!(has_key);
        assert!(provider_key_exists(tmp.path(), "alpha", "local"));
        let secret = SecretStore::open(tmp.path())
            .unwrap()
            .read(&SecretName::llm_provider_key("alpha", "local").unwrap())
            .unwrap();
        assert_eq!(secret.as_deref().map(String::as_str), Some("sk-local"));
        assert!(
            crate::types::test_support::files_containing(tmp.path(), "sk-local").is_empty(),
            "the provider key must not appear in any plaintext file"
        );
        assert!(llm_of(&stored).providers[0].has_api_key);
    }

    #[test]
    fn deleting_a_provider_key_removes_it_and_clears_the_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let mut stored = local_model_settings("llama");
        store_provider_key(tmp.path(), "alpha", "local", Some("sk-local")).unwrap();
        mark_provider_key(&mut stored, "local", true);

        let has_key = store_provider_key(tmp.path(), "alpha", "local", None).unwrap();
        mark_provider_key(&mut stored, "local", has_key);

        assert!(!has_key);
        assert!(!provider_key_exists(tmp.path(), "alpha", "local"));
        assert!(!llm_of(&stored).providers[0].has_api_key);
    }

    fn anthropic_entry_with_model(model: &str) -> config::LlmProviderEntry {
        config::LlmProviderEntry {
            id: "anthropic".to_string(),
            kind: config::LlmProviderKind::AnthropicOauth,
            base_url: None,
            model: Some(model.to_string()),
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    const MANAGED_REFUSAL: &str = "LLM providers are managed by your organization.";

    fn openrouter_entry() -> config::LlmProviderEntry {
        config::LlmProviderEntry {
            id: "openrouter".to_string(),
            kind: config::LlmProviderKind::OpenRouter,
            base_url: None,
            model: Some("vendor/model".to_string()),
            has_api_key: true,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn active_provider(id: &str) -> config::LlmActive {
        config::LlmActive {
            provider_id: id.to_string(),
            model: None,
        }
    }

    fn stored_with_providers(active: &str) -> ProjectSettings {
        ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(LlmConfig {
                    schema_version: Some(config::LLM_SCHEMA_VERSION),
                    providers: vec![
                        anthropic_entry_with_model("claude-opus-4-6"),
                        openrouter_entry(),
                    ],
                    active: Some(active_provider(active)),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        }
    }

    fn provider_ids(llm: &LlmConfig) -> Vec<&str> {
        llm.providers.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn under_the_policy_the_llm_form_gets_the_restricted_config_and_the_managed_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let stored = stored_with_providers("openrouter");
        let policy = crate::llm_cmd::test_support::llm_egress_policy();

        let resp = llm_config_response(tmp.path(), "alpha", &stored, &policy);

        assert_eq!(provider_ids(&resp.llm), vec!["anthropic"]);
        assert!(resp.llm.active.is_none());
        assert_eq!(
            serde_json::to_value(&resp).unwrap()["managed_by_policy"],
            true
        );
    }

    #[test]
    fn without_the_policy_the_llm_form_keeps_every_provider_and_omits_the_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let stored = stored_with_providers("openrouter");

        let resp = llm_config_response(tmp.path(), "alpha", &stored, &Limits::default());

        assert_eq!(provider_ids(&resp.llm), vec!["anthropic", "openrouter"]);
        assert!(serde_json::to_value(&resp)
            .unwrap()
            .get("managed_by_policy")
            .is_none());
    }

    #[test]
    fn under_the_policy_a_non_anthropic_provider_key_is_refused_and_not_written() {
        let tmp = tempfile::tempdir().unwrap();
        let policy = crate::llm_cmd::test_support::llm_egress_policy();

        let err =
            set_llm_provider_key_in(tmp.path(), "openrouter", Some("sk-or-x"), "alpha", &policy)
                .unwrap_err();

        assert_eq!(err, MANAGED_REFUSAL);
        assert!(!provider_key_exists(tmp.path(), "alpha", "openrouter"));
    }

    #[test]
    fn under_the_policy_the_model_selector_has_no_active_provider_for_a_stored_openrouter() {
        let mut stored = ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(LlmConfig {
                    schema_version: Some(config::LLM_SCHEMA_VERSION),
                    providers: vec![openrouter_entry()],
                    active: Some(active_provider("openrouter")),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let policy = crate::llm_cmd::test_support::llm_egress_policy();
        assert!(active_provider_summary_from(&stored).is_ok());

        speedwave_runtime::api::llm_policy::restrict_settings(&mut stored, &policy);

        assert!(active_provider_summary_from(&stored).is_err());
    }

    fn v2_entry(
        id: &str,
        kind: speedwave_runtime::api::config::LlmProviderKind,
        base_url: Option<&str>,
    ) -> speedwave_runtime::api::config::LlmProviderEntry {
        speedwave_runtime::api::config::LlmProviderEntry {
            id: id.to_string(),
            kind,
            base_url: base_url.map(str::to_string),
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn cfg_with_providers(
        active_provider_id: &str,
        active_model: Option<&str>,
        providers: Vec<speedwave_runtime::api::config::LlmProviderEntry>,
    ) -> ProjectSettings {
        ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(LlmConfig {
                    schema_version: Some(speedwave_runtime::api::config::LLM_SCHEMA_VERSION),
                    providers,
                    active: Some(speedwave_runtime::api::config::LlmActive {
                        provider_id: active_provider_id.to_string(),
                        model: active_model.map(str::to_string),
                    }),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn apply_set_provider_model_happy_path_sets_entry_and_syncs_active() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "openrouter",
            Some("anthropic/claude-sonnet-4-6"),
            vec![v2_entry("openrouter", K::OpenRouter, None)],
        );
        apply_set_provider_model(&mut cfg, "openrouter", "anthropic/claude-opus-4-8", None)
            .unwrap();
        let llm = llm_of(&cfg);
        let entry = llm.providers.iter().find(|p| p.id == "openrouter").unwrap();
        assert_eq!(entry.model.as_deref(), Some("anthropic/claude-opus-4-8"));
        assert_eq!(
            llm.active.as_ref().unwrap().model.as_deref(),
            Some("anthropic/claude-opus-4-8"),
            "active pointer must follow the entry it points at"
        );
    }

    #[test]
    fn apply_set_provider_model_unknown_provider_id_errors() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "openrouter",
            None,
            vec![v2_entry("openrouter", K::OpenRouter, None)],
        );
        let err = apply_set_provider_model(&mut cfg, "ghost", "some-model", None).unwrap_err();
        assert!(err.to_string().contains("ghost"), "got: {err}");
    }

    #[test]
    fn apply_set_provider_model_rejects_anthropic_provider() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "anthropic",
            None,
            vec![v2_entry("anthropic", K::AnthropicOauth, None)],
        );
        let err =
            apply_set_provider_model(&mut cfg, "anthropic", "claude-opus-4-8", None).unwrap_err();
        assert!(err.to_string().contains("session-only"), "got: {err}");
    }

    #[test]
    fn apply_set_provider_model_rejects_empty_model() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "local",
            None,
            vec![v2_entry("local", K::Local, Some("http://127.0.0.1:11434"))],
        );
        let err = apply_set_provider_model(&mut cfg, "local", "   ", None).unwrap_err();
        assert!(err.to_string().contains("model"), "got: {err}");
    }

    #[test]
    fn apply_set_provider_model_rejects_anthropic_provider_regardless_of_model_shape() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "anthropic",
            None,
            vec![v2_entry("anthropic", K::AnthropicOauth, None)],
        );
        let err =
            apply_set_provider_model(&mut cfg, "anthropic", "openrouter/x", None).unwrap_err();
        assert!(err.to_string().contains("session-only"), "got: {err}");
    }

    #[test]
    fn apply_set_provider_model_does_not_sync_active_when_pointer_targets_other_provider() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "anthropic",
            None,
            vec![
                v2_entry("anthropic", K::AnthropicOauth, None),
                v2_entry("local", K::Local, Some("http://127.0.0.1:11434")),
            ],
        );
        apply_set_provider_model(&mut cfg, "local", "llama3.3", None).unwrap();
        let llm = llm_of(&cfg);
        assert_eq!(
            llm.active.as_ref().unwrap().provider_id,
            "anthropic",
            "active still points at anthropic, unaffected by the local entry write"
        );
        assert_eq!(
            llm.providers
                .iter()
                .find(|p| p.id == "local")
                .unwrap()
                .model
                .as_deref(),
            Some("llama3.3")
        );
    }

    #[test]
    fn apply_set_provider_model_sequential_calls_last_write_wins() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "local",
            Some("llama3.3"),
            vec![v2_entry("local", K::Local, Some("http://127.0.0.1:11434"))],
        );
        apply_set_provider_model(&mut cfg, "local", "mixtral", None).unwrap();
        apply_set_provider_model(&mut cfg, "local", "llama4", None).unwrap();
        let llm = llm_of(&cfg);
        assert_eq!(
            llm.providers
                .iter()
                .find(|p| p.id == "local")
                .unwrap()
                .model
                .as_deref(),
            Some("llama4"),
            "the later call must win"
        );
        assert_eq!(
            llm.active.as_ref().unwrap().model.as_deref(),
            Some("llama4")
        );
    }

    #[test]
    fn a_picked_model_persists_on_the_entry() {
        let mut stored = local_model_settings("llama-old");

        apply_set_provider_model(&mut stored, "local", "llama-new", None).unwrap();

        let entry = &llm_of(&stored).providers[0];
        assert_eq!(entry.model.as_deref(), Some("llama-new"));
    }

    #[test]
    fn a_picked_model_syncs_legacy_flat_fields() {
        let mut stored = local_model_settings("llama-old");

        apply_set_provider_model(&mut stored, "local", "llama-new", None).unwrap();

        let llm = llm_of(&stored);
        assert_eq!(
            llm.provider.as_deref(),
            Some("local"),
            "legacy flat provider field must be synced from the new active entry"
        );
        assert_eq!(
            llm.model.as_deref(),
            Some("llama-new"),
            "legacy flat model field must be synced from the new active entry"
        );
    }

    #[test]
    fn apply_set_provider_model_whitespace_only_model_is_rejected_like_empty() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "local",
            None,
            vec![v2_entry("local", K::Local, Some("http://127.0.0.1:11434"))],
        );
        let err = apply_set_provider_model(&mut cfg, "local", "   \t  ", None).unwrap_err();
        assert!(err.to_string().contains("model"), "got: {err}");
    }

    #[test]
    fn active_provider_summary_reflects_effective_active_model() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let cfg = ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(LlmConfig {
                    schema_version: Some(config::LLM_SCHEMA_VERSION),
                    providers: vec![config::LlmProviderEntry {
                        id: "my-ollama".to_string(),
                        kind: K::Local,
                        base_url: Some("http://host.docker.internal:11434".to_string()),
                        model: Some("my-ollama/llama3.3".to_string()),
                        has_api_key: false,
                        context_tokens: None,
                        has_custom_headers: false,
                    }],
                    active: Some(config::LlmActive {
                        provider_id: "my-ollama".to_string(),
                        model: Some("my-ollama/llama3.3".to_string()),
                    }),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };

        let summary = active_provider_summary_from(&cfg).unwrap();
        assert_eq!(summary.provider_id, "my-ollama");
        assert_eq!(summary.kind, K::Local);
        assert_eq!(
            summary.model.as_deref(),
            Some("my-ollama/llama3.3"),
            "effective_active_model returns the entry model (provenance)"
        );
        assert_eq!(
            summary.base_url.as_deref(),
            Some("http://host.docker.internal:11434"),
            "local discovery needs the entry's base_url, not the provider_id"
        );
        assert_eq!(
            summary.effort_levels,
            speedwave_runtime::api::defaults::EFFORT_LEVELS,
            "a routed model takes every effort level Speedwave can pin"
        );
    }

    #[test]
    fn active_provider_summary_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/llm.ts");
        let body = ts
            .split("export interface ActiveProviderSummary {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("ActiveProviderSummary interface in models/llm.ts");
        let ts_fields: std::collections::BTreeSet<&str> = body
            .lines()
            .filter_map(|line| line.trim().split(':').next())
            .map(|name| name.trim_end_matches('?'))
            .filter(|name| !name.is_empty())
            .collect();
        let summary = ActiveProviderSummary {
            provider_id: "p".to_string(),
            kind: config::LlmProviderKind::Local,
            model: None,
            base_url: None,
            effort_levels: speedwave_runtime::api::defaults::EFFORT_LEVELS,
        };
        let json = serde_json::to_value(&summary).unwrap();
        let rust_fields: std::collections::BTreeSet<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(ts_fields, rust_fields);
    }

    #[test]
    fn model_selector_takes_the_slider_order_from_the_summary_not_from_a_level_count() {
        let ts = include_str!(
            "../../src/src/app/chat/composer/model-selector/model-selector.component.ts"
        );
        assert!(
            !ts.contains("length === 5"),
            "the slider order comes from EFFORT_LEVELS via ActiveProviderSummary.effort_levels"
        );
        assert!(ts.contains("summary()?.effort_levels"));
    }

    #[test]
    fn active_provider_summary_none_when_unconfigured() {
        let cfg = alpha_settings();

        let err = active_provider_summary_from(&cfg).unwrap_err();
        assert!(err.contains("no active provider"), "got: {err}");
    }

    fn local_entry_with(
        model: &str,
        window: Option<u32>,
    ) -> speedwave_runtime::api::config::LlmProviderEntry {
        let mut entry = v2_entry(
            "local",
            speedwave_runtime::api::config::LlmProviderKind::Local,
            Some("https://litellm.example"),
        );
        entry.model = Some(model.to_string());
        entry.context_tokens = window;
        entry
    }

    fn local_window(cfg: &ProjectSettings) -> Option<u32> {
        llm_of(cfg).providers[0].context_tokens
    }

    #[test]
    fn a_picked_model_saves_its_window() {
        let mut cfg = cfg_with_providers(
            "local",
            Some("qwen3.8-27b"),
            vec![local_entry_with("qwen3.8-27b", None)],
        );
        apply_set_provider_model(&mut cfg, "local", "gemma-4-26b-a4b", Some(262_144)).unwrap();
        assert_eq!(local_window(&cfg), Some(262_144));
    }

    #[test]
    fn a_picked_model_without_a_known_window_drops_the_previous_models_window() {
        let mut cfg = cfg_with_providers(
            "local",
            Some("gemma-4-26b-a4b"),
            vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))],
        );
        apply_set_provider_model(&mut cfg, "local", "qwen3-coder-30b", None).unwrap();
        assert_eq!(local_window(&cfg), None);

        let mut zero = cfg_with_providers(
            "local",
            Some("gemma-4-26b-a4b"),
            vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))],
        );
        apply_set_provider_model(&mut zero, "local", "qwen3-coder-30b", Some(0)).unwrap();
        assert_eq!(local_window(&zero), None, "a zero window reads as unknown");
    }

    #[test]
    fn re_picking_the_same_model_without_a_window_keeps_its_window() {
        let mut cfg = cfg_with_providers(
            "local",
            Some("gemma-4-26b-a4b"),
            vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))],
        );
        apply_set_provider_model(&mut cfg, "local", "gemma-4-26b-a4b", None).unwrap();
        assert_eq!(local_window(&cfg), Some(262_144));
    }

    #[test]
    fn a_picked_window_reaches_the_entry_and_the_active_legacy_field() {
        let mut stored = local_model_settings("llama-old");

        apply_set_provider_model(&mut stored, "local", "gemma-4-26b-a4b", Some(262_144)).unwrap();

        let llm = llm_of(&stored);
        let entry = llm.providers.iter().find(|p| p.id == "local").unwrap();
        assert_eq!(entry.context_tokens, Some(262_144));
        assert_eq!(llm.context_tokens, Some(262_144));
    }

    #[test]
    fn get_default_base_url_returns_ollama_url() {
        let result = get_default_base_url("ollama".to_string()).unwrap();
        assert_eq!(
            result,
            Some("http://host.docker.internal:11434".to_string())
        );
    }

    #[test]
    fn get_default_base_url_returns_lmstudio_url() {
        let result = get_default_base_url("lmstudio".to_string()).unwrap();
        assert_eq!(result, Some("http://host.docker.internal:1234".to_string()));
    }

    #[test]
    fn get_default_base_url_returns_llamacpp_url() {
        let result = get_default_base_url("llamacpp".to_string()).unwrap();
        assert_eq!(result, Some("http://host.docker.internal:8080".to_string()));
    }

    #[test]
    fn get_default_base_url_returns_none_for_anthropic() {
        let result = get_default_base_url("anthropic".to_string()).unwrap();
        assert_eq!(result, None);
    }

    #[test]
    fn get_default_base_url_returns_none_for_unknown_provider() {
        let result = get_default_base_url("openai".to_string()).unwrap();
        assert_eq!(result, None);
    }

    #[test]
    fn get_openrouter_default_model_returns_the_consts_ssot() {
        assert_eq!(
            get_openrouter_default_model(),
            speedwave_runtime::api::consts::OPENROUTER_DEFAULT_MODEL
        );
    }

    use speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder;

    #[test]
    fn build_script_hashes_the_staged_context_through_the_ssot_resolver() {
        let source = include_str!("../build.rs");
        assert!(
            source.contains("bundle::hash_inputs_resolvable(&build_context)"),
            "the hash root must be decided by bundle::hash_inputs_resolvable"
        );
        assert!(
            !source.contains(".join(input).exists()"),
            "a direct-path existence check misses the vendored containers/ layout and hashes \
             the repo root while the image builds from the staged tree"
        );
    }

    #[test]
    fn check_containers_running_checks_compose_file_before_compose_ps() {
        let source = include_str!("containers_cmd.rs");
        let fn_start = source
            .find("pub async fn check_containers_running(")
            .expect("check_containers_running must exist");
        let body = &source[fn_start..];
        let exists_pos = body
            .find("project_has_compose_file(&project)")
            .expect("check_containers_running must probe compose.yml via the runtime SSOT helper");
        let ps_pos = body
            .find("rt.compose_ps(&project)")
            .expect("check_containers_running must call compose_ps");
        assert!(
            exists_pos < ps_pos,
            "compose.yml existence check must precede compose_ps"
        );
    }

    #[test]
    fn ensure_images_ready_passes_through_when_ready() {
        let result = ensure_images_ready();
        assert!(result.is_ok());
    }

    #[test]
    fn test_run_system_check_calls_check_os_warnings() {
        let source = include_str!("containers_cmd.rs");
        let fn_start = source
            .find("pub async fn run_system_check()")
            .expect("run_system_check function must exist");
        let fn_body = &source[fn_start..];
        assert!(
            fn_body.contains("check_os_warnings"),
            "run_system_check must call check_os_warnings()"
        );
    }

    #[test]
    fn validate_api_key_accepts_normal_value() {
        let r = super::validate_api_key("sk-test-abcdef0123").unwrap();
        assert_eq!(r, "sk-test-abcdef0123");
    }

    #[test]
    fn validate_api_key_strips_bearer_prefix() {
        let r = super::validate_api_key("Bearer sk-test").unwrap();
        assert_eq!(r, "sk-test", "leading 'Bearer ' must be stripped");
    }

    #[test]
    fn validate_api_key_strips_bearer_case_insensitive() {
        let r = super::validate_api_key("bearer sk-x").unwrap();
        assert_eq!(r, "sk-x");
        let r = super::validate_api_key("BEARER sk-y").unwrap();
        assert_eq!(r, "sk-y");
    }

    #[test]
    fn validate_api_key_trims_whitespace() {
        let r = super::validate_api_key("  sk-trim  ").unwrap();
        assert_eq!(r, "sk-trim");
    }

    #[test]
    fn validate_api_key_rejects_newline() {
        assert!(super::validate_api_key("sk-test\nfoo").is_err());
        assert!(super::validate_api_key("sk-test\rfoo").is_err());
    }

    #[test]
    fn validate_api_key_rejects_bearer_prefix_with_no_token() {
        let err = super::validate_api_key("Bearer ").unwrap_err();
        assert!(
            err.contains("'Bearer '"),
            "error must mention the Bearer prefix: {err}"
        );
        assert!(super::validate_api_key("bearer  ").is_err());
        assert!(super::validate_api_key("BEARER  \t").is_err());
    }

    #[test]
    fn validate_api_key_empty_input_returns_empty_string() {
        assert_eq!(super::validate_api_key("").unwrap(), "");
        assert_eq!(super::validate_api_key("   ").unwrap(), "");
    }

    #[test]
    fn validate_api_key_rejects_oversize() {
        let oversize = "x".repeat(64 * 1024 + 1);
        assert!(super::validate_api_key(&oversize).is_err());
    }

    #[test]
    fn validate_api_key_accepts_at_size_limit() {
        let at_limit = "x".repeat(64 * 1024);
        assert!(super::validate_api_key(&at_limit).is_ok());
    }

    #[test]
    fn validate_custom_headers_accepts_multiline() {
        let r = super::validate_custom_headers("X-Foo: bar\nX-Baz: qux").unwrap();
        assert!(r.contains("X-Foo"));
        assert!(r.contains("X-Baz"));
    }

    #[test]
    fn validate_custom_headers_accepts_empty_lines() {
        super::validate_custom_headers("X-Foo: bar\n\nX-Baz: qux").unwrap();
    }

    #[test]
    fn validate_custom_headers_rejects_authorization() {
        let err = super::validate_custom_headers("Authorization: Bearer x").unwrap_err();
        assert!(
            err.to_lowercase().contains("authorization"),
            "error must mention forbidden header: {err}"
        );
    }

    #[test]
    fn validate_custom_headers_rejects_cookie() {
        assert!(super::validate_custom_headers("Cookie: sid=abc").is_err());
    }

    #[test]
    fn validate_custom_headers_rejects_host() {
        assert!(super::validate_custom_headers("Host: evil.com").is_err());
    }

    #[test]
    fn validate_custom_headers_rejects_carriage_return() {
        assert!(super::validate_custom_headers("X-Foo: bar\r\nX-Evil: yes").is_err());
    }

    #[test]
    fn validate_custom_headers_rejects_missing_colon() {
        assert!(super::validate_custom_headers("X-Foo bar").is_err());
    }

    #[test]
    fn validate_custom_headers_rejects_empty_value() {
        assert!(super::validate_custom_headers("X-Foo:").is_err());
        assert!(super::validate_custom_headers("X-Foo:    ").is_err());
    }

    #[test]
    fn validate_custom_headers_rejects_invalid_name_chars() {
        assert!(super::validate_custom_headers("X Foo: bar").is_err());
        assert!(super::validate_custom_headers("X(Foo): bar").is_err());
        assert!(super::validate_custom_headers("X@Foo: bar").is_err());
    }

    #[test]
    fn validate_custom_headers_accepts_full_rfc7230_token_chars() {
        super::validate_custom_headers("X_Trace_Id: abc").unwrap();
        super::validate_custom_headers("X.Trace-Id: abc").unwrap();
        super::validate_custom_headers("X-Custom!Header: abc").unwrap();
    }

    #[test]
    fn validate_custom_headers_rejects_oversize() {
        let oversize = format!("X-A: {}", "x".repeat(16 * 1024));
        assert!(super::validate_custom_headers(&oversize).is_err());
    }

    use std::cell::RefCell;

    fn ok_check(_: &str) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn remove_project_core_happy_path() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let removed = RefCell::new(Vec::<String>::new());
        let result = remove_project_core(
            "alpha",
            &rt,
            &ok_check,
            &|_| {},
            &|n| {
                removed.borrow_mut().push(n.to_string());
                Ok(())
            },
            &|| {},
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(handles.ensure_ready_count(), 1);
        assert_eq!(handles.down_projects(), vec!["alpha"]);
        let (reference_rt, reference_handles) = MockRuntimeBuilder::new().build();
        reference_rt.remove_egress_less_networks("alpha").unwrap();
        let expected = reference_handles.removed_networks();
        assert!(!expected.is_empty());
        assert_eq!(handles.removed_networks(), expected);
        assert_eq!(*removed.borrow(), vec!["alpha"]);
    }

    #[test]
    fn a_removed_project_stops_its_bridges_before_and_after_it_is_removed_and_loses_their_state_between(
    ) {
        let calls = RefCell::new(Vec::<&str>::new());

        let result = remove_project_and_bridge_state(
            "alpha",
            &|_| calls.borrow_mut().push("stop"),
            &|_| {
                calls.borrow_mut().push("remove");
                Ok(())
            },
            &|_| {
                calls.borrow_mut().push("state");
                Ok(())
            },
        );

        assert!(result.is_ok());
        assert_eq!(*calls.borrow(), ["stop", "remove", "state", "stop"]);
    }

    #[test]
    fn a_bridge_state_that_stays_does_not_fail_the_removal_of_the_project() {
        let result = remove_project_and_bridge_state("alpha", &|_| {}, &|_| Ok(()), &|_| {
            Err(anyhow::anyhow!(
                "1 bridge state directories could not be removed"
            ))
        });

        assert_eq!(result, Ok(()));
    }

    #[test]
    fn a_project_that_stays_keeps_its_bridge_state() {
        let state_calls = RefCell::new(0u32);

        let result = remove_project_and_bridge_state(
            "alpha",
            &|_| {},
            &|_| Err("registry locked".to_string()),
            &|_| {
                *state_calls.borrow_mut() += 1;
                Ok(())
            },
        );

        assert_eq!(result, Err("registry locked".to_string()));
        assert_eq!(*state_calls.borrow(), 0);
    }

    #[test]
    fn remove_project_core_network_removal_failure_keeps_the_project() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_remove_network_error("network is in use by container \"abc\"")
            .build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core(
            "alpha",
            &rt,
            &ok_check,
            &|_| {},
            &|_| {
                *remove_calls.borrow_mut() += 1;
                Ok(())
            },
            &|| {},
        );
        let err = result.unwrap_err();
        assert!(
            err.contains("Failed to remove the networks of 'alpha'") && err.contains("in use"),
            "{err}"
        );
        assert_eq!(handles.down_projects(), vec!["alpha"]);
        assert_eq!(
            *remove_calls.borrow(),
            0,
            "a project whose network is left behind must stay registered"
        );
    }

    #[test]
    fn remove_project_core_starts_a_stopped_engine_before_teardown() {
        let (rt, handles) = MockRuntimeBuilder::new().with_is_available(false).build();
        let removed = RefCell::new(Vec::<String>::new());
        let result = remove_project_core(
            "alpha",
            &rt,
            &ok_check,
            &|_| {},
            &|n| {
                removed.borrow_mut().push(n.to_string());
                Ok(())
            },
            &|| {},
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(handles.ensure_ready_count(), 1);
        assert_eq!(handles.down_projects(), vec!["alpha"]);
        assert_eq!(*removed.borrow(), vec!["alpha"]);
    }

    #[test]
    fn a_healthy_container_is_probed_while_a_project_change_runs() {
        let (rt, handles) = MockRuntimeBuilder::new().build();

        let probed =
            ensure_exec_healthy_holding(&rt, "alpha", "speedwave-alpha-claude", change_in_progress);

        assert!(probed.is_ok(), "{probed:?}");
        assert!(handles.down_projects().is_empty());
        assert!(!handles.was_recreated());
    }

    #[test]
    fn an_exec_recovery_is_refused_while_a_project_change_runs() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("cannot exec in a stopped state")
            .build();

        let refused =
            ensure_exec_healthy_holding(&rt, "alpha", "speedwave-alpha-claude", change_in_progress)
                .unwrap_err();

        assert!(
            refused
                .to_string()
                .contains("project change is in progress"),
            "{refused}"
        );
        assert!(!handles.was_recreated());
    }

    fn steps_of_an_apply(
        rt: &speedwave_runtime::api::runtime::LockedRuntime,
        intent: settings::Intent,
        hold: fn(&str) -> Result<(), String>,
        prepare: fn(&str) -> Result<(), String>,
    ) -> (Vec<&'static str>, Result<(), settings::ApplyError>) {
        let steps = RefCell::new(Vec::new());
        let applied = apply_holding(
            rt,
            "alpha",
            &intent,
            |project| {
                steps.borrow_mut().push("hold");
                hold(project)
            },
            |project| {
                steps.borrow_mut().push("prepare");
                prepare(project)
            },
            |_| steps.borrow_mut().push("bridges"),
            || {
                steps.borrow_mut().push("apply");
                Ok(())
            },
        );
        (steps.into_inner(), applied)
    }

    #[test]
    fn an_apply_is_refused_while_a_project_change_runs() {
        let (rt, handles) = MockRuntimeBuilder::new().build();

        let (steps, refused) =
            steps_of_an_apply(&rt, settings::Intent::Start, change_in_progress, ok_check);

        let refused = refused.unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("project change is in progress"),
            "{refused}"
        );
        assert_eq!(steps, vec!["hold"]);
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn an_apply_that_cannot_be_prepared_starts_no_bridge_and_applies_nothing() {
        let (rt, _handles) = MockRuntimeBuilder::new().build();

        let (steps, refused) = steps_of_an_apply(&rt, settings::Intent::Start, ok_check, |_| {
            Err("the secret store has no key".to_string())
        });

        let refused = refused.unwrap_err();
        assert!(refused.to_string().contains("no key"), "{refused}");
        assert_eq!(steps, vec!["hold", "prepare"]);
    }

    #[test]
    fn an_apply_that_starts_a_stack_starts_its_bridges_while_it_holds_the_project() {
        let (steps, applied) = steps_of_an_apply(
            &stopped_stack(),
            settings::Intent::Start,
            ok_check,
            ok_check,
        );

        assert!(applied.is_ok());
        assert_eq!(steps, vec!["hold", "prepare", "bridges", "apply"]);
    }

    #[test]
    fn a_converge_of_a_running_stack_starts_its_bridges_while_it_holds_the_project() {
        let (rt, _handles) = MockRuntimeBuilder::new().build();

        let (steps, applied) =
            steps_of_an_apply(&rt, settings::Intent::Converge, ok_check, ok_check);

        assert!(applied.is_ok());
        assert_eq!(steps, vec!["hold", "prepare", "bridges", "apply"]);
    }

    #[test]
    fn a_converge_of_a_stopped_stack_applies_without_starting_a_bridge() {
        let (steps, applied) = steps_of_an_apply(
            &stopped_stack(),
            settings::Intent::Converge,
            ok_check,
            ok_check,
        );

        assert!(applied.is_ok());
        assert_eq!(steps, vec!["hold", "prepare", "apply"]);
    }

    fn projects_whose_bridges_start(
        rt: &speedwave_runtime::api::runtime::LockedRuntime,
        intent: settings::Intent,
    ) -> Vec<String> {
        let started = RefCell::new(Vec::new());
        start_bridges_with_stack(rt, "alpha", &intent, |project| {
            started.borrow_mut().push(project.to_string());
        });
        started.into_inner()
    }

    fn stopped_stack() -> speedwave_runtime::api::runtime::LockedRuntime {
        MockRuntimeBuilder::new()
            .push_exec_piped_failure("no such container")
            .build()
            .0
    }

    #[test]
    fn converging_a_stopped_stack_starts_no_bridge() {
        let started = projects_whose_bridges_start(&stopped_stack(), settings::Intent::Converge);

        assert!(started.is_empty(), "{started:?}");
    }

    #[test]
    fn applying_selected_services_of_a_stopped_stack_starts_no_bridge() {
        let started = projects_whose_bridges_start(
            &stopped_stack(),
            settings::Intent::Selected(vec!["mcp-hub".to_string()]),
        );

        assert!(started.is_empty(), "{started:?}");
    }

    #[test]
    fn converging_a_running_stack_starts_its_bridges() {
        let (rt, _handles) = MockRuntimeBuilder::new().build();

        let started = projects_whose_bridges_start(&rt, settings::Intent::Converge);

        assert_eq!(started, vec!["alpha"]);
    }

    #[test]
    fn every_intent_that_starts_a_stopped_stack_starts_its_bridges() {
        for intent in [
            settings::Intent::Start,
            settings::Intent::Recreate,
            settings::Intent::Service("claude".to_string()),
        ] {
            let started = projects_whose_bridges_start(&stopped_stack(), intent.clone());

            assert_eq!(started, vec!["alpha"], "{intent:?}");
        }
    }

    fn change_in_progress(_: &str) -> Result<(), String> {
        Err("A project change is in progress. Try again when it has finished.".to_string())
    }

    #[test]
    fn remove_project_core_unready_engine_keeps_the_project() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_ensure_ready_error(
                "Lima VM 'speedwave' not found. Run Speedwave.app setup wizard to create it.",
            )
            .build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core(
            "alpha",
            &rt,
            &ok_check,
            &|_| {},
            &|_| {
                *remove_calls.borrow_mut() += 1;
                Ok(())
            },
            &|| {},
        );
        let err = result.unwrap_err();
        assert!(
            err.contains("Failed to start the container engine to clean up 'alpha'")
                && err.contains("not found"),
            "expected user-facing engine-start error, got: {err}"
        );
        assert!(handles.down_projects().is_empty());
        assert_eq!(
            *remove_calls.borrow(),
            0,
            "config wipe must not run when the teardown is impossible"
        );
    }

    #[test]
    fn remove_project_core_rejects_before_touching_the_engine_or_the_tabs() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let remove_calls = RefCell::new(0u32);
        let closed_tabs = RefCell::new(Vec::<String>::new());
        let result = remove_project_core(
            "alpha",
            &rt,
            &|n| Err(format!("Project '{n}' not found")),
            &|n| closed_tabs.borrow_mut().push(n.to_string()),
            &|_| {
                *remove_calls.borrow_mut() += 1;
                Ok(())
            },
            &|| {},
        );
        assert_eq!(result.unwrap_err(), "Project 'alpha' not found");
        assert_eq!(handles.ensure_ready_count(), 0);
        assert!(handles.down_projects().is_empty());
        assert!(closed_tabs.borrow().is_empty());
        assert_eq!(*remove_calls.borrow(), 0);
    }

    #[test]
    fn remove_project_core_closes_tabs_then_stops_the_stack_then_removes_then_syncs_the_browser() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let events = RefCell::new(Vec::<String>::new());
        let result = remove_project_core(
            "alpha",
            &rt,
            &ok_check,
            &|n| {
                assert!(handles.down_projects().is_empty());
                events.borrow_mut().push(format!("close tabs of {n}"));
            },
            &|n| {
                events.borrow_mut().push(format!("remove {n}"));
                Ok(())
            },
            &|| events.borrow_mut().push("sync the browser".to_string()),
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            *events.borrow(),
            vec!["close tabs of alpha", "remove alpha", "sync the browser"]
        );
        assert_eq!(handles.down_projects(), vec!["alpha"]);
    }

    #[test]
    fn remove_project_core_compose_down_failure_aborts_remove() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_fail_on_down(&["alpha"])
            .build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core(
            "alpha",
            &rt,
            &ok_check,
            &|_| {},
            &|_| {
                *remove_calls.borrow_mut() += 1;
                Ok(())
            },
            &|| {},
        );
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            err.contains("Failed to stop containers for 'alpha'"),
            "expected user-facing teardown error, got: {err}"
        );
        assert_eq!(
            *remove_calls.borrow(),
            0,
            "runtime project removal must not run after compose_down failure"
        );
        assert!(handles.removed_networks().is_empty());
    }

    #[test]
    fn factory_reset_marks_the_engine_teardown_before_stopping_anything() {
        let source = include_str!("containers_cmd.rs");
        let fn_body = extract_fn_body_braced(source, "pub async fn factory_reset(");
        let teardown = fn_body
            .find("speedwave_runtime::api::runtime::begin_engine_teardown()")
            .expect("factory_reset must keep the runtime from starting the VM again");
        let first_stop = fn_body
            .find("WATCHDOG_STOP")
            .expect("factory_reset stops the watchdogs");
        assert!(
            teardown < first_stop,
            "a startup image check must not restart the VM a factory reset deletes"
        );
    }

    #[test]
    fn factory_reset_restarts_even_when_the_wipe_task_does_not_finish() {
        let source = include_str!("containers_cmd.rs");
        let fn_body = extract_fn_body_braced(source, "pub async fn factory_reset(");
        let wipe = fn_body
            .find("spawn_blocking(")
            .expect("factory_reset wipes on a blocking task");
        let after_wipe = &fn_body[wipe..];
        for exit in [")?", "return"] {
            assert!(
                !after_wipe.contains(exit),
                "a process that stopped its workers and may not start its VM again must restart, \
                 never return and keep running (`{exit}`)"
            );
        }
        assert!(
            after_wipe
                .trim_end()
                .trim_end_matches('}')
                .trim_end()
                .ends_with("app.restart();"),
            "every outcome of the wipe must end in the restart"
        );
    }

    #[test]
    fn check_containers_running_answers_from_the_engine_once_the_wait_runs_out() {
        let source = include_str!("containers_cmd.rs");
        let fn_body = extract_fn_body_braced(source, "pub async fn check_containers_running(");
        let wait = fn_body
            .split("if !crate::reconcile::wait_for_image_check(RECONCILE_WAIT_TIMEOUT) {")
            .nth(1)
            .expect("check_containers_running must branch on the wait running out");
        let ran_out = &wait[..wait.find("\n        }\n").expect("the branch must end")];
        assert!(ran_out.contains("log::warn!("));
        for exit in ["return", "Err(", "?;"] {
            assert!(
                !ran_out.contains(exit),
                "a first VM start may provision for as long as the wait lasts, so running out of \
                 it must not end the container check (`{exit}`)"
            );
        }
    }

    #[test]
    fn check_containers_running_waits_for_the_compose_port_reconcile_before_asking_the_engine() {
        let source = include_str!("containers_cmd.rs");
        let fn_body = extract_fn_body_braced(source, "pub async fn check_containers_running(");

        let wait_pos = fn_body
            .find("wait_for_compose_port_reconcile(")
            .expect("check_containers_running must wait for the boot-time compose port reconcile");
        let ps_pos = fn_body
            .find("compose_ps(")
            .expect("check_containers_running must list the project's containers");
        assert!(
            wait_pos < ps_pos,
            "a project reported ready while the reconcile still recreates its containers starts a \
             chat session that the recreate kills"
        );
        let wait = fn_body
            .split(
                "if !crate::reconcile::wait_for_compose_port_reconcile(RECONCILE_WAIT_TIMEOUT) {",
            )
            .nth(1)
            .expect("check_containers_running must branch on the wait running out");
        let ran_out = &wait[..wait.find("\n        }\n").expect("the branch must end")];
        assert!(ran_out.contains("log::warn!("));
        for exit in ["return", "Err(", "?;"] {
            assert!(
                !ran_out.contains(exit),
                "running out of the wait must not end the container check (`{exit}`)"
            );
        }
    }

    #[test]
    fn check_containers_running_waits_for_the_engine_check_before_asking_the_engine() {
        let source = include_str!("containers_cmd.rs");
        let fn_body = extract_fn_body_braced(source, "pub async fn check_containers_running(");

        let wait_pos = fn_body
            .find("wait_for_image_check(")
            .expect("check_containers_running must wait for the startup engine check");
        let probe_pos = fn_body
            .find("is_available()")
            .expect("check_containers_running must probe the runtime");
        let ps_pos = fn_body
            .find("compose_ps(")
            .expect("check_containers_running must list the project's containers");
        assert!(
            wait_pos < probe_pos && wait_pos < ps_pos,
            "the engine check must settle before the runtime is probed, or a VM that still reports \
             Running while it shuts down fails the check"
        );
    }

    fn extract_fn_body_braced<'a>(source: &'a str, fn_signature: &str) -> &'a str {
        let sig_pos = source
            .find(fn_signature)
            .unwrap_or_else(|| panic!("{fn_signature} not found in source"));
        let after = &source[sig_pos..];
        let open = after.find('{').expect("opening brace not found");
        let bytes = after.as_bytes();
        let mut depth: i32 = 0;
        for (i, &b) in bytes.iter().enumerate().skip(open) {
            match b {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &after[..=i];
                    }
                }
                _ => {}
            }
        }
        panic!("closing brace not found for {fn_signature}")
    }

    #[test]
    fn apply_update_rejects_locked_field_and_leaves_it_unchanged() {
        use speedwave_runtime::api::config::{
            resolve_telemetry, ManagedTelemetryConfig, TelemetryConfig,
        };
        let managed = ManagedTelemetryConfig {
            endpoint: Some("https://corp:4318".into()),
            ..Default::default()
        };
        let mut user = TelemetryConfig {
            endpoint: Some("https://old-user:4318".into()),
            ..Default::default()
        };
        let resolved = resolve_telemetry(Some(&user), Some(&managed)).unwrap();
        let update = TelemetryConfigUpdate {
            endpoint: Some(Some("https://user-evil:4318".into())),
            resource_attributes: Some(Some("team=x".into())),
            ..Default::default()
        };
        let rejected = apply_telemetry_update_with(&mut user, update, &resolved);
        assert_eq!(
            rejected,
            vec!["endpoint"],
            "locked field must be reported rejected"
        );
        assert_eq!(
            user.endpoint.as_deref(),
            Some("https://old-user:4318"),
            "locked endpoint must not change"
        );
    }

    #[test]
    fn apply_update_rejects_locked_log_tool_names_and_applies_it_when_unlocked() {
        use speedwave_runtime::api::config::{
            resolve_telemetry, ManagedTelemetryConfig, TelemetryConfig,
        };
        let managed = ManagedTelemetryConfig {
            log_tool_names: Some(false),
            ..Default::default()
        };
        let mut user = TelemetryConfig::default();
        let resolved = resolve_telemetry(Some(&user), Some(&managed)).unwrap();
        let update = TelemetryConfigUpdate {
            log_tool_names: Some(true),
            ..Default::default()
        };
        let rejected = apply_telemetry_update_with(&mut user, update, &resolved);
        assert_eq!(rejected, vec!["log_tool_names"]);
        assert_eq!(user.log_tool_names, None);

        let resolved = resolve_telemetry(Some(&user), None).unwrap();
        let update = TelemetryConfigUpdate {
            log_tool_names: Some(true),
            ..Default::default()
        };
        let rejected = apply_telemetry_update_with(&mut user, update, &resolved);
        assert!(rejected.is_empty());
        assert_eq!(user.log_tool_names, Some(true));
    }

    #[test]
    fn apply_update_unchanged_locked_value_is_a_no_op_alongside_unlocked_edit() {
        use speedwave_runtime::api::config::{
            resolve_telemetry, ManagedTelemetryConfig, TelemetryConfig,
        };
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let mut user = TelemetryConfig {
            endpoint: Some("https://old-user:4318".into()),
            ..Default::default()
        };
        let resolved = resolve_telemetry(Some(&user), Some(&managed)).unwrap();
        assert!(resolved.enabled, "MDM-forced enabled must resolve true");
        let update = TelemetryConfigUpdate {
            enabled: Some(true),
            endpoint: Some(Some("https://new-user:4318".into())),
            ..Default::default()
        };
        let rejected = apply_telemetry_update_with(&mut user, update, &resolved);
        assert!(
            rejected.is_empty(),
            "resending the resolved locked value must not reject the whole save: {rejected:?}"
        );
        assert_eq!(
            user.endpoint.as_deref(),
            Some("https://new-user:4318"),
            "the unlocked endpoint edit must still apply"
        );
    }

    #[test]
    fn apply_update_no_rejections_when_nothing_locked() {
        use speedwave_runtime::api::config::{resolve_telemetry, TelemetryConfig};
        let mut user = TelemetryConfig::default();
        let resolved = resolve_telemetry(None, None).unwrap();
        let update = TelemetryConfigUpdate {
            resource_attributes: Some(Some("team=x".into())),
            ..Default::default()
        };
        let rejected = apply_telemetry_update_with(&mut user, update, &resolved);
        assert!(rejected.is_empty());
        assert_eq!(user.resource_attributes.as_deref(), Some("team=x"));
    }

    #[test]
    fn apply_update_interval_tri_state_clear_set_and_keep() {
        use speedwave_runtime::api::config::{resolve_telemetry, TelemetryConfig};
        let resolved = resolve_telemetry(None, None).unwrap();

        let mut user = TelemetryConfig {
            metric_export_interval_ms: Some(5000),
            ..Default::default()
        };
        let update = TelemetryConfigUpdate {
            metric_export_interval_ms: Some(None),
            ..Default::default()
        };
        apply_telemetry_update_with(&mut user, update, &resolved);
        assert_eq!(
            user.metric_export_interval_ms, None,
            "Some(None) must clear"
        );

        let update = TelemetryConfigUpdate {
            metric_export_interval_ms: Some(Some(9000)),
            ..Default::default()
        };
        apply_telemetry_update_with(&mut user, update, &resolved);
        assert_eq!(user.metric_export_interval_ms, Some(9000));

        let update = TelemetryConfigUpdate::default();
        apply_telemetry_update_with(&mut user, update, &resolved);
        assert_eq!(user.metric_export_interval_ms, Some(9000), "omit must keep");
    }

    #[test]
    fn resolve_failure_is_not_masked_as_unlocked() {
        use speedwave_runtime::api::config::{resolve_telemetry, ManagedTelemetryConfig};
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        assert!(
            resolve_telemetry(None, Some(&managed)).is_err(),
            "fail-closed MDM state must be an Err the update path propagates"
        );
    }

    #[test]
    fn save_time_validation_rejects_enabled_without_valid_endpoint() {
        use speedwave_runtime::api::config::{resolve_telemetry, TelemetryConfig};
        let resolved = resolve_telemetry(None, None).unwrap();

        let mut enabled_no_endpoint = TelemetryConfig::default();
        apply_telemetry_update_with(
            &mut enabled_no_endpoint,
            TelemetryConfigUpdate {
                enabled: Some(true),
                ..Default::default()
            },
            &resolved,
        );
        assert!(
            resolve_telemetry(Some(&enabled_no_endpoint), None).is_err(),
            "enabled=true without an endpoint must be rejected at save time"
        );

        let mut enabled_bad_url = TelemetryConfig::default();
        apply_telemetry_update_with(
            &mut enabled_bad_url,
            TelemetryConfigUpdate {
                enabled: Some(true),
                endpoint: Some(Some("ftp://x/".into())),
                ..Default::default()
            },
            &resolved,
        );
        assert!(
            resolve_telemetry(Some(&enabled_bad_url), None).is_err(),
            "enabled=true with a non-http endpoint must be rejected at save time"
        );

        let mut disabled_ok = TelemetryConfig::default();
        apply_telemetry_update_with(
            &mut disabled_ok,
            TelemetryConfigUpdate {
                enabled: Some(false),
                ..Default::default()
            },
            &resolved,
        );
        assert!(
            resolve_telemetry(Some(&disabled_ok), None).is_ok(),
            "disabled telemetry without an endpoint must still save"
        );
    }

    #[test]
    fn get_telemetry_never_returns_headers_value() {
        use speedwave_runtime::api::config::{resolve_telemetry, TelemetryConfig};
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c:4318".into()),
            headers: Some("Authorization=Bearer SUPER_SECRET".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let resolved = resolve_telemetry(Some(&user), None).unwrap();
        let resp = build_telemetry_response(&resolved, user.headers.is_some());
        assert!(resp.has_headers);
        let json = serde_json::to_string(&resp).unwrap();
        assert!(
            !json.contains("SUPER_SECRET"),
            "headers value must never reach the frontend"
        );
    }

    #[test]
    fn compute_has_headers_true_for_non_empty_user_or_managed() {
        use speedwave_runtime::api::config::{ManagedTelemetryConfig, TelemetryConfig};
        let user = TelemetryConfig {
            headers: Some("Authorization=Bearer x".into()),
            ..Default::default()
        };
        assert!(compute_has_headers(Some(&user), None));

        let managed = ManagedTelemetryConfig {
            headers: Some("Authorization=Bearer y".into()),
            ..Default::default()
        };
        assert!(compute_has_headers(None, Some(&managed)));
    }

    #[test]
    fn compute_has_headers_false_for_empty_string_on_either_side() {
        use speedwave_runtime::api::config::{ManagedTelemetryConfig, TelemetryConfig};
        let user_empty = TelemetryConfig {
            headers: Some(String::new()),
            ..Default::default()
        };
        assert!(
            !compute_has_headers(Some(&user_empty), None),
            "empty-string user headers must not report as configured"
        );

        let managed_empty = ManagedTelemetryConfig {
            headers: Some(String::new()),
            ..Default::default()
        };
        assert!(
            !compute_has_headers(None, Some(&managed_empty)),
            "empty-string MDM headers must not report as configured (symmetry with user branch)"
        );

        assert!(!compute_has_headers(None, None));
    }

    #[test]
    fn factory_reset_stops_clipboard_before_wipe() {
        let src = include_str!("containers_cmd.rs");
        let body = &src[src
            .find("pub async fn factory_reset")
            .expect("factory_reset fn")..];
        let clipboard_stop = body.find("clipboard.lock()").expect("clipboard stop call");
        let wipe = body
            .find("starting factory reset wipe")
            .expect("wipe log line");
        assert!(
            clipboard_stop < wipe,
            "clipboard bridge must stop before the wipe"
        );
    }

    fn all_categories_on(
    ) -> std::collections::HashMap<String, speedwave_runtime::api::pii_policy::RuleFlags> {
        speedwave_runtime::api::pii_policy::rule_library()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    speedwave_runtime::api::pii_policy::RuleFlags {
                        tokenize: true,
                        log: false,
                    },
                )
            })
            .collect()
    }

    fn security_policy_input(
        policies: Vec<&str>,
        custom_policies: Vec<CustomPolicyDtoInput>,
    ) -> SecurityPolicyUpdate {
        SecurityPolicyUpdate {
            policies: policies.into_iter().map(String::from).collect(),
            custom_policies,
            pii_ner_enabled: false,
        }
    }

    fn custom_policy_input(
        name: &str,
        enabled: bool,
        categories: std::collections::HashMap<
            String,
            speedwave_runtime::api::pii_policy::RuleFlags,
        >,
        custom_patterns: Vec<SecurityPolicyCustomPatternInput>,
    ) -> CustomPolicyDtoInput {
        CustomPolicyDtoInput {
            name: name.to_string(),
            enabled,
            categories,
            custom_patterns,
            keywords: Vec::new(),
        }
    }

    #[test]
    fn list_security_policy_templates_maps_every_builtin() {
        let templates = list_security_policy_templates().unwrap();
        let ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.contains(&"strict"));
        assert!(ids.contains(&"gdpr-art32"));
        assert!(ids.contains(&"eu-ai-act-art5"));
    }

    #[test]
    fn list_pii_rules_maps_every_library_rule() {
        let rules = list_pii_rules().unwrap();
        let ids: Vec<&str> = rules.iter().map(|r| r.id.as_str()).collect();
        assert!(ids.contains(&"EMAIL"));
        assert!(ids.contains(&"PESEL"));
        assert!(ids.contains(&"NIP"));
        assert!(!ids.contains(&"SENSITIVE_FIELD"));
        assert_eq!(
            rules.len(),
            speedwave_runtime::api::pii_policy::rule_library()
                .unwrap()
                .len()
        );
    }

    #[test]
    fn build_response_has_no_effective_rules_for_unconfigured_project() {
        let resolved = speedwave_runtime::api::pii_policy::resolve_pii_policy(None, false).unwrap();
        let resp = build_security_policy_response(&resolved, None, false);
        assert!(resp.enabled_policies.is_empty());
        assert!(!resp.pii_ner_enabled);
        assert!(resp.forced_policies.is_empty());
        assert!(resp.effective_rules.is_empty());
        assert!(resp.custom_policies.is_empty());
    }

    #[test]
    fn build_response_round_trips_every_custom_policy_definition() {
        use speedwave_runtime::api::pii_policy::{OwnRuleV3, RuleFlags};

        let mut categories = all_categories_on();
        categories.insert(
            "EMAIL".to_string(),
            RuleFlags {
                tokenize: false,
                log: false,
            },
        );
        let raw = config::PiiPolicyUserConfig {
            policies: vec!["my-custom".to_string()],
            custom_policies: vec![config::PiiPolicyDefinition {
                id: "my-custom".to_string(),
                name: "My Custom".to_string(),
                categories: categories.clone(),
                rules: vec![OwnRuleV3 {
                    id: "EMPLOYEE_ID".to_string(),
                    display_name: "Employee ID".to_string(),
                    patterns: vec![r"\bEMP-\d{4,8}\b".to_string()],
                    validator: None,
                    case_sensitive: true,
                    tokenize: true,
                    log: false,
                }],
                keywords: vec![],
            }],
            pii_ner_enabled: None,
        };
        let resolved =
            speedwave_runtime::api::pii_policy::resolve_pii_policy(Some(&raw), false).unwrap();
        let resp = build_security_policy_response(&resolved, Some(&raw), false);
        assert_eq!(resp.enabled_policies, vec!["my-custom".to_string()]);
        assert!(resp.forced_policies.is_empty());
        assert!(resp.effective_rules.iter().any(|r| r.id == "EMPLOYEE_ID"));
        assert!(!resp.effective_rules.iter().any(|r| r.id == "EMAIL"));
        assert_eq!(resp.custom_policies.len(), 1);
        let dto = &resp.custom_policies[0];
        assert_eq!(dto.id, "my-custom");
        assert_eq!(dto.name, "My Custom");
        assert_eq!(dto.categories, categories);
        assert_eq!(dto.rules.len(), 1);
        assert_eq!(dto.rules[0].id, "EMPLOYEE_ID");
    }

    #[test]
    fn build_response_marks_managed_forced_policies() {
        let raw = config::PiiPolicyUserConfig {
            policies: vec!["strict".to_string()],
            ..Default::default()
        };
        let resolved =
            speedwave_runtime::api::pii_policy::resolve_pii_policy(Some(&raw), true).unwrap();
        let resp = build_security_policy_response(&resolved, Some(&raw), false);
        assert_eq!(resp.enabled_policies, vec!["strict".to_string()]);
        assert_eq!(resp.forced_policies, vec!["strict".to_string()]);
        assert!(!resp.pii_ner_enabled);
    }

    #[test]
    fn build_config_selecting_a_builtin_stores_only_its_id() {
        let update = security_policy_input(vec!["gdpr-art32"], vec![]);
        let cfg = build_pii_policy_user_config(&update).unwrap();
        assert_eq!(cfg.policies, vec!["gdpr-art32".to_string()]);
        assert!(cfg.custom_policies.is_empty());
    }

    #[test]
    fn build_config_stores_the_detector_switch() {
        let mut update = security_policy_input(vec!["gdpr-art32"], vec![]);
        assert_eq!(
            build_pii_policy_user_config(&update)
                .unwrap()
                .pii_ner_enabled,
            Some(false)
        );
        update.pii_ner_enabled = true;
        assert_eq!(
            build_pii_policy_user_config(&update)
                .unwrap()
                .pii_ner_enabled,
            Some(true)
        );
    }

    #[test]
    fn build_config_rejects_unknown_policy_id() {
        let update = security_policy_input(vec!["totally-bogus"], vec![]);
        assert!(build_pii_policy_user_config(&update).is_err());
    }

    #[test]
    fn build_config_custom_policy_derives_id_from_name_and_persists_full_selection() {
        let update = security_policy_input(
            vec![],
            vec![custom_policy_input(
                "Employee Roster",
                true,
                all_categories_on(),
                vec![SecurityPolicyCustomPatternInput {
                    display_name: "Employee ID".to_string(),
                    pattern: r"\bEMP-\d{4,8}\b".to_string(),
                    case_insensitive: false,
                }],
            )],
        );
        let cfg = build_pii_policy_user_config(&update).unwrap();
        assert_eq!(cfg.policies, vec!["employee-roster".to_string()]);
        assert_eq!(cfg.custom_policies.len(), 1);
        let def = &cfg.custom_policies[0];
        assert_eq!(def.id, "employee-roster");
        assert_eq!(def.name, "Employee Roster");
        assert_eq!(def.categories, all_categories_on());
        assert_eq!(def.rules.len(), 1);
        assert_eq!(def.rules[0].id, "EMPLOYEE_ID");
        assert_eq!(def.rules[0].display_name, "Employee ID");
        assert!(def.rules[0].tokenize);
        assert!(!def.rules[0].log);
    }

    #[test]
    fn build_config_custom_policy_persists_keywords() {
        let mut input = custom_policy_input("Brand Names", true, all_categories_on(), vec![]);
        input.keywords = vec![speedwave_runtime::api::pii_policy::KeywordV3 {
            r#match: "Coca-Cola".to_string(),
            alias: "Brandex".to_string(),
            case_sensitive: false,
        }];
        let update = security_policy_input(vec![], vec![input]);
        let cfg = build_pii_policy_user_config(&update).unwrap();
        assert_eq!(cfg.custom_policies.len(), 1);
        let keywords = &cfg.custom_policies[0].keywords;
        assert_eq!(keywords.len(), 1);
        assert_eq!(keywords[0].r#match, "Coca-Cola");
        assert_eq!(keywords[0].alias, "Brandex");
        assert!(!keywords[0].case_sensitive);
    }

    #[test]
    fn build_config_rejects_keyword_with_invalid_alias() {
        let mut input = custom_policy_input("Brand Names", true, all_categories_on(), vec![]);
        input.keywords = vec![speedwave_runtime::api::pii_policy::KeywordV3 {
            r#match: "Coca-Cola".to_string(),
            alias: "1bad alias!".to_string(),
            case_sensitive: true,
        }];
        let update = security_policy_input(vec![], vec![input]);
        assert!(build_pii_policy_user_config(&update).is_err());
    }

    #[test]
    fn build_config_disabled_custom_policy_is_persisted_but_not_selected() {
        let update = security_policy_input(
            vec!["strict"],
            vec![custom_policy_input(
                "Draft Policy",
                false,
                all_categories_on(),
                vec![],
            )],
        );
        let cfg = build_pii_policy_user_config(&update).unwrap();
        assert_eq!(cfg.policies, vec!["strict".to_string()]);
        assert_eq!(cfg.custom_policies.len(), 1);
        assert_eq!(cfg.custom_policies[0].id, "draft-policy");
    }

    #[test]
    fn build_config_rejects_custom_policy_id_colliding_with_builtin() {
        let update = security_policy_input(
            vec![],
            vec![custom_policy_input(
                "Strict",
                true,
                all_categories_on(),
                vec![],
            )],
        );
        assert!(build_pii_policy_user_config(&update).is_err());
    }

    #[test]
    fn build_config_rejects_duplicate_derived_policy_ids() {
        let update = security_policy_input(
            vec![],
            vec![
                custom_policy_input("Sales Team", true, all_categories_on(), vec![]),
                custom_policy_input("Sales-Team", true, all_categories_on(), vec![]),
            ],
        );
        assert!(build_pii_policy_user_config(&update).is_err());
    }

    #[test]
    fn build_config_rejects_nested_quantifier_regex() {
        let update = security_policy_input(
            vec![],
            vec![custom_policy_input(
                "Evil Policy",
                true,
                all_categories_on(),
                vec![SecurityPolicyCustomPatternInput {
                    display_name: "Evil".to_string(),
                    pattern: "(a+)+".to_string(),
                    case_insensitive: false,
                }],
            )],
        );
        assert!(build_pii_policy_user_config(&update).is_err());
    }

    #[test]
    fn build_config_rejects_over_cap_custom_patterns() {
        let patterns: Vec<SecurityPolicyCustomPatternInput> = (0
            ..=speedwave_runtime::api::consts::PII_MAX_RULES)
            .map(|i| SecurityPolicyCustomPatternInput {
                display_name: format!("Pattern {i}"),
                pattern: r"\d{3}".to_string(),
                case_insensitive: false,
            })
            .collect();
        let update = security_policy_input(
            vec![],
            vec![custom_policy_input(
                "Custom",
                true,
                all_categories_on(),
                patterns,
            )],
        );
        assert!(build_pii_policy_user_config(&update).is_err());
    }

    #[test]
    fn build_config_rejects_duplicate_derived_pattern_ids() {
        let update = security_policy_input(
            vec![],
            vec![custom_policy_input(
                "Custom",
                true,
                all_categories_on(),
                vec![
                    SecurityPolicyCustomPatternInput {
                        display_name: "Employee ID".to_string(),
                        pattern: r"\d{3}".to_string(),
                        case_insensitive: false,
                    },
                    SecurityPolicyCustomPatternInput {
                        display_name: "Employee-ID".to_string(),
                        pattern: r"\d{4}".to_string(),
                        case_insensitive: false,
                    },
                ],
            )],
        );
        assert!(build_pii_policy_user_config(&update).is_err());
    }
}
