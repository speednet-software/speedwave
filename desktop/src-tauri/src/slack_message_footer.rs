use crate::integrations_cmd::{is_service_configured_in, restage_container_secrets_now};
use crate::oauth_flow;
use crate::types::check_project;
use serde::Serialize;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::message_footer::{message_footer_state, set_message_footer};
use speedwave_runtime::api::settings::{self, Effective, ProjectSettings, RegisteredProject};
use std::path::Path;

#[derive(Serialize, Debug, PartialEq)]
pub struct SlackMessageFooterView {
    enabled: bool,
    locked_by_org: bool,
}

#[tauri::command]
pub fn get_slack_message_footer(project: String) -> Result<SlackMessageFooterView, String> {
    check_project(&project)?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    Ok(view_of(&loaded))
}

#[tauri::command]
pub fn set_slack_message_footer(
    project: String,
    enabled: bool,
) -> Result<SlackMessageFooterView, String> {
    check_project(&project)?;
    log::info!("setting Slack message footer project={project} enabled={enabled}");
    set_message_footer(&project, enabled)?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    write_effective_file_in(consts::data_dir(), &project, &loaded)?;
    restage_container_secrets_now(&project)?;
    Ok(view_of(&loaded))
}

pub(crate) fn write_effective_file_for_sign_in(
    data_dir: &Path,
    project: &str,
) -> Result<(), String> {
    let loaded = settings::load_in(data_dir, project).map_err(|e| e.to_string())?;
    write_effective_file_in(data_dir, project, &loaded)
}

pub(crate) fn write_effective_files_at_start(data_dir: &Path) {
    match settings::load_machine() {
        Ok(machine) => write_effective_files_in(data_dir, &machine.settings.projects, |project| {
            settings::load(project).map_err(|e| e.to_string())
        }),
        Err(e) => log::warn!("Slack message footer files not refreshed at start: {e}"),
    }
}

fn write_effective_files_in(
    data_dir: &Path,
    projects: &[RegisteredProject],
    load: impl Fn(&str) -> Result<Effective<ProjectSettings>, String>,
) {
    for project in projects {
        if !is_service_configured_in(data_dir, &project.name, "slack") {
            continue;
        }
        let written = load(&project.name)
            .and_then(|loaded| write_effective_file_in(data_dir, &project.name, &loaded));
        if let Err(e) = written {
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
    loaded: &Effective<ProjectSettings>,
) -> Result<(), String> {
    let state = message_footer_state(loaded);
    let svc_dir = speedwave_runtime::api::plugin::token_dir_in(data_dir, project, "slack");
    let body = serde_json::json!({ "enabled": state.enabled }).to_string();
    oauth_flow::save_credential_file(&svc_dir, consts::SLACK_MESSAGE_FOOTER_FILE, &body)
}

fn view_of(loaded: &Effective<ProjectSettings>) -> SlackMessageFooterView {
    let state = message_footer_state(loaded);
    SlackMessageFooterView {
        enabled: state.enabled,
        locked_by_org: state.locked,
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixture setup and assertions unwrap"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::config::IntegrationsConfig;
    use speedwave_secret_store::{SecretName, SecretStore};

    fn effective(own: Option<bool>) -> Effective<ProjectSettings> {
        Effective {
            settings: ProjectSettings {
                integrations: own.map(|value| IntegrationsConfig {
                    slack_message_footer: Some(value),
                    ..Default::default()
                }),
                ..Default::default()
            },
            locks: settings::Locks::default(),
        }
    }

    fn registered(names: &[&str]) -> Vec<RegisteredProject> {
        names
            .iter()
            .map(|name| RegisteredProject {
                name: (*name).to_string(),
                dir: "/tmp/proj".to_string(),
            })
            .collect()
    }

    fn written_body(data_dir: &Path) -> String {
        let dir = speedwave_runtime::api::plugin::token_dir_in(data_dir, "proj", "slack");
        std::fs::read_to_string(dir.join(consts::SLACK_MESSAGE_FOOTER_FILE)).unwrap()
    }

    #[test]
    fn the_file_says_enabled_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        write_effective_file_in(tmp.path(), "proj", &effective(None)).unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":true}"#);
    }

    #[test]
    fn the_file_carries_the_user_value() {
        let tmp = tempfile::tempdir().unwrap();
        write_effective_file_in(tmp.path(), "proj", &effective(Some(false))).unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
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
    fn start_rewrites_a_stale_footer_file_from_the_effective_settings() {
        let tmp = tempfile::tempdir().unwrap();
        connect_slack(tmp.path(), "proj");
        write_effective_file_in(tmp.path(), "proj", &effective(Some(false))).unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
        write_effective_files_in(tmp.path(), &registered(&["proj"]), |_| {
            Ok(effective(Some(true)))
        });
        assert_eq!(written_body(tmp.path()), r#"{"enabled":true}"#);
    }

    #[test]
    fn start_skips_a_project_whose_slack_dir_is_left_after_a_disconnect() {
        let tmp = tempfile::tempdir().unwrap();
        connect_slack(tmp.path(), "proj");
        std::fs::create_dir_all(slack_dir(tmp.path(), "other")).unwrap();
        write_effective_files_in(tmp.path(), &registered(&["proj", "other"]), |_| {
            Ok(effective(Some(false)))
        });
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
            write_effective_files_in(tmp.path(), &registered(&["proj", "other"]), |project| {
                Ok(effective(Some(project != "other")))
            });
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if !blocked {
            return;
        }
        assert!(!locked.join(consts::SLACK_MESSAGE_FOOTER_FILE).exists());
        assert_eq!(written_body_of(tmp.path(), "other"), r#"{"enabled":false}"#);
    }

    #[test]
    fn view_reports_the_effective_value_and_that_it_is_not_locked() {
        assert_eq!(
            view_of(&effective(Some(false))),
            SlackMessageFooterView {
                enabled: false,
                locked_by_org: false
            }
        );
        assert!(view_of(&effective(None)).enabled);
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
