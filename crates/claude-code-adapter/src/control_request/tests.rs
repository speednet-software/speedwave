#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use serde_json::json;
use speedwave_harness_protocol::{NormalizedToolInput, ToolKind};

fn make_question_value(question: &str, header: &str) -> serde_json::Value {
    serde_json::json!({
        "question": question,
        "header": header,
        "multiSelect": false,
        "options": [{"label": "Yes", "value": "yes"}, {"label": "No", "value": "no"}],
    })
}

fn build_ask_user_request(questions: Vec<serde_json::Value>) -> ControlRequest {
    ControlRequest {
        request_id: "req".to_string(),
        tool_name: "AskUserQuestion".to_string(),
        input: serde_json::json!({ "questions": questions }),
        tool_use_id: "toolu_multi".to_string(),
        safety_check: None,
    }
}

fn unwrap_ask_message(message: AdapterMessage) -> (String, Vec<Question>, usize) {
    match message {
        AdapterMessage::AskUserQuestion {
            tool_id,
            questions,
            current_index,
        } => (tool_id, questions, current_index),
        other => panic!("expected AskUserQuestion, got {other:?}"),
    }
}

#[test]
fn ask_user_message_one_question() {
    let req = build_ask_user_request(vec![make_question_value("Q1", "H1")]);
    let message = control_request_message(&req).unwrap();
    let (tool_id, questions, current_index) = unwrap_ask_message(message);
    assert_eq!(tool_id, "toolu_multi");
    assert_eq!(current_index, 0);
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].question, "Q1");
    assert_eq!(questions[0].header, "H1");
}

#[test]
fn ask_user_message_two_questions() {
    let req = build_ask_user_request(vec![
        make_question_value("Q1", "H1"),
        make_question_value("Q2", "H2"),
    ]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].question, "Q1");
    assert_eq!(questions[1].question, "Q2");
}

#[test]
fn ask_user_message_three_questions() {
    let req = build_ask_user_request(vec![
        make_question_value("A", ""),
        make_question_value("B", ""),
        make_question_value("C", ""),
    ]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions.len(), 3);
    assert_eq!(
        questions
            .iter()
            .map(|q| q.question.clone())
            .collect::<Vec<_>>(),
        vec!["A".to_string(), "B".to_string(), "C".to_string()]
    );
}

#[test]
fn ask_user_message_four_questions() {
    let req = build_ask_user_request(vec![
        make_question_value("A", ""),
        make_question_value("B", ""),
        make_question_value("C", ""),
        make_question_value("D", ""),
    ]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions.len(), 4);
    assert_eq!(questions[3].question, "D");
}

#[test]
fn ask_user_message_five_questions_truncates_to_cap() {
    let req = build_ask_user_request(vec![
        make_question_value("A", ""),
        make_question_value("B", ""),
        make_question_value("C", ""),
        make_question_value("D", ""),
        make_question_value("E", ""),
    ]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions.len(), MAX_QUESTIONS);
    assert_eq!(questions[0].question, "A");
    assert_eq!(questions[3].question, "D");
}

#[test]
fn ask_user_message_duplicate_question_text_kept_distinct() {
    let req = build_ask_user_request(vec![
        make_question_value("Same?", "H1"),
        make_question_value("Same?", "H2"),
    ]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].question, "Same?");
    assert_eq!(questions[1].question, "Same?");
    assert_eq!(questions[0].header, "H1");
    assert_eq!(questions[1].header, "H2");
}

#[test]
fn ask_user_message_empty_questions_array_returns_none() {
    let req = build_ask_user_request(vec![]);
    assert!(control_request_message(&req).is_none());
}

#[test]
fn ask_user_message_missing_questions_field_treats_input_as_single() {
    let req = ControlRequest {
        request_id: "req_flat".to_string(),
        tool_name: "AskUserQuestion".to_string(),
        input: serde_json::json!({
            "question": "Flat?",
            "header": "Confirm",
            "multiSelect": false,
            "options": [{"label": "Yes"}, {"label": "No"}]
        }),
        tool_use_id: "toolu_flat".to_string(),
        safety_check: None,
    };
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].question, "Flat?");
    assert_eq!(questions[0].options.len(), 2);
}

