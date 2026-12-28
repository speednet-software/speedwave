use std::collections::BTreeMap;
use std::path::Path;

use super::applied::{self, AppliedState};
use super::error::SettingsError;
use super::plan::{self, Env, ProjectInputs, RuntimeProbe, StackProbe};
use crate::compose::{self, Fingerprints, SecurityCheck, SecurityExpectedPaths};
use crate::runtime::LockedRuntime;

/// What an apply brings up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// The services whose settings changed, only while the stack runs.
    Converge,
    /// Every service, also from a stopped stack.
    Start,
    /// Every service, recreated.
    Recreate,
    /// One service, recreated.
    Service(String),
}

/// Result of an apply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// Services now running on the new settings.
    pub applied: Vec<String>,
    /// Set when nothing was started and the settings wait for a start.
    pub note: Option<String>,
}

/// Why an apply failed.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The settings changed since the plan the caller saw.
    #[error("ustawienia zmieniły się od czasu planu")]
    PlanChanged,
    /// The settings could not be read.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// The rendered compose broke an invariant, nothing was started.
    #[error("compose nie przeszedł kontroli bezpieczeństwa:\n{}", .0.join("\n"))]
    Security(Vec<String>),
    /// A step before the start failed, nothing was started.
    #[error("{0:#}")]
    Prepare(anyhow::Error),
    /// The start failed after some services may have started.
    #[error("start usług {failed:?} nie powiódł się: {source:#}")]
    Up {
        /// Services now running on the new settings.
        applied: Vec<String>,
        /// Services left waiting for a restart.
        failed: Vec<String>,
        /// What the engine reported.
        source: anyhow::Error,
    },
}

/// Applies the changed settings of a project to its running stack.
pub fn apply(
    rt: &LockedRuntime,
    project: &str,
    expected: Option<plan::PlanId>,
) -> Result<Applied, ApplyError> {
    apply_with(rt, project, &Intent::Converge, expected)
}

/// Applies a project's settings the way the intent says.
pub fn apply_with(
    rt: &LockedRuntime,
    project: &str,
    intent: &Intent,
    expected: Option<plan::PlanId>,
) -> Result<Applied, ApplyError> {
    let bundle = crate::bundle::load_current_bundle_manifest().map_err(ApplyError::Prepare)?;
    let build_root = crate::build::resolve_build_root().map_err(ApplyError::Prepare)?;
    let bridges = compose::host_bridges_from_disk();
    let env = Env {
        data_dir: crate::consts::data_dir(),
        bridges: &bridges,
        bundle: &bundle,
    };
    run_in(
        &env,
        &build_root,
        rt,
        project,
        intent,
        expected.as_ref(),
        &RuntimeProbe(rt),
    )
}

fn run_in(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    intent: &Intent,
    expected: Option<&plan::PlanId>,
    probe: &dyn StackProbe,
) -> Result<Applied, ApplyError> {
    rt.transaction(project, |rt| {
        run_locked(env, build_root, rt, project, intent, expected, probe)
            .map_err(anyhow::Error::new)
    })
    .map_err(|error| match error.downcast::<ApplyError>() {
        Ok(error) => error,
        Err(error) => ApplyError::Prepare(error),
    })
}

fn run_locked(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    intent: &Intent,
    expected: Option<&plan::PlanId>,
    probe: &dyn StackProbe,
) -> Result<Applied, ApplyError> {
    let computed = plan::compute(env, project)?;
    if expected.is_some_and(|expected| *expected != computed.id) {
        return Err(ApplyError::PlanChanged);
    }
    if *intent == Intent::Converge && !probe.runs(project) {
        return Ok(Applied {
            applied: Vec::new(),
            note: Some(plan::NEXT_START.to_string()),
        });
    }
    let inputs = plan::load_project(env.data_dir, project)?;
    let rendered = render_checked(env, build_root, rt, project, &inputs)?;
    save_validated(rt, env.data_dir, project, &rendered.yaml)?;

    let state = applied::read(env.data_dir, project)?.unwrap_or_default();
    let targets = targets(intent, &rendered.fingerprints, &state)?;
    let outcome = bring_up(rt, project, intent, &targets);
    record(
        env.data_dir,
        project,
        &rendered.fingerprints,
        state,
        outcome,
    )
}

