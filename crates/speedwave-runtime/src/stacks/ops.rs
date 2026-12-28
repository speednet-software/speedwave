use super::{parse, Stacks};
use crate::runtime::LockedRuntime;
use std::collections::HashMap;

/// A stack operation failure.
#[derive(Debug)]
pub struct StackError(Failure);

#[derive(Debug)]
enum Failure {
    UnknownProject(String),
    UnknownService(String),
    Other(anyhow::Error),
}

impl Stacks<'_> {
    /// Recreates one service.
    pub fn restart_service(
        &self,
        project: &str,
        service: &str,
        prepare: impl FnOnce() -> anyhow::Result<()>,
    ) -> Result<(), StackError> {
        self.require_configured(project)?;
        let render_then_check = || {
            prepare()?;
            Ok(self.require_service(project, service)?)
        };
        self.prepared_up(project, render_then_check, |rt| {
            rt.compose_up_any_service(project, service)
        })
    }

    /// Stops one service.
    pub fn stop_service(&self, project: &str, service: &str) -> Result<(), StackError> {
        self.require_service(project, service)?;
        let containers = self.runtime.engine_containers()?;
        let container = containers.of_service(project, service).ok_or_else(|| {
            StackError::from(anyhow::anyhow!("service {service} has no container"))
        })?;
        self.runtime
            .transaction(project, |rt| rt.stop_container(project, &container.name))?;
        Ok(())
    }

    /// Starts a project stack.
    pub fn start_stack(
        &self,
        project: &str,
        prepare: impl FnOnce() -> anyhow::Result<()>,
    ) -> Result<(), StackError> {
        self.require_configured(project)?;
        self.prepared_up(project, prepare, |rt| rt.compose_up(project))
    }

    /// Recreates a project stack.
    pub fn restart_stack(
        &self,
        project: &str,
        prepare: impl FnOnce() -> anyhow::Result<()>,
    ) -> Result<(), StackError> {
        self.require_configured(project)?;
        self.prepared_up(project, prepare, |rt| rt.compose_up_recreate(project))
    }

    /// Stops a project stack.
    pub fn stop_stack(&self, project: &str) -> Result<(), StackError> {
        self.require_known(project)?;
        let containers = self.runtime.engine_containers()?;
        let compose_file = crate::compose::compose_output_path_in(self.data_dir, project)?;
        self.runtime.transaction(project, |rt| {
            if compose_file.exists() {
                rt.compose_stop(project)
            } else {
                containers
                    .of_project(project)
                    .filter(|c| c.state == super::ServiceState::Running)
                    .try_for_each(|c| rt.stop_container(project, &c.name))
            }
        })?;
        Ok(())
    }

    fn prepared_up(
        &self,
        project: &str,
        prepare: impl FnOnce() -> anyhow::Result<()>,
        up: impl FnOnce(&LockedRuntime) -> anyhow::Result<()>,
    ) -> Result<(), StackError> {
        self.runtime.transaction(project, |rt| {
            prepare()?;
            crate::runtime::compose_validate_with_retry(rt, project)?;
            up(rt)
        })?;
        Ok(())
    }

    /// Fails unless the config lists the project.
    pub fn require_configured(&self, project: &str) -> Result<(), StackError> {
        self.config
            .find_project(project)
            .map(|_| ())
            .ok_or_else(|| StackError::unknown_project(project))
    }

    /// Fails unless the project is configured and `service` is one of its expected services.
    pub fn require_expected_service(&self, project: &str, service: &str) -> Result<(), StackError> {
        let stack = self
            .configured()
            .into_iter()
            .find(|stack| stack.name == project)
            .ok_or_else(|| StackError::unknown_project(project))?;
        if stack.expected_services.iter().any(|s| s == service) {
            Ok(())
        } else {
            Err(StackError::unknown_service(service))
        }
    }

    fn require_known(&self, project: &str) -> Result<(), StackError> {
        let known = self.config.find_project(project).is_some()
            || self
                .runtime
                .engine_containers()?
                .of_project(project)
                .next()
                .is_some();
        if known {
            Ok(())
        } else {
            Err(StackError::unknown_project(project))
        }
    }

    fn require_service(&self, project: &str, service: &str) -> Result<(), StackError> {
        let containers = self.runtime.engine_containers()?;
        let projects = parse::reconcile(&containers, &self.configured(), &HashMap::new());
        let found = projects
            .iter()
            .find(|p| p.name == project)
            .ok_or_else(|| StackError::unknown_project(project))?;
        if found.services.iter().any(|s| s.name == service) {
            Ok(())
        } else {
            Err(StackError::unknown_service(service))
        }
    }
}

