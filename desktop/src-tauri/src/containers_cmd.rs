use speedwave_runtime::api::config;
use speedwave_secret_store::{SecretName, SecretStore};

use crate::reconcile::{SharedIdeBridge, SharedMcpOs};
use crate::setup_wizard;
use crate::types::{
    check_project, CustomPolicyDto, LlmConfigResponse, LlmConfigUpdate, PiiRuleInfo,
    SecurityPolicyResponse, SecurityPolicyTemplateInfo, SecurityPolicyUpdate,
    TelemetryConfigResponse, TelemetryConfigUpdate, TelemetryLocks,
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

pub(crate) enum SwitchResult {
    Succeeded {
        teardown: Option<String>,
    },
    Failed {
        error: String,
        cleanup_error: Option<String>,
    },
}

impl SwitchResult {
    pub(crate) fn failed(error: String, cleanup_error: Option<String>) -> Self {
        Self::Failed {
            error: speedwave_runtime::api::log_sanitizer::sanitize(&error),
            cleanup_error: cleanup_error
                .map(|cleanup| speedwave_runtime::api::log_sanitizer::sanitize(&cleanup)),
        }
    }
}

pub(crate) async fn finish_switch_task(
    task: tokio::task::JoinHandle<SwitchResult>,
    new_project: &str,
    teardown: impl FnOnce(String) -> Option<String> + Send + 'static,
) -> SwitchResult {
    let join_error = match task.await {
        Ok(result) => return result,
        Err(join_error) => join_error,
    };
    log::error!("project switch task did not finish: {join_error}");
    let project = new_project.to_string();
    let cleanup_error = tokio::task::spawn_blocking(move || teardown(project))
        .await
        .unwrap_or_else(|je| Some(format!("teardown of '{new_project}' did not finish: {je}")));
    SwitchResult::failed(
        format!("Project switch did not finish: {join_error}"),
        cleanup_error,
    )
}

pub(crate) fn teardown_new_project(project: String) -> Option<String> {
    teardown_only(&project, &speedwave_runtime::api::runtime::detect_runtime())
}

pub(crate) fn teardown_only(
    new_project: &str,
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
) -> Option<String> {
    rt.compose_down(new_project).err().map(|e| {
        log::warn!("failed to tear down new project '{new_project}': {e}");
        format!("teardown of '{new_project}' failed: {e}")
    })
}

static PENDING_TEARDOWNS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::thread::JoinHandle<()>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn pending_teardowns_lock(
) -> std::sync::MutexGuard<'static, std::collections::HashMap<String, std::thread::JoinHandle<()>>>
{
    match PENDING_TEARDOWNS.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub(crate) fn spawn_background_teardown(prev: String) {
    spawn_background_teardown_with(prev, |p| {
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        rt.compose_down(p).map_err(|e| e.to_string())
    });
}

fn teardown_intents_path_in(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("pending-teardowns")
}

fn record_teardown_intent_in(data_dir: &std::path::Path, project: &str) {
    let _guard = pending_teardowns_lock();
    let path = teardown_intents_path_in(data_dir);
    let mut entries: Vec<String> = std::fs::read_to_string(&path)
        .map(|c| c.lines().map(str::to_string).collect())
        .unwrap_or_default();
    if !entries.iter().any(|e| e == project) {
        entries.push(project.to_string());
        if let Err(e) = speedwave_fs::write_shared_file_atomic(&path, &entries.join("\n")) {
            log::warn!("failed to record teardown intent for '{project}': {e}");
        }
    }
}

fn clear_teardown_intent_in(data_dir: &std::path::Path, project: &str) {
    let _guard = pending_teardowns_lock();
    let path = teardown_intents_path_in(data_dir);
    let Ok(content) = std::fs::read_to_string(&path) else {
        return;
    };
    let entries: Vec<&str> = content.lines().filter(|l| *l != project).collect();
    let result = if entries.is_empty() {
        std::fs::remove_file(&path).map_err(anyhow::Error::from)
    } else {
        speedwave_fs::write_shared_file_atomic(&path, &entries.join("\n"))
    };
    if let Err(e) = result {
        log::warn!("failed to clear teardown intent for '{project}': {e}");
    }
}

pub(crate) fn crashed_teardown_intents() -> Vec<String> {
    crashed_teardown_intents_in(speedwave_runtime::api::consts::data_dir())
}

fn crashed_teardown_intents_in(data_dir: &std::path::Path) -> Vec<String> {
    speedwave_fs::sweep_stale_atomic_write_temp_files(data_dir);
    let path = teardown_intents_path_in(data_dir);
    std::fs::read_to_string(&path)
        .map(|c| c.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

fn spawn_background_teardown_with(
    prev: String,
    down: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
) {
    spawn_background_teardown_with_in(
        speedwave_runtime::api::consts::data_dir().clone(),
        prev,
        down,
    );
}

fn spawn_background_teardown_with_in(
    data_dir: std::path::PathBuf,
    prev: String,
    down: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
) {
    record_teardown_intent_in(&data_dir, &prev);
    let project = prev.clone();
    let handle = std::thread::spawn(move || {
        log::info!("stopping previous project '{project}' in the background");
        match down(&project) {
            Ok(()) => {
                log::info!("background teardown of '{project}' stopped");
                clear_teardown_intent_in(&data_dir, &project);
            }
            Err(e) => log::warn!("background compose_down('{project}') failed: {e}"),
        }
    });
    let replaced = pending_teardowns_lock().insert(prev, handle);
    if let Some(old) = replaced {
        let _ = old.join();
    }
}

pub(crate) fn drain_pending_teardowns() {
    let handles: Vec<(String, std::thread::JoinHandle<()>)> =
        pending_teardowns_lock().drain().collect();
    for (project, handle) in handles {
        log::info!("draining background teardown of '{project}' before exit");
        let _ = handle.join();
    }
}

pub(crate) fn wait_for_pending_teardown(project: &str) {
    let handle = pending_teardowns_lock().remove(project);
    if let Some(h) = handle {
        log::info!("waiting for background teardown of '{project}' before starting it");
        let _ = h.join();
    }
}

pub(crate) fn switch_project_core(
    previous: &Option<String>,
    new_project: &str,
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    recreate_fn: &dyn Fn(
        &str,
        &speedwave_runtime::api::runtime::LockedRuntime,
    ) -> Result<(), String>,
) -> SwitchResult {
    if let Err(e) = rt.ensure_ready() {
        return SwitchResult::failed(format!("Runtime not ready: {e}"), None);
    }

    wait_for_pending_teardown(new_project);

    if let Err(e) = recreate_fn(new_project, rt) {
        return SwitchResult::failed(e, teardown_only(new_project, rt));
    }

    SwitchResult::Succeeded {
        teardown: previous
            .as_ref()
            .filter(|p| p.as_str() != new_project)
            .cloned(),
    }
}

pub(crate) fn project_llm_is_unconfigured(project: &str) -> Result<bool, String> {
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    project_llm_is_unconfigured_in(&user_config, project)
}

pub(crate) fn project_llm_is_unconfigured_in(
    user_config: &config::SpeedwaveUserConfig,
    project: &str,
) -> Result<bool, String> {
    let project_dir = user_config
        .find_project(project)
        .map(|p| p.dir.clone())
        .ok_or_else(|| format!("project '{}' not found", project))?;
    let project_path = std::path::Path::new(&project_dir);
    let (resolved, _integrations) =
        config::resolve_project_config(project_path, user_config, project);
    Ok(resolved.llm.is_unconfigured())
}

pub(crate) fn render_and_save_compose(project: &str) -> Result<(), String> {
    crate::secret_store_cmd::ensure_ready_for_start()?;
    crate::pii_ner_service::start_if_active_wants();
    crate::browser::sync_with_active_project();
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    let project_dir = user_config
        .find_project(project)
        .map(|p| p.dir.clone())
        .ok_or_else(|| format!("project '{}' not found", project))?;

    let project_path = std::path::Path::new(&project_dir);
    speedwave_runtime::api::cloudstorage::check_project_readable_or_err(project_path)?;
    let (resolved, integrations) =
        config::resolve_project_config(project_path, &user_config, project);

    let yaml = speedwave_runtime::api::compose::render_compose(
        project,
        &project_dir,
        &resolved,
        &integrations,
        None,
        &crate::reconcile::current_bridges_info(),
    )
    .map_err(|e| e.to_string())?;

    let manifests = speedwave_runtime::api::plugin::list_installed_plugins().unwrap_or_else(|e| {
        log::warn!("Failed to list installed plugins: {e}");
        Vec::new()
    });
    let expected_paths =
        speedwave_runtime::api::compose::SecurityExpectedPaths::compute(&project_dir)
            .map_err(|e| e.to_string())?
            .with_telemetry_locked(resolved.telemetry.any_locked);
    let prereq_violations = speedwave_runtime::api::os_prereqs::check_os_prereqs();
    if !prereq_violations.is_empty() {
        return Err(format!(
            "{} {}",
            speedwave_runtime::api::consts::SYSTEM_CHECK_FAILED_PREFIX,
            prereq_violations
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join("\n\n")
        ));
    }

    speedwave_runtime::api::fs_security::ensure_data_dir_permissions()
        .map_err(|e| e.to_string())?;
    let violations = speedwave_runtime::api::compose::SecurityCheck::run(
        &yaml,
        project,
        &manifests,
        &expected_paths,
    );
    if !violations.is_empty() {
        return Err(format!(
            "{}\n{}",
            speedwave_runtime::api::consts::SYSTEM_CHECK_FAILED_PREFIX,
            format_security_violations(&violations)
        ));
    }

    speedwave_runtime::api::compose::save_compose(project, &yaml).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn format_security_violations(
    violations: &[speedwave_runtime::api::compose::SecurityViolation],
) -> String {
    violations
        .iter()
        .map(|v| format!("[{}] {} -- {}", v.container, v.rule, v.message))
        .collect::<Vec<_>>()
        .join("\n")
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
pub async fn add_project(
    name: String,
    dir: String,
    app: tauri::AppHandle,
    chat_state: tauri::State<'_, crate::chat_registry::SharedChatSessions>,
    mcp_os: tauri::State<'_, SharedMcpOs>,
    ide_bridge: tauri::State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    let Ok(_transition_guard) = crate::project_cmd::PROJECT_TRANSITION_LOCK.try_lock() else {
        return Err(crate::project_cmd::PROJECT_TRANSITION_BUSY_ERR.to_string());
    };
    crate::ensure_mcp_os_running(&mcp_os, &app);
    crate::ensure_ide_bridge_running(&ide_bridge, &app);
    crate::session_refresh::start_sync(app.clone());

    {
        let dir_clone = dir.clone();
        let preflight_result = tokio::task::spawn_blocking(move || {
            speedwave_runtime::api::cloudstorage::check_project_readable_or_err(
                std::path::Path::new(&dir_clone),
            )
        })
        .await
        .map_err(|e| e.to_string())?;
        preflight_result?;
    }

    let previous = config::with_config_lock(|| {
        let cfg = config::load_user_config()?;
        Ok(cfg.active_project.clone())
    })
    .map_err(|e| e.to_string())?;

    tokio::task::spawn_blocking({
        let name = name.clone();
        let dir = dir.clone();
        move || {
            log::info!("adding project name={name}, dir={dir}");
            speedwave_runtime::api::project::add_project(&name, &dir).map_err(|e| {
                log::error!("failed to add project: {e}");
                e.to_string()
            })
        }
    })
    .await
    .map_err(|e| e.to_string())??;

    use tauri::Emitter;
    let _ = app.emit(
        "project_switch_started",
        serde_json::json!({ "project": name }),
    );

    let prev_clone = previous.clone();
    let new_clone = name.clone();
    let switch_task = tokio::task::spawn_blocking(move || {
        if let Err(e) = ensure_images_ready() {
            return SwitchResult::failed(e, None);
        }
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        switch_project_core(&prev_clone, &new_clone, &rt, &|proj, rt| {
            check_project(proj)?;
            if let Err(sanitized) = crate::integrations_cmd::ensure_project_images_built(rt, proj) {
                return Err(format!("Image build failed: {sanitized}"));
            }
            if project_llm_is_unconfigured(proj)? {
                log::info!("'{proj}' has no LLM provider — skipping container start");
                return Ok(());
            }
            crate::pii_ner_service::start_if_active_wants();
            crate::browser::sync_with_active_project();
            log::info!("starting containers for project={proj}");
            setup_wizard::start_containers(proj).map_err(|e| {
                log::error!("failed to start containers: {e:#}");
                speedwave_runtime::api::build::user_facing_engine_error(&e)
            })
        })
    });
    let switch_result = finish_switch_task(switch_task, &name, teardown_new_project).await;

    let pending_teardown = match switch_result {
        SwitchResult::Failed {
            error,
            cleanup_error,
        } => {
            let full_error =
                crate::rollback_and_emit_failed(&app, previous, &error, cleanup_error.as_deref());
            return Err(full_error);
        }
        SwitchResult::Succeeded { teardown } => teardown,
    };

    let registry = chat_state.inner().clone();
    if let Err(je) =
        tokio::task::spawn_blocking(move || crate::clear_chat_sessions(&registry)).await
    {
        log::warn!("clearing the chat sessions after adding the project did not finish: {je}");
    }

    if let Some(prev) = pending_teardown {
        spawn_background_teardown(prev);
    }
    crate::pii_ner_service::stop_unless_active_wants();
    crate::browser::sync_with_active_project();

    let _ = app.emit(
        "project_switch_succeeded",
        serde_json::json!({ "project": name }),
    );
    Ok(())
}

pub(crate) fn remove_project_core(
    name: &str,
    rt: &speedwave_runtime::api::runtime::LockedRuntime,
    check_fn: &dyn Fn(&str) -> Result<(), String>,
    remove_fn: &dyn Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    check_fn(name)?;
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
    remove_fn(name)
}

#[tauri::command]
pub async fn remove_project(name: String) -> Result<(), String> {
    let Ok(_transition_guard) = crate::project_cmd::PROJECT_TRANSITION_LOCK.try_lock() else {
        return Err(crate::project_cmd::PROJECT_TRANSITION_BUSY_ERR.to_string());
    };
    tokio::task::spawn_blocking(move || {
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        remove_project_core(
            &name,
            &rt,
            &|n| speedwave_runtime::api::project::check_removable(n).map_err(|e| e.to_string()),
            &|n| {
                speedwave_runtime::api::project::remove_project(n).map_err(|e| {
                    log::error!("failed to remove project: {e}");
                    e.to_string()
                })
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn is_setup_complete() -> Result<bool, String> {
    Ok(setup_wizard::is_setup_complete())
}

#[tauri::command]
pub async fn build_images() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        log::info!("building images");
        setup_wizard::build_images().map_err(|e| {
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
    ide_bridge: tauri::State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    crate::ensure_mcp_os_running(&mcp_os, &app);
    crate::ensure_ide_bridge_running(&ide_bridge, &app);
    crate::session_refresh::start_sync(app.clone());

    tokio::task::spawn_blocking(move || {
        crate::secret_store_cmd::ensure_ready_for_start()?;
        ensure_images_ready()?;
        check_project(&project)?;
        crate::pii_ner_service::sync_with_active_project();
        crate::browser::sync_with_active_project();
        if let Ok(cfg) = speedwave_runtime::api::config::load_user_config() {
            if let Some(p) = cfg.find_project(&project) {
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
pub async fn defer_container_start(project: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        setup_wizard::defer_container_start(&project).map_err(|e| {
            log::error!("failed to defer container start: {e}");
            e.to_string()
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
pub async fn recreate_project_containers(project: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        ensure_images_ready()?;
        check_project(&project)?;
        if let Ok(cfg) = speedwave_runtime::api::config::load_user_config() {
            if let Some(p) = cfg.find_project(&project) {
                speedwave_runtime::api::cloudstorage::check_project_readable_or_err(
                    std::path::Path::new(&p.dir),
                )?;
            }
        }
        log::info!("recreating containers for project={project}");
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        rt.ensure_ready().map_err(|e| e.to_string())?;

        if let Err(sanitized) = crate::integrations_cmd::ensure_project_images_built(&rt, &project)
        {
            log::error!("image build failed: {sanitized}");
            return Err(format!("Image build failed: {sanitized}"));
        }

        use crate::types::IntoAnyhow;
        rt.transaction(&project, |rt| -> anyhow::Result<()> {
            let _ = rt.compose_down(&project);
            render_and_save_compose(&project).into_anyhow()?;
            speedwave_runtime::api::runtime::compose_validate_with_retry(rt, &project)?;
            rt.compose_up_recreate(&project)?;
            Ok(())
        })
        .map_err(|e| e.to_string())?;

        log::info!("finished recreating containers for project={project}");
        Ok(())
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

    if let Ok(mut guard) = ide_bridge.lock() {
        if let Some(mut bridge) = guard.take() {
            if let Err(e) = bridge.stop() {
                log::warn!("failed to stop IDE Bridge during factory reset: {e}");
            }
        }
    }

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
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drain_pending_teardowns();
            let _ = tx.send(());
        });
        if rx.recv_timeout(std::time::Duration::from_secs(30)).is_err() {
            log::warn!("background teardown drain did not finish within 30s, continuing with wipe");
        }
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

fn settings_project<'a>(
    user_config: &'a config::SpeedwaveUserConfig,
    requested: Option<&'a str>,
) -> Option<&'a str> {
    requested.or(user_config.active_project.as_deref())
}

#[tauri::command]
pub fn get_llm_config(project: Option<String>) -> Result<LlmConfigResponse, String> {
    get_llm_config_in(
        speedwave_runtime::api::consts::data_dir(),
        project.as_deref(),
        crate::llm_cmd::load_managed_config()?.as_ref(),
    )
}

fn get_llm_config_in(
    data_dir: &std::path::Path,
    project: Option<&str>,
    managed: Option<&speedwave_runtime::api::managed_config::ManagedConfig>,
) -> Result<LlmConfigResponse, String> {
    let user_config =
        config::load_user_config_from(&data_dir.join("config.json")).map_err(|e| e.to_string())?;
    let project = settings_project(&user_config, project);
    let mut llm = project
        .and_then(|name| user_config.find_project(name))
        .and_then(|p| p.claude.as_ref())
        .and_then(|c| c.llm.clone())
        .unwrap_or_default();
    if let Some(name) = project {
        llm.sync_has_api_key_from_disk_in(data_dir, name);
    }
    let managed_by_policy = speedwave_runtime::api::llm_policy::restrict_llm(&mut llm, managed);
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

    Ok(LlmConfigResponse {
        llm,
        default_base_url,
        managed_by_policy,
    })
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
    user_config: &config::SpeedwaveUserConfig,
    project: &str,
) -> Result<ActiveProviderSummary, String> {
    let project_entry = user_config
        .find_project(project)
        .ok_or_else(|| format!("unknown project: {project}"))?;
    let llm = project_entry
        .claude
        .as_ref()
        .and_then(|c| c.llm.clone())
        .unwrap_or_default();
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
    let mut user_config = config::load_user_config().map_err(|e| e.to_string())?;
    crate::llm_cmd::restrict_to_llm_policy(&mut user_config)?;
    active_provider_summary_from(&user_config, &project)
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
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    let managed = speedwave_runtime::api::managed_config::load_managed_config()
        .map_err(|e| e.to_string())?
        .and_then(|m| m.telemetry);
    let resolved = config::resolve_telemetry(user_config.telemetry.as_ref(), managed.as_ref())
        .map_err(|e| e.to_string())?;
    let has_headers = compute_has_headers(user_config.telemetry.as_ref(), managed.as_ref());
    Ok(build_telemetry_response(&resolved, has_headers))
}

#[tauri::command]
pub fn update_telemetry_config(update: TelemetryConfigUpdate) -> Result<(), String> {
    config::with_config_lock(|| {
        let mut user_config = config::load_user_config()?;
        let managed = speedwave_runtime::api::managed_config::load_managed_config()?
            .and_then(|m| m.telemetry);
        let resolved = config::resolve_telemetry(user_config.telemetry.as_ref(), managed.as_ref())?;
        let mut telemetry = user_config.telemetry.take().unwrap_or_default();
        let rejected = apply_telemetry_update_with(&mut telemetry, update, &resolved);
        if !rejected.is_empty() {
            anyhow::bail!(
                "cannot change organization-managed telemetry field(s): {}",
                rejected.join(", ")
            );
        }
        config::resolve_telemetry(Some(&telemetry), managed.as_ref())?;
        user_config.telemetry = Some(telemetry);
        config::save_user_config(&user_config)?;
        Ok(())
    })
    .map_err(|e| e.to_string())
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
pub fn get_security_policy(project: Option<String>) -> Result<SecurityPolicyResponse, String> {
    get_security_policy_in(
        speedwave_runtime::api::consts::data_dir(),
        project.as_deref(),
    )
}

fn get_security_policy_in(
    data_dir: &std::path::Path,
    project: Option<&str>,
) -> Result<SecurityPolicyResponse, String> {
    let user_config =
        config::load_user_config_from(&data_dir.join("config.json")).map_err(|e| e.to_string())?;
    let policy = stored_security_policy(&user_config, project);
    let managed = speedwave_runtime::api::managed_config::load_managed_config()
        .map_err(|e| e.to_string())?
        .and_then(|m| m.pii_policy);
    let resolved =
        speedwave_runtime::api::pii_policy::resolve_pii_policy(policy.as_ref(), managed.as_ref())?;
    let pii_ner_enabled = speedwave_runtime::api::pii_policy::resolve_pii_ner(policy.as_ref());
    Ok(build_security_policy_response(
        &resolved,
        policy.as_ref(),
        pii_ner_enabled,
    ))
}

fn stored_security_policy(
    user_config: &config::SpeedwaveUserConfig,
    project: Option<&str>,
) -> Option<config::PiiPolicyUserConfig> {
    settings_project(user_config, project)
        .and_then(|name| user_config.find_project(name))
        .and_then(|p| p.policy.clone())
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

fn rejected_forced_policies(
    submitted: &[String],
    managed: Option<&config::ManagedPiiPolicyConfig>,
) -> Vec<String> {
    managed
        .map(|m| m.forced_policies.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|forced| !submitted.iter().any(|s| s == *forced))
        .cloned()
        .collect()
}

#[tauri::command]
pub fn update_security_policy(
    update: SecurityPolicyUpdate,
    project: Option<String>,
) -> Result<(), String> {
    let saved = update_security_policy_in(
        speedwave_runtime::api::consts::data_dir(),
        &update,
        project.as_deref(),
    );
    if saved.is_ok() {
        crate::pii_ner_service::stop_unless_active_wants();
    }
    saved
}

fn update_security_policy_in(
    data_dir: &std::path::Path,
    update: &SecurityPolicyUpdate,
    project: Option<&str>,
) -> Result<(), String> {
    let config_path = data_dir.join("config.json");
    config::with_config_lock_in(data_dir, || {
        let policy = build_pii_policy_user_config(update)?;
        let managed = speedwave_runtime::api::managed_config::load_managed_config()?
            .and_then(|m| m.pii_policy);
        let rejected = rejected_forced_policies(&policy.policies, managed.as_ref());
        if !rejected.is_empty() {
            anyhow::bail!(
                "cannot disable organization-managed security policy: {}",
                rejected.join(", ")
            );
        }
        let mut user_config = config::load_user_config_from(&config_path)?;
        let active = user_config
            .active_project
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No active project"))?;
        ensure_saving_for_active_project(&active, project)?;
        let entry = user_config
            .find_project_mut(&active)
            .ok_or_else(|| anyhow::anyhow!("Project '{}' not found in config", active))?;
        entry.policy = Some(policy);
        config::save_user_config_to(&user_config, &config_path)?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

fn apply_llm_config(
    user_config: &mut config::SpeedwaveUserConfig,
    update: config::LlmConfig,
) -> anyhow::Result<()> {
    if config::is_local_provider(update.provider.as_deref())
        && update.model.as_deref().is_none_or(str::is_empty)
    {
        return Err(anyhow::anyhow!(model_required_error(
            update.provider.as_deref().unwrap_or("")
        )));
    }
    if matches!(update.context_tokens, Some(0)) {
        return Err(anyhow::anyhow!("context_tokens must be greater than 0"));
    }

    let active = user_config
        .active_project
        .clone()
        .ok_or_else(|| anyhow::anyhow!("No active project"))?;
    let project = user_config
        .find_project_mut(&active)
        .ok_or_else(|| anyhow::anyhow!("Project '{}' not found in config", active))?;

    match &mut project.claude {
        Some(c) => c.llm = Some(update),
        None => {
            project.claude = Some(config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(update),
            });
        }
    }
    Ok(())
}

fn apply_set_provider_model(
    user_config: &mut config::SpeedwaveUserConfig,
    project_id: &str,
    provider_id: &str,
    model: &str,
    context_tokens: Option<u32>,
) -> anyhow::Result<()> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return Err(anyhow::anyhow!("model must not be empty"));
    }
    let project = user_config
        .find_project_mut(project_id)
        .ok_or_else(|| anyhow::anyhow!("Project '{project_id}' not found in config"))?;
    let llm = project
        .claude
        .as_mut()
        .and_then(|c| c.llm.as_mut())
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
    Ok(())
}

#[tauri::command]
pub fn set_provider_model(
    project_id: String,
    provider_id: String,
    model: String,
    context_tokens: Option<u32>,
) -> Result<(), String> {
    set_provider_model_in(
        speedwave_runtime::api::consts::data_dir(),
        project_id,
        provider_id,
        model,
        context_tokens,
    )
}

fn set_provider_model_in(
    data_dir: &std::path::Path,
    project_id: String,
    provider_id: String,
    model: String,
    context_tokens: Option<u32>,
) -> Result<(), String> {
    log::info!(
        "setting provider model project_id={project_id} provider_id={provider_id} context_tokens={context_tokens:?}"
    );
    config::with_config_lock_in(data_dir, || {
        let config_path = data_dir.join("config.json");
        let mut user_config = config::load_user_config_from(&config_path)?;
        apply_set_provider_model(
            &mut user_config,
            &project_id,
            &provider_id,
            &model,
            context_tokens,
        )?;
        if let Some(llm) = user_config
            .find_project_mut(&project_id)
            .and_then(|p| p.claude.as_mut())
            .and_then(|c| c.llm.as_mut())
        {
            config::sync_llm_legacy_fields(llm);
        }
        config::save_user_config_to(&user_config, &config_path)?;
        Ok(())
    })
    .map_err(|e: anyhow::Error| e.to_string())
}

#[async_trait::async_trait]
pub(crate) trait ModelAutoDefaultProbe: Send + Sync {
    async fn first_local_model(
        &self,
        entry_id: &str,
        base_url: &str,
    ) -> Result<crate::llm_cmd::discovery::DiscoveredModel, String>;
}

struct LiveModelAutoDefaultProbe<'a> {
    active_project: Option<&'a str>,
    transient_api_key: Option<&'a str>,
    transient_custom_headers: Option<&'a str>,
}

#[async_trait::async_trait]
impl ModelAutoDefaultProbe for LiveModelAutoDefaultProbe<'_> {
    async fn first_local_model(
        &self,
        entry_id: &str,
        base_url: &str,
    ) -> Result<crate::llm_cmd::discovery::DiscoveredModel, String> {
        let result = crate::llm_cmd::discovery::discover_llm_models_with_fallback(
            entry_id,
            base_url,
            self.transient_api_key,
            self.transient_custom_headers,
            self.active_project,
        )
        .await?;
        result
            .models
            .into_iter()
            .next()
            .ok_or_else(|| "empty".to_string())
    }
}

fn transient_credential(field: &Option<Option<String>>) -> Option<&str> {
    field
        .as_ref()
        .and_then(|inner| inner.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn preserve_stored_entry_models(
    incoming: &mut [speedwave_runtime::api::config::LlmProviderEntry],
    stored: &[speedwave_runtime::api::config::LlmProviderEntry],
) {
    for entry in incoming.iter_mut() {
        let Some(prior) = stored.iter().find(|p| p.id == entry.id) else {
            continue;
        };
        if entry.model.is_none() {
            entry.model = prior.model.clone();
        } else if entry.model != prior.model {
            continue;
        }
        if entry.context_tokens.is_none() {
            entry.context_tokens = prior.context_tokens;
        }
    }
}

async fn apply_model_auto_defaults(
    providers: &mut [speedwave_runtime::api::config::LlmProviderEntry],
    probe: &dyn ModelAutoDefaultProbe,
) -> Result<(), String> {
    use speedwave_runtime::api::config::LlmProviderKind;
    for entry in providers.iter_mut() {
        let has_model = entry
            .model
            .as_deref()
            .map(str::trim)
            .is_some_and(|m| !m.is_empty());
        if has_model {
            continue;
        }
        match entry.kind {
            LlmProviderKind::OpenRouter => {
                entry.model =
                    Some(speedwave_runtime::api::consts::OPENROUTER_DEFAULT_MODEL.to_string());
            }
            LlmProviderKind::Local => {
                let base_url = entry.base_url.clone().unwrap_or_default();
                match probe.first_local_model(&entry.id, &base_url).await {
                    Ok(model) => {
                        entry.model = Some(model.id);
                        if entry.context_tokens.is_none() {
                            entry.context_tokens = model.context_tokens;
                        }
                    }
                    Err(e) => {
                        return Err(format!(
                            "{} - could not auto-select a model: {e}",
                            model_required_error(&entry.id)
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn update_llm_config(update: LlmConfigUpdate) -> Result<(), String> {
    update_llm_config_in(
        speedwave_runtime::api::consts::data_dir(),
        update,
        crate::llm_cmd::load_managed_config()?.as_ref(),
    )
    .await
}

async fn update_llm_config_in(
    data_dir: &std::path::Path,
    mut update: LlmConfigUpdate,
    managed: Option<&speedwave_runtime::api::managed_config::ManagedConfig>,
) -> Result<(), String> {
    let config_path = data_dir.join("config.json");
    let loaded = config::load_user_config_from(&config_path).ok();
    speedwave_runtime::api::llm_policy::ensure_llm_update_allowed(
        managed,
        update.provider.as_deref(),
        update.providers.as_deref(),
        update.active.as_ref(),
        loaded
            .as_ref()
            .and_then(|c| c.active_project_entry())
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.as_ref())
            .map(|llm| llm.providers.as_slice())
            .unwrap_or(&[]),
        update.api_key.is_some() || update.custom_headers.is_some(),
        update.proxy_enabled == Some(false),
    )?;
    if let Some(active) = loaded.as_ref().and_then(|c| c.active_project.as_deref()) {
        ensure_saving_for_active_project(active, update.project.as_deref())
            .map_err(|e| e.to_string())?;
    }
    if config::is_local_provider(update.provider.as_deref()) {
        if let Some(url) = update.base_url.as_deref() {
            update.base_url =
                Some(speedwave_runtime::api::compose::canonicalize_local_base_url(url));
        }
    }
    let mut auto_default_candidates: std::collections::HashMap<String, (String, Option<u32>)> =
        std::collections::HashMap::new();
    let mut validation_providers = update.providers.clone();
    if let Some(ref mut providers) = update.providers {
        canonicalize_provider_base_urls(providers);
    }
    if let Some(ref mut providers) = validation_providers {
        canonicalize_provider_base_urls(providers);
        let stored_providers = loaded
            .as_ref()
            .and_then(|c| c.active_project_entry())
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.as_ref())
            .map(|llm| llm.providers.as_slice())
            .unwrap_or(&[]);
        preserve_stored_entry_models(providers, stored_providers);
        let active_project = loaded.and_then(|c| c.active_project);
        let probe = LiveModelAutoDefaultProbe {
            active_project: active_project.as_deref(),
            transient_api_key: transient_credential(&update.api_key),
            transient_custom_headers: transient_credential(&update.custom_headers),
        };
        apply_model_auto_defaults(providers, &probe).await?;
        for entry in providers.iter() {
            if let Some(model) = entry.model.as_deref() {
                auto_default_candidates
                    .insert(entry.id.clone(), (model.to_string(), entry.context_tokens));
            }
        }
    }
    log::info!(
        "updating LLM config: provider={:?} model={:?} context_tokens={:?} \
         api_key_change={} custom_headers_change={}",
        update.provider,
        update.model,
        update.context_tokens,
        update.api_key.is_some(),
        update.custom_headers.is_some(),
    );
    let local_model_in_providers = update
        .provider
        .as_deref()
        .and_then(|provider_id| {
            validation_providers
                .as_ref()?
                .iter()
                .find(|p| p.id == provider_id)
        })
        .is_some_and(|entry| {
            entry
                .model
                .as_deref()
                .map(str::trim)
                .is_some_and(|m| !m.is_empty())
        });
    if config::is_local_provider(update.provider.as_deref())
        && update.model.as_deref().is_none_or(str::is_empty)
        && !local_model_in_providers
    {
        return Err(format!(
            "{} — configure it in Settings → LLM Provider → Model.",
            model_required_error(update.provider.as_deref().unwrap_or(""))
        ));
    }
    if let Some(ref m) = update.model {
        if m.starts_with("--") || m.starts_with('-') {
            return Err("Model name must not start with '-' (CLI flag collision)".to_string());
        }
    }
    if matches!(update.context_tokens, Some(0)) {
        return Err("context_tokens must be greater than 0".to_string());
    }
    if let Some(ref url) = update.base_url {
        let normalized = speedwave_runtime::api::compose::strip_trailing_v1(url);
        let parsed =
            crate::llm_cmd::validate_llm_base_url(&normalized).map_err(|e| e.to_string())?;
        speedwave_runtime::api::compose::validate_base_url(&normalized)
            .map_err(|e| e.to_string())?;
        let port_str = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
        log::info!(
            "updating LLM config base_url={}://{}{port_str}",
            parsed.scheme(),
            parsed.host_str().unwrap_or("<no-host>"),
        );
    }

    if let Some(ref providers) = validation_providers {
        validate_provider_entries(providers)?;
        if let Some(ref active) = update.active {
            validate_active_selection(providers, active)?;
        }
    }

    let api_key_action =
        resolve_credential_action(update.api_key.as_ref(), validate_api_key, "api_key")?;
    let custom_headers_action = resolve_credential_action(
        update.custom_headers.as_ref(),
        validate_custom_headers,
        "custom_headers",
    )?;

    config::with_config_lock_in(data_dir, || {
        let mut user_config = config::load_user_config_from(&config_path)?;
        let active = user_config
            .active_project
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No active project"))?;
        ensure_saving_for_active_project(&active, update.project.as_deref())?;

        let mut new_has_api_key = lookup_has_flag(&user_config, &active, |c| c.has_api_key);
        let mut new_has_custom_headers =
            lookup_has_flag(&user_config, &active, |c| c.has_custom_headers);

        apply_credential_action(data_dir, &active, "api_key", &api_key_action)?;
        match &api_key_action {
            CredentialAction::Keep => {}
            CredentialAction::Delete => new_has_api_key = false,
            CredentialAction::Write(_) => new_has_api_key = true,
        }

        apply_credential_action(data_dir, &active, "custom_headers", &custom_headers_action)?;
        match &custom_headers_action {
            CredentialAction::Keep => {}
            CredentialAction::Delete => new_has_custom_headers = false,
            CredentialAction::Write(_) => new_has_custom_headers = true,
        }

        let mut merged = config::LlmConfig {
            provider: update.provider,
            model: update.model,
            base_url: update.base_url,
            context_tokens: update.context_tokens,
            has_api_key: new_has_api_key,
            has_custom_headers: new_has_custom_headers,
            ..Default::default()
        };
        let stored = user_config
            .active_project_entry()
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.clone())
            .unwrap_or_default();
        merged.providers = match update.providers {
            Some(mut providers) => {
                preserve_stored_entry_models(&mut providers, &stored.providers);
                for entry in &mut providers {
                    if entry.model.is_none() {
                        if let Some((model, window)) = auto_default_candidates.get(&entry.id) {
                            entry.model = Some(model.clone());
                            if entry.context_tokens.is_none() {
                                entry.context_tokens = *window;
                            }
                        }
                    }
                }
                speedwave_runtime::api::llm_policy::keep_stored_non_anthropic(
                    managed,
                    &mut providers,
                    &stored.providers,
                );
                providers
            }
            None => stored.providers.clone(),
        };
        merged.active = update.active.clone().or(stored.active);
        merged.proxy_enabled = update.proxy_enabled.or(stored.proxy_enabled);
        if let Some(ref mut active) = merged.active {
            if active.model.is_none() {
                if let Some(entry) = merged.providers.iter().find(|p| p.id == active.provider_id) {
                    active.model = entry.model.clone();
                }
            }
        }
        merged.clear_anthropic_models();
        if !merged.providers.is_empty() {
            merged.schema_version = Some(config::LLM_SCHEMA_VERSION);
            config::sync_llm_legacy_fields(&mut merged);
        }
        apply_llm_config(&mut user_config, merged)?;
        config::save_user_config_to(&user_config, &config_path)?;
        log::info!(
            "persisted LLM config to active_project={:?}",
            user_config.active_project
        );
        Ok(())
    })
    .map_err(|e| e.to_string())
}

fn model_required_error(provider_id: &str) -> String {
    format!("provider '{provider_id}' requires a model name")
}

fn validate_active_selection(
    providers: &[speedwave_runtime::api::config::LlmProviderEntry],
    active: &speedwave_runtime::api::config::LlmActive,
) -> Result<(), String> {
    use speedwave_runtime::api::config::is_foreign_anthropic_model;
    let Some(active_entry) = providers.iter().find(|p| p.id == active.provider_id) else {
        return Err(format!(
            "active provider '{}' is not in the provider list",
            active.provider_id
        ));
    };
    if let Some(model) = active.model.as_deref() {
        if model.starts_with('-') {
            return Err("active model must not start with '-' (CLI flag collision)".to_string());
        }
    }
    if active_entry.kind.is_anthropic() {
        let foreign = [active.model.as_deref(), active_entry.model.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|m| is_foreign_anthropic_model(m));
        if let Some(m) = foreign {
            return Err(format!(
                "model '{m}' is not an Anthropic model — \
                 pick an Anthropic model or leave it on the account default"
            ));
        }
    } else {
        let entry_has = active_entry
            .model
            .as_deref()
            .map(str::trim)
            .is_some_and(|m| !m.is_empty());
        if !entry_has {
            return Err(model_required_error(&active.provider_id));
        }
    }
    Ok(())
}

fn canonicalize_provider_base_urls(
    providers: &mut [speedwave_runtime::api::config::LlmProviderEntry],
) {
    use speedwave_runtime::api::config::LlmProviderKind;
    for entry in providers {
        if entry.kind == LlmProviderKind::Local {
            if let Some(url) = entry.base_url.as_deref() {
                entry.base_url =
                    Some(speedwave_runtime::api::compose::canonicalize_local_base_url(url));
            }
        }
    }
}

fn validate_provider_entries(
    providers: &[speedwave_runtime::api::config::LlmProviderEntry],
) -> Result<(), String> {
    use speedwave_runtime::api::config::LlmProviderKind;
    let mut seen = std::collections::HashSet::new();
    for entry in providers {
        if !speedwave_runtime::api::plugin::is_valid_slug(&entry.id) {
            return Err(format!(
                "provider id '{}' must match ^[a-z][a-z0-9-]{{0,63}}$",
                entry.id
            ));
        }
        if !seen.insert(entry.id.as_str()) {
            return Err(format!("duplicate provider id '{}'", entry.id));
        }
        let needs_url = matches!(entry.kind, LlmProviderKind::Local);
        match (&entry.base_url, needs_url) {
            (Some(url), _) => {
                let normalized = speedwave_runtime::api::compose::strip_trailing_v1(url);
                crate::llm_cmd::validate_llm_base_url(&normalized).map_err(|e| e.to_string())?;
                speedwave_runtime::api::compose::validate_base_url(&normalized)
                    .map_err(|e| e.to_string())?;
            }
            (None, true) => {
                return Err(format!("provider '{}' requires a base URL", entry.id));
            }
            (None, false) => {}
        }
        if let Some(model) = entry.model.as_deref() {
            if model.starts_with('-') {
                return Err(format!(
                    "provider '{}': model must not start with '-' (CLI flag collision)",
                    entry.id
                ));
            }
            if entry.kind.is_anthropic()
                && speedwave_runtime::api::config::is_foreign_anthropic_model(model.trim())
            {
                return Err(format!(
                    "provider '{}': '{model}' is not an Anthropic model",
                    entry.id
                ));
            }
        }
    }
    Ok(())
}

fn ensure_saving_for_active_project(active: &str, expected: Option<&str>) -> anyhow::Result<()> {
    match expected {
        Some(project) if project != active => anyhow::bail!(
            "the active project is now '{active}', not '{project}'; nothing was saved"
        ),
        _ => Ok(()),
    }
}

#[tauri::command]
pub async fn set_llm_provider_key(
    provider_id: String,
    key: Option<String>,
    project: Option<String>,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        let managed = crate::llm_cmd::load_managed_config()?;
        set_llm_provider_key_then(
            speedwave_runtime::api::consts::data_dir(),
            &provider_id,
            key.as_deref(),
            project.as_deref(),
            managed.as_ref(),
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
    project: Option<&str>,
    managed: Option<&speedwave_runtime::api::managed_config::ManagedConfig>,
    restage: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let active = set_llm_provider_key_in(data_dir, provider_id, key, project, managed)?;
    Ok(restage(&active).err())
}

fn set_llm_provider_key_in(
    data_dir: &std::path::Path,
    provider_id: &str,
    key: Option<&str>,
    project: Option<&str>,
    managed: Option<&speedwave_runtime::api::managed_config::ManagedConfig>,
) -> Result<String, String> {
    speedwave_runtime::api::llm_policy::ensure_provider_allowed(managed, provider_id)?;
    log::info!(
        "setting LLM provider key provider_id={provider_id} action={}",
        if key.is_some_and(|k| !k.trim().is_empty()) {
            "write"
        } else {
            "delete"
        }
    );
    let config_path = data_dir.join("config.json");
    config::with_config_lock_in(data_dir, || {
        let mut user_config = config::load_user_config_from(&config_path)?;
        let active = user_config
            .active_project
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No active project"))?;
        ensure_saving_for_active_project(&active, project)?;

        let has_key = match key.map(str::trim) {
            Some(value) if !value.is_empty() => {
                speedwave_runtime::api::compose::write_llm_provider_key_in(
                    data_dir,
                    &active,
                    provider_id,
                    value,
                )?;
                true
            }
            _ => {
                speedwave_runtime::api::compose::remove_llm_provider_key_in(
                    data_dir,
                    &active,
                    provider_id,
                )?;
                false
            }
        };

        let entry = user_config
            .find_project_mut(&active)
            .ok_or_else(|| anyhow::anyhow!("Project '{}' not found in config", active))?;
        if let Some(llm) = entry.claude.as_mut().and_then(|c| c.llm.as_mut()) {
            if let Some(provider) = llm.providers.iter_mut().find(|p| p.id == provider_id) {
                provider.has_api_key = has_key;
            } else {
                log::warn!("provider '{provider_id}' not in config — has_api_key not updated");
            }
        }
        config::save_user_config_to(&user_config, &config_path)?;
        Ok(active)
    })
    .map_err(|e: anyhow::Error| e.to_string())
}

#[tauri::command]
pub fn clear_active_llm_provider(project: Option<String>) -> Result<(), String> {
    clear_active_llm_provider_in(
        speedwave_runtime::api::consts::data_dir(),
        project.as_deref(),
    )
}

fn clear_active_llm_provider_in(
    data_dir: &std::path::Path,
    project: Option<&str>,
) -> Result<(), String> {
    log::info!("clearing active LLM provider");
    let config_path = data_dir.join("config.json");
    config::with_config_lock_in(data_dir, || {
        let mut user_config = config::load_user_config_from(&config_path)?;
        let name = settings_project(&user_config, project)
            .map(str::to_string)
            .ok_or_else(|| anyhow::anyhow!("No active project"))?;
        let entry = user_config
            .find_project_mut(&name)
            .ok_or_else(|| anyhow::anyhow!("Project '{}' not found in config", name))?;
        if let Some(llm) = entry.claude.as_mut().and_then(|c| c.llm.as_mut()) {
            llm.active = None;
        }
        config::save_user_config_to(&user_config, &config_path)?;
        Ok(())
    })
    .map_err(|e: anyhow::Error| e.to_string())
}

fn ensure_proxy_restart_for_active_project(
    active: Option<&str>,
    project: &str,
) -> Result<(), String> {
    match active {
        Some(active) if active == project => Ok(()),
        Some(active) => Err(format!(
            "the active project is now '{active}', not '{project}'; its proxy was not restarted"
        )),
        None => Err("No active project".to_string()),
    }
}

#[tauri::command]
pub async fn restart_llm_proxy(project: String) -> Result<(), String> {
    check_project(&project)?;
    let active = config::load_user_config()
        .map_err(|e| e.to_string())?
        .active_project;
    ensure_proxy_restart_for_active_project(active.as_deref(), &project)?;
    render_and_save_compose(&project)?;
    let rt = speedwave_runtime::api::runtime::detect_runtime();
    rt.compose_up_service(&project, "proxy")
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone)]
enum CredentialAction {
    Keep,
    Delete,
    Write(String),
}

fn resolve_credential_action(
    field: Option<&Option<String>>,
    validate: impl Fn(&str) -> Result<String, String>,
    name: &str,
) -> Result<CredentialAction, String> {
    match field {
        None => Ok(CredentialAction::Keep),
        Some(None) => Ok(CredentialAction::Delete),
        Some(Some(raw)) => {
            let normalised = validate(raw).map_err(|e| format!("{name}: {e}"))?;
            if normalised.is_empty() {
                Ok(CredentialAction::Delete)
            } else {
                Ok(CredentialAction::Write(normalised))
            }
        }
    }
}

fn lookup_has_flag(
    user_config: &config::SpeedwaveUserConfig,
    active: &str,
    pick: impl Fn(&config::LlmConfig) -> bool,
) -> bool {
    user_config
        .projects
        .iter()
        .find(|p| p.name == active)
        .and_then(|p| p.claude.as_ref())
        .and_then(|c| c.llm.as_ref())
        .map(pick)
        .unwrap_or(false)
}

fn apply_credential_action(
    data_dir: &std::path::Path,
    project: &str,
    file: &str,
    action: &CredentialAction,
) -> anyhow::Result<()> {
    match action {
        CredentialAction::Keep => Ok(()),
        CredentialAction::Delete => {
            let name = local_llm_secret_name(project, file)?;
            SecretStore::open(data_dir)?.delete(&name)?;
            log::info!("removed local LLM {file} secret for project={project}");
            mirror_local_key_to_llm_namespace(data_dir, project, file, None)?;
            Ok(())
        }
        CredentialAction::Write(value) => {
            let name = local_llm_secret_name(project, file)?;
            SecretStore::open(data_dir)?.write(&name, value)?;
            log::info!(
                "stored local LLM {file} secret for project={project} ({} bytes)",
                value.len()
            );
            mirror_local_key_to_llm_namespace(data_dir, project, file, Some(value))?;
            Ok(())
        }
    }
}

fn local_llm_secret_name(project: &str, file: &str) -> anyhow::Result<SecretName> {
    match file {
        "api_key" => SecretName::local_llm_api_key(project),
        "custom_headers" => SecretName::local_llm_custom_headers(project),
        _ => anyhow::bail!("unknown local LLM credential '{file}'"),
    }
}

fn mirror_local_key_to_llm_namespace(
    data_dir: &std::path::Path,
    project: &str,
    file: &str,
    value: Option<&str>,
) -> anyhow::Result<()> {
    if file != "api_key" {
        return Ok(());
    }
    let result = match value {
        Some(v) => speedwave_runtime::api::compose::write_llm_provider_key_in(
            data_dir, project, "local", v,
        )
        .map(|_| ()),
        None => {
            speedwave_runtime::api::compose::remove_llm_provider_key_in(data_dir, project, "local")
        }
    };
    if let Err(e) = result {
        log::warn!("failed to mirror local api_key to llm namespace: {e}");
    }
    Ok(())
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
    use config::{ClaudeOverrides, LlmConfig, ProjectUserEntry, SpeedwaveUserConfig};

    fn recording_teardown(
        result: Option<String>,
    ) -> (
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        impl FnOnce(String) -> Option<String> + Send + 'static,
    ) {
        let torn_down = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = torn_down.clone();
        (torn_down, move |project| {
            record.lock().unwrap().push(project);
            result
        })
    }

    #[tokio::test]
    async fn a_switch_task_that_panics_tears_the_new_project_down_and_fails() {
        let (torn_down, teardown) = recording_teardown(None);
        let task =
            tokio::task::spawn_blocking(|| -> SwitchResult { panic!("the switch step panicked") });
        match finish_switch_task(task, "beta", teardown).await {
            SwitchResult::Failed {
                error,
                cleanup_error,
            } => {
                assert!(
                    error.starts_with("Project switch did not finish"),
                    "{error}"
                );
                assert_eq!(cleanup_error, None);
            }
            SwitchResult::Succeeded { .. } => {
                panic!("a panicked switch must not read as a finished one")
            }
        }
        assert_eq!(*torn_down.lock().unwrap(), vec!["beta".to_string()]);
    }

    #[tokio::test]
    async fn a_failed_teardown_after_a_panicked_switch_is_reported() {
        let (_, teardown) = recording_teardown(Some("teardown of 'beta' failed: boom".to_string()));
        let task =
            tokio::task::spawn_blocking(|| -> SwitchResult { panic!("the switch step panicked") });
        let SwitchResult::Failed { cleanup_error, .. } =
            finish_switch_task(task, "beta", teardown).await
        else {
            panic!("a panicked switch must fail");
        };
        assert_eq!(
            cleanup_error.as_deref(),
            Some("teardown of 'beta' failed: boom")
        );
    }

    #[tokio::test]
    async fn a_finished_switch_task_keeps_its_result_without_a_teardown() {
        let (torn_down, teardown) = recording_teardown(None);
        let task = tokio::task::spawn_blocking(|| SwitchResult::Succeeded {
            teardown: Some("alpha".to_string()),
        });
        let SwitchResult::Succeeded { teardown: previous } =
            finish_switch_task(task, "beta", teardown).await
        else {
            panic!("a finished switch must keep its result");
        };
        assert_eq!(previous.as_deref(), Some("alpha"));
        assert!(torn_down.lock().unwrap().is_empty());
    }

    #[test]
    fn add_project_clears_the_chat_sessions_on_a_blocking_thread() {
        let source = include_str!("containers_cmd.rs");
        let body = &source[source
            .find("pub async fn add_project(")
            .expect("add_project must exist")..];
        let body = &body[..body.find("\n}\n").expect("function end")];
        let clear = body
            .find("crate::clear_chat_sessions(")
            .expect("add_project must clear the chat sessions");
        let spawn = body[..clear]
            .rfind("spawn_blocking(")
            .expect("the clear must run on a blocking thread");
        assert!(
            !body[spawn..clear].contains(';'),
            "the clear must be the body of its spawn_blocking closure"
        );
    }

    #[test]
    fn start_container_errors_route_through_the_owning_helper() {
        let source = include_str!("containers_cmd.rs");
        for pat in [
            "setup_wizard::start_containers(proj).map_err",
            "setup_wizard::start_containers(&project).map_err",
        ] {
            let site = source
                .find(pat)
                .unwrap_or_else(|| panic!("call site '{pat}' must exist"));
            let end = speedwave_runtime::api::build::char_boundary_at_or_after(source, site + 300);
            assert!(
                source[site..end].contains("user_facing_engine_error"),
                "'{pat}' must route through build::user_facing_engine_error before Err(String)"
            );
        }
    }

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

    fn make_config_with_active_project() -> SpeedwaveUserConfig {
        SpeedwaveUserConfig {
            projects: vec![
                ProjectUserEntry {
                    name: "alpha".to_string(),
                    dir: "/tmp/alpha".to_string(),
                    claude: None,
                    integrations: None,
                    plugin_settings: None,
                    policy: None,
                    effort_pin: None,
                    read_only: false,
                },
                ProjectUserEntry {
                    name: "beta".to_string(),
                    dir: "/tmp/beta".to_string(),
                    claude: Some(ClaudeOverrides {
                        env: None,
                        settings: None,
                        llm: Some(LlmConfig {
                            provider: Some("anthropic".to_string()),
                            model: Some("claude-sonnet-4-6".to_string()),
                            base_url: None,
                            context_tokens: None,
                            has_api_key: false,
                            has_custom_headers: false,
                            ..Default::default()
                        }),
                    }),
                    integrations: None,
                    plugin_settings: None,
                    policy: None,
                    effort_pin: None,
                    read_only: false,
                },
            ],
            active_project: Some("alpha".to_string()),
            selected_ide: None,
            ui: None,
            telemetry: None,
        }
    }

    fn llm(provider: &str, model: Option<&str>, base_url: Option<&str>) -> LlmConfig {
        LlmConfig {
            provider: Some(provider.to_string()),
            model: model.map(str::to_string),
            base_url: base_url.map(str::to_string),
            ..Default::default()
        }
    }

    fn llm_update(provider: &str, model: Option<&str>, base_url: Option<&str>) -> LlmConfigUpdate {
        LlmConfigUpdate {
            provider: Some(provider.to_string()),
            model: model.map(str::to_string),
            base_url: base_url.map(str::to_string),
            ..Default::default()
        }
    }

    fn seeded_config_tempdir() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("tempdir");
        config::save_user_config_to(
            &make_config_with_active_project(),
            &tmp.path().join("config.json"),
        )
        .expect("seed config");
        tmp
    }

    #[test]
    fn apply_llm_config_happy_path_no_existing_claude() {
        let mut cfg = make_config_with_active_project();
        assert!(cfg.find_project("alpha").unwrap().claude.is_none());

        let result = apply_llm_config(
            &mut cfg,
            llm("ollama", Some("llama3.3"), Some("http://localhost:11434")),
        );
        assert!(result.is_ok());

        let project = cfg.find_project("alpha").unwrap();
        let llm = project.claude.as_ref().unwrap().llm.as_ref().unwrap();
        assert_eq!(llm.provider.as_deref(), Some("ollama"));
        assert_eq!(llm.model.as_deref(), Some("llama3.3"));
        assert_eq!(llm.base_url.as_deref(), Some("http://localhost:11434"));
    }

    #[test]
    fn apply_llm_config_happy_path_existing_claude_overrides() {
        let mut cfg = make_config_with_active_project();
        cfg.active_project = Some("beta".to_string());

        let result = apply_llm_config(&mut cfg, llm("ollama", Some("llama3.3"), None));
        assert!(result.is_ok());

        let project = cfg.find_project("beta").unwrap();
        let llm = project.claude.as_ref().unwrap().llm.as_ref().unwrap();
        assert_eq!(llm.provider.as_deref(), Some("ollama"));
        assert_eq!(llm.model.as_deref(), Some("llama3.3"));
        assert_eq!(llm.base_url, None);
    }

    #[test]
    fn apply_llm_config_all_none_clears_fields() {
        let mut cfg = make_config_with_active_project();
        cfg.active_project = Some("beta".to_string());

        let result = apply_llm_config(
            &mut cfg,
            LlmConfig {
                provider: None,
                model: None,
                base_url: None,
                context_tokens: None,
                has_api_key: false,
                has_custom_headers: false,
                ..Default::default()
            },
        );
        assert!(result.is_ok());

        let project = cfg.find_project("beta").unwrap();
        let llm = project.claude.as_ref().unwrap().llm.as_ref().unwrap();
        assert!(llm.provider.is_none());
        assert!(llm.model.is_none());
        assert!(llm.base_url.is_none());
    }

    #[test]
    fn apply_llm_config_error_no_active_project() {
        let mut cfg = SpeedwaveUserConfig {
            projects: vec![ProjectUserEntry {
                name: "alpha".to_string(),
                dir: "/tmp/alpha".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };

        let result = apply_llm_config(&mut cfg, llm("anthropic", None, None));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("No active project"),
            "expected 'No active project' error, got: {err}"
        );
    }

    #[test]
    fn apply_llm_config_error_active_project_not_in_list() {
        let mut cfg = SpeedwaveUserConfig {
            projects: vec![ProjectUserEntry {
                name: "alpha".to_string(),
                dir: "/tmp/alpha".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: Some("nonexistent".to_string()),
            selected_ide: None,
            ui: None,
            telemetry: None,
        };

        let result = apply_llm_config(&mut cfg, llm("anthropic", None, None));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("not found in config"),
            "expected 'not found in config' error, got: {err}"
        );
    }

    #[test]
    fn apply_llm_config_preserves_existing_env_and_settings() {
        let mut cfg = SpeedwaveUserConfig {
            projects: vec![ProjectUserEntry {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
                claude: Some(ClaudeOverrides {
                    env: Some(std::collections::HashMap::from([(
                        "KEY".to_string(),
                        "val".to_string(),
                    )])),
                    settings: Some(serde_json::json!({"foo": "bar"})),
                    llm: None,
                }),
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: Some("proj".to_string()),
            selected_ide: None,
            ui: None,
            telemetry: None,
        };

        apply_llm_config(&mut cfg, llm("ollama", Some("llama3.3"), None)).unwrap();

        let project = cfg.find_project("proj").unwrap();
        let claude = project.claude.as_ref().unwrap();
        assert!(claude.env.is_some(), "env should be preserved");
        assert_eq!(
            claude.env.as_ref().unwrap().get("KEY"),
            Some(&"val".to_string())
        );
        assert!(claude.settings.is_some(), "settings should be preserved");
        assert_eq!(
            claude.llm.as_ref().unwrap().provider.as_deref(),
            Some("ollama")
        );
    }

    #[test]
    fn apply_llm_config_rejects_local_provider_without_model() {
        let mut cfg = make_config_with_active_project();
        for provider in config::LOCAL_PROVIDERS {
            let err = apply_llm_config(&mut cfg, llm(provider, None, None)).unwrap_err();
            assert!(
                err.to_string().contains("requires a model name"),
                "provider={provider} must be rejected when model is None, got: {err}"
            );
        }
    }

    #[test]
    fn apply_llm_config_rejects_zero_context_tokens() {
        let mut cfg = make_config_with_active_project();
        let err = apply_llm_config(
            &mut cfg,
            LlmConfig {
                provider: Some("ollama".to_string()),
                model: Some("llama3.3".to_string()),
                base_url: Some("http://localhost:11434".to_string()),
                context_tokens: Some(0),
                has_api_key: false,
                has_custom_headers: false,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("context_tokens"),
            "zero context_tokens must be rejected, got: {err}"
        );
    }

    #[test]
    fn apply_llm_config_does_not_affect_other_projects() {
        let mut cfg = make_config_with_active_project();

        apply_llm_config(&mut cfg, llm("ollama", Some("llama3.3"), None)).unwrap();

        let beta = cfg.find_project("beta").unwrap();
        let beta_llm = beta.claude.as_ref().unwrap().llm.as_ref().unwrap();
        assert_eq!(beta_llm.provider.as_deref(), Some("anthropic"));
        assert_eq!(beta_llm.model.as_deref(), Some("claude-sonnet-4-6"));
    }

    #[tokio::test]
    async fn update_llm_config_rejects_local_provider_without_model() {
        assert!(
            !config::LOCAL_PROVIDERS.is_empty(),
            "LOCAL_PROVIDERS must list at least one provider — this test \
             iterates it"
        );
        for provider in config::LOCAL_PROVIDERS {
            for model in [None, Some(String::new())] {
                let result = update_llm_config(llm_update(
                    provider,
                    model.as_deref(),
                    Some("http://localhost:11434"),
                ))
                .await;
                let err = result.expect_err(&format!(
                    "provider={provider}, model={model:?} must be rejected \
                     but save succeeded"
                ));
                assert!(
                    err.contains("requires a model name"),
                    "provider={provider}, model={model:?} must fail with \
                     model-required error, got: {err}"
                );
            }
        }
    }

    #[tokio::test]
    async fn update_llm_config_accepts_anthropic_without_model() {
        let tmp = seeded_config_tempdir();
        let result =
            update_llm_config_in(tmp.path(), llm_update("anthropic", None, None), None).await;
        if let Err(err) = result {
            assert!(
                !err.contains("requires a model name"),
                "Anthropic with no model must not trigger the local-provider \
                 model-required guard, got: {err}"
            );
        }
    }

    #[test]
    fn settings_save_preserves_existing_entry_models() {
        let stored = [speedwave_runtime::api::config::LlmProviderEntry {
            id: "local".to_string(),
            kind: speedwave_runtime::api::config::LlmProviderKind::Local,
            base_url: Some("http://localhost:11434".to_string()),
            model: Some("llama3.3".to_string()),
            has_api_key: false,
            context_tokens: Some(128_000),
            has_custom_headers: false,
        }];
        let mut incoming = [speedwave_runtime::api::config::LlmProviderEntry {
            id: "local".to_string(),
            kind: speedwave_runtime::api::config::LlmProviderKind::Local,
            base_url: Some("http://localhost:11434".to_string()),
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }];

        preserve_stored_entry_models(&mut incoming, &stored);

        assert_eq!(
            incoming[0].model.as_deref(),
            Some("llama3.3"),
            "a settings save carrying no model must not erase the \
             stored entry model"
        );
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

    fn seeded_tempdir(cfg: &SpeedwaveUserConfig) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("tempdir");
        config::save_user_config_to(cfg, &tmp.path().join("config.json")).expect("seed config");
        tmp
    }

    fn seeded_config_tempdir_with_local_model(model: &str) -> tempfile::TempDir {
        let mut cfg = make_config_with_active_project();
        cfg.find_project_mut("alpha").unwrap().claude = Some(claude_with_local_model(model));
        seeded_tempdir(&cfg)
    }

    fn two_local_projects_tempdir() -> tempfile::TempDir {
        let mut cfg = make_config_with_active_project();
        for (name, model) in [("alpha", "llama-alpha"), ("beta", "llama-beta")] {
            cfg.find_project_mut(name).unwrap().claude = Some(claude_with_local_model(model));
        }
        seeded_tempdir(&cfg)
    }

    fn stored_llm(data_dir: &std::path::Path, project: &str) -> LlmConfig {
        config::load_user_config_from(&data_dir.join("config.json"))
            .unwrap()
            .find_project(project)
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.clone())
            .unwrap()
    }

    #[test]
    fn the_llm_form_loads_the_project_it_was_built_for_not_the_active_one() {
        let tmp = two_local_projects_tempdir();

        let named = get_llm_config_in(tmp.path(), Some("beta"), None).unwrap();
        let active = get_llm_config_in(tmp.path(), None, None).unwrap();

        assert_eq!(named.llm.providers[0].model.as_deref(), Some("llama-beta"));
        assert_eq!(
            active.llm.providers[0].model.as_deref(),
            Some("llama-alpha")
        );
    }

    #[test]
    fn the_llm_form_reads_key_presence_from_its_own_projects_tokens() {
        let tmp = two_local_projects_tempdir();
        speedwave_runtime::api::compose::write_llm_provider_key_in(
            tmp.path(),
            "beta",
            "local",
            "sk-b",
        )
        .unwrap();

        let named = get_llm_config_in(tmp.path(), Some("beta"), None).unwrap();
        let active = get_llm_config_in(tmp.path(), None, None).unwrap();

        assert!(named.llm.providers[0].has_api_key);
        assert!(!active.llm.providers[0].has_api_key);
    }

    #[test]
    fn the_llm_form_of_a_project_missing_from_the_config_loads_empty() {
        let tmp = two_local_projects_tempdir();

        let missing = get_llm_config_in(tmp.path(), Some("gamma"), None).unwrap();

        assert!(missing.llm.providers.is_empty());
        assert!(missing.llm.active.is_none());
    }

    #[test]
    fn the_policy_getter_reports_the_detector_opt_in() {
        let mut cfg = make_config_with_active_project();
        cfg.find_project_mut("beta").unwrap().policy = Some(config::PiiPolicyUserConfig {
            policies: Vec::new(),
            custom_policies: Vec::new(),
            pii_ner_enabled: Some(true),
        });
        let opted_in = seeded_tempdir(&cfg);
        assert!(
            get_security_policy_in(opted_in.path(), Some("beta"))
                .unwrap()
                .pii_ner_enabled
        );

        cfg.find_project_mut("beta").unwrap().policy = None;
        let default = seeded_tempdir(&cfg);
        assert!(
            !get_security_policy_in(default.path(), Some("beta"))
                .unwrap()
                .pii_ner_enabled
        );
    }

    #[test]
    fn the_policy_getter_resolves_the_named_projects_policy() {
        let mut cfg = make_config_with_active_project();
        cfg.find_project_mut("beta").unwrap().policy = Some(config::PiiPolicyUserConfig {
            policies: vec!["strict".to_string()],
            custom_policies: Vec::new(),
            pii_ner_enabled: None,
        });
        let tmp = seeded_tempdir(&cfg);

        let named = get_security_policy_in(tmp.path(), Some("beta")).unwrap();
        let active = get_security_policy_in(tmp.path(), None).unwrap();

        assert!(named.enabled_policies.contains(&"strict".to_string()));
        assert!(!active.enabled_policies.contains(&"strict".to_string()));
    }

    #[test]
    fn a_proxy_restart_is_only_for_the_active_project() {
        assert_eq!(
            ensure_proxy_restart_for_active_project(Some("alpha"), "alpha"),
            Ok(())
        );
        let other = ensure_proxy_restart_for_active_project(Some("beta"), "alpha").unwrap_err();
        assert!(
            other.contains("'beta'") && other.contains("'alpha'"),
            "{other}"
        );
        assert!(ensure_proxy_restart_for_active_project(None, "alpha").is_err());
    }

    #[test]
    fn the_security_section_loads_the_policy_of_its_own_project() {
        let mut cfg = make_config_with_active_project();
        cfg.find_project_mut("beta").unwrap().policy = Some(config::PiiPolicyUserConfig {
            policies: vec!["strict".to_string()],
            custom_policies: Vec::new(),
            pii_ner_enabled: None,
        });

        let named = stored_security_policy(&cfg, Some("beta")).unwrap();

        assert_eq!(named.policies, vec!["strict".to_string()]);
        assert!(stored_security_policy(&cfg, None).is_none());
        assert!(stored_security_policy(&cfg, Some("gamma")).is_none());
    }

    fn strict_policy_update() -> SecurityPolicyUpdate {
        SecurityPolicyUpdate {
            policies: vec!["strict".to_string()],
            custom_policies: Vec::new(),
            pii_ner_enabled: false,
        }
    }

    #[test]
    fn a_security_policy_save_for_the_project_a_switch_left_writes_nothing() {
        let tmp = two_local_projects_tempdir();
        let config_path = tmp.path().join("config.json");
        let before = std::fs::read_to_string(&config_path).unwrap();

        let err = update_security_policy_in(tmp.path(), &strict_policy_update(), Some("beta"))
            .unwrap_err();

        assert!(err.contains("not 'beta'"), "{err}");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), before);
    }

    #[test]
    fn a_security_policy_save_for_the_active_project_is_applied() {
        let tmp = two_local_projects_tempdir();

        update_security_policy_in(tmp.path(), &strict_policy_update(), Some("alpha")).unwrap();

        let saved = config::load_user_config_from(&tmp.path().join("config.json")).unwrap();
        let policy = saved.find_project("alpha").unwrap().policy.clone().unwrap();
        assert_eq!(policy.policies, vec!["strict".to_string()]);
        assert!(saved.find_project("beta").unwrap().policy.is_none());
    }

    #[test]
    fn a_logout_clears_the_provider_of_the_project_it_signed_out_whichever_is_active() {
        let tmp = two_local_projects_tempdir();

        clear_active_llm_provider_in(tmp.path(), Some("beta")).unwrap();

        assert!(stored_llm(tmp.path(), "beta").active.is_none());
        assert!(stored_llm(tmp.path(), "alpha").active.is_some());
    }

    #[test]
    fn a_logout_for_a_project_missing_from_the_config_writes_nothing() {
        let tmp = two_local_projects_tempdir();
        let config_path = tmp.path().join("config.json");
        let before = std::fs::read_to_string(&config_path).unwrap();

        let err = clear_active_llm_provider_in(tmp.path(), Some("gamma")).unwrap_err();

        assert!(err.contains("'gamma' not found"), "{err}");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), before);
    }

    #[test]
    fn a_logout_for_the_active_project_clears_only_its_provider() {
        let tmp = two_local_projects_tempdir();

        clear_active_llm_provider_in(tmp.path(), Some("alpha")).unwrap();

        assert!(stored_llm(tmp.path(), "alpha").active.is_none());
        assert!(stored_llm(tmp.path(), "beta").active.is_some());
    }

    #[tokio::test]
    async fn a_save_for_the_project_a_switch_left_probes_no_server() {
        let mut server = mockito::Server::new_async().await;
        let models = server
            .mock("GET", "/v1/models")
            .expect(0)
            .create_async()
            .await;
        let tmp = seeded_tempdir(&make_config_with_active_project());
        let mut update = local_update_for("beta");
        update.api_key = None;
        if let Some(providers) = update.providers.as_mut() {
            providers[0].base_url = Some(server.url());
            providers[0].model = None;
        }
        update.active = Some(speedwave_runtime::api::config::LlmActive {
            provider_id: "local".to_string(),
            model: None,
        });

        let err = update_llm_config_in(tmp.path(), update, None)
            .await
            .unwrap_err();

        assert!(err.contains("not 'beta'"), "{err}");
        models.assert_async().await;
    }

    #[test]
    fn a_save_for_the_active_project_or_for_no_named_project_goes_through() {
        assert!(ensure_saving_for_active_project("alpha", Some("alpha")).is_ok());
        assert!(ensure_saving_for_active_project("alpha", None).is_ok());
    }

    #[test]
    fn a_save_for_a_project_that_is_no_longer_active_is_refused() {
        let err = ensure_saving_for_active_project("beta", Some("alpha"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("'beta'") && err.contains("'alpha'"), "{err}");
    }

    fn local_update_for(project: &str) -> LlmConfigUpdate {
        LlmConfigUpdate {
            provider: Some("local".to_string()),
            api_key: Some(Some("sk-typed-in-the-form".to_string())),
            providers: Some(vec![speedwave_runtime::api::config::LlmProviderEntry {
                id: "local".to_string(),
                kind: speedwave_runtime::api::config::LlmProviderKind::Local,
                base_url: Some("http://localhost:11434".to_string()),
                model: Some("llama-new".to_string()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }]),
            active: Some(speedwave_runtime::api::config::LlmActive {
                provider_id: "local".to_string(),
                model: Some("llama-new".to_string()),
            }),
            project: Some(project.to_string()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_settings_save_for_the_project_a_switch_left_writes_nothing() {
        let tmp = seeded_config_tempdir_with_local_model("llama-old");
        let config_path = tmp.path().join("config.json");
        let before = std::fs::read_to_string(&config_path).expect("read seeded config");

        let err = update_llm_config_in(tmp.path(), local_update_for("beta"), None)
            .await
            .unwrap_err();

        assert!(err.contains("not 'beta'"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&config_path).expect("reread config"),
            before
        );
        assert!(
            !tmp.path().join("secrets").exists() && !tmp.path().join("secret-store.key").exists(),
            "the key typed in the form must not reach any project"
        );
    }

    #[tokio::test]
    async fn a_settings_save_for_the_active_project_is_applied() {
        let tmp = seeded_config_tempdir_with_local_model("llama-old");

        update_llm_config_in(tmp.path(), local_update_for("alpha"), None)
            .await
            .unwrap();

        let saved = config::load_user_config_from(&tmp.path().join("config.json")).unwrap();
        let llm = saved
            .projects
            .iter()
            .find(|p| p.name == "alpha")
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.as_ref())
            .unwrap();
        assert_eq!(llm.providers[0].model.as_deref(), Some("llama-new"));
        let store = SecretStore::open(tmp.path()).unwrap();
        let local_key = store
            .read(&SecretName::local_llm_api_key("alpha").unwrap())
            .unwrap();
        assert_eq!(
            local_key.as_deref().map(String::as_str),
            Some("sk-typed-in-the-form")
        );
        let mirrored = store
            .read(&SecretName::llm_provider_key("alpha", "local").unwrap())
            .unwrap();
        assert_eq!(
            mirrored.as_deref().map(String::as_str),
            Some("sk-typed-in-the-form")
        );
        assert!(
            crate::types::test_support::files_containing(tmp.path(), "sk-typed-in-the-form")
                .is_empty(),
            "the key must not appear in any plaintext file"
        );
    }

    fn provider_key_exists(data_dir: &std::path::Path, project: &str, provider: &str) -> bool {
        speedwave_secret_store::secret_exists_in(
            data_dir,
            &SecretName::llm_provider_key(project, provider).unwrap(),
        )
    }

    fn local_secret(data_dir: &std::path::Path, name: &SecretName) -> Option<String> {
        SecretStore::open(data_dir)
            .unwrap()
            .read(name)
            .unwrap()
            .map(|value| value.to_string())
    }

    #[test]
    fn writing_the_local_credentials_stores_them_encrypted_and_mirrors_the_api_key() {
        let tmp = tempfile::tempdir().unwrap();

        apply_credential_action(
            tmp.path(),
            "alpha",
            "api_key",
            &CredentialAction::Write("sk-LOCAL-SENTINEL".to_string()),
        )
        .unwrap();
        apply_credential_action(
            tmp.path(),
            "alpha",
            "custom_headers",
            &CredentialAction::Write("X-Team: HEADERS-SENTINEL".to_string()),
        )
        .unwrap();

        let api_key = SecretName::local_llm_api_key("alpha").unwrap();
        let headers = SecretName::local_llm_custom_headers("alpha").unwrap();
        assert_eq!(
            local_secret(tmp.path(), &api_key).as_deref(),
            Some("sk-LOCAL-SENTINEL")
        );
        assert_eq!(
            local_secret(tmp.path(), &headers).as_deref(),
            Some("X-Team: HEADERS-SENTINEL")
        );
        assert!(provider_key_exists(tmp.path(), "alpha", "local"));
        assert!(!provider_key_exists(tmp.path(), "alpha", "other"));
        for sentinel in ["LOCAL-SENTINEL", "HEADERS-SENTINEL"] {
            assert!(
                crate::types::test_support::files_containing(tmp.path(), sentinel).is_empty(),
                "{sentinel} must not appear in any plaintext file"
            );
        }
    }

    #[test]
    fn deleting_the_local_api_key_removes_it_and_its_mirror_but_keeps_the_headers() {
        let tmp = tempfile::tempdir().unwrap();
        for (file, value) in [("api_key", "sk-local"), ("custom_headers", "X-Team: a")] {
            apply_credential_action(
                tmp.path(),
                "alpha",
                file,
                &CredentialAction::Write(value.to_string()),
            )
            .unwrap();
        }

        apply_credential_action(tmp.path(), "alpha", "api_key", &CredentialAction::Delete).unwrap();

        let api_key = SecretName::local_llm_api_key("alpha").unwrap();
        let headers = SecretName::local_llm_custom_headers("alpha").unwrap();
        assert_eq!(local_secret(tmp.path(), &api_key), None);
        assert!(!provider_key_exists(tmp.path(), "alpha", "local"));
        assert_eq!(
            local_secret(tmp.path(), &headers).as_deref(),
            Some("X-Team: a")
        );
    }

    #[test]
    fn deleting_a_local_credential_that_was_never_stored_succeeds() {
        let tmp = tempfile::tempdir().unwrap();
        apply_credential_action(
            tmp.path(),
            "alpha",
            "custom_headers",
            &CredentialAction::Delete,
        )
        .unwrap();
    }

    #[test]
    fn keeping_a_local_credential_touches_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        apply_credential_action(tmp.path(), "alpha", "api_key", &CredentialAction::Keep).unwrap();
        assert!(!tmp.path().join("secrets").exists());
        assert!(!tmp.path().join("secret-store.key").exists());
    }

    #[test]
    fn an_unknown_local_credential_is_refused_without_echoing_the_value() {
        let tmp = tempfile::tempdir().unwrap();
        let err = apply_credential_action(
            tmp.path(),
            "alpha",
            "token",
            &CredentialAction::Write("VALUE-SENTINEL".to_string()),
        )
        .unwrap_err();
        assert!(!err.to_string().contains("VALUE-SENTINEL"));
        assert!(!tmp.path().join("secrets").exists());
    }

    #[test]
    fn a_provider_key_for_the_project_a_switch_left_is_not_written() {
        let tmp = seeded_config_tempdir_with_local_model("llama");

        let err =
            set_llm_provider_key_in(tmp.path(), "local", Some("sk-local"), Some("beta"), None)
                .unwrap_err();

        assert!(err.contains("not 'beta'"), "{err}");
        for project in ["alpha", "beta"] {
            assert!(
                !provider_key_exists(tmp.path(), project, "local"),
                "{project} must not get the key"
            );
        }
    }

    #[test]
    fn a_saved_provider_key_restages_the_active_project_after_the_write() {
        let tmp = seeded_config_tempdir_with_local_model("llama");
        let restaged = std::cell::RefCell::new(Vec::new());

        set_llm_provider_key_then(
            tmp.path(),
            "local",
            Some("sk-local"),
            Some("alpha"),
            None,
            |p| {
                restaged
                    .borrow_mut()
                    .push((p.to_string(), provider_key_exists(tmp.path(), p, "local")));
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(*restaged.borrow(), vec![("alpha".to_string(), true)]);
    }

    #[test]
    fn a_failed_restage_after_a_provider_key_change_keeps_the_key_and_is_reported() {
        let tmp = seeded_config_tempdir_with_local_model("llama");

        let restage_error =
            set_llm_provider_key_then(tmp.path(), "local", Some("sk-local"), None, None, |_| {
                Err("engine did not answer".to_string())
            })
            .unwrap();

        assert_eq!(restage_error, Some("engine did not answer".to_string()));
        assert!(provider_key_exists(tmp.path(), "alpha", "local"));
    }

    #[test]
    fn a_refused_provider_key_change_is_not_restaged() {
        let tmp = seeded_config_tempdir_with_local_model("llama");
        let restaged = std::cell::Cell::new(false);

        let err = set_llm_provider_key_then(
            tmp.path(),
            "local",
            Some("sk-local"),
            Some("beta"),
            None,
            |_| {
                restaged.set(true);
                Ok(())
            },
        )
        .unwrap_err();

        assert!(err.contains("not 'beta'"), "{err}");
        assert!(!restaged.get());
    }

    #[test]
    fn a_provider_key_for_the_active_project_is_written_and_flagged() {
        let tmp = seeded_config_tempdir_with_local_model("llama");

        let changed =
            set_llm_provider_key_in(tmp.path(), "local", Some("sk-local"), Some("alpha"), None)
                .unwrap();

        assert_eq!(changed, "alpha");
        assert!(provider_key_exists(tmp.path(), "alpha", "local"));
        let stored = SecretStore::open(tmp.path())
            .unwrap()
            .read(&SecretName::llm_provider_key("alpha", "local").unwrap())
            .unwrap();
        assert_eq!(stored.as_deref().map(String::as_str), Some("sk-local"));
        assert!(
            crate::types::test_support::files_containing(tmp.path(), "sk-local").is_empty(),
            "the provider key must not appear in any plaintext file"
        );
        let saved = config::load_user_config_from(&tmp.path().join("config.json")).unwrap();
        let local = saved
            .projects
            .iter()
            .find(|p| p.name == "alpha")
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.as_ref())
            .and_then(|l| l.providers.iter().find(|e| e.id == "local"))
            .unwrap();
        assert!(local.has_api_key);
    }

    #[tokio::test]
    async fn a_settings_save_that_auto_selects_a_local_model_saves_its_window() {
        let mut litellm = mockito::Server::new_async().await;
        let _models = litellm
            .mock("GET", "/v1/models")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(
                r#"{"data":[{"id":"gemma-4-26b-a4b","object":"model","max_input_tokens":262144}]}"#,
            )
            .create_async()
            .await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().to_path_buf();
        config::save_user_config_to(
            &cfg_with_providers("local", None, Vec::new()),
            &data_dir.join("config.json"),
        )
        .expect("seed config");
        let update = LlmConfigUpdate {
            providers: Some(vec![speedwave_runtime::api::config::LlmProviderEntry {
                id: "local".to_string(),
                kind: speedwave_runtime::api::config::LlmProviderKind::Local,
                base_url: Some(litellm.url()),
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }]),
            active: Some(speedwave_runtime::api::config::LlmActive {
                provider_id: "local".to_string(),
                model: None,
            }),
            ..Default::default()
        };

        update_llm_config_in(&data_dir, update, None)
            .await
            .expect("the save must succeed");

        let saved = config::load_user_config_from(&data_dir.join("config.json")).unwrap();
        let entry = &saved
            .find_project("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap()
            .providers[0];
        assert_eq!(entry.model.as_deref(), Some("gemma-4-26b-a4b"));
        assert_eq!(entry.context_tokens, Some(262_144));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn update_llm_config_in_reconciles_models_under_the_lock_not_a_pre_lock_snapshot() {
        let tmp = seeded_config_tempdir_with_local_model("llama-old");
        let data_dir = tmp.path().to_path_buf();
        let config_path = data_dir.join("config.json");

        let lock_path = data_dir.join("config.lock");
        let lock_file = std::fs::File::create(&lock_path).expect("create lock file");
        fs2::FileExt::lock_exclusive(&lock_file).expect("acquire external lock");

        let update = LlmConfigUpdate {
            providers: Some(vec![speedwave_runtime::api::config::LlmProviderEntry {
                id: "local".to_string(),
                kind: speedwave_runtime::api::config::LlmProviderKind::Local,
                base_url: Some("http://localhost:11434".to_string()),
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }]),
            active: Some(speedwave_runtime::api::config::LlmActive {
                provider_id: "local".to_string(),
                model: None,
            }),
            ..Default::default()
        };

        let call_data_dir = data_dir.clone();
        let handle =
            tokio::spawn(async move { update_llm_config_in(&call_data_dir, update, None).await });

        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        let mut cfg = config::load_user_config_from(&config_path).expect("reload seeded config");
        {
            let project = cfg.find_project_mut("alpha").unwrap();
            let llm = project.claude.as_mut().unwrap().llm.as_mut().unwrap();
            llm.providers[0].model = Some("llama-new".to_string());
            llm.active.as_mut().unwrap().model = Some("llama-new".to_string());
        }
        config::save_user_config_to(&cfg, &config_path).expect("write concurrent update");

        fs2::FileExt::unlock(&lock_file).expect("release external lock");
        drop(lock_file);

        handle
            .await
            .expect("task join")
            .expect("update must succeed");

        let final_cfg = config::load_user_config_from(&config_path).expect("reload final config");
        let final_llm = final_cfg
            .find_project("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
        assert_eq!(
            final_llm.providers[0].model.as_deref(),
            Some("llama-new"),
            "the persisted model must come from the on-disk state read UNDER \
             the config lock, not the pre-lock snapshot — a concurrent save's \
             model change must never be silently reverted"
        );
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

    fn saved_alpha_llm(data_dir: &std::path::Path) -> config::LlmConfig {
        config::load_user_config_from(&data_dir.join("config.json"))
            .expect("reload saved config")
            .find_project("alpha")
            .and_then(|p| p.claude.as_ref())
            .and_then(|c| c.llm.clone())
            .expect("saved llm block")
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

    fn tempdir_with_stored_providers(active: &str) -> tempfile::TempDir {
        let mut cfg = make_config_with_active_project();
        cfg.find_project_mut("alpha").unwrap().claude = Some(ClaudeOverrides {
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
        });
        seeded_tempdir(&cfg)
    }

    fn provider_ids(llm: &LlmConfig) -> Vec<&str> {
        llm.providers.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn under_the_policy_the_llm_form_gets_the_restricted_config_and_the_managed_flag() {
        let tmp = tempdir_with_stored_providers("openrouter");
        let policy = crate::llm_cmd::test_support::llm_egress_policy();

        let resp = get_llm_config_in(tmp.path(), None, Some(&policy)).unwrap();

        assert_eq!(provider_ids(&resp.llm), vec!["anthropic"]);
        assert!(resp.llm.active.is_none());
        assert_eq!(
            serde_json::to_value(&resp).unwrap()["managed_by_policy"],
            true
        );
    }

    #[test]
    fn without_the_policy_the_llm_form_keeps_every_provider_and_omits_the_flag() {
        let tmp = tempdir_with_stored_providers("openrouter");

        let resp = get_llm_config_in(tmp.path(), None, None).unwrap();

        assert_eq!(provider_ids(&resp.llm), vec!["anthropic", "openrouter"]);
        assert!(serde_json::to_value(&resp)
            .unwrap()
            .get("managed_by_policy")
            .is_none());
    }

    #[tokio::test]
    async fn under_the_policy_a_refused_update_writes_nothing() {
        let tmp = tempdir_with_stored_providers("anthropic");
        let before = std::fs::read_to_string(tmp.path().join("config.json")).unwrap();
        let policy = crate::llm_cmd::test_support::llm_egress_policy();
        let update = LlmConfigUpdate {
            providers: Some(vec![anthropic_entry_with_model("claude-opus-4-6")]),
            active: Some(active_provider("anthropic")),
            api_key: Some(Some("sk-local".to_string())),
            ..Default::default()
        };

        let err = update_llm_config_in(tmp.path(), update, Some(&policy))
            .await
            .unwrap_err();

        assert_eq!(err, MANAGED_REFUSAL);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("config.json")).unwrap(),
            before
        );
        assert!(!tmp.path().join("secrets").exists());
    }

    #[tokio::test]
    async fn under_the_policy_selecting_anthropic_saves_and_keeps_the_other_stored_entries() {
        let tmp = tempdir_with_stored_providers("openrouter");
        let policy = crate::llm_cmd::test_support::llm_egress_policy();
        let update = LlmConfigUpdate {
            providers: Some(vec![anthropic_entry_with_model("claude-opus-4-6")]),
            active: Some(active_provider("anthropic")),
            ..Default::default()
        };

        update_llm_config_in(tmp.path(), update, Some(&policy))
            .await
            .expect("selecting Anthropic must be allowed");

        let stored = saved_alpha_llm(tmp.path());
        assert_eq!(stored.active.clone().unwrap().provider_id, "anthropic");
        assert_eq!(provider_ids(&stored), vec!["anthropic", "openrouter"]);
    }

    #[test]
    fn under_the_policy_a_non_anthropic_provider_key_is_refused_and_not_written() {
        let tmp = tempdir_with_stored_providers("anthropic");
        let policy = crate::llm_cmd::test_support::llm_egress_policy();

        let err = set_llm_provider_key_in(
            tmp.path(),
            "openrouter",
            Some("sk-or-x"),
            None,
            Some(&policy),
        )
        .unwrap_err();

        assert_eq!(err, MANAGED_REFUSAL);
        assert!(!provider_key_exists(tmp.path(), "alpha", "openrouter"));
    }

    #[test]
    fn under_the_policy_an_anthropic_provider_key_is_still_saved() {
        let tmp = tempdir_with_stored_providers("anthropic");
        let policy = crate::llm_cmd::test_support::llm_egress_policy();

        set_llm_provider_key_in(
            tmp.path(),
            "anthropic",
            Some("sk-ant-x"),
            None,
            Some(&policy),
        )
        .unwrap();

        assert!(provider_key_exists(tmp.path(), "alpha", "anthropic"));
    }

    #[test]
    fn under_the_policy_the_model_selector_has_no_active_provider_for_a_stored_openrouter() {
        let mut cfg = make_config_with_active_project();
        cfg.find_project_mut("alpha").unwrap().claude = Some(ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(LlmConfig {
                schema_version: Some(config::LLM_SCHEMA_VERSION),
                providers: vec![openrouter_entry()],
                active: Some(active_provider("openrouter")),
                ..Default::default()
            }),
        });
        let policy = crate::llm_cmd::test_support::llm_egress_policy();
        assert!(active_provider_summary_from(&cfg, "alpha").is_ok());

        speedwave_runtime::api::llm_policy::restrict_user_config(&mut cfg, Some(&policy));

        assert!(active_provider_summary_from(&cfg, "alpha").is_err());
    }

    #[tokio::test]
    async fn update_llm_config_in_stores_no_model_for_the_active_anthropic_entry() {
        let tmp = seeded_config_tempdir();
        let update = LlmConfigUpdate {
            providers: Some(vec![anthropic_entry_with_model("claude-opus-4-6")]),
            active: Some(config::LlmActive {
                provider_id: "anthropic".to_string(),
                model: Some("claude-opus-4-6".to_string()),
            }),
            ..Default::default()
        };

        update_llm_config_in(tmp.path(), update, None)
            .await
            .expect("save must succeed");

        let llm = saved_alpha_llm(tmp.path());
        assert_eq!(llm.providers[0].model, None);
        assert_eq!(llm.active.as_ref().unwrap().model, None);
        assert_eq!(llm.model, None);
    }

    #[tokio::test]
    async fn update_llm_config_in_stores_no_model_for_an_inactive_anthropic_entry() {
        let tmp = seeded_config_tempdir();
        let update = LlmConfigUpdate {
            providers: Some(vec![
                anthropic_entry_with_model("claude-opus-4-8"),
                config::LlmProviderEntry {
                    id: "local".to_string(),
                    kind: config::LlmProviderKind::Local,
                    base_url: Some("http://localhost:11434".to_string()),
                    model: Some("llama3.3".to_string()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ]),
            active: Some(config::LlmActive {
                provider_id: "local".to_string(),
                model: Some("llama3.3".to_string()),
            }),
            ..Default::default()
        };

        update_llm_config_in(tmp.path(), update, None)
            .await
            .expect("save must succeed");

        let llm = saved_alpha_llm(tmp.path());
        let anthropic = llm.providers.iter().find(|p| p.id == "anthropic").unwrap();
        assert_eq!(anthropic.model, None);
        assert_eq!(llm.effective_active_model().as_deref(), Some("llama3.3"));
    }

    #[tokio::test]
    async fn update_llm_config_rejects_model_with_flag_prefix() {
        let result = update_llm_config(llm_update(
            "ollama",
            Some("--dangerously-skip-permissions"),
            Some("http://localhost:11434"),
        ))
        .await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            err.to_lowercase().contains("flag"),
            "Error must reference the flag collision, got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_rejects_model_with_single_dash_prefix() {
        let result = update_llm_config(llm_update(
            "ollama",
            Some("-h"),
            Some("http://localhost:11434"),
        ))
        .await;
        assert!(result.is_err());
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
    ) -> SpeedwaveUserConfig {
        let mut cfg = make_config_with_active_project();
        let project = cfg.find_project_mut("alpha").unwrap();
        project.claude = Some(ClaudeOverrides {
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
        });
        cfg
    }

    #[test]
    fn apply_set_provider_model_happy_path_sets_entry_and_syncs_active() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = cfg_with_providers(
            "openrouter",
            Some("anthropic/claude-sonnet-4-6"),
            vec![v2_entry("openrouter", K::OpenRouter, None)],
        );
        apply_set_provider_model(
            &mut cfg,
            "alpha",
            "openrouter",
            "anthropic/claude-opus-4-8",
            None,
        )
        .unwrap();
        let llm = cfg
            .find_project_mut("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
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
        let err =
            apply_set_provider_model(&mut cfg, "alpha", "ghost", "some-model", None).unwrap_err();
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
        let err = apply_set_provider_model(&mut cfg, "alpha", "anthropic", "claude-opus-4-8", None)
            .unwrap_err();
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
        let err = apply_set_provider_model(&mut cfg, "alpha", "local", "   ", None).unwrap_err();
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
        let err = apply_set_provider_model(&mut cfg, "alpha", "anthropic", "openrouter/x", None)
            .unwrap_err();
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
        apply_set_provider_model(&mut cfg, "alpha", "local", "llama3.3", None).unwrap();
        let llm = cfg
            .find_project_mut("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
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
        apply_set_provider_model(&mut cfg, "alpha", "local", "mixtral", None).unwrap();
        apply_set_provider_model(&mut cfg, "alpha", "local", "llama4", None).unwrap();
        let llm = cfg
            .find_project_mut("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
        assert_eq!(
            llm.providers.iter().find(|p| p.id == "local").unwrap().model.as_deref(),
            Some("llama4"),
            "the later call must win, serialized the same way two rapid IPC calls serialize through with_config_lock"
        );
        assert_eq!(
            llm.active.as_ref().unwrap().model.as_deref(),
            Some("llama4")
        );
    }

    #[test]
    fn set_provider_model_command_delegates_to_data_dir_variant() {
        let src = include_str!("containers_cmd.rs");
        let start = src
            .find("pub fn set_provider_model(")
            .expect("set_provider_model command must exist");
        let body = &src[start..src[start..].find("\n}\n").map(|i| start + i).unwrap()];
        assert!(
            body.contains("set_provider_model_in("),
            "must delegate to the data_dir-parameterized variant"
        );
        assert!(
            // SSOT-allow: asserting on the literal token in source, not a call.
            body.contains("speedwave_runtime::api::consts::data_dir()"),
            "must pass the process-wide data_dir SSOT"
        );
    }

    #[test]
    fn set_provider_model_in_uses_lock_and_saves() {
        let src = include_str!("containers_cmd.rs");
        let start = src
            .find("fn set_provider_model_in(")
            .expect("set_provider_model_in must exist");
        let body = &src[start..src[start..].find("\n}\n").map(|i| start + i).unwrap()];
        assert!(
            body.contains("with_config_lock_in"),
            "must use the data_dir-parameterized config lock"
        );
        assert!(body.contains("save_user_config_to"), "must persist");
        assert!(
            body.contains("apply_set_provider_model"),
            "must delegate to the pure helper"
        );
        assert!(
            body.contains("sync_llm_legacy_fields"),
            "must sync legacy flat fields, like every other LLM config mutation path"
        );
    }

    #[test]
    fn set_provider_model_in_persists_to_injected_data_dir_only() {
        let tmp = seeded_config_tempdir_with_local_model("llama-old");
        let data_dir = tmp.path().to_path_buf();

        set_provider_model_in(
            &data_dir,
            "alpha".to_string(),
            "local".to_string(),
            "llama-new".to_string(),
            None,
        )
        .expect("set_provider_model_in must succeed");

        let final_cfg = config::load_user_config_from(&data_dir.join("config.json"))
            .expect("reload injected-dir config");
        let llm = final_cfg
            .find_project("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
        assert_eq!(
            llm.providers
                .iter()
                .find(|p| p.id == "local")
                .unwrap()
                .model
                .as_deref(),
            Some("llama-new"),
            "the picked model must persist to the injected tmp config"
        );
    }

    #[test]
    fn set_provider_model_in_syncs_legacy_flat_fields() {
        let tmp = seeded_config_tempdir_with_local_model("llama-old");
        let data_dir = tmp.path().to_path_buf();
        {
            let config_path = data_dir.join("config.json");
            let mut cfg = config::load_user_config_from(&config_path).unwrap();
            {
                let llm = cfg
                    .find_project_mut("alpha")
                    .unwrap()
                    .claude
                    .as_mut()
                    .unwrap()
                    .llm
                    .as_mut()
                    .unwrap();
                llm.proxy_enabled = Some(false);
            }
            config::save_user_config_to(&cfg, &config_path).unwrap();
        }

        set_provider_model_in(
            &data_dir,
            "alpha".to_string(),
            "local".to_string(),
            "llama-new".to_string(),
            None,
        )
        .expect("set_provider_model_in must succeed");

        let final_cfg = config::load_user_config_from(&data_dir.join("config.json"))
            .expect("reload injected-dir config");
        let llm = final_cfg
            .find_project("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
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
        let err =
            apply_set_provider_model(&mut cfg, "alpha", "local", "   \t  ", None).unwrap_err();
        assert!(err.to_string().contains("model"), "got: {err}");
    }

    #[tokio::test]
    async fn update_llm_config_in_whitespace_only_provider_model_still_requires_model() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().to_path_buf();
        config::save_user_config_to(
            &make_config_with_active_project(),
            &data_dir.join("config.json"),
        )
        .expect("seed config");

        let update = LlmConfigUpdate {
            provider: Some("local".to_string()),
            model: None,
            providers: Some(vec![speedwave_runtime::api::config::LlmProviderEntry {
                id: "local".to_string(),
                kind: speedwave_runtime::api::config::LlmProviderKind::Local,
                base_url: Some("http://127.0.0.1:11434".to_string()),
                model: Some("   ".to_string()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }]),
            active: Some(speedwave_runtime::api::config::LlmActive {
                provider_id: "local".to_string(),
                model: None,
            }),
            ..Default::default()
        };

        let err = update_llm_config_in(&data_dir, update, None)
            .await
            .expect_err("a whitespace-only model must not satisfy the model-required guard");
        assert!(err.contains("requires a model name"), "got: {err}");
    }

    #[test]
    fn active_provider_summary_reflects_effective_active_model() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut cfg = make_config_with_active_project();
        let project = cfg.find_project_mut("alpha").unwrap();
        project.claude = Some(ClaudeOverrides {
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
        });

        let summary = active_provider_summary_from(&cfg, "alpha").unwrap();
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
        let cfg = make_config_with_active_project();

        let err = active_provider_summary_from(&cfg, "alpha").unwrap_err();
        assert!(err.contains("no active provider"), "got: {err}");
    }

    #[test]
    fn active_provider_summary_rejects_unknown_project() {
        let cfg = make_config_with_active_project();

        let err = active_provider_summary_from(&cfg, "does-not-exist").unwrap_err();
        assert!(err.contains("does-not-exist"), "got: {err}");
    }

    #[test]
    fn canonicalize_provider_base_urls_rewrites_only_local_loopback() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let alias = speedwave_runtime::api::consts::HOST_GATEWAY_ALIAS;
        let mut providers = vec![
            v2_entry("local", K::Local, Some("http://127.0.0.1:1234")),
            v2_entry("local2", K::Local, Some("http://localhost:11434")),
            v2_entry("remote", K::Local, Some("http://192.168.5.10:1234")),
            v2_entry("anthropic", K::AnthropicOauth, None),
            v2_entry("openrouter", K::OpenRouter, None),
        ];
        canonicalize_provider_base_urls(&mut providers);
        assert_eq!(
            providers[0].base_url.as_deref(),
            Some(format!("http://{alias}:1234/").as_str())
        );
        assert_eq!(
            providers[1].base_url.as_deref(),
            Some(format!("http://{alias}:11434/").as_str())
        );
        assert_eq!(
            providers[2].base_url.as_deref(),
            Some("http://192.168.5.10:1234"),
            "real LAN server must not be rewritten"
        );
        assert_eq!(providers[3].base_url, None);
        assert_eq!(providers[4].base_url, None);
    }

    #[test]
    fn canonicalize_provider_base_urls_is_idempotent() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let alias = speedwave_runtime::api::consts::HOST_GATEWAY_ALIAS;
        let canonical = format!("http://{alias}:1234/");
        let mut providers = vec![v2_entry("local", K::Local, Some(&canonical))];
        canonicalize_provider_base_urls(&mut providers);
        assert_eq!(providers[0].base_url.as_deref(), Some(canonical.as_str()));
    }

    #[test]
    fn validate_provider_entries_rejects_flag_shaped_model() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut entry = v2_entry("openrouter", K::OpenRouter, None);
        entry.model = Some("--dangerously-skip".to_string());
        let err = validate_provider_entries(&[entry]).unwrap_err();
        assert!(err.contains("must not start with '-'"));

        let mut ok = v2_entry("openrouter", K::OpenRouter, None);
        ok.model = Some("deepseek/deepseek-v4-flash".to_string());
        assert!(validate_provider_entries(&[ok]).is_ok());
    }

    #[test]
    fn validate_provider_entries_accepts_a_valid_mix() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let providers = vec![
            v2_entry("anthropic", K::AnthropicOauth, None),
            v2_entry("openrouter", K::OpenRouter, None),
            v2_entry("local", K::Local, Some("http://host.docker.internal:9000")),
        ];
        assert!(validate_provider_entries(&providers).is_ok());
    }

    #[test]
    fn validate_provider_entries_rejects_bad_slug_and_duplicates() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let err =
            validate_provider_entries(&[v2_entry("Bad.Id", K::OpenRouter, None)]).unwrap_err();
        assert!(err.contains("Bad.Id"), "slug error must name the id: {err}");

        let err = validate_provider_entries(&[
            v2_entry("dup", K::OpenRouter, None),
            v2_entry("dup", K::OpenRouter, None),
        ])
        .unwrap_err();
        assert!(err.contains("duplicate"), "got: {err}");
    }

    #[test]
    fn validate_provider_entries_rejects_missing_or_ssrf_url() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let err = validate_provider_entries(&[v2_entry("local", K::Local, None)]).unwrap_err();
        assert!(err.contains("requires a base URL"), "got: {err}");
        assert!(validate_provider_entries(&[v2_entry(
            "local",
            K::Local,
            Some("http://169.254.169.254")
        )])
        .is_err());
        assert!(validate_provider_entries(&[v2_entry(
            "remote",
            K::Local,
            Some("http://user:pass@example.com")
        )])
        .is_err());
    }

    struct FakeProbe(Result<Vec<&'static str>, &'static str>);

    #[async_trait::async_trait]
    impl ModelAutoDefaultProbe for FakeProbe {
        async fn first_local_model(
            &self,
            _entry_id: &str,
            _base_url: &str,
        ) -> Result<crate::llm_cmd::discovery::DiscoveredModel, String> {
            match &self.0 {
                Ok(models) => models
                    .first()
                    .map(|m| crate::llm_cmd::discovery::DiscoveredModel {
                        id: m.to_string(),
                        context_tokens: None,
                    })
                    .ok_or_else(|| "empty".to_string()),
                Err(e) => Err(e.to_string()),
            }
        }
    }

    struct WindowProbe(u32);

    #[async_trait::async_trait]
    impl ModelAutoDefaultProbe for WindowProbe {
        async fn first_local_model(
            &self,
            _entry_id: &str,
            _base_url: &str,
        ) -> Result<crate::llm_cmd::discovery::DiscoveredModel, String> {
            Ok(crate::llm_cmd::discovery::DiscoveredModel {
                id: "gemma-4-26b-a4b".to_string(),
                context_tokens: Some(self.0),
            })
        }
    }

    #[test]
    fn transient_credential_extracts_only_a_non_empty_value() {
        assert_eq!(transient_credential(&None), None);
        assert_eq!(transient_credential(&Some(None)), None);
        assert_eq!(transient_credential(&Some(Some("  ".into()))), None);
        assert_eq!(
            transient_credential(&Some(Some(" sk-x ".into()))),
            Some("sk-x")
        );
    }

    #[tokio::test]
    async fn live_probe_forwards_the_transient_api_key_a_fresh_save_carries() {
        let mut keyed = mockito::Server::new_async().await;
        let _authed = keyed
            .mock("GET", "/v1/models")
            .match_header("authorization", "Bearer sk-fresh")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"data":[{"id":"first-model"},{"id":"second-model"}]}"#)
            .create_async()
            .await;
        let with_key = LiveModelAutoDefaultProbe {
            active_project: None,
            transient_api_key: Some("sk-fresh"),
            transient_custom_headers: None,
        };
        assert_eq!(
            with_key
                .first_local_model("local", &keyed.url())
                .await
                .map(|m| m.id),
            Ok("first-model".to_string())
        );

        let mut rejecting = mockito::Server::new_async().await;
        let _unauthed = rejecting
            .mock("GET", "/v1/models")
            .with_status(401)
            .create_async()
            .await;
        let without_key = LiveModelAutoDefaultProbe {
            active_project: None,
            transient_api_key: None,
            transient_custom_headers: None,
        };
        assert!(without_key
            .first_local_model("local", &rejecting.url())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn or_entry_without_model_gets_default() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut providers = vec![v2_entry("openrouter", K::OpenRouter, None)];
        let probe = FakeProbe(Ok(vec!["unused"]));
        apply_model_auto_defaults(&mut providers, &probe)
            .await
            .unwrap();
        assert_eq!(
            providers[0].model.as_deref(),
            Some(speedwave_runtime::api::consts::OPENROUTER_DEFAULT_MODEL)
        );
    }

    #[tokio::test]
    async fn local_entry_without_model_uses_first_probe_result() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut providers = vec![v2_entry(
            "local",
            K::Local,
            Some("http://host.docker.internal:11434"),
        )];
        let probe = FakeProbe(Ok(vec!["llama-3.3-70b", "llama-3.1-8b"]));
        apply_model_auto_defaults(&mut providers, &probe)
            .await
            .unwrap();
        assert_eq!(providers[0].model.as_deref(), Some("llama-3.3-70b"));
    }

    #[tokio::test]
    async fn an_auto_selected_local_model_brings_its_window() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut unknown = vec![v2_entry("local", K::Local, Some("https://litellm.example"))];
        apply_model_auto_defaults(&mut unknown, &WindowProbe(262_144))
            .await
            .unwrap();
        assert_eq!(unknown[0].model.as_deref(), Some("gemma-4-26b-a4b"));
        assert_eq!(unknown[0].context_tokens, Some(262_144));

        let mut set_by_hand = vec![v2_entry("local", K::Local, Some("https://litellm.example"))];
        set_by_hand[0].context_tokens = Some(32_768);
        apply_model_auto_defaults(&mut set_by_hand, &WindowProbe(262_144))
            .await
            .unwrap();
        assert_eq!(set_by_hand[0].context_tokens, Some(32_768));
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

    fn local_window(cfg: &SpeedwaveUserConfig) -> Option<u32> {
        cfg.find_project("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap()
            .providers[0]
            .context_tokens
    }

    #[test]
    fn a_settings_save_of_the_stored_model_keeps_its_window() {
        let stored = vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))];

        let mut same_model = vec![local_entry_with("gemma-4-26b-a4b", None)];
        preserve_stored_entry_models(&mut same_model, &stored);
        assert_eq!(same_model[0].context_tokens, Some(262_144));

        let mut other_model = vec![local_entry_with("qwen3.8-27b", None)];
        preserve_stored_entry_models(&mut other_model, &stored);
        assert_eq!(other_model[0].model.as_deref(), Some("qwen3.8-27b"));
        assert_eq!(other_model[0].context_tokens, None);

        let mut no_model = vec![v2_entry(
            "local",
            speedwave_runtime::api::config::LlmProviderKind::Local,
            Some("https://litellm.example"),
        )];
        preserve_stored_entry_models(&mut no_model, &stored);
        assert_eq!(no_model[0].model.as_deref(), Some("gemma-4-26b-a4b"));
        assert_eq!(no_model[0].context_tokens, Some(262_144));
    }

    #[test]
    fn a_picked_model_saves_its_window() {
        let mut cfg = cfg_with_providers(
            "local",
            Some("qwen3.8-27b"),
            vec![local_entry_with("qwen3.8-27b", None)],
        );
        apply_set_provider_model(&mut cfg, "alpha", "local", "gemma-4-26b-a4b", Some(262_144))
            .unwrap();
        assert_eq!(local_window(&cfg), Some(262_144));
    }

    #[test]
    fn a_picked_model_without_a_known_window_drops_the_previous_models_window() {
        let mut cfg = cfg_with_providers(
            "local",
            Some("gemma-4-26b-a4b"),
            vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))],
        );
        apply_set_provider_model(&mut cfg, "alpha", "local", "qwen3-coder-30b", None).unwrap();
        assert_eq!(local_window(&cfg), None);

        let mut zero = cfg_with_providers(
            "local",
            Some("gemma-4-26b-a4b"),
            vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))],
        );
        apply_set_provider_model(&mut zero, "alpha", "local", "qwen3-coder-30b", Some(0)).unwrap();
        assert_eq!(local_window(&zero), None, "a zero window reads as unknown");
    }

    #[test]
    fn re_picking_the_same_model_without_a_window_keeps_its_window() {
        let mut cfg = cfg_with_providers(
            "local",
            Some("gemma-4-26b-a4b"),
            vec![local_entry_with("gemma-4-26b-a4b", Some(262_144))],
        );
        apply_set_provider_model(&mut cfg, "alpha", "local", "gemma-4-26b-a4b", None).unwrap();
        assert_eq!(local_window(&cfg), Some(262_144));
    }

    #[test]
    fn a_picked_window_reaches_the_saved_config_and_the_active_legacy_field() {
        let tmp = seeded_config_tempdir_with_local_model("llama-old");
        let data_dir = tmp.path().to_path_buf();
        set_provider_model_in(
            &data_dir,
            "alpha".to_string(),
            "local".to_string(),
            "gemma-4-26b-a4b".to_string(),
            Some(262_144),
        )
        .expect("set_provider_model_in must succeed");
        let saved = config::load_user_config_from(&data_dir.join("config.json")).unwrap();
        let llm = saved
            .find_project("alpha")
            .unwrap()
            .claude
            .as_ref()
            .unwrap()
            .llm
            .as_ref()
            .unwrap();
        let entry = llm.providers.iter().find(|p| p.id == "local").unwrap();
        assert_eq!(entry.context_tokens, Some(262_144));
        assert_eq!(llm.context_tokens, Some(262_144));
    }

    #[tokio::test]
    async fn local_probe_failure_surfaces_model_required_error() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut providers = vec![v2_entry(
            "local",
            K::Local,
            Some("http://host.docker.internal:11434"),
        )];
        let probe = FakeProbe(Err("connection refused"));
        let err = apply_model_auto_defaults(&mut providers, &probe)
            .await
            .unwrap_err();
        assert!(
            err.contains("requires a model name"),
            "must still surface the model-required error, got: {err}"
        );
        assert!(
            err.contains("could not auto-select a model") && err.contains("connection refused"),
            "must enrich the error with the probe failure, got: {err}"
        );
    }

    #[tokio::test]
    async fn explicit_model_never_overwritten() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let mut or_entry = v2_entry("openrouter", K::OpenRouter, None);
        or_entry.model = Some("deepseek/deepseek-v4-flash".to_string());
        let mut local_entry =
            v2_entry("local", K::Local, Some("http://host.docker.internal:11434"));
        local_entry.model = Some("llama-3.1-8b".to_string());
        let mut providers = vec![or_entry, local_entry];
        let probe = FakeProbe(Err("must not be called"));
        apply_model_auto_defaults(&mut providers, &probe)
            .await
            .unwrap();
        assert_eq!(
            providers[0].model.as_deref(),
            Some("deepseek/deepseek-v4-flash")
        );
        assert_eq!(providers[1].model.as_deref(), Some("llama-3.1-8b"));
    }

    #[tokio::test]
    async fn update_llm_config_rejects_dangling_active_provider() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let result = update_llm_config(LlmConfigUpdate {
            providers: Some(vec![v2_entry("openrouter", K::OpenRouter, None)]),
            active: Some(speedwave_runtime::api::config::LlmActive {
                provider_id: "ghost".to_string(),
                model: None,
            }),
            ..Default::default()
        })
        .await;
        let err = result.unwrap_err();
        assert!(
            err.contains("ghost") && err.contains("not in the provider list"),
            "got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_rejects_invalid_v2_entries_before_any_io() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let err = update_llm_config(LlmConfigUpdate {
            providers: Some(vec![v2_entry("UPPER", K::OpenRouter, None)]),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert!(err.contains("UPPER"), "got: {err}");
    }

    fn active(id: &str, model: Option<&str>) -> speedwave_runtime::api::config::LlmActive {
        speedwave_runtime::api::config::LlmActive {
            provider_id: id.to_string(),
            model: model.map(str::to_string),
        }
    }

    #[test]
    fn validate_active_selection_rejects_foreign_model_under_anthropic() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let providers = vec![v2_entry("anthropic", K::AnthropicOauth, None)];
        let err =
            validate_active_selection(&providers, &active("anthropic", Some("nex-agi/x:free")))
                .unwrap_err();
        assert!(err.contains("not an Anthropic model"), "got: {err}");
    }

    #[test]
    fn validate_active_selection_rejects_active_openrouter_without_model() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let providers = vec![v2_entry("openrouter", K::OpenRouter, None)];
        let err = validate_active_selection(&providers, &active("openrouter", None)).unwrap_err();
        assert!(err.contains("requires a model name"), "got: {err}");
    }

    #[test]
    fn validate_active_selection_nonanthropic_requires_entry_model_not_active_only() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let providers = vec![v2_entry("openrouter", K::OpenRouter, None)];
        let err =
            validate_active_selection(&providers, &active("openrouter", Some("z-ai/glm-5.2")))
                .unwrap_err();
        assert!(err.contains("requires a model name"), "got: {err}");
    }

    #[test]
    fn validate_active_selection_inactive_partial_rows_not_forced() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let providers = vec![
            v2_entry("anthropic", K::AnthropicOauth, None),
            v2_entry("openrouter", K::OpenRouter, None),
        ];
        assert!(validate_active_selection(&providers, &active("anthropic", None)).is_ok());
    }

    #[test]
    fn validate_active_selection_accepts_valid_anthropic_and_openrouter() {
        use speedwave_runtime::api::config::LlmProviderKind as K;
        let providers = vec![v2_entry("anthropic", K::AnthropicOauth, None), {
            let mut e = v2_entry("openrouter", K::OpenRouter, None);
            e.model = Some("z-ai/glm-5.2".to_string());
            e
        }];
        assert!(validate_active_selection(
            &providers,
            &active("anthropic", Some("claude-opus-4-8"))
        )
        .is_ok());
        assert!(
            validate_active_selection(&providers, &active("openrouter", Some("z-ai/glm-5.2")))
                .is_ok()
        );
        assert!(validate_active_selection(&providers, &active("ghost", None)).is_err());
    }

    #[tokio::test]
    async fn update_llm_config_rejects_zero_context_tokens() {
        let result = update_llm_config(LlmConfigUpdate {
            provider: Some("ollama".to_string()),
            model: Some("llama3.3".to_string()),
            base_url: Some("http://localhost:11434".to_string()),
            context_tokens: Some(0),
            api_key: None,
            custom_headers: None,
            ..Default::default()
        })
        .await;
        assert!(result.is_err());
        assert!(
            result.unwrap_err().contains("context_tokens"),
            "error must mention context_tokens"
        );
    }

    #[tokio::test]
    async fn update_llm_config_accepts_model_with_dash_in_middle() {
        let tmp = seeded_config_tempdir();
        let result = update_llm_config_in(
            tmp.path(),
            llm_update("ollama", Some("llama-3.3"), Some("http://localhost:11434")),
            None,
        )
        .await;
        if let Err(e) = result {
            assert!(
                !e.to_lowercase().contains("flag collision"),
                "Middle-dash model must not trigger flag-collision guard, got: {e}"
            );
        }
    }

    #[tokio::test]
    async fn update_llm_config_rejects_invalid_base_url() {
        let result = update_llm_config(llm_update(
            "ollama",
            Some("placeholder-model"),
            Some("javascript:alert(1)"),
        ))
        .await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            err.to_lowercase().contains("http"),
            "Error must reference the allowed http(s) scheme, got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_accepts_v1_suffix() {
        let tmp = seeded_config_tempdir();
        let result = update_llm_config_in(
            tmp.path(),
            llm_update(
                "ollama",
                Some("llama3.3"),
                Some("http://localhost:11434/v1"),
            ),
            None,
        )
        .await;
        if let Err(err) = result {
            assert!(
                !err.contains("must not contain a path"),
                "`/v1` suffix must be stripped before validation, got: {err}"
            );
        }
    }

    async fn url_rejection_err(url: &str) -> String {
        update_llm_config(llm_update("ollama", Some("placeholder-model"), Some(url)))
            .await
            .unwrap_err()
    }

    #[tokio::test]
    async fn update_llm_config_rejects_metadata_ip() {
        let err = url_rejection_err("http://169.254.169.254:8080").await;
        assert!(
            err.to_lowercase().contains("private") || err.to_lowercase().contains("reserved"),
            "metadata IP must be rejected with a private/reserved error, got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_rejects_link_local_ipv6() {
        let err = url_rejection_err("http://[fe80::1]").await;
        assert!(
            err.to_lowercase().contains("private") || err.to_lowercase().contains("reserved"),
            "IPv6 link-local must be rejected, got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_rejects_credentials() {
        let err = url_rejection_err("http://user:pass@localhost:11434").await;
        assert!(
            err.to_lowercase().contains("credentials"),
            "embedded credentials must be rejected, got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_rejects_query_string() {
        let err = url_rejection_err("http://localhost:11434?foo=bar").await;
        assert!(
            err.to_lowercase().contains("query"),
            "query string must be rejected, got: {err}"
        );
    }

    #[tokio::test]
    async fn update_llm_config_accepts_loopback_via_validation() {
        let tmp = seeded_config_tempdir();
        let result = update_llm_config_in(
            tmp.path(),
            llm_update("ollama", Some("llama3.3"), Some("http://127.0.0.1:11434")),
            None,
        )
        .await;
        if let Err(err) = result {
            assert!(
                !err.to_lowercase().contains("private")
                    && !err.to_lowercase().contains("blocked")
                    && !err.to_lowercase().contains("credentials"),
                "loopback must NOT be rejected by URL validation, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn update_llm_config_accepts_rfc1918_via_validation() {
        let tmp = seeded_config_tempdir();
        let result = update_llm_config_in(
            tmp.path(),
            llm_update(
                "ollama",
                Some("llama3.3"),
                Some("http://192.168.1.50:11434"),
            ),
            None,
        )
        .await;
        if let Err(err) = result {
            assert!(
                !err.to_lowercase().contains("private") && !err.to_lowercase().contains("blocked"),
                "RFC1918 must NOT be rejected by URL validation, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn update_llm_config_accepts_public_domain_via_validation() {
        let tmp = seeded_config_tempdir();
        let result = update_llm_config_in(
            tmp.path(),
            llm_update("ollama", Some("x"), Some("http://my-ollama.company.com")),
            None,
        )
        .await;
        if let Err(err) = result {
            assert!(
                !err.to_lowercase().contains("blocked"),
                "public domain must NOT be rejected by URL validation, got: {err}"
            );
        }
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

    #[test]
    fn project_llm_is_unconfigured_in_true_for_fresh_project() {
        let cfg = make_config_with_active_project();
        let result = project_llm_is_unconfigured_in(&cfg, "alpha");
        assert_eq!(result, Ok(true));
    }

    #[test]
    fn project_llm_is_unconfigured_in_false_for_configured_provider() {
        let cfg = make_config_with_active_project();
        let result = project_llm_is_unconfigured_in(&cfg, "beta");
        assert_eq!(result, Ok(false));
    }

    #[test]
    fn project_llm_is_unconfigured_in_errors_for_unknown_project() {
        let cfg = make_config_with_active_project();
        let result = project_llm_is_unconfigured_in(&cfg, "ghost");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("not found"));
    }

    use speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder;

    #[test]
    fn teardown_only_ok() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let result = teardown_only("new_proj", &rt);
        assert!(result.is_none());
        assert_eq!(handles.down_projects(), vec!["new_proj"]);
    }

    #[test]
    fn teardown_only_fails() {
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_fail_on_down(&["new_proj"])
            .build();
        let result = teardown_only("new_proj", &rt);
        assert!(result.is_some());
        let msg = result.unwrap();
        assert!(
            msg.contains("teardown of 'new_proj' failed"),
            "expected teardown msg, got: {msg}"
        );
    }

    fn ok_recreate(
        _proj: &str,
        _rt: &speedwave_runtime::api::runtime::LockedRuntime,
    ) -> Result<(), String> {
        Ok(())
    }

    fn fail_recreate(
        _proj: &str,
        _rt: &speedwave_runtime::api::runtime::LockedRuntime,
    ) -> Result<(), String> {
        Err("recreate failed".to_string())
    }

    const LEAKY_ENGINE_ERROR: &str = "limactl failed: time=\"2026-09-16T10:00:00+02:00\" level=fatal msg=\"failed to run [nerdctl run -e=MCP_X_AUTH_TOKEN=abc image]: exit status 1\"";

    #[test]
    fn switch_core_redacts_worker_auth_tokens_from_the_start_error() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let result = switch_project_core(&None, "new", &rt, &|_proj, _rt| {
            Err(LEAKY_ENGINE_ERROR.to_string())
        });
        match result {
            SwitchResult::Failed {
                error,
                cleanup_error,
            } => {
                assert!(!error.contains("MCP_X_AUTH_TOKEN=abc"), "leaked: {error}");
                assert!(
                    error.starts_with("limactl failed: time="),
                    "engine detail must survive: {error}"
                );
                assert!(
                    error.contains("MCP_X_AUTH_TOKEN=***REDACTED***"),
                    "got: {error}"
                );
                assert!(cleanup_error.is_none(), "got: {cleanup_error:?}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert_eq!(handles.down_projects(), vec!["new"]);
    }

    #[test]
    fn switch_core_redacts_worker_auth_tokens_from_the_runtime_not_ready_error() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_ensure_ready_error(LEAKY_ENGINE_ERROR)
            .build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &ok_recreate);
        match result {
            SwitchResult::Failed {
                error,
                cleanup_error,
            } => {
                assert!(
                    error.starts_with("Runtime not ready: limactl failed: "),
                    "got: {error}"
                );
                assert!(!error.contains("MCP_X_AUTH_TOKEN=abc"), "leaked: {error}");
                assert!(cleanup_error.is_none(), "got: {cleanup_error:?}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn switch_result_failed_redacts_the_cleanup_error_too() {
        let result = SwitchResult::failed(
            "start failed".to_string(),
            Some(format!("teardown of 'new' failed: {LEAKY_ENGINE_ERROR}")),
        );
        match result {
            SwitchResult::Failed {
                error,
                cleanup_error,
            } => {
                assert_eq!(error, "start failed");
                let cleanup = cleanup_error.expect("cleanup error must be kept");
                assert!(
                    cleanup.starts_with("teardown of 'new' failed: limactl failed: "),
                    "got: {cleanup}"
                );
                assert!(
                    !cleanup.contains("MCP_X_AUTH_TOKEN=abc"),
                    "leaked: {cleanup}"
                );
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
    }

    #[test]
    fn switch_result_failed_keeps_a_missing_cleanup_error_absent() {
        match SwitchResult::failed("plain".to_string(), None) {
            SwitchResult::Failed {
                error,
                cleanup_error,
            } => {
                assert_eq!(error, "plain");
                assert!(cleanup_error.is_none());
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
    }

    #[test]
    fn switch_core_happy_path_with_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &ok_recreate);
        match result {
            SwitchResult::Succeeded { teardown } => assert_eq!(teardown.as_deref(), Some("prev")),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn switch_core_brings_destination_up_without_recreate() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("prev".to_string());
        let up_closure =
            |proj: &str,
             rt: &speedwave_runtime::api::runtime::LockedRuntime|
             -> Result<(), String> { rt.compose_up(proj).map_err(|e| e.to_string()) };

        let result = switch_project_core(&prev, "new", &rt, &up_closure);

        match result {
            SwitchResult::Succeeded { teardown } => assert_eq!(teardown.as_deref(), Some("prev")),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(
            handles.down_projects().is_empty(),
            "previous is torn down in the background, not in core"
        );
        assert_eq!(
            handles.up_projects(),
            vec!["new"],
            "destination brought up via compose_up"
        );
        assert!(
            !handles.was_recreated(),
            "switch must not force-recreate (config-hash handles changes)"
        );
    }

    #[test]
    fn switch_core_happy_path_no_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let result = switch_project_core(&None, "new", &rt, &ok_recreate);
        match result {
            SwitchResult::Succeeded { teardown } => assert!(teardown.is_none()),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn switch_core_happy_path_same_project() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("same".to_string());
        let result = switch_project_core(&prev, "same", &rt, &ok_recreate);
        match result {
            SwitchResult::Succeeded { teardown } => assert!(teardown.is_none()),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn switch_core_ensure_ready_fails() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_ensure_ready_error("VM not ready")
            .build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &ok_recreate);
        match result {
            SwitchResult::Failed {
                ref error,
                ref cleanup_error,
            } => {
                assert!(error.contains("Runtime not ready"), "got: {error}");
                assert!(cleanup_error.is_none());
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert!(handles.down_projects().is_empty());
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn switch_core_recreate_fails_with_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &fail_recreate);
        match result {
            SwitchResult::Failed {
                ref error,
                ref cleanup_error,
            } => {
                assert!(error.contains("recreate failed"), "got: {error}");
                assert!(cleanup_error.is_none(), "got: {cleanup_error:?}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert_eq!(handles.down_projects(), vec!["new"]);
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn switch_core_recreate_fails_teardown_fails() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_fail_on_down(&["new"])
            .build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &fail_recreate);
        match result {
            SwitchResult::Failed {
                ref error,
                ref cleanup_error,
            } => {
                assert!(error.contains("recreate failed"), "got: {error}");
                let ce = cleanup_error.as_ref().expect("should have cleanup_error");
                assert!(ce.contains("teardown of 'new' failed"), "got: {ce}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn switch_core_recreate_fails_no_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let result = switch_project_core(&None, "new", &rt, &fail_recreate);
        match result {
            SwitchResult::Failed {
                ref error,
                ref cleanup_error,
            } => {
                assert!(error.contains("recreate failed"), "got: {error}");
                assert!(cleanup_error.is_none(), "got: {cleanup_error:?}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert_eq!(handles.down_projects(), vec!["new"]);
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn switch_core_recreate_fails_via_closure_with_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &|_proj, _rt| {
            Err("render error".to_string())
        });
        match result {
            SwitchResult::Failed { ref error, .. } => {
                assert!(error.contains("render error"), "got: {error}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert_eq!(handles.down_projects(), vec!["new"]);
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn switch_core_recreate_fails_via_closure_no_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let result = switch_project_core(&None, "new", &rt, &|_proj, _rt| {
            Err("render error".to_string())
        });
        match result {
            SwitchResult::Failed { ref error, .. } => {
                assert!(error.contains("render error"), "got: {error}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert_eq!(handles.down_projects(), vec!["new"]);
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    #[serial_test::serial(teardown_intents)]
    fn background_teardown_runs_down_and_wait_joins_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let done = Arc::new(AtomicBool::new(false));
        let done_clone = done.clone();
        spawn_background_teardown_with("bg-test-proj".to_string(), move |p| {
            assert_eq!(p, "bg-test-proj");
            std::thread::sleep(std::time::Duration::from_millis(50));
            done_clone.store(true, Ordering::SeqCst);
            Ok(())
        });
        wait_for_pending_teardown("bg-test-proj");
        assert!(done.load(Ordering::SeqCst));
        assert!(!pending_teardowns_lock().contains_key("bg-test-proj"));
    }

    #[test]
    #[serial_test::serial(teardown_intents)]
    fn background_teardown_failure_does_not_panic_wait() {
        spawn_background_teardown_with("bg-fail-proj".to_string(), |_p| {
            Err("compose down failed".to_string())
        });
        wait_for_pending_teardown("bg-fail-proj");
        assert!(!pending_teardowns_lock().contains_key("bg-fail-proj"));
    }

    #[test]
    fn teardown_intent_recorded_and_cleared_on_success() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let project = format!("intent-ok-{}", std::process::id());
        spawn_background_teardown_with_in(data_dir.clone(), project.clone(), |_p| Ok(()));
        wait_for_pending_teardown(&project);
        assert!(!crashed_teardown_intents_in(&data_dir).contains(&project));
    }

    #[test]
    fn teardown_intent_survives_failed_teardown_for_next_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let project = format!("intent-fail-{}", std::process::id());
        spawn_background_teardown_with_in(data_dir.clone(), project.clone(), |_p| {
            Err("down failed".to_string())
        });
        wait_for_pending_teardown(&project);
        assert!(crashed_teardown_intents_in(&data_dir).contains(&project));
        clear_teardown_intent_in(&data_dir, &project);
        assert!(!crashed_teardown_intents_in(&data_dir).contains(&project));
    }

    #[test]
    fn wait_for_pending_teardown_is_noop_without_entry() {
        wait_for_pending_teardown("bg-absent-proj");
    }

    #[test]
    fn teardown_intent_write_is_durable_atomic_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let project = format!("intent-atomic-{}", std::process::id());
        record_teardown_intent_in(&data_dir, &project);
        let path = teardown_intents_path_in(&data_dir);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.lines().any(|l| l == project));
        let stray = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| speedwave_fs::is_atomic_write_temp_name(&e.file_name().to_string_lossy()));
        assert!(!stray, "no tempfile should remain after atomic rename");
        clear_teardown_intent_in(&data_dir, &project);
    }

    #[cfg(unix)]
    #[test]
    fn teardown_intents_file_is_not_owner_restricted() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let project = format!("intent-perm-{}", std::process::id());
        record_teardown_intent_in(&data_dir, &project);
        let path = teardown_intents_path_in(&data_dir);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "shared intents file must stay world-readable");
        clear_teardown_intent_in(&data_dir, &project);
    }

    #[test]
    fn background_teardown_replaces_stale_entry_for_same_project() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        spawn_background_teardown_with_in(data_dir.clone(), "bg-dup-proj".to_string(), |_p| Ok(()));
        spawn_background_teardown_with_in(data_dir, "bg-dup-proj".to_string(), |_p| Ok(()));
        wait_for_pending_teardown("bg-dup-proj");
        assert!(!pending_teardowns_lock().contains_key("bg-dup-proj"));
    }

    #[test]
    #[serial_test::serial(teardown_intents)]
    fn replacing_a_live_teardown_does_not_join_it_under_the_registry_lock() {
        use std::sync::mpsc;
        use std::time::Duration;
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let project = format!("bg-live-dup-{}", std::process::id());

        let (started_tx, started_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        spawn_background_teardown_with_in(data_dir.clone(), project.clone(), move |_p| {
            started_tx.send(()).ok();
            go_rx.recv().ok();
            drop(pending_teardowns_lock());
            Ok(())
        });
        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("first teardown must start");

        let (done_tx, done_rx) = mpsc::channel();
        let replacing_dir = data_dir.clone();
        let replacing_project = project.clone();
        let replacing = std::thread::spawn(move || {
            spawn_background_teardown_with_in(replacing_dir, replacing_project, |_p| Ok(()));
            done_tx.send(()).ok();
        });
        std::thread::sleep(Duration::from_millis(100));
        go_tx.send(()).ok();

        let finished = done_rx.recv_timeout(Duration::from_secs(10)).is_ok();
        if finished {
            replacing.join().expect("replacing thread must not panic");
            wait_for_pending_teardown(&project);
        }
        assert!(
            finished,
            "replacing a still-running teardown must release the registry lock before joining it"
        );
    }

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
    fn add_project_builds_missing_images_before_start() {
        let source = include_str!("containers_cmd.rs");
        let fn_start = source
            .find("pub async fn add_project(")
            .expect("add_project must exist");
        let body = &source[fn_start..];
        let build_pos = body
            .find("ensure_project_images_built")
            .expect("add_project closure must build project images");
        let start_pos = body
            .find("start_containers(proj)")
            .expect("add_project closure must call start_containers");
        assert!(
            build_pos < start_pos,
            "image build must precede start_containers (ADR-057/066)"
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
    fn add_project_checks_no_provider_before_start() {
        let source = include_str!("containers_cmd.rs");
        let fn_start = source
            .find("pub async fn add_project(")
            .expect("add_project must exist");
        let body = &source[fn_start..];
        let check_pos = body
            .find("project_llm_is_unconfigured(proj)")
            .expect("add_project closure must pre-check for a missing provider");
        let start_pos = body
            .find("start_containers(proj)")
            .expect("add_project closure must call start_containers");
        assert!(
            check_pos < start_pos,
            "no-provider check must precede start_containers"
        );
    }

    fn add_project_recreate(
        proj: &str,
        rt: &speedwave_runtime::api::runtime::LockedRuntime,
    ) -> Result<(), String> {
        rt.compose_up(proj).map_err(|e| e.to_string())
    }

    fn add_project_recreate_fail(
        _proj: &str,
        _rt: &speedwave_runtime::api::runtime::LockedRuntime,
    ) -> Result<(), String> {
        Err("start_containers failed".to_string())
    }

    #[test]
    fn add_project_ensure_ready_fails() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_ensure_ready_error("VM not ready")
            .build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &add_project_recreate);
        match result {
            SwitchResult::Failed {
                ref error,
                ref cleanup_error,
            } => {
                assert!(error.contains("Runtime not ready"), "got: {error}");
                assert!(cleanup_error.is_none());
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert!(
            handles.down_projects().is_empty(),
            "no compose calls when VM fails"
        );
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn add_project_happy_path_with_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &add_project_recreate);
        match result {
            SwitchResult::Succeeded { teardown } => assert_eq!(teardown.as_deref(), Some("prev")),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(handles.down_projects().is_empty());
        assert_eq!(handles.up_projects(), vec!["new"]);
    }

    #[test]
    fn add_project_start_containers_fails_previous_untouched() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let prev = Some("prev".to_string());
        let result = switch_project_core(&prev, "new", &rt, &add_project_recreate_fail);
        match result {
            SwitchResult::Failed {
                ref error,
                ref cleanup_error,
            } => {
                assert!(error.contains("start_containers failed"), "got: {error}");
                assert!(cleanup_error.is_none(), "got: {cleanup_error:?}");
            }
            SwitchResult::Succeeded { .. } => panic!("expected Failed"),
        }
        assert_eq!(handles.down_projects(), vec!["new"]);
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn add_project_happy_path_no_previous() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let result = switch_project_core(&None, "new", &rt, &add_project_recreate);
        match result {
            SwitchResult::Succeeded { teardown } => assert!(teardown.is_none()),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(handles.down_projects().is_empty());
        assert_eq!(handles.up_projects(), vec!["new"]);
    }

    #[test]
    fn add_project_skips_start_when_no_provider_configured() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let cfg = make_config_with_active_project();
        let prev = Some("prev".to_string());
        let recreate = |proj: &str, _rt: &speedwave_runtime::api::runtime::LockedRuntime| {
            if project_llm_is_unconfigured_in(&cfg, proj).unwrap_or(false) {
                return Ok(());
            }
            panic!("test project must be unconfigured");
        };
        let result = switch_project_core(&prev, "alpha", &rt, &recreate);
        match result {
            SwitchResult::Succeeded { teardown } => assert_eq!(teardown.as_deref(), Some("prev")),
            SwitchResult::Failed { error, .. } => panic!("expected Succeeded, got: {error}"),
        }
        assert!(
            handles.down_projects().is_empty(),
            "no-provider path must never attempt teardown"
        );
        assert!(
            handles.up_projects().is_empty(),
            "no-provider path must never attempt compose_up"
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
        let result = remove_project_core("alpha", &rt, &ok_check, &|n| {
            removed.borrow_mut().push(n.to_string());
            Ok(())
        });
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
    fn remove_project_core_network_removal_failure_keeps_the_project() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_remove_network_error("network is in use by container \"abc\"")
            .build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core("alpha", &rt, &ok_check, &|_| {
            *remove_calls.borrow_mut() += 1;
            Ok(())
        });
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
        let result = remove_project_core("alpha", &rt, &ok_check, &|n| {
            removed.borrow_mut().push(n.to_string());
            Ok(())
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(handles.ensure_ready_count(), 1);
        assert_eq!(handles.down_projects(), vec!["alpha"]);
        assert_eq!(*removed.borrow(), vec!["alpha"]);
    }

    #[test]
    fn remove_project_core_unready_engine_keeps_the_project() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_ensure_ready_error(
                "Lima VM 'speedwave' not found. Run Speedwave.app setup wizard to create it.",
            )
            .build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core("alpha", &rt, &ok_check, &|_| {
            *remove_calls.borrow_mut() += 1;
            Ok(())
        });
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
    fn remove_project_core_rejects_before_touching_the_engine() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core(
            "alpha",
            &rt,
            &|n| {
                Err(format!(
                    "{}Cannot remove the active project '{n}'.",
                    speedwave_runtime::api::project::REMOVE_ACTIVE_PROJECT_ERR_PREFIX
                ))
            },
            &|_| {
                *remove_calls.borrow_mut() += 1;
                Ok(())
            },
        );
        let err = result.unwrap_err();
        assert!(
            err.starts_with(speedwave_runtime::api::project::REMOVE_ACTIVE_PROJECT_ERR_PREFIX),
            "{err}"
        );
        assert_eq!(handles.ensure_ready_count(), 0);
        assert!(handles.down_projects().is_empty());
        assert_eq!(*remove_calls.borrow(), 0);
    }

    #[test]
    fn remove_project_core_compose_down_failure_aborts_remove() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_fail_on_down(&["alpha"])
            .build();
        let remove_calls = RefCell::new(0u32);
        let result = remove_project_core("alpha", &rt, &ok_check, &|_| {
            *remove_calls.borrow_mut() += 1;
            Ok(())
        });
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
    fn factory_reset_stops_clipboard_and_drains_teardowns_before_wipe() {
        let src = include_str!("containers_cmd.rs");
        let body = &src[src
            .find("pub async fn factory_reset")
            .expect("factory_reset fn")..];
        let clipboard_stop = body.find("clipboard.lock()").expect("clipboard stop call");
        let drain = body.find("drain_pending_teardowns();").expect("drain call");
        let wipe = body
            .find("starting factory reset wipe")
            .expect("wipe log line");
        assert!(
            clipboard_stop < wipe,
            "clipboard bridge must stop before the wipe"
        );
        assert!(
            drain < wipe,
            "pending teardowns must be joined before the wipe"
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

    fn managed_pii(forced: Vec<&str>) -> config::ManagedPiiPolicyConfig {
        config::ManagedPiiPolicyConfig {
            forced_policies: forced.into_iter().map(String::from).collect(),
        }
    }

    #[test]
    fn forced_policy_resent_as_enabled_is_not_rejected() {
        let submitted = vec!["gdpr-art32".to_string(), "my-own".to_string()];
        assert!(
            rejected_forced_policies(&submitted, Some(&managed_pii(vec!["gdpr-art32"]))).is_empty(),
            "a forced id the user kept enabled must save, not error"
        );
    }

    #[test]
    fn dropping_a_forced_policy_is_rejected_by_name() {
        let submitted = vec!["my-own".to_string()];
        assert_eq!(
            rejected_forced_policies(
                &submitted,
                Some(&managed_pii(vec!["gdpr-art32", "eu-ai-act-art5"]))
            ),
            vec!["gdpr-art32".to_string(), "eu-ai-act-art5".to_string()],
            "every dropped forced id must be named in the rejection"
        );
    }

    #[test]
    fn no_managed_config_forces_nothing() {
        assert!(rejected_forced_policies(&[], None).is_empty());
        assert!(rejected_forced_policies(&[], Some(&managed_pii(vec![]))).is_empty());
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
        let resolved = speedwave_runtime::api::pii_policy::resolve_pii_policy(None, None).unwrap();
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
            speedwave_runtime::api::pii_policy::resolve_pii_policy(Some(&raw), None).unwrap();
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
        let managed = config::ManagedPiiPolicyConfig {
            forced_policies: vec!["strict".to_string()],
        };
        let resolved =
            speedwave_runtime::api::pii_policy::resolve_pii_policy(None, Some(&managed)).unwrap();
        let resp = build_security_policy_response(&resolved, None, false);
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