fn render_checked(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    inputs: &ProjectInputs,
) -> Result<compose::Rendered, ApplyError> {
    crate::build::build_missing_images_locked_in(
        rt,
        &crate::build::enabled_images(&inputs.integrations),
        env.bundle,
        build_root,
    )
    .map_err(|error| {
        ApplyError::Prepare(anyhow::anyhow!(
            "budowanie obrazów nie powiodło się: {}",
            crate::build::user_facing_engine_error(&error)
        ))
    })?;
    let rendered = compose::render_in(
        env.data_dir,
        project,
        &inputs.dir,
        &inputs.resolved,
        &inputs.integrations,
        Some(rt),
        compose::RenderInputs {
            bridges: env.bridges,
            bundle_manifest: env.bundle,
        },
    )
    .map_err(ApplyError::Prepare)?;
    crate::fs_security::ensure_data_dir_permissions_in(env.data_dir)
        .map_err(ApplyError::Prepare)?;
    let manifests =
        crate::plugin::list_verified_from_dir(&crate::plugin::plugins_base_dir_in(env.data_dir))
            .map_err(ApplyError::Prepare)?
            .iter()
            .map(|verified| verified.manifest().clone())
            .collect::<Vec<_>>();
    let expected_paths = SecurityExpectedPaths::compute(&inputs.dir)
        .map_err(ApplyError::Prepare)?
        .with_telemetry_locked(inputs.resolved.telemetry.any_locked);
    let violations = SecurityCheck::run_with_data_dir(
        &rendered.yaml,
        project,
        &manifests,
        &expected_paths,
        env.data_dir,
    );
    if !violations.is_empty() {
        return Err(ApplyError::Security(
            violations
                .iter()
                .map(|v| format!("[{}] {} -- {}", v.container, v.rule, v.message))
                .collect(),
        ));
    }
    Ok(rendered)
}

fn save_validated(
    rt: &LockedRuntime,
    data_dir: &Path,
    project: &str,
    yaml: &str,
) -> Result<(), ApplyError> {
    let path = compose::compose_output_path_in(data_dir, project).map_err(ApplyError::Prepare)?;
    let previous = std::fs::read_to_string(&path).ok();
    compose::save_compose_in(data_dir, project, yaml).map_err(ApplyError::Prepare)?;
    let validated = crate::runtime::compose_validate_with_retry(rt, project);
    if let Err(error) = validated {
        restore(&path, previous);
        return Err(ApplyError::Prepare(error));
    }
    Ok(())
}

fn restore(path: &Path, previous: Option<String>) {
    let restored = match previous {
        Some(text) => speedwave_fs::write_restricted_file_atomic(path, &text),
        None => std::fs::remove_file(path).map_err(anyhow::Error::from),
    };
    if let Err(error) = restored {
        log::warn!("could not restore the previous compose file: {error:#}");
    }
}

fn targets(
    intent: &Intent,
    current: &Fingerprints,
    state: &AppliedState,
) -> Result<Vec<String>, ApplyError> {
    let all = || current.keys().cloned().collect::<Vec<_>>();
    match intent {
        Intent::Start | Intent::Recreate => Ok(all()),
        Intent::Service(name) if current.contains_key(name) => Ok(vec![name.clone()]),
        Intent::Service(name) => Err(ApplyError::Prepare(anyhow::anyhow!(
            "usługa '{name}' nie należy do projektu"
        ))),
        Intent::Converge => Ok(plan::assemble(current.clone(), Some(state))
            .services
            .into_iter()
            .filter(|service| service.restart_needed.is_some())
            .map(|service| service.service)
            .collect()),
    }
}

