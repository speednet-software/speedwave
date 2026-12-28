use speedwave_runtime::api::config;
use speedwave_runtime::api::runtime::{self, LockedRuntime};
use speedwave_runtime::api::stacks::{StackProject, Stacks};
use tauri::State;

use crate::chat_registry::SharedChatSessions;
use crate::health::HealthMonitor;
use crate::reconcile::{SharedIdeBridge, SharedMcpOs};
use crate::system_health::{self, HostHealth, LastProjects, StackRead, SystemHealthReport};
use crate::types::{check_project, IntoAnyhow};

const CLAUDE_SERVICE: &str = "claude";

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
        require_expected_service(&project, &service)?;
        let (rt, cfg) = prepared_for_start(&project)?;
        Stacks::new(&rt, &cfg)
            .restart_service(&project, &service, || render(&project))
            .map_err(engine_error)?;
        if service == CLAUDE_SERVICE {
            exec_healthy(&rt, &project)?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn stop_service(project: String, service: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = running_engine(&project)?;
        Stacks::new(&rt, &cfg)
            .stop_service(&project, &service)
            .map_err(engine_error)
    })
    .await
}

#[tauri::command]
pub(crate) async fn start_project(
    project: String,
    app: tauri::AppHandle,
    mcp_os: State<'_, SharedMcpOs>,
    ide_bridge: State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    start_host_services(&app, &mcp_os, &ide_bridge);
    run_blocking(move || {
        let (rt, cfg) = prepared_for_start(&project)?;
        Stacks::new(&rt, &cfg)
            .start_stack(&project, || render(&project))
            .map_err(engine_error)?;
        exec_healthy(&rt, &project)
    })
    .await
}

#[tauri::command]
pub(crate) async fn stop_project(project: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, cfg) = running_engine(&project)?;
        Stacks::new(&rt, &cfg)
            .stop_stack(&project)
            .map_err(engine_error)
    })
    .await
}

#[tauri::command]
pub(crate) async fn restart_project(
    project: String,
    app: tauri::AppHandle,
    mcp_os: State<'_, SharedMcpOs>,
    ide_bridge: State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    start_host_services(&app, &mcp_os, &ide_bridge);
    run_blocking(move || {
        let (rt, cfg) = prepared_for_start(&project)?;
        Stacks::new(&rt, &cfg)
            .restart_stack(&project, || render(&project))
            .map_err(engine_error)?;
        exec_healthy(&rt, &project)
    })
    .await
}

fn start_host_services(app: &tauri::AppHandle, mcp_os: &SharedMcpOs, ide_bridge: &SharedIdeBridge) {
    crate::ensure_mcp_os_running(mcp_os, app);
    crate::ensure_ide_bridge_running(ide_bridge, app);
    crate::session_refresh::start_sync(app.clone());
}

fn read_stacks() -> StackRead {
    stack_read(config::load_user_config(), |cfg| {
        Stacks::new(&runtime::detect_runtime(), cfg).read()
    })
}

fn stack_read(
    config: anyhow::Result<config::SpeedwaveUserConfig>,
    read: impl FnOnce(&config::SpeedwaveUserConfig) -> anyhow::Result<Vec<StackProject>>,
) -> StackRead {
    match config.and_then(|cfg| read(&cfg)) {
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

fn require_expected_service(project: &str, service: &str) -> Result<(), String> {
    check_project(project)?;
    let cfg = load_config()?;
    Stacks::new(&runtime::detect_runtime(), &cfg)
        .require_expected_service(project, service)
        .map_err(engine_error)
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
        .map_err(engine_error)?;
    require_llm_provider(&cfg, project)?;
    rt.ensure_ready().map_err(engine_error)?;
    crate::integrations_cmd::ensure_project_images_built(&rt, project)?;
    Ok((rt, cfg))
}

fn require_llm_provider(cfg: &config::SpeedwaveUserConfig, project: &str) -> Result<(), String> {
    llm_provider_required(
        project,
        crate::containers_cmd::project_llm_is_unconfigured_in(cfg, project)?,
    )
}

fn llm_provider_required(project: &str, unconfigured: bool) -> Result<(), String> {
    if unconfigured {
        Err(format!(
            "Project {project} has no LLM provider. Choose one in Settings, then start it."
        ))
    } else {
        Ok(())
    }
}

fn exec_healthy(rt: &LockedRuntime, project: &str) -> Result<(), String> {
    runtime::ensure_exec_healthy(rt, project, &crate::chat::claude_container_name(project))
        .map_err(engine_error)
}

fn engine_error(e: impl Into<anyhow::Error>) -> String {
    speedwave_runtime::api::build::user_facing_engine_error(&e.into())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(read: StackRead) -> String {
        match read {
            StackRead::Failed(message) => message,
            _ => panic!("expected a failed read"),
        }
    }

    #[test]
    fn a_config_that_cannot_be_loaded_fails_the_read_instead_of_using_defaults() {
        let read = stack_read(
            Err(anyhow::anyhow!("config.json is not valid JSON")),
            |_| panic!("the stacks must not be read without a config"),
        );

        assert!(failed(read).contains("config.json is not valid JSON"));
    }

    #[test]
    fn a_failed_stack_read_is_reported_with_its_message() {
        let read = stack_read(Ok(config::SpeedwaveUserConfig::default()), |_| {
            Err(anyhow::anyhow!("engine did not answer"))
        });

        assert!(failed(read).contains("engine did not answer"));
    }

    #[test]
    fn the_failure_text_is_sanitized() {
        let read = stack_read(
            Err(anyhow::anyhow!(
                "token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 rejected"
            )),
            |_| Ok(Vec::new()),
        );

        assert!(!failed(read).contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"));
    }

    #[test]
    fn a_project_without_an_llm_provider_is_not_started() {
        let refusal = llm_provider_required("acme", true);

        assert!(matches!(&refusal, Err(m) if m.contains("acme has no LLM provider")));
        assert!(llm_provider_required("acme", false).is_ok());
    }

    #[test]
    fn an_engine_failure_reaches_the_user_without_its_secrets() {
        let message = engine_error(anyhow::anyhow!(
            "token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 rejected"
        ));

        assert!(message.contains("rejected"));
        assert!(!message.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"));
    }

    #[test]
    fn a_read_stack_list_passes_through() {
        let read = stack_read(Ok(config::SpeedwaveUserConfig::default()), |_| {
            Ok(Vec::new())
        });

        assert!(matches!(read, StackRead::Read(projects) if projects.is_empty()));
    }
}
