use serde_json::Value;

pub(crate) struct SubagentCall {
    pub(crate) tool_id: String,
    pub(crate) tool_name: String,
    pub(crate) input_json: String,
}

pub(crate) fn subagent_calls(parsed: &Value) -> Vec<SubagentCall> {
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

pub(crate) fn is_sidechain_event(parsed: &Value) -> bool {
    !parsed["parent_tool_use_id"].is_null() || parsed["isSidechain"].as_bool() == Some(true)
}

pub(crate) fn tool_result_text(block: &Value) -> String {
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