#[test]
fn ask_user_message_malformed_options_skipped() {
    let req = build_ask_user_request(vec![serde_json::json!({
        "question": "Pick",
        "header": "h",
        "multiSelect": false,
        "options": [
            {"label": "Good", "value": "good"},
            {"value": "no_label"},
            {"label": "Also good"}
        ]
    })]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions[0].options.len(), 2);
    assert_eq!(questions[0].options[0].label, "Good");
    assert_eq!(questions[0].options[1].label, "Also good");
    assert_eq!(questions[0].options[1].value, "Also good");
}

#[test]
fn ask_user_message_unicode_polish() {
    let req = build_ask_user_request(vec![serde_json::json!({
        "question": "Co wolisz?",
        "header": "Wybór 🌊",
        "multiSelect": true,
        "options": [{"label": "Gruszki"}, {"label": "Banany"}]
    })]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions[0].question, "Co wolisz?");
    assert_eq!(questions[0].header, "Wybór 🌊");
    assert!(questions[0].multi_select);
    assert_eq!(questions[0].options[0].label, "Gruszki");
}

#[test]
fn ask_user_message_options_are_capped_at_the_protocol_limit() {
    let options: Vec<serde_json::Value> = (0..MAX_OPTIONS + 5)
        .map(|i| json!({"label": format!("o{i}")}))
        .collect();
    let req = build_ask_user_request(vec![json!({"question": "Pick", "options": options})]);
    let message = control_request_message(&req).unwrap();
    let (_, questions, _) = unwrap_ask_message(message);
    assert_eq!(questions[0].options.len(), MAX_OPTIONS);
    assert_eq!(questions[0].options[0].label, "o0");
}

#[test]
fn a_tool_call_becomes_a_permission_request_with_its_kind_and_input() {
    let req = ControlRequest {
        request_id: "req_42".to_string(),
        tool_name: "Bash".to_string(),
        input: json!({"command": "ls"}),
        tool_use_id: "toolu_bash1".to_string(),
        safety_check: None,
    };
    assert_eq!(
        control_request_message(&req),
        Some(AdapterMessage::PermissionRequest {
            request_id: "req_42".to_string(),
            tool_id: "toolu_bash1".to_string(),
            tool_name: "Bash".to_string(),
            kind: ToolKind::Bash,
            input: NormalizedToolInput::Bash {
                command: "ls".to_string()
            },
            held_reason: None,
        })
    );
}

#[test]
fn a_call_the_safety_check_holds_carries_its_reason() {
    let line = json!({
        "type": "control_request",
        "request_id": "req_3",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "tool_use_id": "toolu_bash2",
            "input": {"command": "ls"},
            "decision_reason": "One subcommand needs manual approval",
            "decision_reason_type": "subcommandResults",
            "classifier_approvable": false
        }
    });
    let req = try_parse_control_request(&line).unwrap();
    let Some(AdapterMessage::PermissionRequest { held_reason, .. }) = control_request_message(&req)
    else {
        panic!("expected a permission request");
    };
    assert_eq!(
        held_reason.as_deref(),
        Some("One subcommand needs manual approval")
    );
}

#[test]
fn a_request_without_its_ids_is_not_a_control_request() {
    let line =
        json!({"type": "control_request", "request_id": "r", "request": {"tool_name": "Bash"}});
    assert!(try_parse_control_request(&line).is_none());
}

#[test]
fn the_log_line_of_a_control_request_carries_the_tool_and_its_id_and_no_content() {
    const SENTINEL: &str = "SENTINEL-997-control";
    let request = try_parse_control_request(&json!({
        "type": "control_request",
        "request_id": "req_1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Write",
            "tool_use_id": "toolu_77",
            "input": {"file_path": format!("/tmp/{SENTINEL}"), "content": SENTINEL},
            "decision_reason_type": "safetyCheck",
            "decision_reason": SENTINEL,
        },
    }))
    .unwrap();

    let line = request.log_line();

    assert_eq!(line, "control request Write (toolu_77)");
    assert!(!line.contains("SENTINEL-997"));
}
