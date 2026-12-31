use std::collections::BTreeMap;

use speedwave_runtime::api::feature_flags::Feature;
use speedwave_runtime::api::settings::{self, MachineSettings, SettingsError};
use speedwave_runtime::api::transcript_prompts::TranscriptPrompt;
use tauri::{AppHandle, Emitter};

const FEATURE_FLAGS_CHANGED: &str = "feature-flags-changed";

type FeatureFlags = BTreeMap<&'static str, bool>;

#[tauri::command]
pub async fn get_feature_flags() -> Result<FeatureFlags, String> {
    tokio::task::spawn_blocking(|| -> anyhow::Result<FeatureFlags> {
        Ok(settings::load_machine()?.settings.feature_flags())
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
        let changed = store_feature_flag(feature, enabled);
        if feature == Feature::Browser {
            crate::browser::sync_with_default_project();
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
        Ok(settings::load_machine()?.settings.transcript_prompts())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_transcript_prompts(prompts: Vec<TranscriptPrompt>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || store_transcript_prompts(prompts))
        .await
        .map_err(|e| e.to_string())?
}

fn store_feature_flag(
    feature: Feature,
    enabled: bool,
) -> Result<Option<FeatureFlags>, SettingsError> {
    let mut flags = None;
    settings::update_machine(|machine| flags = apply_feature_flag(machine, feature, enabled))?;
    Ok(flags)
}

fn apply_feature_flag(
    machine: &mut MachineSettings,
    feature: Feature,
    enabled: bool,
) -> Option<FeatureFlags> {
    if machine.feature_enabled(feature) == enabled {
        return None;
    }
    machine.set_feature_enabled(feature, enabled);
    Some(machine.feature_flags())
}

fn store_transcript_prompts(prompts: Vec<TranscriptPrompt>) -> Result<(), String> {
    let mut rejected = None;
    settings::update_machine(|machine| rejected = machine.set_transcript_prompts(prompts).err())
        .map_err(|e| e.to_string())?;
    rejected.map_or(Ok(()), |e| Err(e.to_string()))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    #[test]
    fn enabling_a_flag_returns_the_full_map() {
        let mut machine = MachineSettings::default();
        let flags = apply_feature_flag(&mut machine, Feature::Office, true).unwrap();
        assert_eq!(
            flags,
            BTreeMap::from([
                ("browser", false),
                ("cli_file_drop", false),
                ("experimental_harnesses", false),
                ("office", true),
                ("telemetry_settings", false)
            ])
        );
        assert!(machine.feature_enabled(Feature::Office));
        assert!(!machine.feature_enabled(Feature::TelemetrySettings));
    }

    #[test]
    fn setting_a_flag_to_its_current_value_changes_nothing() {
        let mut machine = MachineSettings::default();
        assert_eq!(
            apply_feature_flag(&mut machine, Feature::Office, false),
            None
        );
        assert!(machine.ui.is_none());

        apply_feature_flag(&mut machine, Feature::Office, true).unwrap();
        assert_eq!(
            apply_feature_flag(&mut machine, Feature::Office, true),
            None
        );
    }

    #[test]
    fn disabling_a_flag_keeps_the_other_one() {
        let mut machine = MachineSettings::default();
        apply_feature_flag(&mut machine, Feature::Office, true).unwrap();
        apply_feature_flag(&mut machine, Feature::TelemetrySettings, true).unwrap();
        let flags = apply_feature_flag(&mut machine, Feature::Office, false).unwrap();
        assert_eq!(
            flags,
            BTreeMap::from([
                ("browser", false),
                ("cli_file_drop", false),
                ("experimental_harnesses", false),
                ("office", false),
                ("telemetry_settings", true)
            ])
        );
    }

    #[test]
    fn the_flags_serialize_as_the_documented_payload() {
        let flags: FeatureFlags = MachineSettings::default().feature_flags();
        assert_eq!(
            serde_json::to_string(&flags).unwrap(),
            r#"{"browser":false,"cli_file_drop":false,"experimental_harnesses":false,"office":false,"telemetry_settings":false}"#
        );
    }

    fn prompt(name: &str, text: &str) -> TranscriptPrompt {
        TranscriptPrompt {
            name: name.to_string(),
            text: text.to_string(),
        }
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
