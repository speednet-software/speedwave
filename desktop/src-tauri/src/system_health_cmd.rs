use speedwave_runtime::api::config;
use speedwave_runtime::api::runtime::{self, LockedRuntime};
use speedwave_runtime::api::stacks::Stacks;
use tauri::State;

use crate::chat_registry::SharedChatSessions;
use crate::health::HealthMonitor;
use crate::system_health::{self, HostHealth, LastProjects, StackRead, SystemHealthReport};
use crate::types::{check_project, IntoAnyhow};

#[tauri::command]
pub(crate) async fn get_system_health(
    chats: State<'_, SharedChatSessions>,
    last: State<'_, LastProjects>,
) -> Result<SystemHealthReport, String> {
    let chats = chats.inner().clone();
    let last = last.inner().clone();
    tokio::task::spawn_blocking(move || {
        let vm = HealthMonitor::check_vm();
        let host = HostHealth {
            pii_ner: system_health::pii_ner_health(crate::pii_ner_service::status()),
            mcp_os: HealthMonitor::check_mcp_os(),
            ide_bridge: HealthMonitor::check_ide_bridge(),
        };
        let read = if vm.running {
            read_stacks()
        } else {
            StackRead::VmStopped
        };
        system_health::assemble(
            vm,
            host,
            read,
            |project| chats.instance_ids_of_project(project),
            &last,
        )
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn restart_service(project: String, service: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = prepared_for_start(&project)?;
        Stacks::new(&rt, &cfg)
            .restart_service(&project, &service, || render(&project))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) async fn stop_service(project: String, service: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = running_engine(&project)?;
        Stacks::new(&rt, &cfg)
            .stop_service(&project, &service)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) async fn start_project(project: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = prepared_for_start(&project)?;
        Stacks::new(&rt, &cfg)
            .start_stack(&project, || render(&project))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) async fn stop_project(project: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = running_engine(&project)?;
        Stacks::new(&rt, &cfg)
            .stop_stack(&project)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) async fn restart_project(project: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = prepared_for_start(&project)?;
        Stacks::new(&rt, &cfg)
            .restart_stack(&project, || render(&project))
            .map_err(|e| e.to_string())
    })
    .await
}

fn read_stacks() -> StackRead {
    let rt = runtime::detect_runtime();
    let cfg = config::load_user_config().unwrap_or_else(|e| {
        log::warn!("System health: failed to load config, using defaults: {e}");
        config::SpeedwaveUserConfig::default()
    });
    match Stacks::new(&rt, &cfg).read() {
        Ok(projects) => StackRead::Read(projects),
        Err(e) => StackRead::Failed(speedwave_runtime::api::log_sanitizer::sanitize(&format!(
            "{e:#}"
        ))),
    }
}

fn render(project: &str) -> anyhow::Result<()> {
    crate::containers_cmd::render_and_save_compose(project).into_anyhow()
}

fn running_engine(project: &str) -> Result<(LockedRuntime, config::SpeedwaveUserConfig), String> {
    check_project(project)?;
    let rt = runtime::detect_runtime();
    if !rt.is_available() {
        return Err("The VM is not running.".to_string());
    }
    Ok((rt, load_config()?))
}

fn prepared_for_start(
    project: &str,
) -> Result<(LockedRuntime, config::SpeedwaveUserConfig), String> {
    crate::containers_cmd::ensure_images_ready()?;
    check_project(project)?;
    let cfg = load_config()?;
    let rt = runtime::detect_runtime();
    Stacks::new(&rt, &cfg)
        .require_configured(project)
        .map_err(|e| e.to_string())?;
    rt.ensure_ready().map_err(|e| e.to_string())?;
    crate::integrations_cmd::ensure_project_images_built(&rt, project)?;
    Ok((rt, cfg))
}

fn load_config() -> Result<config::SpeedwaveUserConfig, String> {
    config::load_user_config().map_err(|e| e.to_string())
}

async fn run_blocking(
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}
