use std::path::Path;

use speedwave_runtime::api::settings::{import_legacy_config, LEGACY_CONFIG_FILE};

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "settings_files",
    run: migrate,
};

fn migrate(data_dir: &Path, messages: &mut Vec<String>) -> Result<(), String> {
    let imported = import_legacy_config(data_dir).map_err(|e| e.to_string())?;
    if let Some(projects) = imported {
        messages.push(format!(
            "settings files: {projects} project(s) moved from {LEGACY_CONFIG_FILE} into settings files"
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

    const CONFIG_FIXTURE: &str = include_str!("../../tests/fixtures/config.json");

    fn read_json(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn keys(value: &serde_json::Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn every_field_of_a_realistic_config_arrives_in_the_right_settings_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("config.json"), CONFIG_FIXTURE).unwrap();

        let (result, messages) = run(tmp.path());

        assert_eq!(result, Ok(()));
        assert_eq!(
            messages,
            vec!["settings files: 3 project(s) moved from config.json into settings files"]
        );
        let machine = read_json(&tmp.path().join("settings.json"));
        assert_eq!(
            keys(&machine),
            vec!["default_project", "projects", "telemetry", "ui"]
        );
        assert_eq!(
            machine["projects"],
            json!([
                {"name": "acme-portal", "dir": "/work/acme-portal"},
                {"name": "acme-billing", "dir": "/work/acme-billing"},
                {"name": "sandbox", "dir": "/work/sandbox"},
            ])
        );
        assert_eq!(machine["default_project"], json!("acme-billing"));
        assert_eq!(
            machine["ui"],
            json!({
                "features": {"office": true, "browser": true},
                "notifications": {"enabled": true, "turn_finished": false, "awaiting_input": true, "session_error": true},
                "keep_awake": false,
                "transcript_prompts": [{"name": "Summary", "text": "Summarise the meeting in five bullet points."}],
            })
        );
        assert_eq!(
            machine["telemetry"],
            json!({
                "enabled": true,
                "endpoint": "https://collector.example.com:4318",
                "protocol": "http/protobuf",
                "export_metrics": true,
                "export_logs": false,
                "resource_attributes": "team=portal",
                "include_account_uuid": false,
                "log_user_prompts": false,
                "metric_export_interval_ms": 60000,
            })
        );

        let portal = read_json(&tmp.path().join("projects/acme-portal/settings.json"));
        assert_eq!(
            keys(&portal),
            vec![
                "claude",
                "effort_pin",
                "integrations",
                "llm",
                "plugin_settings",
                "policy",
                "read_only"
            ]
        );
        assert_eq!(portal["read_only"], json!(true));
        assert_eq!(portal["effort_pin"], json!("high"));
        assert_eq!(
            portal["plugin_settings"],
            json!({"glpi": {"site": "https://glpi.example.com", "page_size": 50}})
        );
        assert_eq!(
            portal["policy"],
            json!({"policies": ["gdpr-art32", "team-rules"], "custom_policies": [], "pii_ner_enabled": true})
        );
        assert_eq!(
            portal["claude"]["env"],
            json!({"TEAM": "portal", "ACME_REGION": "eu"})
        );
        assert_eq!(
            portal["claude"]["settings"],
            json!({"permissions": {"deny": ["Bash(rm:*)"]}})
        );
        assert_eq!(portal["claude"].get("llm"), None);
        let llm = &portal["llm"];
        assert_eq!(llm["proxy_enabled"], json!(true));
        assert_eq!(
            llm["default"],
            json!({"harness": "claude-code", "model": "qwen2.5-coder", "configuration_id": "workstation"})
        );
        assert_eq!(llm["configurations"][0]["kind"], json!("anthropic_oauth"));
        assert_eq!(
            llm["configurations"][1],
            json!({
                "id": "workstation",
                "kind": "local",
                "name": "Local server",
                "base_url": "http://host.docker.internal:1234",
                "model": "qwen2.5-coder",
                "context_tokens": 32768,
                "has_api_key": true,
                "has_custom_headers": false,
            })
        );
        let integrations = &portal["integrations"];
        assert_eq!(integrations["slack"], json!({"enabled": true}));
        assert_eq!(
            integrations["redmine"],
            json!({"enabled": true, "access": "read_only"})
        );
        assert_eq!(
            integrations["gitlab"],
            json!({"enabled": true, "repositories": ["acme/portal", "acme/infra"]})
        );
        assert_eq!(
            integrations["github"],
            json!({"enabled": false, "repositories": ["acme-oss/portal-sdk"]})
        );
        assert_eq!(
            integrations["os"],
            json!({"calendar": {"enabled": true}, "mail": {"enabled": false}})
        );
        assert_eq!(
            integrations["browser"],
            json!({
                "enabled": true,
                "access": "read_only",
                "level": "browse",
                "sites": "list",
                "allowlist": [{"site": "*.example.com", "build_urls": false, "trusted": false}],
                "screenshot": true,
                "consent": "careful",
                "sensitive_pages": ["*.bank.example/admin/*"],
                "show_actions": true,
            })
        );
        assert_eq!(integrations["plugins"], json!({"glpi": {"enabled": true}}));
        assert_eq!(integrations["slack_message_footer"], json!(false));

        let billing = read_json(&tmp.path().join("projects/acme-billing/settings.json"));
        assert_eq!(
            keys(&billing),
            vec!["claude", "integrations", "llm", "selected_ide"]
        );
        assert_eq!(
            billing["selected_ide"],
            json!({"ide_name": "Example IDE", "port": 41234})
        );
        assert_eq!(billing["claude"]["env"], json!({"TEAM": "billing"}));
        assert_eq!(
            billing["llm"]["default"],
            json!({"harness": "claude-code", "configuration_id": "anthropic"})
        );
        assert_eq!(
            billing["integrations"],
            json!({"sharepoint": {"enabled": true}})
        );

        let sandbox = read_json(&tmp.path().join("projects/sandbox/settings.json"));
        assert_eq!(sandbox, json!({}));
    }

    #[test]
    fn a_full_start_moves_the_realistic_config_and_removes_the_old_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("config.json"), CONFIG_FIXTURE).unwrap();

        let report = crate::run_all(tmp.path()).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert!(tmp.path().join("settings.json").exists());
        assert!(tmp
            .path()
            .join("projects/acme-portal/settings.json")
            .exists());
        assert!(!tmp.path().join("config.json").exists());
    }

    #[test]
    fn an_unreadable_config_survives_every_start_and_nothing_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let corrupt = "{\n  \"projects\": 5\n}";
        std::fs::write(tmp.path().join("config.json"), corrupt).unwrap();

        for _ in 0..2 {
            let report = crate::run_all(tmp.path()).unwrap();
            assert_eq!(report.failures.len(), 1, "{report:?}");
            assert_eq!(report.failures[0].0, "settings_files");
            assert_eq!(
                std::fs::read_to_string(tmp.path().join("config.json")).unwrap(),
                corrupt
            );
            assert!(!tmp.path().join("settings.json").exists());
        }
    }

    #[test]
    fn a_project_name_that_cannot_be_migrated_keeps_the_config_and_writes_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config: serde_json::Value = serde_json::from_str(CONFIG_FIXTURE).unwrap();
        config["projects"][2]["name"] = json!("../escape");
        std::fs::write(tmp.path().join("config.json"), config.to_string()).unwrap();

        let report = crate::run_all(tmp.path()).unwrap();

        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(tmp.path().join("config.json").exists());
        assert!(!tmp.path().join("settings.json").exists());
        assert!(!tmp.path().join("projects").exists());
    }
}
