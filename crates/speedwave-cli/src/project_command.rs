use std::path::{Path, PathBuf};

use speedwave_runtime::api::consts;
use speedwave_runtime::api::feature_flags::Feature;
use speedwave_runtime::api::runtime::{detect_runtime, LockedRuntime};
use speedwave_runtime::api::session::CliSessionGuard;
use speedwave_runtime::api::settings::{apply_managed_change, MachineSettings};
use speedwave_runtime::api::validation;
use speedwave_secret_store::{secret_store_state, unreadable_integration_messages};

use crate::cli_action::CliAction;
use crate::cli_logger;
use crate::command_needs::{command_needs, RuntimeNeed};
use crate::redact_err;

pub(crate) struct ProjectContext {
    pub(crate) name: String,
    pub(crate) dir: PathBuf,
    pub(crate) cli_file_drop: bool,
}

pub(crate) struct Prepared {
    project: Option<ProjectContext>,
    runtime: Option<LockedRuntime>,
    _session: Option<CliSessionGuard>,
}

impl Prepared {
    pub(crate) fn take_project(&mut self) -> anyhow::Result<ProjectContext> {
        self.project.take().ok_or_else(|| {
            anyhow::anyhow!("internal error: the command needs a project that was not prepared")
        })
    }

    pub(crate) fn take_runtime(&mut self) -> anyhow::Result<LockedRuntime> {
        self.take_runtime_if_running().ok_or_else(|| {
            anyhow::anyhow!("internal error: the command needs a runtime that was not prepared")
        })
    }

    pub(crate) fn take_runtime_if_running(&mut self) -> Option<LockedRuntime> {
        self.runtime.take()
    }
}

pub(crate) fn prepare(
    action: &CliAction,
    data_dir: &Path,
    load_machine: impl FnOnce() -> anyhow::Result<MachineSettings>,
) -> anyhow::Result<Prepared> {
    let needs = command_needs(action);
    let project = if needs.project {
        Some(resolve_project(action, data_dir, load_machine)?)
    } else {
        None
    };
    let runtime = acquire_runtime(needs.runtime);
    let session = if needs.session_lock {
        acquire_session(data_dir)
    } else {
        None
    };
    if needs.runtime == RuntimeNeed::Start {
        speedwave_runtime::api::provision::ensure_windows_invariants();
    }
    if let (Some(project), Some(runtime)) = (&project, &runtime) {
        report_managed_change(runtime, &project.name);
    }
    Ok(Prepared {
        project,
        runtime,
        _session: session,
    })
}

fn report_managed_change(runtime: &LockedRuntime, project: &str) {
    match apply_managed_change(runtime, project, None) {
        Ok(applied) => {
            if let Some(notice) = managed_change_notice(&applied.fields) {
                err!("{notice}");
            }
        }
        Err(e) => err!(
            "Warning: the change from your organization could not be applied: {}",
            redact_err(&e)
        ),
    }
}

fn managed_change_notice(fields: &[String]) -> Option<String> {
    (!fields.is_empty()).then(|| format!("Organization settings applied: {}", fields.join(", ")))
}

fn resolve_project(
    action: &CliAction,
    data_dir: &Path,
    load_machine: impl FnOnce() -> anyhow::Result<MachineSettings>,
) -> anyhow::Result<ProjectContext> {
    let machine =
        load_machine().map_err(|e| anyhow::anyhow!("Failed to load config: {}", redact_err(&e)))?;
    let name = resolve_action_project(action, &machine)?;
    validation::validate_project_name(&name)?;
    let dir = project_dir(&machine, &name)?;
    cli_logger::attach_file(&consts::cli_log_path_under(data_dir, &name));
    ensure_secret_store_ready(data_dir, &name);
    let cli_file_drop = machine.feature_enabled(Feature::CliFileDrop);
    Ok(ProjectContext {
        name,
        dir,
        cli_file_drop,
    })
}

fn ensure_secret_store_ready(data_dir: &Path, project: &str) {
    if let Some(message) = secret_store_start_error(data_dir) {
        err!("{message}");
        std::process::exit(1);
    }
    for line in unreadable_integration_messages(data_dir, project) {
        err!("{line}");
    }
}

fn secret_store_start_error(data_dir: &Path) -> Option<String> {
    secret_store_state(data_dir).refusal("Open Speedwave Desktop to continue.")
}

fn resolve_action_project(action: &CliAction, machine: &MachineSettings) -> anyhow::Result<String> {
    match action.explicit_project() {
        Some(name) => machine.require_project(name).map(|_| name.to_string()),
        None => resolve_project_fallback(machine),
    }
}

