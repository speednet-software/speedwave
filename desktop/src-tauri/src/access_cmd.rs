use crate::types::check_project;
use serde::Serialize;
use speedwave_access_policy::AccessMode;
use speedwave_runtime::api::access_policy::{
    integration_access_state, read_only_state, set_integration_access, set_read_only,
};
use speedwave_runtime::api::settings::{self, Effective, ProjectSettings};

#[derive(Serialize, Debug, PartialEq)]
pub struct AccessSettingsView {
    read_only: bool,
    read_only_locked: bool,
}

#[tauri::command]
pub fn get_access_settings(project: String) -> Result<AccessSettingsView, String> {
    check_project(&project)?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    Ok(view_of(&loaded))
}

#[tauri::command]
pub fn set_read_only_mode(project: String, enabled: bool) -> Result<AccessSettingsView, String> {
    check_project(&project)?;
    log::info!("setting read-only mode project={project} enabled={enabled}");
    set_read_only(&project, enabled)?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    Ok(view_of(&loaded))
}

#[derive(Serialize, Debug, PartialEq)]
pub struct IntegrationAccessView {
    mode: AccessMode,
    global_read_only: bool,
    global_locked: bool,
}

#[tauri::command]
pub fn get_integration_access(
    project: String,
    service: String,
) -> Result<IntegrationAccessView, String> {
    check_project(&project)?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    Ok(integration_view_of(&loaded, &service))
}

#[tauri::command]
pub fn set_integration_access_mode(
    project: String,
    service: String,
    mode: AccessMode,
) -> Result<IntegrationAccessView, String> {
    check_project(&project)?;
    log::info!("setting integration access mode project={project} service={service} mode={mode:?}");
    set_integration_access(&project, &service, mode, is_installed_plugin)?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    Ok(integration_view_of(&loaded, &service))
}

fn is_installed_plugin(key: &str) -> bool {
    speedwave_runtime::api::plugin::list_installed_plugins()
        .unwrap_or_default()
        .iter()
        .any(|manifest| manifest.config_key() == key)
}

fn integration_view_of(
    loaded: &Effective<ProjectSettings>,
    service: &str,
) -> IntegrationAccessView {
    let state = integration_access_state(loaded, service);
    IntegrationAccessView {
        mode: state.mode,
        global_read_only: state.global.enabled,
        global_locked: state.global.locked,
    }
}

fn view_of(loaded: &Effective<ProjectSettings>) -> AccessSettingsView {
    let state = read_only_state(loaded);
    AccessSettingsView {
        read_only: state.enabled,
        read_only_locked: state.locked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_runtime::api::config::IntegrationsConfig;

    fn effective(read_only: bool, slack: Option<AccessMode>) -> Effective<ProjectSettings> {
        let mut integrations = IntegrationsConfig::default();
        if let Some(mode) = slack {
            integrations.set_access("slack", mode);
        }
        Effective {
            settings: ProjectSettings {
                read_only,
                integrations: slack.map(|_| integrations),
                ..Default::default()
            },
            locks: settings::Locks::default(),
        }
    }

    #[test]
    fn view_is_off_and_unlocked_by_default() {
        assert_eq!(
            view_of(&effective(false, None)),
            AccessSettingsView {
                read_only: false,
                read_only_locked: false
            }
        );
    }

    #[test]
    fn view_shows_the_stored_switch() {
        assert!(view_of(&effective(true, None)).read_only);
    }

    #[test]
    fn get_rejects_an_invalid_project_name() {
        assert!(get_access_settings("../x".to_string()).is_err());
    }

    #[test]
    fn set_rejects_an_invalid_project_name() {
        assert!(set_read_only_mode("../x".to_string(), true).is_err());
    }

    #[test]
    fn integration_view_shows_the_stored_mode() {
        let loaded = effective(false, Some(AccessMode::ReadOnly));
        assert_eq!(
            integration_view_of(&loaded, "slack"),
            IntegrationAccessView {
                mode: AccessMode::ReadOnly,
                global_read_only: false,
                global_locked: false
            }
        );
        assert_eq!(
            integration_view_of(&loaded, "redmine").mode,
            AccessMode::Full
        );
    }

    #[test]
    fn integration_view_carries_the_project_wide_mode() {
        let own = integration_view_of(&effective(true, None), "slack");
        assert!(own.global_read_only);
        assert!(!own.global_locked);
    }

    #[test]
    fn integration_commands_reject_an_invalid_project_name() {
        assert!(get_integration_access("../x".to_string(), "slack".to_string()).is_err());
        assert!(set_integration_access_mode(
            "../x".to_string(),
            "slack".to_string(),
            AccessMode::ReadOnly
        )
        .is_err());
    }

    #[test]
    fn integration_view_matches_ts_mirror() {
        use crate::ts_mirror::{rust_fields, serde_names, ts_interface_fields, ts_union_members};
        let ts = include_str!("../../src/src/app/models/access.ts");
        let sample = IntegrationAccessView {
            mode: AccessMode::Full,
            global_read_only: false,
            global_locked: false,
        };
        assert_eq!(
            rust_fields(&sample),
            ts_interface_fields(ts, "IntegrationAccessView")
        );
        assert_eq!(
            serde_names(&[AccessMode::Full, AccessMode::ReadOnly]),
            ts_union_members(ts, "AccessMode")
        );
    }

    #[test]
    fn view_matches_ts_mirror() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/access.ts");
        let sample = AccessSettingsView {
            read_only: true,
            read_only_locked: false,
        };
        assert_eq!(
            rust_fields(&sample),
            ts_interface_fields(ts, "AccessSettingsView")
        );
    }
}
