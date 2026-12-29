use serde::{Deserialize, Serialize};
use speedwave_runtime::api::harness_session::TurnUsage;

const USAGE_INPUT_TOKENS: &str = "input_tokens";
const USAGE_OUTPUT_TOKENS: &str = "output_tokens";
const USAGE_CACHE_READ_TOKENS: &str = "cache_read_input_tokens";
const USAGE_CACHE_WRITE_TOKENS: &str = "cache_creation_input_tokens";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubagentCall {
    pub(crate) tool_id: String,
    pub(crate) tool_name: String,
    pub(crate) input_json: String,
}

pub(crate) fn subagent_calls(parsed: &serde_json::Value) -> Vec<SubagentCall> {
    let Some(blocks) = parsed["message"]["content"].as_array() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|b| b["type"].as_str() == Some("tool_use"))
        .filter_map(|b| {
            let tool_id = b["id"].as_str().filter(|s| !s.is_empty())?;
            let tool_name = b["name"].as_str().filter(|s| !s.is_empty())?;
            let input = &b["input"];
            Some(SubagentCall {
                tool_id: tool_id.to_string(),
                tool_name: tool_name.to_string(),
                input_json: if input.is_object() {
                    input.to_string()
                } else {
                    "{}".to_string()
                },
            })
        })
        .collect()
}

pub(crate) fn is_sidechain_event(parsed: &serde_json::Value) -> bool {
    !parsed["parent_tool_use_id"].is_null() || parsed["isSidechain"].as_bool() == Some(true)
}

pub(crate) fn tool_result_text(block: &serde_json::Value) -> String {
    if let Some(s) = block["content"].as_str() {
        s.to_string()
    } else if let Some(arr) = block["content"].as_array() {
        arr.iter()
            .filter(|b| b["type"].as_str() == Some("text"))
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    }
}

pub(crate) fn turn_usage_from_jsonl(usage: &serde_json::Value) -> Option<TurnUsage> {
    let obj = usage.as_object()?;
    let read = |k: &str| obj.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    Some(TurnUsage {
        input_tokens: read(USAGE_INPUT_TOKENS),
        output_tokens: read(USAGE_OUTPUT_TOKENS),
        cache_read_tokens: read(USAGE_CACHE_READ_TOKENS),
        cache_write_tokens: read(USAGE_CACHE_WRITE_TOKENS),
    })
}

pub(crate) fn plus(a: TurnUsage, b: TurnUsage) -> TurnUsage {
    TurnUsage {
        input_tokens: a.input_tokens + b.input_tokens,
        output_tokens: a.output_tokens + b.output_tokens,
        cache_read_tokens: a.cache_read_tokens + b.cache_read_tokens,
        cache_write_tokens: a.cache_write_tokens + b.cache_write_tokens,
    }
}
