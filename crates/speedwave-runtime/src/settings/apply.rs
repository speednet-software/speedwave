use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::applied::{self, AppliedState};
use super::error::SettingsError;
use super::plan::{self, Env, ProjectInputs, RuntimeProbe, StackProbe};
use crate::compose::{
    self, AppliedLlm, Fingerprints, HostBridgesInfo, SecurityCheck, SecurityExpectedPaths,
    SecurityViolation,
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
    /// The named services whose settings changed, only while the stack runs.
    Selected(Vec<String>),
    /// One service, recreated.
    Service(String),
}

/// Whether the stack is stopped before the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Not stopped.
    Never,
    /// Stopped, a failure is an error.
    Required,
    /// Stopped, a failure is logged.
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
    images_ready: Option<&'a dyn Fn(u32) -> anyhow::Result<()>>,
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
            images_ready: None,
        }
    }

    /// Recreates every service from a compose file the caller already vouches for.
    pub(crate) fn restoring(compose: &'a str) -> Self {
        Self {
            source: Source::Provided(compose),
            ..Self::new(Intent::Recreate)
        }
    }

    /// Refuses the apply when the plan is no longer this one; `None` applies whatever is pending.
    pub fn expecting(mut self, plan: Option<plan::PlanId>) -> Self {
        self.expected = plan;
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

    /// Runs a step after the images are built, with the number built, and before anything is saved.
    pub fn after_images(mut self, step: &'a dyn Fn(u32) -> anyhow::Result<()>) -> Self {
        self.images_ready = Some(step);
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
    /// Images built by this apply.
    pub images_built: u32,
}

/// Why an apply failed.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The settings changed since the plan the caller saw.
    #[error("the settings changed since the plan")]
    PlanChanged,
    /// The plan differs after the image build, because of its outcome.
    #[error("the plugin image build changed the plan")]
    PlanChangedByBuild,
    /// The settings could not be read.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// The operating system does not meet a prerequisite, nothing was started.
    #[error("{}", prereq_message(.0))]
    Prereq(Vec<PrereqViolation>),
    /// The rendered compose broke an invariant, nothing was started.
    #[error("{}", security_message(.0))]
    Security(Vec<SecurityViolation>),
    /// An image could not be built, nothing was started.
    #[error("the image build failed: {}", crate::build::user_facing_engine_error(.0))]
    Build(anyhow::Error),
    /// A step before the start failed, nothing was started.
    #[error("{0:#}")]
    Prepare(anyhow::Error),
    /// The start failed after some services may have started.
    #[error("services {failed:?} failed to start: {source:#}")]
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
    let input = ApplyInput::new(Intent::Converge).expecting(expected);
    apply_with(rt, project, &input)
}

/// Applies a project's settings the way the input says.
pub fn apply_with(
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
) -> Result<Applied, ApplyError> {
    match input.source {
        Source::Provided(compose) => within_lock(rt, project, |rt| {
            run_provided(crate::consts::data_dir(), rt, project, input, compose)
        }),
        Source::Render => run_rendered(rt, project, input),
    }
}

fn run_rendered(
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
) -> Result<Applied, ApplyError> {
    in_current_env(project, input.bridges, |env, build_root| {
        run_in(env, build_root, rt, project, input, &RuntimeProbe(rt))
    })
}

