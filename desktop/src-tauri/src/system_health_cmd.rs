use std::collections::BTreeMap;
use std::sync::Mutex;

use speedwave_runtime::api::runtime::{self, LockedRuntime};
use speedwave_runtime::api::settings::{self, MachineSettings};
use speedwave_runtime::api::stacks::{StackSnapshot, Stacks};
use tauri::State;

use crate::bridges::plugin_bridge_registry::PluginBridgeSnapshot;
use crate::chat_registry::SharedChatSessions;
use crate::health::HealthMonitor;
use crate::reconcile::{SharedIdeBridge, SharedMcpOs};
use crate::system_health::{self, HostHealth, LastProjects, StackRead, SystemHealthReport};
use crate::types::check_project;

const CLAUDE_SERVICE: &str = "claude";

static LAST_FAILURES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

#[tauri::command]
pub(crate) async fn get_system_health(
    chats: State<'_, SharedChatSessions>,
    last: State<'_, LastProjects>,
    ide_bridge: State<'_, SharedIdeBridge>,
) -> Result<SystemHealthReport, String> {
    let chats = chats.inner().clone();
    let last = last.inner().clone();
    let ide_bridge = ide_bridge.inner().clone();
    tokio::task::spawn_blocking(move || {
        let vm = HealthMonitor::check_vm();
        let host = HostHealth {
            pii_ner: system_health::pii_ner_health(crate::pii_ner_service::status()),
            mcp_os: HealthMonitor::check_mcp_os(),
            detected_ides: crate::health::list_available_ides(),
        };
        let read = if vm.running {
            read_stacks()
        } else {
            StackRead::VmStopped
        };
        let configured = configured_projects(&read);
        let report = system_health::assemble(
            vm,
            host,
            speedwave_runtime::api::host_memory::read_host_memory(),
            read,
            |project| chats.instance_ids_of_project(project),
            &last,
            plugin_bridge_snapshots(),
        );
        report
            .with_ide_bridges(
                crate::ide_bridges::ide_bridge_rows(&ide_bridge),
                &project_order(),
            )
            .with_mdm_applied(apply_managed_changes(&configured))
    })
    .await
    .map_err(|e| e.to_string())
}

fn project_order() -> Vec<String> {
    load_machine()
        .map(|machine| machine.projects.into_iter().map(|p| p.name).collect())
        .unwrap_or_default()
}

fn plugin_bridge_snapshots() -> Vec<PluginBridgeSnapshot> {
    crate::reconcile::global_plugin_bridges()
        .and_then(|bridges| bridges.lock().ok())
        .map(|bridges| bridges.snapshots())
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn restart_service(project: String, service: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, machine) = prepared_for_start(&project)?;
        Stacks::new(&rt, &machine)
            .require_expected_service(&project, &service)
            .map_err(engine_error)?;
        crate::containers_cmd::apply_to_stack(
            &rt,
            &project,
            settings::Intent::Service(service.clone()),
            settings::Stop::Never,
        )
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
        let (rt, machine) = running_engine(&project)?;
        Stacks::new(&rt, &machine)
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
) -> Result<(), String> {
    check_project(&project)?;
    let _registered = crate::project_cmd::hold_registered_project(&project).await?;
    start_host_services(&app, &mcp_os);
    run_blocking(move || {
        let (rt, _) = prepared_for_start(&project)?;
        crate::containers_cmd::apply_to_stack(
            &rt,
            &project,
            settings::Intent::Start,
            settings::Stop::Never,
        )
        .map_err(engine_error)?;
        exec_healthy(&rt, &project)
    })
    .await
}

