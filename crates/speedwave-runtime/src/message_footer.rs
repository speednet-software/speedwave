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
