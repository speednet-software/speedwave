use super::report::{runs_as_claude, ServiceMemory, ServiceReport, ServiceState, StackProject};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};

pub(super) const PROJECT_LABEL: &str = "com.docker.compose.project";
const SERVICE_LABEL: &str = "com.docker.compose.service";
const EXPLICITLY_STOPPED_LABEL: &str = "containerd.io/restart.explicitly-stopped";
const NEVER_HAPPENED: &str = "0001-01-01T00:00:00Z";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EngineContainer {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) project: String,
    pub(super) service: String,
    pub(super) state: ServiceState,
    pub(super) exit_code: Option<i64>,
    pub(super) created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct EngineContainers(pub(super) Vec<EngineContainer>);

#[derive(Deserialize)]
struct PsRow {
    id: String,
    name: String,
    project: String,
    service: String,
    stopped: String,
    status: String,
    created: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Timing {
    pub(super) started_at: Option<String>,
    pub(super) finished_at: Option<String>,
    pub(super) exit_code: Option<i64>,
}

#[derive(Deserialize)]
struct InspectEntry {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "State")]
    state: InspectState,
}

#[derive(Deserialize)]
struct InspectState {
    #[serde(rename = "ExitCode")]
    exit_code: Option<i64>,
    #[serde(rename = "StartedAt")]
    started_at: Option<String>,
    #[serde(rename = "FinishedAt")]
    finished_at: Option<String>,
}

pub(super) struct ConfiguredStack {
    pub(super) name: String,
    pub(super) expected_services: Vec<String>,
}

pub(super) fn ps_format() -> String {
    format!(
        "{{\"id\":{{{{json .ID}}}},\"name\":{{{{json .Names}}}},\
\"project\":{{{{json (.Label \"{PROJECT_LABEL}\")}}}},\
\"service\":{{{{json (.Label \"{SERVICE_LABEL}\")}}}},\
\"stopped\":{{{{json (.Label \"{EXPLICITLY_STOPPED_LABEL}\")}}}},\
\"status\":{{{{json .Status}}}},\"created\":{{{{json .CreatedAt}}}}}}"
    )
}

pub(super) fn parse_inspect(output: &str) -> anyhow::Result<HashMap<String, Timing>> {
    let entries: Vec<InspectEntry> = serde_json::from_str(output.trim())
        .map_err(|e| anyhow::anyhow!("unreadable container inspect output: {e}"))?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            let timing = Timing {
                started_at: happened(entry.state.started_at),
                finished_at: happened(entry.state.finished_at),
                exit_code: entry.state.exit_code,
            };
            (entry.id, timing)
        })
        .collect())
}

fn happened(time: Option<String>) -> Option<String> {
    time.filter(|t| !t.is_empty() && t != NEVER_HAPPENED)
}

pub(super) fn reconcile(
    containers: &EngineContainers,
    configured: &[ConfiguredStack],
    timings: &HashMap<String, Timing>,
) -> Vec<StackProject> {
    let mut projects: Vec<StackProject> = configured
        .iter()
        .map(|stack| {
            project_of(
                containers,
                &stack.name,
                true,
                &stack.expected_services,
                timings,
            )
        })
        .collect();
    let unconfigured: BTreeSet<&str> = containers
        .0
        .iter()
        .map(|c| c.project.as_str())
        .filter(|name| !configured.iter().any(|stack| stack.name == *name))
        .collect();
    projects.extend(
        unconfigured
            .into_iter()
            .map(|name| project_of(containers, name, false, &[], timings)),
    );
    projects
}

fn project_of(
    containers: &EngineContainers,
    name: &str,
    in_config: bool,
    expected: &[String],
    timings: &HashMap<String, Timing>,
) -> StackProject {
    let extra: BTreeSet<&str> = containers
        .of_project(name)
        .map(|c| c.service.as_str())
        .filter(|service| !expected.iter().any(|e| e == service))
        .collect();
    let services = expected
        .iter()
        .map(String::as_str)
        .chain(extra)
        .map(|service| service_of(containers, name, service, timings))
        .collect();
    StackProject {
        name: name.to_string(),
        in_config,
        instances: None,
        services,
    }
}

fn service_of(
    containers: &EngineContainers,
    project: &str,
    service: &str,
    timings: &HashMap<String, Timing>,
) -> ServiceReport {
    let Some(container) = containers.of_service(project, service) else {
        return ServiceReport {
            name: service.to_string(),
            state: ServiceState::NotCreated,
            exit_code: None,
            started_at: None,
            finished_at: None,
            restart_needed: None,
            memory: None,
        };
    };
    let timing = timings.get(&container.id).cloned().unwrap_or_default();
    let running = container.state == ServiceState::Running;
    let exit_code = match container.state {
        ServiceState::Exited => timing.exit_code.or(container.exit_code),
        _ => None,
    };
    ServiceReport {
        name: service.to_string(),
        state: container.state,
        exit_code,
        started_at: timing.started_at,
        finished_at: if running { None } else { timing.finished_at },
        restart_needed: None,
        memory: None,
    }
}

