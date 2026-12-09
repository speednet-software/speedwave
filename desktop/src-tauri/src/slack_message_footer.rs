use crate::integrations_cmd::{is_service_configured_in, restage_container_secrets_now};
use crate::oauth_flow;
use crate::types::check_project;
use serde::Serialize;
use speedwave_runtime::api::config::{self, SpeedwaveUserConfig};
use speedwave_runtime::api::consts;
use speedwave_runtime::api::managed_config::{self, ManagedConfig};
use speedwave_runtime::api::message_footer::{message_footer_state, set_message_footer};
use std::path::Path;

#[derive(Serialize, Debug, PartialEq)]
pub struct SlackMessageFooterView {
    enabled: bool,
    locked_by_org: bool,
}

#[tauri::command]
pub fn get_slack_message_footer(project: String) -> Result<SlackMessageFooterView, String> {
    check_project(&project)?;
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    let managed = managed_config::load_managed_config().map_err(|e| e.to_string())?;
    view_of(&user_config, &project, managed.as_ref())
}

#[tauri::command]
pub fn set_slack_message_footer(
    project: String,
    enabled: bool,
) -> Result<SlackMessageFooterView, String> {
    check_project(&project)?;
    log::info!("setting Slack message footer project={project} enabled={enabled}");
    let managed = managed_config::load_managed_config().map_err(|e| e.to_string())?;
    let view = config::with_config_lock(|| {
        let mut user_config = config::load_user_config()?;
        set_message_footer(&mut user_config, &project, enabled, managed.as_ref())
            .map_err(anyhow::Error::msg)?;
        config::save_user_config(&user_config)?;
        write_effective_file_in(consts::data_dir(), &project, &user_config, managed.as_ref())
            .map_err(anyhow::Error::msg)?;
        view_of(&user_config, &project, managed.as_ref()).map_err(anyhow::Error::msg)
    })
    .map_err(|e| e.to_string())?;
    restage_container_secrets_now(&project)?;
    Ok(view)
}

pub(crate) fn write_effective_file_for_sign_in(
    data_dir: &Path,
    project: &str,
) -> Result<(), String> {
    let user_config =
        config::load_user_config_from(&data_dir.join("config.json")).map_err(|e| e.to_string())?;
    let managed = managed_config::load_managed_config().map_err(|e| e.to_string())?;
    write_effective_file_in(data_dir, project, &user_config, managed.as_ref())
}

pub(crate) fn write_effective_files_at_start(data_dir: &Path) {
    let loaded = config::load_user_config_from(&data_dir.join("config.json"))
        .map_err(|e| e.to_string())
        .and_then(|user_config| {
            let managed = managed_config::load_managed_config().map_err(|e| e.to_string())?;
            Ok((user_config, managed))
        });
    match loaded {
        Ok((user_config, managed)) => {
            write_effective_files_in(data_dir, &user_config, managed.as_ref())
        }
        Err(e) => log::warn!("Slack message footer files not refreshed at start: {e}"),
    }
}

fn write_effective_files_in(
    data_dir: &Path,
    user_config: &SpeedwaveUserConfig,
    managed: Option<&ManagedConfig>,
) {
    for project in &user_config.projects {
        if !is_service_configured_in(data_dir, &project.name, "slack") {
            continue;
        }
        if let Err(e) = write_effective_file_in(data_dir, &project.name, user_config, managed) {
            log::warn!(
                "Slack message footer file not refreshed project={}: {e}",
                project.name
            );
        }
    }
}

fn write_effective_file_in(
    data_dir: &Path,
    project: &str,
    user_config: &SpeedwaveUserConfig,
    managed: Option<&ManagedConfig>,
) -> Result<(), String> {
    let state = message_footer_state(user_config, project, managed);
    let svc_dir = speedwave_runtime::api::plugin::token_dir_in(data_dir, project, "slack");
    let body = serde_json::json!({ "enabled": state.enabled }).to_string();
    oauth_flow::save_credential_file(&svc_dir, consts::SLACK_MESSAGE_FOOTER_FILE, &body)
}

