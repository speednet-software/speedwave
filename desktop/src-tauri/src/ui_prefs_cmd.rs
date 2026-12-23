use std::collections::BTreeMap;
use std::path::Path;

use speedwave_runtime::api::config;
use speedwave_runtime::api::feature_flags::Feature;
use speedwave_runtime::api::transcript_prompts::TranscriptPrompt;
use tauri::{AppHandle, Emitter};

const FEATURE_FLAGS_CHANGED: &str = "feature-flags-changed";

type FeatureFlags = BTreeMap<&'static str, bool>;

#[tauri::command]
pub async fn get_feature_flags() -> Result<FeatureFlags, String> {
    tokio::task::spawn_blocking(|| -> anyhow::Result<FeatureFlags> {
        Ok(config::load_user_config()?.feature_flags())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_feature_flag(flag: String, enabled: bool, app: AppHandle) -> Result<(), String> {
    let feature =
        Feature::from_key(&flag).ok_or_else(|| format!("unknown feature flag: {flag}"))?;
    let changed = tokio::task::spawn_blocking(move || {
        let changed =
            store_feature_flag_in(speedwave_runtime::api::consts::data_dir(), feature, enabled);
        if feature == Feature::Browser {
            crate::browser::sync_with_active_project();
        }
        changed
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    match changed {
        Some(flags) => app
            .emit(FEATURE_FLAGS_CHANGED, flags)
            .map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

#[tauri::command]
pub async fn get_transcript_prompts() -> Result<Vec<TranscriptPrompt>, String> {
    tokio::task::spawn_blocking(|| -> anyhow::Result<Vec<TranscriptPrompt>> {
        Ok(config::load_user_config()?.transcript_prompts())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_transcript_prompts(prompts: Vec<TranscriptPrompt>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        store_transcript_prompts_in(speedwave_runtime::api::consts::data_dir(), prompts)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

fn store_feature_flag_in(
    data_dir: &Path,
    feature: Feature,
    enabled: bool,
) -> anyhow::Result<Option<FeatureFlags>> {
    config::with_config_lock_in(data_dir, || {
        let path = data_dir.join("config.json");
        let mut cfg = config::load_user_config_from(&path)?;
        if cfg.feature_enabled(feature) == enabled {
            return Ok(None);
        }
        cfg.set_feature_enabled(feature, enabled);
        config::save_user_config_to(&cfg, &path)?;
        Ok(Some(cfg.feature_flags()))
    })
}

fn store_transcript_prompts_in(
    data_dir: &Path,
    prompts: Vec<TranscriptPrompt>,
) -> anyhow::Result<()> {
    config::with_config_lock_in(data_dir, || {
        let path = data_dir.join("config.json");
        let mut cfg = config::load_user_config_from(&path)?;
        cfg.set_transcript_prompts(prompts)?;
        config::save_user_config_to(&cfg, &path)
    })
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn stored_json(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("config.json")).unwrap()
    }

    #[test]
    fn enabling_a_flag_saves_it_and_returns_the_full_map() {
        let dir = tempfile::tempdir().unwrap();
        let flags = store_feature_flag_in(dir.path(), Feature::Office, true)
            .unwrap()
            .unwrap();
        assert_eq!(
            flags,
            BTreeMap::from([
                ("browser", false),
                ("office", true),
                ("telemetry_settings", false)
            ])
        );
        let reloaded = config::load_user_config_from(&dir.path().join("config.json")).unwrap();
        assert!(reloaded.feature_enabled(Feature::Office));
        assert!(!reloaded.feature_enabled(Feature::TelemetrySettings));
    }

    #[test]
    fn setting_a_flag_to_its_current_value_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            store_feature_flag_in(dir.path(), Feature::Office, false).unwrap(),
            None
        );
        assert!(!dir.path().join("config.json").exists());

        store_feature_flag_in(dir.path(), Feature::Office, true).unwrap();
        assert_eq!(
            store_feature_flag_in(dir.path(), Feature::Office, true).unwrap(),
            None
        );
    }

    #[test]
    fn disabling_a_flag_keeps_the_other_one() {
        let dir = tempfile::tempdir().unwrap();
        store_feature_flag_in(dir.path(), Feature::Office, true).unwrap();
        store_feature_flag_in(dir.path(), Feature::TelemetrySettings, true).unwrap();
        let flags = store_feature_flag_in(dir.path(), Feature::Office, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            flags,
            BTreeMap::from([
                ("browser", false),
                ("office", false),
                ("telemetry_settings", true)
            ])
        );
    }

    #[test]
    fn a_flag_write_drops_the_legacy_beta_key_and_keeps_the_migrated_flags() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.json"),
            r#"{"projects":[],"ui":{"beta_enabled":true}}"#,
        )
        .unwrap();
        let flags = store_feature_flag_in(dir.path(), Feature::Office, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            flags,
            BTreeMap::from([
                ("browser", true),
                ("office", false),
                ("telemetry_settings", true)
            ])
        );
        assert!(!stored_json(dir.path()).contains("beta_enabled"));
    }

    #[test]
    fn an_unreadable_config_is_an_error_and_stays_untouched() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), "{not json").unwrap();
        assert!(store_feature_flag_in(dir.path(), Feature::Office, true).is_err());
        assert_eq!(stored_json(dir.path()), "{not json");
    }

    #[test]
    fn the_flags_serialize_as_the_documented_payload() {
        let flags: FeatureFlags = config::SpeedwaveUserConfig::default().feature_flags();
        assert_eq!(
            serde_json::to_string(&flags).unwrap(),
            r#"{"browser":false,"office":false,"telemetry_settings":false}"#
        );
    }

    fn prompt(name: &str, text: &str) -> TranscriptPrompt {
        TranscriptPrompt {
            name: name.to_string(),
            text: text.to_string(),
        }
    }

    fn saved_prompts(dir: &Path) -> Vec<TranscriptPrompt> {
        config::load_user_config_from(&dir.join("config.json"))
            .unwrap()
            .transcript_prompts()
    }

    #[test]
    fn saved_prompts_read_back_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let prompts = vec![
            prompt("Daily note", "Write a note"),
            prompt("Tasks", "List"),
        ];
        store_transcript_prompts_in(dir.path(), prompts.clone()).unwrap();
        assert_eq!(saved_prompts(dir.path()), prompts);
    }

    #[test]
    fn a_config_without_the_field_reads_as_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        assert!(saved_prompts(dir.path()).is_empty());
        std::fs::write(
            dir.path().join("config.json"),
            r#"{"projects":[],"ui":{"keep_awake":false}}"#,
        )
        .unwrap();
        assert!(saved_prompts(dir.path()).is_empty());
    }

    #[test]
    fn saving_replaces_the_whole_list_and_keeps_the_other_ui_prefs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.json"),
            r#"{"projects":[],"ui":{"keep_awake":false,"features":{"office":true}}}"#,
        )
        .unwrap();
        store_transcript_prompts_in(dir.path(), vec![prompt("a", "t"), prompt("b", "t")]).unwrap();
        store_transcript_prompts_in(dir.path(), vec![prompt("c", "t")]).unwrap();
        assert_eq!(saved_prompts(dir.path()), vec![prompt("c", "t")]);
        let cfg = config::load_user_config_from(&dir.path().join("config.json")).unwrap();
        assert!(!cfg.keep_awake_enabled());
        assert!(cfg.feature_enabled(Feature::Office));
    }

    #[test]
    fn a_rejected_list_is_an_error_and_leaves_config_json_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        store_transcript_prompts_in(dir.path(), vec![prompt("kept", "text")]).unwrap();
        let before = std::fs::read(dir.path().join("config.json")).unwrap();
        let error = store_transcript_prompts_in(
            dir.path(),
            vec![
                prompt("SENTINEL-997-a", "t"),
                prompt("sentinel-997-A ", "t"),
            ],
        )
        .unwrap_err()
        .to_string();
        assert_eq!(error, "prompt 2: the name is already used");
        assert_eq!(
            std::fs::read(dir.path().join("config.json")).unwrap(),
            before
        );
    }

    #[test]
    fn a_rejected_list_does_not_create_config_json() {
        let dir = tempfile::tempdir().unwrap();
        assert!(store_transcript_prompts_in(dir.path(), vec![prompt("", "t")]).is_err());
        assert!(!dir.path().join("config.json").exists());
    }

    #[test]
    fn the_prompts_serialize_as_name_and_text() {
        assert_eq!(
            serde_json::to_string(&vec![prompt("n", "t")]).unwrap(),
            r#"[{"name":"n","text":"t"}]"#
        );
        let parsed: Vec<TranscriptPrompt> =
            serde_json::from_str(r#"[{"name":"n","text":"t"}]"#).unwrap();
        assert_eq!(parsed, vec![prompt("n", "t")]);
    }
}
