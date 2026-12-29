mod picker;

use super::plugin::HarnessRules;
use crate::defaults::{CLAUDE_CODE_MODEL_ALIASES, ONE_MILLION_SUFFIX};
use speedwave_claude_code_adapter::{check_session_id, normalize_tool_input, tool_kind};
use speedwave_harness_protocol::{NormalizedToolInput, ToolKind, MAX_MODEL_LEN};

#[derive(Debug)]
struct ClaudeCodeRules;

static RULES: ClaudeCodeRules = ClaudeCodeRules;

pub(super) fn rules() -> &'static dyn HarnessRules {
    &RULES
}

impl HarnessRules for ClaudeCodeRules {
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
        let base = model.strip_suffix(ONE_MILLION_SUFFIX).unwrap_or(model);
        if CLAUDE_CODE_MODEL_ALIASES.contains(&base) || is_claude_wire_id(base) {
            Ok(())
        } else {
            Err(format!("not an Anthropic model id or alias: {model}"))
        }
    }

    fn picker_settings(&self, user_picker: Option<&serde_json::Value>) -> Option<String> {
        picker::picker_settings_arg(user_picker)
    }
}

fn is_claude_wire_id(id: &str) -> bool {
    id.starts_with("claude-")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// Kind and input of a tool call that a Claude Code transcript file recorded.
pub fn claude_code_tool(tool_name: &str, input_json: &str) -> (ToolKind, NormalizedToolInput) {
    (
        tool_kind(tool_name),
        normalize_tool_input(tool_name, input_json),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_is_a_lowercase_uuid() {
        assert!(RULES
            .validate_session_id("550e8400-e29b-41d4-a716-446655440000")
            .is_ok());
        for refused in [
            "",
            "550E8400-e29b-41d4-a716-446655440000",
            "../../etc/passwd",
            "550e8400-e29b-41d4-a716",
            "550e8400-e29b-41d4-a716-44665544000g",
            "550e8400-e29b-41d4-a716-4466554400001",
        ] {
            assert!(RULES.validate_session_id(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn launch_models_are_aliases_or_claude_wire_ids() {
        assert!(RULES.validate_model("opus").is_ok());
        assert!(RULES.validate_model("claude-opus-4-8[1m]").is_ok());
        assert!(RULES.validate_model("").is_err());
        assert!(RULES
            .validate_model(&"a".repeat(MAX_MODEL_LEN + 1))
            .is_err());
        for refused in [
            "gpt-5",
            "llama3.3",
            "claude-a b",
            "claude-a\nb",
            "openrouter/z-ai/glm-5.2",
        ] {
            assert!(RULES.validate_model(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn a_claude_code_transcript_call_gets_its_kind_and_normalized_input() {
        let (kind, input) = claude_code_tool("Bash", r#"{"command":"ls"}"#);

        assert_eq!(kind, ToolKind::Bash);
        assert_eq!(
            input,
            NormalizedToolInput::Bash {
                command: "ls".to_string()
            }
        );
    }
}