fn resolve_project_fallback(machine: &MachineSettings) -> anyhow::Result<String> {
    machine
        .default_project
        .clone()
        .or_else(|| machine.projects.first().map(|p| p.name.clone()))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "No project configured. Run `speedwave init` or complete the Speedwave.app setup."
            )
        })
}

fn project_dir(machine: &MachineSettings, name: &str) -> anyhow::Result<PathBuf> {
    machine
        .require_project(name)
        .map(|p| PathBuf::from(&p.dir))
        .map_err(|error| {
            let available = machine
                .projects
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            anyhow::anyhow!("{error}. Available projects: {available}")
        })
}

fn acquire_runtime(need: RuntimeNeed) -> Option<LockedRuntime> {
    match need {
        RuntimeNeed::None => None,
        RuntimeNeed::IfRunning => Some(detect_runtime()).filter(LockedRuntime::is_available),
        RuntimeNeed::Start => Some(start_runtime()),
    }
}

fn start_runtime() -> LockedRuntime {
    let runtime = detect_runtime();
    if !runtime.is_available() {
        if !runtime.is_installed() {
            runtime_not_available();
        }
        err!("Starting the Speedwave runtime (it was stopped)...");
        if let Err(e) = runtime.ensure_ready() {
            err!("Failed to start the runtime: {}", redact_err(&e));
            std::process::exit(1);
        }
    }
    runtime
}

fn runtime_not_available() -> ! {
    err!("Speedwave runtime is not running.");
    err!("CLI requires Speedwave Desktop to be running with a completed setup.");
    err!("1. Open Speedwave.app");
    err!("2. Complete the Setup Wizard");
    err!("3. Start your project");
    err!("Then run `speedwave` again.");
    std::process::exit(1);
}

