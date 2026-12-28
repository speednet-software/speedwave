use std::path::Path;

use super::demand::{Demand, StackNer};
use crate::config::SpeedwaveUserConfig;
use crate::runtime::LockedRuntime;

pub(super) fn demand_for_running_stacks(runtime: &LockedRuntime) -> Demand {
    demand_of_running(runtime, |running| {
        demand_in(crate::consts::data_dir(), running, |_| true)
    })
}

/// What the running stacks and a project that re-renders its own stack ask of the detector.
pub fn demand_for_start(runtime: &LockedRuntime, project: &str) -> Demand {
    demand_of_running(runtime, |running| {
        demand_for_start_in(crate::consts::data_dir(), project, running)
    })
}

/// What the running stacks and a project that keeps its own running stack as it is ask of the detector.
pub fn demand_for_attach(runtime: &LockedRuntime, project: &str) -> Demand {
    demand_of_running(runtime, |running| {
        demand_for_attach_in(crate::consts::data_dir(), project, running)
    })
}

fn demand_of_running(runtime: &LockedRuntime, demand: impl FnOnce(&[String]) -> Demand) -> Demand {
    match crate::config::load_user_config() {
        Ok(config) => demand(&running_ner_projects(runtime, &config)),
        Err(e) => {
            log::warn!("PII NER demand not evaluated, user config unreadable: {e}");
            Demand::None
        }
    }
}

/// Whether the project has a PII NER policy and an LLM provider.
pub fn project_wants_ner(config: &SpeedwaveUserConfig, project: &str) -> bool {
    config.find_project(project).is_some_and(|entry| {
        let (resolved, _) =
            crate::config::resolve_project_config(Path::new(&entry.dir), config, project);
        resolved.pii_ner_enabled && !resolved.llm.is_unconfigured()
    })
}

fn running_ner_projects(runtime: &LockedRuntime, config: &SpeedwaveUserConfig) -> Vec<String> {
    let wanting: Vec<String> = config
        .projects
        .iter()
        .filter(|entry| project_wants_ner(config, &entry.name))
        .map(|entry| entry.name.clone())
        .collect();
    if wanting.is_empty() || !runtime.is_available() {
        return Vec::new();
    }
    running_among(runtime, wanting)
}

fn running_among(runtime: &LockedRuntime, projects: Vec<String>) -> Vec<String> {
    let running = crate::stacks::running_projects(runtime).unwrap_or_else(|e| {
        log::warn!("PII NER demand counts no running stack, the containers cannot be read: {e}");
        Default::default()
    });
    projects
        .into_iter()
        .filter(|project| running.contains(project))
        .collect()
}

fn demand_in(data_dir: &Path, running: &[String], wants_ner: impl Fn(&str) -> bool) -> Demand {
    let stacks: Vec<StackNer> = running
        .iter()
        .filter(|project| wants_ner(project))
        .map(|project| stack_of(data_dir, project))
        .collect();
    Demand::from_stacks(&stacks)
}

fn demand_for_start_in(data_dir: &Path, project: &str, running: &[String]) -> Demand {
    let mut stacks: Vec<StackNer> = running
        .iter()
        .filter(|other| other.as_str() != project)
        .map(|other| stack_of(data_dir, other))
        .collect();
    stacks.push(StackNer {
        address_rendered: false,
    });
    Demand::from_stacks(&stacks)
}

fn demand_for_attach_in(data_dir: &Path, project: &str, running: &[String]) -> Demand {
    let mut stacks: Vec<StackNer> = running
        .iter()
        .filter(|other| other.as_str() != project)
        .map(|other| stack_of(data_dir, other))
        .collect();
    stacks.push(stack_of(data_dir, project));
    Demand::from_stacks(&stacks)
}

