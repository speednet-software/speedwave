#![expect(
    clippy::expect_used,
    reason = "test assertions may unwrap and expect freely"
)]

use super::control::generated_title;
use super::*;

#[test]
fn a_generated_title_is_the_trimmed_title_of_the_answer_and_nothing_else() {
    assert_eq!(
        generated_title(&serde_json::json!({"title": "  Auth login fix "})).as_deref(),
        Some("Auth login fix")
    );
    for answer in [
        serde_json::json!({}),
        serde_json::json!({"title": ""}),
        serde_json::json!({"title": "   "}),
        serde_json::json!({"title": 7}),
        serde_json::json!(null),
    ] {
        assert_eq!(generated_title(&answer), None, "{answer}");
    }
}

#[test]
fn the_tool_input_keeps_its_snake_case_wire_form_for_the_adapter_side_and_camel_case_for_the_front()
{
    let input: speedwave_harness_protocol::NormalizedToolInput = serde_json::from_value(
        serde_json::json!({"kind":"task_create","subject":"s","description":"d","active_form":"Doing"}),
    )
    .expect("valid input");
    let shown = serde_json::to_value(ToolInput::from(input)).expect("serializable");
    assert_eq!(shown["activeForm"], "Doing");
    assert!(shown.get("active_form").is_none());
    assert_eq!(shown["kind"], "task_create");
}

#[test]
fn the_tool_input_reads_back_what_it_serialized_for_the_front() {
    let input: speedwave_harness_protocol::NormalizedToolInput = serde_json::from_value(
        serde_json::json!({"kind":"todo_write","todos":[{"content":"c","status":"s","active_form":"Doing"}]}),
    )
    .expect("valid input");
    let shown = serde_json::to_value(ToolInput::from(input.clone())).expect("serializable");
    assert_eq!(shown["todos"][0]["activeForm"], "Doing");

    let read: ToolInput = serde_json::from_value(shown).expect("readable");

    assert_eq!(read.normalized(), &input);
}
