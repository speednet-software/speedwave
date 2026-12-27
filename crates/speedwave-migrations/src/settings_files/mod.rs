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
    use serde_json::json;

    fn todays_config(project_dir: &Path) -> serde_json::Value {
        json!({
            "projects": [
                {
                    "name": "acme",
                    "dir": project_dir.display().to_string(),
                    "claude": {"env": {"TEAM": "acme"}},
                    "integrations": {"slack": {"enabled": true}},
                    "policy": {"policies": ["gdpr"]},
                    "effort_pin": "high",
                    "read_only": true,
                },
                {"name": "beta", "dir": "/work/beta"},
            ],
            "active_project": "acme",
            "selected_ide": {"ide_name": "IDE", "port": 9},
            "telemetry": {"enabled": true, "endpoint": "https://collector.example:4318"},
        })
    }

    fn write_config(data_dir: &Path, config: &serde_json::Value) {
        std::fs::write(data_dir.join("config.json"), config.to_string()).unwrap();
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
        write_config(tmp.path(), &todays_config(tmp.path()));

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
        write_config(tmp.path(), &todays_config(tmp.path()));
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
