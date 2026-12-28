use std::collections::BTreeMap;
use std::path::Path;

use super::applied::{self, AppliedState};
use super::error::SettingsError;
use super::plan::{self, Env, ProjectInputs, RuntimeProbe, StackProbe};
use crate::compose::{
    self, Fingerprints, HostBridgesInfo, SecurityCheck, SecurityExpectedPaths, SecurityViolation,
};
use crate::os_prereqs::PrereqViolation;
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

/// Whether the stack is stopped before the new compose file is validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Leave the running containers alone.
    Never,
    /// Stop them first; a failure to stop is an error.
    Required,
    /// Stop them first; a failure to stop is only logged.
    BestEffort,
}

enum Source<'a> {
    Render,
    Provided(&'a str),
}

/// How to apply a project's settings.
pub struct ApplyInput<'a> {
    intent: Intent,
    expected: Option<plan::PlanId>,
    bridges: Option<&'a HostBridgesInfo>,
    source: Source<'a>,
    stop: Stop,
}

impl<'a> ApplyInput<'a> {
    /// Renders the compose file from the settings and brings services up as the intent says.
    pub fn new(intent: Intent) -> Self {
        Self {
            intent,
            expected: None,
            bridges: None,
            source: Source::Render,
            stop: Stop::Never,
        }
    }

    /// Recreates every service from a compose file the caller already vouches for.
    pub fn restoring(compose: &'a str) -> Self {
        Self {
            source: Source::Provided(compose),
            ..Self::new(Intent::Recreate)
        }
    }

    /// Refuses the apply when the plan no longer has this id.
    pub fn expecting(mut self, id: plan::PlanId) -> Self {
        self.expected = Some(id);
        self
    }

    /// Uses these live host bridges instead of the ones found on disk.
    pub fn with_bridges(mut self, bridges: &'a HostBridgesInfo) -> Self {
        self.bridges = Some(bridges);
        self
    }

    /// Stops the stack before the new compose file is validated.
    pub fn stopping(mut self, stop: Stop) -> Self {
        self.stop = stop;
        self
    }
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
    /// The operating system does not meet a prerequisite, nothing was started.
    #[error("{}", prereq_message(.0))]
    Prereq(Vec<PrereqViolation>),
    /// The rendered compose broke an invariant, nothing was started.
    #[error("{}", security_message(.0))]
    Security(Vec<SecurityViolation>),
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
    /// A step failed after the stack was stopped, so nothing runs.
    #[error("{0:#}")]
    TornDown(anyhow::Error),
}

fn prereq_message(violations: &[PrereqViolation]) -> String {
    let messages: Vec<String> = violations.iter().map(|v| v.to_string()).collect();
    format!(
        "{} {}",
        crate::consts::SYSTEM_CHECK_FAILED_PREFIX,
        messages.join("\n\n")
    )
}

fn security_message(violations: &[SecurityViolation]) -> String {
    let lines: Vec<String> = violations
        .iter()
        .map(|v| format!("[{}] {} -- {}", v.container, v.rule, v.message))
        .collect();
    format!(
        "{}\n{}",
        crate::consts::SYSTEM_CHECK_FAILED_PREFIX,
        lines.join("\n")
    )
}

/// Applies the changed settings of a project to its running stack.
pub fn apply(
    rt: &LockedRuntime,
    project: &str,
    expected: Option<plan::PlanId>,
) -> Result<Applied, ApplyError> {
    let mut input = ApplyInput::new(Intent::Converge);
    input.expected = expected;
    apply_with(rt, project, &input)
}

/// Applies a project's settings the way the input says.
pub fn apply_with(
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
) -> Result<Applied, ApplyError> {
    let data_dir = crate::consts::data_dir();
    if let Source::Provided(compose) = input.source {
        return within_lock(rt, project, |rt| {
            run_provided(data_dir, rt, project, input, compose)
        });
    }
    let bundle = crate::bundle::load_current_bundle_manifest().map_err(ApplyError::Prepare)?;
    let build_root = crate::build::resolve_build_root().map_err(ApplyError::Prepare)?;
    let disk_bridges;
    let bridges = match input.bridges {
        Some(bridges) => bridges,
        None => {
            disk_bridges = compose::host_bridges_from_disk();
            &disk_bridges
        }
    };
    let env = Env {
        data_dir,
        bridges,
        bundle: &bundle,
    };
    run_in(&env, &build_root, rt, project, input, &RuntimeProbe(rt))
}

