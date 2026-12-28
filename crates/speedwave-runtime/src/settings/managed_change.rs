use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::applied::{self, AppliedState, Verdict};
use super::apply::{self, ApplyError, ApplyInput, Intent};
use super::error::SettingsError;
use super::plan::{self, Env, RuntimeProbe, StackProbe};
use crate::compose::{Fingerprints, HostBridgesInfo};
use crate::runtime::LockedRuntime;

/// What applying a change from the organization did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManagedApplied {
    /// Services recreated on the new settings.
    pub services: Vec<String>,
    /// Polish names of the inputs the organization changed.
    pub fields: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Hit {
    service: String,
    fields: Vec<String>,
}

static ANNOUNCED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
const RETRY_PAUSE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug)]
struct Failure {
    fingerprints: Fingerprints,
    at: Instant,
}

static FAILED: Mutex<BTreeMap<String, Failure>> = Mutex::new(BTreeMap::new());

/// Applies the services whose settings the organization changed, while the stack runs.
pub fn apply_managed_change(
    rt: &LockedRuntime,
    project: &str,
    bridges: Option<&HostBridgesInfo>,
) -> Result<ManagedApplied, ApplyError> {
    apply::in_current_env(bridges, |env, build_root| {
        apply_in(
            env,
            build_root,
            rt,
            project,
            &RuntimeProbe(rt),
            Instant::now(),
        )
    })
}

fn apply_in(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    probe: &dyn StackProbe,
    now: Instant,
) -> Result<ManagedApplied, ApplyError> {
    let hits = detect(env, project)?;
    if hits.is_empty() {
        forget(project);
        Ok(ManagedApplied::default())
    } else if !probe.runs(project) || paused(env, project, now) {
        Ok(ManagedApplied::default())
    } else {
        apply_hits(env, build_root, rt, project, probe, now, &hits)
    }
}

fn apply_hits(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    probe: &dyn StackProbe,
    now: Instant,
    hits: &[Hit],
) -> Result<ManagedApplied, ApplyError> {
    announce(project, hits);
    let services: Vec<String> = hits.iter().map(|hit| hit.service.clone()).collect();
    let input = ApplyInput::new(Intent::Selected(services.clone()));
    let result = apply::run_in(env, build_root, rt, project, &input, probe);
    note_result(env, project, now, result.is_ok());
    result.map(|applied| {
        let done = outcome(hits, &applied.applied);
        if !done.services.is_empty() {
            log::info!(
                "organization change applied in '{project}': services {:?}, inputs {:?}",
                done.services,
                done.fields
            );
        }
        done
    })
}

fn paused(env: &Env<'_>, project: &str, now: Instant) -> bool {
    let failure = lock_failed().get(project).cloned();
    failure.is_some_and(|failure| {
        now.saturating_duration_since(failure.at) < RETRY_PAUSE
            && plan::current_fingerprints(env, project)
                .is_ok_and(|current| current == failure.fingerprints)
    })
}

fn note_result(env: &Env<'_>, project: &str, now: Instant, succeeded: bool) {
    let fingerprints = plan::current_fingerprints(env, project)
        .ok()
        .filter(|_| !succeeded);
    let mut failed = lock_failed();
    match fingerprints {
        Some(fingerprints) => failed.insert(
            project.to_string(),
            Failure {
                fingerprints,
                at: now,
            },
        ),
        None => failed.remove(project),
    };
}

fn detect(env: &Env<'_>, project: &str) -> Result<Vec<Hit>, SettingsError> {
    let current = plan::current_fingerprints(env, project)?;
    let state = applied::read(env.data_dir, project).unwrap_or_default();
    let pending: Vec<(String, Vec<String>)> = pending_inputs(&current, &state)
        .into_iter()
        .filter(|(service, _)| state.managed.contains_key(service))
        .collect();
    let influence = match pending.is_empty() {
        true => plan::Influence::new(),
        false => plan::organization_influence(env, project, &current)?,
    };
    Ok(pending
        .into_iter()
        .filter_map(|(service, names)| hit_of(&state, &influence, service, names))
        .collect())
}

fn pending_inputs(current: &Fingerprints, state: &AppliedState) -> Vec<(String, Vec<String>)> {
    current
        .iter()
        .filter_map(|(service, inputs)| {
            match applied::verdict(Some(&state.services), service, inputs) {
                Verdict::Changed(names) => Some((service.clone(), names)),
                Verdict::Same | Verdict::Missing => None,
            }
        })
        .collect()
}

fn hit_of(
    state: &AppliedState,
    influence: &plan::Influence,
    service: String,
    names: Vec<String>,
) -> Option<Hit> {
    let before = state.managed.get(&service)?;
    let now = influence.get(&service);
    let fields: Vec<String> = names
        .into_iter()
        .filter(|name| before.contains(name) || now.is_some_and(|now| now.contains(name)))
        .collect();
    (!fields.is_empty()).then_some(Hit { service, fields })
}

