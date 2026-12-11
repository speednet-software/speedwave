use serde_json::Value;

pub(crate) const ADD_TAB_HINT: &str =
    "Ask the user to add the tab in the Speedwave panel in Chrome.";

const MAX_RECEIVED_LENGTH: usize = 200;

#[derive(Debug, Clone, Copy)]
pub(crate) struct TeachingMessage<'a> {
    pub(crate) param_name: Option<&'a str>,
    pub(crate) received: Option<&'a Value>,
    pub(crate) correct_value_tool: Option<&'a str>,
    pub(crate) next_step: &'a str,
}

pub(crate) fn build_teaching_message(message: &TeachingMessage<'_>) -> String {
    let mut parts = Vec::new();
    if let Some(param) = message.param_name {
        parts.push(match message.received {
            Some(received) => format!("Invalid {param} (received: {}).", summarize(received)),
            None => format!("Invalid {param}."),
        });
    }
    if let Some(tool) = message.correct_value_tool {
        parts.push(format!("Get a valid value from {tool}."));
    }
    parts.push(message.next_step.to_string());
    parts.join(" ")
}

fn summarize(value: &Value) -> String {
    let rendered = match value {
        Value::String(text) => format!("\"{text}\""),
        other => other.to_string(),
    };
    if rendered.chars().count() <= MAX_RECEIVED_LENGTH {
        rendered
    } else {
        let cut: String = rendered.chars().take(MAX_RECEIVED_LENGTH).collect();
        format!("{cut}...")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_parts_come_in_the_shared_order() {
        let received = json!("t.1");
        let text = build_teaching_message(&TeachingMessage {
            param_name: Some("tabRef"),
            received: Some(&received),
            correct_value_tool: Some("listTabs"),
            next_step: ADD_TAB_HINT,
        });
        assert_eq!(
            text,
            "Invalid tabRef (received: \"t.1\"). Get a valid value from listTabs. Ask the user to add the tab in the Speedwave panel in Chrome."
        );
    }

    #[test]
    fn only_the_next_step_when_nothing_else_is_known() {
        let text = build_teaching_message(&TeachingMessage {
            param_name: None,
            received: None,
            correct_value_tool: None,
            next_step: ADD_TAB_HINT,
        });
        assert_eq!(text, ADD_TAB_HINT);
    }

    #[test]
    fn long_and_non_string_values_are_summarized() {
        let long = json!("x".repeat(500));
        let text = build_teaching_message(&TeachingMessage {
            param_name: Some("tabRef"),
            received: Some(&long),
            correct_value_tool: None,
            next_step: "Retry.",
        });
        assert!(text.contains(&format!("\"{}...", "x".repeat(199))));
        let number = json!(5);
        let text = build_teaching_message(&TeachingMessage {
            param_name: Some("tabRef"),
            received: Some(&number),
            correct_value_tool: None,
            next_step: "Retry.",
        });
        assert_eq!(text, "Invalid tabRef (received: 5). Retry.");
        let text = build_teaching_message(&TeachingMessage {
            param_name: Some("tabRef"),
            received: None,
            correct_value_tool: None,
            next_step: "Retry.",
        });
        assert_eq!(text, "Invalid tabRef. Retry.");
    }

    #[test]
    fn unicode_is_cut_on_characters() {
        let text = summarize(&json!("ą".repeat(300)));
        assert!(text.ends_with("..."));
        assert_eq!(text.chars().count(), MAX_RECEIVED_LENGTH + 3);
    }
}
