use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use speedwave_runtime::api::pii_ner_service::{DetectorHolder, DetectorRun, DetectorStatus};
use speedwave_runtime::api::stacks::{ServiceReport, StackProject};

use crate::health::{DetectedIde, McpOsHealth, VmHealth};

const IDE_BRIDGE: &str = "ide";

pub(crate) type LastProjects = Arc<Mutex<Vec<ProjectHealth>>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SessionCounts {
    chat: usize,
    cli: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ProjectHealth {
    name: String,
    in_config: bool,
    sessions: Option<SessionCounts>,
    services: Vec<ServiceReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum PiiNerState {
    Stopped,
    Running,
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PiiNerHolder {
    Desktop,
    Cli { pid: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct PiiNerHealth {
    state: PiiNerState,
    port: Option<u16>,
    holder: Option<PiiNerHolder>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HostHealth {
    pub(crate) pii_ner: PiiNerHealth,
    pub(crate) mcp_os: McpOsHealth,
    pub(crate) detected_ides: Vec<DetectedIde>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum BridgeState {
    Connected,
    Listening,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct BridgeHealth {
    project: String,
    bridge: String,
    port: Option<u16>,
    state: BridgeState,
    error: Option<String>,
}

pub(crate) struct IdeBridgeSnapshot {
    pub(crate) project: String,
    pub(crate) port: u16,
    pub(crate) upstream_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SystemHealthReport {
    vm: VmHealth,
    host: HostHealth,
    read_error: Option<String>,
    projects: Vec<ProjectHealth>,
    bridges: Vec<BridgeHealth>,
    mdm_applied: Vec<String>,
}

impl SystemHealthReport {
    pub(crate) fn with_bridges(mut self, rows: Vec<BridgeHealth>) -> Self {
        self.bridges = rows;
        self
    }

    pub(crate) fn with_mdm_applied(mut self, fields: Vec<String>) -> Self {
        self.mdm_applied = fields;
        self
    }
}

pub(crate) enum StackRead {
    VmStopped,
    Read(Vec<StackProject>),
    Failed(String),
}

pub(crate) fn assemble(
    vm: VmHealth,
    host: HostHealth,
    read: StackRead,
    chat_instances: impl Fn(&str) -> BTreeSet<String>,
    last: &LastProjects,
) -> SystemHealthReport {
    let mut read_error = None;
    let projects = match read {
        StackRead::VmStopped => Vec::new(),
        StackRead::Read(stacks) => stacks
            .into_iter()
            .map(|stack| project_health(stack, &chat_instances))
            .collect(),
        StackRead::Failed(error) => {
            read_error = Some(error);
            lock(last).clone()
        }
    };
    *lock(last) = projects.clone();
    SystemHealthReport {
        vm,
        host,
        read_error,
        projects,
        bridges: Vec::new(),
        mdm_applied: Vec::new(),
    }
}

pub(crate) fn ide_rows(
    running: Vec<IdeBridgeSnapshot>,
    failures: &BTreeMap<String, String>,
    ide_alive: impl Fn(u16) -> bool,
) -> Vec<BridgeHealth> {
    let mut rows: Vec<BridgeHealth> = running
        .into_iter()
        .map(|bridge| BridgeHealth {
            project: bridge.project,
            bridge: IDE_BRIDGE.to_string(),
            port: Some(bridge.port),
            state: if bridge.upstream_port.is_some_and(&ide_alive) {
                BridgeState::Connected
            } else {
                BridgeState::Listening
            },
            error: None,
        })
        .collect();
    rows.extend(failures.iter().map(|(project, error)| BridgeHealth {
        project: project.clone(),
        bridge: IDE_BRIDGE.to_string(),
        port: None,
        state: BridgeState::Failed,
        error: Some(error.clone()),
    }));
    rows.sort_by(|a, b| a.project.cmp(&b.project));
    rows
}

pub(crate) fn pii_ner_health(status: DetectorStatus) -> PiiNerHealth {
    PiiNerHealth {
        state: match status.run {
            DetectorRun::Stopped => PiiNerState::Stopped,
            DetectorRun::Running => PiiNerState::Running,
            DetectorRun::Loading => PiiNerState::Loading,
            DetectorRun::Ready => PiiNerState::Ready,
            DetectorRun::Failed => PiiNerState::Failed,
        },
        port: status.port,
        holder: status.holder.map(|holder| match holder {
            DetectorHolder::ThisProcess => PiiNerHolder::Desktop,
            DetectorHolder::Process(pid) => PiiNerHolder::Cli { pid },
        }),
    }
}

fn project_health(
    stack: StackProject,
    chat_instances: &impl Fn(&str) -> BTreeSet<String>,
) -> ProjectHealth {
    let sessions = stack.instances.as_ref().map(|instances| {
        let chat = chat_instances(&stack.name);
        let in_chat = instances.iter().filter(|id| chat.contains(*id)).count();
        SessionCounts {
            chat: in_chat,
            cli: instances.len() - in_chat,
        }
    });
    ProjectHealth {
        name: stack.name,
        in_config: stack.in_config,
        sessions,
        services: stack.services,
    }
}

fn lock(last: &LastProjects) -> std::sync::MutexGuard<'_, Vec<ProjectHealth>> {
    last.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;

    fn vm(running: bool) -> VmHealth {
        VmHealth {
            running,
            vm_type: "Lima".into(),
        }
    }

    fn host() -> HostHealth {
        HostHealth {
            pii_ner: pii_ner_health(DetectorStatus {
                run: DetectorRun::Stopped,
                port: None,
                holder: None,
            }),
            mcp_os: McpOsHealth { running: false },
            detected_ides: vec![],
        }
    }

    fn stack(name: &str, instances: Option<&[&str]>) -> StackProject {
        StackProject {
            name: name.to_string(),
            in_config: true,
            instances: instances.map(|ids| ids.iter().map(|id| id.to_string()).collect()),
            services: vec![],
        }
    }

    fn no_chat(_: &str) -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn last_of(projects: Vec<ProjectHealth>) -> LastProjects {
        Arc::new(Mutex::new(projects))
    }

    fn known(name: &str) -> ProjectHealth {
        ProjectHealth {
            name: name.to_string(),
            in_config: true,
            sessions: None,
            services: vec![],
        }
    }

    #[test]
    fn sessions_split_into_chat_and_cli_by_the_ids_desktop_started() {
        let last = last_of(vec![]);
        let chat = |project: &str| -> BTreeSet<String> {
            if project == "acme" {
                BTreeSet::from(["a".to_string(), "b".to_string()])
            } else {
                BTreeSet::new()
            }
        };

        let report = assemble(
            vm(true),
            host(),
            StackRead::Read(vec![stack("acme", Some(&["a", "x", "y"]))]),
            chat,
            &last,
        );

        assert_eq!(
            report.projects[0].sessions,
            Some(SessionCounts { chat: 1, cli: 2 })
        );
    }

    #[test]
    fn sessions_are_null_when_the_count_is_unknown() {
        let report = assemble(
            vm(true),
            host(),
            StackRead::Read(vec![stack("acme", None)]),
            no_chat,
            &last_of(vec![]),
        );

        assert_eq!(report.projects[0].sessions, None);
    }

    #[test]
    fn a_read_error_keeps_the_last_successful_projects() {
        let last = last_of(vec![]);
        assemble(
            vm(true),
            host(),
            StackRead::Read(vec![stack("acme", None)]),
            no_chat,
            &last,
        );

        let report = assemble(
            vm(true),
            host(),
            StackRead::Failed("engine down".to_string()),
            no_chat,
            &last,
        );

        assert_eq!(report.read_error.as_deref(), Some("engine down"));
        assert_eq!(report.projects, vec![known("acme")]);
        assert_eq!(*lock(&last), vec![known("acme")]);
    }

    #[test]
    fn a_stopped_vm_has_no_projects_and_no_error() {
        let last = last_of(vec![known("acme")]);

        let report = assemble(vm(false), host(), StackRead::VmStopped, no_chat, &last);

        assert!(report.projects.is_empty());
        assert_eq!(report.read_error, None);
        assert!(lock(&last).is_empty());
    }

    #[test]
    fn the_report_serializes_in_snake_case_with_the_agreed_shape() {
        let report = assemble(
            vm(true),
            host(),
            StackRead::Read(vec![stack("acme", Some(&["x"]))]),
            no_chat,
            &last_of(vec![]),
        );

        let json = serde_json::to_value(&report).unwrap();

        assert_eq!(json["read_error"], serde_json::Value::Null);
        assert_eq!(json["projects"][0]["sessions"]["cli"], 1);
        assert_eq!(json["host"]["pii_ner"]["state"], "stopped");
        assert_eq!(json["host"]["pii_ner"]["holder"], serde_json::Value::Null);
    }

    #[test]
    fn a_detector_of_this_process_shows_the_desktop_as_holder() {
        let health = pii_ner_health(DetectorStatus {
            run: DetectorRun::Ready,
            port: Some(51734),
            holder: Some(DetectorHolder::ThisProcess),
        });

        assert_eq!(health.state, PiiNerState::Ready);
        assert_eq!(health.port, Some(51734));
        assert_eq!(health.holder, Some(PiiNerHolder::Desktop));
    }

    #[test]
    fn a_detector_of_another_process_shows_the_cli_and_its_pid() {
        let health = pii_ner_health(DetectorStatus {
            run: DetectorRun::Running,
            port: Some(51734),
            holder: Some(DetectorHolder::Process(4812)),
        });
        let json = serde_json::to_value(health).unwrap();

        assert_eq!(json["state"], "running");
        assert_eq!(
            json["holder"],
            serde_json::json!({"kind": "cli", "pid": 4812})
        );
        assert!(json.get("auth_token").is_none());
    }

    #[test]
    fn a_stopped_detector_without_a_lock_has_no_holder() {
        let health = pii_ner_health(DetectorStatus {
            run: DetectorRun::Stopped,
            port: None,
            holder: None,
        });

        assert_eq!(health.holder, None);
        assert_eq!(health.port, None);
    }

    #[test]
    fn the_fields_of_an_applied_organization_change_travel_with_the_report() {
        let last = last_of(vec![]);
        let report = assemble(vm(true), host(), StackRead::Read(vec![]), no_chat, &last);

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["mdm_applied"], serde_json::json!([]));

        let json =
            serde_json::to_value(report.with_mdm_applied(vec!["access mode".to_string()])).unwrap();
        assert_eq!(json["mdm_applied"], serde_json::json!(["access mode"]));
    }

    fn snapshot(project: &str, port: u16, upstream_port: Option<u16>) -> IdeBridgeSnapshot {
        IdeBridgeSnapshot {
            project: project.to_string(),
            port,
            upstream_port,
        }
    }

    #[test]
    fn a_bridge_with_a_live_ide_window_is_connected() {
        let rows = ide_rows(
            vec![snapshot("resql", 52811, Some(63342))],
            &BTreeMap::new(),
            |port| port == 63342,
        );

        assert_eq!(
            serde_json::to_value(&rows).unwrap(),
            serde_json::json!([
                { "project": "resql", "bridge": "ide", "port": 52811, "state": "connected", "error": null }
            ])
        );
    }

    #[test]
    fn a_bridge_without_an_ide_or_with_a_dead_window_is_listening() {
        let rows = ide_rows(
            vec![
                snapshot("resql", 52811, None),
                snapshot("beta", 52812, Some(63342)),
            ],
            &BTreeMap::new(),
            |_| false,
        );

        let states: Vec<_> = rows
            .iter()
            .map(|row| (row.project.as_str(), row.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("beta", BridgeState::Listening),
                ("resql", BridgeState::Listening)
            ]
        );
    }

    #[test]
    fn a_bridge_that_failed_to_start_is_failed_with_its_error_and_no_port() {
        let failures = BTreeMap::from([("acme".to_string(), "address in use".to_string())]);

        let rows = ide_rows(vec![snapshot("resql", 52811, None)], &failures, |_| true);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].project, "acme");
        assert_eq!(rows[0].state, BridgeState::Failed);
        assert_eq!(rows[0].port, None);
        assert_eq!(rows[0].error.as_deref(), Some("address in use"));
    }

    #[test]
    fn the_report_carries_the_bridge_rows_and_no_single_ide_bridge() {
        let rows = ide_rows(
            vec![snapshot("resql", 52811, None)],
            &BTreeMap::new(),
            |_| true,
        );
        let report = assemble(
            vm(true),
            host(),
            StackRead::Read(vec![]),
            no_chat,
            &last_of(vec![]),
        )
        .with_bridges(rows);

        let json = serde_json::to_value(&report).unwrap();

        assert_eq!(json["bridges"][0]["project"], "resql");
        assert!(json["host"].get("ide_bridge").is_none());
        assert!(json["host"]["detected_ides"].is_array());
    }
}