pub(super) fn in_current_env<T>(
    project: &str,
    bridges: Option<&HostBridgesInfo>,
    run: impl FnOnce(&Env<'_>, &Path) -> Result<T, ApplyError>,
) -> Result<T, ApplyError> {
    let bundle = crate::bundle::load_current_bundle_manifest().map_err(ApplyError::Prepare)?;
    let build_root = crate::build::resolve_build_root().map_err(ApplyError::Prepare)?;
    let disk_bridges = match bridges {
        Some(_) => HostBridgesInfo::default(),
        None => compose::host_bridges_from_disk(project),
    };
    let env = Env {
        data_dir: crate::consts::data_dir(),
        bridges: bridges.unwrap_or(&disk_bridges),
        bundle: &bundle,
        managed: None,
    };
    run(&env, &build_root)
}

pub(super) fn run_in(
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

fn run_locked(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
    probe: &dyn StackProbe,
) -> Result<Applied, ApplyError> {
    let computed = plan::compute(env, project)?;
    check_expected(
        input.expected.as_ref(),
        &computed.id,
        ApplyError::PlanChanged,
    )?;
    if waits_for_a_running_stack(&input.intent) && !probe.runs(project) {
        Ok(Applied {
            applied: Vec::new(),
            note: Some(plan::NEXT_START.to_string()),
            images_built: 0,
        })
    } else {
        start(env, build_root, rt, project, input)
    }
}

fn waits_for_a_running_stack(intent: &Intent) -> bool {
    matches!(intent, Intent::Converge | Intent::Selected(_))
}

fn check_expected(
    expected: Option<&plan::PlanId>,
    current: &plan::PlanId,
    changed: ApplyError,
) -> Result<(), ApplyError> {
    match expected {
        Some(expected) if expected != current => Err(changed),
        _ => Ok(()),
    }
}

fn start(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
) -> Result<Applied, ApplyError> {
    check_prerequisites()?;
    let inputs = plan::load_project(env, project)?;
    let state = applied::read(env.data_dir, project).unwrap_or_default();
    let first = render_confirmed(
        env,
        project,
        &inputs,
        &state,
        input,
        ApplyError::PlanChanged,
    )?;
    let images_built = build_images(env, build_root, rt, &inputs, input)?;
    let rendered = render_after_plugin_images(env, project, &inputs, &state, input, first)?;
    let targets = targets(&input.intent, &rendered.fingerprints, &state)?;
    let influence = organization_influence(env, project, &rendered.fingerprints);
    let saved = SavedCompose::save(env.data_dir, project, &rendered.yaml)?;
    let swept = pending(&rendered.fingerprints, &state, |_| true);
    let stopped = stop_stack(rt, project, input.stop)?;
    validate_rendered(rt, project, saved, stopped)?;
    let outcome = bring_up(rt, project, &input.intent, &targets, &swept);
    let known = Known::Rendered(&rendered, influence.as_ref());
    record(env.data_dir, project, known, state, outcome, stopped).map(|applied| Applied {
        images_built,
        ..applied
    })
}

fn render_confirmed(
    env: &Env<'_>,
    project: &str,
    inputs: &ProjectInputs,
    state: &AppliedState,
    input: &ApplyInput<'_>,
    changed: ApplyError,
) -> Result<compose::Rendered, ApplyError> {
    let rendered = render_checked(env, project, inputs)?;
    let id = plan::assemble(rendered.fingerprints.clone(), Some(state)).id;
    check_expected(input.expected.as_ref(), &id, changed).map(|()| rendered)
}

fn render_after_plugin_images(
    env: &Env<'_>,
    project: &str,
    inputs: &ProjectInputs,
    state: &AppliedState,
    input: &ApplyInput<'_>,
    first: compose::Rendered,
) -> Result<compose::Rendered, ApplyError> {
    if inputs.integrations.enabled_plugin_service_ids().is_empty() {
        Ok(first)
    } else {
        render_confirmed(
            env,
            project,
            inputs,
            state,
            input,
            ApplyError::PlanChangedByBuild,
        )
    }
}

fn check_prerequisites() -> Result<(), ApplyError> {
    let violations = crate::os_prereqs::check_os_prereqs();
    if violations.is_empty() {
        Ok(())
    } else {
        Err(ApplyError::Prereq(violations))
    }
}

fn render_checked(
    env: &Env<'_>,
    project: &str,
    inputs: &ProjectInputs,
) -> Result<compose::Rendered, ApplyError> {
    let rendered = compose::render_in(
        env.data_dir,
        project,
        &inputs.dir,
        &inputs.resolved,
        &inputs.integrations,
        None,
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
    if violations.is_empty() {
        Ok(rendered)
    } else {
        Err(ApplyError::Security(violations))
    }
}

fn build_images(
    env: &Env<'_>,
    build_root: &Path,
    rt: &LockedRuntime,
    inputs: &ProjectInputs,
    input: &ApplyInput<'_>,
) -> Result<u32, ApplyError> {
    let built = crate::build::build_missing_images_locked_in(
        rt,
        &crate::build::enabled_images(&inputs.integrations),
        env.bundle,
        build_root,
    )
    .map_err(ApplyError::Build)?;
    crate::plugin::ensure_plugin_images_in(
        rt,
        &inputs.integrations.enabled_plugin_service_ids(),
        env.data_dir,
    )
    .map_err(ApplyError::Build)?;
    match input.images_ready {
        Some(step) => step(built).map_err(ApplyError::Prepare),
        None => Ok(()),
    }
    .map(|()| built)
}

struct SavedCompose {
    path: std::path::PathBuf,
    previous: Option<String>,
}

impl SavedCompose {
    fn save(data_dir: &Path, project: &str, yaml: &str) -> Result<Self, ApplyError> {
        let path =
            compose::compose_output_path_in(data_dir, project).map_err(ApplyError::Prepare)?;
        let previous = std::fs::read_to_string(&path).ok();
        compose::save_compose_in(data_dir, project, yaml).map_err(ApplyError::Prepare)?;
        Ok(Self { path, previous })
    }

    fn restore(self) {
        let restored = match self.previous {
            Some(text) => speedwave_fs::write_restricted_file_atomic(&self.path, &text),
            None => std::fs::remove_file(&self.path).map_err(anyhow::Error::from),
        };
        if let Err(error) = restored {
            log::warn!("could not restore the previous compose file: {error:#}");
        }
    }
}

fn validate_rendered(
    rt: &LockedRuntime,
    project: &str,
    saved: SavedCompose,
    stopped: bool,
) -> Result<(), ApplyError> {
    let validated = crate::runtime::compose_validate_with_retry(rt, project);
    if validated.is_err() && !stopped {
        saved.restore();
    }
    validated.map_err(|error| after_stop(ApplyError::Prepare(error), stopped))
}

fn run_provided(
    data_dir: &Path,
    rt: &LockedRuntime,
    project: &str,
    input: &ApplyInput<'_>,
    compose_yaml: &str,
) -> Result<Applied, ApplyError> {
    let services = compose_services(compose_yaml)?;
    let targets = provided_targets(&input.intent, &services)?;
    compose::save_compose_in(data_dir, project, compose_yaml).map_err(ApplyError::Prepare)?;
    let state = applied::read(data_dir, project).unwrap_or_default();
    let stopped = stop_stack(rt, project, input.stop)?;
    if let Err(error) = crate::runtime::compose_validate_with_retry(rt, project) {
        log::warn!("compose validate before the restore of '{project}' failed, going on: {error}");
    }
    let outcome = bring_up(rt, project, &input.intent, &targets, &[]);
    record(
        data_dir,
        project,
        Known::Provided(&services),
        state,
        outcome,
        stopped,
    )
}

fn provided_targets(intent: &Intent, services: &[String]) -> Result<Vec<String>, ApplyError> {
    match intent {
        Intent::Service(name) if services.contains(name) => Ok(vec![name.clone()]),
        Intent::Service(name) => Err(not_in_project(name)),
        _ => Ok(services.to_vec()),
    }
}

fn not_in_project(name: &str) -> ApplyError {
    ApplyError::Prepare(anyhow::anyhow!(
        "service '{name}' does not belong to the project"
    ))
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
    let down = match stop {
        Stop::Never => None,
        Stop::Required | Stop::BestEffort => Some(rt.compose_down(project)),
    };
    match down {
        None => Ok(false),
        Some(Ok(())) => Ok(true),
        Some(Err(error)) if stop == Stop::BestEffort => {
            log::warn!("compose down of '{project}' failed, going on: {error}");
            Ok(false)
        }
        Some(Err(error)) => Err(ApplyError::TornDown(error)),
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

fn organization_influence(
    env: &Env<'_>,
    project: &str,
    current: &Fingerprints,
) -> Option<plan::Influence> {
    plan::organization_influence(env, project, current)
        .inspect_err(|error| {
            log::warn!("the organization influence of '{project}' was not recorded: {error}");
        })
        .ok()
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
        Intent::Service(name) => Err(not_in_project(name)),
        Intent::Converge => Ok(pending(current, state, |_| true)),
        Intent::Selected(names) => Ok(pending(current, state, |service| {
            names.iter().any(|name| name == service)
        })),
    }
}

fn pending(
    current: &Fingerprints,
    state: &AppliedState,
    wanted: impl Fn(&str) -> bool,
) -> Vec<String> {
    plan::assemble(current.clone(), Some(state))
        .services
        .into_iter()
        .filter(|service| service.restart_needed.is_some() && wanted(&service.service))
        .map(|service| service.service)
        .collect()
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

    fn sweeping(targets: &[String], swept: &[String], result: anyhow::Result<()>) -> Self {
        let mut outcome = Self::all(targets, result);
        if outcome.error.is_none() {
            let extra: Vec<String> = swept
                .iter()
                .filter(|name| !outcome.done.contains(name))
                .cloned()
                .collect();
            outcome.done.extend(extra);
        }
        outcome
    }
}

fn bring_up(
    rt: &LockedRuntime,
    project: &str,
    intent: &Intent,
    targets: &[String],
    swept: &[String],
) -> UpOutcome {
    match intent {
        Intent::Start => UpOutcome::all(targets, rt.compose_up(project)),
        Intent::Recreate => UpOutcome::all(targets, rt.compose_up_recreate(project)),
        Intent::Service(name) => UpOutcome::all(targets, rt.compose_up_any_service(project, name)),
        Intent::Converge | Intent::Selected(_) => converge(rt, project, targets, swept),
    }
}

fn converge(rt: &LockedRuntime, project: &str, targets: &[String], swept: &[String]) -> UpOutcome {
    let with_claude = targets
        .iter()
        .any(|name| name == crate::consts::CLAUDE_COMPOSE_SERVICE);
    match targets {
        [] => UpOutcome::all(targets, Ok(())),
        _ if with_claude => UpOutcome::sweeping(targets, swept, rt.compose_up(project)),
        _ => converge_by_service(rt, project, targets, swept),
    }
}

fn converge_by_service(
    rt: &LockedRuntime,
    project: &str,
    targets: &[String],
    swept: &[String],
) -> UpOutcome {
    let (builtin, others): (Vec<String>, Vec<String>) = targets
        .iter()
        .cloned()
        .partition(|name| crate::consts::BUILT_IN_SERVICES.contains(&name.as_str()));
    let (done, stopped_at) = up_in_turn(rt, project, &builtin);
    let remaining =
        |from: usize| -> Vec<String> { builtin[from..].iter().chain(&others).cloned().collect() };
    match stopped_at {
        None => merge(done, up_together(rt, project, &others, swept)),
        Some((at, error)) if is_network_migration_pending(&error) => merge(
            done,
            UpOutcome::sweeping(&remaining(at), swept, rt.compose_up(project)),
        ),
        Some((at, error)) => UpOutcome {
            done,
            failed: remaining(at),
            error: Some(error),
        },
    }
}

fn up_in_turn(
    rt: &LockedRuntime,
    project: &str,
    names: &[String],
) -> (Vec<String>, Option<(usize, anyhow::Error)>) {
    let mut done = Vec::new();
    let mut stopped_at = None;
    for (index, name) in names.iter().enumerate() {
        match rt.compose_up_service(project, name) {
            Ok(()) => done.push(name.clone()),
            Err(error) => {
                stopped_at = Some((index, error));
                break;
            }
        }
    }
    (done, stopped_at)
}

fn up_together(rt: &LockedRuntime, project: &str, names: &[String], swept: &[String]) -> UpOutcome {
    match names {
        [] => UpOutcome::all(names, Ok(())),
        _ => UpOutcome::sweeping(names, swept, rt.compose_up(project)),
    }
}

fn is_network_migration_pending(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<crate::runtime::NetworkMigrationPending>()
        .is_some()
}

fn merge(mut done: Vec<String>, outcome: UpOutcome) -> UpOutcome {
    let extra: Vec<String> = outcome
        .done
        .into_iter()
        .filter(|name| !done.contains(name))
        .collect();
    done.extend(extra);
    UpOutcome {
        done,
        failed: outcome.failed,
        error: outcome.error,
    }
}

enum Known<'a> {
    Rendered(&'a compose::Rendered, Option<&'a plan::Influence>),
    Provided(&'a [String]),
}

impl Known<'_> {
    fn contains(&self, service: &str) -> bool {
        match self {
            Known::Rendered(current, _) => current.fingerprints.contains_key(service),
            Known::Provided(names) => names.iter().any(|name| name == service),
        }
    }

    fn inputs(&self, service: &str) -> Option<&BTreeMap<String, String>> {
        match self {
            Known::Rendered(current, _) => current.fingerprints.get(service),
            Known::Provided(_) => None,
        }
    }

    fn llm(&self) -> Option<&AppliedLlm> {
        match self {
            Known::Rendered(current, _) => Some(&current.llm),
            Known::Provided(_) => None,
        }
    }

    fn influence(&self, service: &str) -> Option<&BTreeSet<String>> {
        match self {
            Known::Rendered(_, influence) => influence.and_then(|influence| influence.get(service)),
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
    let mut failures: BTreeSet<String> = previous
        .failures
        .into_iter()
        .filter(|name| known.contains(name))
        .collect();
    let mut managed: plan::Influence = previous
        .managed
        .into_iter()
        .filter(|(name, _)| known.contains(name))
        .collect();
    let mut llm = previous.llm;
    for name in &outcome.done {
        llm.take(name, known.llm());
        match known.inputs(name) {
            Some(inputs) => {
                services.insert(name.clone(), inputs.clone());
            }
            None => {
                services.remove(name);
            }
        }
        match known.influence(name) {
            Some(influence) => {
                managed.insert(name.clone(), influence.clone());
            }
            None => {
                managed.remove(name);
            }
        }
        failures.remove(name);
    }
    if let Some(error) = &outcome.error {
        log::warn!(
            "start of {:?} in '{project}' failed: {}",
            outcome.failed,
            crate::build::user_facing_engine_error(error)
        );
        failures.extend(outcome.failed.iter().cloned());
    }
    let written = applied::write(
        data_dir,
        project,
        &AppliedState {
            services,
            failures,
            managed,
            llm,
        },
    );
    if let (Err(error), Known::Provided(_)) = (&written, &known) {
        log::warn!("applied.json of '{project}' was not updated after the restore: {error}");
    } else {
        written?;
    }
    match outcome.error {
        None => Ok(Applied {
            applied: outcome.done,
            note: None,
            images_built: 0,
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
    use super::super::test_support::Fixture;
    use super::*;
    use crate::runtime::mock_runtime::{MockHandles, MockRuntimeBuilder};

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

    fn recorded_llm(fixture: &Fixture) -> serde_json::Value {
        serde_json::to_value(fixture.state().unwrap().llm).unwrap()
    }

    #[test]
    fn each_service_keeps_the_llm_settings_it_was_last_started_with() {
        let fixture = Fixture::new("apply-llm", &[]);
        let (rt, _) = fixture.runtime();
        fixture.run(&rt, &Intent::Start, None, true).unwrap();
        let on_the_subscription = recorded_llm(&fixture);
        super::super::update_in(fixture.data.path(), &fixture.project, |settings| {
            settings.set_llm_view(&crate::compose::session_env_test_support::project(
                "openrouter",
            ));
        })
        .unwrap();

        let proxy_only = Intent::Service("proxy".to_string());
        fixture.run(&rt, &proxy_only, None, true).unwrap();
        let after_the_proxy = recorded_llm(&fixture);
        fixture.run(&rt, &Intent::Start, None, true).unwrap();
        let after_both = recorded_llm(&fixture);

        assert_eq!(
            on_the_subscription,
            serde_json::json!({
                "claude": {
                    "provider": {"configuration_id": "anthropic", "kind": "anthropic_oauth"},
                    "proxied": true,
                },
                "proxy": {"anthropic": "anthropic_oauth"},
            })
        );
        assert_eq!(after_the_proxy["claude"], on_the_subscription["claude"]);
        assert_eq!(
            after_the_proxy["proxy"]["configurations"],
            serde_json::json!(["openrouter", "local"])
        );
        assert_eq!(
            after_both["claude"]["provider"],
            serde_json::json!({
                "configuration_id": "openrouter",
                "kind": "open_router",
                "model": "vendor/x",
            })
        );
    }

    #[test]
    fn a_restored_compose_file_leaves_no_record_of_its_llm_settings() {
        let fixture = Fixture::new("apply-llm-restore", &[]);
        let (rt, _) = fixture.runtime();
        fixture.run(&rt, &Intent::Start, None, true).unwrap();
        let compose = std::fs::read_to_string(fixture.compose_file()).unwrap();

        run_provided(
            fixture.data.path(),
            &rt,
            &fixture.project,
            &ApplyInput::restoring(&compose),
            &compose,
        )
        .unwrap();

        assert!(fixture.state().unwrap().llm.is_empty());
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

        assert!(matches!(build, ApplyError::Build(_)), "{build}");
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
                note: Some("applies at the next start".to_string()),
                images_built: 0,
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
        assert_eq!(
            pending("mcp-slack").unwrap().reason,
            "the last start failed"
        );
        assert!(state.failures.contains("mcp-slack"));
        let stored = std::fs::read_to_string(
            fixture
                .data
                .path()
                .join("compose")
                .join("apply-partial")
                .join("applied.json"),
        )
        .unwrap();
        assert!(
            !stored.contains("mock compose_up_service failure"),
            "{stored}"
        );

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

        let outcome = converge(&rt, "apply-plugin", &targets, &[]);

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

    #[test]
    fn a_corrupt_applied_file_does_not_block_a_start_and_every_service_reads_as_missing() {
        let fixture = Fixture::new("apply-corrupt", &["redmine"]);
        let file = fixture
            .data
            .path()
            .join("compose")
            .join("apply-corrupt")
            .join("applied.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{ not json").unwrap();
        let reasons: Vec<Option<String>> = fixture
            .computed()
            .services
            .iter()
            .map(|entry| entry.restart_needed.as_ref().map(|r| r.reason.clone()))
            .collect();
        let (rt, _) = fixture.runtime();

        let result = fixture.run(&rt, &Intent::Start, None, false).unwrap();

        assert!(reasons
            .iter()
            .all(|reason| reason.as_deref() == Some("no entry in applied.json")));
        assert!(!result.applied.is_empty());
        assert_eq!(
            fixture.state().unwrap().services.len(),
            result.applied.len()
        );
    }

    #[test]
    fn the_image_step_runs_after_the_build_and_before_anything_is_saved() {
        let fixture = Fixture::new("apply-images", &["redmine"]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(false)
            .build();
        let seen = std::cell::RefCell::new(None);
        let step = |built: u32| {
            *seen.borrow_mut() = Some((
                built,
                fixture.compose_file().exists(),
                handles.validate_calls.lock().unwrap().len(),
            ));
            Ok(())
        };
        let input = ApplyInput::new(Intent::Start).after_images(&step);

        let result = fixture.run_input(&rt, &input, false).unwrap();

        assert!(result.images_built > 0);
        assert_eq!(*seen.borrow(), Some((result.images_built, false, 0)));
    }

    #[test]
    fn a_failing_image_step_stops_before_anything_is_saved() {
        let fixture = Fixture::new("apply-images-fail", &[]);
        let (rt, handles) = fixture.runtime();
        let step = |_: u32| Err(anyhow::anyhow!("resources not synced"));
        let input = ApplyInput::new(Intent::Start).after_images(&step);

        let error = fixture.run_input(&rt, &input, false).unwrap_err();

        assert!(matches!(error, ApplyError::Prepare(_)), "{error}");
        assert!(started(&handles).is_empty());
        assert!(!fixture.compose_file().exists());
    }

    #[test]
    fn a_failed_check_builds_no_image_and_saves_nothing() {
        let fixture = Fixture::new("apply-check-first", &["redmine"]);
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(false)
            .build();
        let _pinned = crate::os_prereqs::test_support::PinnedPrereqs::pin(vec![
            crate::os_prereqs::PrereqViolation {
                rule: crate::os_prereqs::PrereqRule::NotAvailable,
                message: "no wsl".to_string(),
                remediation: "install it",
            },
        ]);

        let error = fixture.run(&rt, &Intent::Start, None, false).unwrap_err();

        assert!(matches!(error, ApplyError::Prereq(_)), "{error}");
        assert_eq!(handles.build_call_count(), 0);
        assert!(!fixture.compose_file().exists());
    }

    #[test]
    fn a_change_the_first_check_missed_is_refused_after_the_render() {
        let fixture = settled_stack("apply-recheck", &["redmine"]);
        fixture.write_credential("redmine", "host_url", "https://one.example");
        let (rt, _) = fixture.runtime();
        fixture.run(&rt, &Intent::Converge, None, true).unwrap();
        let expected = fixture.computed().id;
        let file = compose::resolve_tokens_dir_in(fixture.data.path(), "apply-recheck")
            .join("redmine")
            .join("host_url");
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, "https://two.example").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let before = std::fs::read_to_string(fixture.compose_file()).unwrap();
        let (rt, handles) = fixture.runtime();

        let error = fixture
            .run(&rt, &Intent::Converge, Some(&expected), true)
            .unwrap_err();

        assert!(matches!(error, ApplyError::PlanChanged), "{error}");
        assert!(started(&handles).is_empty());
        assert_eq!(
            std::fs::read_to_string(fixture.compose_file()).unwrap(),
            before
        );
    }

    #[test]
    fn an_input_expecting_another_plan_is_refused() {
        let fixture = settled_stack("apply-expecting", &["redmine"]);
        let (rt, handles) = fixture.runtime();
        let stale: plan::PlanId = serde_json::from_str("\"stale\"").unwrap();
        let input = ApplyInput::new(Intent::Converge).expecting(Some(stale));

        let error = fixture.run_input(&rt, &input, true).unwrap_err();

        assert!(matches!(error, ApplyError::PlanChanged), "{error}");
        assert!(started(&handles).is_empty());
    }

    fn install_plugin(fixture: &Fixture) {
        let dir = crate::plugin::plugins_base_dir_in(fixture.data.path()).join("example-plugin");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            r#"{"name":"example-plugin","slug":"example-plugin","service_id":"example-plugin","version":"1.4.6","description":"test","port":4010}"#,
        )
        .unwrap();
        std::fs::write(dir.join("Containerfile"), "FROM scratch").unwrap();
        super::super::update_in(fixture.data.path(), &fixture.project, |settings| {
            let mut integrations = settings.integrations.take().unwrap_or_default();
            integrations.set_plugin_enabled("example-plugin", true);
            settings.integrations = Some(integrations);
        })
        .unwrap();
    }

    fn plugin_runtime(fixture: &Fixture, builds_fail: bool) -> (LockedRuntime, MockHandles) {
        let builder = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_image_missing_substring("speedwave-mcp-example-plugin")
            .with_image_exists("speedwave-mcp-example-plugin:1.4.6", true);
        let builder = if builds_fail {
            builder.with_all_builds_failing("no network")
        } else {
            builder
        };
        builder.build()
    }

    fn plugin_image_line(fixture: &Fixture) -> String {
        std::fs::read_to_string(fixture.compose_file())
            .unwrap()
            .lines()
            .find(|line| line.contains("image: speedwave-mcp-example-plugin:"))
            .unwrap()
            .trim()
            .to_string()
    }

    #[test]
    fn a_failed_plugin_build_starts_the_fallback_image_and_a_later_build_moves_to_the_new_one() {
        let _unsigned = crate::signing::test_support::UnsignedBypassGuard::new();
        let fixture = Fixture::new("apply-plugin-tag", &[]);
        install_plugin(&fixture);

        let (offline, _) = plugin_runtime(&fixture, true);
        fixture.run(&offline, &Intent::Start, None, false).unwrap();

        assert_eq!(
            plugin_image_line(&fixture),
            "image: speedwave-mcp-example-plugin:1.4.6"
        );
        let (online, _) = plugin_runtime(&fixture, false);
        let result = fixture.run(&online, &Intent::Converge, None, true).unwrap();

        assert!(result.applied.contains(&"mcp-example-plugin".to_string()));
        assert!(
            plugin_image_line(&fixture).starts_with("image: speedwave-mcp-example-plugin:1.4.6-")
        );
        let after = fixture.computed();
        assert!(
            after
                .services
                .iter()
                .all(|entry| entry.restart_needed.is_none()),
            "{:?}",
            after.services
        );
    }

    #[test]
    fn a_changed_plugin_tree_restarts_claude_but_not_a_worker_held_on_its_image() {
        let _unsigned = crate::signing::test_support::UnsignedBypassGuard::new();
        let fixture = Fixture::new("apply-plugin-claude", &[]);
        install_plugin(&fixture);
        let (rt, _) = plugin_runtime(&fixture, false);
        fixture.run(&rt, &Intent::Start, None, false).unwrap();
        let running = plugin_image_line(&fixture);
        let tag = running.trim_start_matches("image: ");
        let plugins = crate::plugin::plugins_base_dir_in(fixture.data.path());
        crate::plugin::write_image_fallback_tag_for(&plugins, "example-plugin", tag).unwrap();
        std::fs::write(
            plugins.join("example-plugin").join("Containerfile"),
            "FROM scratch\nLABEL changed=1",
        )
        .unwrap();

        let plan = fixture.computed();

        let pending: Vec<&str> = plan
            .services
            .iter()
            .filter(|entry| entry.restart_needed.is_some())
            .map(|entry| entry.service.as_str())
            .collect();
        assert_eq!(pending, vec!["claude"]);
    }

    #[test]
    fn a_successful_plugin_build_names_the_new_image_in_the_saved_compose() {
        let _unsigned = crate::signing::test_support::UnsignedBypassGuard::new();
        let fixture = Fixture::new("apply-plugin-new", &[]);
        install_plugin(&fixture);
        let (rt, handles) = plugin_runtime(&fixture, false);

        fixture.run(&rt, &Intent::Start, None, false).unwrap();

        assert!(
            plugin_image_line(&fixture).starts_with("image: speedwave-mcp-example-plugin:1.4.6-")
        );
        assert!(handles.build_call_count() > 0);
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

    #[test]
    fn a_selected_claude_up_records_the_user_changes_the_plain_up_recreated_with_it() {
        let fixture = Fixture::new("apply-claude-up", &["redmine"]);
        let (rt, handles) = fixture.runtime();
        fixture.run(&rt, &Intent::Converge, None, true).unwrap();
        fixture.enable(&["redmine", "slack"]);
        fixture.write_credential("redmine", "host_url", "https://one.example");

        let result = fixture
            .run(
                &rt,
                &Intent::Selected(vec!["claude".to_string()]),
                None,
                true,
            )
            .unwrap();

        assert_eq!(handles.up_projects().len(), 2);
        assert!(handles.up_service_calls.lock().unwrap().is_empty());
        assert_eq!(
            result.applied,
            vec!["claude", "mcp-hub", "mcp-redmine", "mcp-slack"]
        );
        assert!(fixture
            .computed()
            .services
            .iter()
            .all(|plan| plan.restart_needed.is_none()));
    }

    #[test]
    fn a_plain_up_records_every_pending_service_also_one_whose_definition_an_earlier_single_up_saved(
    ) {
        let fixture = Fixture::new("apply-earlier-save", &["redmine"]);
        let (rt, handles) = fixture.runtime();
        fixture.run(&rt, &Intent::Converge, None, true).unwrap();
        fixture.enable(&["redmine", "slack"]);
        fixture.write_credential("redmine", "host_url", "https://one.example");
        fixture
            .run(
                &rt,
                &Intent::Selected(vec!["mcp-hub".to_string()]),
                None,
                true,
            )
            .unwrap();
        assert_eq!(handles.up_projects().len(), 1);

        let result = fixture
            .run(
                &rt,
                &Intent::Selected(vec!["claude".to_string()]),
                None,
                true,
            )
            .unwrap();

        assert_eq!(handles.up_projects().len(), 2);
        assert!(result.applied.contains(&"mcp-redmine".to_string()));
        assert!(fixture
            .computed()
            .services
            .iter()
            .all(|plan| plan.restart_needed.is_none()));
    }

    #[test]
    fn the_legacy_network_fallback_records_every_pending_service() {
        let fixture = Fixture::new("apply-legacy-all", &["redmine", "office"]);
        let elsewhere = tempfile::tempdir().unwrap();
        let (setup, _) = MockRuntimeBuilder::new()
            .with_data_dir(elsewhere.path())
            .with_image_exists_default(true)
            .build();
        fixture.run(&setup, &Intent::Converge, None, true).unwrap();
        let legacy = compose::legacy_compose_network_name(
            "apply-legacy-all",
            &compose::egress_less_network_names("apply-legacy-all")[0],
        );
        fixture.enable(&["redmine", "office", "slack"]);
        fixture.write_credential("redmine", "host_url", "https://one.example");
        let (rt, _) = MockRuntimeBuilder::new()
            .with_data_dir(fixture.data.path())
            .with_image_exists_default(true)
            .with_existing_network(&legacy)
            .build();

        let result = fixture
            .run(
                &rt,
                &Intent::Selected(vec!["mcp-redmine".to_string()]),
                None,
                true,
            )
            .unwrap();

        assert!(result.applied.contains(&"mcp-slack".to_string()));
        assert!(fixture
            .computed()
            .services
            .iter()
            .all(|plan| plan.restart_needed.is_none()));
    }
}
