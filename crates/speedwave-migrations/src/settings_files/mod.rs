use std::path::Path;

use speedwave_runtime::api::settings::import_legacy_config;

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "settings_files",
    run: migrate,
};

fn migrate(data_dir: &Path, messages: &mut Vec<String>) -> Result<(), String> {
    let imported = import_legacy_config(data_dir).map_err(|e| e.to_string())?;
    if let Some(projects) = imported {
        messages.push(format!(
            "settings files: {projects} project(s) moved from config.json into settings files"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::config::{
        save_user_config_to, ClaudeOverrides, IntegrationConfig, IntegrationsConfig,
        PiiPolicyUserConfig, ProjectUserEntry, SelectedIde, SpeedwaveUserConfig, TelemetryConfig,
    };

    fn todays_config(project_dir: &Path) -> SpeedwaveUserConfig {
        SpeedwaveUserConfig {
            projects: vec![
                ProjectUserEntry {
                    name: "acme".into(),
                    dir: project_dir.display().to_string(),
                    claude: Some(ClaudeOverrides {
                        env: Some([("TEAM".to_string(), "acme".to_string())].into()),
                        ..ClaudeOverrides::default()
                    }),
                    integrations: Some(IntegrationsConfig {
                        slack: Some(IntegrationConfig {
                            enabled: Some(true),
                            ..IntegrationConfig::default()
                        }),
                        ..IntegrationsConfig::default()
                    }),
                    plugin_settings: None,
                    policy: Some(PiiPolicyUserConfig {
                        policies: vec!["gdpr".into()],
                        ..PiiPolicyUserConfig::default()
                    }),
                    effort_pin: Some("high".into()),
                    read_only: true,
                },
                ProjectUserEntry {
                    name: "beta".into(),
                    dir: "/work/beta".into(),
                    claude: None,
                    integrations: None,
                    plugin_settings: None,
                    policy: None,
                    effort_pin: None,
                    read_only: false,
                },
            ],
            active_project: Some("acme".into()),
            selected_ide: Some(SelectedIde {
                ide_name: "IDE".into(),
                port: 9,
            }),
            ui: None,
            telemetry: Some(TelemetryConfig {
                enabled: Some(true),
                endpoint: Some("https://collector.example:4318".into()),
                ..TelemetryConfig::default()
            }),
        }
    }

    fn run(data_dir: &Path) -> (Result<(), String>, Vec<String>) {
        let mut messages = Vec::new();
        let result = migrate(data_dir, &mut messages);
        (result, messages)
    }

    #[test]
    fn a_data_dir_without_a_config_has_nothing_to_migrate() {
        let tmp = tempfile::tempdir().unwrap();
        let (result, messages) = run(tmp.path());
        assert_eq!(result, Ok(()));
        assert!(messages.is_empty());
    }

    #[test]
    fn todays_config_moves_into_settings_files_and_the_message_counts_the_projects() {
        let tmp = tempfile::tempdir().unwrap();
        save_user_config_to(&todays_config(tmp.path()), &tmp.path().join("config.json")).unwrap();

        let (result, messages) = run(tmp.path());

        assert_eq!(result, Ok(()));
        assert_eq!(
            messages,
            vec!["settings files: 2 project(s) moved from config.json into settings files"]
        );
    }

    #[test]
    fn a_second_run_moves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        save_user_config_to(&todays_config(tmp.path()), &tmp.path().join("config.json")).unwrap();
        assert_eq!(run(tmp.path()).0, Ok(()));

        let (result, messages) = run(tmp.path());

        assert_eq!(result, Ok(()));
        assert!(messages.is_empty());
    }

    #[test]
    fn an_unreadable_config_fails_the_migration_with_the_file_and_the_position() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("config.json"), "{\n  \"projects\": 5\n}").unwrap();

        let (result, messages) = run(tmp.path());

        let error = result.unwrap_err();
        assert!(
            error.contains("config.json") && error.contains("line 2"),
            "{error}"
        );
        assert!(messages.is_empty());
    }
}
