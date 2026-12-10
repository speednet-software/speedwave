use serde_json::{json, Value};

use crate::decide::Denial;

/// MCP result of a successful call: the output as JSON text and as `structuredContent`.
pub fn success_result(output: Value) -> Value {
    let text = serde_json::to_string_pretty(&output).unwrap_or_default();
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": output,
    })
}

/// MCP result of a denied or failed call, the shape of `errorResult` in mcp-servers/shared.
pub fn error_result(denial: &Denial) -> Value {
    json!({
        "content": [{ "type": "text", "text": format!("Error: {}", denial.message) }],
        "isError": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_browser_protocol::ErrorCode;

    #[test]
    fn a_success_carries_the_output_as_text_and_structured_content() {
        let output = json!({"count": 0, "tabs": []});
        let result = success_result(output.clone());
        assert_eq!(result["structuredContent"], output);
        assert_eq!(result["content"][0]["type"], "text");
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        assert_eq!(serde_json::from_str::<Value>(text).ok(), Some(output));
        assert!(result.get("isError").is_none());
    }

    #[test]
    fn an_error_is_the_shared_error_result_shape() {
        let denial = Denial {
            code: ErrorCode::NoSession,
            message: "Ask the user.".into(),
        };
        assert_eq!(
            error_result(&denial),
            json!({"content": [{"type": "text", "text": "Error: Ask the user."}], "isError": true})
        );
    }
}