pub(super) fn with_memory(
    projects: &mut [StackProject],
    containers: &EngineContainers,
    memory: &HashMap<String, ServiceMemory>,
) {
    for project in projects {
        for service in &mut project.services {
            service.memory = containers
                .of_service(&project.name, &service.name)
                .and_then(|container| memory.get(&container.id))
                .copied();
        }
    }
}

impl EngineContainers {
    pub(super) fn parse(output: &str) -> anyhow::Result<Self> {
        let mut containers = Vec::new();
        for line in output.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let row: PsRow = serde_json::from_str(line)
                .map_err(|e| anyhow::anyhow!("unreadable container listing line: {e}"))?;
            if let Some(container) = row.into_container() {
                containers.push(container);
            }
        }
        Ok(Self(containers))
    }

    pub(crate) fn claude_runs(&self, project: &str) -> bool {
        self.of_service(project, crate::consts::CLAUDE_COMPOSE_SERVICE)
            .is_some_and(EngineContainer::runs_as_claude)
    }

    pub(super) fn projects_running_claude(&self) -> BTreeSet<String> {
        self.0
            .iter()
            .filter(|c| c.runs_as_claude())
            .map(|c| c.project.clone())
            .collect()
    }

    pub(super) fn of_service(&self, project: &str, service: &str) -> Option<&EngineContainer> {
        self.0
            .iter()
            .filter(|c| c.project == project && c.service == service)
            .max_by(|a, b| {
                (a.state == ServiceState::Running, &a.created_at)
                    .cmp(&(b.state == ServiceState::Running, &b.created_at))
            })
    }

    pub(super) fn of_project<'a>(
        &'a self,
        project: &'a str,
    ) -> impl Iterator<Item = &'a EngineContainer> {
        self.0.iter().filter(move |c| c.project == project)
    }

    pub(super) fn ids(&self) -> Vec<String> {
        self.0.iter().map(|c| c.id.clone()).collect()
    }

    pub(super) fn running_ids(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|c| c.state == ServiceState::Running)
            .map(|c| c.id.clone())
            .collect()
    }
}

impl EngineContainer {
    fn runs_as_claude(&self) -> bool {
        runs_as_claude(&self.service, self.state)
    }
}

impl PsRow {
    fn into_container(self) -> Option<EngineContainer> {
        if self.service.is_empty() || self.project.is_empty() {
            return None;
        }
        let (state, exit_code) = classify(&self.status, self.stopped == "true");
        Some(EngineContainer {
            id: self.id,
            name: self.name,
            project: self.project,
            service: self.service,
            state,
            exit_code,
            created_at: self.created,
        })
    }
}

fn classify(status: &str, explicitly_stopped: bool) -> (ServiceState, Option<i64>) {
    if status.starts_with("Up") {
        (ServiceState::Running, None)
    } else if status.starts_with("Exited") {
        let code = exit_code_of(status);
        if explicitly_stopped {
            (ServiceState::Stopped, None)
        } else {
            (ServiceState::Exited, code)
        }
    } else if status.starts_with("Created") {
        (ServiceState::NotCreated, None)
    } else {
        (ServiceState::Exited, exit_code_of(status))
    }
}