fn acquire_session(data_dir: &Path) -> Option<CliSessionGuard> {
    match CliSessionGuard::acquire(data_dir) {
        Ok(guard) => Some(guard),
        Err(e) => {
            log::warn!("CLI session lock unavailable: {e}");
            None
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::settings::RegisteredProject;

    fn proj(name: &str) -> RegisteredProject {
        RegisteredProject {
            name: name.to_string(),
            dir: format!("/projects/{name}"),
        }
    }

    #[test]
    fn an_applied_change_from_the_organization_is_announced_with_its_fields() {
        let fields = vec!["access mode".to_string(), "telemetry policy".to_string()];

        assert_eq!(
            managed_change_notice(&fields).as_deref(),
            Some("Organization settings applied: access mode, telemetry policy")
        );
    }

    #[test]
    fn no_applied_field_means_no_announcement() {
        assert_eq!(managed_change_notice(&[]), None);
    }

    #[test]
    fn resolve_fallback_prefers_default_project() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("beta"));
        assert_eq!(resolve_project_fallback(&cfg).unwrap(), "beta");
    }

    #[test]
    fn resolve_fallback_uses_first_when_default_none() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], None);
        assert_eq!(resolve_project_fallback(&cfg).unwrap(), "alpha");
    }

    #[test]
    fn resolve_fallback_errors_when_no_projects() {
        let cfg = config_with(vec![], None);
        assert!(resolve_project_fallback(&cfg).is_err());
    }

    #[test]
    fn resolve_fallback_ignores_cwd() {
        let cwd = std::env::current_dir().unwrap();
        let cwd_project = RegisteredProject {
            name: "here".to_string(),
            dir: cwd.to_string_lossy().to_string(),
        };
        let cfg = config_with(vec![proj("alpha"), cwd_project], Some("alpha"));
        assert_eq!(resolve_project_fallback(&cfg).unwrap(), "alpha");
    }

    #[test]
    fn resolve_action_project_uses_run_override() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));
        let action = CliAction::Run {
            project: Some("beta".to_string()),
            resume: None,
            harness: None,
            model: None,
        };
        assert_eq!(resolve_action_project(&action, &cfg).unwrap(), "beta");
    }

    #[test]
    fn resolve_action_project_bare_run_uses_default() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("beta"));
        let action = CliAction::Run {
            project: None,
            resume: None,
            harness: None,
            model: None,
        };
        assert_eq!(resolve_action_project(&action, &cfg).unwrap(), "beta");
    }

    #[test]
    fn resolve_action_project_login_override_wins() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));
        let action = CliAction::Login(Some("beta".to_string()));
        assert_eq!(resolve_action_project(&action, &cfg).unwrap(), "beta");
    }

    #[test]
    fn resolve_action_project_explicit_missing_errors() {
        let cfg = config_with(vec![proj("alpha")], Some("alpha"));
        let action = CliAction::Run {
            project: Some("typo".to_string()),
            resume: None,
            harness: None,
            model: None,
        };
        let err = resolve_action_project(&action, &cfg).unwrap_err();
        assert!(
            err.to_string().contains("is not registered"),
            "expected not-found error, got: {err}"
        );
    }

    #[test]
    fn resolve_action_project_update_override_wins() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));
        let action = CliAction::Update(Some("beta".to_string()));
        assert_eq!(resolve_action_project(&action, &cfg).unwrap(), "beta");
    }

    #[test]
    fn resolve_action_project_logout_override_wins() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));
        let action = CliAction::Logout(Some("beta".to_string()));
        assert_eq!(resolve_action_project(&action, &cfg).unwrap(), "beta");
    }

    fn cli_log_exists(data_dir: &Path, project: &str) -> bool {
        consts::cli_log_path_under(data_dir, project).exists()
    }

    fn prepared_project(
        action: &CliAction,
        data_dir: &Path,
        machine: MachineSettings,
    ) -> ProjectContext {
        prepare(action, data_dir, || Ok(machine))
            .unwrap()
            .take_project()
            .unwrap()
    }

    fn prepare_error(action: &CliAction, data_dir: &Path, machine: MachineSettings) -> String {
        format!(
            "{:#}",
            prepare(action, data_dir, || Ok(machine)).err().unwrap()
        )
    }

    fn enable(project: &str) -> CliAction {
        CliAction::PluginEnable {
            service_id: "svc".to_string(),
            project: project.to_string(),
        }
    }

    #[test]
    fn an_empty_data_dir_passes_the_secret_store_check() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(secret_store_start_error(tmp.path()), None);
    }

    #[test]
    fn a_working_secret_store_passes_the_check() {
        let tmp = tempfile::tempdir().unwrap();
        let store = speedwave_secret_store::SecretStore::open(tmp.path()).unwrap();
        let name =
            speedwave_secret_store::SecretName::integration("demo", "slack", "token").unwrap();
        store.write(&name, "value").unwrap();
        assert_eq!(secret_store_start_error(tmp.path()), None);
    }

    #[test]
    fn ciphertext_without_a_key_refuses_to_start() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("secrets").join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("slack.token.enc"), "x").unwrap();
        assert_eq!(
            secret_store_start_error(tmp.path()).as_deref(),
            Some("The secret store key is missing. Open Speedwave Desktop to continue.")
        );
        assert!(!tmp.path().join("secret-store.key").exists());
    }

    #[test]
    fn a_malformed_key_file_refuses_to_start() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("secret-store.key"), "garbage").unwrap();
        assert_eq!(
            secret_store_start_error(tmp.path()).as_deref(),
            Some("The secret store key file secret-store.key in the Speedwave data directory is damaged. Restore it from a backup, or remove it together with the encrypted secrets in the secrets directory.")
        );
    }

    #[test]
    fn unknown_entries_in_the_store_are_removed_and_do_not_refuse_the_start() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("secrets").join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("slack.token"), "PLAINTEXT-SENTINEL").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        std::fs::write(tmp.path().join("secrets").join(".DS_Store"), "x").unwrap();

        assert_eq!(secret_store_start_error(tmp.path()), None);

        assert!(!dir.join("slack.token").exists());
        assert!(!dir.join("notes.txt").exists());
        assert!(!tmp.path().join("secrets").join(".DS_Store").exists());
    }

    #[test]
    fn prepare_uses_the_explicit_project_and_creates_its_cli_log() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));

        let project = prepared_project(
            &CliAction::Logout(Some("beta".to_string())),
            data.path(),
            machine,
        );

        assert_eq!(project.name, "beta");
        assert_eq!(project.dir, PathBuf::from("/projects/beta"));
        assert!(cli_log_exists(data.path(), "beta"));
        assert!(!cli_log_exists(data.path(), "alpha"));
    }

    #[test]
    fn prepare_carries_the_file_drop_flag_of_the_machine_settings() {
        let off = tempfile::tempdir().unwrap();
        let on = tempfile::tempdir().unwrap();
        let mut enabled = config_with(vec![proj("alpha")], None);
        enabled.set_feature_enabled(Feature::CliFileDrop, true);

        let project_off = prepared_project(
            &CliAction::Logout(None),
            off.path(),
            config_with(vec![proj("alpha")], None),
        );
        let project_on = prepared_project(&CliAction::Logout(None), on.path(), enabled);

        assert!(!project_off.cli_file_drop);
        assert!(project_on.cli_file_drop);
    }

    #[test]
    fn prepare_defaults_to_the_default_project() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha"), proj("beta")], Some("beta"));

        let project = prepared_project(&CliAction::Logout(None), data.path(), machine);

        assert_eq!(project.name, "beta");
        assert!(cli_log_exists(data.path(), "beta"));
    }

    #[test]
    fn prepare_defaults_to_the_first_project_when_there_is_no_default() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha"), proj("beta")], None);

        let project = prepared_project(&CliAction::Logout(None), data.path(), machine);

        assert_eq!(project.name, "alpha");
        assert!(cli_log_exists(data.path(), "alpha"));
    }

    #[test]
    fn prepare_without_any_project_fails_and_creates_no_log_directory() {
        let data = tempfile::tempdir().unwrap();

        let message = prepare_error(
            &CliAction::Logout(None),
            data.path(),
            MachineSettings::default(),
        );

        assert!(message.contains("No project configured"), "{message}");
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_rejects_an_unknown_explicit_project_without_creating_its_log_directory() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha")], Some("alpha"));

        let message = prepare_error(
            &CliAction::Logout(Some("typo".to_string())),
            data.path(),
            machine,
        );

        assert!(
            message.contains("project 'typo' is not registered"),
            "{message}"
        );
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_rejects_a_default_project_missing_from_the_config_without_a_log_directory() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha")], Some("ghost"));

        let message = prepare_error(&CliAction::Logout(None), data.path(), machine);

        assert!(
            message.contains("project 'ghost' is not registered. Available projects: alpha"),
            "{message}"
        );
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_rejects_an_invalid_project_name_without_creating_a_directory() {
        for name in ["-bad", "../x", "Upper", "with space"] {
            let data = tempfile::tempdir().unwrap();
            let machine = || config_with(vec![proj(name)], Some(name));

            let explicit = prepare_error(
                &CliAction::Logout(Some(name.to_string())),
                data.path(),
                machine(),
            );
            let default = prepare_error(&CliAction::Logout(None), data.path(), machine());

            assert!(explicit.contains("project name"), "{name}: {explicit}");
            assert!(default.contains("project name"), "{name}: {default}");
            assert!(!data.path().join("logs").exists(), "{name}");
            assert!(!data.path().join("x").exists(), "{name}");
        }
    }

    #[test]
    fn prepare_for_plugin_enable_uses_the_project_of_the_action() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));

        let project = prepared_project(&enable("beta"), data.path(), machine);

        assert_eq!(project.name, "beta");
        assert!(cli_log_exists(data.path(), "beta"));
        assert!(!cli_log_exists(data.path(), "alpha"));
    }

    #[test]
    fn prepare_for_plugin_disable_rejects_an_unknown_project_without_a_log_directory() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha")], Some("alpha"));
        let action = CliAction::PluginDisable {
            service_id: "svc".to_string(),
            project: "typo".to_string(),
        };

        let message = prepare_error(&action, data.path(), machine);

        assert!(
            message.contains("project 'typo' is not registered"),
            "{message}"
        );
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_for_plugin_enable_rejects_an_invalid_project_name_without_a_log_directory() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("-bad")], None);

        let message = prepare_error(&enable("-bad"), data.path(), machine);

        assert!(message.contains("project name"), "{message}");
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_reports_unreadable_settings() {
        let data = tempfile::tempdir().unwrap();

        let message = format!(
            "{:#}",
            prepare(&CliAction::Logout(None), data.path(), || Err(
                anyhow::anyhow!("settings.json is not valid at line 1")
            ))
            .err()
            .unwrap()
        );

        assert!(message.starts_with("Failed to load config: "), "{message}");
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_for_commands_without_a_project_loads_no_settings_and_creates_no_log() {
        let data = tempfile::tempdir().unwrap();

        for action in [CliAction::PluginList, CliAction::Init(None)] {
            let mut prepared = prepare(&action, data.path(), || {
                panic!("settings must not be loaded")
            })
            .unwrap();
            assert!(prepared.take_project().is_err());
            assert!(prepared.take_runtime_if_running().is_none());
        }
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn a_command_asking_for_a_runtime_that_was_not_prepared_gets_an_error() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha")], None);
        let mut prepared = prepare(&CliAction::Logout(None), data.path(), || Ok(machine)).unwrap();

        let message = format!("{:#}", prepared.take_runtime().err().unwrap());

        assert!(
            message.contains("runtime that was not prepared"),
            "{message}"
        );
    }

    fn settings_get(scope: crate::cli_action::Scope) -> CliAction {
        CliAction::SettingsGet {
            scope,
            path: None,
            json: false,
        }
    }

    fn project_scope(name: &str) -> crate::cli_action::Scope {
        crate::cli_action::Scope::Project(name.to_string())
    }

    fn secret_set(project: &str) -> CliAction {
        CliAction::SecretSet {
            project: project.to_string(),
            service: "slack".to_string(),
            field: "token".to_string(),
        }
    }

    fn apply(project: &str) -> CliAction {
        CliAction::Apply {
            project: project.to_string(),
            dry_run: false,
            yes: false,
            json: false,
        }
    }

    #[test]
    fn resolve_action_project_uses_the_project_of_every_new_command() {
        let cfg = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));
        let actions = [
            settings_get(project_scope("beta")),
            CliAction::SettingsSet {
                scope: project_scope("beta"),
                path: "a".to_string(),
                value: crate::cli_action::SettingInput::Argument("1".to_string()),
            },
            CliAction::SettingsUnset {
                scope: project_scope("beta"),
                path: "a".to_string(),
            },
            secret_set("beta"),
            CliAction::SecretDelete {
                project: "beta".to_string(),
                service: "slack".to_string(),
                field: "token".to_string(),
            },
            apply("beta"),
        ];
        for action in &actions {
            assert_eq!(resolve_action_project(action, &cfg).unwrap(), "beta");
        }
    }

    #[test]
    fn resolve_action_project_rejects_an_unregistered_project_of_a_new_command() {
        let cfg = config_with(vec![proj("alpha")], Some("alpha"));
        for action in [
            settings_get(project_scope("typo")),
            secret_set("typo"),
            apply("typo"),
        ] {
            let err = resolve_action_project(&action, &cfg).unwrap_err();
            assert!(err.to_string().contains("is not registered"), "{err}");
        }
    }

    #[test]
    fn prepare_for_a_project_scoped_new_command_uses_its_project_and_creates_its_cli_log() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha"), proj("beta")], Some("alpha"));
        let project = prepared_project(&settings_get(project_scope("beta")), data.path(), machine);
        assert_eq!(project.name, "beta");
        assert!(cli_log_exists(data.path(), "beta"));
        assert!(!cli_log_exists(data.path(), "alpha"));
    }

    #[test]
    fn prepare_for_a_new_command_rejects_an_unknown_project_without_a_log_directory() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha")], Some("alpha"));

        let message = prepare_error(&apply("typo"), data.path(), machine);

        assert!(
            message.contains("project 'typo' is not registered"),
            "{message}"
        );
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_for_machine_scoped_commands_loads_no_settings_and_creates_no_log() {
        let data = tempfile::tempdir().unwrap();
        let actions = [
            settings_get(crate::cli_action::Scope::Machine),
            CliAction::SettingsSet {
                scope: crate::cli_action::Scope::Machine,
                path: "a".to_string(),
                value: crate::cli_action::SettingInput::Argument("1".to_string()),
            },
            CliAction::SettingsUnset {
                scope: crate::cli_action::Scope::Machine,
                path: "a".to_string(),
            },
            CliAction::SettingsSchema(crate::cli_action::SchemaKind::Machine),
        ];
        for action in &actions {
            let mut prepared = prepare(action, data.path(), || {
                panic!("settings must not be loaded")
            })
            .unwrap();
            assert!(prepared.take_project().is_err());
            assert!(prepared.take_runtime_if_running().is_none());
        }
        assert!(!data.path().join("logs").exists());
    }

    #[test]
    fn prepare_for_project_scoped_settings_commands_acquires_no_runtime() {
        let data = tempfile::tempdir().unwrap();
        let machine = config_with(vec![proj("alpha")], Some("alpha"));
        let mut prepared = prepare(&settings_get(project_scope("alpha")), data.path(), || {
            Ok(machine)
        })
        .unwrap();
        assert!(prepared.take_runtime_if_running().is_none());
    }

    fn config_with(projects: Vec<RegisteredProject>, default: Option<&str>) -> MachineSettings {
        MachineSettings {
            projects,
            default_project: default.map(str::to_string),
            ..MachineSettings::default()
        }
    }
}
