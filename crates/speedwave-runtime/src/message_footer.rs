use crate::config::SpeedwaveUserConfig;
use crate::managed_config::ManagedConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageFooterState {
    pub enabled: bool,
    pub locked: bool,
}

/// Slack message footer state of a project.
pub fn message_footer_state(
    user_config: &SpeedwaveUserConfig,
    project: &str,
    managed: Option<&ManagedConfig>,
) -> MessageFooterState {
    let forced = managed
        .and_then(|m| m.slack.as_ref())
        .and_then(|s| s.message_footer);
    let own = user_config
        .find_project(project)
        .and_then(|p| p.integrations.as_ref())
        .and_then(|i| i.slack_message_footer);
    MessageFooterState {
        enabled: forced.or(own).unwrap_or(true),
        locked: forced.is_some(),
    }
}

/// Stores the user's choice for the Slack message footer.
pub fn set_message_footer(
    user_config: &mut SpeedwaveUserConfig,
    project: &str,
    enabled: bool,
    managed: Option<&ManagedConfig>,
) -> Result<(), String> {
    if message_footer_state(user_config, project, managed).locked {
        return Err(
            "The Slack message footer is set by your organization and cannot be changed here."
                .to_string(),
        );
    }
    let entry = user_config
        .find_project_mut(project)
        .ok_or_else(|| format!("project '{project}' not found in config"))?;
    entry
        .integrations
        .get_or_insert_with(Default::default)
        .slack_message_footer = Some(enabled);
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions unwrap")]
mod tests {
    use super::*;
    use crate::config::{IntegrationsConfig, ManagedSlackConfig, ProjectUserEntry};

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

    fn mdm(message_footer: Option<bool>) -> ManagedConfig {
        ManagedConfig {
            slack: Some(ManagedSlackConfig { message_footer }),
            ..Default::default()
        }
    }

    fn state(enabled: bool, locked: bool) -> MessageFooterState {
        MessageFooterState { enabled, locked }
    }

    #[test]
    fn footer_is_on_and_unlocked_by_default() {
        assert_eq!(
            message_footer_state(&user_config(None), "proj", None),
            state(true, false)
        );
    }

    #[test]
    fn footer_follows_the_user_choice() {
        assert_eq!(
            message_footer_state(&user_config(Some(false)), "proj", None),
            state(false, false)
        );
    }

    #[test]
    fn mdm_forces_the_footer_off_over_the_user_value() {
        assert_eq!(
            message_footer_state(&user_config(Some(true)), "proj", Some(&mdm(Some(false)))),
            state(false, true)
        );
    }

    #[test]
    fn mdm_forces_the_footer_on_over_the_user_value() {
        assert_eq!(
            message_footer_state(&user_config(Some(false)), "proj", Some(&mdm(Some(true)))),
            state(true, true)
        );
    }

    #[test]
    fn a_slack_policy_without_the_key_locks_nothing() {
        assert_eq!(
            message_footer_state(&user_config(Some(false)), "proj", Some(&mdm(None))),
            state(false, false)
        );
    }

    #[test]
    fn a_managed_file_without_the_slack_key_locks_nothing() {
        let managed = ManagedConfig::default();
        assert_eq!(
            message_footer_state(&user_config(None), "proj", Some(&managed)),
            state(true, false)
        );
    }

    #[test]
    fn set_message_footer_stores_the_choice() {
        let mut cfg = user_config(None);
        set_message_footer(&mut cfg, "proj", false, None).unwrap();
        assert_eq!(
            message_footer_state(&cfg, "proj", None),
            state(false, false)
        );
        set_message_footer(&mut cfg, "proj", true, None).unwrap();
        assert_eq!(message_footer_state(&cfg, "proj", None), state(true, false));
    }

    #[test]
    fn set_message_footer_is_rejected_while_mdm_locks_it() {
        let mut cfg = user_config(Some(true));
        let err = set_message_footer(&mut cfg, "proj", false, Some(&mdm(Some(true)))).unwrap_err();
        assert!(err.contains("organization"));
        assert_eq!(message_footer_state(&cfg, "proj", None), state(true, false));
    }

    #[test]
    fn set_message_footer_rejects_an_unknown_project() {
        let mut cfg = user_config(None);
        assert!(set_message_footer(&mut cfg, "nope", false, None).is_err());
    }

    #[test]
    fn the_user_choice_survives_a_config_roundtrip() {
        let mut cfg = user_config(None);
        let untouched = serde_json::to_string(&cfg).unwrap();
        assert!(!untouched.contains("slack_message_footer"));
        set_message_footer(&mut cfg, "proj", false, None).unwrap();
        let reloaded: SpeedwaveUserConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(
            message_footer_state(&reloaded, "proj", None),
            state(false, false)
        );
    }
}
