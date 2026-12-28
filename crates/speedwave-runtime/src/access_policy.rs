use crate::settings::{Effective, ProjectSettings, SettingsError};
use speedwave_access_policy::{AccessMode, AccessPolicy};
use std::path::{Path, PathBuf};

pub(crate) fn access_config_path_in(data_dir: &Path, project: &str) -> PathBuf {
    crate::pii_policy::policy_config_dir_in(data_dir, project).join("access.json")
}

pub(crate) fn access_config_content(access: &AccessPolicy) -> anyhow::Result<String> {
    speedwave_access_policy::to_access_file(access)
        .map_err(|e| anyhow::anyhow!("invalid access policy: {e}"))
}

pub(crate) fn write_access_config_in(
    data_dir: &Path,
    project: &str,
    content: &str,
) -> anyhow::Result<()> {
    let path = access_config_path_in(data_dir, project);
    speedwave_fs::ensure_owner_only_dir(&crate::pii_policy::policy_config_dir_in(
        data_dir, project,
    ))?;
    speedwave_fs::write_restricted_file_atomic_if_changed(&path, content)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOnlyState {
    pub enabled: bool,
    pub locked: bool,
}

/// Read-only state of a project.
pub fn read_only_state(settings: &Effective<ProjectSettings>) -> ReadOnlyState {
    ReadOnlyState {
        enabled: settings.settings.read_only,
        locked: settings.read_only_locked(),
    }
}

/// Sets the project-wide read-only switch.
pub fn set_read_only(project: &str, enabled: bool) -> Result<(), String> {
    set_read_only_in(crate::consts::data_dir(), project, enabled)
}

fn set_read_only_in(data_dir: &Path, project: &str, enabled: bool) -> Result<(), String> {
    crate::settings::update_in(data_dir, project, |settings| settings.read_only = enabled)
        .map(|_| ())
        .map_err(|e| match e {
            SettingsError::Locked { .. } => {
                "Read-only mode is set by your organization and cannot be changed here.".to_string()
            }
            other => other.to_string(),
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrationAccessState {
    pub mode: AccessMode,
    pub global: ReadOnlyState,
}

/// Access state of one integration.
pub fn integration_access_state(
    settings: &Effective<ProjectSettings>,
    key: &str,
) -> IntegrationAccessState {
    let mode = settings
        .settings
        .integrations
        .as_ref()
        .map_or(AccessMode::Full, |i| i.access_of(key));
    IntegrationAccessState {
        mode,
        global: read_only_state(settings),
    }
}

/// Stores the access mode of one integration.
pub fn set_integration_access(
    project: &str,
    key: &str,
    mode: AccessMode,
    is_known_plugin: impl Fn(&str) -> bool,
) -> Result<(), String> {
    set_integration_access_in(
        crate::consts::data_dir(),
        project,
        key,
        mode,
        is_known_plugin,
    )
}

fn set_integration_access_in(
    data_dir: &Path,
    project: &str,
    key: &str,
    mode: AccessMode,
    is_known_plugin: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let known = crate::consts::find_mcp_service(key).is_some()
        || crate::consts::TOGGLEABLE_OS_SERVICES
            .iter()
            .any(|svc| svc.config_key == key)
        || is_known_plugin(key);
    if !known {
        return Err(format!("unknown integration: {key}"));
    }
    crate::settings::update_in(data_dir, project, |settings| {
        settings
            .integrations
            .get_or_insert_with(Default::default)
            .set_access(key, mode);
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    fn read_only_policy() -> AccessPolicy {
        AccessPolicy {
            default: AccessMode::Full,
            services: [("slack".to_string(), AccessMode::ReadOnly)].into(),
        }
    }

    #[test]
    fn access_file_carries_the_composed_policy() {
        let tmp = tempfile::tempdir().unwrap();
        write_access_config_in(
            tmp.path(),
            "proj",
            &access_config_content(&read_only_policy()).unwrap(),
        )
        .unwrap();
        let json = std::fs::read_to_string(access_config_path_in(tmp.path(), "proj")).unwrap();
        assert_eq!(
            json,
            speedwave_access_policy::to_access_file(&read_only_policy()).unwrap()
        );
    }

    #[test]
    fn access_file_sits_next_to_policy_json() {
        assert_eq!(
            access_config_path_in(Path::new("/d"), "proj").parent(),
            crate::pii_policy::policy_config_path_in(Path::new("/d"), "proj").parent()
        );
    }

    #[test]
    fn an_access_file_is_written_while_every_service_is_full() {
        let tmp = tempfile::tempdir().unwrap();
        write_access_config_in(
            tmp.path(),
            "proj",
            &access_config_content(&AccessPolicy::default()).unwrap(),
        )
        .unwrap();
        let json = std::fs::read_to_string(access_config_path_in(tmp.path(), "proj")).unwrap();
        assert_eq!(
            json,
            speedwave_access_policy::to_access_file(&AccessPolicy::default()).unwrap()
        );
    }

    #[test]
    fn a_read_only_access_file_is_replaced_when_every_service_is_full_again() {
        let tmp = tempfile::tempdir().unwrap();
        write_access_config_in(
            tmp.path(),
            "proj",
            &access_config_content(&read_only_policy()).unwrap(),
        )
        .unwrap();
        write_access_config_in(
            tmp.path(),
            "proj",
            &access_config_content(&AccessPolicy::default()).unwrap(),
        )
        .unwrap();
        let json = std::fs::read_to_string(access_config_path_in(tmp.path(), "proj")).unwrap();
        assert_eq!(
            json,
            speedwave_access_policy::to_access_file(&AccessPolicy::default()).unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn access_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        write_access_config_in(
            tmp.path(),
            "proj",
            &access_config_content(&read_only_policy()).unwrap(),
        )
        .unwrap();
        let mode = std::fs::metadata(access_config_path_in(tmp.path(), "proj"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    fn registered(data_dir: &Path, read_only: bool) {
        crate::settings::update_machine_in(data_dir, |machine| {
            machine.projects.push(crate::settings::RegisteredProject {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
            });
        })
        .unwrap();
        crate::settings::update_in(data_dir, "proj", |settings| settings.read_only = read_only)
            .unwrap();
    }

    fn loaded(data_dir: &Path) -> Effective<ProjectSettings> {
        crate::settings::load_in(data_dir, "proj").unwrap()
    }

    #[test]
    fn state_is_off_and_unlocked_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        assert_eq!(
            read_only_state(&loaded(tmp.path())),
            ReadOnlyState {
                enabled: false,
                locked: false
            }
        );
    }

    #[test]
    fn state_follows_the_project_switch() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), true);
        assert_eq!(
            read_only_state(&loaded(tmp.path())),
            ReadOnlyState {
                enabled: true,
                locked: false
            }
        );
    }

    #[test]
    fn set_read_only_stores_the_switch() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        set_read_only_in(tmp.path(), "proj", true).unwrap();
        assert!(loaded(tmp.path()).settings.read_only);
        set_read_only_in(tmp.path(), "proj", false).unwrap();
        assert!(!loaded(tmp.path()).settings.read_only);
    }

    #[test]
    fn set_read_only_fails_for_an_unknown_project() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        let err = set_read_only_in(tmp.path(), "other", true).unwrap_err();
        assert!(err.contains("other"));
    }

    #[test]
    fn integration_state_is_full_and_unlocked_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        let state = integration_access_state(&loaded(tmp.path()), "slack");
        assert_eq!(state.mode, AccessMode::Full);
        assert!(!state.global.enabled);
    }

    #[test]
    fn set_integration_access_stores_the_mode_per_integration() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        let set = |key: &str, mode| {
            set_integration_access_in(tmp.path(), "proj", key, mode, |_| false).unwrap()
        };
        set("slack", AccessMode::ReadOnly);
        set("mail", AccessMode::ReadOnly);
        let state = |key: &str| integration_access_state(&loaded(tmp.path()), key).mode;
        assert_eq!(state("slack"), AccessMode::ReadOnly);
        assert_eq!(state("mail"), AccessMode::ReadOnly);
        assert_eq!(state("redmine"), AccessMode::Full);
        set("slack", AccessMode::Full);
        assert_eq!(state("slack"), AccessMode::Full);
    }

    #[test]
    fn set_integration_access_accepts_an_installed_plugin_only() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        let is_plugin = |key: &str| key == "my-plugin";
        set_integration_access_in(
            tmp.path(),
            "proj",
            "my-plugin",
            AccessMode::ReadOnly,
            is_plugin,
        )
        .unwrap();
        let err =
            set_integration_access_in(tmp.path(), "proj", "typo", AccessMode::ReadOnly, is_plugin)
                .unwrap_err();
        assert!(err.contains("typo"));
        assert_eq!(
            integration_access_state(&loaded(tmp.path()), "my-plugin").mode,
            AccessMode::ReadOnly
        );
    }

    #[test]
    fn set_integration_access_fails_for_an_unknown_project() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), false);
        let err =
            set_integration_access_in(tmp.path(), "other", "slack", AccessMode::ReadOnly, |_| {
                false
            })
            .unwrap_err();
        assert!(err.contains("other"));
    }

    #[test]
    fn a_stored_integration_mode_survives_the_project_wide_mode_and_composes_to_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path(), true);
        set_integration_access_in(tmp.path(), "proj", "slack", AccessMode::ReadOnly, |_| false)
            .unwrap();
        let state = integration_access_state(&loaded(tmp.path()), "slack");
        assert_eq!(state.mode, AccessMode::ReadOnly);
        assert!(state.global.enabled);
    }
}
