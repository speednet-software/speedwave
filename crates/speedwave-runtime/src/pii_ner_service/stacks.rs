use std::path::Path;

use super::demand::{Demand, StackNer};
use crate::config::SpeedwaveUserConfig;
use crate::runtime::LockedRuntime;

/// What the running stacks ask of the detector.
pub fn demand_for_running_stacks(runtime: &LockedRuntime) -> Demand {
    match crate::config::load_user_config() {
        Ok(config) => {
            let running = running_ner_projects(runtime, &config);
            demand_in(crate::consts::data_dir(), &running, |_| true)
        }
        Err(e) => {
            log::warn!("PII NER demand not evaluated, user config unreadable: {e}");
            Demand::None
        }
    }
}

/// What the running stacks and the project about to start ask of the detector: the stack that
/// starts has no address yet.
pub fn demand_for_start(runtime: &LockedRuntime, project: &str) -> Demand {
    match crate::config::load_user_config() {
        Ok(config) => {
            let running = running_ner_projects(runtime, &config);
            demand_for_start_in(crate::consts::data_dir(), project, &running)
        }
        Err(e) => {
            log::warn!("PII NER demand not evaluated, user config unreadable: {e}");
            Demand::None
        }
    }
}

/// Whether the project has a PII NER policy and an LLM provider, so that its stack runs a proxy
/// that asks the detector.
pub fn project_wants_ner(config: &SpeedwaveUserConfig, project: &str) -> bool {
    config.find_project(project).is_some_and(|entry| {
        let (resolved, _) =
            crate::config::resolve_project_config(Path::new(&entry.dir), config, project);
        resolved.pii_ner_enabled && !resolved.llm.is_unconfigured()
    })
}

fn running_ner_projects(runtime: &LockedRuntime, config: &SpeedwaveUserConfig) -> Vec<String> {
    let mut running = Vec::new();
    if runtime.is_available() {
        running = config
            .projects
            .iter()
            .filter(|entry| project_wants_ner(config, &entry.name))
            .filter(|entry| stack_is_running(runtime, &entry.name))
            .map(|entry| entry.name.clone())
            .collect();
    }
    running
}

fn stack_is_running(runtime: &LockedRuntime, project: &str) -> bool {
    crate::runtime::project_has_compose_file(project)
        && runtime
            .compose_ps(project)
            .is_ok_and(|containers| !containers.is_empty())
}

fn stack_of(data_dir: &Path, project: &str) -> StackNer {
    StackNer {
        address_rendered: crate::compose::rendered_ner_address_in(data_dir, project),
    }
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
