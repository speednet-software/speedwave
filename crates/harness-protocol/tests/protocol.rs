//! Messages, limits and ordering through the public API.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::collections::BTreeSet;

use serde_json::{json, Value};
use speedwave_harness_protocol::{
    decode_adapter_line, decode_core_line, encode_adapter_line, encode_core_line, protocol_schema,
    AdapterReader, LineError, NormalizedToolInput, Reason, ToolKind, MAX_ERROR_MESSAGE_BYTES,
    MAX_ID_LEN, MAX_LAUNCH_ARGS, MAX_LAUNCH_ARG_BYTES, MAX_LAUNCH_SETTINGS_BYTES, MAX_LINE_BYTES,
    MAX_USER_MESSAGE_BYTES, PROTOCOL_VERSION,
};

fn question() -> Value {
    json!({
        "question": "Which one?",
        "header": "Pick",
        "options": [{"label": "A", "value": "a"}],
        "multi_select": false
    })
}

fn command() -> Value {
    json!({
        "name": "review",
        "description": "Review a change",
        "argument_hint": null,
        "kind": "skill",
        "plugin": null
    })
}

fn input_bash() -> Value {
    json!({"kind": "bash", "command": "ls"})
}

fn adapter_samples() -> Vec<Value> {
    vec![
        json!({"type": "ready", "protocol_version": PROTOCOL_VERSION}),
        json!({"type": "text", "content": "hello"}),
        json!({"type": "thinking", "content": "hmm"}),
        json!({"type": "tool_start", "tool_id": "toolu_1", "tool_name": "Bash", "kind": "bash"}),
        json!({"type": "tool_input_delta", "tool_id": "toolu_1", "partial_json": "{\"com"}),
        json!({"type": "tool_input_complete", "tool_id": "toolu_1", "input": input_bash()}),
        json!({"type": "tool_result", "tool_id": "toolu_1", "content": "ok", "is_error": false}),
        json!({
            "type": "turn_end",
            "session_id": "0b9ad0c4-6f2f-4a0b-8f3e-2f5f1a0d9c11",
            "total_cost": 0.5,
            "usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": null, "cache_write_tokens": 3},
            "result_text": "done",
            "context_window_size": 200000,
            "assistant_uuid": "u-1",
            "turn_usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": 0, "cache_write_tokens": 0},
            "turn_cost": 0.25,
            "model": "claude-sonnet-4-5",
            "context_usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": 0, "cache_write_tokens": 0},
            "response_ids": ["msg_1"]
        }),
        json!({"type": "turn_end", "session_id": "s-1", "total_cost": null, "usage": null}),
        json!({"type": "turn_end", "total_cost": null, "usage": null}),
        json!({"type": "ask_user_question", "tool_id": "toolu_2", "questions": [question()], "current_index": 0}),
        json!({"type": "error", "content": "boom"}),
        json!({"type": "error", "content": "login", "turn_ended": true, "kind": "authentication_failed", "response_ids": ["msg_2"]}),
        json!({"type": "model_command_accepted", "model": "opus"}),
        json!({"type": "model_command_refused", "reason": "Model 'x' is not available"}),
        json!({"type": "session_init", "model": "opus", "session_id": "s-1", "slash_commands": [command()]}),
        json!({
            "type": "rate_limit",
            "status": "allowed_warning",
            "rate_limit_type": "five_hour",
            "utilization_percent": 81.5,
            "resets_at": 1_780_000_000,
            "overage_status": null,
            "is_using_overage": null
        }),
        json!({"type": "user_message_commit", "uuid": "u-2"}),
        json!({"type": "turn_started", "origin": "task_notification"}),
        json!({
            "type": "subagent_activity",
            "parent_tool_id": "toolu_3",
            "tool_id": "toolu_4",
            "tool_name": "Read",
            "kind": "read",
            "input": {"kind": "read", "file_path": "/a", "offset": 1, "limit": 2}
        }),
        json!({"type": "task_status", "tool_id": "toolu_3", "status": "stopped", "summary": "cancelled"}),
        json!({
            "type": "workflow_progress",
            "tool_id": "toolu_5",
            "phases": [{"index": 1, "title": "Plan"}],
            "agents": [{
                "label": "a", "phase_index": 1, "state": "running", "last_tool_name": "Read",
                "tool_calls": 2, "duration_ms": 30
            }]
        }),
        json!({
            "type": "permission_request",
            "request_id": "r-1",
            "tool_id": "toolu_6",
            "tool_name": "Bash",
            "kind": "bash",
            "input": input_bash(),
            "held_reason": "unresolved target"
        }),
        json!({"type": "control_reply", "request_id": "r-2", "result": {"status": "success", "value": {"models": []}}}),
        json!({"type": "control_reply", "request_id": "r-3", "result": {"status": "failure", "error": {"class": "timeout", "subtype": "get_usage", "timeout_ms": 10000}}}),
        json!({"type": "control_reply", "request_id": "r-4", "result": {"status": "failure", "error": {"class": "session_ended"}}}),
        json!({"type": "control_reply", "request_id": "r-5", "result": {"status": "failure", "error": {"class": "rejected", "message": "no"}}}),
        json!({"type": "control_reply", "request_id": "r-6", "result": {"status": "failure", "error": {"class": "write", "message": "pipe"}}}),
        json!({"type": "control_reply", "request_id": "r-7", "result": {"status": "failure", "error": {"class": "malformed", "message": "shape"}}}),
        json!({"type": "command_list", "request_id": "r-8", "commands": [command()]}),
        json!({
            "type": "history_chunk",
            "request_id": "r-9",
            "last": true,
            "messages": [{
                "role": "assistant",
                "content": "hi",
                "blocks": [
                    {"type": "text", "content": "hi"},
                    {"type": "thinking", "content": "hmm"},
                    {"type": "tool_use", "tool_id": "toolu_7", "tool_name": "Agent", "kind": "agent",
                     "input": {"kind": "agent", "description": "look"}, "result": "found", "is_error": false,
                     "activities": [{"tool_id": "toolu_8", "tool_name": "Bash", "kind": "bash", "input": input_bash()}]},
                    {"type": "error", "content": "boom"},
                    {"type": "control_chip", "command": "effort", "argument": "low"},
                    {"type": "turn_origin", "origin": "scheduled"}
                ],
                "timestamp": "2026-12-29T10:00:00Z",
                "uuid": "u-4",
                "model": "opus",
                "usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": 3, "cache_write_tokens": 4},
                "response_ids": ["msg_3"]
            }]
        }),
        json!({"type": "current_session", "request_id": "r-10", "session_id": null}),
        json!({"type": "session_ended", "exit_code": 1}),
        json!({"type": "session_ended", "signal": 9}),
        json!({"type": "session_ended"}),
        json!({
            "type": "operation_failed",
            "request_id": "r-11",
            "operation": "export_history",
            "error": {"code": "not_found", "message": "no such session"}
        }),
    ]
}