impl std::fmt::Display for StackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Failure::UnknownProject(name) => write!(f, "unknown project: {name}"),
            Failure::UnknownService(name) => write!(f, "unknown service: {name}"),
            Failure::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for StackError {}

impl From<anyhow::Error> for StackError {
    fn from(e: anyhow::Error) -> Self {
        e.downcast::<Self>()
            .unwrap_or_else(|e| Self(Failure::Other(e)))
    }
}

impl StackError {
    fn unknown_project(name: &str) -> Self {
        Self(Failure::UnknownProject(name.to_string()))
    }

    fn unknown_service(name: &str) -> Self {
        Self(Failure::UnknownService(name.to_string()))
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::super::test_support::{config_with, write_compose};
    use super::*;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;
    use std::cell::RefCell;

    fn running_acme() -> MockRuntimeBuilder {
        MockRuntimeBuilder::new()
            .with_stack_container("acme", "claude", "Up")
            .with_stack_container("acme", "proxy", "Up")
    }

    #[test]
    fn restarting_a_service_prepares_the_compose_before_it_recreates_that_one_service() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());
        let seen = RefCell::new(Vec::new());

        stacks
            .restart_service("acme", "proxy", || {
                seen.borrow_mut().push((
                    handles.start_events(),
                    handles.validate_calls.lock().unwrap().len(),
                ));
                Ok(())
            })
            .unwrap();

