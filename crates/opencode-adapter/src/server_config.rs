use serde_json::{json, Map, Value};

use crate::llm_file::{LlmFile, LlmModel, LlmProvider, ProviderKind};
use crate::permission::Mode;

pub(crate) const CALLER_HEADER: &str = "x-speedwave-proxy-auth";
const PLACEHOLDER_KEY: &str = "speedwave";
const ANTHROPIC_PACKAGE: &str = "@opencode/ai/providers/anthropic";
const OPENAI_PACKAGE: &str = "@opencode/ai/providers/openai/responses";
const CUSTOM_PACKAGE: &str = "@opencode/ai/providers/anthropic-compatible";

pub(crate) fn server_config(file: &LlmFile, mode: Mode) -> Value {
    let providers: Map<String, Value> = file
        .providers
        .iter()
        .map(|provider| (provider.name.clone(), provider_config(provider)))
        .collect();
    json!({
        "permissions": mode.rules(),
        "providers": providers,
    })
}

fn provider_config(provider: &LlmProvider) -> Value {
    let models: Map<String, Value> = provider
        .models
        .iter()
        .map(|model| (model.id.clone(), model_config(model)))
        .collect();
    json!({
        "name": provider.display_name.as_deref().unwrap_or(&provider.name),
        "package": package_of(provider.kind),
        "settings": settings_of(provider),
        "headers": { CALLER_HEADER: format!("{{file:{}}}", provider.caller_token_file) },
        "models": models,
    })
}

fn package_of(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Anthropic => ANTHROPIC_PACKAGE,
        ProviderKind::Openai => OPENAI_PACKAGE,
        ProviderKind::Custom => CUSTOM_PACKAGE,
    }
}

fn settings_of(provider: &LlmProvider) -> Value {
    let mut settings = json!({ "baseURL": provider.base_url, "apiKey": PLACEHOLDER_KEY });
    if provider.kind == ProviderKind::Openai {
        settings["transport"] = json!("http");
        settings["encoding"] = json!("none");
    }
    settings
}

fn model_config(model: &LlmModel) -> Value {
    json!({
        "modelID": model.id,
        "name": model.name.as_deref().unwrap_or(&model.id),
        "limit": { "context": model.context_window },
    })
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

    use super::*;
    use crate::llm_file::parse_llm_file;
    use crate::system_config::system_config;

    fn file() -> LlmFile {
        parse_llm_file(
            &json!({"providers": [
                {"name": "sw-anthropic", "kind": "anthropic", "base_url": "http://proxy:4000/v1",
                 "caller_token_file": "/run/speedwave/secrets/caller-token",
                 "models": [{"id": "claude-sonnet-5-5", "context_window": 200000}]},
                {"name": "sw-openai", "kind": "openai", "base_url": "http://proxy:4000/r/openai/v1",
                 "caller_token_file": "/run/speedwave/secrets/caller-token",
                 "models": [{"id": "gpt-5", "name": "GPT 5", "context_window": 400000}]},
                {"name": "sw-local", "display_name": "Local", "kind": "custom", "base_url": "http://proxy:4000/v1",
                 "caller_token_file": "/run/speedwave/secrets/caller-token",
                 "models": [{"id": "local/qwen3:32b", "context_window": 32768}]}
            ]})
            .to_string(),
        )
        .unwrap()
    }

    #[test]
    fn each_kind_gets_its_package_and_the_proxy_address() {
        let config = server_config(&file(), Mode::AllowAll);
        let providers = &config["providers"];

        assert_eq!(providers["sw-anthropic"]["package"], ANTHROPIC_PACKAGE);
        assert_eq!(providers["sw-openai"]["package"], OPENAI_PACKAGE);
        assert_eq!(providers["sw-local"]["package"], CUSTOM_PACKAGE);
        assert_eq!(
            providers["sw-local"]["settings"]["baseURL"],
            "http://proxy:4000/v1"
        );
        assert_eq!(providers["sw-local"]["name"], "Local");
    }

    #[test]
    fn openai_uses_plain_http_and_unencoded_bodies() {
        let config = server_config(&file(), Mode::AllowAll);

        assert_eq!(
            config["providers"]["sw-openai"]["settings"]["transport"],
            "http"
        );
        assert_eq!(
            config["providers"]["sw-openai"]["settings"]["encoding"],
            "none"
        );
        assert!(config["providers"]["sw-anthropic"]["settings"]
            .get("transport")
            .is_none());
    }

    #[test]
    fn the_caller_token_is_a_file_reference_and_the_key_is_a_placeholder() {
        let text = server_config(&file(), Mode::AllowAll).to_string();

        assert!(text.contains("{file:/run/speedwave/secrets/caller-token}"));
        assert!(text.contains(CALLER_HEADER));
        assert_eq!(
            server_config(&file(), Mode::AllowAll)["providers"]["sw-local"]["settings"]["apiKey"],
            PLACEHOLDER_KEY
        );
    }

    #[test]
    fn a_model_is_declared_under_its_wire_id_with_its_context_window() {
        let config = server_config(&file(), Mode::AllowAll);
        let model = &config["providers"]["sw-local"]["models"]["local/qwen3:32b"];

        assert_eq!(model["modelID"], "local/qwen3:32b");
        assert_eq!(model["limit"]["context"], 32768);
        assert_eq!(
            config["providers"]["sw-openai"]["models"]["gpt-5"]["name"],
            "GPT 5"
        );
    }

    #[test]
    fn every_generated_provider_passes_the_system_policy() {
        let allowed = system_config()["policies"][1]["resource"].clone();
        let prefix = allowed.as_str().unwrap().trim_end_matches('*').to_string();

        let config = server_config(&file(), Mode::AllowAll);

        for name in config["providers"].as_object().unwrap().keys() {
            assert!(name.starts_with(&prefix), "{name}");
        }
    }

    #[test]
    fn the_mode_decides_the_permission_rules() {
        assert_eq!(
            server_config(&file(), Mode::AllowAll)["permissions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            server_config(&file(), Mode::ReadOnly)["permissions"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }
}