fn outcome(hits: &[Hit], applied: &[String]) -> ManagedApplied {
    let reached: Vec<&Hit> = hits
        .iter()
        .filter(|hit| applied.contains(&hit.service))
        .collect();
    let fields: BTreeSet<&String> = reached.iter().flat_map(|hit| &hit.fields).collect();
    ManagedApplied {
        services: reached.iter().map(|hit| hit.service.clone()).collect(),
        fields: fields.into_iter().cloned().collect(),
    }
}

fn announce(project: &str, hits: &[Hit]) {
    let signature = format!("{hits:?}");
    let previous = lock_announced().insert(project.to_string(), signature.clone());
    if previous.as_deref() != Some(signature.as_str()) {
        log::info!("organization change detected in '{project}': {hits:?}");
    }
}

fn forget(project: &str) {
    lock_announced().remove(project);
    lock_failed().remove(project);
}

fn lock_announced() -> std::sync::MutexGuard<'static, BTreeMap<String, String>> {
    ANNOUNCED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lock_failed() -> std::sync::MutexGuard<'static, BTreeMap<String, Failure>> {
    FAILED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::super::managed::Managed;
    use super::super::test_support::{Fixture, Probe};
    use super::super::types::Limits;
    use super::*;
    use serde_json::json;

    fn policy_of(policy: &str) -> Managed {
        Managed {
            machine: None,
            projects: Some(json!({"policy": {"policies": [policy]}})),
            limits: Limits::default(),
        }
    }

    fn read_only_policy() -> Managed {
        Managed {
            machine: None,
            projects: Some(json!({"read_only": true})),
            limits: Limits::default(),
        }
    }

    fn settled(project: &str, integrations: &[&str], organization: Managed) -> Fixture {
        let mut fixture = Fixture::new(project, integrations);
        fixture.organization = organization;
        let (rt, _) = fixture.runtime();
        fixture.run(&rt, &Intent::Converge, None, true).unwrap();
        fixture
    }

    fn apply_change(
        fixture: &Fixture,
        running: bool,
    ) -> (ManagedApplied, crate::runtime::mock_runtime::MockHandles) {
        let (rt, handles) = fixture.runtime();
        let done = apply_in(
            &fixture.env(),
            fixture.build_root.path(),
            &rt,
            &fixture.project,
            &Probe(running),
            Instant::now(),
        )
        .unwrap();
        (done, handles)
    }

    fn failing_runtime(
        fixture: &Fixture,
    ) -> (LockedRuntime, crate::runtime::mock_runtime::MockHandles) {
        crate::runtime::mock_runtime::MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_fail_on_up_service(&["mcp-hub"])
            .build()
    }

    fn apply_with_runtime(
        fixture: &Fixture,
        rt: &LockedRuntime,
        now: Instant,
    ) -> Result<ManagedApplied, ApplyError> {
        apply_in(
            &fixture.env(),
            fixture.build_root.path(),
            rt,
            &fixture.project,
            &Probe(true),
            now,
        )
    }

    fn recreated(handles: &crate::runtime::mock_runtime::MockHandles) -> Vec<String> {
        handles
            .up_service_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, service)| service.clone())
            .collect()
    }

    fn waiting(fixture: &Fixture) -> Vec<String> {
        fixture
            .computed()
            .services
            .into_iter()
            .filter(|plan| plan.restart_needed.is_some())
            .map(|plan| plan.service)
            .collect()
    }

    #[test]
    fn a_change_from_the_organization_recreates_its_services_and_a_user_change_elsewhere_waits() {
        let mut fixture = settled("mdm-apply", &["redmine"], Managed::default());
        fixture.organization = read_only_policy();
        fixture.write_credential("redmine", "host_url", "https://one.example");

        let (done, handles) = apply_change(&fixture, true);

        assert_eq!(done.services, vec!["mcp-hub", "proxy"]);
        assert_eq!(done.fields, vec!["tryb dostępu"]);
        assert_eq!(recreated(&handles), vec!["mcp-hub", "proxy"]);
        assert_eq!(waiting(&fixture), vec!["mcp-redmine"]);
    }

    #[test]
    fn a_pending_user_change_in_a_service_the_organization_changed_goes_with_it() {
        let mut fixture = settled("mdm-same", &["redmine"], Managed::default());
        fixture.organization = read_only_policy();
        fixture.enable(&["redmine", "slack"]);

        let (done, handles) = apply_change(&fixture, true);

        assert_eq!(done.services, vec!["mcp-hub", "proxy"]);
        assert_eq!(recreated(&handles), vec!["mcp-hub", "proxy"]);
        assert_eq!(waiting(&fixture), vec!["claude", "mcp-slack"]);
    }

    #[test]
    fn a_change_of_the_user_alone_is_not_applied_by_itself() {
        let fixture = settled("mdm-user", &["redmine"], read_only_policy());
        fixture.write_credential("redmine", "host_url", "https://one.example");

        let (done, handles) = apply_change(&fixture, true);

        assert_eq!(done, ManagedApplied::default());
        assert!(recreated(&handles).is_empty());
        assert!(handles.up_projects().is_empty());
        assert_eq!(waiting(&fixture), vec!["mcp-redmine"]);
    }

    #[test]
    fn dropping_a_setting_of_the_organization_is_a_change_from_the_organization() {
        let mut fixture = settled("mdm-drop", &[], read_only_policy());
        fixture.organization = Managed::default();

        let (done, _) = apply_change(&fixture, true);

        assert_eq!(done.services, vec!["mcp-hub", "proxy"]);
        assert_eq!(done.fields, vec!["tryb dostępu"]);
    }

    #[test]
    fn a_stopped_stack_waits_for_its_next_start() {
        let mut fixture = settled("mdm-stopped", &[], Managed::default());
        fixture.organization = read_only_policy();

        let (done, handles) = apply_change(&fixture, false);

        assert_eq!(done, ManagedApplied::default());
        assert!(recreated(&handles).is_empty());
        assert_eq!(waiting(&fixture), vec!["mcp-hub", "proxy"]);
    }

    #[test]
    fn an_applied_file_without_organization_inputs_reads_as_unknown_and_applies_nothing() {
        let mut fixture = settled("mdm-unknown", &[], Managed::default());
        let state = fixture.state().unwrap();
        applied::write(
            fixture.data.path(),
            &fixture.project,
            &AppliedState {
                managed: plan::Influence::new(),
                ..state
            },
        )
        .unwrap();
        fixture.organization = read_only_policy();

        let (done, handles) = apply_change(&fixture, true);

        assert_eq!(done, ManagedApplied::default());
        assert!(recreated(&handles).is_empty());
    }

    #[test]
    fn what_an_apply_records_names_the_inputs_the_organization_shaped() {
        let fixture = settled("mdm-record", &[], read_only_policy());

        let managed = fixture.state().unwrap().managed;

        assert_eq!(
            managed["mcp-hub"].iter().collect::<Vec<_>>(),
            vec!["tryb dostępu"]
        );
        assert!(managed["claude"].is_empty());
    }

    #[test]
    fn a_failed_apply_is_not_tried_again_while_the_fingerprints_stay_the_same() {
        let mut fixture = settled("mdm-retry-same", &[], Managed::default());
        fixture.organization = read_only_policy();
        let (rt, handles) = failing_runtime(&fixture);

        let start = Instant::now();

        let first = apply_with_runtime(&fixture, &rt, start);
        let second = apply_with_runtime(&fixture, &rt, start);

        assert!(first.is_err());
        assert_eq!(second.unwrap(), ManagedApplied::default());
        assert_eq!(recreated(&handles), vec!["mcp-hub"]);
    }

    #[test]
    fn a_failed_apply_is_tried_again_once_a_value_changes_under_the_same_input_names() {
        let mut fixture = settled("mdm-retry-value", &[], policy_of("gdpr-art32"));
        fixture.organization = policy_of("strict");
        let (rt, handles) = failing_runtime(&fixture);
        let first = apply_with_runtime(&fixture, &rt, Instant::now());
        let names = fixture.computed().changes;
        assert!(first.is_err());
        assert_eq!(recreated(&handles).len(), 1);

        fixture.organization = policy_of("eu-ai-act-art5");
        let again = apply_with_runtime(&fixture, &rt, Instant::now());

        assert_eq!(fixture.computed().changes, names);
        assert!(again.is_err());
        assert_eq!(recreated(&handles).len(), 2);
    }

    #[test]
    fn a_failed_apply_is_tried_again_once_another_service_changes() {
        let mut fixture = settled("mdm-retry-other", &["redmine"], Managed::default());
        fixture.organization = read_only_policy();
        let (rt, handles) = failing_runtime(&fixture);
        let start = Instant::now();
        let first = apply_with_runtime(&fixture, &rt, start);
        assert!(first.is_err());
        assert_eq!(recreated(&handles).len(), 1);

        fixture.write_credential("redmine", "host_url", "https://one.example");
        let again = apply_with_runtime(&fixture, &rt, start);

        assert!(again.is_err());
        assert_eq!(recreated(&handles).len(), 2);
    }

    #[test]
    fn a_failed_apply_is_tried_again_after_the_pause_and_not_before() {
        let mut fixture = settled("mdm-retry-time", &[], Managed::default());
        fixture.organization = read_only_policy();
        let (rt, handles) = failing_runtime(&fixture);
        let start = Instant::now();
        let first = apply_with_runtime(&fixture, &rt, start);
        assert!(first.is_err());

        let before = apply_with_runtime(&fixture, &rt, start + Duration::from_secs(599));
        assert_eq!(before.unwrap(), ManagedApplied::default());
        assert_eq!(recreated(&handles).len(), 1);

        let after = apply_with_runtime(&fixture, &rt, start + Duration::from_secs(600));
        assert!(after.is_err());
        assert_eq!(recreated(&handles).len(), 2);
    }
}