fn core_samples() -> Vec<Value> {
    vec![
        json!({
            "type": "start_session",
            "model": "opus[1m]",
            "effort": "high",
            "resume_session_id": "s-1",
            "resume_at_message": "u-1",
            "working_dir": "/workspace"
        }),
        json!({"type": "start_session", "working_dir": "/workspace"}),
        json!({
            "type": "start_session",
            "working_dir": "/workspace",
            "launch_args": ["--append-system-prompt", "a text"],
            "launch_settings": "{\"modelPicker\":{}}"
        }),
        json!({
            "type": "start_session",
            "resume_session_id": "s-1",
            "working_dir": "/workspace",
            "resume_snapshot": {
                "usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": 0, "cache_write_tokens": 0},
                "total_cost": 0.5,
                "model": "claude-sonnet-4-5"
            }
        }),
        json!({"type": "user_message", "blocks": [{"type": "text", "text": "hi"}]}),
        json!({"type": "interrupt_turn"}),
        json!({"type": "set_model", "request_id": "r-1", "model": "local/llama-3.1-70b"}),
        json!({"type": "set_effort", "request_id": "r-2", "level": "low"}),
        json!({"type": "answer_question", "tool_id": "toolu_1", "question_index": 0, "answer": "a"}),
        json!({"type": "answer_permission", "request_id": "r-3", "decision": {"behavior": "allow"}}),
        json!({"type": "answer_permission", "request_id": "r-4", "decision": {"behavior": "deny", "message": "no"}}),
        json!({"type": "control_query", "request_id": "r-5", "query": "initialize"}),
        json!({"type": "control_query", "request_id": "r-6", "query": "usage"}),
        json!({"type": "control_query", "request_id": "r-7", "query": "context_usage"}),
        json!({"type": "generate_title", "request_id": "r-8", "description": "fix the build"}),
        json!({"type": "list_commands", "request_id": "r-9"}),
        json!({"type": "list_commands", "request_id": "r-9", "refresh": true}),
        json!({"type": "export_history", "request_id": "r-10", "session_id": "s-1"}),
        json!({"type": "current_session_id", "request_id": "r-11"}),
    ]
}

