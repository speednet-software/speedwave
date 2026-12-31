#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;

#[test]
fn a_message_with_a_method_and_an_id_is_a_request_of_the_server() {
    let parsed = classify(json!({"id": "srv-1", "method": "item/tool/call", "params": {"a": 1}}));
    let Some(Incoming::Request { id, method, params }) = parsed else {
        panic!("not a request");
    };
    assert_eq!(id, json!("srv-1"));
    assert_eq!(method, "item/tool/call");
    assert_eq!(params["a"], 1);
}

#[test]
fn a_message_with_a_method_and_no_id_is_a_notification() {
    let parsed = classify(json!({"method": "turn/started", "params": {}}));
    assert!(
        matches!(parsed, Some(Incoming::Notification { method, .. }) if method == "turn/started")
    );
}

#[test]
fn a_result_is_a_successful_response_to_a_numbered_request() {
    let parsed = classify(json!({"id": 4, "result": {"ok": true}}));
    let Some(Incoming::Response { id, outcome }) = parsed else {
        panic!("not a response");
    };
    assert_eq!(id, 4);
    assert_eq!(outcome.unwrap()["ok"], true);
}

#[test]
fn an_error_carries_its_message() {
    let parsed = classify(json!({"id": 5, "error": {"code": -32600, "message": "bad"}}));
    let Some(Incoming::Response { outcome, .. }) = parsed else {
        panic!("not a response");
    };
    assert_eq!(outcome.unwrap_err(), "bad");
}

#[test]
fn values_that_are_no_message_are_dropped() {
    for value in [
        json!([1]),
        json!("text"),
        json!({}),
        json!({"id": 1}),
        json!({"id": "x", "result": {}}),
        json!({"method": 3}),
    ] {
        assert!(classify(value).is_none());
    }
}

#[test]
fn a_resumed_thread_asks_for_the_thread_and_leaves_the_turns_out() {
    let open = OpenThread {
        cwd: "/workspace".to_string(),
        model: Some("m".to_string()),
        resume: Some("t-1".to_string()),
        fork_through: None,
        mode: Mode::ReadOnly,
        config: None,
    };
    assert_eq!(open_method(&open), "thread/resume");
    let params = open_params(&open);
    assert_eq!(params["threadId"], "t-1");
    assert_eq!(params["excludeTurns"], true);
    assert_eq!(params["sandbox"], "read-only");
    assert_eq!(params["approvalPolicy"], "never");
}

#[test]
fn a_turn_carries_the_model_effort_and_sandbox_policy() {
    let params = turn_start_params(&Turn {
        thread_id: "t-1",
        text: "hello",
        model: Some("m"),
        effort: Some("high"),
        mode: Mode::Normal,
    });
    assert_eq!(params["input"][0]["text"], "hello");
    assert_eq!(params["input"][0]["text_elements"], json!([]));
    assert_eq!(params["model"], "m");
    assert_eq!(params["effort"], "high");
    assert_eq!(params["sandboxPolicy"], json!({"type": "dangerFullAccess"}));
}
