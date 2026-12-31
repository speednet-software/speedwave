use super::*;
use serde_json::json;

fn open() -> Mapper {
    let mut mapper = Mapper::default();
    mapper.bind("th".to_string(), Some("gpt-x".to_string()));
    mapper.begin_turn();
    mapper.learn_turn_id("tu");
    mapper
}

fn note(mapper: &mut Mapper, method: &str, mut params: Value) -> Vec<AdapterMessage> {
    params["threadId"] = json!("th");
    params["turnId"] = json!("tu");
    mapper.on_notification(method, &params)
}

fn texts(messages: &[AdapterMessage]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|m| match m {
            AdapterMessage::Text { content } | AdapterMessage::Thinking { content } => {
                Some(content.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn deltas_stream_as_text_and_the_completed_item_adds_nothing() {
    let mut mapper = open();
    let a = note(
        &mut mapper,
        "item/agentMessage/delta",
        json!({"itemId": "m", "delta": "Hel"}),
    );
    let b = note(
        &mut mapper,
        "item/agentMessage/delta",
        json!({"itemId": "m", "delta": "lo"}),
    );
    let done = note(
        &mut mapper,
        "item/completed",
        json!({"item": {"type": "agentMessage", "id": "m", "text": "Hello"}}),
    );
    assert_eq!(texts(&a), ["Hel"]);
    assert_eq!(texts(&b), ["lo"]);
    assert!(done.is_empty());
}

#[test]
fn a_message_that_never_streamed_is_emitted_when_it_completes() {
    let mut mapper = open();
    let done = note(
        &mut mapper,
        "item/completed",
        json!({"item": {"type": "agentMessage", "id": "m", "text": "Hi"}}),
    );
    assert_eq!(texts(&done), ["Hi"]);
}

#[test]
fn two_messages_in_a_row_are_separated_by_a_blank_line() {
    let mut mapper = open();
    let _ = note(
        &mut mapper,
        "item/agentMessage/delta",
        json!({"itemId": "a", "delta": "one"}),
    );
    let second = note(
        &mut mapper,
        "item/agentMessage/delta",
        json!({"itemId": "b", "delta": "two"}),
    );
    assert_eq!(texts(&second), ["\n\ntwo"]);
}

#[test]
fn reasoning_summary_deltas_are_thinking_with_a_break_between_parts() {
    let mut mapper = open();
    let first = note(
        &mut mapper,
        "item/reasoning/summaryTextDelta",
        json!({"itemId": "r", "delta": "a", "summaryIndex": 0}),
    );
    let brk = note(
        &mut mapper,
        "item/reasoning/summaryPartAdded",
        json!({"itemId": "r", "summaryIndex": 1}),
    );
    assert!(matches!(&first[0], AdapterMessage::Thinking { content } if content == "a"));
    assert!(matches!(&brk[0], AdapterMessage::Thinking { content } if content == "\n\n"));
}

#[test]
fn reasoning_that_never_streamed_is_emitted_from_its_summary_at_completion() {
    let mut mapper = open();
    let done = note(
        &mut mapper,
        "item/completed",
        json!({"item": {"type": "reasoning", "id": "r", "summary": ["x", "y"], "content": []}}),
    );
    assert!(matches!(&done[0], AdapterMessage::Thinking { content } if content == "x\n\ny"));
}

#[test]
fn a_command_item_gives_start_input_and_result_once() {
    let mut mapper = open();
    let item =
        json!({"type": "commandExecution", "id": "c", "command": "ls", "status": "inProgress"});
    let started = note(&mut mapper, "item/started", json!({"item": item}));
    let done_item = json!({"type": "commandExecution", "id": "c", "command": "ls", "status": "completed", "aggregatedOutput": "ok", "exitCode": 0});
    let done = note(&mut mapper, "item/completed", json!({"item": done_item}));
    assert!(matches!(
        started[0],
        AdapterMessage::ToolStart {
            kind: ToolKind::Bash,
            ..
        }
    ));
    assert!(matches!(
        started[1],
        AdapterMessage::ToolInputComplete { .. }
    ));
    assert_eq!(done.len(), 1);
    assert!(
        matches!(&done[0], AdapterMessage::ToolResult { content, is_error: false, .. } if content == "ok")
    );
}

#[test]
fn a_file_change_is_reported_whole_when_it_completes() {
    let mut mapper = open();
    let item = json!({"type": "fileChange", "id": "f", "status": "completed",
        "changes": [{"path": "a", "kind": {"type": "add"}, "diff": "x"}]});
    assert!(note(&mut mapper, "item/started", json!({"item": item.clone()})).is_empty());
    let done = note(&mut mapper, "item/completed", json!({"item": item}));
    assert_eq!(done.len(), 3);
    assert!(matches!(
        done[0],
        AdapterMessage::ToolStart {
            kind: ToolKind::Write,
            ..
        }
    ));
}

#[test]
fn a_plan_update_is_a_todo_list_call_that_ends_at_once() {
    let mut mapper = open();
    let out = note(
        &mut mapper,
        "turn/plan/updated",
        json!({"plan": [{"step": "s", "status": "pending"}]}),
    );
    assert_eq!(out.len(), 3);
    assert!(matches!(
        out[0],
        AdapterMessage::ToolStart {
            kind: ToolKind::TodoWrite,
            ..
        }
    ));
}

#[test]
fn a_completed_turn_reports_usage_the_last_message_and_the_model() {
    let mut mapper = open();
    let _ = note(
        &mut mapper,
        "item/completed",
        json!({"item": {"type": "agentMessage", "id": "m", "text": "done"}}),
    );
    let _ = note(
        &mut mapper,
        "thread/tokenUsage/updated",
        json!({"tokenUsage": {
        "total": {"inputTokens": 10, "outputTokens": 2}, "last": {"inputTokens": 10, "outputTokens": 2}, "modelContextWindow": 1000}}),
    );
    let end = note(
        &mut mapper,
        "turn/completed",
        json!({"turn": {"id": "tu", "status": "completed"}}),
    );
    let AdapterMessage::TurnEnd {
        session_id,
        result_text,
        assistant_uuid,
        usage,
        model,
        context_window_size,
        ..
    } = &end[0]
    else {
        panic!("not a turn end");
    };
    assert_eq!(session_id.as_deref(), Some("th"));
    assert_eq!(result_text.as_deref(), Some("done"));
    assert_eq!(assistant_uuid.as_deref(), Some("m"));
    assert_eq!(usage.as_ref().map(|u| u.input_tokens), Some(10));
    assert_eq!(model.as_deref(), Some("gpt-x"));
    assert_eq!(*context_window_size, Some(1000));
    assert!(!mapper.is_open());
}

#[test]
fn an_interrupted_turn_ends_like_a_completed_one() {
    let mut mapper = open();
    let end = note(
        &mut mapper,
        "turn/completed",
        json!({"turn": {"id": "tu", "status": "interrupted"}}),
    );
    assert!(matches!(end[0], AdapterMessage::TurnEnd { .. }));
}

#[test]
fn a_failed_turn_with_an_unauthorized_status_is_an_authentication_error() {
    let mut mapper = open();
    let _ = note(
        &mut mapper,
        "error",
        json!({"willRetry": true, "error": {"message": "retrying"}}),
    );
    let _ = note(
        &mut mapper,
        "error",
        json!({"willRetry": false, "error": {"message": "bad key", "codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 401}}}}),
    );
    let end = note(
        &mut mapper,
        "turn/completed",
        json!({"turn": {"id": "tu", "status": "failed", "error": null}}),
    );
    assert!(
        matches!(&end[0], AdapterMessage::Error { content, turn_ended: true, kind: Some(TurnErrorKind::AuthenticationFailed), .. } if content == "bad key")
    );
}

#[test]
fn a_failed_turn_without_details_still_says_it_failed() {
    let mut mapper = open();
    let end = note(
        &mut mapper,
        "turn/completed",
        json!({"turn": {"id": "tu", "status": "failed"}}),
    );
    assert!(
        matches!(&end[0], AdapterMessage::Error { content, kind: None, .. } if content == "the turn failed")
    );
}

#[test]
fn notifications_of_another_thread_or_turn_are_ignored() {
    let mut mapper = open();
    let other_thread = mapper.on_notification(
        "item/agentMessage/delta",
        &json!({"threadId": "zz", "turnId": "tu", "itemId": "m", "delta": "x"}),
    );
    let other_turn = mapper.on_notification(
        "item/agentMessage/delta",
        &json!({"threadId": "th", "turnId": "old", "itemId": "m", "delta": "x"}),
    );
    assert!(other_thread.is_empty() && other_turn.is_empty());
}

#[test]
fn nothing_is_emitted_outside_a_turn() {
    let mut mapper = Mapper::default();
    mapper.bind("th".to_string(), None);
    let out = mapper.on_notification(
        "item/agentMessage/delta",
        &json!({"threadId": "th", "itemId": "m", "delta": "x"}),
    );
    let end = mapper.on_notification(
        "turn/completed",
        &json!({"threadId": "th", "turn": {"id": "t", "status": "completed"}}),
    );
    assert!(out.is_empty() && end.is_empty());
}

#[test]
fn a_reroute_changes_the_model_the_turn_reports() {
    let mut mapper = open();
    let _ = note(&mut mapper, "model/rerouted", json!({"toModel": "gpt-y"}));
    let end = note(
        &mut mapper,
        "turn/completed",
        json!({"turn": {"id": "tu", "status": "completed"}}),
    );
    assert!(matches!(&end[0], AdapterMessage::TurnEnd { model: Some(m), .. } if m == "gpt-y"));
}

#[test]
fn a_deferred_interrupt_is_released_when_the_turn_id_arrives() {
    let mut mapper = Mapper::default();
    mapper.bind("th".to_string(), None);
    mapper.begin_turn();
    mapper.defer_interrupt();
    assert!(mapper.learn_turn_id("tu"));
    assert!(!mapper.learn_turn_id("tu"));
}