fn stack_of(data_dir: &Path, project: &str) -> StackNer {
    StackNer {
        address_rendered: crate::compose::rendered_ner_address_in(data_dir, project),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    fn render_compose_of(data_dir: &Path, project: &str, ner_url: Option<&str>) {
        let dir = data_dir.join("compose").join(project);
        std::fs::create_dir_all(&dir).unwrap();
        let env = ner_url
            .map(|url| format!("    environment:\n      - SPW_NER_URL={url}\n"))
            .unwrap_or_default();
        std::fs::write(
            dir.join("compose.yml"),
            format!("services:\n  proxy:\n    image: proxy\n{env}"),
        )
        .unwrap();
    }

    fn running_among_names(
        builder: crate::runtime::mock_runtime::MockRuntimeBuilder,
        projects: &[&str],
    ) -> Vec<String> {
        let (runtime, _handles) = builder.build();
        running_among(&runtime, names(projects))
    }

    #[test]
    fn a_stack_counts_as_running_while_its_claude_container_runs() {
        let builder = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_stack_container("up", "claude", "Up")
            .with_stack_container("stopped", "claude", "Exited (0) 1 minute ago")
            .with_stack_container("stopped", "proxy", "Up");

        assert_eq!(
            running_among_names(builder, &["up", "stopped", "never"]),
            names(&["up"])
        );
    }

    #[test]
    fn an_unreadable_engine_counts_no_stack_as_running() {
        let builder = crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_engine_ps_error("engine unreachable");

        assert!(running_among_names(builder, &["up"]).is_empty());
    }

    fn names(projects: &[&str]) -> Vec<String> {
        projects.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn running_projects_without_a_ner_policy_ask_for_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(tmp.path(), "plain", None);
        assert_eq!(
            demand_in(tmp.path(), &names(&["plain"]), |_| false),
            Demand::None
        );
        assert_eq!(demand_in(tmp.path(), &[], |_| true), Demand::None);
    }

    #[test]
    fn a_running_ner_project_without_a_rendered_address_asks_for_a_free_port() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(tmp.path(), "fresh", None);
        assert_eq!(
            demand_in(tmp.path(), &names(&["fresh"]), |_| true),
            Demand::Free
        );
    }

    #[test]
    fn a_running_ner_project_with_a_rendered_address_pins_the_port() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(tmp.path(), "fresh", None);
        render_compose_of(
            tmp.path(),
            "wired",
            Some("http://host.docker.internal:50123"),
        );
        render_compose_of(
            tmp.path(),
            "other-policy",
            Some("http://host.docker.internal:50999"),
        );
        let demand = demand_in(
            tmp.path(),
            &names(&["fresh", "wired", "other-policy"]),
            |p| p != "other-policy",
        );
        assert_eq!(demand, Demand::Pinned);
        let without_wired = demand_in(tmp.path(), &names(&["fresh", "other-policy"]), |p| {
            p != "other-policy"
        });
        assert_eq!(without_wired, Demand::Free);
    }

    #[test]
    fn the_project_that_starts_asks_for_a_free_port_even_with_an_address_from_its_last_run() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(
            tmp.path(),
            "starting",
            Some("http://host.docker.internal:50123"),
        );
        assert_eq!(
            demand_for_start_in(tmp.path(), "starting", &names(&["starting"])),
            Demand::Free
        );
        assert_eq!(
            demand_for_start_in(tmp.path(), "starting", &[]),
            Demand::Free
        );
    }

    #[test]
    fn a_project_that_attaches_to_its_own_running_stack_keeps_the_rendered_port() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(
            tmp.path(),
            "attached",
            Some("http://host.docker.internal:50123"),
        );
        assert_eq!(
            demand_for_attach_in(tmp.path(), "attached", &names(&["attached"])),
            Demand::Pinned
        );
        assert_eq!(
            demand_for_start_in(tmp.path(), "attached", &names(&["attached"])),
            Demand::Free
        );
    }

    #[test]
    fn a_project_that_attaches_without_a_rendered_address_asks_for_a_free_port() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(tmp.path(), "attached", None);
        assert_eq!(
            demand_for_attach_in(tmp.path(), "attached", &names(&["attached"])),
            Demand::Free
        );
    }

    #[test]
    fn another_running_stack_with_an_address_pins_the_port_of_a_starting_project() {
        let tmp = tempfile::tempdir().unwrap();
        render_compose_of(
            tmp.path(),
            "wired",
            Some("http://host.docker.internal:50123"),
        );
        assert_eq!(
            demand_for_start_in(tmp.path(), "starting", &names(&["wired"])),
            Demand::Pinned
        );
    }
}