fn tool_samples() -> Vec<Value> {
    vec![
        input_bash(),
        json!({"kind": "read", "file_path": "/a"}),
        json!({"kind": "edit", "file_path": "/a", "old_string": "x", "new_string": "y"}),
        json!({"kind": "write", "file_path": "/a", "content": "c"}),
        json!({"kind": "glob", "pattern": "*.rs", "path": "src"}),
        json!({"kind": "grep", "pattern": "fn", "path": "src", "include": "*.rs"}),
        json!({"kind": "todo_write", "todos": [{"content": "a", "status": "pending", "active_form": "doing a"}]}),
        json!({"kind": "task_create", "subject": "s", "description": "d", "active_form": "doing"}),
        json!({"kind": "task_update", "task_id": "1", "status": "completed", "subject": "s", "active_form": "a"}),
        json!({"kind": "task_list"}),
        json!({"kind": "task_get", "task_id": "1"}),
        json!({"kind": "web_search", "query": "q"}),
        json!({"kind": "web_fetch", "url": "https://example.com"}),
        json!({"kind": "agent", "description": "d", "subagent_type": "explore", "run_in_background": true}),
        json!({
            "kind": "workflow", "title": "t", "description": "d",
            "args": [{"key": "k", "value": "v"}], "script": "s", "script_path": "p", "resume_from_run_id": "r"
        }),
        json!({"kind": "generic", "raw_json": "{}"}),
    ]
}

fn line(value: &Value) -> String {
    value.to_string()
}

fn tags(schema: &Value, definition: &str) -> BTreeSet<String> {
    schema["$defs"][definition]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| {
            let tag = &variant["properties"]["type"];
            tag["const"].as_str().unwrap().to_string()
        })
        .collect()
}

#[test]
fn every_adapter_message_survives_a_round_trip() {
    for sample in adapter_samples() {
        let decoded = decode_adapter_line(&line(&sample)).unwrap();
        let encoded = encode_adapter_line(&decoded).unwrap();
        assert!(encoded.ends_with('\n'));
        let again: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(again, sample);
    }
}

#[test]
fn every_core_message_survives_a_round_trip() {
    for sample in core_samples() {
        let decoded = decode_core_line(&line(&sample)).unwrap();
        let encoded = encode_core_line(&decoded).unwrap();
        let again: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(again, sample);
    }
}