#[tauri::command]
pub(crate) async fn stop_project(project: String) -> Result<(), String> {
    run_blocking(move || {
        let (rt, machine) = running_engine(&project)?;
        Stacks::new(&rt, &machine)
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
) -> Result<(), String> {
    check_project(&project)?;
    let _registered = crate::project_cmd::hold_registered_project(&project).await?;
    start_host_services(&app, &mcp_os);
    run_blocking(move || {
        let (rt, _) = prepared_for_start(&project)?;
        crate::containers_cmd::apply_to_stack(
            &rt,
            &project,
            settings::Intent::Recreate,
            settings::Stop::BestEffort,
        )
        .map_err(engine_error)?;
        exec_healthy(&rt, &project)
    })
    .await
}

fn start_host_services(app: &tauri::AppHandle, mcp_os: &SharedMcpOs) {
    crate::ensure_mcp_os_running(mcp_os, app);
    crate::session_refresh::start_sync(app.clone());
}

fn configured_projects(read: &StackRead) -> Vec<String> {
    match read {
        StackRead::Read(snapshot) => snapshot
            .projects
            .iter()
            .filter(|stack| stack.in_config)
            .map(|stack| stack.name.clone())
            .collect(),
        StackRead::VmStopped | StackRead::Failed(_) => Vec::new(),
    }
}

fn apply_managed_changes(projects: &[String]) -> Vec<String> {
    let mut fields: Vec<String> = Vec::new();
    for project in projects {
        for field in apply_managed_change_now(project) {
            if !fields.contains(&field) {
                fields.push(field);
            }
        }
    }
    fields
}

fn apply_managed_change_now(project: &str) -> Vec<String> {
    match crate::project_cmd::hold_project_for_apply(project) {
        Ok(_registered) => apply_managed_change_held(project),
        Err(refusal) => {
            log::debug!("the organization change waits for the next read: {refusal}");
            Vec::new()
        }
    }
}

fn apply_managed_change_held(project: &str) -> Vec<String> {
    let bridges = crate::reconcile::current_bridges_info(project);
    let result =
        settings::apply_managed_change(&runtime::detect_runtime(), project, Some(&bridges));
    let failure = result.as_ref().err().map(ToString::to_string);
    if is_new_failure(&LAST_FAILURES, project, failure.as_deref()) {
        log::warn!(
            "the change from the organization could not be applied: {}",
            failure.as_deref().unwrap_or_default()
        );
    }
    result.map(|applied| applied.fields).unwrap_or_default()
}

fn is_new_failure(
    memory: &Mutex<BTreeMap<String, String>>,
    project: &str,
    failure: Option<&str>,
) -> bool {
    let mut seen = memory
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match failure {
        None => {
            seen.remove(project);
            false
        }
        Some(text) => {
            seen.insert(project.to_string(), text.to_string())
                .as_deref()
                != Some(text)
        }
    }
}

fn read_stacks() -> StackRead {
    stack_read(load_machine().map_err(anyhow::Error::msg), |machine| {
        Stacks::new(&runtime::detect_runtime(), machine).read()
    })
}

fn stack_read(
    machine: anyhow::Result<MachineSettings>,
    read: impl FnOnce(&MachineSettings) -> anyhow::Result<StackSnapshot>,
) -> StackRead {
    match machine.and_then(|machine| read(&machine)) {
        Ok(snapshot) => StackRead::Read(snapshot),
        Err(e) => StackRead::Failed(speedwave_runtime::api::log_sanitizer::sanitize(&format!(
            "{e:#}"
        ))),
    }
}

fn running_engine(project: &str) -> Result<(LockedRuntime, MachineSettings), String> {
    check_project(project)?;
    let rt = runtime::detect_runtime();
    if !rt.is_available() {
        return Err("The VM is not running.".to_string());
    }
    Ok((rt, load_machine()?))
}

fn prepared_for_start(project: &str) -> Result<(LockedRuntime, MachineSettings), String> {
    crate::containers_cmd::ensure_images_ready()?;
    check_project(project)?;
    let machine = load_machine()?;
    let rt = runtime::detect_runtime();
    Stacks::new(&rt, &machine)
        .require_configured(project)
        .map_err(engine_error)?;
    require_llm_provider(project)?;
    rt.ensure_ready().map_err(engine_error)?;
    crate::integrations_cmd::ensure_project_images_built(&rt, project)?;
    Ok((rt, machine))
}

fn require_llm_provider(project: &str) -> Result<(), String> {
    llm_provider_required(
        project,
        crate::containers_cmd::project_llm_is_unconfigured(project)?,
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
    crate::containers_cmd::ensure_exec_healthy(
        rt,
        project,
        &crate::chat::claude_container_name(project),
    )
    .map_err(engine_error)
}

fn engine_error(e: impl Into<anyhow::Error>) -> String {
    speedwave_runtime::api::build::user_facing_engine_error(&e.into())
}

fn load_machine() -> Result<MachineSettings, String> {
    settings::load_machine()
        .map(|loaded| loaded.settings)
        .map_err(|e| e.to_string())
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
    use speedwave_runtime::api::stacks::{StackProject, VmMemory};

    fn snapshot(projects: Vec<StackProject>) -> StackSnapshot {
        StackSnapshot {
            projects,
            memory: VmMemory::default(),
        }
    }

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
        let read = stack_read(Ok(MachineSettings::default()), |_| {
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
            |_| Ok(snapshot(Vec::new())),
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
    fn a_failure_is_new_once_and_again_after_a_success_or_a_different_failure() {
        let memory = Mutex::new(BTreeMap::new());

        assert!(is_new_failure(&memory, "acme", Some("one")));
        assert!(!is_new_failure(&memory, "acme", Some("one")));
        assert!(is_new_failure(&memory, "acme", Some("two")));
        assert!(!is_new_failure(&memory, "acme", None));
        assert!(is_new_failure(&memory, "acme", Some("two")));
    }

    #[test]
    fn the_failures_of_two_projects_are_remembered_apart() {
        let memory = Mutex::new(BTreeMap::new());

        assert!(is_new_failure(&memory, "acme", Some("one")));
        assert!(is_new_failure(&memory, "other", Some("one")));
        assert!(!is_new_failure(&memory, "acme", Some("one")));
    }

    #[test]
    fn only_configured_projects_of_a_read_stack_list_are_checked_for_an_organization_change() {
        let stack = |name: &str, in_config: bool| StackProject {
            name: name.to_string(),
            in_config,
            instances: None,
            services: vec![],
        };
        let read = StackRead::Read(snapshot(vec![stack("acme", true), stack("gone", false)]));

        assert_eq!(configured_projects(&read), vec!["acme".to_string()]);
        assert!(configured_projects(&StackRead::VmStopped).is_empty());
        assert!(configured_projects(&StackRead::Failed("x".into())).is_empty());
    }

    #[test]
    fn a_read_stack_list_passes_through() {
        let read = stack_read(Ok(MachineSettings::default()), |_| Ok(snapshot(Vec::new())));

        assert!(matches!(read, StackRead::Read(snapshot) if snapshot.projects.is_empty()));
    }
}
