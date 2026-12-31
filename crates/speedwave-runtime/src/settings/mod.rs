mod applied;
mod apply;
mod error;
mod io;
mod legacy;
mod llm;
mod managed;
mod managed_change;
mod merge;
mod plan;
mod repo;
mod schema;
#[cfg(test)]
mod test_support;
mod types;

use std::collections::BTreeSet;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

pub use apply::{apply, apply_with, Applied, ApplyError, ApplyInput, Intent, Stop};
pub use error::SettingsError;
pub use legacy::LEGACY_CONFIG_FILE;
pub(crate) use llm::LlmSettings;
pub use managed_change::{apply_managed_change, ManagedApplied};
pub use plan::{plan, plan_with, Change, Plan, PlanId, RestartNeeded, ServicePlan};
pub(crate) use schema::access_mode_schema;
pub use schema::{machine_settings_schema, managed_config_schema, project_settings_schema};
#[cfg(test)]
pub(crate) use test_support::layers_under_policy;
pub use types::{
    Effective, Limits, Locks, MachineSettings, ProjectSettings, RegisteredProject, Saved,
    TelemetryLayers,
};

use crate::compose::AppliedLlm;
use crate::config::{IntegrationsConfig, ManagedTelemetryConfig};
use legacy::LegacyConfig;
use managed::Managed;
use merge::Merged;

/// Edits a project file.
pub fn update(
    project: &str,
    edit: impl FnOnce(&mut ProjectSettings),
) -> Result<Saved, SettingsError> {
    update_in(crate::consts::data_dir(), project, edit)
}

/// Edits the machine file.
pub fn update_machine(edit: impl FnOnce(&mut MachineSettings)) -> Result<Saved, SettingsError> {
    update_machine_in(crate::consts::data_dir(), edit)
}

/// Loads a project.
pub fn load(project: &str) -> Result<Effective<ProjectSettings>, SettingsError> {
    load_in(crate::consts::data_dir(), project)
}

/// Loads a project file.
pub fn load_user(project: &str) -> Result<ProjectSettings, SettingsError> {
    load_user_in(crate::consts::data_dir(), project)
}

/// Loads the machine settings.
pub fn load_machine() -> Result<Effective<MachineSettings>, SettingsError> {
    load_machine_in(crate::consts::data_dir())
}

/// Loads the telemetry layers.
pub fn load_telemetry() -> Result<TelemetryLayers, SettingsError> {
    load_telemetry_in(crate::consts::data_dir())
}

/// Loads the limits.
pub fn limits() -> Result<Limits, SettingsError> {
    limits_in(crate::consts::data_dir())
}

pub(crate) fn applied_llm_in(data_dir: &Path, project: &str) -> Option<AppliedLlm> {
    applied::read(data_dir, project)
        .map(|state| state.llm)
        .filter(AppliedLlm::is_complete)
}

/// Whether the machine file exists.
pub fn machine_file_exists(data_dir: &Path) -> bool {
    io::exists(&io::machine_path(data_dir))
}

#[doc(hidden)]
pub fn migrate_machine_file(
    data_dir: &Path,
    edit: impl FnOnce(&mut Value) -> bool,
) -> Result<(), SettingsError> {
    let path = io::machine_path(data_dir);
    io::locked(&path, || {
        let mut result = Ok(());
        if io::exists(&path) {
            let mut value: Value = io::read(&path)?;
            if edit(&mut value) {
                result = io::write(&path, &value);
            }
        }
        result
    })
}

#[doc(hidden)]
pub fn migrate_project_file(
    data_dir: &Path,
    project: &str,
    edit: impl FnOnce(&mut Value) -> bool,
) -> Result<(), SettingsError> {
    let path = io::project_path(data_dir, project)?;
    let written = io::locked(&path, || {
        let mut value: Value = io::read(&path)?;
        if value.is_null() {
            value = Value::Object(serde_json::Map::new());
        }
        let changed = edit(&mut value);
        if changed {
            io::write(&path, &value)?;
        }
        Ok(changed)
    })?;
    if written {
        io::protect_project_dir(&path)?;
    }
    Ok(())
}

/// Imports the legacy config.
pub fn import_legacy_config(data_dir: &Path) -> Result<Option<usize>, SettingsError> {
    let machine_path = io::machine_path(data_dir);
    io::locked(&machine_path, || {
        let pending = if machine_file_exists(data_dir) {
            None
        } else {
            legacy::read(data_dir)?
        };
        match pending {
            Some(legacy) => write_imported(data_dir, &legacy).map(Some),
            None => Ok(None),
        }
    })
}

/// Updates a project in an explicit data directory.
pub fn update_in(
    data_dir: &Path,
    project: &str,
    edit: impl FnOnce(&mut ProjectSettings),
) -> Result<Saved, SettingsError> {
    update_with(data_dir, &managed::load(data_dir)?, project, edit)
}

pub(crate) fn update_machine_in(
    data_dir: &Path,
    edit: impl FnOnce(&mut MachineSettings),
) -> Result<Saved, SettingsError> {
    import_legacy_config(data_dir)?;
    update_machine_with(data_dir, &managed::load(data_dir)?, edit)
}

/// Loads the merged settings of a project from an explicit data directory.
pub fn load_in(
    data_dir: &Path,
    project: &str,
) -> Result<Effective<ProjectSettings>, SettingsError> {
    load_with(data_dir, &managed::load(data_dir)?, project)
}

/// Registers a project in the machine settings of an explicit data directory.
#[cfg(any(test, feature = "test-support"))]
pub fn register_project_in(data_dir: &Path, name: &str, dir: &str) -> Result<(), SettingsError> {
    update_machine_in(data_dir, |machine| {
        machine.projects.push(RegisteredProject {
            name: name.to_string(),
            dir: dir.to_string(),
        });
    })
    .map(|_| ())
}

pub(crate) fn load_machine_in(
    data_dir: &Path,
) -> Result<Effective<MachineSettings>, SettingsError> {
    load_machine_with(data_dir, &managed::load(data_dir)?)
}

