use crate::consts::SLACK_MESSAGE_FOOTER_FILE;
use crate::oauth_login::save_credential_file;
use crate::settings::{Effective, ProjectSettings, SettingsError};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageFooterState {
    pub enabled: bool,
    pub locked: bool,
}

/// Slack message footer state of a project.
pub fn message_footer_state(settings: &Effective<ProjectSettings>) -> MessageFooterState {
    MessageFooterState {
        enabled: settings
            .settings
            .integrations
            .as_ref()
            .and_then(|i| i.slack_message_footer)
            .unwrap_or(true),
        locked: settings.slack_message_footer_locked(),
    }
}

/// Stores the user's choice for the Slack message footer.
pub fn set_message_footer(project: &str, enabled: bool) -> Result<(), String> {
    set_message_footer_in(crate::consts::data_dir(), project, enabled)
}

/// Writes the footer file of a project from its settings after a Slack sign-in.
pub fn write_effective_file_for_sign_in(data_dir: &Path, project: &str) -> Result<(), String> {
    let loaded = crate::settings::load_in(data_dir, project).map_err(|e| e.to_string())?;
    write_effective_file_in(data_dir, project, &loaded)
}

/// Writes the footer file the Slack worker reads from the effective settings.
pub fn write_effective_file_in(
    data_dir: &Path,
    project: &str,
    loaded: &Effective<ProjectSettings>,
) -> Result<(), String> {
    let state = message_footer_state(loaded);
    let svc_dir = crate::plugin::token_dir_in(data_dir, project, "slack");
    let body = serde_json::json!({ "enabled": state.enabled }).to_string();
    save_credential_file(&svc_dir, SLACK_MESSAGE_FOOTER_FILE, &body)
}

fn set_message_footer_in(data_dir: &Path, project: &str, enabled: bool) -> Result<(), String> {
    crate::settings::update_in(data_dir, project, |settings| {
        settings
            .integrations
            .get_or_insert_with(Default::default)
            .slack_message_footer = Some(enabled);
    })
    .map(|_| ())
    .map_err(footer_error)
}

fn footer_error(error: SettingsError) -> String {
    match error {
        SettingsError::Locked { .. } => {
            "The Slack message footer is set by your organization and cannot be changed here."
                .to_string()
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions unwrap")]
mod tests {
    use super::*;

    fn registered(data_dir: &Path) {
        crate::settings::update_machine_in(data_dir, |machine| {
            machine.projects.push(crate::settings::RegisteredProject {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
            });
        })
        .unwrap();
    }

    fn state_of(data_dir: &Path) -> MessageFooterState {
        message_footer_state(&crate::settings::load_in(data_dir, "proj").unwrap())
    }

    fn state(enabled: bool, locked: bool) -> MessageFooterState {
        MessageFooterState { enabled, locked }
    }

    fn effective(own: Option<bool>) -> Effective<ProjectSettings> {
        Effective {
            settings: ProjectSettings {
                integrations: own.map(|value| crate::config::IntegrationsConfig {
                    slack_message_footer: Some(value),
                    ..Default::default()
                }),
                ..Default::default()
            },
            locks: crate::settings::Locks::default(),
        }
    }

    fn written_body(data_dir: &Path) -> String {
        let dir = crate::plugin::token_dir_in(data_dir, "proj", "slack");
        std::fs::read_to_string(dir.join(SLACK_MESSAGE_FOOTER_FILE)).unwrap()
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

    #[test]
    fn the_sign_in_file_follows_the_stored_choice() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path());
        set_message_footer_in(tmp.path(), "proj", false).unwrap();
        write_effective_file_for_sign_in(tmp.path(), "proj").unwrap();
        assert_eq!(written_body(tmp.path()), r#"{"enabled":false}"#);
    }

    #[test]
    fn footer_is_on_and_unlocked_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path());
        assert_eq!(state_of(tmp.path()), state(true, false));
    }

    #[test]
    fn set_message_footer_stores_the_choice() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path());
        set_message_footer_in(tmp.path(), "proj", false).unwrap();
        assert_eq!(state_of(tmp.path()), state(false, false));
        set_message_footer_in(tmp.path(), "proj", true).unwrap();
        assert_eq!(state_of(tmp.path()), state(true, false));
    }

    #[test]
    fn a_locked_footer_is_reported_as_set_by_the_organization() {
        let message = footer_error(SettingsError::Locked {
            field: "integrations.slack_message_footer".into(),
        });
        assert!(message.contains("your organization"), "{message}");
    }

    #[test]
    fn any_other_settings_error_is_reported_as_it_is() {
        let error = SettingsError::UnknownProject("ghost".into());
        assert_eq!(footer_error(error), "project 'ghost' is not registered");
    }

    #[test]
    fn set_message_footer_rejects_an_unknown_project() {
        let tmp = tempfile::tempdir().unwrap();
        registered(tmp.path());
        assert!(set_message_footer_in(tmp.path(), "nope", false).is_err());
    }
}