        assert_eq!(*seen.borrow(), vec![(vec![], 0)]);
        assert_eq!(handles.validate_calls.lock().unwrap().len(), 1);
        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("acme".to_string(), "proxy".to_string())]
        );
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn a_failed_prepare_recreates_nothing() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let err = stacks
            .restart_service("acme", "proxy", || {
                anyhow::bail!("[no-new-privileges] security check failed")
            })
            .unwrap_err();

        assert!(err.to_string().contains("security check failed"), "{err}");
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_service_that_was_never_created_is_created_by_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks.restart_service("acme", "claude", || Ok(())).unwrap();

        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("acme".to_string(), "claude".to_string())]
        );
    }

    #[test]
    fn a_plugin_service_of_the_rendered_compose_can_be_restarted() {
        let data = tempfile::tempdir().unwrap();
        write_compose(data.path(), "acme", &["claude", "mcp-weather"]);
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme()
            .with_stack_container("acme", "mcp-weather", "Up")
            .build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks
            .restart_service("acme", "mcp-weather", || Ok(()))
            .unwrap();

        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("acme".to_string(), "mcp-weather".to_string())]
        );
    }

    #[test]
    fn an_unknown_project_or_service_is_refused_with_its_name() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let project = stacks
            .restart_service("nope", "proxy", || Ok(()))
            .unwrap_err();
        let service = stacks
            .restart_service("acme", "ghost", || Ok(()))
            .unwrap_err();
        let stop = stacks.stop_service("acme", "ghost").unwrap_err();

        assert_eq!(project.to_string(), "unknown project: nope");
        assert_eq!(service.to_string(), "unknown service: ghost");
        assert_eq!(stop.to_string(), "unknown service: ghost");
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_expected_services_of_a_configured_project_are_told_from_the_config_alone() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, _) = MockRuntimeBuilder::new().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let ghost = stacks
            .require_expected_service("acme", "ghost")
            .unwrap_err();
        let project = stacks
            .require_expected_service("nope", "proxy")
            .unwrap_err();

        assert!(stacks.require_expected_service("acme", "proxy").is_ok());
        assert_eq!(ghost.to_string(), "unknown service: ghost");
        assert_eq!(project.to_string(), "unknown project: nope");
    }

    #[test]
    fn a_plugin_service_is_known_once_prepare_has_rendered_the_compose() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks
            .restart_service("acme", "mcp-weather", || {
                write_compose(data.path(), "acme", &["claude", "mcp-weather"]);
                Ok(())
            })
            .unwrap();

        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("acme".to_string(), "mcp-weather".to_string())]
        );
    }

    #[test]
    fn a_service_missing_from_the_rendered_compose_is_refused_before_any_engine_action() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let err = stacks
            .restart_service("acme", "mcp-weather", || Ok(()))
            .unwrap_err();

        assert_eq!(err.to_string(), "unknown service: mcp-weather");
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
        assert!(handles.validate_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn stopping_a_service_stops_its_container_and_removes_nothing() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks.stop_service("acme", "proxy").unwrap();

        assert_eq!(handles.stopped_containers(), vec!["speedwave_acme_proxy"]);
        assert!(handles.down_projects().is_empty());
        assert!(handles.stopped_projects().is_empty());
    }

    #[test]
    fn stopping_a_service_without_a_container_is_an_error() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let err = stacks.stop_service("acme", "mcp-hub").unwrap_err();

        assert!(err.to_string().contains("has no container"), "{err}");
        assert!(handles.stopped_containers().is_empty());
    }

    #[test]
    fn stopping_a_stack_runs_compose_stop_and_never_down() {
        let data = tempfile::tempdir().unwrap();
        write_compose(data.path(), "acme", &["claude", "proxy"]);
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks.stop_stack("acme").unwrap();

        assert_eq!(handles.stopped_projects(), vec!["acme"]);
        assert!(handles.down_projects().is_empty());
        assert!(handles.stopped_containers().is_empty());
    }

    #[test]
    fn a_stack_outside_the_config_without_a_compose_file_is_stopped_container_by_container() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_stack_container("gone", "claude", "Up")
            .with_stack_container("gone", "proxy", "Exited (1) 1 minute ago")
            .build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks.stop_stack("gone").unwrap();

        assert_eq!(handles.stopped_containers(), vec!["speedwave_gone_claude"]);
        assert!(handles.stopped_projects().is_empty());
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn stopping_a_project_that_is_neither_configured_nor_has_containers_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, _handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let err = stacks.stop_stack("nobody").unwrap_err();

        assert_eq!(err.to_string(), "unknown project: nobody");
    }

    #[test]
    fn starting_a_stack_prepares_then_runs_the_normal_start() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = MockRuntimeBuilder::new().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());
        let prepared = RefCell::new(0);

        stacks
            .start_stack("acme", || {
                *prepared.borrow_mut() += 1;
                assert!(handles.up_projects().is_empty());
                Ok(())
            })
            .unwrap();

        assert_eq!(*prepared.borrow(), 1);
        assert_eq!(handles.up_projects(), vec!["acme"]);
        assert!(!handles.was_recreated());
    }

    #[test]
    fn restarting_a_stack_prepares_then_recreates_every_service() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks
            .restart_stack("acme", || {
                assert!(!handles.was_recreated());
                Ok(())
            })
            .unwrap();

        assert!(handles.was_recreated());
        assert!(handles.up_projects().is_empty());
        assert!(handles.down_projects().is_empty());
    }

    #[test]
    fn starting_or_restarting_a_project_outside_the_config_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_stack_container("gone", "claude", "Up")
            .build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let start = stacks.start_stack("gone", || Ok(())).unwrap_err();
        let restart = stacks.restart_stack("gone", || Ok(())).unwrap_err();

        assert_eq!(start.to_string(), "unknown project: gone");
        assert_eq!(restart.to_string(), "unknown project: gone");
        assert!(handles.up_projects().is_empty());
        assert!(!handles.was_recreated());
    }

    #[test]
    fn a_project_in_read_only_mode_can_still_be_operated() {
        let data = tempfile::tempdir().unwrap();
        write_compose(data.path(), "acme", &["claude", "proxy"]);
        let config = config_with(&["acme"], true);
        let (rt, handles) = running_acme().build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        stacks.restart_service("acme", "proxy", || Ok(())).unwrap();
        stacks.stop_service("acme", "claude").unwrap();
        stacks.stop_stack("acme").unwrap();
        stacks.start_stack("acme", || Ok(())).unwrap();
        stacks.restart_stack("acme", || Ok(())).unwrap();

        assert_eq!(handles.up_service_calls.lock().unwrap().len(), 1);
        assert_eq!(handles.stopped_containers(), vec!["speedwave_acme_claude"]);
        assert_eq!(handles.stopped_projects(), vec!["acme"]);
        assert_eq!(handles.up_projects(), vec!["acme"]);
        assert!(handles.was_recreated());
    }

    #[test]
    fn a_failing_stop_is_reported_with_the_engine_message() {
        let data = tempfile::tempdir().unwrap();
        let config = config_with(&["acme"], false);
        let (rt, _handles) = running_acme()
            .with_stop_error("nerdctl stop failed")
            .build();
        let stacks = Stacks::in_data_dir(&rt, &config, data.path());

        let err = stacks.stop_service("acme", "proxy").unwrap_err();

        assert!(err.to_string().contains("nerdctl stop failed"), "{err}");
    }
}
