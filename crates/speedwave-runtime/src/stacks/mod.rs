mod ops;
mod parse;
mod report;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_support;

use crate::runtime::{ContainerRuntime, LockedRuntime};
use crate::settings::MachineSettings;
use parse::{ConfiguredStack, Timing};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

pub use ops::StackError;
pub(crate) use parse::EngineContainers;
use report::ServiceState;
pub use report::{RestartNeeded, ServiceReport, StackProject};

const SESSION_SCAN_TIMEOUT: Duration = Duration::from_secs(3);

/// Reads and operates project stacks.
pub struct Stacks<'a> {
    runtime: &'a LockedRuntime,
    machine: &'a MachineSettings,
    data_dir: &'a Path,
}

/// Projects whose `claude` runs.
pub fn running_projects(runtime: &LockedRuntime) -> anyhow::Result<BTreeSet<String>> {
    Ok(runtime.engine_containers()?.projects_running_claude())
}

pub(crate) fn list_containers(engine: &dyn ContainerRuntime) -> anyhow::Result<EngineContainers> {
    let output = engine.engine_ps_all(
        &format!("label={}", parse::PROJECT_LABEL),
        &parse::ps_format(),
    )?;
    EngineContainers::parse(&output)
}

impl<'a> Stacks<'a> {
    /// Binds the runtime and the machine settings.
    pub fn new(runtime: &'a LockedRuntime, machine: &'a MachineSettings) -> Self {
        Self::in_data_dir(runtime, machine, crate::consts::data_dir())
    }

    fn in_data_dir(
        runtime: &'a LockedRuntime,
        machine: &'a MachineSettings,
        data_dir: &'a Path,
    ) -> Self {
        Self {
            runtime,
            machine,
            data_dir,
        }
    }

    /// Reads every project stack.
    pub fn read(&self) -> anyhow::Result<Vec<StackProject>> {
        let containers = self.runtime.engine_containers()?;
        let timings = self.timings(&containers);
        let mut projects = parse::reconcile(&containers, &self.configured(), &timings);
        for project in &mut projects {
            if project.claude_runs() {
                project.instances = self.instances_of(&project.name);
            }
        }
        Ok(projects)
    }

    fn configured(&self) -> Vec<ConfiguredStack> {
        self.machine
            .projects
            .iter()
            .map(|entry| ConfiguredStack {
                name: entry.name.clone(),
                expected_services: self.expected_services(entry),
            })
            .collect()
    }

    fn expected_services(&self, entry: &crate::settings::RegisteredProject) -> Vec<String> {
        let integrations = crate::config::resolve_project_config_in(self.data_dir, &entry.name)
            .map(|(_, integrations)| integrations)
            .unwrap_or_else(|e| {
                log::warn!(
                    "the integrations of '{}' could not be resolved, none counts as enabled: {e:#}",
                    entry.name
                );
                Default::default()
            });
        let mut services: Vec<String> = crate::consts::BUILT_IN_SERVICES
            .iter()
            .filter(|service| {
                crate::consts::TOGGLEABLE_MCP_SERVICES
                    .iter()
                    .find(|toggleable| toggleable.compose_name == **service)
                    .is_none_or(|toggleable| {
                        integrations.is_service_enabled(toggleable.config_key) == Some(true)
                    })
            })
            .map(|service| service.to_string())
            .collect();
        services.extend(self.plugin_services(&entry.name));
        services
    }

    fn plugin_services(&self, project: &str) -> Vec<String> {
        crate::compose::compose_output_path_in(self.data_dir, project)
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|yaml| service_names_of(&yaml))
            .unwrap_or_default()
            .into_iter()
            .filter(|service| !crate::consts::BUILT_IN_SERVICES.contains(&service.as_str()))
            .collect()
    }

    fn timings(&self, containers: &EngineContainers) -> HashMap<String, Timing> {
        let ids = containers.ids();
        if ids.is_empty() {
            return HashMap::new();
        }
        let read = self
            .runtime
            .inspect_containers(&ids)
            .and_then(|output| parse::parse_inspect(&output));
        read.unwrap_or_else(|e| {
            log::debug!("container start and finish times unavailable: {e}");
            HashMap::new()
        })
    }

    fn instances_of(&self, project: &str) -> Option<BTreeSet<String>> {
        let container = crate::runtime::project_claude_container_name(project);
        let argv = crate::session::list_instances_command();
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let scan = self
            .runtime
            .container_exec_piped(&container, &argv)
            .and_then(|mut command| {
                crate::binary::run_with_timeout_capture(&mut command, SESSION_SCAN_TIMEOUT)
            });
        match scan {
            Ok(output) if output.status.success() => Some(crate::session::parse_instance_ids(
                &String::from_utf8_lossy(&output.stdout),
            )),
            Ok(output) => {
                log::debug!(
                    "session scan of '{container}' exited with {}",
                    output.status
                );
                None
            }
            Err(e) => {
                log::debug!("session scan of '{container}' failed: {e}");
                None
            }
        }
    }
}