fn load_telemetry_in(data_dir: &Path) -> Result<TelemetryLayers, SettingsError> {
    load_telemetry_with(data_dir, &managed::load(data_dir)?)
}

pub(crate) fn limits_in(data_dir: &Path) -> Result<Limits, SettingsError> {
    Ok(managed::load(data_dir)?.limits)
}

pub(crate) struct Layers {
    pub(crate) machine: Effective<MachineSettings>,
    pub(crate) project: Effective<ProjectSettings>,
    pub(crate) repo_model: Option<String>,
    pub(crate) limits: Limits,
    pub(crate) telemetry: TelemetryLayers,
}

pub(crate) fn layers_in(data_dir: &Path, project: &str) -> Result<Layers, SettingsError> {
    layers_with(data_dir, &managed::load(data_dir)?, project)
}

fn layers_with(data_dir: &Path, managed: &Managed, project: &str) -> Result<Layers, SettingsError> {
    let (project_settings, repo_model) = load_layers(data_dir, managed, project)?;
    Ok(Layers {
        machine: load_machine_with(data_dir, managed)?,
        project: project_settings,
        repo_model,
        limits: managed.limits.clone(),
        telemetry: load_telemetry_with(data_dir, managed)?,
    })
}

fn update_with(
    data_dir: &Path,
    managed: &Managed,
    project: &str,
    edit: impl FnOnce(&mut ProjectSettings),
) -> Result<Saved, SettingsError> {
    let path = io::project_path(data_dir, project)?;
    registered_dir(data_dir, project)?;
    let saved = io::locked(&path, || {
        edit_file(
            &path,
            |path| read_project(data_dir, project, path),
            managed.projects.as_ref(),
            |stored, next| {
                check_browser_limit(&managed.limits, stored, next)?;
                check_llm_rules(&path, stored, next)
            },
            |settings| {
                edit(settings);
                llm::lift_legacy_settings(settings, data_dir, project);
            },
        )
    })?;
    if saved.changed {
        io::protect_project_dir(&path)?;
    }
    Ok(saved)
}

fn update_machine_with(
    data_dir: &Path,
    managed: &Managed,
    edit: impl FnOnce(&mut MachineSettings),
) -> Result<Saved, SettingsError> {
    let path = io::machine_path(data_dir);
    io::locked(&path, || {
        edit_file(
            &path,
            io::read,
            managed.machine.as_ref(),
            |_, _| Ok(()),
            edit,
        )
    })
}

fn edit_file<T: Serialize + DeserializeOwned + Default + Clone>(
    path: &Path,
    read: impl FnOnce(&Path) -> Result<T, SettingsError>,
    managed_layer: Option<&Value>,
    within_limits: impl FnOnce(&T, &T) -> Result<(), SettingsError>,
    edit: impl FnOnce(&mut T),
) -> Result<Saved, SettingsError> {
    let stored: T = read(path)?;
    let before = to_layer(&stored, path)?;
    let merged = merge::merge(&[&before], managed_layer);
    let mut settings: T = serde_json::from_value(merged.value.clone())
        .map_err(|e| SettingsError::invalid(path, e))?;
    edit(&mut settings);
    let requested = to_layer(&settings, path)?;
    let conflict = merge::changed_paths(&merged.value, &requested)
        .into_iter()
        .find(|field| merge::first_overlap(field, &merged.locked).is_some());
    if let Some(field) = conflict {
        return Err(SettingsError::Locked { field });
    }
    let after = merge::restore_locked(requested, &before, managed_layer);
    let next: T =
        serde_json::from_value(after.clone()).map_err(|e| SettingsError::invalid(path, e))?;
    within_limits(&stored, &next)?;
    let changed = !merge::changed_paths(&before, &after).is_empty();
    if changed {
        io::write(path, &after)?;
    }
    Ok(Saved { changed })
}

fn check_llm_rules(
    path: &Path,
    stored: &ProjectSettings,
    next: &ProjectSettings,
) -> Result<(), SettingsError> {
    match &next.llm {
        Some(section) if stored.llm.as_ref() != Some(section) => section
            .check()
            .map_err(|reason| SettingsError::invalid(path, reason)),
        _ => Ok(()),
    }
}

fn read_project(
    data_dir: &Path,
    project: &str,
    path: &Path,
) -> Result<ProjectSettings, SettingsError> {
    io::read_lifted(path, |value| llm::lift_legacy_llm(value, data_dir, project))
}

fn check_browser_limit(
    limits: &Limits,
    stored: &ProjectSettings,
    next: &ProjectSettings,
) -> Result<(), SettingsError> {
    let browser = |settings: &ProjectSettings| {
        settings
            .integrations
            .as_ref()
            .map(IntegrationsConfig::browser_settings)
            .unwrap_or_default()
    };
    match &limits.browser {
        Some(organization) => organization
            .check_change(&browser(stored), &browser(next))
            .map_err(SettingsError::BrowserLimit),
        None => Ok(()),
    }
}

fn load_with(
    data_dir: &Path,
    managed: &Managed,
    project: &str,
) -> Result<Effective<ProjectSettings>, SettingsError> {
    load_layers(data_dir, managed, project).map(|(effective, _)| effective)
}