#[test]
fn the_samples_cover_every_message_of_both_directions() {
    let schema = protocol_schema();
    let adapter_defs: BTreeSet<String> = tags(&schema, "AdapterMessage");
    let core_defs: BTreeSet<String> = tags(&schema, "CoreMessage");
    let sampled = |samples: Vec<Value>| -> BTreeSet<String> {
        samples
            .iter()
            .map(|s| s["type"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(sampled(adapter_samples()), adapter_defs);
    assert_eq!(sampled(core_samples()), core_defs);
}

#[test]
fn the_tool_kinds_are_the_sixteen_the_front_knows() {
    let expected = [
        "bash",
        "read",
        "edit",
        "write",
        "glob",
        "grep",
        "todo_write",
        "task_create",
        "task_update",
        "task_list",
        "task_get",
        "web_search",
        "web_fetch",
        "agent",
        "workflow",
        "generic",
    ];
    let schema = protocol_schema();
    let kinds: Vec<&str> = schema["$defs"]["ToolKind"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["const"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, expected);
    let samples = tool_samples();
    assert_eq!(samples.len(), expected.len());
    for (sample, name) in samples.iter().zip(expected) {
        let input: NormalizedToolInput = serde_json::from_value(sample.clone()).unwrap();
        let kind: ToolKind = serde_json::from_value(json!(name)).unwrap();
        assert_eq!(input.kind(), kind, "{name}");
        assert_eq!(&serde_json::to_value(&input).unwrap(), sample);
    }
}

#[test]
fn an_unknown_protocol_version_ends_the_session_start() {
    let mut reader = AdapterReader::new();
    let error = reader
        .accept(&line(
            &json!({"type": "ready", "protocol_version": PROTOCOL_VERSION + 1}),
        ))
        .unwrap_err();
    match error {
        LineError::UnsupportedVersion(v) => {
            assert_eq!(v.announced, PROTOCOL_VERSION + 1);
            assert_eq!(v.supported, PROTOCOL_VERSION);
        }
        other => panic!("{other:?}"),
    }
    let zero = AdapterReader::new().accept(&line(&json!({"type": "ready", "protocol_version": 0})));
    assert!(matches!(zero, Err(LineError::UnsupportedVersion(_))));
}

#[test]
fn the_first_message_must_be_ready_and_ready_comes_once() {
    let text = line(&json!({"type": "text", "content": "x"}));
    let ready = line(&json!({"type": "ready", "protocol_version": PROTOCOL_VERSION}));
    let mut reader = AdapterReader::new();
    assert_eq!(reader.accept(&text), Err(LineError::ReadyExpected));
    assert!(reader.accept(&ready).is_ok());
    assert!(reader.accept(&text).is_ok());
    assert_eq!(reader.accept(&ready), Err(LineError::ReadyRepeated));
}

#[test]
fn a_line_over_the_limit_is_an_error_value() {
    let big = "x".repeat(MAX_LINE_BYTES + 1);
    let text = line(&json!({"type": "text", "content": big}));
    assert!(matches!(
        decode_adapter_line(&text),
        Err(LineError::TooLong { .. })
    ));
    assert!(matches!(
        decode_core_line(&text),
        Err(LineError::TooLong { .. })
    ));
}

#[test]
fn a_line_at_the_limit_is_read() {
    let overhead = line(&json!({"type": "text", "content": ""})).len();
    let text = line(&json!({"type": "text", "content": "x".repeat(MAX_LINE_BYTES - overhead)}));
    assert_eq!(text.len(), MAX_LINE_BYTES);
    assert!(decode_adapter_line(&text).is_ok());
}

#[test]
fn an_invalid_line_is_an_error_value() {
    let lines = [
        "",
        "   ",
        "not json",
        "{\"type\": \"text\"",
        "[]",
        "{\"type\": \"text\"}",
        "{\"type\": \"no_such_message\"}",
        "{\"type\": \"text\", \"content\": \"x\", \"extra\": 1}",
        "{\"type\": \"tool_start\", \"tool_id\": \"t\", \"tool_name\": \"Bash\", \"kind\": \"shell\"}",
    ];
    for text in lines {
        let result = decode_adapter_line(text);
        assert!(
            matches!(result, Err(LineError::Empty | LineError::Malformed { .. })),
            "{text}: {result:?}"
        );
    }
}

#[test]
fn a_core_line_is_not_an_adapter_line() {
    let interrupt = line(&json!({"type": "interrupt_turn"}));
    assert!(matches!(
        decode_adapter_line(&interrupt),
        Err(LineError::Malformed { .. })
    ));
    let text = line(&json!({"type": "text", "content": "x"}));
    assert!(matches!(
        decode_core_line(&text),
        Err(LineError::Malformed { .. })
    ));
}

#[test]
fn an_adapter_cannot_send_what_only_the_core_creates() {
    let core_events = [
        json!({"type": "control_chip", "command": "effort", "argument": "high"}),
        json!({"type": "queue_drained", "session_id": "s-1", "text": "a user message"}),
    ];
    for event in core_events {
        assert!(
            matches!(
                decode_adapter_line(&line(&event)),
                Err(LineError::Malformed { .. })
            ),
            "{event}"
        );
    }
}

#[test]
fn a_bad_identifier_is_rejected_by_field() {
    let cases = [
        (
            json!({"type": "tool_result", "tool_id": "", "content": "", "is_error": false}),
            Reason::Empty,
        ),
        (
            json!({"type": "tool_result", "tool_id": "a b", "content": "", "is_error": false}),
            Reason::BadCharacter,
        ),
        (
            json!({"type": "tool_result", "tool_id": "../etc", "content": "", "is_error": false}),
            Reason::BadCharacter,
        ),
        (
            json!({"type": "tool_result", "tool_id": "a".repeat(MAX_ID_LEN + 1), "content": "", "is_error": false}),
            Reason::TooLong { max: MAX_ID_LEN },
        ),
    ];
    for (message, reason) in cases {
        match decode_adapter_line(&line(&message)) {
            Err(LineError::Invalid(violation)) => {
                assert_eq!(violation.field, "tool_id");
                assert_eq!(violation.reason, reason);
            }
            other => panic!("{other:?}"),
        }
    }
    let session = json!({"type": "current_session", "request_id": "r", "session_id": "../x"});
    assert!(matches!(
        decode_adapter_line(&line(&session)),
        Err(LineError::Invalid(v)) if v.field == "session_id"
    ));
}

#[test]
fn counts_and_sizes_of_payloads_are_limited() {
    let options: Vec<Value> = (0..65)
        .map(|i| json!({"label": "l", "value": i.to_string()}))
        .collect();
    let many_options = json!({
        "type": "ask_user_question", "tool_id": "t", "current_index": 0,
        "questions": [{"question": "q", "header": "h", "options": options, "multi_select": false}]
    });
    assert!(matches!(
        decode_adapter_line(&line(&many_options)),
        Err(LineError::Invalid(v)) if v.field == "options"
    ));
    let questions: Vec<Value> = (0..5).map(|_| question()).collect();
    let many_questions = json!({"type": "ask_user_question", "tool_id": "t", "current_index": 0, "questions": questions});
    assert!(matches!(
        decode_adapter_line(&line(&many_questions)),
        Err(LineError::Invalid(v)) if v.field == "questions"
    ));
    let huge = "x".repeat(MAX_USER_MESSAGE_BYTES + 1);
    let message = json!({"type": "user_message", "blocks": [{"type": "text", "text": huge}]});
    assert!(matches!(
        decode_core_line(&line(&message)),
        Err(LineError::Invalid(v)) if v.field == "blocks"
    ));
    let answer = json!({"type": "answer_question", "tool_id": "t", "question_index": 0, "answer": "x".repeat(12 * 1024 + 1)});
    assert!(matches!(
        decode_core_line(&line(&answer)),
        Err(LineError::Invalid(v)) if v.field == "answer"
    ));
}

#[test]
fn a_resume_from_a_message_needs_a_session_to_resume() {
    let message = json!({"type": "start_session", "resume_at_message": "u-1", "working_dir": "/w"});
    assert!(matches!(
        decode_core_line(&line(&message)),
        Err(LineError::Invalid(v)) if v.reason == Reason::Inconsistent
    ));
    let snapshot = json!({
        "usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_tokens": 0, "cache_write_tokens": 0}
    });
    let orphan = json!({"type": "start_session", "working_dir": "/w", "resume_snapshot": snapshot});
    assert!(matches!(
        decode_core_line(&line(&orphan)),
        Err(LineError::Invalid(v)) if v.field == "resume_snapshot" && v.reason == Reason::Inconsistent
    ));
    let empty_dir = json!({"type": "start_session", "working_dir": ""});
    assert!(matches!(
        decode_core_line(&line(&empty_dir)),
        Err(LineError::Invalid(v)) if v.field == "working_dir"
    ));
}

#[test]
fn launch_options_are_limited_in_count_size_and_content() {
    let start = |extra: Value| {
        let mut message = json!({"type": "start_session", "working_dir": "/w"});
        message
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        decode_core_line(&line(&message))
    };
    let field = |result: Result<_, LineError>| match result {
        Err(LineError::Invalid(v)) => (v.field, v.reason),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        field(start(
            json!({"launch_args": vec!["--x"; MAX_LAUNCH_ARGS + 1]})
        )),
        (
            "launch_args",
            Reason::TooMany {
                max: MAX_LAUNCH_ARGS
            }
        )
    );
    assert_eq!(
        field(start(
            json!({"launch_args": ["a".repeat(MAX_LAUNCH_ARG_BYTES + 1)]})
        )),
        (
            "launch_args",
            Reason::TooLong {
                max: MAX_LAUNCH_ARG_BYTES
            }
        )
    );
    assert_eq!(
        field(start(json!({"launch_args": [""]}))),
        ("launch_args", Reason::Empty)
    );
    assert_eq!(
        field(start(json!({"launch_args": ["a\u{0}b"]}))),
        ("launch_args", Reason::BadCharacter)
    );
    assert_eq!(
        field(start(
            json!({"launch_settings": "x".repeat(MAX_LAUNCH_SETTINGS_BYTES + 1)})
        )),
        (
            "launch_settings",
            Reason::TooLong {
                max: MAX_LAUNCH_SETTINGS_BYTES
            }
        )
    );
    assert!(start(json!({"launch_args": vec!["--x"; MAX_LAUNCH_ARGS]})).is_ok());
}

#[test]
fn a_failure_message_is_limited() {
    let message = json!({
        "type": "operation_failed", "request_id": "r", "operation": "list_commands",
        "error": {"code": "timeout", "message": "x".repeat(MAX_ERROR_MESSAGE_BYTES + 1)}
    });
    assert!(matches!(
        decode_adapter_line(&line(&message)),
        Err(LineError::Invalid(v)) if v.field == "message"
    ));
}

#[test]
fn the_core_does_not_write_an_invalid_message() {
    let message = json!({"type": "set_model", "request_id": "r", "model": "bad model"});
    let decoded: speedwave_harness_protocol::CoreMessage = serde_json::from_value(message).unwrap();
    assert!(matches!(
        encode_core_line(&decoded),
        Err(LineError::Invalid(v)) if v.field == "model"
    ));
}

#[test]
fn a_line_break_at_the_end_is_ignored() {
    let text = format!("{}\r\n", line(&json!({"type": "text", "content": "x"})));
    assert!(decode_adapter_line(&text).is_ok());
}