fn exit_code_of(status: &str) -> Option<i64> {
    let inner = status.split_once('(')?.1.split_once(')')?.0;
    inner.trim().parse().ok()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::super::test_support::ps_row_json;
    use super::*;

    fn parse(lines: &[String]) -> EngineContainers {
        EngineContainers::parse(&lines.join("\n")).unwrap()
    }

    fn configured(name: &str, services: &[&str]) -> ConfiguredStack {
        ConfiguredStack {
            name: name.to_string(),
            expected_services: services.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_row_the_format_produces_reads_back_as_a_container() {
        let mut template = ps_format();
        while let Some(start) = template.find("{{json") {
            let end = start + template[start..].find("}}").unwrap() + 2;
            template.replace_range(start..end, "\"value\"");
        }

        let container = EngineContainers::parse(&template).unwrap();

        assert_eq!(container.0.len(), 1);
        assert_eq!(container.0[0].project, "value");
        assert_eq!(container.0[0].service, "value");
    }

    #[test]
    fn a_running_container_is_running() {
        let c = parse(&[ps_row_json(
            "a1",
            "acme",
            "claude",
            "false",
            "Up",
            "2026-12-27T10:00:00Z",
        )]);

        assert_eq!(c.0.len(), 1);
        assert_eq!(c.0[0].state, ServiceState::Running);
        assert_eq!(c.0[0].exit_code, None);
        assert!(c.claude_runs("acme"));
    }

    #[test]
    fn an_exited_container_carries_its_exit_code() {
        let c = parse(&[ps_row_json(
            "a1",
            "acme",
            "mcp-slack",
            "false",
            "Exited (137) 3 minutes ago",
            "2026-12-27T10:00:00Z",
        )]);

        assert_eq!(c.0[0].state, ServiceState::Exited);
        assert_eq!(c.0[0].exit_code, Some(137));
    }

    #[test]
    fn a_container_stopped_by_the_stop_operation_is_stopped_not_exited() {
        let c = parse(&[ps_row_json(
            "a1",
            "acme",
            "mcp-slack",
            "true",
            "Exited (0) 1 second ago",
            "2026-12-27T10:00:00Z",
        )]);

        assert_eq!(c.0[0].state, ServiceState::Stopped);
        assert_eq!(c.0[0].exit_code, None);
    }

    #[test]
    fn a_created_container_that_never_ran_is_not_created() {
        let c = parse(&[ps_row_json(
            "a1",
            "acme",
            "proxy",
            "false",
            "Created",
            "2026-12-27T10:00:00Z",
        )]);

        assert_eq!(c.0[0].state, ServiceState::NotCreated);
    }

    #[test]
    fn a_container_without_a_service_label_is_left_out() {
        let c = parse(&[
            ps_row_json("a1", "acme", "", "", "Up", "2026-12-27T10:00:00Z"),
            ps_row_json(
                "a2",
                "acme",
                "claude",
                "false",
                "Up",
                "2026-12-27T10:00:00Z",
            ),
        ]);

        assert_eq!(c.0.len(), 1);
        assert_eq!(c.0[0].service, "claude");
    }

    #[test]
    fn an_unreadable_listing_line_is_an_error_not_a_shorter_list() {
        let output = format!(
            "{}\nnot json\n",
            ps_row_json(
                "a1",
                "acme",
                "claude",
                "false",
                "Up",
                "2026-12-27T10:00:00Z"
            )
        );

        let err = EngineContainers::parse(&output).unwrap_err();

        assert!(err.to_string().contains("unreadable container listing"));
    }

    #[test]
    fn an_empty_listing_is_no_containers() {
        assert!(EngineContainers::parse("").unwrap().0.is_empty());
        assert!(EngineContainers::parse("\n  \n").unwrap().0.is_empty());
    }

    #[test]
    fn the_newest_container_of_a_service_wins_unless_another_one_runs() {
        let c = parse(&[
            ps_row_json(
                "old",
                "acme",
                "proxy",
                "false",
                "Up",
                "2026-12-26T10:00:00Z",
            ),
            ps_row_json(
                "new",
                "acme",
                "proxy",
                "false",
                "Exited (1) 1 minute ago",
                "2026-12-27T10:00:00Z",
            ),
        ]);

        assert_eq!(c.of_service("acme", "proxy").unwrap().id, "old");
    }

    #[test]
    fn inspect_gives_times_and_exit_code_and_drops_the_never_happened_time() {
        let output = r#"[
            {"Id":"a1","State":{"ExitCode":0,"StartedAt":"2026-12-27T13:30:00Z","FinishedAt":"0001-01-01T00:00:00Z"}},
            {"Id":"a2","State":{"ExitCode":137,"StartedAt":"2026-12-27T13:00:00Z","FinishedAt":"2026-12-27T13:10:00Z"}}
        ]"#;

        let timings = parse_inspect(output).unwrap();

        assert_eq!(
            timings["a1"],
            Timing {
                started_at: Some("2026-12-27T13:30:00Z".into()),
                finished_at: None,
                exit_code: Some(0),
            }
        );
        assert_eq!(
            timings["a2"].finished_at.as_deref(),
            Some("2026-12-27T13:10:00Z")
        );
        assert_eq!(timings["a2"].exit_code, Some(137));
    }

    #[test]
    fn inspect_output_that_is_not_json_is_an_error() {
        assert!(parse_inspect("Error: no such container").is_err());
    }

    #[test]
    fn an_expected_service_without_a_container_is_not_created() {
        let c = parse(&[ps_row_json(
            "a1",
            "acme",
            "claude",
            "false",
            "Up",
            "2026-12-27T10:00:00Z",
        )]);

        let projects = reconcile(
            &c,
            &[configured("acme", &["claude", "proxy"])],
            &HashMap::new(),
        );

        let states: Vec<_> = projects[0]
            .services
            .iter()
            .map(|s| (s.name.as_str(), s.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("claude", ServiceState::Running),
                ("proxy", ServiceState::NotCreated)
            ]
        );
        assert!(projects[0].in_config);
    }

    #[test]
    fn a_project_outside_the_config_is_listed_with_its_containers() {
        let c = parse(&[ps_row_json(
            "z1",
            "gone",
            "claude",
            "false",
            "Up",
            "2026-12-27T10:00:00Z",
        )]);

        let projects = reconcile(&c, &[configured("acme", &["claude"])], &HashMap::new());

        assert_eq!(projects.len(), 2);
        assert_eq!(projects[0].name, "acme");
        assert_eq!(projects[0].services[0].state, ServiceState::NotCreated);
        assert_eq!(projects[1].name, "gone");
        assert!(!projects[1].in_config);
        assert_eq!(projects[1].services[0].state, ServiceState::Running);
    }

    #[test]
    fn a_container_of_a_service_nobody_expects_still_shows() {
        let c = parse(&[
            ps_row_json(
                "a1",
                "acme",
                "claude",
                "false",
                "Up",
                "2026-12-27T10:00:00Z",
            ),
            ps_row_json(
                "a2",
                "acme",
                "mcp-slack",
                "false",
                "Up",
                "2026-12-27T10:00:00Z",
            ),
        ]);

        let projects = reconcile(&c, &[configured("acme", &["claude"])], &HashMap::new());

        let names: Vec<_> = projects[0]
            .services
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, vec!["claude", "mcp-slack"]);
    }

    #[test]
    fn times_and_exit_code_come_from_inspect_and_exit_code_only_for_exited() {
        let c = parse(&[
            ps_row_json(
                "a1",
                "acme",
                "claude",
                "false",
                "Up",
                "2026-12-27T10:00:00Z",
            ),
            ps_row_json(
                "a2",
                "acme",
                "proxy",
                "false",
                "Exited (1) 1 minute ago",
                "2026-12-27T10:00:00Z",
            ),
            ps_row_json(
                "a3",
                "acme",
                "mcp-hub",
                "true",
                "Exited (0) 1 minute ago",
                "2026-12-27T10:00:00Z",
            ),
        ]);
        let timings = parse_inspect(
            r#"[
            {"Id":"a1","State":{"ExitCode":0,"StartedAt":"2026-12-27T13:30:00Z","FinishedAt":"0001-01-01T00:00:00Z"}},
            {"Id":"a2","State":{"ExitCode":137,"StartedAt":"2026-12-27T13:00:00Z","FinishedAt":"2026-12-27T13:10:00Z"}},
            {"Id":"a3","State":{"ExitCode":143,"StartedAt":"2026-12-27T13:00:00Z","FinishedAt":"2026-12-27T13:20:00Z"}}
        ]"#,
        )
        .unwrap();

        let projects = reconcile(
            &c,
            &[configured("acme", &["claude", "proxy", "mcp-hub"])],
            &timings,
        );

        let by_name: HashMap<_, _> = projects[0]
            .services
            .iter()
            .map(|s| (s.name.as_str(), s))
            .collect();
        assert_eq!(
            by_name["claude"].started_at.as_deref(),
            Some("2026-12-27T13:30:00Z")
        );
        assert_eq!(by_name["claude"].finished_at, None);
        assert_eq!(by_name["claude"].exit_code, None);
        assert_eq!(by_name["proxy"].exit_code, Some(137));
        assert_eq!(
            by_name["proxy"].finished_at.as_deref(),
            Some("2026-12-27T13:10:00Z")
        );
        assert_eq!(by_name["mcp-hub"].state, ServiceState::Stopped);
        assert_eq!(by_name["mcp-hub"].exit_code, None);
    }

    #[test]
    fn the_exit_code_falls_back_to_the_status_text_without_inspect() {
        let c = parse(&[ps_row_json(
            "a2",
            "acme",
            "proxy",
            "false",
            "Exited (2) 1 minute ago",
            "2026-12-27T10:00:00Z",
        )]);

        let projects = reconcile(&c, &[configured("acme", &["proxy"])], &HashMap::new());

        assert_eq!(projects[0].services[0].exit_code, Some(2));
        assert_eq!(projects[0].services[0].started_at, None);
    }

    #[test]
    fn a_project_runs_when_its_claude_container_runs_and_not_for_another_service() {
        let c = parse(&[
            ps_row_json(
                "a1",
                "acme",
                "claude",
                "false",
                "Exited (0) 1 minute ago",
                "2026-12-27T10:00:00Z",
            ),
            ps_row_json("a2", "acme", "proxy", "false", "Up", "2026-12-27T10:00:00Z"),
            ps_row_json(
                "b1",
                "other",
                "claude",
                "false",
                "Up",
                "2026-12-27T10:00:00Z",
            ),
        ]);

        assert!(!c.claude_runs("acme"));
        assert!(c.claude_runs("other"));
        assert_eq!(
            c.projects_running_claude().into_iter().collect::<Vec<_>>(),
            vec!["other".to_string()]
        );
    }
}
