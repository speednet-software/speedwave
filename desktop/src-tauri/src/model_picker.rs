use std::sync::Arc;

use speedwave_runtime::api::chat::{build_picker, plan_for, ChatService, ModelPicker};
use speedwave_runtime::api::settings::{self, ProjectSettings};

use crate::types::check_project;

pub(crate) fn picker_for(
    project_settings: &ProjectSettings,
    chat: &ChatService,
    project: &str,
) -> Result<Option<ModelPicker>, String> {
    let summary = crate::containers_cmd::active_provider_summary_from(project_settings)?;
    if !summary.kind.is_anthropic() {
        return Err("the model picker rows exist for Anthropic providers only".to_string());
    }
    let info = chat.ready_session_info(project);
    let plan = plan_for(summary.kind, info.as_ref());
    Ok(info.as_ref().and_then(|info| build_picker(info, plan)))
}

#[tauri::command]
pub(crate) fn list_model_picker(
    project: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<Option<ModelPicker>, String> {
    check_project(&project)?;
    let mut project_settings = settings::load(&project)
        .map_err(|e| e.to_string())?
        .settings;
    crate::llm_cmd::restrict_to_llm_policy(&mut project_settings)?;
    picker_for(&project_settings, state.inner(), &project)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::chat::PickerRow;
    use speedwave_runtime::api::config;
    use speedwave_runtime::api::config::LlmProviderKind;
    use speedwave_runtime::api::defaults::canonical_anthropic_model_id;

    fn idle_chat() -> Arc<ChatService> {
        crate::chat_host::test_service()
    }

    #[test]
    fn a_project_without_a_tab_gets_no_picker_rows() {
        let cfg = anthropic_oauth_config();
        assert_eq!(picker_for(&cfg, &idle_chat(), "proj").unwrap(), None);
    }

    #[test]
    fn canonical_model_id_matches_ts() {
        let spec = include_str!("../../src/src/app/models/model-picker.spec.ts");
        let start = spec
            .find("const CANONICAL_CASES")
            .expect("model-picker.spec.ts must keep the CANONICAL_CASES table");
        let table = &spec[start..];
        let table = &table[..table.find("\n];").expect("CANONICAL_CASES must close")];
        let mut cases = 0;
        for line in table.lines().filter(|l| l.trim_start().starts_with("['")) {
            let parts: Vec<&str> = line.split('\'').collect();
            assert_eq!(parts.len(), 5, "unparsable case line: {line}");
            assert_eq!(
                canonical_anthropic_model_id(parts[1]),
                parts[3],
                "Rust and TS disagree on {line}"
            );
            cases += 1;
        }
        assert!(cases >= 10, "parsed only {cases} shared cases");
    }

    #[test]
    fn model_picker_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/model-picker.ts");
        let picker = ModelPicker {
            rows: vec![PickerRow {
                id: "claude-opus-5-5".to_string(),
                wire_id: "claude-opus-5-5".to_string(),
                is_default: true,
                display_name: None,
                description: None,
                requires_usage_credits: false,
                effort_levels: Vec::new(),
                default_effort: None,
            }],
        };
        let fields = |value: serde_json::Value| {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort_unstable();
            keys
        };
        let ts_fields = |name: &str| {
            let marker = format!("export interface {name} {{");
            let idx = ts
                .find(&marker)
                .unwrap_or_else(|| panic!("missing `{marker}`"));
            let body = ts[idx + marker.len()..].split("\n}").next().unwrap();
            let mut keys: Vec<&str> = body
                .lines()
                .filter_map(|l| l.split(':').next())
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('/') && !s.starts_with('*'))
                .collect();
            keys.sort_unstable();
            keys
        };
        assert_eq!(
            fields(serde_json::to_value(&picker.rows[0]).unwrap()),
            ts_fields("ModelPickerRow")
        );
        assert_eq!(
            fields(serde_json::to_value(&picker).unwrap()),
            ts_fields("ModelPicker")
        );
    }

    fn anthropic_oauth_config() -> ProjectSettings {
        ProjectSettings {
            claude: Some(config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(config::LlmConfig {
                    schema_version: Some(config::LLM_SCHEMA_VERSION),
                    providers: vec![config::LlmProviderEntry {
                        id: config::ANTHROPIC_PROVIDER_ID.to_string(),
                        kind: LlmProviderKind::AnthropicOauth,
                        base_url: None,
                        model: None,
                        has_api_key: false,
                        context_tokens: None,
                        has_custom_headers: false,
                    }],
                    active: Some(config::LlmActive {
                        provider_id: config::ANTHROPIC_PROVIDER_ID.to_string(),
                        model: None,
                    }),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn picker_rows_exist_for_anthropic_providers_only() {
        let mut cfg = anthropic_oauth_config();
        let llm = cfg.claude.as_mut().unwrap().llm.as_mut().unwrap();
        llm.providers[0].kind = LlmProviderKind::Local;
        llm.providers[0].base_url = Some("http://host.docker.internal:11434".to_string());

        let err = picker_for(&cfg, &idle_chat(), "proj").unwrap_err();
        assert!(err.contains("Anthropic providers only"), "{err}");
    }
}
