use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use speedwave_runtime::api::host_memory::HostMemory;
use speedwave_runtime::api::pii_ner_service::{DetectorHolder, DetectorRun, DetectorStatus};
use speedwave_runtime::api::stacks::{ServiceReport, StackProject, StackSnapshot, VmMemory};

use crate::bridges::plugin_bridge_registry::PluginBridgeSnapshot;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum BridgeState {
    Listening,
    Connected,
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

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HostHealth {
    pub(crate) pii_ner: PiiNerHealth,
    pub(crate) mcp_os: McpOsHealth,
    pub(crate) detected_ides: Vec<DetectedIde>,
}

pub(crate) struct IdeBridgeSnapshot {
    pub(crate) project: String,
    pub(crate) port: u16,
    pub(crate) upstream_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MemoryReport {
    host_total: Option<u64>,
    vm_allocated: Option<u64>,
    vm_used: Option<u64>,
    vm_host_resident: Option<u64>,
    desktop_resident: Option<u64>,
    mcp_os_resident: Option<u64>,
    read_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SystemHealthReport {
    vm: VmHealth,
    host: HostHealth,
    memory: MemoryReport,
    read_error: Option<String>,
    projects: Vec<ProjectHealth>,
    bridges: Vec<BridgeHealth>,
    mdm_applied: Vec<String>,
}

impl SystemHealthReport {
    pub(crate) fn with_ide_bridges(
        mut self,
        rows: Vec<BridgeHealth>,
        project_order: &[String],
    ) -> Self {
        self.bridges.extend(rows);
        sort_bridge_rows(&mut self.bridges, project_order);
        self
    }

    pub(crate) fn with_mdm_applied(mut self, fields: Vec<String>) -> Self {
        self.mdm_applied = fields;
        self
    }
}

pub(crate) enum StackRead {
    VmStopped,
    Read(StackSnapshot),
    Failed(String),
}

pub(crate) fn assemble(
    vm: VmHealth,
    host: HostHealth,
    host_memory: HostMemory,
    read: StackRead,
    chat_instances: impl Fn(&str) -> BTreeSet<String>,
    last: &LastProjects,
    bridges: Vec<PluginBridgeSnapshot>,
) -> SystemHealthReport {
    let mut read_error = None;
    let (projects, vm_memory) = match read {
        StackRead::VmStopped => (Vec::new(), VmMemory::default()),
        StackRead::Read(snapshot) => (
            snapshot
                .projects
                .into_iter()
                .map(|stack| project_health(stack, &chat_instances))
                .collect(),
            snapshot.memory,
        ),
        StackRead::Failed(error) => {
            let vm_memory = VmMemory {
                read_error: Some(error.clone()),
                ..VmMemory::default()
            };
            read_error = Some(error);
            (
                lock(last)
                    .iter()
                    .cloned()
                    .map(ProjectHealth::without_memory)
                    .collect(),
                vm_memory,
            )
        }
    };
    *lock(last) = projects.clone();
    let bridges = bridge_rows(bridges);
    SystemHealthReport {
        vm,
        host,
        memory: MemoryReport::new(host_memory, vm_memory),
        read_error,
        projects,
        bridges,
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

impl ProjectHealth {
    fn without_memory(self) -> Self {
        Self {
            services: self
                .services
                .into_iter()
                .map(ServiceReport::without_memory)
                .collect(),
            ..self
        }
    }
}

impl MemoryReport {
    fn new(host: HostMemory, vm: VmMemory) -> Self {
        Self {
            host_total: host.host_total,
            vm_allocated: vm.allocated,
            vm_used: vm.used,
            vm_host_resident: vm.host_resident,
            desktop_resident: host.desktop_resident,
            mcp_os_resident: host.mcp_os_resident,
            read_error: vm
                .read_error
                .map(|error| speedwave_runtime::api::log_sanitizer::sanitize(&error)),
        }
    }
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

fn bridge_rows(snapshots: Vec<PluginBridgeSnapshot>) -> Vec<BridgeHealth> {
    snapshots
        .into_iter()
        .map(|snapshot| BridgeHealth {
            project: snapshot.key.project,
            bridge: snapshot.key.slug,
            port: snapshot.port,
            state: match (&snapshot.error, snapshot.paired) {
                (Some(_), _) => BridgeState::Failed,
                (None, true) => BridgeState::Connected,
                (None, false) => BridgeState::Listening,
            },
            error: snapshot.error,
        })
        .collect()
}

fn sort_bridge_rows(rows: &mut [BridgeHealth], project_order: &[String]) {
    let position = |project: &str| {
        project_order
            .iter()
            .position(|known| known == project)
            .unwrap_or(project_order.len())
    };
    rows.sort_by(|a, b| {
        position(&a.project)
            .cmp(&position(&b.project))
            .then_with(|| a.project.cmp(&b.project))
            .then_with(|| a.bridge.cmp(&b.bridge))
    });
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

    fn read_of(projects: Vec<StackProject>) -> StackRead {
        StackRead::Read(StackSnapshot {
            projects,
            memory: VmMemory::default(),
        })
    }

    fn no_host_memory() -> HostMemory {
        HostMemory {
            host_total: None,
            desktop_resident: None,
            mcp_os_resident: None,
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
            no_host_memory(),
            read_of(vec![stack("acme", Some(&["a", "x", "y"]))]),
            chat,
            &last,
            vec![],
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
            no_host_memory(),
            read_of(vec![stack("acme", None)]),
            no_chat,
            &last_of(vec![]),
            vec![],
        );

        assert_eq!(report.projects[0].sessions, None);
    }

    #[test]
    fn a_read_error_keeps_the_last_successful_projects() {
        let last = last_of(vec![]);
        assemble(
            vm(true),
            host(),
            no_host_memory(),
            read_of(vec![stack("acme", None)]),
            no_chat,
            &last,
            vec![],
        );

        let report = assemble(
            vm(true),
            host(),
            no_host_memory(),
            StackRead::Failed("engine down".to_string()),
            no_chat,
            &last,
            vec![],
        );

        assert_eq!(report.read_error.as_deref(), Some("engine down"));
        assert_eq!(report.projects, vec![known("acme")]);
        assert_eq!(*lock(&last), vec![known("acme")]);
    }

    #[test]
    fn a_stopped_vm_has_no_projects_and_no_error() {
        let last = last_of(vec![known("acme")]);

        let report = assemble(
            vm(false),
            host(),
            no_host_memory(),
            StackRead::VmStopped,
            no_chat,
            &last,
            vec![],
        );

        assert!(report.projects.is_empty());
        assert_eq!(report.read_error, None);
        assert!(lock(&last).is_empty());
    }

    #[test]
    fn the_report_serializes_in_snake_case_with_the_agreed_shape() {
        let report = assemble(
            vm(true),
            host(),
            no_host_memory(),
            read_of(vec![stack("acme", Some(&["x"]))]),
            no_chat,
            &last_of(vec![]),
            vec![],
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
        let report = assemble(
            vm(true),
            host(),
            no_host_memory(),
            read_of(vec![]),
            no_chat,
            &last,
            vec![],
        );

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["mdm_applied"], serde_json::json!([]));

        let json =
            serde_json::to_value(report.with_mdm_applied(vec!["access mode".to_string()])).unwrap();
        assert_eq!(json["mdm_applied"], serde_json::json!(["access mode"]));
    }

    fn plugin_snapshot(
        project: &str,
        slug: &str,
        port: Option<u16>,
        paired: bool,
        error: Option<&str>,
    ) -> PluginBridgeSnapshot {
        PluginBridgeSnapshot {
            key: crate::bridges::plugin_bridge_registry::PluginBridgeKey::new(project, slug),
            port,
            paired,
            error: error.map(str::to_string),
        }
    }

    fn ide_snapshot(project: &str, port: u16, upstream_port: Option<u16>) -> IdeBridgeSnapshot {
        IdeBridgeSnapshot {
            project: project.to_string(),
            port,
            upstream_port,
        }
    }

    #[test]
    fn a_bridge_with_a_live_ide_window_is_connected() {
        let rows = ide_rows(
            vec![ide_snapshot("resql", 52811, Some(63342))],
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
                ide_snapshot("resql", 52811, None),
                ide_snapshot("beta", 52812, Some(63342)),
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

        let rows = ide_rows(vec![ide_snapshot("resql", 52811, None)], &failures, |_| {
            true
        });

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].project, "acme");
        assert_eq!(rows[0].state, BridgeState::Failed);
        assert_eq!(rows[0].port, None);
        assert_eq!(rows[0].error.as_deref(), Some("address in use"));
    }

    #[test]
    fn bridge_rows_follow_the_project_order_then_the_bridge_name() {
        let last = last_of(vec![]);
        let snapshots = vec![
            plugin_snapshot("speedwave", "figma", Some(5), false, None),
            plugin_snapshot("resql", "figma", Some(3), false, None),
            plugin_snapshot("resql", "bridge-b", Some(4), false, None),
            plugin_snapshot("ghost", "figma", Some(6), false, None),
        ];
        let ide = ide_rows(
            vec![ide_snapshot("resql", 52811, None)],
            &BTreeMap::new(),
            |_| true,
        );

        let report = assemble(
            vm(true),
            host(),
            no_host_memory(),
            read_of(vec![stack("speedwave", None), stack("resql", None)]),
            no_chat,
            &last,
            snapshots,
        )
        .with_ide_bridges(ide, &order(&["speedwave", "resql"]));

        assert_eq!(
            bridge_order(&report),
            [
                ("speedwave", "figma"),
                ("resql", "bridge-b"),
                ("resql", "figma"),
                ("resql", "ide"),
                ("ghost", "figma"),
            ]
        );
    }

    #[test]
    fn bridge_rows_keep_the_project_order_of_the_settings_while_the_vm_is_stopped() {
        let snapshots = vec![
            plugin_snapshot("acme", "figma", Some(3), false, None),
            plugin_snapshot("speedwave", "figma", Some(5), false, None),
        ];
        let ide = ide_rows(
            vec![
                ide_snapshot("acme", 52811, None),
                ide_snapshot("resql", 52812, None),
            ],
            &BTreeMap::new(),
            |_| true,
        );

        let report = assemble(
            vm(false),
            host(),
            no_host_memory(),
            StackRead::VmStopped,
            no_chat,
            &last_of(vec![]),
            snapshots,
        )
        .with_ide_bridges(ide, &order(&["speedwave", "resql", "acme"]));

        assert_eq!(
            bridge_order(&report),
            [
                ("speedwave", "figma"),
                ("resql", "ide"),
                ("acme", "figma"),
                ("acme", "ide"),
            ]
        );
    }

    #[test]
    fn bridge_rows_of_projects_outside_the_settings_come_last_by_name() {
        let ide = ide_rows(
            vec![
                ide_snapshot("zeta", 52811, None),
                ide_snapshot("ghost", 52812, None),
                ide_snapshot("resql", 52813, None),
            ],
            &BTreeMap::new(),
            |_| true,
        );

        let report = assemble(
            vm(false),
            host(),
            no_host_memory(),
            StackRead::VmStopped,
            no_chat,
            &last_of(vec![]),
            vec![],
        )
        .with_ide_bridges(ide, &order(&["resql"]));

        assert_eq!(
            bridge_order(&report),
            [("resql", "ide"), ("ghost", "ide"), ("zeta", "ide")]
        );
    }

    #[test]
    fn a_bridge_row_is_listening_connected_or_failed_with_its_error() {
        let snapshots = vec![
            plugin_snapshot("resql", "a", Some(1), false, None),
            plugin_snapshot("resql", "b", Some(2), true, None),
            plugin_snapshot(
                "resql",
                "c",
                None,
                false,
                Some("HostBridge 'c': bind on 127.0.0.1:0 failed"),
            ),
        ];

        let report = assemble(
            vm(true),
            host(),
            no_host_memory(),
            read_of(vec![stack("resql", None)]),
            no_chat,
            &last_of(vec![]),
            snapshots,
        );

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["bridges"],
            serde_json::json!([
                {"project": "resql", "bridge": "a", "port": 1, "state": "listening", "error": null},
                {"project": "resql", "bridge": "b", "port": 2, "state": "connected", "error": null},
                {
                    "project": "resql",
                    "bridge": "c",
                    "port": null,
                    "state": "failed",
                    "error": "HostBridge 'c': bind on 127.0.0.1:0 failed"
                },
            ])
        );
    }

    #[test]
    fn ide_rows_join_the_plugin_rows_in_one_ordered_list_without_a_single_ide_bridge() {
        let ide = ide_rows(
            vec![ide_snapshot("resql", 52811, None)],
            &BTreeMap::new(),
            |_| true,
        );
        let report = assemble(
            vm(true),
            host(),
            no_host_memory(),
            read_of(vec![stack("speedwave", None), stack("resql", None)]),
            no_chat,
            &last_of(vec![]),
            vec![
                plugin_snapshot("speedwave", "figma", Some(5), false, None),
                plugin_snapshot("resql", "figma", Some(3), false, None),
            ],
        )
        .with_ide_bridges(ide, &order(&["speedwave", "resql"]));

        assert_eq!(
            bridge_order(&report),
            [("speedwave", "figma"), ("resql", "figma"), ("resql", "ide")]
        );
        let json = serde_json::to_value(&report).unwrap();
        assert!(json["host"].get("ide_bridge").is_none());
        assert!(json["host"]["detected_ides"].is_array());
    }

    #[test]
    fn bridge_rows_match_ts_mirror() {
        use crate::ts_mirror::{rust_fields, serde_names, ts_interface_fields, ts_union_members};
        let ts = include_str!("../../src/src/app/models/health.ts");
        let sample = BridgeHealth {
            project: "resql".into(),
            bridge: "figma".into(),
            port: None,
            state: BridgeState::Listening,
            error: None,
        };

        assert_eq!(
            rust_fields(&sample),
            ts_interface_fields(ts, "BridgeHealth")
        );
        assert_eq!(
            serde_names(&[
                BridgeState::Listening,
                BridgeState::Connected,
                BridgeState::Failed
            ]),
            ts_union_members(ts, "BridgeState")
        );
    }

    fn order(projects: &[&str]) -> Vec<String> {
        projects.iter().map(|name| name.to_string()).collect()
    }

    fn bridge_order(report: &SystemHealthReport) -> Vec<(&str, &str)> {
        report
            .bridges
            .iter()
            .map(|row| (row.project.as_str(), row.bridge.as_str()))
            .collect()
    }

    fn host_memory() -> HostMemory {
        HostMemory {
            host_total: Some(34_359_738_368),
            desktop_resident: Some(671_088_640),
            mcp_os_resident: Some(96_468_992),
        }
    }

    fn vm_memory() -> VmMemory {
        VmMemory {
            allocated: Some(17_179_869_184),
            used: Some(6_335_076_761),
            host_resident: Some(10_522_669_875),
            read_error: None,
        }
    }

    fn memory_json(host_memory: HostMemory, read: StackRead) -> serde_json::Value {
        let report = assemble(
            vm(true),
            host(),
            host_memory,
            read,
            no_chat,
            &last_of(vec![known("acme")]),
            vec![],
        );
        serde_json::to_value(&report).unwrap()
    }

    #[test]
    fn the_memory_object_carries_the_host_the_vm_and_the_processes_in_bytes() {
        let read = StackRead::Read(StackSnapshot {
            projects: vec![],
            memory: vm_memory(),
        });

        let json = memory_json(host_memory(), read);

        assert_eq!(
            json["memory"],
            serde_json::json!({
                "host_total": 34359738368u64,
                "vm_allocated": 17179869184u64,
                "vm_used": 6335076761u64,
                "vm_host_resident": 10522669875u64,
                "desktop_resident": 671088640u64,
                "mcp_os_resident": 96468992u64,
                "read_error": null,
            })
        );
    }

    #[test]
    fn a_stopped_vm_leaves_the_host_numbers_and_nulls_the_vm_ones() {
        let json = memory_json(host_memory(), StackRead::VmStopped);

        assert_eq!(json["memory"]["host_total"], 34359738368u64);
        assert_eq!(json["memory"]["desktop_resident"], 671088640u64);
        for field in ["vm_allocated", "vm_used", "vm_host_resident", "read_error"] {
            assert_eq!(json["memory"][field], serde_json::Value::Null, "{field}");
        }
    }

    #[test]
    fn a_memory_read_error_is_sanitized_and_never_becomes_the_read_error_of_the_report() {
        let read = StackRead::Read(StackSnapshot {
            projects: vec![stack("acme", None)],
            memory: VmMemory {
                allocated: Some(17_179_869_184),
                used: None,
                host_resident: None,
                read_error: Some("stats failed: Bearer abc123secret".to_string()),
            },
        });

        let json = memory_json(host_memory(), read);

        let message = json["memory"]["read_error"].as_str().unwrap();
        assert!(message.contains("stats failed"));
        assert!(!message.contains("abc123secret"));
        assert_eq!(json["memory"]["vm_allocated"], 17179869184u64);
        assert_eq!(json["memory"]["vm_used"], serde_json::Value::Null);
        assert_eq!(json["read_error"], serde_json::Value::Null);
        assert_eq!(json["projects"][0]["name"], "acme");
    }

    #[test]
    fn a_failed_stack_read_says_so_in_the_memory_too_and_keeps_the_host_numbers() {
        let json = memory_json(
            host_memory(),
            StackRead::Failed("engine down: Bearer abc123secret".into()),
        );

        assert!(json["read_error"].as_str().unwrap().contains("engine down"));
        let message = json["memory"]["read_error"].as_str().unwrap();
        assert!(message.contains("engine down"));
        assert!(!message.contains("abc123secret"));
        assert_eq!(json["memory"]["vm_used"], serde_json::Value::Null);
        assert_eq!(json["memory"]["vm_allocated"], serde_json::Value::Null);
        assert_eq!(json["memory"]["host_total"], 34359738368u64);
    }

    #[test]
    fn a_failed_stack_read_reuses_the_projects_of_the_last_read() {
        let last = last_of(vec![known("acme"), known("other")]);

        let json = serde_json::to_value(assemble(
            vm(true),
            host(),
            no_host_memory(),
            StackRead::Failed("engine down".into()),
            no_chat,
            &last,
            vec![],
        ))
        .unwrap();

        assert_eq!(json["projects"][0]["name"], "acme");
        assert_eq!(json["projects"][1]["name"], "other");
        assert_eq!(json["read_error"], "engine down");
    }
}