struct UpOutcome {
    done: Vec<String>,
    failed: Vec<String>,
    error: Option<anyhow::Error>,
}

impl UpOutcome {
    fn all(targets: &[String], result: anyhow::Result<()>) -> Self {
        match result {
            Ok(()) => Self {
                done: targets.to_vec(),
                failed: Vec::new(),
                error: None,
            },
            Err(error) => Self {
                done: Vec::new(),
                failed: targets.to_vec(),
                error: Some(error),
            },
        }
    }
}

fn bring_up(rt: &LockedRuntime, project: &str, intent: &Intent, targets: &[String]) -> UpOutcome {
    match intent {
        Intent::Start => UpOutcome::all(targets, rt.compose_up(project)),
        Intent::Recreate => UpOutcome::all(targets, rt.compose_up_recreate(project)),
        Intent::Service(name) => UpOutcome::all(targets, rt.compose_up_service(project, name)),
        Intent::Converge => converge(rt, project, targets),
    }
}

fn converge(rt: &LockedRuntime, project: &str, targets: &[String]) -> UpOutcome {
    if targets.is_empty() {
        return UpOutcome::all(targets, Ok(()));
    }
    if targets
        .iter()
        .any(|name| name == crate::consts::CLAUDE_COMPOSE_SERVICE)
    {
        return UpOutcome::all(targets, rt.compose_up(project));
    }
    let (builtin, others): (Vec<&String>, Vec<&String>) = targets
        .iter()
        .partition(|name| crate::consts::BUILT_IN_SERVICES.contains(&name.as_str()));
    let mut done = Vec::new();
    for (index, name) in builtin.iter().enumerate() {
        match rt.compose_up_service(project, name) {
            Ok(()) => done.push((*name).clone()),
            Err(error)
                if error
                    .downcast_ref::<crate::runtime::NetworkMigrationPending>()
                    .is_some() =>
            {
                let rest: Vec<String> = builtin[index..]
                    .iter()
                    .chain(others.iter())
                    .map(|name| (*name).clone())
                    .collect();
                return merge(done, UpOutcome::all(&rest, rt.compose_up(project)));
            }
            Err(error) => {
                let failed = builtin[index..]
                    .iter()
                    .chain(others.iter())
                    .map(|name| (*name).clone())
                    .collect();
                return UpOutcome {
                    done,
                    failed,
                    error: Some(error),
                };
            }
        }
    }
    if others.is_empty() {
        return UpOutcome {
            done,
            failed: Vec::new(),
            error: None,
        };
    }
    let rest: Vec<String> = others.iter().map(|name| (*name).clone()).collect();
    merge(done, UpOutcome::all(&rest, rt.compose_up(project)))
}

fn merge(mut done: Vec<String>, outcome: UpOutcome) -> UpOutcome {
    done.extend(outcome.done);
    UpOutcome {
        done,
        failed: outcome.failed,
        error: outcome.error,
    }
}