fn view_of(
    user_config: &SpeedwaveUserConfig,
    project: &str,
    managed: Option<&ManagedConfig>,
) -> Result<SlackMessageFooterView, String> {
    user_config
        .require_project(project)
        .map_err(|e| e.to_string())?;
    let state = message_footer_state(user_config, project, managed);
    Ok(SlackMessageFooterView {
        enabled: state.enabled,
        locked_by_org: state.locked,
    })
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixture setup and assertions unwrap"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::config::{
        IntegrationsConfig, ManagedSlackConfig, ProjectUserEntry,
    };
    use speedwave_secret_store::{SecretName, SecretStore};

    fn user_config(own: Option<bool>) -> SpeedwaveUserConfig {
        SpeedwaveUserConfig {
            projects: vec![ProjectUserEntry {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
                claude: None,
                integrations: own.map(|value| IntegrationsConfig {
                    slack_message_footer: Some(value),
                    ..Default::default()
                }),
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            ..Default::default()
        }
    }

    fn mdm(message_footer: bool) -> ManagedConfig {
        ManagedConfig {
            slack: Some(ManagedSlackConfig {
                message_footer: Some(message_footer),
            }),
            ..Default::default()
        }
    }

    fn written_body(data_dir: &Path) -> String {
        let dir = speedwave_runtime::api::plugin::token_dir_in(data_dir, "proj", "slack");
        std::fs::read_to_string(dir.join(consts::SLACK_MESSAGE_FOOTER_FILE)).unwrap()
    }

    #[test]
    fn the_file_says_enabled_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        write_effective_file_in(tmp.path(), "proj", &user_config(None), None).unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":true}"#);
    }

    #[test]
    fn the_file_carries_the_user_value() {
        let tmp = tempfile::tempdir().unwrap();
        write_effective_file_in(tmp.path(), "proj", &user_config(Some(false)), None).unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
    }

    fn two_projects(first: Option<bool>, second: Option<bool>) -> SpeedwaveUserConfig {
        let mut config = user_config(first);
        let mut other = config.projects[0].clone();
        other.name = "other".to_string();
        other.integrations = second.map(|value| IntegrationsConfig {
            slack_message_footer: Some(value),
            ..Default::default()
        });
        config.projects.push(other);
        config
    }

    fn slack_dir(data_dir: &Path, project: &str) -> std::path::PathBuf {
        speedwave_runtime::api::plugin::token_dir_in(data_dir, project, "slack")
    }

    fn written_body_of(data_dir: &Path, project: &str) -> String {
        std::fs::read_to_string(
            slack_dir(data_dir, project).join(consts::SLACK_MESSAGE_FOOTER_FILE),
        )
        .unwrap()
    }

    fn connect_slack(data_dir: &Path, project: &str) {
        let state = speedwave_runtime::api::plugin::oauth_state_file_in(data_dir, project, "slack");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(
            &state,
            serde_json::json!({
                "provider": "slack",
                "grantType": "refresh_token",
                "providerData": {"clientId": "1.2"},
                "grantedScopes": [],
            })
            .to_string(),
        )
        .unwrap();
        let store = SecretStore::open(data_dir).unwrap();
        for name in [
            SecretName::integration(project, "slack", "access_token").unwrap(),
            SecretName::oauth_refresh_token(project, "slack").unwrap(),
        ] {
            store.write(&name, "secret").unwrap();
        }
    }

    #[test]
    fn start_rewrites_a_footer_the_user_switched_off_when_the_org_forces_it_on() {
        let tmp = tempfile::tempdir().unwrap();
        connect_slack(tmp.path(), "proj");
        write_effective_file_in(tmp.path(), "proj", &user_config(Some(false)), None).unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
        write_effective_files_in(tmp.path(), &user_config(Some(false)), Some(&mdm(true)));
        assert_eq!(written_body(tmp.path()), r#"{"enabled":true}"#);
    }

    #[test]
    fn start_rewrites_a_footer_the_user_switched_on_when_the_org_forces_it_off() {
        let tmp = tempfile::tempdir().unwrap();
        connect_slack(tmp.path(), "proj");
        write_effective_file_in(tmp.path(), "proj", &user_config(Some(true)), None).unwrap();
        write_effective_files_in(tmp.path(), &user_config(Some(true)), Some(&mdm(false)));
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
    }

    #[test]
    fn start_skips_a_project_whose_slack_dir_is_left_after_a_disconnect() {
        let tmp = tempfile::tempdir().unwrap();
        connect_slack(tmp.path(), "proj");
        std::fs::create_dir_all(slack_dir(tmp.path(), "other")).unwrap();
        write_effective_files_in(tmp.path(), &two_projects(Some(false), Some(false)), None);
        assert_eq!(written_body_of(tmp.path(), "proj"), r#"{"enabled":false}"#);
        assert!(!slack_dir(tmp.path(), "other")
            .join(consts::SLACK_MESSAGE_FOOTER_FILE)
            .exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_project_that_fails_does_not_stop_the_others() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        connect_slack(tmp.path(), "proj");
        connect_slack(tmp.path(), "other");
        let locked = slack_dir(tmp.path(), "proj");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let blocked = std::fs::write(locked.join("probe"), "").is_err();
        if blocked {
            write_effective_files_in(tmp.path(), &two_projects(Some(true), Some(false)), None);
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if !blocked {
            return;
        }
        assert!(!locked.join(consts::SLACK_MESSAGE_FOOTER_FILE).exists());
        assert_eq!(written_body_of(tmp.path(), "other"), r#"{"enabled":false}"#);
    }

    #[test]
    fn sign_in_writes_the_value_stored_in_the_data_dir_config() {
        let tmp = tempfile::tempdir().unwrap();
        config::save_user_config_to(&user_config(Some(false)), &tmp.path().join("config.json"))
            .unwrap();
        write_effective_file_for_sign_in(tmp.path(), "proj").unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
    }

    #[test]
    fn view_reports_the_effective_value_and_the_lock() {
        let own = view_of(&user_config(Some(false)), "proj", None).unwrap();
        assert_eq!(
            own,
            SlackMessageFooterView {
                enabled: false,
                locked_by_org: false
            }
        );
        let forced = view_of(&user_config(Some(false)), "proj", Some(&mdm(true))).unwrap();
        assert_eq!(
            forced,
            SlackMessageFooterView {
                enabled: true,
                locked_by_org: true
            }
        );
    }

    #[test]
    fn view_fails_for_an_unknown_project() {
        assert!(view_of(&user_config(None), "other", None).is_err());
    }

    #[test]
    fn commands_reject_an_invalid_project_name() {
        assert!(get_slack_message_footer("../x".to_string()).is_err());
        assert!(set_slack_message_footer("../x".to_string(), false).is_err());
    }

    #[test]
    fn view_matches_ts_mirror() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/integration.ts");
        let sample = SlackMessageFooterView {
            enabled: true,
            locked_by_org: false,
        };
        assert_eq!(
            rust_fields(&sample),
            ts_interface_fields(ts, "SlackMessageFooterView")
        );
    }
}
