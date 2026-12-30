use std::collections::HashSet;
use std::io::IsTerminal;
use std::process::{Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use speedwave_runtime::api::config;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::oauth_refresh::{self, RefreshOutcome};
use speedwave_runtime::api::resources;
use speedwave_runtime::api::runtime::{
    ensure_exec_healthy, project_claude_container_name, project_stack_runs, LockedRuntime,
};
use speedwave_runtime::api::session;
use speedwave_runtime::api::settings::{self, ApplyError, ApplyInput, Intent};

use super::compose_inputs;
use super::pii_ner::SessionDetector;
use crate::paste_watcher::PasteWatcher;
use crate::project_command::ProjectContext;
use crate::{cli_logger, pty_session, redact_err, terminal_restore};

const START_REFRESH_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Started {
    pub(super) container_name: String,
    flags: Vec<String>,
    _paste_watcher: PasteWatcher,
    detector: SessionDetector,
}

impl Started {
    pub(super) fn release_detector_at_exit(&mut self) {
        self.detector.release_at_exit();
    }
}

#[derive(Clone)]
struct ReconnectWarnings(Arc<Mutex<ReconnectState>>);

struct ReconnectState {
    project: String,
    reported: HashSet<String>,
    deferred: Vec<String>,
    held: bool,
}

impl ReconnectWarnings {
    fn for_project(project: &str) -> Self {
        Self(Arc::new(Mutex::new(ReconnectState {
            project: project.to_string(),
            reported: HashSet::new(),
            deferred: Vec::new(),
            held: false,
        })))
    }

    fn warn_once(&self, service: &str) {
        if let Some(message) = self.report(service) {
            err!("{message}");
        }
    }

    fn hold(&self) {
        self.lock().held = true;
    }

    fn release(&self) -> Vec<String> {
        let mut state = self.lock();
        state.held = false;
        std::mem::take(&mut state.deferred)
    }

    fn report(&self, service: &str) -> Option<String> {
        let mut state = self.lock();
        if !state.reported.insert(service.to_string()) {
            return None;
        }
        let message = reconnect_warning(&state.project, service);
        if state.held {
            state.deferred.push(message);
            return None;
        }
        Some(message)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReconnectState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(super) fn run(
    project: ProjectContext,
    runtime: LockedRuntime,
    resume: Option<&str>,
) -> anyhow::Result<()> {
    speedwave_runtime::api::compose::ensure_provider_selected(&project.name)?;
    let attached = attach_to_running_stack(&project, &runtime, || {
        config::resolve_project_config(&project.name).map(|(resolved, _)| resolved.flags)
    })?;
    let mut started = match attached {
        Some(started) => started,
        None => bring_up(&project, &runtime)?,
    };

    let reconnect_warnings = ReconnectWarnings::for_project(&project.name);
    let refreshed_at_start =
        oauth_refresh::refresh_now_with_timeout(&project.name, START_REFRESH_TIMEOUT);
    for refreshed in refreshed_at_start {
        if refreshed.outcome == RefreshOutcome::ReconnectRequired {
            reconnect_warnings.warn_once(&refreshed.service);
        }
    }
    let _session_refresher = oauth_refresh::spawn_session_refresher(&project.name, {
        let reconnect_warnings = reconnect_warnings.clone();
        move |refreshed| {
            if refreshed.outcome == RefreshOutcome::ReconnectRequired {
                reconnect_warnings.warn_once(&refreshed.service);
            }
        }
    });

    let instance_id = session::new_instance_id();
    let mut tail = vec![consts::CLAUDE_BINARY.to_string()];
    tail.extend(started.flags.iter().cloned());
    tail.extend(resume_argv(resume));
    let exec_argv = stamped_exec_argv(&instance_id, tail);
    let exec_cmd: Vec<&str> = exec_argv.iter().map(String::as_str).collect();
    reconnect_warnings.hold();
    let terminal = cli_logger::hand_over_terminal();
    let exit_result = run_exec(
        runtime.container_exec(&started.container_name, &exec_cmd),
        &project,
    );
    terminal_restore::sanitize_host_terminal();
    drop(terminal);
    reap_instance(&runtime, &started.container_name, &instance_id);
    let session_id = take_current_session_id(&project.name, &instance_id);
    for message in reconnect_warnings.release() {
        err!("{message}");
    }
    let exit = exit_result?;

    if exit.oom {
        err!("{}", resources::OOM_MESSAGE);
    }
    let cli = consts::derive_cli_binary_name_from(consts::data_dir());
    err!(
        "{}",
        resume_hint(&cli, &project.name, session_id.as_deref())
    );
    started.release_detector_at_exit();
    std::process::exit(exit.code)
}

fn run_exec(mut command: Command, project: &ProjectContext) -> anyhow::Result<SessionExit> {
    let under_pty = project.cli_file_drop && stdio_is_terminal();
    if under_pty {
        pty_session::run(&command, &project.dir).map(SessionExit::of_code)
    } else {
        command
            .status()
            .map(|status| SessionExit::of_status(&status))
            .map_err(anyhow::Error::from)
    }
}

fn stdio_is_terminal() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

struct SessionExit {
    code: i32,
    oom: bool,
}

impl SessionExit {
    fn of_status(status: &ExitStatus) -> Self {
        let oom = resources::is_oom_exit(status);
        Self {
            code: status
                .code()
                .unwrap_or(if oom { resources::OOM_EXIT_CODE } else { 1 }),
            oom,
        }
    }

    fn of_code(code: u32) -> Self {
        let code = code as i32;
        Self {
            code,
            oom: resources::is_oom_exit_code(code),
        }
    }
}

fn take_current_session_id(project: &str, instance_id: &str) -> Option<String> {
    let data_dir = consts::data_dir();
    let session_id = session::read_current_session_id(data_dir, project, instance_id);
    session::remove_current_session_id(data_dir, project, instance_id);
    session_id
}

fn resume_argv(resume: Option<&str>) -> Vec<String> {
    resume
        .map(|id| vec!["--resume".to_string(), id.to_string()])
        .unwrap_or_default()
}

fn resume_hint(cli: &str, project: &str, session_id: Option<&str>) -> String {
    match session_id {
        Some(id) => format!("Resume this session with: {cli} --project {project} --resume {id}"),
        None => {
            format!("Run `{cli} --project {project}` and type /resume to continue a conversation")
        }
    }
}

fn attach_to_running_stack(
    project: &ProjectContext,
    runtime: &LockedRuntime,
    flags: impl FnOnce() -> anyhow::Result<Vec<String>>,
) -> anyhow::Result<Option<Started>> {
    let mut attached = None;
    if project_stack_runs(runtime, &project.name) {
        attached = Some(Started {
            container_name: project_claude_container_name(&project.name),
            flags: flags()?,
            _paste_watcher: PasteWatcher::spawn(project.dir.clone()),
            detector: SessionDetector::ensure_for_attach(project, runtime),
        });
    }
    Ok(attached)
}

pub(super) fn bring_up(
    project: &ProjectContext,
    runtime: &LockedRuntime,
) -> anyhow::Result<Started> {
    let detector = SessionDetector::ensure_for_start(project, runtime);
    let (resolved, _integrations) = compose_inputs::resolve(project)?;

    let bundle_manifest = speedwave_runtime::api::bundle::load_current_bundle_manifest()?;
    let prior_state = speedwave_runtime::api::bundle::load_bundle_state();
    let after_build = |built: u32| {
        sync_after_build(runtime, built, &prior_state, &bundle_manifest);
        Ok(())
    };
    start_stack(runtime, &project.name, &after_build)?;

    let container_name = project_claude_container_name(&project.name);
    ensure_exec_healthy(
        runtime,
        &project.name,
        &container_name,
        &ApplyInput::new(Intent::Recreate),
    )?;

    let paste_watcher = PasteWatcher::spawn(project.dir.clone());

    Ok(Started {
        container_name,
        flags: resolved.flags,
        _paste_watcher: paste_watcher,
        detector,
    })
}

fn sync_after_build(
    runtime: &LockedRuntime,
    built: u32,
    prior_state: &speedwave_runtime::api::bundle::BundleState,
    bundle_manifest: &speedwave_runtime::api::bundle::BundleManifest,
) {
    if built > 0 {
        out!("Built {built} container image(s) for this app version");
        match speedwave_runtime::api::build::resolve_build_root() {
            Ok(root) => {
                if let Err(e) = speedwave_runtime::api::bundle::sync_claude_resources(&root) {
                    err!(
                        "Warning: claude-resources sync failed: {} (skills may be stale)",
                        redact_err(&e)
                    );
                }
            }
            Err(e) => err!(
                "Warning: build root unavailable, claude-resources not synced: {}",
                redact_err(&e)
            ),
        }
        speedwave_runtime::api::build::prune_superseded_images(
            runtime,
            &prior_state.applied_image_hashes,
            prior_state.applied_bundle_id.as_deref(),
            bundle_manifest,
        );
    }
}

fn start_stack(
    runtime: &LockedRuntime,
    project: &str,
    after_build: &dyn Fn(u32) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let input = ApplyInput::new(Intent::Start).after_images(after_build);
    match settings::apply_with(runtime, project, &input) {
        Err(ApplyError::Prereq(violations)) => {
            err!("speedwave check FAILED -- containers NOT started\n");
            for v in &violations {
                err!("  {} -- {}", v.rule, v.message);
                err!("  Fix: {}\n", v.remediation);
            }
            std::process::exit(1);
        }
        Err(ApplyError::Security(violations)) => {
            err!("speedwave check FAILED -- containers NOT started\n");
            for v in &violations {
                err!("  [{}] {} -- {}", v.container, v.rule, v.message);
                err!("  Fix: {}\n", v.remediation);
            }
            std::process::exit(1);
        }
        Err(ApplyError::Build(e)) => Err(anyhow::anyhow!(
            "container image build failed: {}",
            redact_err(&e)
        )),
        other => other.map(|_| ()).map_err(anyhow::Error::from),
    }
}

pub(super) fn stamped_exec_argv(instance_id: &str, tail: Vec<String>) -> Vec<String> {
    let mut argv = speedwave_runtime::api::session::instance_env_argv(instance_id);
    argv.extend(tail);
    argv
}

pub(super) fn reap_instance(runtime: &LockedRuntime, container: &str, instance_id: &str) {
    if let Some(warning) = reap_warning(runtime, container, instance_id) {
        err!("{warning}");
    }
}

fn reap_warning(runtime: &LockedRuntime, container: &str, instance_id: &str) -> Option<String> {
    let e =
        speedwave_runtime::api::session::reap_instance(runtime, container, instance_id).err()?;
    Some(format!(
        "Warning: Claude Code may still be running in '{container}': {}",
        redact_err(&e)
    ))
}

fn reconnect_warning(project: &str, service: &str) -> String {
    let name = oauth_refresh::service_display_name(service);
    format!(
        "Warning: the {name} sign-in expired and Speedwave cannot refresh it. \
         Reconnect {name} with: speedwave integration login --project {project} {service}"
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_warning_is_reported_once_per_service() {
        let warnings = ReconnectWarnings::for_project("proj");
        assert!(warnings.report("slack").is_some());
        assert!(warnings.report("slack").is_none());
        assert!(warnings.report("sharepoint").is_some());
    }

    #[test]
    fn reconnect_warning_when_not_held_is_returned_at_once() {
        let warnings = ReconnectWarnings::for_project("proj");

        assert_eq!(
            warnings.report("slack"),
            Some(reconnect_warning("proj", "slack"))
        );
        assert!(warnings.release().is_empty());
    }

    #[test]
    fn reconnect_warning_during_a_hold_is_deferred_and_released_once_per_service() {
        let warnings = ReconnectWarnings::for_project("proj");
        warnings.hold();

        assert!(warnings.report("slack").is_none());
        assert!(warnings.report("slack").is_none());
        assert!(warnings.report("sharepoint").is_none());

        assert_eq!(
            warnings.release(),
            vec![
                reconnect_warning("proj", "slack"),
                reconnect_warning("proj", "sharepoint")
            ]
        );
        assert!(warnings.release().is_empty());
    }

    #[test]
    fn reconnect_warning_after_release_is_returned_at_once_again() {
        let warnings = ReconnectWarnings::for_project("proj");
        warnings.hold();
        assert!(warnings.report("slack").is_none());
        let _ = warnings.release();

        assert!(warnings.report("slack").is_none());
        assert_eq!(
            warnings.report("sharepoint"),
            Some(reconnect_warning("proj", "sharepoint"))
        );
    }

    #[test]
    fn reconnect_warning_names_the_service_and_the_login_command() {
        assert_eq!(
            reconnect_warning("acme", "slack"),
            "Warning: the Slack sign-in expired and Speedwave cannot refresh it. \
             Reconnect Slack with: speedwave integration login --project acme slack"
        );
        assert!(reconnect_warning("acme", "no-such-service")
            .ends_with("--project acme no-such-service"));
    }

    #[test]
    fn a_session_exit_by_code_137_is_an_oom_candidate_and_keeps_its_code() {
        let killed = SessionExit::of_code(137);
        let failed = SessionExit::of_code(2);

        assert_eq!((killed.code, killed.oom), (137, true));
        assert_eq!((failed.code, failed.oom), (2, false));
    }

    #[test]
    fn a_windows_status_above_i32_max_keeps_its_bits() {
        assert_eq!(
            SessionExit::of_code(0xC000_013A).code,
            0xC000_013Au32 as i32
        );
    }

    fn project_context(name: &str, dir: &std::path::Path) -> ProjectContext {
        ProjectContext {
            name: name.to_string(),
            dir: dir.to_path_buf(),
            cli_file_drop: false,
        }
    }

    #[test]
    fn a_session_on_a_running_stack_attaches_without_touching_the_stack() {
        use speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder;
        let dir = tempfile::tempdir().unwrap();
        let (runtime, handles) = MockRuntimeBuilder::new().build();
        let started =
            attach_to_running_stack(&project_context("proj", dir.path()), &runtime, || {
                Ok(Vec::new())
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            started.container_name,
            project_claude_container_name("proj")
        );
        assert!(handles.up_projects().is_empty());
        assert!(handles.down_projects().is_empty());
        assert!(!handles.was_recreated());
        assert_eq!(handles.build_call_count(), 0);
    }

    #[test]
    fn a_session_on_a_stack_that_does_not_run_does_not_attach() {
        use speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder;
        let dir = tempfile::tempdir().unwrap();
        let (runtime, handles) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("Error: No such container")
            .build();
        let started =
            attach_to_running_stack(&project_context("proj", dir.path()), &runtime, || {
                Ok(Vec::new())
            })
            .unwrap();
        assert!(started.is_none());
        assert!(handles.up_projects().is_empty());
    }

    #[test]
    fn the_resume_hint_names_the_command_that_returns_to_the_session() {
        assert_eq!(
            resume_hint(
                "speedwave-dev",
                "acme",
                Some("550e8400-e29b-41d4-a716-446655440000")
            ),
            "Resume this session with: speedwave-dev --project acme --resume 550e8400-e29b-41d4-a716-446655440000"
        );
    }

    #[test]
    fn the_resume_hint_without_a_session_id_points_to_the_resume_command_of_claude_code() {
        assert_eq!(
            resume_hint("speedwave", "acme", None),
            "Run `speedwave --project acme` and type /resume to continue a conversation"
        );
    }

    #[test]
    fn resume_adds_the_session_flag_after_the_configured_flags() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let mut tail = vec![consts::CLAUDE_BINARY.to_string(), "--flag".to_string()];
        tail.extend(resume_argv(Some(id)));

        assert_eq!(
            stamped_exec_argv("id-3", tail)[2..],
            [consts::CLAUDE_BINARY, "--flag", "--resume", id]
        );
        assert!(resume_argv(None).is_empty());
    }

    #[test]
    fn stamped_exec_argv_places_claude_after_instance_marker() {
        let argv = stamped_exec_argv(
            "id-1",
            vec![consts::CLAUDE_BINARY.to_string(), "--flag".to_string()],
        );
        assert_eq!(argv[0], consts::SPEEDWAVE_EXEC_WRAPPER);
        assert_eq!(
            argv[1],
            format!(
                "{}=id-1",
                speedwave_runtime::api::session::SESSION_INSTANCE_ENV
            )
        );
        assert_eq!(argv[2], "/usr/local/bin/claude");
        assert_eq!(argv[3], "--flag");
    }

    #[test]
    fn test_exec_cmd_includes_resolved_flags() {
        use speedwave_runtime::api::defaults;
        let mut tail = vec![consts::CLAUDE_BINARY.to_string()];
        tail.extend(defaults::DEFAULT_FLAGS.iter().map(|f| f.to_string()));
        let argv = stamped_exec_argv("id-2", tail);
        assert!(argv.contains(&consts::CLAUDE_BINARY.to_string()));
        assert!(argv.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(argv.contains(&"--mcp-config".to_string()));
        assert!(argv.contains(&defaults::MCP_CONFIG_PATH.to_string()));
        assert!(argv.contains(&"--strict-mcp-config".to_string()));
    }

    #[test]
    fn a_reap_that_fails_in_a_running_container_warns_that_claude_code_may_still_run() {
        let container = "cli-reap-fails_claude";
        let (runtime, _handles) =
            speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder::new()
                .push_exec_piped_failure("container is not responding")
                .build();

        let warning = reap_warning(&runtime, container, "abc-123").expect("a warning");

        assert!(
            warning.starts_with(&format!(
                "Warning: Claude Code may still be running in '{container}': "
            )),
            "{warning}"
        );
        assert!(warning.contains("container is not responding"), "{warning}");
    }

    #[test]
    fn a_reap_that_finds_no_container_or_a_stopped_one_stays_quiet() {
        for (container, stderr) in [
            (
                "cli-reap-missing_claude",
                "Error: No such container: cli-reap-missing_claude",
            ),
            (
                "cli-reap-stopped_claude",
                "level=fatal msg=\"cannot exec in a stopped state\"",
            ),
        ] {
            let (runtime, handles) =
                speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder::new()
                    .push_exec_piped_failure(stderr)
                    .build();

            let warning = reap_warning(&runtime, container, "abc-123");

            assert_eq!(warning, None, "{stderr}");
            assert_eq!(handles.exec_calls.lock().unwrap().len(), 1, "{stderr}");
        }
    }

    #[test]
    fn a_reap_that_succeeds_stays_quiet() {
        let (runtime, handles) =
            speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder::new().build();

        let warning = reap_warning(&runtime, "cli-reap-ok_claude", "abc-123");

        assert_eq!(warning, None);
        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].argv,
            speedwave_runtime::api::session::kill_by_instance_command("abc-123")
        );
    }
}
