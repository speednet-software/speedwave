use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::{json, Value};
use speedwave_browser_protocol::{ErrorCode, ScreenshotOutput};

use crate::decide::Denial;

/// MCP result of a successful call.
pub fn success_result(output: Value) -> Value {
    let text = serde_json::to_string_pretty(&output).unwrap_or_default();
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": output,
    })
}

/// MCP result of a screenshot.
pub fn screenshot_result(shot: &ScreenshotOutput) -> Result<Value, ErrorCode> {
    let bytes = URL_SAFE_NO_PAD
        .decode(shot.image.as_str())
        .map_err(|_| ErrorCode::Internal)?;
    let output = json!({
        "tabRef": shot.tab.as_str(),
        "origin": shot.origin.as_str(),
        "width": shot.width,
        "height": shot.height,
        "maskedAreas": shot.masked,
    });
    let text = serde_json::to_string_pretty(&output).unwrap_or_default();
    Ok(json!({
        "content": [
            { "type": "text", "text": text },
            { "type": "image", "data": STANDARD.encode(bytes), "mimeType": "image/jpeg" },
        ],
        "structuredContent": output,
    }))
}

/// MCP result of a refused call.
pub fn error_result(denial: &Denial) -> Value {
    json!({
        "content": [{ "type": "text", "text": format!("Error: {}", denial.message) }],
        "isError": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_browser_protocol::{JpegImage, Origin, TabRef};

    #[test]
    fn a_screenshot_carries_the_fields_as_text_and_the_jpeg_as_image_content() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xDB, 0xFB, 0xEF, 0xBE];
        let shot = ScreenshotOutput {
            tab: TabRef::new("t1").unwrap_or_else(|_| panic!("tab")),
            origin: Origin::new("https://example.com").unwrap_or_else(|_| panic!("origin")),
            image: JpegImage::new(URL_SAFE_NO_PAD.encode(jpeg)).unwrap_or_else(|_| panic!("jpeg")),
            width: 1280,
            height: 720,
            masked: 3,
            frame_origins: Vec::new(),
        };
        let result = screenshot_result(&shot).unwrap_or_else(|_| panic!("result"));
        let fields = json!({
            "tabRef": "t1",
            "origin": "https://example.com",
            "width": 1280,
            "height": 720,
            "maskedAreas": 3,
        });
        assert_eq!(result["structuredContent"], fields);
        let content = result["content"].as_array().cloned().unwrap_or_default();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "text");
        let text = content[0]["text"].as_str().unwrap_or_default();
        assert_eq!(serde_json::from_str::<Value>(text).ok(), Some(fields));
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["mimeType"], "image/jpeg");
        assert_eq!(content[1]["data"], "/9j/2/vvvg==");
        assert!(result.get("isError").is_none());
    }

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
