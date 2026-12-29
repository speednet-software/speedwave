#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use speedwave_harness_protocol::MAX_ANSWER_BYTES;

fn request(input: Value) -> ControlRequest {
    ControlRequest {
        request_id: "req_t".to_string(),
        tool_name: "AskUserQuestion".to_string(),
        input,
        tool_use_id: "toolu_t".to_string(),
        safety_check: None,
    }
}

fn question(text: &str) -> Question {
    Question {
        question: text.to_string(),
        header: String::new(),
        options: Vec::new(),
        multi_select: false,
    }
}

fn partial(texts: &[&str]) -> PartialAnswers {
    let questions: Vec<Question> = texts.iter().map(|t| question(t)).collect();
    let raw: Vec<Value> = texts.iter().map(|t| json!({ "question": t })).collect();
    PartialAnswers::new(request(json!({ "questions": raw })), questions)
}

fn answered(texts: &[&str], answers: &[&str]) -> PartialAnswers {
    let mut partial = partial(texts);
    for (index, answer) in answers.iter().enumerate() {
        partial.fill(index, answer).unwrap();
    }
    partial
}

#[test]
fn a_user_message_has_the_stream_json_shape() {
    let msg = user_message(&[WireContentBlock::Text {
        text: "test msg".to_string(),
    }]);
    assert_eq!(msg["type"], "user");
    assert_eq!(msg["message"]["role"], "user");
    assert!(msg.get("parent_tool_use_id").is_none());
    let items = msg["message"]["content"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["type"], "text");
    assert_eq!(items[0]["text"], "test msg");
}

#[test]
fn a_user_message_keeps_special_characters_and_paste_references() {
    let text = "hello \"world\" \n\ttab\n\n@/workspace/.speedwave/pastes/paste-123.png";
    let msg = user_message(&[WireContentBlock::Text {
        text: text.to_string(),
    }]);
    assert_eq!(msg["message"]["content"][0]["text"], text);
    assert!(!msg.to_string().contains("\"image\""));
}

#[test]
fn the_interrupt_request_names_its_subtype_and_id() {
    assert_eq!(
        interrupt_request("req_interrupt_1"),
        json!({
            "type": "control_request",
            "request_id": "req_interrupt_1",
            "request": { "subtype": "interrupt" },
        })
    );
}

#[test]
fn an_allowed_call_echoes_its_input_back() {
    let req = ControlRequest {
        request_id: "req_42".to_string(),
        tool_name: "Read".to_string(),
        input: json!({"file_path": "/tmp/test.rs"}),
        tool_use_id: "toolu_read1".to_string(),
        safety_check: None,
    };
    let resp = permission_response(&req, &PermissionDecision::Allow);
    assert_eq!(resp["type"], "control_response");
    assert_eq!(resp["response"]["subtype"], "success");
    assert_eq!(resp["response"]["request_id"], "req_42");
    assert_eq!(resp["response"]["response"]["behavior"], "allow");
    assert_eq!(
        resp["response"]["response"]["updatedInput"]["file_path"],
        "/tmp/test.rs"
    );
}

#[test]
fn a_denied_call_carries_the_reason_and_no_input() {
    let req = request(json!({"command": "ls"}));
    let resp = permission_response(
        &req,
        &PermissionDecision::Deny {
            message: "not now".to_string(),
        },
    );
    assert_eq!(resp["response"]["request_id"], "req_t");
    assert_eq!(resp["response"]["response"]["behavior"], "deny");
    assert_eq!(resp["response"]["response"]["message"], "not now");
    assert!(resp["response"]["response"].get("updatedInput").is_none());
}

#[test]
fn the_answers_map_holds_every_answer_and_keeps_the_questions() {
    let partial = answered(&["Q1", "Q2", "Q3"], &["a", "b", "c"]);
    let resp = partial.response().unwrap();
    assert_eq!(resp["type"], "control_response");
    assert_eq!(resp["response"]["subtype"], "success");
    assert_eq!(resp["response"]["request_id"], "req_t");
    assert_eq!(resp["response"]["response"]["behavior"], "allow");
    let updated = &resp["response"]["response"]["updatedInput"];
    assert_eq!(updated["answers"]["Q1"], "a");
    assert_eq!(updated["answers"]["Q2"], "b");
    assert_eq!(updated["answers"]["Q3"], "c");
    assert_eq!(updated["questions"].as_array().map(Vec::len), Some(3));
}

#[test]
fn a_multi_select_answer_passes_through_as_given() {
    let resp = answered(&["Pick"], &["A, B"]).response().unwrap();
    assert_eq!(
        resp["response"]["response"]["updatedInput"]["answers"]["Pick"],
        "A, B"
    );
}

#[test]
fn duplicate_question_text_fails_closed() {
    let err = answered(&["Same?", "Same?"], &["first", "second"])
        .response()
        .unwrap_err();
    assert!(err.to_string().contains("duplicate question text"), "{err}");
}

#[test]
fn a_question_is_complete_only_when_every_slot_is_filled() {
    let mut partial = partial(&["Q1", "Q2"]);
    assert!(matches!(partial.fill(1, "b").unwrap(), Fill::Pending));
    assert!(matches!(partial.fill(0, "a").unwrap(), Fill::Complete));
}

#[test]
fn an_invalid_or_repeated_slot_is_refused_and_changes_nothing() {
    let mut partial = partial(&["Q1"]);
    let out_of_range = partial.fill(5, "x").unwrap_err();
    assert!(out_of_range
        .to_string()
        .contains("invalid question index 5"));
    partial.fill(0, "first").unwrap();
    let repeated = partial.fill(0, "second").unwrap_err();
    assert!(repeated.to_string().contains("already answered"));
    let resp = partial.response().unwrap();
    assert_eq!(
        resp["response"]["response"]["updatedInput"]["answers"]["Q1"],
        "first"
    );
}

#[test]
fn a_cleared_slot_can_be_answered_again() {
    let mut partial = partial(&["Q1"]);
    partial.fill(0, "first").unwrap();
    partial.clear(0);
    assert!(matches!(partial.fill(0, "again").unwrap(), Fill::Complete));
}

#[test]
fn an_answers_map_over_the_wire_cap_is_refused() {
    let big = "x".repeat(MAX_ANSWER_BYTES);
    let texts: Vec<String> = (0..8).map(|i| format!("Q{i}")).collect();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let answers: Vec<&str> = refs.iter().map(|_| big.as_str()).collect();
    let err = answered(&refs, &answers).response().unwrap_err();
    assert!(err.to_string().contains("byte cap"), "{err}");
}