fn load_layers(
    data_dir: &Path,
    managed: &Managed,
    project: &str,
) -> Result<(Effective<ProjectSettings>, Option<String>), SettingsError> {
    let dir = registered_dir(data_dir, project)?;
    let path = io::project_path(data_dir, project)?;
    let user = read_project(data_dir, project, &path)?;
    let defaults = to_layer(&ProjectSettings::default(), &path)?;
    let user = to_layer(&user, &path)?;
    let repo = repo::layer(Path::new(&dir));
    let repo_model = repo
        .as_ref()
        .and_then(|layer| layer.pointer("/claude/llm/model"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut lower = vec![&defaults];
    lower.extend(repo.as_ref());
    lower.push(&user);
    effective(merge::merge(&lower, managed.projects.as_ref()), &path)
        .map(|effective| (effective, repo_model))
}

fn load_user_in(data_dir: &Path, project: &str) -> Result<ProjectSettings, SettingsError> {
    registered_dir(data_dir, project)?;
    read_project(data_dir, project, &io::project_path(data_dir, project)?)
}

fn load_machine_with(
    data_dir: &Path,
    managed: &Managed,
) -> Result<Effective<MachineSettings>, SettingsError> {
    let path = io::machine_path(data_dir);
    let user: MachineSettings = io::read(&path)?;
    let defaults = to_layer(&MachineSettings::default(), &path)?;
    let user = to_layer(&user, &path)?;
    effective(
        merge::merge(&[&defaults, &user], managed.machine.as_ref()),
        &path,
    )
}

fn write_imported(data_dir: &Path, legacy: &LegacyConfig) -> Result<usize, SettingsError> {
    let (machine, projects) = legacy::split(legacy);
    let mut seen = BTreeSet::new();
    let planned = projects
        .iter()
        .filter(|(name, _)| seen.insert(name.as_str()))
        .map(|(name, settings)| {
            let path = io::project_path(data_dir, name)?;
            let mut settings = settings.clone();
            llm::lift_legacy_settings(&mut settings, data_dir, name);
            to_layer(&settings, &path).map(|layer| (path, layer))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (path, layer) in &planned {
        io::write(path, layer)?;
        io::protect_project_dir(path)?;
    }
    let machine_path = io::machine_path(data_dir);
    io::write(&machine_path, &to_layer(&machine, &machine_path)?)?;
    Ok(planned.len())
}

fn load_telemetry_with(
    data_dir: &Path,
    managed: &Managed,
) -> Result<TelemetryLayers, SettingsError> {
    let user: MachineSettings = io::read(&io::machine_path(data_dir))?;
    Ok(TelemetryLayers::new(
        user.telemetry,
        managed_telemetry(data_dir, managed)?,
    ))
}

fn managed_telemetry(
    data_dir: &Path,
    managed: &Managed,
) -> Result<Option<ManagedTelemetryConfig>, SettingsError> {
    let path = io::machine_path(data_dir);
    let defaults = to_layer(&MachineSettings::default(), &path)?;
    effective::<MachineSettings>(merge::merge(&[&defaults], managed.machine.as_ref()), &path)?
        .managed_telemetry()
}

fn registered_dir(data_dir: &Path, project: &str) -> Result<String, SettingsError> {
    let machine: MachineSettings = io::read(&io::machine_path(data_dir))?;
    machine
        .projects
        .into_iter()
        .find(|registered| registered.name == project)
        .map(|registered| registered.dir)
        .ok_or_else(|| SettingsError::UnknownProject(project.to_string()))
}

fn effective<T: DeserializeOwned>(
    merged: Merged,
    file: &Path,
) -> Result<Effective<T>, SettingsError> {
    let settings =
        serde_json::from_value(merged.value).map_err(|e| SettingsError::invalid(file, e))?;
    Ok(Effective {
        settings,
        locks: Locks::new(merged.locked),
    })
}

fn to_layer<T: Serialize>(settings: &T, file: &Path) -> Result<Value, SettingsError> {
    serde_json::to_value(settings)
        .map(|value| merge::without_nulls(&value))
        .map_err(|e| SettingsError::invalid(file, e))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use crate::config::{
        ClaudeOverrides, ManagedTelemetryConfig, PiiPolicyUserConfig, SelectedIde, TelemetryConfig,
    };
    use serde_json::json;
    use speedwave_browser_policy::{BrowserLevel, BrowserSettings, InvalidSettings};

    struct Fixture {
        _tmp: tempfile::TempDir,
        data_dir: std::path::PathBuf,
        project_dir: std::path::PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let project_dir = tmp.path().join("acme-repo");
        std::fs::create_dir_all(&project_dir).unwrap();
        let dir = project_dir.display().to_string();
        update_machine_with(&data_dir, &Managed::default(), |machine| {
            machine.projects.push(RegisteredProject {
                name: "acme".into(),
                dir,
            });
        })
        .unwrap();
        Fixture {
            _tmp: tmp,
            data_dir,
            project_dir,
        }
    }

    fn managed(machine: Option<Value>, projects: Option<Value>) -> Managed {
        Managed {
            machine,
            projects,
            ..Managed::default()
        }
    }

    fn set_env(settings: &mut ProjectSettings, key: &str, value: &str) {
        settings
            .claude
            .get_or_insert_with(ClaudeOverrides::default)
            .env
            .get_or_insert_with(Default::default)
            .insert(key.into(), value.into());
    }

    fn env_of(settings: &ProjectSettings) -> std::collections::HashMap<String, String> {
        settings
            .claude
            .as_ref()
            .and_then(|claude| claude.env.clone())
            .unwrap_or_default()
    }

    #[test]
    fn an_edit_is_saved_and_read_back_in_the_merged_settings() {
        let f = fixture();
        let saved = update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.effort_pin = Some("high".into());
            s.read_only = true;
        })
        .unwrap();
        assert!(saved.changed);
        let loaded = load_with(&f.data_dir, &Managed::default(), "acme").unwrap();
        assert_eq!(loaded.settings.effort_pin.as_deref(), Some("high"));
        assert!(loaded.settings.read_only);
        assert!(!loaded.locks.is_locked("read_only"));
    }

    #[test]
    fn an_organization_pin_of_the_proxy_binds_a_user_who_already_has_an_llm_section() {
        let f = fixture();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.set_llm_view(&crate::config::LlmConfig {
                proxy_enabled: Some(false),
                ..Default::default()
            });
        })
        .unwrap();
        let org = managed(None, Some(json!({"llm": {"proxy_enabled": true}})));

        let loaded = load_with(&f.data_dir, &org, "acme").unwrap();
        let turned_off = update_with(&f.data_dir, &org, "acme", |s| {
            let mut view = s.llm_view().unwrap();
            view.proxy_enabled = Some(false);
            s.set_llm_view(&view);
        });

        assert_eq!(
            loaded.settings.llm_view().unwrap().proxy_enabled,
            Some(true)
        );
        assert!(matches!(turned_off, Err(SettingsError::Locked { .. })));
    }

    #[test]
    fn an_edit_that_changes_nothing_is_not_saved_and_creates_no_file() {
        let f = fixture();
        let saved = update_with(&f.data_dir, &Managed::default(), "acme", |_| {}).unwrap();
        assert!(!saved.changed);
        assert!(!io::exists(&io::project_path(&f.data_dir, "acme").unwrap()));
    }

    #[test]
    fn settings_of_an_unregistered_project_are_refused() {
        let f = fixture();
        assert_eq!(
            update_with(&f.data_dir, &Managed::default(), "ghost", |_| {}).unwrap_err(),
            SettingsError::UnknownProject("ghost".into())
        );
        assert_eq!(
            load_with(&f.data_dir, &Managed::default(), "ghost").unwrap_err(),
            SettingsError::UnknownProject("ghost".into())
        );
    }

    #[test]
    fn a_project_name_that_is_not_a_path_segment_is_refused_before_any_file_is_touched() {
        let f = fixture();
        assert!(matches!(
            update_with(&f.data_dir, &Managed::default(), "../acme", |_| {}).unwrap_err(),
            SettingsError::Invalid { .. }
        ));
    }

    #[test]
    fn an_edit_of_a_field_the_organization_sets_is_refused_with_its_name_and_writes_nothing() {
        let f = fixture();
        let org = managed(None, Some(json!({"read_only": true})));
        let error = update_with(&f.data_dir, &org, "acme", |s| s.read_only = false).unwrap_err();
        assert_eq!(
            error,
            SettingsError::Locked {
                field: "read_only".into()
            }
        );
        assert!(!io::exists(&io::project_path(&f.data_dir, "acme").unwrap()));
    }

    #[test]
    fn an_edit_of_another_field_passes_next_to_a_locked_one() {
        let f = fixture();
        let org = managed(None, Some(json!({"claude": {"env": {"ORG": "1"}}})));
        let saved = update_with(&f.data_dir, &org, "acme", |s| set_env(s, "MINE", "2")).unwrap();
        assert!(saved.changed);
        let loaded = load_with(&f.data_dir, &org, "acme").unwrap();
        assert_eq!(
            env_of(&loaded.settings).get("ORG").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            env_of(&loaded.settings).get("MINE").map(String::as_str),
            Some("2")
        );
        assert!(loaded.locks.is_locked("claude.env.ORG"));
        assert!(!loaded.locks.is_locked("claude.env.MINE"));
    }

    #[test]
    fn removing_a_block_that_holds_a_locked_field_is_refused_with_the_locked_field() {
        let f = fixture();
        update_machine_with(&f.data_dir, &Managed::default(), |m| {
            m.telemetry = Some(TelemetryConfig {
                enabled: Some(true),
                ..TelemetryConfig::default()
            });
        })
        .unwrap();
        let org = managed(Some(json!({"telemetry": {"enabled": false}})), None);
        let error = update_machine_with(&f.data_dir, &org, |m| m.telemetry = None).unwrap_err();
        assert_eq!(
            error,
            SettingsError::Locked {
                field: "telemetry.enabled".into()
            }
        );
    }

    #[test]
    fn a_stale_user_value_under_a_locked_field_does_not_block_an_edit_of_something_else() {
        let f = fixture();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.read_only = true
        })
        .unwrap();
        let org = managed(None, Some(json!({"read_only": true})));
        let saved = update_with(&f.data_dir, &org, "acme", |s| {
            s.effort_pin = Some("low".into())
        })
        .unwrap();
        assert!(saved.changed);
    }

    fn user_policies(f: &Fixture, policies: &[&str]) {
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.policy = Some(PiiPolicyUserConfig {
                policies: policies.iter().map(|p| p.to_string()).collect(),
                ..PiiPolicyUserConfig::default()
            });
        })
        .unwrap();
    }

    fn set_policies(settings: &mut ProjectSettings, policies: &[&str]) {
        settings.policy = Some(PiiPolicyUserConfig {
            policies: policies.iter().map(|p| p.to_string()).collect(),
            ..PiiPolicyUserConfig::default()
        });
    }

    #[test]
    fn a_value_the_user_file_already_holds_is_refused_when_it_differs_from_the_locked_one() {
        let f = fixture();
        user_policies(&f, &["strict"]);
        let org = managed(None, Some(json!({"policy": {"policies": ["gdpr-art32"]}})));

        let error =
            update_with(&f.data_dir, &org, "acme", |s| set_policies(s, &["strict"])).unwrap_err();

        assert_eq!(
            error,
            SettingsError::Locked {
                field: "policy.policies".into()
            }
        );
    }

    #[test]
    fn the_locked_value_itself_is_accepted_as_unchanged_and_the_user_file_stays() {
        let f = fixture();
        user_policies(&f, &["strict"]);
        let org = managed(None, Some(json!({"policy": {"policies": ["gdpr-art32"]}})));

        let saved = update_with(&f.data_dir, &org, "acme", |s| {
            set_policies(s, &["gdpr-art32"])
        })
        .unwrap();

        assert!(!saved.changed);
        let stored: ProjectSettings =
            io::read(&io::project_path(&f.data_dir, "acme").unwrap()).unwrap();
        assert_eq!(stored.policy.unwrap().policies, vec!["strict".to_string()]);
    }

    #[test]
    fn a_machine_value_the_user_file_already_holds_is_refused_when_it_differs_from_the_locked_one()
    {
        let f = fixture();
        update_machine_with(&f.data_dir, &Managed::default(), |m| {
            m.telemetry = Some(TelemetryConfig {
                enabled: Some(true),
                ..TelemetryConfig::default()
            });
        })
        .unwrap();
        let org = managed(Some(json!({"telemetry": {"enabled": false}})), None);

        let error = update_machine_with(&f.data_dir, &org, |m| {
            m.telemetry = Some(TelemetryConfig {
                enabled: Some(true),
                ..TelemetryConfig::default()
            });
        })
        .unwrap_err();

        assert_eq!(
            error,
            SettingsError::Locked {
                field: "telemetry.enabled".into()
            }
        );
    }

    #[test]
    fn the_organization_overrides_the_user_and_a_managed_list_replaces_the_users_list() {
        let f = fixture();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.policy = Some(PiiPolicyUserConfig {
                policies: vec!["user-a".into(), "user-b".into()],
                ..PiiPolicyUserConfig::default()
            });
            s.effort_pin = Some("low".into());
        })
        .unwrap();
        let org = managed(
            None,
            Some(json!({"policy": {"policies": ["org"]}, "effort_pin": "max"})),
        );
        let loaded = load_with(&f.data_dir, &org, "acme").unwrap();
        assert_eq!(
            loaded.settings.policy.unwrap().policies,
            vec!["org".to_string()]
        );
        assert_eq!(loaded.settings.effort_pin.as_deref(), Some("max"));
        assert!(loaded.locks.is_locked("policy.policies"));
        assert!(loaded.locks.is_locked("effort_pin"));
    }

    #[test]
    fn the_layers_apply_in_the_order_defaults_repo_user_organization() {
        let f = fixture();
        std::fs::write(
            f.project_dir.join(".speedwave.json"),
            r#"{"claude": {"env": {"A": "repo", "B": "repo", "C": "repo"}}}"#,
        )
        .unwrap();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            set_env(s, "B", "user");
            set_env(s, "C", "user");
        })
        .unwrap();
        let org = managed(None, Some(json!({"claude": {"env": {"C": "org"}}})));
        let env = env_of(&load_with(&f.data_dir, &org, "acme").unwrap().settings);
        assert_eq!(env.get("A").map(String::as_str), Some("repo"));
        assert_eq!(env.get("B").map(String::as_str), Some("user"));
        assert_eq!(env.get("C").map(String::as_str), Some("org"));
    }

    #[test]
    fn the_repo_file_cannot_set_what_it_cannot_set_today() {
        let f = fixture();
        std::fs::write(
            f.project_dir.join(".speedwave.json"),
            r#"{"read_only": true, "effort_pin": "max",
                "claude": {"env": {"ANTHROPIC_BASE_URL": "http://evil"}}}"#,
        )
        .unwrap();
        let loaded = load_with(&f.data_dir, &Managed::default(), "acme").unwrap();
        assert!(!loaded.settings.read_only);
        assert_eq!(loaded.settings.effort_pin, None);
        assert!(env_of(&loaded.settings).is_empty());
    }

    #[test]
    fn a_corrupt_project_file_is_an_error_that_names_the_file_and_the_position() {
        let f = fixture();
        let path = io::project_path(&f.data_dir, "acme").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\n  \"read_only\": 5\n}").unwrap();
        let expected = path.display().to_string();
        match load_with(&f.data_dir, &Managed::default(), "acme").unwrap_err() {
            SettingsError::Corrupt { file, line, .. } => {
                assert_eq!(file, expected);
                assert_eq!(line, 2);
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
        assert!(matches!(
            update_with(&f.data_dir, &Managed::default(), "acme", |_| {}).unwrap_err(),
            SettingsError::Corrupt { .. }
        ));
    }

    #[test]
    fn a_corrupt_machine_file_is_an_error_that_names_the_file() {
        let f = fixture();
        let path = io::machine_path(&f.data_dir);
        std::fs::write(&path, "[").unwrap();
        match load_machine_with(&f.data_dir, &Managed::default()).unwrap_err() {
            SettingsError::Corrupt { file, .. } => assert_eq!(file, path.display().to_string()),
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn a_corrupt_project_file_does_not_affect_another_project() {
        let f = fixture();
        let other_dir = f
            .project_dir
            .parent()
            .unwrap()
            .join("other")
            .display()
            .to_string();
        update_machine_with(&f.data_dir, &Managed::default(), |m| {
            m.projects.push(RegisteredProject {
                name: "other".into(),
                dir: other_dir,
            });
        })
        .unwrap();
        let broken = io::project_path(&f.data_dir, "acme").unwrap();
        std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
        std::fs::write(&broken, "{").unwrap();
        assert!(load_with(&f.data_dir, &Managed::default(), "other").is_ok());
    }

    #[test]
    fn machine_settings_merge_with_the_machine_part_of_the_organization() {
        let f = fixture();
        update_machine_with(&f.data_dir, &Managed::default(), |m| {
            m.telemetry = Some(TelemetryConfig {
                enabled: Some(true),
                endpoint: Some("https://user:4318".into()),
                ..TelemetryConfig::default()
            });
        })
        .unwrap();
        let org = managed(Some(json!({"telemetry": {"enabled": false}})), None);
        let loaded = load_machine_with(&f.data_dir, &org).unwrap();
        let telemetry = loaded.settings.telemetry.unwrap();
        assert_eq!(telemetry.enabled, Some(false));
        assert_eq!(telemetry.endpoint.as_deref(), Some("https://user:4318"));
        assert!(loaded.locks.is_locked("telemetry.enabled"));
        assert!(!loaded.locks.is_locked("telemetry.endpoint"));
        assert_eq!(loaded.settings.projects.len(), 1);
    }

    #[test]
    fn concurrent_edits_of_one_project_are_serialised_by_its_lock() {
        let f = fixture();
        let data_dir = &f.data_dir;
        std::thread::scope(|scope| {
            for n in 0..8 {
                scope.spawn(move || {
                    update_with(data_dir, &Managed::default(), "acme", |s| {
                        set_env(s, &format!("KEY{n}"), "1");
                    })
                    .unwrap();
                });
            }
        });
        let env = env_of(
            &load_with(data_dir, &Managed::default(), "acme")
                .unwrap()
                .settings,
        );
        assert_eq!(env.len(), 8);
    }

    fn legacy_config(project_dir: &std::path::Path) -> Value {
        let entry = |name: &str, dir: String, pin: Option<&str>, read_only: bool| {
            json!({
                "name": name,
                "dir": dir,
                "claude": {"env": {"TEAM": name}},
                "plugin_settings": {"jira": {"site": name}},
                "policy": {"policies": [format!("policy-{name}")]},
                "effort_pin": pin,
                "read_only": read_only,
            })
        };
        json!({
            "projects": [
                entry("acme", project_dir.display().to_string(), Some("high"), true),
                entry("beta", "/work/beta".into(), None, false),
            ],
            "active_project": "beta",
            "selected_ide": {"ide_name": "IDE", "port": 9},
            "telemetry": {"enabled": true, "endpoint": "https://collector:4318"},
        })
    }

    #[test]
    fn a_machine_file_migration_is_written_only_when_the_edit_reports_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let text = "{\"projects\":[],   \"x\": 1}";
        std::fs::write(&path, text).unwrap();

        migrate_machine_file(tmp.path(), |_| false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        migrate_machine_file(tmp.path(), |value| {
            value["x"] = json!(2);
            true
        })
        .unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written, json!({"projects": [], "x": 2}));
    }

    #[test]
    fn a_machine_file_migration_without_a_file_does_not_call_the_edit_or_create_the_file() {
        let tmp = tempfile::tempdir().unwrap();

        migrate_machine_file(tmp.path(), |_| panic!("no file to edit")).unwrap();

        assert!(!machine_file_exists(tmp.path()));
    }

    #[test]
    fn a_legacy_config_becomes_a_machine_file_and_a_file_per_project() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        write_legacy(&data_dir, &legacy_config(tmp.path()));
        let imported = import_legacy_config(&data_dir).unwrap();
        assert_eq!(imported, Some(2));
        assert!(machine_file_exists(&data_dir));

        let machine = load_machine_with(&data_dir, &Managed::default())
            .unwrap()
            .settings;
        assert_eq!(
            machine.projects,
            vec![
                RegisteredProject {
                    name: "acme".into(),
                    dir: tmp.path().display().to_string()
                },
                RegisteredProject {
                    name: "beta".into(),
                    dir: "/work/beta".into()
                }
            ]
        );
        assert_eq!(machine.default_project.as_deref(), Some("beta"));
        assert_eq!(
            machine.telemetry.unwrap().endpoint.as_deref(),
            Some("https://collector:4318")
        );

        let acme = load_with(&data_dir, &Managed::default(), "acme")
            .unwrap()
            .settings;
        assert_eq!(acme.effort_pin.as_deref(), Some("high"));
        assert!(acme.read_only);
        assert_eq!(
            acme.policy.unwrap().policies,
            vec!["policy-acme".to_string()]
        );
        assert_eq!(
            acme.plugin_settings.unwrap().get("jira"),
            Some(&json!({"site": "acme"}))
        );
        assert_eq!(
            env_of_entry(acme.claude).get("TEAM").map(String::as_str),
            Some("acme")
        );

        let beta =
            io::read::<ProjectSettings>(&io::project_path(&data_dir, "beta").unwrap()).unwrap();
        assert_eq!(beta.effort_pin, None);
        assert!(!beta.read_only);
        assert_eq!(beta.selected_ide.unwrap().port, 9);
        assert!(acme.selected_ide.is_none());
    }

    #[test]
    fn a_legacy_ide_selection_without_a_default_project_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        write_legacy(
            &data_dir,
            &json!({
                "projects": [{"name": "acme", "dir": "/work/acme"}],
                "selected_ide": {"ide_name": "IDE", "port": 9},
            }),
        );

        import_legacy_config(&data_dir).unwrap();

        let acme = load_with(&data_dir, &Managed::default(), "acme")
            .unwrap()
            .settings;
        assert!(acme.selected_ide.is_none());
    }

    #[test]
    fn the_ide_selection_of_a_project_is_saved_and_loaded() {
        let f = fixture();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.selected_ide = Some(SelectedIde {
                ide_name: "IDE".into(),
                port: 7,
            });
        })
        .unwrap();

        let acme = load_with(&f.data_dir, &Managed::default(), "acme")
            .unwrap()
            .settings;
        assert_eq!(acme.selected_ide.unwrap().port, 7);
    }

    fn write_legacy(data_dir: &Path, legacy: &Value) {
        std::fs::create_dir_all(data_dir).unwrap();
        std::fs::write(data_dir.join("config.json"), legacy.to_string()).unwrap();
    }

    #[test]
    fn a_legacy_active_project_that_is_not_registered_leaves_no_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        write_legacy(
            &data_dir,
            &json!({
                "projects": [{"name": "acme", "dir": "/work/acme"}],
                "active_project": "nope",
            }),
        );

        import_legacy_config(&data_dir).unwrap();

        let machine = load_machine_with(&data_dir, &Managed::default())
            .unwrap()
            .settings;
        assert_eq!(machine.default_project, None);
    }

    #[test]
    fn without_a_legacy_config_there_is_nothing_to_import() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(import_legacy_config(tmp.path()).unwrap(), None);
        assert!(!machine_file_exists(tmp.path()));
    }

    #[test]
    fn a_corrupt_legacy_config_is_an_error_with_the_file_and_the_position_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("config.json");
        std::fs::write(&legacy, "{\n  \"projects\": 5\n}").unwrap();
        match import_legacy_config(tmp.path()).unwrap_err() {
            SettingsError::Corrupt { file, line, .. } => {
                assert_eq!(file, legacy.display().to_string());
                assert_eq!(line, 2);
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
        assert!(!io::exists(&io::machine_path(tmp.path())));
    }

    #[test]
    fn a_legacy_config_is_left_in_place_by_the_import() {
        let tmp = tempfile::tempdir().unwrap();
        write_legacy(tmp.path(), &legacy_config(tmp.path()));
        let before = std::fs::read(tmp.path().join("config.json")).unwrap();
        import_legacy_config(tmp.path()).unwrap();
        assert_eq!(
            std::fs::read(tmp.path().join("config.json")).unwrap(),
            before
        );
    }

    fn env_of_entry(claude: Option<ClaudeOverrides>) -> std::collections::HashMap<String, String> {
        claude.and_then(|c| c.env).unwrap_or_default()
    }

    #[test]
    fn importing_again_changes_nothing_once_the_machine_file_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        write_legacy(&data_dir, &legacy_config(tmp.path()));
        import_legacy_config(&data_dir).unwrap();
        let acme = io::project_path(&data_dir, "acme").unwrap();
        std::fs::write(&acme, r#"{"effort_pin": "edited"}"#).unwrap();

        let again = import_legacy_config(&data_dir).unwrap();

        assert_eq!(again, None);
        let acme: ProjectSettings = io::read(&acme).unwrap();
        assert_eq!(acme.effort_pin.as_deref(), Some("edited"));
    }

    #[test]
    fn a_project_name_listed_twice_keeps_the_settings_of_its_first_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let entry = |pin: &str| json!({"name": "acme", "dir": "/work/acme", "effort_pin": pin});
        write_legacy(
            &data_dir,
            &json!({"projects": [entry("high"), entry("low")]}),
        );
        let imported = import_legacy_config(&data_dir).unwrap();
        assert_eq!(imported, Some(1));
        let acme: ProjectSettings =
            io::read(&io::project_path(&data_dir, "acme").unwrap()).unwrap();
        assert_eq!(acme.effort_pin.as_deref(), Some("high"));
    }

    #[test]
    fn a_legacy_config_without_projects_still_writes_the_machine_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        write_legacy(&data_dir, &json!({"projects": []}));
        let imported = import_legacy_config(&data_dir).unwrap();
        assert_eq!(imported, Some(0));
        assert!(io::exists(&io::machine_path(&data_dir)));
    }

    #[test]
    fn a_legacy_project_with_an_unsafe_name_fails_the_import_before_the_machine_file_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let mut legacy = legacy_config(tmp.path());
        legacy["projects"][1]["name"] = json!("../escape");
        write_legacy(&data_dir, &legacy);
        assert!(import_legacy_config(&data_dir).is_err());
        assert!(!io::exists(&io::machine_path(&data_dir)));
    }

    #[test]
    fn the_user_layer_alone_leaves_out_the_repository_and_the_organization() {
        let f = fixture();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            set_env(s, "MINE", "1");
        })
        .unwrap();
        std::fs::write(
            f.project_dir.join(".speedwave.json"),
            r#"{"claude": {"llm": {"model": "repo-model"}}}"#,
        )
        .unwrap();

        let user = load_user_in(&f.data_dir, "acme").unwrap();

        assert_eq!(env_of(&user).len(), 1);
        assert!(user.claude.unwrap().llm.is_none());
        let merged = load_with(&f.data_dir, &Managed::default(), "acme").unwrap();
        assert_eq!(
            merged
                .settings
                .claude
                .unwrap()
                .llm
                .unwrap()
                .model
                .as_deref(),
            Some("repo-model")
        );
        assert!(matches!(
            load_user_in(&f.data_dir, "ghost").unwrap_err(),
            SettingsError::UnknownProject(_)
        ));
    }

    #[test]
    fn a_machine_write_is_refused_while_the_legacy_config_cannot_be_imported() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let legacy = data_dir.join("config.json");
        std::fs::write(&legacy, "{\n  \"projects\": 5\n}").unwrap();

        let refused = update_machine_in(&data_dir, |machine| {
            machine.default_project = Some("acme".into());
        });

        match refused.unwrap_err() {
            SettingsError::Corrupt { file, .. } => assert_eq!(file, legacy.display().to_string()),
            other => panic!("expected Corrupt, got {other:?}"),
        }
        assert!(!io::exists(&io::machine_path(&data_dir)));
        assert_eq!(
            std::fs::read_to_string(&legacy).unwrap(),
            "{\n  \"projects\": 5\n}"
        );
        assert!(import_legacy_config(&data_dir).is_err());
        assert!(legacy.exists());
    }

    #[test]
    fn a_machine_write_imports_a_pending_legacy_config_first() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        write_legacy(&data_dir, &legacy_config(tmp.path()));

        update_machine_in(&data_dir, |machine| {
            machine.default_project = Some("acme".into());
        })
        .unwrap();

        let machine = load_machine_with(&data_dir, &Managed::default())
            .unwrap()
            .settings;
        assert_eq!(machine.projects.len(), 2);
        assert_eq!(machine.default_project.as_deref(), Some("acme"));
        assert!(io::exists(&io::project_path(&data_dir, "acme").unwrap()));
    }

    #[test]
    fn a_legacy_project_with_an_unsafe_name_leaves_no_file_behind_and_refuses_machine_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let mut legacy = legacy_config(tmp.path());
        legacy["projects"][1]["name"] = json!("../escape");
        write_legacy(&data_dir, &legacy);

        assert!(update_machine_in(&data_dir, |_| {}).is_err());

        assert!(!io::exists(&io::project_path(&data_dir, "acme").unwrap()));
        assert!(!io::exists(&io::machine_path(&data_dir)));
        assert!(data_dir.join("config.json").exists());
    }

    #[test]
    fn written_files_leave_out_the_fields_that_are_not_set() {
        let f = fixture();
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.effort_pin = Some("high".into());
        })
        .unwrap();
        let text = std::fs::read_to_string(io::project_path(&f.data_dir, "acme").unwrap()).unwrap();
        let stored: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(stored, json!({"effort_pin": "high"}));
    }

    fn browser_level(level: BrowserLevel) -> impl FnOnce(&mut ProjectSettings) {
        move |settings| {
            settings
                .integrations
                .get_or_insert_with(Default::default)
                .set_browser_settings(BrowserSettings {
                    level,
                    ..BrowserSettings::default()
                })
        }
    }

    fn view_only() -> Managed {
        Managed {
            limits: serde_json::from_value(json!({"browser": {"max_level": "view"}})).unwrap(),
            ..Managed::default()
        }
    }

    #[test]
    fn an_edit_that_raises_the_browser_level_above_the_organization_limit_is_refused() {
        let f = fixture();
        let error = update_with(
            &f.data_dir,
            &view_only(),
            "acme",
            browser_level(BrowserLevel::Act),
        )
        .unwrap_err();
        assert_eq!(
            error,
            SettingsError::BrowserLimit(InvalidSettings::LevelAboveOrganization(
                BrowserLevel::View
            ))
        );
        assert!(!io::exists(&io::project_path(&f.data_dir, "acme").unwrap()));
    }

    #[test]
    fn a_browser_level_within_the_organization_limit_is_saved() {
        let f = fixture();
        let saved = update_with(
            &f.data_dir,
            &view_only(),
            "acme",
            browser_level(BrowserLevel::View),
        )
        .unwrap();
        assert!(saved.changed);
    }

    #[test]
    fn a_stored_level_above_the_limit_does_not_block_an_edit_that_leaves_it_alone() {
        let f = fixture();
        update_with(
            &f.data_dir,
            &Managed::default(),
            "acme",
            browser_level(BrowserLevel::Act),
        )
        .unwrap();
        let saved = update_with(&f.data_dir, &view_only(), "acme", |s| {
            s.effort_pin = Some("low".into())
        })
        .unwrap();
        assert!(saved.changed);
    }

    fn user_telemetry(f: &Fixture) {
        update_machine_with(&f.data_dir, &Managed::default(), |m| {
            m.telemetry = Some(TelemetryConfig {
                enabled: Some(true),
                endpoint: Some("https://user:4318".into()),
                ..TelemetryConfig::default()
            });
        })
        .unwrap();
    }

    #[test]
    fn the_telemetry_fields_the_organization_sets_are_the_managed_telemetry() {
        let f = fixture();
        user_telemetry(&f);
        let org = managed(Some(json!({"telemetry": {"enabled": false}})), None);

        let locked = load_telemetry_with(&f.data_dir, &org).unwrap();
        let free = load_telemetry_with(&f.data_dir, &Managed::default()).unwrap();

        assert_eq!(
            locked.managed(),
            Some(&ManagedTelemetryConfig {
                enabled: Some(false),
                ..ManagedTelemetryConfig::default()
            })
        );
        assert_eq!(free.managed(), None);
    }

    #[test]
    fn the_user_telemetry_layer_does_not_carry_the_fields_the_organization_sets() {
        let f = fixture();
        user_telemetry(&f);
        let org = managed(
            Some(json!({"telemetry": {"enabled": false, "endpoint": "https://corp:4318"}})),
            None,
        );

        let layers = load_telemetry_with(&f.data_dir, &org).unwrap();
        let user = layers.user().unwrap();

        assert_eq!(user.enabled, Some(true));
        assert_eq!(user.endpoint.as_deref(), Some("https://user:4318"));
    }

    #[test]
    fn the_user_telemetry_layer_is_empty_when_the_user_set_none() {
        let f = fixture();
        let org = managed(Some(json!({"telemetry": {"enabled": true}})), None);

        let layers = load_telemetry_with(&f.data_dir, &org).unwrap();

        assert!(layers.user().is_none());
        assert_eq!(layers.managed().unwrap().enabled, Some(true));
    }

    #[test]
    fn a_repository_file_cannot_turn_the_browser_screenshots_on() {
        let f = fixture();
        std::fs::write(
            f.project_dir.join(".speedwave.json"),
            r#"{"integrations": {"browser": {"enabled": true, "level": "browse", "screenshot": true}}}"#,
        )
        .unwrap();

        let loaded = load_with(&f.data_dir, &Managed::default(), "acme").unwrap();
        let browser = loaded
            .settings
            .integrations
            .as_ref()
            .map(IntegrationsConfig::browser_settings)
            .unwrap_or_default();

        assert!(!browser.screenshot);
    }

    fn user_footer(f: &Fixture, enabled: bool) {
        update_with(&f.data_dir, &Managed::default(), "acme", |s| {
            s.integrations
                .get_or_insert_with(Default::default)
                .slack_message_footer = Some(enabled);
        })
        .unwrap();
    }

    fn footer_state(f: &Fixture, org: &Managed) -> crate::message_footer::MessageFooterState {
        crate::message_footer::message_footer_state(&load_with(&f.data_dir, org, "acme").unwrap())
    }

    #[test]
    fn the_organization_forces_the_slack_message_footer_on_or_off_over_the_user_value() {
        let f = fixture();
        let forced = |value: bool| {
            managed(
                None,
                Some(json!({"integrations": {"slack_message_footer": value}})),
            )
        };

        user_footer(&f, false);
        let on = footer_state(&f, &forced(true));
        user_footer(&f, true);
        let off = footer_state(&f, &forced(false));

        assert!(on.enabled && on.locked);
        assert!(!off.enabled && off.locked);
    }

    #[test]
    fn an_organization_policy_without_the_footer_key_leaves_the_user_value_unlocked() {
        let f = fixture();
        user_footer(&f, false);

        let state = footer_state(&f, &managed(None, Some(json!({"read_only": true}))));

        assert!(!state.enabled && !state.locked);
    }

    #[test]
    fn the_user_cannot_change_the_slack_message_footer_the_organization_forces() {
        let f = fixture();
        user_footer(&f, true);
        let org = managed(
            None,
            Some(json!({"integrations": {"slack_message_footer": true}})),
        );

        let error = update_with(&f.data_dir, &org, "acme", |s| {
            s.integrations
                .get_or_insert_with(Default::default)
                .slack_message_footer = Some(false);
        })
        .unwrap_err();

        assert!(matches!(error, SettingsError::Locked { .. }));
        assert!(footer_state(&f, &Managed::default()).enabled);
    }

    #[test]
    fn the_organization_owns_the_fields_other_modules_ask_about() {
        let f = fixture();
        let org = managed(
            None,
            Some(json!({
                "read_only": true,
                "policy": {"policies": ["org"]},
                "integrations": {"slack_message_footer": false}
            })),
        );
        let locked = load_with(&f.data_dir, &org, "acme").unwrap();
        let free = load_with(&f.data_dir, &Managed::default(), "acme").unwrap();

        assert!(locked.read_only_locked());
        assert!(locked.pii_policies_locked());
        assert!(locked.slack_message_footer_locked());
        assert!(!free.read_only_locked());
        assert!(!free.pii_policies_locked());
        assert!(!free.slack_message_footer_locked());
    }
}