fn within_lock<T>(
    rt: &LockedRuntime,
    project: &str,
    run: impl FnOnce(&LockedRuntime) -> Result<T, ApplyError>,
) -> Result<T, ApplyError> {
    rt.transaction(project, |rt| run(rt).map_err(anyhow::Error::new))
        .map_err(|error| match error.downcast::<ApplyError>() {
            Ok(error) => error,
            Err(error) => ApplyError::Prepare(error),
        })
}

fn run_in(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
    probe: &dyn StackProbe,
) -> Result<Applied, ApplyError> {
    within_lock(rt, project, |rt| {
        run_locked(env, build_root, rt, project, input, probe)
    })
}

fn run_locked(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
    probe: &dyn StackProbe,
) -> Result<Applied, ApplyError> {
    let computed = plan::compute(env, project)?;
    if input
        .expected
        .as_ref()
        .is_some_and(|expected| *expected != computed.id)
    {
        return Err(ApplyError::PlanChanged);
    }
    if input.intent == Intent::Converge && !probe.runs(project) {
        return Ok(Applied {
            applied: Vec::new(),
            note: Some(plan::NEXT_START.to_string()),
        });
    }
    let prereqs = crate::os_prereqs::check_os_prereqs();
    if !prereqs.is_empty() {
        return Err(ApplyError::Prereq(prereqs));
    }
    let inputs = plan::load_project(env.data_dir, project)?;
    let rendered = render_checked(env, build_root, rt, project, &inputs, input.bridges)?;
    let path =
        compose::compose_output_path_in(env.data_dir, project).map_err(ApplyError::Prepare)?;
    let previous = std::fs::read_to_string(&path).ok();
    compose::save_compose_in(env.data_dir, project, &rendered.yaml).map_err(ApplyError::Prepare)?;

    let state = applied::read(env.data_dir, project)?.unwrap_or_default();
    let targets = targets(&input.intent, &rendered.fingerprints, &state)?;
    let stopped = stop_stack(rt, project, input.stop)?;
    if let Err(error) = crate::runtime::compose_validate_with_retry(rt, project) {
        if !stopped {
            restore(&path, previous);
        }
        return Err(after_stop(ApplyError::Prepare(error), stopped));
    }
    let outcome = bring_up(rt, project, &input.intent, &targets);
    let known = Known::Rendered(&rendered.fingerprints);
    record(env.data_dir, project, known, state, outcome, stopped)
}

fn run_provided(
    data_dir: &Path,
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
    compose_yaml: &str,
) -> Result<Applied, ApplyError> {
    let services = compose_services(compose_yaml)?;
    compose::save_compose_in(data_dir, project, compose_yaml).map_err(ApplyError::Prepare)?;
    let state = applied::read(data_dir, project)
        .ok()
        .flatten()
        .unwrap_or_default();
    let targets = match &input.intent {
        Intent::Service(name) if services.contains(name) => vec![name.clone()],
        Intent::Service(name) => {
            return Err(ApplyError::Prepare(anyhow::anyhow!(
                "usługa '{name}' nie należy do projektu"
            )))
        }
        _ => services.clone(),
    };
    let stopped = stop_stack(rt, project, input.stop)?;
    if let Err(error) = crate::runtime::compose_validate_with_retry(rt, project) {
        log::warn!("compose validate before the restore of '{project}' failed, going on: {error}");
    }
    let outcome = bring_up(rt, project, &input.intent, &targets);
    record(
        data_dir,
        project,
        Known::Provided(&services),
        state,
        outcome,
        stopped,
    )
}

