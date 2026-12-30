use speedwave_runtime::api::harness_session::TurnUsage;

const USAGE_INPUT_TOKENS: &str = "input_tokens";
const USAGE_OUTPUT_TOKENS: &str = "output_tokens";
const USAGE_CACHE_READ_TOKENS: &str = "cache_read_input_tokens";
const USAGE_CACHE_WRITE_TOKENS: &str = "cache_creation_input_tokens";

pub(crate) fn is_sidechain_event(parsed: &serde_json::Value) -> bool {
    !parsed["parent_tool_use_id"].is_null() || parsed["isSidechain"].as_bool() == Some(true)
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
