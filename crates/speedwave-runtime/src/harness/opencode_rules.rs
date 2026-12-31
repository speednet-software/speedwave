use super::plugin::HarnessRules;
use speedwave_harness_protocol::MAX_MODEL_LEN;
use speedwave_opencode_adapter::check_session_id;

#[derive(Debug)]
struct OpencodeRules;

static RULES: OpencodeRules = OpencodeRules;

pub(super) fn rules() -> &'static dyn HarnessRules {
    &RULES
}

impl HarnessRules for OpencodeRules {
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
        if !model.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!(
                "model id holds a character outside the printable ASCII range: {model:?}"
            ));
        }
        Ok(())
    }

    fn picker_settings(&self, _user_picker: Option<&serde_json::Value>) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_is_the_one_opencode_writes() {
        assert!(RULES.validate_session_id("ses_2c9af86fd001").is_ok());
        assert!(RULES
            .validate_session_id("550e8400-e29b-41d4-a716-446655440000")
            .is_err());
        assert!(RULES.validate_session_id("../../etc/passwd").is_err());
    }

    #[test]
    fn launch_models_are_printable_ids_without_spaces() {
        for accepted in [
            "claude-sonnet-5",
            "gpt-5.5",
            "openrouter/anthropic/claude-sonnet-5",
            "local/unsloth/Qwen2.5-Coder-32B-Instruct",
        ] {
            assert!(RULES.validate_model(accepted).is_ok(), "{accepted:?}");
        }
        for refused in ["", "a b", "a\nb", "modèle"] {
            assert!(RULES.validate_model(refused).is_err(), "{refused:?}");
        }
        assert!(RULES
            .validate_model(&"a".repeat(MAX_MODEL_LEN + 1))
            .is_err());
    }

    #[test]
    fn the_harness_has_no_model_picker_settings() {
        assert_eq!(
            RULES.picker_settings(Some(&serde_json::json!({"a": 1}))),
            None
        );
    }
}