fn service_names_of(compose_yaml: &str) -> Vec<String> {
    serde_yaml_ng::from_str::<serde_yaml_ng::Value>(compose_yaml)
        .ok()
        .and_then(|doc| {
            doc.get("services")
                .and_then(|services| services.as_mapping())
                .map(|services| {
                    services
                        .keys()
                        .filter_map(|name| name.as_str().map(str::to_string))
                        .collect()
                })
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::test_support::{config_with, write_compose};
    use super::*;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;

    fn service<'a>(project: &'a StackProject, name: &str) -> &'a ServiceReport {
        project.services.iter().find(|s| s.name == name).unwrap()
    }

    #[test]
    fn the_times_of_every_container_come_from_one_inspect_call() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .with_stack_container("acme", "proxy", "Up")
            .with_stack_container("gone", "claude", "Up")
            .build();

        Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        assert_eq!(handles.inspect_calls.lock().unwrap().len(), 1);
        assert_eq!(handles.inspect_calls.lock().unwrap()[0].len(), 3);
    }

    #[test]
    fn an_engine_without_containers_is_not_inspected() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, handles) = MockRuntimeBuilder::new().build();

        Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        assert!(handles.inspect_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_expected_set_follows_the_enabled_integrations() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (_, integrations) =
            crate::config::resolve_project_config_in(data.path(), "acme").unwrap();
        let (rt, _handles) = MockRuntimeBuilder::new().build();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        for descriptor in crate::consts::TOGGLEABLE_MCP_SERVICES {
            let listed = projects[0]
                .services
                .iter()
                .any(|s| s.name == descriptor.compose_name);
            assert_eq!(
                listed,
                integrations.is_service_enabled(descriptor.config_key) == Some(true),
                "{}",
                descriptor.compose_name
            );
        }
    }

    #[test]
    fn a_plugin_service_of_the_rendered_compose_is_expected_too() {
        let data = tempfile::tempdir().unwrap();
        write_compose(data.path(), "acme", &["claude", "mcp-weather"]);
        let config = config_with(data.path(), &["acme"]);
        let (rt, _handles) = MockRuntimeBuilder::new().build();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        assert_eq!(
            service(&projects[0], "mcp-weather").state,
            ServiceState::NotCreated
        );
    }

    #[test]
    fn a_failed_listing_is_an_error_and_never_an_empty_report() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_engine_ps_error("engine unreachable")
            .build();

        let err = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap_err();

        assert!(err.to_string().contains("engine unreachable"), "{err}");
    }

    #[test]
    fn unreadable_inspect_output_keeps_the_states_and_drops_only_the_times() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .with_inspect_error("no such container")
            .build();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        let claude = service(&projects[0], "claude");
        assert_eq!(claude.state, ServiceState::Running);
        assert_eq!(claude.started_at, None);
    }

    #[test]
    fn sessions_are_the_instance_ids_found_in_the_running_claude_container() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .with_exec_piped_script("1f0e-aa\n77c2-bb\n")
            .build();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        let instances = projects[0].instances.clone().unwrap();
        assert_eq!(
            instances.into_iter().collect::<Vec<_>>(),
            vec!["1f0e-aa".to_string(), "77c2-bb".to_string()]
        );
        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].container,
            crate::runtime::project_claude_container_name("acme")
        );
    }

    #[test]
    fn a_session_scan_that_hangs_gives_no_count_and_keeps_the_rest_of_the_report() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .with_stack_container("acme", "proxy", "Up")
            .with_exec_piped_hang(60)
            .build();
        let started = std::time::Instant::now();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        assert_eq!(projects[0].instances, None);
        assert_eq!(service(&projects[0], "claude").state, ServiceState::Running);
        assert_eq!(service(&projects[0], "proxy").state, ServiceState::Running);
    }

    #[test]
    fn a_stack_without_a_running_claude_container_has_no_session_count() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Exited (0) 1 minute ago")
            .with_stack_container("acme", "proxy", "Up")
            .build();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        assert_eq!(projects[0].instances, None);
        assert!(handles.exec_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_scan_leaves_the_session_count_unknown() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .push_exec_piped_failure("container is not responding")
            .build();

        let projects = Stacks::in_data_dir(&rt, &config, data.path())
            .read()
            .unwrap();

        assert_eq!(projects[0].instances, None);
        assert_eq!(service(&projects[0], "claude").state, ServiceState::Running);
    }

    #[test]
    fn reading_does_not_wait_for_the_project_lock() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(data.path(), &["acme"]);
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .build();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (read_tx, read_rx) = std::sync::mpsc::channel();

        let (rt, config, data_dir) = (&rt, &config, data.path());
        std::thread::scope(|scope| {
            scope.spawn(move || {
                rt.transaction("acme", |_| {
                    held_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(())
                })
                .unwrap();
            });
            held_rx.recv().unwrap();
            scope.spawn(move || {
                let projects = Stacks::in_data_dir(rt, config, data_dir).read();
                read_tx.send(projects.is_ok()).unwrap();
            });
            let read_finished = read_rx.recv_timeout(std::time::Duration::from_secs(10));
            release_tx.send(()).unwrap();
            assert_eq!(read_finished, Ok(true));
        });
    }

    #[test]
    fn running_projects_fails_when_the_engine_cannot_be_read() {
        let (rt, _handles) = MockRuntimeBuilder::new()
            .with_engine_ps_error("engine unreachable")
            .build();

        assert!(running_projects(&rt).is_err());
    }
}