fn record(
    data_dir: &Path,
    project: &str,
    current: &Fingerprints,
    previous: AppliedState,
    outcome: UpOutcome,
) -> Result<Applied, ApplyError> {
    let mut services: Fingerprints = previous
        .services
        .into_iter()
        .filter(|(name, _)| current.contains_key(name))
        .collect();
    let mut failures: BTreeMap<String, String> = previous
        .failures
        .into_iter()
        .filter(|(name, _)| current.contains_key(name))
        .collect();
    for name in &outcome.done {
        if let Some(inputs) = current.get(name) {
            services.insert(name.clone(), inputs.clone());
        }
        failures.remove(name);
    }
    if let Some(error) = &outcome.error {
        let reason = crate::build::user_facing_engine_error(error);
        for name in &outcome.failed {
            failures.insert(name.clone(), reason.clone());
        }
    }
    applied::write(data_dir, project, &AppliedState { services, failures })?;
    match outcome.error {
        None => Ok(Applied {
            applied: outcome.done,
            note: None,
        }),
        Some(source) => Err(ApplyError::Up {
            applied: outcome.done,
            failed: outcome.failed,
            source,
        }),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use crate::bundle::BundleManifest;
    use crate::compose::HostBridgesInfo;
    use crate::config::{IntegrationConfig, IntegrationsConfig};
    use crate::runtime::mock_runtime::{MockHandles, MockRuntimeBuilder};

    struct Probe(bool);

    impl StackProbe for Probe {
        fn runs(&self, _project: &str) -> bool {
            self.0
        }
    }

    struct Fixture {
        data: tempfile::TempDir,
        _project_dir: tempfile::TempDir,
        build_root: tempfile::TempDir,
        project: String,
        bundle: BundleManifest,
        bridges: HostBridgesInfo,
    }

    impl Fixture {
        fn new(project: &str, integrations: &[&str]) -> Self {
            let data = tempfile::tempdir().unwrap();
            let project_dir = tempfile::tempdir().unwrap();
            super::super::register_project_in(
                data.path(),
                project,
                project_dir.path().to_str().unwrap(),
            )
            .unwrap();
            super::super::update_in(data.path(), project, |settings| {
                let mut llm = crate::config::LlmConfig::default();
                crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
                settings.claude = Some(crate::config::ClaudeOverrides {
                    llm: Some(llm),
                    ..Default::default()
                });
            })
            .unwrap();
            let fixture = Self {
                data,
                _project_dir: project_dir,
                build_root: tempfile::tempdir().unwrap(),
                project: project.to_string(),
                bundle: BundleManifest::for_tests("bundle-a"),
                bridges: HostBridgesInfo::default(),
            };
            fixture.enable(integrations);
            fixture
        }

        fn enable(&self, names: &[&str]) {
            let toggle = || {
                Some(IntegrationConfig {
                    enabled: Some(true),
                    ..Default::default()
                })
            };
            super::super::update_in(self.data.path(), &self.project, |settings| {
                let mut integrations = IntegrationsConfig::default();
                for name in names {
                    match *name {
                        "redmine" => integrations.redmine = toggle(),
                        "slack" => integrations.slack = toggle(),
                        "office" => integrations.office = toggle(),
                        other => panic!("unknown integration {other}"),
                    }
                }
                settings.integrations = Some(integrations);
            })
            .unwrap();
        }

        fn env(&self) -> Env<'_> {
            Env {
                data_dir: self.data.path(),
                bridges: &self.bridges,
                bundle: &self.bundle,
            }
        }

        fn runtime(&self) -> (LockedRuntime, MockHandles) {
            MockRuntimeBuilder::new()
                .with_data_dir(self.data.path())
                .with_image_exists_default(true)
                .build()
        }

        fn run(
            &self,
            rt: &LockedRuntime,
            intent: &Intent,
            expected: Option<&plan::PlanId>,
            running: bool,
        ) -> Result<Applied, ApplyError> {
            run_in(
                &self.env(),
                self.build_root.path(),
                rt,
                &self.project,
                intent,
                expected,
                &Probe(running),
            )
        }

        fn state(&self) -> Option<AppliedState> {
            applied::read(self.data.path(), &self.project).unwrap()
        }

        fn compose_file(&self) -> std::path::PathBuf {
            compose::compose_output_path_in(self.data.path(), &self.project).unwrap()
        }

        fn write_credential(&self, service: &str, field: &str, value: &str) {
            let dir = compose::resolve_tokens_dir_in(self.data.path(), &self.project).join(service);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(field), value).unwrap();
        }

        fn computed(&self) -> Computed {
            plan::compute(&self.env(), &self.project).unwrap()
        }
    }

    use super::plan::Computed;

    fn started(handles: &MockHandles) -> Vec<&'static str> {
        handles.start_events()
    }

    #[test]
    fn the_first_apply_runs_every_step_that_can_fail_before_one_full_up_and_records_last() {
        let fixture = Fixture::new("apply-first", &["redmine"]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(false)
            .build();

        let result = fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        let events = started(&handles);
        let position = |name: &str| events.iter().position(|event| *event == name).unwrap();
        let last_build = events.iter().rposition(|event| *event == "build").unwrap();
        assert!(last_build < position("validate"));
        assert!(position("validate") < position("up"));
        assert_eq!(handles.up_projects(), vec!["apply-first"]);
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
        let state = fixture.state().unwrap();
        assert_eq!(
            state.services.keys().cloned().collect::<Vec<_>>(),
            result.applied
        );
        assert!(state.failures.is_empty());
        assert!(fixture.compose_file().is_file());
    }

    #[test]
    fn a_step_that_fails_before_the_up_starts_nothing_and_records_nothing() {
        let fixture = Fixture::new("apply-early", &[]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(false)
            .with_all_builds_failing("no space left")
            .build();

        let build = fixture.run(&rt, &Intent::Converge, None, true).unwrap_err();

        assert!(matches!(build, ApplyError::Prepare(_)), "{build}");
        assert!(handles.validate_calls.lock().unwrap().is_empty());

        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .push_validate_result(Err("permission denied".to_string()))
            .build();

        let validate = fixture.run(&rt, &Intent::Converge, None, true).unwrap_err();

        assert!(matches!(validate, ApplyError::Prepare(_)), "{validate}");
        assert!(started(&handles).iter().all(|event| *event == "validate"));
        assert!(fixture.state().is_none());
        assert!(!fixture.compose_file().exists());
    }

    #[test]
    fn a_failed_validation_restores_the_previous_compose_file() {
        let fixture = Fixture::new("apply-restore", &[]);
        let (rt, _) = fixture.runtime();
        fixture.run(&rt, &Intent::Converge, None, true).unwrap();
        let before = std::fs::read_to_string(fixture.compose_file()).unwrap();
        fixture.enable(&["redmine"]);
        let (rt, _) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .push_validate_result(Err("permission denied".to_string()))
            .build();

        fixture.run(&rt, &Intent::Converge, None, true).unwrap_err();

        assert_eq!(
            std::fs::read_to_string(fixture.compose_file()).unwrap(),
            before
        );
    }

    #[test]
    fn a_stale_plan_id_is_refused_before_any_engine_call() {
        let fixture = Fixture::new("apply-stale", &[]);
        let stale = fixture.computed().id;
        fixture.enable(&["redmine"]);
        let (rt, handles) = fixture.runtime();

        let error = fixture
            .run(&rt, &Intent::Converge, Some(&stale), true)
            .unwrap_err();

        assert!(matches!(error, ApplyError::PlanChanged), "{error}");
        assert!(started(&handles).is_empty());
        assert!(handles.exec_calls.lock().unwrap().is_empty());
        assert!(handles.ps_calls.lock().unwrap().is_empty());
        assert_eq!(handles.build_call_count(), 0);
        assert!(fixture.state().is_none());
        assert!(!fixture.compose_file().exists());
    }

    #[test]
    fn the_current_plan_id_is_accepted() {
        let fixture = Fixture::new("apply-fresh", &[]);
        let current = fixture.computed().id;
        let (rt, handles) = fixture.runtime();

        fixture
            .run(&rt, &Intent::Converge, Some(&current), true)
            .unwrap();

        assert_eq!(handles.up_projects(), vec!["apply-fresh"]);
    }

    #[test]
    fn a_stopped_stack_starts_nothing_and_says_it_waits_for_the_next_start() {
        let fixture = Fixture::new("apply-stopped", &["redmine"]);
        let (rt, handles) = fixture.runtime();

        let result = fixture.run(&rt, &Intent::Converge, None, false).unwrap();

        assert_eq!(
            result,
            Applied {
                applied: Vec::new(),
                note: Some("zadziała przy następnym starcie".to_string())
            }
        );
        assert!(started(&handles).is_empty());
        assert!(fixture.state().is_none());
        assert!(!fixture.compose_file().exists());
    }

    fn settled_stack(project: &str, integrations: &[&str]) -> Fixture {
        let fixture = Fixture::new(project, integrations);
        let (rt, _) = fixture.runtime();
        fixture.run(&rt, &Intent::Converge, None, true).unwrap();
        fixture
    }

    #[test]
    fn nothing_changed_means_no_engine_start() {
        let fixture = settled_stack("apply-same", &["redmine"]);
        let (rt, handles) = fixture.runtime();

        let result = fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        assert!(result.applied.is_empty());
        assert!(handles.up_projects().is_empty());
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_change_without_claude_recreates_each_changed_service_alone_and_never_runs_a_full_up() {
        let fixture = settled_stack("apply-alone", &["redmine", "slack"]);
        fixture.write_credential("redmine", "host_url", "https://one.example");
        fixture.write_credential("slack", "team_id", "T1");
        let (rt, handles) = fixture.runtime();

        let result = fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        assert_eq!(result.applied, vec!["mcp-redmine", "mcp-slack"]);
        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![
                ("apply-alone".to_string(), "mcp-redmine".to_string()),
                ("apply-alone".to_string(), "mcp-slack".to_string())
            ]
        );
        assert!(handles.up_projects().is_empty());
        assert!(!handles.was_recreated());
    }

    #[test]
    fn a_change_that_reaches_claude_runs_one_full_up_and_no_single_service_up() {
        let fixture = settled_stack("apply-claude", &["redmine"]);
        fixture.enable(&["redmine", "slack"]);
        let (rt, handles) = fixture.runtime();

        let result = fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        assert!(result.applied.contains(&"claude".to_string()));
        assert_eq!(handles.up_projects(), vec!["apply-claude"]);
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_up_keeps_what_started_marks_the_rest_and_rolls_nothing_back() {
        let fixture = settled_stack("apply-partial", &["redmine", "slack"]);
        fixture.write_credential("redmine", "host_url", "https://one.example");
        fixture.write_credential("slack", "team_id", "T1");
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_fail_on_up_service(&["mcp-slack"])
            .build();

        let error = fixture.run(&rt, &Intent::Converge, None, true).unwrap_err();

        let ApplyError::Up {
            applied, failed, ..
        } = &error
        else {
            panic!("expected an up failure, got {error}");
        };
        assert_eq!(applied, &["mcp-redmine"]);
        assert_eq!(failed, &["mcp-slack"]);
        assert!(handles.down_projects().is_empty());
        assert!(!handles.was_recreated());
        let state = fixture.state().unwrap();
        let plan = fixture.computed();
        let pending = |service: &str| {
            plan.services
                .iter()
                .find(|entry| entry.service == service)
                .unwrap()
                .restart_needed
                .clone()
        };
        assert_eq!(pending("mcp-redmine"), None);
        assert!(pending("mcp-slack")
            .unwrap()
            .reason
            .starts_with("ostatni start nie powiódł się"));
        assert!(state.failures.contains_key("mcp-slack"));

        let (rt, handles) = fixture.runtime();
        let finished = fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        assert_eq!(finished.applied, vec!["mcp-slack"]);
        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("apply-partial".to_string(), "mcp-slack".to_string())]
        );
        assert!(fixture.state().unwrap().failures.is_empty());
        assert!(fixture
            .computed()
            .services
            .iter()
            .all(|entry| entry.restart_needed.is_none()));
    }

    #[test]
    fn a_failed_full_up_marks_every_target_and_records_none_as_applied() {
        let fixture = Fixture::new("apply-fullfail", &[]);
        let (rt, _) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_fail_on_up(&["apply-fullfail"])
            .build();

        let error = fixture.run(&rt, &Intent::Converge, None, true).unwrap_err();

        assert!(matches!(error, ApplyError::Up { .. }), "{error}");
        let state = fixture.state().unwrap();
        assert!(state.services.is_empty());
        assert_eq!(state.failures.len(), 3);
    }

    #[test]
    fn a_pending_network_migration_falls_back_to_one_full_start() {
        let fixture = Fixture::new("apply-migrate", &["redmine", "office"]);
        let elsewhere = tempfile::tempdir().unwrap();
        let (setup, _) = MockRuntimeBuilder::new()
            .with_data_dir(elsewhere.path())
            .with_image_exists_default(true)
            .build();
        fixture.run(&setup, &Intent::Converge, None, true).unwrap();
        let legacy = compose::legacy_compose_network_name(
            "apply-migrate",
            &compose::egress_less_network_names("apply-migrate")[0],
        );
        fixture.write_credential("redmine", "host_url", "https://one.example");
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_existing_network(&legacy)
            .build();

        let result = fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        assert_eq!(result.applied, vec!["mcp-redmine"]);
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
        assert_eq!(
            *handles.recreate_calls.lock().unwrap(),
            vec!["apply-migrate"]
        );
    }

    #[test]
    fn a_plugin_worker_is_brought_up_by_one_plain_up_after_the_built_in_services() {
        let fixture = Fixture::new("apply-plugin", &[]);
        let (rt, handles) = fixture.runtime();
        let targets = vec!["mcp-glpi".to_string(), "mcp-redmine".to_string()];

        let outcome = converge(&rt, "apply-plugin", &targets);

        assert_eq!(outcome.done, vec!["mcp-redmine", "mcp-glpi"]);
        assert!(outcome.error.is_none());
        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("apply-plugin".to_string(), "mcp-redmine".to_string())]
        );
        assert_eq!(handles.up_projects(), vec!["apply-plugin"]);
        assert_eq!(
            started(&handles),
            vec!["sweep", "up_service", "sweep", "up"]
        );
    }

    #[test]
    fn start_brings_up_a_stopped_stack_and_records_every_service() {
        let fixture = Fixture::new("apply-start", &["redmine"]);
        let (rt, handles) = fixture.runtime();

        let result = fixture.run(&rt, &Intent::Start, None, false).unwrap();

        assert_eq!(handles.up_projects(), vec!["apply-start"]);
        assert_eq!(
            result.applied,
            fixture
                .state()
                .unwrap()
                .services
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        );
        assert!(result.note.is_none());
    }

    #[test]
    fn recreate_forces_every_container() {
        let fixture = Fixture::new("apply-recreate", &[]);
        let (rt, handles) = fixture.runtime();

        fixture.run(&rt, &Intent::Recreate, None, false).unwrap();

        assert_eq!(
            *handles.recreate_calls.lock().unwrap(),
            vec!["apply-recreate"]
        );
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn a_single_service_intent_recreates_that_service_and_records_only_it() {
        let fixture = Fixture::new("apply-one", &[]);
        let (rt, handles) = fixture.runtime();

        let result = fixture
            .run(&rt, &Intent::Service("proxy".to_string()), None, false)
            .unwrap();

        assert_eq!(result.applied, vec!["proxy"]);
        assert_eq!(
            *handles.up_service_calls.lock().unwrap(),
            vec![("apply-one".to_string(), "proxy".to_string())]
        );
        assert_eq!(
            fixture.state().unwrap().services.keys().collect::<Vec<_>>(),
            vec!["proxy"]
        );
    }

    #[test]
    fn a_service_that_is_not_in_the_project_is_refused_before_any_start() {
        let fixture = Fixture::new("apply-unknown", &[]);
        let (rt, handles) = fixture.runtime();

        let error = fixture
            .run(&rt, &Intent::Service("mcp-slack".to_string()), None, false)
            .unwrap_err();

        assert!(matches!(error, ApplyError::Prepare(_)), "{error}");
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
        assert!(fixture.state().is_none());
    }

    #[test]
    fn the_project_lock_is_held_at_every_engine_call() {
        let fixture = Fixture::new("apply-lock", &[]);
        let (rt, handles) = fixture.runtime();

        fixture.run(&rt, &Intent::Converge, None, true).unwrap();

        assert!(handles.lock_held_at_every_call());
    }
}