fn compose_services(compose_yaml: &str) -> Result<Vec<String>, ApplyError> {
    let doc: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(compose_yaml).map_err(|e| ApplyError::Prepare(e.into()))?;
    let mut names: Vec<String> = doc
        .get("services")
        .and_then(|services| services.as_mapping())
        .map(|services| {
            services
                .keys()
                .filter_map(|key| key.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    Ok(names)
}

fn stop_stack(rt: &LockedRuntime, project: &str, stop: Stop) -> Result<bool, ApplyError> {
    if stop == Stop::Never {
        return Ok(false);
    }
    match rt.compose_down(project) {
        Ok(()) => Ok(true),
        Err(error) if stop == Stop::BestEffort => {
            log::warn!("compose down of '{project}' failed, going on: {error}");
            Ok(false)
        }
        Err(error) => Err(ApplyError::TornDown(error)),
    }
}

fn after_stop(error: ApplyError, stopped: bool) -> ApplyError {
    match error {
        ApplyError::Prepare(_) | ApplyError::Up { .. } if stopped => {
            ApplyError::TornDown(anyhow::Error::new(error))
        }
        other => other,
    }
}

fn render_checked(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    inputs: &ProjectInputs,
    bridges: Option<&HostBridgesInfo>,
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
            bridges: bridges.unwrap_or(env.bridges),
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
        return Err(ApplyError::Security(violations));
    }
    Ok(rendered)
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

enum Known<'a> {
    Rendered(&'a Fingerprints),
    Provided(&'a [String]),
}

impl Known<'_> {
    fn contains(&self, service: &str) -> bool {
        match self {
            Known::Rendered(current) => current.contains_key(service),
            Known::Provided(names) => names.iter().any(|name| name == service),
        }
    }

    fn inputs(&self, service: &str) -> Option<&BTreeMap<String, String>> {
        match self {
            Known::Rendered(current) => current.get(service),
            Known::Provided(_) => None,
        }
    }
}

fn record(
    data_dir: &Path,
    project: &str,
    known: Known<'_>,
    previous: AppliedState,
    outcome: UpOutcome,
    stopped: bool,
) -> Result<Applied, ApplyError> {
    let mut services: Fingerprints = previous
        .services
        .into_iter()
        .filter(|(name, _)| known.contains(name))
        .collect();
    let mut failures: BTreeMap<String, String> = previous
        .failures
        .into_iter()
        .filter(|(name, _)| known.contains(name))
        .collect();
    for name in &outcome.done {
        match known.inputs(name) {
            Some(inputs) => {
                services.insert(name.clone(), inputs.clone());
            }
            None => {
                services.remove(name);
            }
        }
        failures.remove(name);
    }
    if let Some(error) = &outcome.error {
        let reason = crate::build::user_facing_engine_error(error);
        for name in &outcome.failed {
            failures.insert(name.clone(), reason.clone());
        }
    }
    let written = applied::write(data_dir, project, &AppliedState { services, failures });
    if let (Err(error), Known::Provided(_)) = (&written, &known) {
        log::warn!("applied.json of '{project}' was not updated after the restore: {error}");
    } else {
        written?;
    }
    match outcome.error {
        None => Ok(Applied {
            applied: outcome.done,
            note: None,
        }),
        Some(source) => Err(after_stop(
            ApplyError::Up {
                applied: outcome.done,
                failed: outcome.failed,
                source,
            },
            stopped,
        )),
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
            let mut input = ApplyInput::new(intent.clone());
            input.expected = expected.cloned();
            self.run_input(rt, &input, running)
        }

        fn run_input(
            &self,
            rt: &LockedRuntime,
            input: &ApplyInput<'_>,
            running: bool,
        ) -> Result<Applied, ApplyError> {
            run_in(
                &self.env(),
                self.build_root.path(),
                rt,
                &self.project,
                input,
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

    #[test]
    fn a_stopping_apply_stops_then_validates_then_recreates() {
        let fixture = Fixture::new("apply-stop", &[]);
        let (rt, handles) = fixture.runtime();
        let input = ApplyInput::new(Intent::Recreate).stopping(Stop::Required);

        fixture.run_input(&rt, &input, false).unwrap();

        assert_eq!(
            started(&handles),
            vec!["down", "validate", "sweep", "recreate"]
        );
    }

    #[test]
    fn a_required_stop_that_fails_is_torn_down_and_nothing_is_recreated() {
        let fixture = Fixture::new("apply-stop-fail", &[]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_fail_on_down(&["apply-stop-fail"])
            .build();
        let input = ApplyInput::new(Intent::Recreate).stopping(Stop::Required);

        let error = fixture.run_input(&rt, &input, false).unwrap_err();

        assert!(matches!(error, ApplyError::TornDown(_)), "{error}");
        assert!(handles.recreate_calls.lock().unwrap().is_empty());
        assert!(handles.validate_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_best_effort_stop_that_fails_goes_on() {
        let fixture = Fixture::new("apply-stop-soft", &[]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_fail_on_down(&["apply-stop-soft"])
            .build();
        let input = ApplyInput::new(Intent::Recreate).stopping(Stop::BestEffort);

        fixture.run_input(&rt, &input, false).unwrap();

        assert_eq!(
            *handles.recreate_calls.lock().unwrap(),
            vec!["apply-stop-soft"]
        );
    }

    #[test]
    fn a_failure_after_the_stop_is_torn_down() {
        let fixture = Fixture::new("apply-after-stop", &[]);
        let input = ApplyInput::new(Intent::Recreate).stopping(Stop::Required);
        let (rt, _) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .push_validate_result(Err("permission denied".to_string()))
            .build();

        let validate = fixture.run_input(&rt, &input, false).unwrap_err();

        assert!(matches!(validate, ApplyError::TornDown(_)), "{validate}");

        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_fail_on_recreate(&["apply-after-stop"])
            .build();

        let recreate = fixture.run_input(&rt, &input, false).unwrap_err();

        assert!(matches!(recreate, ApplyError::TornDown(_)), "{recreate}");
        assert_eq!(handles.down_projects(), vec!["apply-after-stop"]);
    }

    const RESTORED: &str =
        "version: '3'\nservices:\n  app:\n    image: nginx\n  web:\n    image: nginx\n";

    #[test]
    fn restoring_saves_the_given_compose_recreates_and_forgets_what_was_applied() {
        let fixture = settled_stack("apply-restore-yaml", &[]);
        let before = fixture.state().unwrap();
        assert!(!before.services.is_empty());
        let (rt, handles) = fixture.runtime();

        let result = within_lock(&rt, &fixture.project, |rt| {
            run_provided(
                fixture.data.path(),
                rt,
                &fixture.project,
                &ApplyInput::restoring(RESTORED),
                RESTORED,
            )
        })
        .unwrap();

        assert_eq!(result.applied, vec!["app", "web"]);
        assert_eq!(
            std::fs::read_to_string(fixture.compose_file()).unwrap(),
            RESTORED
        );
        assert_eq!(
            *handles.recreate_calls.lock().unwrap(),
            vec!["apply-restore-yaml"]
        );
        assert!(fixture.state().unwrap().services.is_empty());
    }

    #[test]
    fn restoring_goes_on_when_the_engine_cannot_validate() {
        let dir = tempfile::tempdir().unwrap();
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(dir.path())
            .push_validate_result(Err("connection refused".to_string()))
            .build();

        within_lock(&rt, "restore-soft", |rt| {
            run_provided(
                dir.path(),
                rt,
                "restore-soft",
                &ApplyInput::restoring(RESTORED),
                RESTORED,
            )
        })
        .unwrap();

        assert_eq!(
            *handles.recreate_calls.lock().unwrap(),
            vec!["restore-soft"]
        );
    }

    #[test]
    fn an_unmet_os_prerequisite_refuses_before_any_engine_call() {
        let fixture = Fixture::new("apply-prereq", &[]);
        let (rt, handles) = fixture.runtime();
        let _pinned = crate::os_prereqs::test_support::PinnedPrereqs::pin(vec![
            crate::os_prereqs::PrereqViolation {
                rule: crate::os_prereqs::PrereqRule::NotAvailable,
                message: "no wsl".to_string(),
                remediation: "install it",
            },
        ]);

        let error = fixture.run(&rt, &Intent::Start, None, false).unwrap_err();

        assert!(matches!(error, ApplyError::Prereq(_)), "{error}");
        assert!(error.to_string().contains("no wsl"));
        assert!(started(&handles).is_empty());
        assert!(!fixture.compose_file().exists());
    }
}
