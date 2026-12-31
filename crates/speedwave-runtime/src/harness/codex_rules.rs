use super::plugin::HarnessRules;
use speedwave_claude_code_adapter::check_session_id;
use speedwave_harness_protocol::MAX_MODEL_LEN;

#[derive(Debug)]
struct CodexRules;

static RULES: CodexRules = CodexRules;

pub(super) fn rules() -> &'static dyn HarnessRules {
    &RULES
}

impl HarnessRules for CodexRules {
    fn validate_session_id(&self, id: &str) -> Result<(), String> {
        check_session_id(id).map_err(|e| e.to_string())
    }

    fn validate_model(&self, model: &str) -> Result<(), String> {
        if model.is_empty() {
            return Err("model id must not be empty".to_string());
        }
        if model.len() > MAX_MODEL_LEN {
            return Err(format!("model id too long (max {MAX_MODEL_LEN} chars)"));
        }
        if model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b':'))
        {
            Ok(())
        } else {
            Err(format!("not a Codex model id: {model}"))
        }
    }

    fn picker_settings(&self, _user_picker: Option<&serde_json::Value>) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_is_a_lowercase_uuid() {
        assert!(RULES
            .validate_session_id("0195f1c4-7e2a-7b3c-9d4e-5f6a7b8c9d0e")
            .is_ok());
        for refused in [
            "",
            "../../etc/passwd",
            "0195F1C4-7E2A-7B3C-9D4E-5F6A7B8C9D0E",
        ] {
            assert!(RULES.validate_session_id(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn launch_models_are_plain_model_slugs() {
        for accepted in ["gpt-5.5", "gpt-5.3-codex", "o3"] {
            assert!(RULES.validate_model(accepted).is_ok(), "{accepted:?}");
        }
        assert!(RULES
            .validate_model(&"a".repeat(MAX_MODEL_LEN + 1))
            .is_err());
        for refused in [
            "",
            "gpt 5",
            "gpt-5\nx",
            "openrouter/z-ai/glm-5.2",
            "gpt-5;ls",
        ] {
            assert!(RULES.validate_model(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn codex_has_no_model_picker_settings() {
        assert_eq!(RULES.picker_settings(None), None);
    }
}
