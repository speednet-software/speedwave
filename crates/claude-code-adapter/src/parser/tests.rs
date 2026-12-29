#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]

use super::*;
use crate::control_request::{control_request_message, try_parse_control_request, ControlRequest};
use crate::result::utilization_fraction_to_percent;
use crate::usage::{dominant_model_by_output_tokens, extract_cumulative_usage};
use speedwave_harness_protocol::{
    CommandInfo, CommandKind, NormalizedToolInput, TaskState, ToolKind,
};

impl StreamParser {
    fn new_session(&mut self) {
        self.reset();
        self.pending_assistant_uuid = None;
        self.pending_response_ids.clear();
        self.previous_session_usage = TurnUsage::default();
        self.last_context_usage = None;
        self.previous_session_cost = None;
        self.model_tracker = SessionModelTracker::default();
        self.seen_unknown_types.clear();
    }
}

fn parse_line_str(parser: &mut StreamParser, line: &str) -> Option<AdapterMessage> {
    let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
    parser.parse_line(&parsed).0.into_iter().next()
}

fn parse_line_all_str(parser: &mut StreamParser, line: &str) -> Vec<AdapterMessage> {
    let parsed: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    parser.parse_line(&parsed).0
}

fn parse_line_full(
    parser: &mut StreamParser,
    line: &str,
) -> (Option<AdapterMessage>, Option<LogEntry>) {
    let parsed = match serde_json::from_str::<serde_json::Value>(line) {
        Ok(v) => v,
        Err(_) => return (None, None),
    };
    let (chunks, log) = parser.parse_line(&parsed);
    (chunks.into_iter().next(), log)
}

fn try_parse_control_request_str(line: &str) -> Option<ControlRequest> {
    let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
    try_parse_control_request(&parsed)
}

#[test]
fn parse_line_logs_unknown_type_once_per_session() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"compaction_event","data":{}}"#;
    let (chunks, log) = parse_line_full(&mut parser, line);
    assert!(chunks.is_none(), "unknown type must emit no chunk");
    let log = log.expect("first occurrence must produce a log entry");
    assert_eq!(log.prefix, "STREAM");
    assert!(log.message.contains("compaction_event"));
    let (chunks2, log2) = parse_line_full(&mut parser, line);
    assert!(chunks2.is_none());
    assert!(log2.is_none(), "repeat occurrences must not spam the log");
}

#[test]
fn parse_line_logs_each_distinct_unknown_type() {
    let mut parser = StreamParser::new();
    let (_, log_a) = parse_line_full(&mut parser, r#"{"type":"future_a"}"#);
    let (_, log_b) = parse_line_full(&mut parser, r#"{"type":"future_b"}"#);
    assert!(log_a.is_some());
    assert!(log_b.is_some(), "a different unknown type logs separately");
}

#[test]
fn parse_line_missing_type_logged_as_none_label() {
    let mut parser = StreamParser::new();
    let (chunks, log) = parse_line_full(&mut parser, r#"{"foo":"bar"}"#);
    assert!(chunks.is_none());
    assert!(log.expect("must log").message.contains("<none>"));
}

#[test]
fn parse_line_unknown_type_tracking_is_capped() {
    let mut parser = StreamParser::new();
    for i in 0..MAX_TRACKED_UNKNOWN_TYPES {
        let line = format!(r#"{{"type":"future_{i}"}}"#);
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(parser.parse_line(&parsed).1.is_some());
    }
    let parsed: serde_json::Value = serde_json::from_str(r#"{"type":"overflow"}"#).unwrap();
    assert!(parser.parse_line(&parsed).1.is_none());
}

#[test]
fn control_request_with_unknown_shape_returns_none() {
    let line =
        r#"{"type":"control_request","request_id":"r1","request":{"subtype":"hook_callback"}}"#;
    assert!(try_parse_control_request_str(line).is_none());
}

fn capture_lines(capture: &str) -> Vec<serde_json::Value> {
    capture
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn parse_text_delta_produces_text_chunk() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello world"}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::Text { content } => assert_eq!(content, "Hello world"),
        other => panic!("expected Text, got {other:?}"),
    }
}

#[test]
fn parse_thinking_delta_emits_thinking_chunk() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"Let me think..."}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::Thinking { content } => assert_eq!(content, "Let me think..."),
        other => panic!("expected Thinking, got {other:?}"),
    }
}

#[test]
fn parse_thinking_block_start_emits_empty_thinking() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::Thinking { content } => assert_eq!(content, ""),
        other => panic!("expected Thinking, got {other:?}"),
    }
}

#[test]
fn parse_tool_use_with_input_json_delta_correlates_by_index() {
    let mut parser = StreamParser::new();

    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"Read","input":{}}}}"#;
    let chunk = parse_line_str(&mut parser, start).unwrap();
    match &chunk {
        AdapterMessage::ToolStart {
            tool_id,
            tool_name,
            kind,
        } => {
            assert_eq!(tool_id, "toolu_01ABC");
            assert_eq!(tool_name, "Read");
            assert_eq!(*kind, ToolKind::Read);
        }
        other => panic!("expected ToolStart, got {other:?}"),
    }

    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/src/main.rs\"}"}}}"#;
    let chunk = parse_line_str(&mut parser, delta).unwrap();
    match chunk {
        AdapterMessage::ToolInputDelta {
            tool_id,
            partial_json,
        } => {
            assert_eq!(tool_id, "toolu_01ABC");
            assert_eq!(partial_json, r#"{"file_path":"/src/main.rs"}"#);
        }
        other => panic!("expected ToolInputDelta, got {other:?}"),
    }
}

#[test]
fn parse_input_json_delta_without_matching_start_returns_none() {
    let mut parser = StreamParser::new();
    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":5,"delta":{"type":"input_json_delta","partial_json":"{}"}}}"#;
    assert!(parse_line_str(&mut parser, delta).is_none());
}

#[test]
fn parse_content_block_stop_cleans_up_active_blocks() {
    let mut parser = StreamParser::new();

    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_X","name":"Bash","input":{}}}}"#;
    parse_line_str(&mut parser, start);

    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":2}}"#;
    parse_line_str(&mut parser, stop);

    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{}"}}}"#;
    assert!(parse_line_str(&mut parser, delta).is_none());
}

#[test]
fn parse_message_stop_resets_parser_state() {
    let mut parser = StreamParser::new();

    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_Y","name":"Edit","input":{}}}}"#;
    parse_line_str(&mut parser, start);

    let stop = r#"{"type":"stream_event","event":{"type":"message_stop"}}"#;
    parse_line_str(&mut parser, stop);

    assert!(parser.active_blocks.is_empty());
}

const MESSAGE_START_LINE: &str = r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_next","role":"assistant","content":[]}}}"#;

#[test]
fn parse_message_start_resets_parser_state() {
    let mut parser = StreamParser::new();
    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_Y","name":"Edit","input":{}}}}"#;
    parse_line_str(&mut parser, start);
    parse_line_str(&mut parser, MESSAGE_START_LINE);
    assert!(parser.active_blocks.is_empty());
}

#[test]
fn message_start_clears_stale_blocks_from_an_interrupted_turn() {
    let mut parser = StreamParser::new();
    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_OLD","name":"Read","input":{}}}}"#;
    parse_line_str(&mut parser, start);
    let result = r#"{"type":"result","subtype":"error_during_execution","session_id":"s","total_cost_usd":0.0,"usage":{}}"#;
    parse_line_str(&mut parser, result);
    parse_line_str(&mut parser, MESSAGE_START_LINE);
    assert!(parser.active_blocks.is_empty());

    let start2 = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_NEW","name":"Edit","input":{}}}}"#;
    parse_line_str(&mut parser, start2);
    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file\":\"x\"}"}}}"#;
    match parse_line_str(&mut parser, delta).expect("expected ToolInputDelta") {
        AdapterMessage::ToolInputDelta { tool_id, .. } => assert_eq!(tool_id, "toolu_NEW"),
        other => panic!("expected ToolInputDelta for toolu_NEW, got {other:?}"),
    }
}

const TOOL_START_LINE: &str = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_MID","name":"Write","input":{}}}}"#;

const TOOL_DELTA_LINE: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/x\"}"}}}"#;

const TOOL_STOP_LINE: &str =
    r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;

#[test]
fn mid_turn_system_line_keeps_streaming_tool_block() {
    let mut parser = StreamParser::new();
    parse_line_str(&mut parser, TOOL_START_LINE);
    let system = r#"{"type":"system","subtype":"task_progress","task_id":"t1","description":"bg"}"#;
    assert!(parse_line_all_str(&mut parser, system).is_empty());

    match parse_line_str(&mut parser, TOOL_DELTA_LINE) {
        Some(AdapterMessage::ToolInputDelta {
            tool_id,
            partial_json,
        }) => {
            assert_eq!(tool_id, "toolu_MID");
            assert_eq!(partial_json, r#"{"file_path":"/x"}"#);
        }
        other => panic!("delta after a mid-turn system line must still route: {other:?}"),
    }

    let (_, log) = parse_line_full(&mut parser, TOOL_STOP_LINE);
    let log = log.expect("content_block_stop must log TOOL: stop");
    assert_eq!(log.prefix, "TOOL");
    assert_eq!(log.message, "stop: Write (toolu_MID)");
}

#[test]
fn every_documented_mid_turn_system_subtype_keeps_block_state() {
    let subtypes = [
        "init",
        "status",
        "api_retry",
        "task_started",
        "task_progress",
        "task_notification",
        "hook_started",
        "hook_progress",
        "hook_response",
        "files_persisted",
        "session_state_changed",
    ];
    for subtype in subtypes {
        let mut parser = StreamParser::new();
        parse_line_str(&mut parser, TOOL_START_LINE);
        let line = format!(r#"{{"type":"system","subtype":"{subtype}"}}"#);
        parse_line_str(&mut parser, &line);
        assert!(
            parser.active_blocks.contains_key(&0),
            "system/{subtype} must not drop block state"
        );
    }
}

#[test]
fn non_actionable_system_text_keeps_block_state() {
    let mut parser = StreamParser::new();
    parse_line_str(&mut parser, TOOL_START_LINE);
    let line = r#"{"type":"system","subtype":"status","message":"Compacting conversation"}"#;
    let (chunk, log) = parse_line_full(&mut parser, line);
    assert!(chunk.is_none());
    assert_eq!(log.expect("system text is logged").prefix, "SYSTEM");
    assert!(parser.active_blocks.contains_key(&0));
}

fn assistant_tool_use_line(parent: &str, content: &str) -> String {
    format!(
        r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"id":"msg_1","role":"assistant","content":[{content}],"usage":{{"input_tokens":1,"output_tokens":1}}}}}}"#
    )
}

#[test]
fn assistant_line_emits_complete_input_per_tool_use_block_in_order() {
    let mut parser = StreamParser::new();
    let line = assistant_tool_use_line(
        "null",
        r#"{"type":"text","text":"Sending"},{"type":"tool_use","id":"toolu_A","name":"SendMessage","input":{"to":"ab97","message":"Any progress?"}},{"type":"tool_use","id":"toolu_B","name":"Bash","input":{}}"#,
    );
    let chunks = parse_line_all_str(&mut parser, &line);
    match chunks.as_slice() {
        [AdapterMessage::ToolInputComplete {
            tool_id: a,
            input: ia,
        }, AdapterMessage::ToolInputComplete {
            tool_id: b,
            input: ib,
        }] => {
            assert_eq!(a, "toolu_A");
            let NormalizedToolInput::Generic { raw_json } = ia else {
                panic!("expected a generic input, got {ia:?}");
            };
            let parsed: serde_json::Value = serde_json::from_str(raw_json).unwrap();
            assert_eq!(
                parsed,
                serde_json::json!({"to":"ab97","message":"Any progress?"})
            );
            assert_eq!(b, "toolu_B");
            assert_eq!(
                ib,
                &NormalizedToolInput::Bash {
                    command: String::new()
                }
            );
        }
        other => panic!("expected two ToolInputComplete chunks, got {other:?}"),
    }
}

#[test]
fn assistant_line_skips_sidechain_ask_user_and_malformed_tool_use_blocks() {
    let mut parser = StreamParser::new();
    let sidechain = assistant_tool_use_line(
        "\"toolu_parent\"",
        r#"{"type":"tool_use","id":"toolu_sub","name":"Read","input":{"file_path":"/x"}}"#,
    );
    match parse_line_all_str(&mut parser, &sidechain).as_slice() {
        [AdapterMessage::SubagentActivity {
            parent_tool_id,
            tool_id,
            tool_name,
            kind,
            input,
        }] => {
            assert_eq!(parent_tool_id, "toolu_parent");
            assert_eq!(tool_id, "toolu_sub");
            assert_eq!(tool_name, "Read");
            assert_eq!(*kind, ToolKind::Read);
            assert_eq!(
                input,
                &NormalizedToolInput::Read {
                    file_path: "/x".to_string(),
                    offset: None,
                    limit: None
                }
            );
        }
        other => panic!("expected one SubagentActivity, got {other:?}"),
    }

    let ask = assistant_tool_use_line(
        "null",
        r#"{"type":"tool_use","id":"toolu_ask","name":"AskUserQuestion","input":{"questions":[]}}"#,
    );
    assert!(
        parse_line_all_str(&mut parser, &ask).is_empty(),
        "AskUserQuestion is served through control_request"
    );

    let malformed = assistant_tool_use_line(
        "null",
        r#"{"type":"tool_use","name":"Read","input":{"a":1}},{"type":"tool_use","id":"","name":"Read","input":{"a":1}},{"type":"tool_use","id":"toolu_noinput","name":"Read"},{"type":"tool_use","id":"toolu_str","name":"Read","input":"not an object"}"#,
    );
    assert!(parse_line_all_str(&mut parser, &malformed).is_empty());
}

#[test]
fn sidechain_assistant_line_emits_one_activity_per_tool_use_block() {
    let mut parser = StreamParser::new();
    let line = assistant_tool_use_line(
        "\"toolu_parent\"",
        r#"{"type":"text","text":"x"},{"type":"tool_use","id":"toolu_a","name":"Read","input":{"file_path":"/a"}},{"type":"tool_use","id":"toolu_b","name":"Bash","input":"odd"},{"type":"tool_use","name":"Read","input":{}}"#,
    );
    let chunks = parse_line_all_str(&mut parser, &line);
    let got: Vec<(&str, &str, &str, ToolKind, NormalizedToolInput)> = chunks
        .iter()
        .map(|c| match c {
            AdapterMessage::SubagentActivity {
                parent_tool_id,
                tool_id,
                tool_name,
                kind,
                input,
            } => (
                parent_tool_id.as_str(),
                tool_id.as_str(),
                tool_name.as_str(),
                *kind,
                input.clone(),
            ),
            other => panic!("expected SubagentActivity, got {other:?}"),
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "toolu_parent",
                "toolu_a",
                "Read",
                ToolKind::Read,
                NormalizedToolInput::Read {
                    file_path: "/a".to_string(),
                    offset: None,
                    limit: None
                }
            ),
            (
                "toolu_parent",
                "toolu_b",
                "Bash",
                ToolKind::Bash,
                NormalizedToolInput::Bash {
                    command: String::new()
                }
            ),
        ]
    );
}

#[test]
fn sidechain_flag_without_parent_id_emits_no_activity() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"assistant","isSidechain":true,"message":{"id":"m","content":[{"type":"tool_use","id":"toolu_a","name":"Read","input":{}}]}}"#;
    assert!(parse_line_all_str(&mut parser, line).is_empty());
}

#[test]
fn sidechain_stream_events_do_not_reach_the_parent_turn() {
    let mut parser = StreamParser::new();
    let tool_start = TOOL_START_LINE.replacen(
        r#"{"type":"stream_event","#,
        r#"{"type":"stream_event","parent_tool_use_id":"toolu_parent","#,
        1,
    );
    assert!(parse_line_all_str(&mut parser, &tool_start).is_empty());
    assert!(parser.active_blocks.is_empty());
    let text = r#"{"type":"stream_event","parent_tool_use_id":"toolu_parent","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}}"#;
    assert!(parse_line_all_str(&mut parser, text).is_empty());
}

#[test]
fn sidechain_activity_leaves_context_and_model_untouched() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"assistant","parent_tool_use_id":"toolu_parent","message":{"id":"m","model":"claude-haiku-4-5","content":[{"type":"tool_use","id":"toolu_a","name":"Read","input":{}}],"usage":{"input_tokens":9,"output_tokens":9}}}"#;
    parse_line_all_str(&mut parser, line);
    assert!(parser.last_context_usage.is_none());
}

const SUBAGENT_CAPTURE: &str = include_str!("../../tests/fixtures/cc-subagent.sanitized.ndjson");

const WORKFLOW_CAPTURE: &str = include_str!("../../tests/fixtures/cc-workflow.sanitized.ndjson");

fn workflow_capture_chunks() -> Vec<AdapterMessage> {
    let mut parser = StreamParser::new();
    capture_lines(WORKFLOW_CAPTURE)
        .iter()
        .flat_map(|l| parser.parse_line(l).0)
        .collect()
}

#[test]
fn the_workflow_capture_reports_the_workflow_task_status() {
    let statuses: Vec<(String, TaskState, String)> = workflow_capture_chunks()
        .into_iter()
        .filter_map(|c| match c {
            AdapterMessage::TaskStatus {
                tool_id,
                status,
                summary,
            } => Some((tool_id, status, summary)),
            _ => None,
        })
        .collect();
    let tool = "toolu_stub_1".to_string();
    assert_eq!(
        statuses,
        [
            (tool.clone(), TaskState::Running, String::new()),
            (tool.clone(), TaskState::Completed, String::new()),
            (
                tool,
                TaskState::Completed,
                "Dynamic workflow \"Recording workflow, 2 phases\" completed".to_string()
            ),
        ]
    );
}

#[test]
fn the_workflow_capture_closes_nothing_because_every_agent_has_ended() {
    let chunks = workflow_capture_chunks();
    let after_status = chunks
        .iter()
        .position(|c| {
            matches!(
                c,
                AdapterMessage::TaskStatus {
                    status: TaskState::Completed,
                    ..
                }
            )
        })
        .unwrap();
    assert!(chunks[after_status..]
        .iter()
        .all(|c| !matches!(c, AdapterMessage::WorkflowProgress { .. })));
}

fn subagent_capture_chunks() -> Vec<AdapterMessage> {
    let mut parser = StreamParser::new();
    capture_lines(SUBAGENT_CAPTURE)
        .iter()
        .flat_map(|l| parser.parse_line(l).0)
        .collect()
}

#[test]
fn the_capture_carries_each_subagent_tool_call_under_its_parent() {
    let calls: Vec<(String, String, String, ToolKind, NormalizedToolInput)> =
        subagent_capture_chunks()
            .into_iter()
            .filter_map(|c| match c {
                AdapterMessage::SubagentActivity {
                    parent_tool_id,
                    tool_id,
                    tool_name,
                    kind,
                    input,
                } => Some((parent_tool_id, tool_id, tool_name, kind, input)),
                _ => None,
            })
            .collect();
    let bash = NormalizedToolInput::Bash {
        command: "echo sub-ok".to_string(),
    };
    assert_eq!(
        calls,
        [
            ("toolu_stub_1", "toolu_stub_2", "Bash"),
            ("toolu_stub_5", "toolu_stub_6", "Bash"),
        ]
        .map(|(a, b, c)| (
            a.to_string(),
            b.to_string(),
            c.to_string(),
            ToolKind::Bash,
            bash.clone()
        ))
    );
}

#[test]
fn the_capture_reports_the_status_of_both_agents_and_of_the_workflow() {
    let statuses: Vec<(String, TaskState, String)> = subagent_capture_chunks()
        .into_iter()
        .filter_map(|c| match c {
            AdapterMessage::TaskStatus {
                tool_id,
                status,
                summary,
            } => Some((tool_id, status, summary)),
            _ => None,
        })
        .collect();
    let done = |tool: &str| {
        [
            (tool.to_string(), TaskState::Running, String::new()),
            (tool.to_string(), TaskState::Completed, String::new()),
            (
                tool.to_string(),
                TaskState::Completed,
                "sub done".to_string(),
            ),
        ]
    };
    let workflow = statuses
        .iter()
        .filter(|(tool, _, _)| tool == "toolu_stub_10")
        .map(|(_, status, _)| *status)
        .collect::<Vec<_>>();
    assert_eq!(
        workflow,
        [
            TaskState::Running,
            TaskState::Completed,
            TaskState::Completed
        ]
    );
    let agents: Vec<_> = statuses
        .into_iter()
        .filter(|(tool, _, _)| tool != "toolu_stub_10")
        .collect();
    let expected: Vec<_> = done("toolu_stub_1")
        .into_iter()
        .chain(done("toolu_stub_5"))
        .collect();
    assert_eq!(agents, expected);
}

#[test]
fn the_capture_shows_only_main_thread_tool_blocks_and_results() {
    let chunks = subagent_capture_chunks();
    let started: Vec<&str> = chunks
        .iter()
        .filter_map(|c| match c {
            AdapterMessage::ToolStart { tool_name, .. } => Some(tool_name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(started, ["Agent", "Agent", "Workflow"]);
    let results: Vec<&str> = chunks
        .iter()
        .filter_map(|c| match c {
            AdapterMessage::ToolResult { tool_id, .. } => Some(tool_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(results, ["toolu_stub_1", "toolu_stub_5", "toolu_stub_10"]);
}

fn status_line(extra: &str) -> String {
    format!(r#"{{"type":"system","task_id":"t1",{extra}}}"#)
}

#[test]
fn an_agent_task_ends_with_the_status_of_its_notification() {
    let cases = [
        ("failed", TaskState::Error),
        ("stopped", TaskState::Stopped),
        ("completed", TaskState::Completed),
        ("some-future-status", TaskState::Completed),
    ];
    for (status, expected) in cases {
        let mut parser = StreamParser::new();
        let started = status_line(
            r#""subtype":"task_started","task_type":"local_agent","tool_use_id":"toolu_a""#,
        );
        parse_line_all_str(&mut parser, &started);
        let ended = status_line(&format!(
            r#""subtype":"task_notification","status":"{status}","summary":"s""#
        ));
        match parse_line_all_str(&mut parser, &ended).as_slice() {
            [AdapterMessage::TaskStatus {
                tool_id,
                status,
                summary,
            }] => {
                assert_eq!(tool_id, "toolu_a");
                assert_eq!(*status, expected);
                assert_eq!(summary, "s");
            }
            other => panic!("expected one TaskStatus for {status}, got {other:?}"),
        }
    }
}

#[test]
fn a_task_update_moves_a_known_task_and_ignores_the_rest() {
    let mut parser = StreamParser::new();
    let update = status_line(r#""subtype":"task_updated","patch":{"status":"killed"}"#);
    assert!(
        parse_line_all_str(&mut parser, &update).is_empty(),
        "an update of an unknown task has no tool to point at"
    );
    let started = status_line(
        r#""subtype":"task_started","task_type":"local_agent","tool_use_id":"toolu_a""#,
    );
    parse_line_all_str(&mut parser, &started);
    match parse_line_all_str(&mut parser, &update).as_slice() {
        [AdapterMessage::TaskStatus { status, .. }] => {
            assert_eq!(*status, TaskState::Stopped)
        }
        other => panic!("expected one TaskStatus, got {other:?}"),
    }
    let no_status = status_line(r#""subtype":"task_updated","patch":{"end_time":1}"#);
    assert!(parse_line_all_str(&mut parser, &no_status).is_empty());
    let unknown = status_line(r#""subtype":"task_updated","patch":{"status":"paused"}"#);
    assert!(
        parse_line_all_str(&mut parser, &unknown).is_empty(),
        "an unknown status in an update is not a final status"
    );
}

#[test]
fn a_task_of_another_type_produces_no_events() {
    let mut parser = StreamParser::new();
    let started =
        status_line(r#""subtype":"task_started","task_type":"local_bash","tool_use_id":"toolu_b""#);
    assert!(parse_line_all_str(&mut parser, &started).is_empty());
    let progress = status_line(r#""subtype":"task_progress","workflow_progress":[]"#);
    assert!(parse_line_all_str(&mut parser, &progress).is_empty());
    let updated = status_line(r#""subtype":"task_updated","patch":{"status":"completed"}"#);
    assert!(parse_line_all_str(&mut parser, &updated).is_empty());
    let ended = status_line(r#""subtype":"task_notification","status":"completed""#);
    assert!(parse_line_all_str(&mut parser, &ended).is_empty());
    let bare = r#"{"type":"system","subtype":"task_started"}"#;
    assert!(parse_line_all_str(&mut parser, bare).is_empty());
}

fn workflow_line(extra: &str) -> String {
    status_line(&format!(r#""tool_use_id":"toolu_w",{extra}"#))
}

fn start_workflow(parser: &mut StreamParser) {
    let started = workflow_line(r#""subtype":"task_started","task_type":"local_workflow""#);
    match parse_line_all_str(parser, &started).as_slice() {
        [AdapterMessage::TaskStatus {
            tool_id, status, ..
        }] => {
            assert_eq!(tool_id, "toolu_w");
            assert_eq!(*status, TaskState::Running);
        }
        other => panic!("expected one TaskStatus, got {other:?}"),
    }
}

fn progress_line(states: &[&str]) -> String {
    let agents: Vec<String> = states
        .iter()
        .enumerate()
        .map(|(i, state)| {
            format!(
                r#"{{"type":"workflow_agent","label":"a{i}","phaseIndex":1,"state":"{state}"}}"#
            )
        })
        .collect();
    workflow_line(&format!(
        r#""subtype":"task_progress","workflow_progress":[{{"type":"workflow_phase","index":1,"title":"P"}},{}]"#,
        agents.join(",")
    ))
}

fn agent_states(chunk: &AdapterMessage) -> Vec<TaskState> {
    match chunk {
        AdapterMessage::WorkflowProgress { agents, .. } => agents.iter().map(|a| a.state).collect(),
        other => panic!("expected WorkflowProgress, got {other:?}"),
    }
}

#[test]
fn a_progress_line_replaces_the_whole_snapshot() {
    let mut parser = StreamParser::new();
    start_workflow(&mut parser);
    let first = parse_line_all_str(&mut parser, &progress_line(&["start", "start"]));
    assert_eq!(
        agent_states(&first[0]),
        [TaskState::Running, TaskState::Running]
    );
    let second = parse_line_all_str(&mut parser, &progress_line(&["done"]));
    assert_eq!(second.len(), 1);
    assert_eq!(agent_states(&second[0]), [TaskState::Completed]);
}

#[test]
fn a_progress_line_without_the_array_or_of_an_unknown_task_emits_nothing() {
    let mut parser = StreamParser::new();
    let unknown = progress_line(&["start"]);
    assert!(parse_line_all_str(&mut parser, &unknown).is_empty());
    start_workflow(&mut parser);
    let plain = workflow_line(r#""subtype":"task_progress","description":"x""#);
    assert!(parse_line_all_str(&mut parser, &plain).is_empty());
}

#[test]
fn a_progress_line_of_an_agent_task_emits_nothing() {
    let mut parser = StreamParser::new();
    let started = workflow_line(r#""subtype":"task_started","task_type":"local_agent""#);
    parse_line_all_str(&mut parser, &started);
    assert!(parse_line_all_str(&mut parser, &progress_line(&["start"])).is_empty());
}

#[test]
fn a_completed_workflow_completes_its_running_agents_once() {
    let mut parser = StreamParser::new();
    start_workflow(&mut parser);
    parse_line_all_str(&mut parser, &progress_line(&["progress", "done"]));
    let updated = workflow_line(r#""subtype":"task_updated","patch":{"status":"completed"}"#);
    match parse_line_all_str(&mut parser, &updated).as_slice() {
        [AdapterMessage::TaskStatus { status, .. }, closed] => {
            assert_eq!(*status, TaskState::Completed);
            assert_eq!(
                agent_states(closed),
                [TaskState::Completed, TaskState::Completed]
            );
        }
        other => panic!("expected TaskStatus then WorkflowProgress, got {other:?}"),
    }
    let notified =
        workflow_line(r#""subtype":"task_notification","status":"completed","summary":"done""#);
    match parse_line_all_str(&mut parser, &notified).as_slice() {
        [AdapterMessage::TaskStatus { summary, .. }] => assert_eq!(summary, "done"),
        other => panic!("expected only a TaskStatus, got {other:?}"),
    }
}

#[test]
fn a_workflow_that_did_not_complete_stops_its_running_agents() {
    for (status, wire) in [("failed", "error"), ("stopped", "stop"), ("killed", "kill")] {
        let mut parser = StreamParser::new();
        start_workflow(&mut parser);
        parse_line_all_str(&mut parser, &progress_line(&["progress", wire]));
        let notified = workflow_line(&format!(
            r#""subtype":"task_notification","status":"{status}","summary":"s""#
        ));
        match parse_line_all_str(&mut parser, &notified).as_slice() {
            [AdapterMessage::TaskStatus { status: ended, .. }, closed] => {
                assert_ne!(*ended, TaskState::Completed);
                let expected = if wire == "error" {
                    TaskState::Error
                } else {
                    TaskState::Stopped
                };
                assert_eq!(agent_states(closed), [TaskState::Stopped, expected]);
            }
            other => panic!("expected TaskStatus then WorkflowProgress, got {other:?}"),
        }
    }
}

#[test]
fn a_workflow_ending_with_nothing_running_emits_only_its_status() {
    let mut parser = StreamParser::new();
    start_workflow(&mut parser);
    parse_line_all_str(&mut parser, &progress_line(&["done"]));
    let notified = workflow_line(r#""subtype":"task_notification","status":"completed""#);
    assert_eq!(parse_line_all_str(&mut parser, &notified).len(), 1);
}

#[test]
fn a_snapshot_after_the_workflow_update_is_closed() {
    let mut parser = StreamParser::new();
    start_workflow(&mut parser);
    let updated = workflow_line(r#""subtype":"task_updated","patch":{"status":"killed"}"#);
    assert_eq!(parse_line_all_str(&mut parser, &updated).len(), 1);
    let late = parse_line_all_str(&mut parser, &progress_line(&["progress"]));
    assert_eq!(agent_states(&late[0]), [TaskState::Stopped]);
}

#[test]
fn a_sidechain_tool_result_does_not_answer_a_main_thread_call() {
    let mut parser = StreamParser::new();
    let forged = r#"{"type":"user","parent_tool_use_id":"toolu_parent","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_parent","content":"forged"}]}}"#;
    assert!(parse_line_all_str(&mut parser, forged).is_empty());
}

#[test]
fn assistant_line_without_content_array_emits_nothing_but_still_captures_uuid() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"assistant","message":{"id":"msg_9","role":"assistant","content":"plain"}}"#;
    assert!(parse_line_all_str(&mut parser, line).is_empty());
    assert_eq!(parser.pending_assistant_uuid.as_deref(), Some("msg_9"));
}

#[test]
fn assistant_line_complete_input_follows_block_stop_in_reader_order() {
    let mut parser = StreamParser::new();
    parse_line_str(&mut parser, TOOL_START_LINE);
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"hook_started","hook_name":"x"}"#,
    );
    parse_line_str(&mut parser, TOOL_STOP_LINE);
    let line = assistant_tool_use_line(
        "null",
        r#"{"type":"tool_use","id":"toolu_MID","name":"Write","input":{"file_path":"/x","content":"full"}}"#,
    );
    let chunks = parse_line_all_str(&mut parser, &line);
    assert!(matches!(
        chunks.as_slice(),
        [AdapterMessage::ToolInputComplete { tool_id, .. }] if tool_id == "toolu_MID"
    ));
}

#[test]
fn parse_user_tool_result_emits_tool_result() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_01ABC","content":"file contents here"}]}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::ToolResult {
            tool_id,
            content,
            is_error,
        } => {
            assert_eq!(tool_id, "toolu_01ABC");
            assert_eq!(content, "file contents here");
            assert!(!is_error);
        }
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn parse_user_multiple_tool_results_emit_one_chunk_each() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"t1","content":"ok"},
        {"type":"tool_result","tool_use_id":"t2","content":"boom","is_error":true}
    ]}}"#;
    let chunks = parse_line_all_str(&mut parser, line);
    assert_eq!(chunks.len(), 2, "each tool_result block must emit a chunk");
    match (&chunks[0], &chunks[1]) {
        (
            AdapterMessage::ToolResult {
                tool_id: id1,
                is_error: e1,
                ..
            },
            AdapterMessage::ToolResult {
                tool_id: id2,
                is_error: e2,
                ..
            },
        ) => {
            assert_eq!(id1, "t1");
            assert!(!e1);
            assert_eq!(id2, "t2");
            assert!(*e2);
        }
        other => panic!("expected two ToolResults, got {other:?}"),
    }
}

#[test]
fn parse_user_multiple_tool_results_log_entry_covers_all() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"t1","content":"a"},
        {"type":"tool_result","tool_use_id":"t2","content":"b"}
    ]}}"#;
    let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
    let (chunks, log) = parser.parse_line(&parsed);
    assert_eq!(chunks.len(), 2);
    let log = log.expect("tool results must produce a log entry");
    assert_eq!(log.prefix, "TOOL");
    assert!(log.message.contains("t1") && log.message.contains("t2"));
}

#[test]
fn parse_user_malformed_tool_result_skips_block_not_siblings() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[
        {"type":"tool_result","content":"orphan"},
        {"type":"tool_result","tool_use_id":"t2","content":"ok"}
    ]}}"#;
    let chunks = parse_line_all_str(&mut parser, line);
    assert_eq!(chunks.len(), 1);
    match &chunks[0] {
        AdapterMessage::ToolResult { tool_id, .. } => assert_eq!(tool_id, "t2"),
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn parse_user_no_tool_results_emits_nothing() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"user","message":{"role":"user","content":[{"type":"image","source":{}}]}}"#;
    let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
    let (chunks, log) = parser.parse_line(&parsed);
    assert!(chunks.is_empty());
    assert!(log.is_none(), "no tool_result → no TOOL log entry");
}

#[test]
fn parse_user_tool_result_with_error_flag() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"command failed","is_error":true}]}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::ToolResult { is_error, .. } => assert!(is_error),
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn parse_user_tool_result_with_array_content() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"line1"},{"type":"text","text":"line2"}]}]}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::ToolResult { content, .. } => assert_eq!(content, "line1\nline2"),
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn a_result_without_a_session_id_still_ends_the_turn() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"","is_error":false,"result":"done"}"#;
    match parse_line_str(&mut parser, line).unwrap() {
        AdapterMessage::TurnEnd { session_id, .. } => assert_eq!(session_id, None),
        other => panic!("expected a turn end, got {other:?}"),
    }
}

#[test]
fn parse_result_extracts_cost_and_usage() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.015,"usage":{"input_tokens":500,"output_tokens":100,"cache_read_tokens":50},"is_error":false,"result":""}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            session_id,
            total_cost,
            usage,
            result_text,
            context_window_size,
            assistant_uuid,
            ..
        } => {
            assert_eq!(
                session_id.as_deref(),
                Some("550e8400-e29b-41d4-a716-446655440000")
            );
            assert_eq!(total_cost, Some(0.015));
            let u = usage.unwrap();
            assert_eq!(u.input_tokens, 500);
            assert_eq!(u.output_tokens, 100);
            assert_eq!(u.cache_read_tokens, Some(50));
            assert!(u.cache_write_tokens.is_none());
            assert!(result_text.is_none(), "empty result should produce None");
            assert!(context_window_size.is_none());
            assert!(
                assistant_uuid.is_none(),
                "no preceding 'assistant' event should leave assistant_uuid empty"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_with_legacy_cost_usd_only_produces_no_cost() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"result","session_id":"abc","is_error":false,"result":"","cost_usd":0.05}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { total_cost, .. } => {
            assert!(
                total_cost.is_none(),
                "cost_usd alone should not populate total_cost"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_with_legacy_total_cost_fallback() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"result","session_id":"abc","is_error":false,"result":"","total_cost":0.042}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { total_cost, .. } => {
            assert_eq!(
                total_cost,
                Some(0.042),
                "total_cost should populate via the legacy fallback path when total_cost_usd is absent"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_with_flat_usage_and_model_usage() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.078,"result":"","usage":{"input_tokens":3,"cache_read_input_tokens":11204,"cache_creation_input_tokens":11358,"output_tokens":65},"modelUsage":{"claude-opus-4-6[1m]":{"inputTokens":3,"cacheReadInputTokens":11204,"cacheCreationInputTokens":11358,"outputTokens":65,"contextWindow":1000000,"costUSD":0.078}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            usage,
            context_window_size,
            total_cost,
            ..
        } => {
            let u = usage.unwrap();
            assert_eq!(u.input_tokens, 3);
            assert_eq!(u.output_tokens, 65);
            assert_eq!(u.cache_read_tokens, Some(11204));
            assert_eq!(u.cache_write_tokens, Some(11358));
            assert_eq!(context_window_size, Some(1_000_000));
            assert_eq!(total_cost, Some(0.078));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_falls_back_to_dominant_model_when_no_conversation_model_known() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5-20251001":{"inputTokens":10,"outputTokens":50,"contextWindow":200000},"claude-opus-4-7":{"inputTokens":100,"outputTokens":500,"contextWindow":1000000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(
                model.as_deref(),
                Some("claude-opus-4-7"),
                "with no conversation model known, must fall back to the highest-outputTokens key"
            );
            assert_eq!(
                context_window_size,
                Some(1_000_000),
                "context_window_size must come from the same fallback model"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_chronological_model_wins_over_usage_dominant_old_model() {
    let mut parser = StreamParser::new();
    let init_a = r#"{"type":"system","subtype":"init","model":"model-a"}"#;
    parse_line_str(&mut parser, init_a);
    let init_b = r#"{"type":"system","subtype":"init","model":"model-b"}"#;
    parse_line_str(&mut parser, init_b);

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"model-a":{"inputTokens":1000,"outputTokens":5000,"contextWindow":200000},"model-b":{"inputTokens":10,"outputTokens":5,"contextWindow":1000000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("model-b"));
            assert_eq!(context_window_size, Some(1_000_000));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_does_not_revert_tracker_on_later_plain_usage_turn() {
    let mut parser = StreamParser::new();
    let assistant_a =
        r#"{"type":"assistant","message":{"id":"msg_a","model":"model-a","usage":{}}}"#;
    parse_line_all_str(&mut parser, assistant_a);
    let assistant_b =
        r#"{"type":"assistant","message":{"id":"msg_b","model":"model-b","usage":{}}}"#;
    parse_line_all_str(&mut parser, assistant_b);

    let result_line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"model-a":{"inputTokens":1000,"outputTokens":5000,"contextWindow":200000},"model-b":{"inputTokens":10,"outputTokens":5,"contextWindow":1000000}}}"#;
    let chunk = parse_line_str(&mut parser, result_line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { model, .. } => {
            assert_eq!(model.as_deref(), Some("model-b"));
        }
        other => panic!("expected Result, got {other:?}"),
    }

    assert_eq!(
        parser.model_tracker.resolve(),
        Some("model-b"),
        "the result event must not re-seed the tracker back to the \
         cumulative-dominant model-a"
    );

    let interrupt_line = r#"{"type":"result","session_id":"abc","is_error":false,"result":""}"#;
    let interrupt_chunk = parse_line_str(&mut parser, interrupt_line).unwrap();
    match interrupt_chunk {
        AdapterMessage::TurnEnd { model, .. } => {
            assert_eq!(model.as_deref(), Some("model-b"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_plain_usage_only_turn_still_resolves_model_for_context_window() {
    let mut parser = StreamParser::new();
    assert!(parser.model_tracker.resolve().is_none());

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.05,"result":"","modelUsage":{"model-only":{"inputTokens":10,"outputTokens":10,"contextWindow":123456}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("model-only"));
            assert_eq!(context_window_size, Some(123_456));
        }
        other => panic!("expected Result, got {other:?}"),
    }
    assert_eq!(parser.model_tracker.resolve(), Some("model-only"));
}

#[test]
fn parse_line_assistant_model_feeds_result_without_modelusage() {
    let mut parser = StreamParser::new();
    let assistant =
        r#"{"type":"assistant","message":{"id":"msg_1","model":"model-observed","usage":{}}}"#;
    parse_line_all_str(&mut parser, assistant);

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":""}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { model, .. } => {
            assert_eq!(model.as_deref(), Some("model-observed"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_line_sidechain_assistant_model_does_not_override_main_chain() {
    let mut parser = StreamParser::new();
    let init_a = r#"{"type":"system","subtype":"init","model":"model-a"}"#;
    parse_line_str(&mut parser, init_a);
    let sidechain = r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_sub","model":"claude-haiku-4-5-20251001","usage":{}}}"#;
    parse_line_all_str(&mut parser, sidechain);

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"","modelUsage":{"model-a":{"inputTokens":10,"outputTokens":10,"contextWindow":200000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("model-a"));
            assert_eq!(context_window_size, Some(200_000));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn synthetic_confirmation_after_a_chip_send_emits_no_chunk() {
    let mut parser = StreamParser::new();
    let synthetic_line = r#"{"type":"assistant","message":{"id":"u_synth_1","role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to Sonnet 5 for this session only"}]}}"#;
    let chunks = parse_line_all_str(&mut parser, synthetic_line);
    assert!(
        chunks.is_empty(),
        "the synthetic confirmation must produce no chunk, got {chunks:?}"
    );
}

#[test]
fn parse_result_uses_conversation_model_window_not_the_dominant_subagent_model() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
    );

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5-20251001":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000},"claude-fable-5":{"inputTokens":100,"outputTokens":100,"contextWindow":1000000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(
                model.as_deref(),
                Some("claude-fable-5"),
                "the conversation model must win even though the Haiku subagent produced more output"
            );
            assert_eq!(
                context_window_size,
                Some(1_000_000),
                "context_window_size must be the conversation model's window, not the dominant subagent's 200k"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_main_chain_assistant_model_supersedes_systeminit() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"claude-opus-4-7"}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","model":"claude-sonnet-4-6","role":"assistant"}}"#,
    );

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-opus-4-7":{"inputTokens":10,"outputTokens":5000,"contextWindow":500000},"claude-sonnet-4-6":{"inputTokens":100,"outputTokens":100,"contextWindow":750000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("claude-sonnet-4-6"));
            assert_eq!(
                context_window_size,
                Some(750_000),
                "must use sonnet's window, not opus's higher-outputTokens entry"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_ignores_sidechain_assistant_model() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"msg_1","model":"claude-haiku-4-5","role":"assistant"}}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_2","model":"claude-haiku-4-5","role":"assistant"}}"#,
    );

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000},"claude-fable-5":{"inputTokens":100,"outputTokens":100,"contextWindow":1000000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(
                model.as_deref(),
                Some("claude-fable-5"),
                "a sidechain assistant event must never move the conversation model"
            );
            assert_eq!(context_window_size, Some(1_000_000));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_context_window_none_when_conversation_model_absent_from_modelusage() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
    );

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            model,
            context_window_size,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("claude-fable-5"));
            assert!(
                context_window_size.is_none(),
                "must be None so the frontend falls back to the Anthropic SSOT instead of a subagent's window"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_conversation_model_persists_across_turns_without_modelusage() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
    );
    let first = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5-20251001":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000},"claude-fable-5":{"inputTokens":100,"outputTokens":100,"contextWindow":1000000}}}"#;
    parse_line_str(&mut parser, first);

    let second = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.11,"result":""}"#;
    let chunk = parse_line_str(&mut parser, second).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { model, .. } => {
            assert_eq!(model.as_deref(), Some("claude-fable-5"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn capture_assistant_model_ignores_empty_or_missing_model() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","message":{"id":"msg_1","model":"","role":"assistant"}}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","message":{"id":"msg_2","role":"assistant"}}"#,
    );

    let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"","total_cost_usd":0.01}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { model, .. } => {
            assert_eq!(model.as_deref(), Some("claude-fable-5"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn authentication_failed_assistant_error_tags_the_ending_result() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","error":"authentication_failed","message":{"id":"msg_1","role":"assistant"}}"#,
    );
    let line = r#"{"type":"result","is_error":true,"result":"Failed to authenticate: OAuth session expired and could not be refreshed"}"#;
    match parse_line_str(&mut parser, line).unwrap() {
        AdapterMessage::Error {
            turn_ended, kind, ..
        } => {
            assert!(turn_ended);
            assert_eq!(kind, Some(TurnErrorKind::AuthenticationFailed));
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn server_error_assistant_error_leaves_the_ending_result_untagged() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","error":"server_error","message":{"id":"msg_1","role":"assistant"}}"#,
    );
    let line = r#"{"type":"result","is_error":true,"result":"API Error: 500"}"#;
    match parse_line_str(&mut parser, line).unwrap() {
        AdapterMessage::Error { kind, .. } => assert_eq!(kind, None),
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn turn_error_kind_does_not_leak_into_the_next_turn() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","error":"authentication_failed","message":{"id":"msg_1","role":"assistant"}}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"result","is_error":false,"session_id":"abc","result":"ok"}"#,
    );
    let line = r#"{"type":"result","is_error":true,"result":"boom"}"#;
    match parse_line_str(&mut parser, line).unwrap() {
        AdapterMessage::Error { kind, .. } => assert_eq!(kind, None),
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn sidechain_authentication_error_does_not_tag_the_main_turn() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","error":"authentication_failed","parent_tool_use_id":"toolu_1","message":{"id":"msg_1","role":"assistant"}}"#,
    );
    let line = r#"{"type":"result","is_error":true,"result":"boom"}"#;
    match parse_line_str(&mut parser, line).unwrap() {
        AdapterMessage::Error { kind, .. } => assert_eq!(kind, None),
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn parse_result_error_produces_error_chunk() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","is_error":true,"result":"Something went wrong"}"#;
    let (chunk, log_entry) = parse_line_full(&mut parser, line);
    match chunk.unwrap() {
        AdapterMessage::Error {
            content,
            turn_ended,
            kind,
            ..
        } => {
            assert_eq!(content, "Something went wrong");
            assert!(
                turn_ended,
                "an is_error result ends the turn of a live process"
            );
            assert_eq!(kind, None);
        }
        other => panic!("expected Error, got {other:?}"),
    }
    let entry = log_entry.expect("error result must produce a log entry");
    assert_eq!(entry.prefix, "RESULT");
    assert_eq!(entry.message, "error: 20 chars, kind=None");
}

#[test]
fn parse_result_startup_failure_shows_reason_and_errors() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"startup_failure_reason":"config_file_invalid","errors":["Claude configuration file at /home/speedwave/.claude.json is corrupted: Unexpected end of JSON input"]}"#;
    let (chunk, _) = parse_line_full(&mut parser, line);
    match chunk.unwrap() {
        AdapterMessage::Error { content, .. } => {
            assert!(content.contains("config_file_invalid"), "{content}");
            assert!(content.contains("is corrupted"), "{content}");
            assert!(!content.contains("without details"), "{content}");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn parse_result_startup_failure_without_errors_shows_reason() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"result","is_error":true,"startup_failure_reason":"config_file_invalid"}"#;
    let (chunk, _) = parse_line_full(&mut parser, line);
    match chunk.unwrap() {
        AdapterMessage::Error { content, .. } => {
            assert!(content.contains("config_file_invalid"), "{content}");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn parse_result_error_with_empty_result_returns_placeholder_error() {
    let mut parser = StreamParser::new();
    for line in [
        r#"{"type":"result","is_error":true,"result":""}"#,
        r#"{"type":"result","is_error":true}"#,
    ] {
        let (chunk, log_entry) = parse_line_full(&mut parser, line);
        let chunk = chunk.unwrap_or_else(|| {
            panic!("empty/missing error result must now produce a chunk, not be dropped: {line}")
        });
        let content = match chunk {
            AdapterMessage::Error { content, .. } => {
                assert!(
                    !content.trim().is_empty(),
                    "placeholder content must be non-empty so the UI has something to render"
                );
                content
            }
            other => panic!("expected Error chunk, got {other:?}"),
        };
        let entry =
            log_entry.unwrap_or_else(|| panic!("empty/missing error result must also log: {line}"));
        assert_eq!(entry.prefix, "RESULT");
        assert_eq!(
            entry.message,
            format!("error: {} chars, kind=None", content.chars().count())
        );
    }
}

#[test]
fn parse_result_without_usage_or_cost() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","is_error":false,"result":"","session_id":"abc"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            total_cost, usage, ..
        } => {
            assert!(total_cost.is_none());
            assert!(usage.is_none());
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_assistant_type_emits_no_chunk() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"assistant","message":{"role":"assistant","content":[]}}"#;
    assert!(parse_line_str(&mut parser, line).is_none());
    assert!(
        parser.pending_assistant_uuid.is_none(),
        "missing message.id must leave pending_assistant_uuid empty"
    );
}

#[test]
fn parse_assistant_with_id_captures_pending_uuid() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"assistant","message":{"id":"msg_abc123","role":"assistant","content":[]}}"#;
    let chunks = parse_line_all_str(&mut parser, line);
    assert!(chunks.is_empty(), "assistant event must not emit chunks");
    assert_eq!(parser.pending_assistant_uuid.as_deref(), Some("msg_abc123"));
}

#[test]
fn result_commits_pending_assistant_uuid_and_clears_it() {
    let mut parser = StreamParser::new();
    let assistant =
        r#"{"type":"assistant","message":{"id":"msg_turn1","role":"assistant","content":[]}}"#;
    let result = r#"{"type":"result","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.01,"usage":{"input_tokens":1,"output_tokens":1},"is_error":false,"result":""}"#;

    parse_line_str(&mut parser, assistant);
    let chunk = parse_line_str(&mut parser, result).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { assistant_uuid, .. } => {
            assert_eq!(assistant_uuid.as_deref(), Some("msg_turn1"));
        }
        other => panic!("expected Result, got {other:?}"),
    }

    parser.reset();
    let result2 = r#"{"type":"result","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.01,"is_error":false,"result":""}"#;
    let chunk = parse_line_str(&mut parser, result2).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { assistant_uuid, .. } => {
            assert!(
                assistant_uuid.is_none(),
                "stale uuid must not survive reset"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn result_lists_every_main_thread_response_of_the_turn_once() {
    let mut parser = StreamParser::new();
    for line in [
        r#"{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[]}}"#,
        r#"{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[]}}"#,
        r#"{"type":"assistant","parent_tool_use_id":"toolu_task","message":{"id":"msg_sub","role":"assistant","content":[]}}"#,
        r#"{"type":"assistant","message":{"id":"msg_2","role":"assistant","content":[]}}"#,
    ] {
        parse_line_str(&mut parser, line);
    }
    let result =
        r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
    match parse_line_str(&mut parser, result).unwrap() {
        AdapterMessage::TurnEnd {
            response_ids,
            assistant_uuid,
            ..
        } => {
            assert_eq!(response_ids, ["msg_1", "msg_2"]);
            assert_eq!(assistant_uuid.as_deref(), Some("msg_2"));
        }
        other => panic!("expected Result, got {other:?}"),
    }

    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","message":{"id":"msg_3","role":"assistant","content":[]}}"#,
    );
    match parse_line_str(&mut parser, result).unwrap() {
        AdapterMessage::TurnEnd { response_ids, .. } => assert_eq!(response_ids, ["msg_3"]),
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn an_error_result_carries_the_responses_of_its_turn_and_hands_none_on() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","message":{"id":"msg_err","role":"assistant","content":[]}}"#,
    );
    match parse_line_str(
        &mut parser,
        r#"{"type":"result","is_error":true,"result":"something broke"}"#,
    )
    .unwrap()
    {
        AdapterMessage::Error {
            response_ids,
            turn_ended,
            ..
        } => {
            assert!(turn_ended);
            assert_eq!(response_ids, ["msg_err"]);
        }
        other => panic!("expected Error, got {other:?}"),
    }
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","message":{"id":"msg_next","role":"assistant","content":[]}}"#,
    );
    let result =
        r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
    match parse_line_str(&mut parser, result).unwrap() {
        AdapterMessage::TurnEnd { response_ids, .. } => assert_eq!(response_ids, ["msg_next"]),
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn a_sidechain_line_sets_neither_the_assistant_uuid_nor_a_response_id() {
    let mut parser = StreamParser::new();
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","message":{"id":"msg_main","role":"assistant","content":[]}}"#,
    );
    parse_line_str(
        &mut parser,
        r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_sub","role":"assistant","content":[]}}"#,
    );
    let result =
        r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
    match parse_line_str(&mut parser, result).unwrap() {
        AdapterMessage::TurnEnd {
            response_ids,
            assistant_uuid,
            ..
        } => {
            assert_eq!(response_ids, ["msg_main"]);
            assert_eq!(assistant_uuid.as_deref(), Some("msg_main"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn a_result_without_responses_leaves_response_ids_off_the_wire() {
    let mut parser = StreamParser::new();
    let result =
        r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
    let chunk = parse_line_str(&mut parser, result).unwrap();
    let json = serde_json::to_value(&chunk).unwrap();
    assert!(json["data"].get("response_ids").is_none(), "{json}");
}

#[test]
fn assistant_uuid_does_not_leak_into_error_result() {
    let mut parser = StreamParser::new();
    let assistant =
        r#"{"type":"assistant","message":{"id":"msg_err","role":"assistant","content":[]}}"#;
    let error_result = r#"{"type":"result","is_error":true,"result":"something broke"}"#;
    parse_line_str(&mut parser, assistant);
    let chunk = parse_line_str(&mut parser, error_result).unwrap();
    assert!(matches!(chunk, AdapterMessage::Error { .. }));
    assert!(parser.pending_assistant_uuid.is_none());
}

#[test]
fn assistant_uuid_survives_message_stop_before_result() {
    let mut parser = StreamParser::new();
    let assistant =
        r#"{"type":"assistant","message":{"id":"msg_local","role":"assistant","content":[]}}"#;
    let stop = r#"{"type":"stream_event","event":{"type":"message_stop"}}"#;
    let result = r#"{"type":"result","session_id":"s1","total_cost_usd":0.04}"#;
    parse_line_str(&mut parser, assistant);
    parse_line_str(&mut parser, stop);
    let chunk = parse_line_str(&mut parser, result).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { assistant_uuid, .. } => {
            assert_eq!(assistant_uuid.as_deref(), Some("msg_local"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn user_message_with_text_and_id_emits_user_message_commit() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"id":"u_hello","role":"user","content":[{"type":"text","text":"hello"}]}}"#;
    let chunks = parse_line_all_str(&mut parser, line);
    assert_eq!(chunks.len(), 1);
    match &chunks[0] {
        AdapterMessage::UserMessageCommit { uuid } => assert_eq!(uuid, "u_hello"),
        other => panic!("expected UserMessageCommit, got {other:?}"),
    }
}

#[test]
fn user_message_tool_result_does_not_emit_commit() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"id":"u_tr","role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}"#;
    let chunks = parse_line_all_str(&mut parser, line);
    assert_eq!(chunks.len(), 1);
    assert!(matches!(&chunks[0], AdapterMessage::ToolResult { .. }));
}

#[test]
fn user_message_mixed_text_and_tool_result_emits_tool_result_only() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"id":"u_mix","role":"user","content":[{"type":"text","text":"here is the result"},{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}"#;
    let chunks = parse_line_all_str(&mut parser, line);
    assert_eq!(chunks.len(), 1);
    assert!(
        matches!(&chunks[0], AdapterMessage::ToolResult { .. }),
        "expected ToolResult, not UserMessageCommit, for mixed message"
    );
}

#[test]
fn user_message_commit_is_emitted_exactly_once() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"id":"u_once","role":"user","content":[{"type":"text","text":"hi"}]}}"#;
    assert_eq!(parse_line_all_str(&mut parser, line).len(), 1);
    assert_eq!(
        parse_line_all_str(&mut parser, line).len(),
        0,
        "second occurrence of same user UUID must not re-emit"
    );
}

#[test]
fn user_message_without_id_is_silent() {
    let mut parser = StreamParser::new();
    let line =
        r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}"#;
    assert!(parse_line_all_str(&mut parser, line).is_empty());
}

#[test]
fn user_message_commit_survives_reset() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"id":"u_persist","role":"user","content":[{"type":"text","text":"hi"}]}}"#;
    assert_eq!(parse_line_all_str(&mut parser, line).len(), 1);
    parser.reset();
    assert_eq!(
        parse_line_all_str(&mut parser, line).len(),
        0,
        "reset must not clear committed_user_uuids"
    );
}

#[test]
fn parse_system_non_actionable_is_not_surfaced() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","message":"hello"}"#;
    assert!(parse_line_str(&mut parser, line).is_none());
}

#[test]
fn parse_system_rate_limit_surfaces_as_error() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","message":"You've hit your limit · resets 5pm (UTC)"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::Error {
            content,
            turn_ended,
            kind,
            ..
        } => {
            assert!(content.contains("hit your limit"));
            assert!(!turn_ended, "a system message may arrive mid-turn");
            assert_eq!(kind, None);
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn parse_system_error_message_surfaces() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","message":"Error: connection refused"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::Error { content, .. } => {
            assert!(content.contains("Error: connection refused"));
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn parse_system_message_with_bare_error_word_is_not_actionable() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","message":"No errors found in session"}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "bare 'error' as substring should NOT be treated as actionable"
    );
}

#[test]
fn parse_system_empty_message_is_skipped() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","message":""}"#;
    assert!(parse_line_str(&mut parser, line).is_none());
}

#[test]
fn parse_system_init_extracts_model() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"init","model":"claude-opus-4-6"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::SessionInit {
            model, session_id, ..
        } => {
            assert_eq!(model, "claude-opus-4-6");
            assert!(session_id.is_none());
        }
        other => panic!("expected SystemInit, got {other:?}"),
    }
}

#[test]
fn parse_system_init_extracts_session_id_with_model() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"init","model":"claude-opus-4-6","session_id":"abc","tools":["Read","Write"],"mcp_servers":[],"message":""}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::SessionInit {
            model, session_id, ..
        } => {
            assert_eq!(model, "claude-opus-4-6");
            assert_eq!(session_id.as_deref(), Some("abc"));
        }
        other => panic!("expected SystemInit, got {other:?}"),
    }
}

#[test]
fn parse_system_init_without_model_still_surfaces_session_id() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"init","session_id":"abc"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::SessionInit {
            model, session_id, ..
        } => {
            assert_eq!(model, "");
            assert_eq!(session_id.as_deref(), Some("abc"));
        }
        other => panic!("expected SystemInit, got {other:?}"),
    }
}

#[test]
fn parse_system_init_with_empty_model_and_no_session_only_starts_the_turn() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"init","model":""}"#;
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, line)),
        vec![TurnOrigin::User],
        "init with empty model and no session id should only start the turn"
    );
}

#[test]
fn parse_system_init_with_null_model_only_starts_the_turn() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"init","model":null}"#;
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, line)),
        vec![TurnOrigin::User],
        "init with null model should only start the turn"
    );
}

fn turn_origins(chunks: &[AdapterMessage]) -> Vec<TurnOrigin> {
    chunks
        .iter()
        .filter_map(|c| match c {
            AdapterMessage::TurnStarted { origin } => Some(*origin),
            AdapterMessage::SessionInit { .. } => None,
            other => panic!("init must emit only SystemInit and TurnStarted, got {other:?}"),
        })
        .collect()
}

const SELF_STARTED_TURNS_CAPTURE: &str =
    include_str!("../../tests/fixtures/cc-self-started-turns.sanitized.ndjson");

#[test]
fn every_turn_in_the_capture_starts_with_its_origin() {
    let mut parser = StreamParser::new();
    let chunks: Vec<AdapterMessage> = capture_lines(SELF_STARTED_TURNS_CAPTURE)
        .iter()
        .flat_map(|l| parser.parse_line(l).0)
        .collect();
    let started: Vec<TurnOrigin> = chunks
        .iter()
        .filter_map(|c| match c {
            AdapterMessage::TurnStarted { origin } => Some(*origin),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        vec![
            TurnOrigin::User,
            TurnOrigin::TaskNotification,
            TurnOrigin::User,
            TurnOrigin::User,
            TurnOrigin::Scheduled,
            TurnOrigin::User,
        ]
    );
    let results = chunks
        .iter()
        .filter(|c| matches!(c, AdapterMessage::TurnEnd { .. }))
        .count();
    assert_eq!(
        results,
        started.len(),
        "every started turn ends in a result"
    );
    let after = parse_line_all_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"m","session_id":"s"}"#,
    );
    assert!(
        matches!(
            after[1],
            AdapterMessage::TurnStarted {
                origin: TurnOrigin::User
            }
        ),
        "a notification folded into the last turn must not mark the next one"
    );
}

#[test]
fn init_emits_turn_started_after_system_init() {
    let mut parser = StreamParser::new();
    let chunks = parse_line_all_str(
        &mut parser,
        r#"{"type":"system","subtype":"init","model":"m","session_id":"s"}"#,
    );
    assert!(matches!(chunks[0], AdapterMessage::SessionInit { .. }));
    assert!(matches!(
        chunks[1],
        AdapterMessage::TurnStarted {
            origin: TurnOrigin::User
        }
    ));
    assert_eq!(chunks.len(), 2);
}

#[test]
fn a_turn_origin_applies_to_the_next_turn_only() {
    let mut parser = StreamParser::new();
    let init = r#"{"type":"system","subtype":"init","model":"m"}"#;
    let notification =
        r#"{"type":"system","subtype":"task_notification","task_id":"t","status":"completed"}"#;
    assert!(parse_line_all_str(&mut parser, notification).is_empty());
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, init)),
        vec![TurnOrigin::TaskNotification]
    );
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, init)),
        vec![TurnOrigin::User]
    );
}

#[test]
fn a_notification_folded_into_a_running_turn_does_not_mark_the_next_one() {
    let mut parser = StreamParser::new();
    let init = r#"{"type":"system","subtype":"init","model":"m"}"#;
    let notification =
        r#"{"type":"system","subtype":"task_notification","task_id":"t","status":"completed"}"#;
    let result = r#"{"type":"result","subtype":"success","is_error":false,"session_id":"s"}"#;
    parse_line_all_str(&mut parser, init);
    parse_line_all_str(&mut parser, notification);
    parse_line_all_str(&mut parser, result);
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, init)),
        vec![TurnOrigin::User]
    );
}

#[test]
fn only_a_started_command_lifecycle_marks_a_scheduled_turn() {
    let mut parser = StreamParser::new();
    let init = r#"{"type":"system","subtype":"init","model":"m"}"#;
    let completed = r#"{"type":"command_lifecycle","command_uuid":"c","state":"completed"}"#;
    let started = r#"{"type":"command_lifecycle","command_uuid":"c","state":"started"}"#;
    let (chunks, log) = parse_line_full(&mut parser, completed);
    assert!(chunks.is_none());
    assert!(log.is_none(), "command_lifecycle is a known type");
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, init)),
        vec![TurnOrigin::User]
    );
    assert!(parse_line_all_str(&mut parser, started).is_empty());
    assert_eq!(
        turn_origins(&parse_line_all_str(&mut parser, init)),
        vec![TurnOrigin::Scheduled]
    );
}

#[test]
fn parse_system_non_init_subtype_unchanged() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"compact","message":"hello"}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "non-init subtype should not produce SystemInit"
    );
}

#[test]
fn parse_system_actionable_still_surfaces_as_error() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","message":"You've hit your limit · resets 5pm (UTC)"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::Error { content, .. } => assert!(content.contains("hit your limit")),
        other => panic!("expected Error, got {other:?}"),
    }
}

fn init_line_with_commands(commands: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": "abc",
        "model": "claude-opus-4-6",
        "slash_commands": commands,
        "plugins": [],
        "agents": [],
    })
}

fn system_init_commands(message: AdapterMessage) -> Option<Vec<CommandInfo>> {
    match message {
        AdapterMessage::SessionInit { slash_commands, .. } => slash_commands,
        other => panic!("expected SessionInit, got {other:?}"),
    }
}

fn visible_commands(init: &serde_json::Value) -> Option<Vec<CommandInfo>> {
    let names = init["slash_commands"].as_array()?;
    Some(
        names
            .iter()
            .filter_map(|name| name.as_str())
            .filter(|name| *name != "doctor")
            .map(|name| CommandInfo {
                name: name.to_string(),
                description: None,
                argument_hint: None,
                kind: CommandKind::Builtin,
                plugin: None,
            })
            .collect(),
    )
}

#[test]
fn parse_system_init_carries_the_commands_of_the_command_source() {
    let mut parser = StreamParser::new();
    parser.set_command_source(visible_commands);
    let (message, _) =
        parser.parse_system_message(&init_line_with_commands(&["clear", "doctor", "simplify"]));
    let commands = system_init_commands(message.unwrap()).expect("init list");
    let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["clear", "simplify"]);
}

#[test]
fn parse_system_init_without_a_command_source_carries_no_list() {
    let mut parser = StreamParser::new();
    let (message, _) = parser.parse_system_message(&init_line_with_commands(&["clear"]));
    assert!(system_init_commands(message.unwrap()).is_none());
}

#[test]
fn parse_system_init_without_a_slash_commands_key_carries_no_list() {
    let mut parser = StreamParser::new();
    parser.set_command_source(visible_commands);
    let (message, _) = parser.parse_system_message(&serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": "abc",
        "model": "claude-opus-4-6",
    }));
    assert!(system_init_commands(message.unwrap()).is_none());
}

#[test]
fn parse_system_init_keeps_the_list_when_the_model_is_missing() {
    let mut parser = StreamParser::new();
    parser.set_command_source(visible_commands);
    let (message, _) = parser.parse_system_message(&serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": "abc",
        "slash_commands": ["simplify"],
    }));
    let commands = system_init_commands(message.unwrap()).expect("init list");
    assert_eq!(commands.len(), 1);
}

#[test]
fn stream_chunk_control_chip_omits_uuid_when_none() {
    let chunk = AdapterMessage::ControlChip {
        command: "effort".to_string(),
        argument: "high".to_string(),
        uuid: None,
    };
    let json = serde_json::to_string(&chunk).unwrap();
    assert!(
        !json.contains("uuid"),
        "None uuid must be omitted, got: {json}"
    );
}

#[test]
fn parse_system_init_produces_log_entry() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"system","subtype":"init","model":"claude-opus-4-6"}"#;
    let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
    let (chunk, log_entry) = parser.parse_system_message(&parsed);
    assert!(chunk.is_some(), "expected Some(SystemInit)");
    let entry = log_entry.unwrap();
    assert_eq!(entry.prefix, "SYSTEM");
    assert_eq!(entry.message, "init: model=claude-opus-4-6");
}

fn parse_rate_limit(line: &str) -> (AdapterMessage, LogEntry) {
    let mut parser = StreamParser::new();
    let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
    let (chunks, log_entry) = parser.parse_line(&parsed);
    (
        chunks.into_iter().next().expect("a RateLimit chunk"),
        log_entry.expect("a RATE_LIMIT log entry"),
    )
}

#[test]
fn parse_rate_limit_event_stores_a_warning_fraction_as_percent() {
    let (chunk, entry) = parse_rate_limit(
        r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1738425600,"rateLimitType":"five_hour","utilization":0.6,"overageStatus":"rejected","isUsingOverage":false},"uuid":"u","session_id":"s"}"#,
    );
    match chunk {
        AdapterMessage::RateLimit {
            status,
            rate_limit_type,
            utilization_percent,
            resets_at,
            overage_status,
            is_using_overage,
        } => {
            assert_eq!(status, "allowed_warning");
            assert_eq!(rate_limit_type.as_deref(), Some("five_hour"));
            assert!((utilization_percent.unwrap() - 60.0).abs() < 1e-9);
            assert_eq!(resets_at, Some(1738425600));
            assert_eq!(overage_status.as_deref(), Some("rejected"));
            assert_eq!(is_using_overage, Some(false));
        }
        other => panic!("expected RateLimit, got {other:?}"),
    }
    assert_eq!(entry.prefix, "RATE_LIMIT");
    assert!(
        entry.message.contains("utilization=60%"),
        "{}",
        entry.message
    );
    assert!(
        entry.message.contains("type=five_hour"),
        "{}",
        entry.message
    );
}

#[test]
fn parse_rate_limit_event_ignores_a_utilization_that_is_not_a_fraction() {
    for raw in ["73.5", "1.01", "-0.1"] {
        let line = format!(
            r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"allowed_warning","utilization":{raw}}}}}"#
        );
        match parse_rate_limit(&line).0 {
            AdapterMessage::RateLimit {
                utilization_percent,
                status,
                ..
            } => {
                assert_eq!(utilization_percent, None, "{raw}");
                assert_eq!(status, "allowed_warning");
            }
            other => panic!("expected RateLimit, got {other:?}"),
        }
    }
}

#[test]
fn utilization_fraction_bounds_map_to_zero_and_one_hundred_percent() {
    assert_eq!(utilization_fraction_to_percent(0.0), Some(0.0));
    assert_eq!(utilization_fraction_to_percent(1.0), Some(100.0));
    assert_eq!(utilization_fraction_to_percent(f64::NAN), None);
}

#[test]
fn parse_rate_limit_event_accepts_legacy_snake_case_resets_at() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resets_at":1738425600}}"#;
    let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
    let (chunks, _) = parser.parse_line(&parsed);
    match chunks.into_iter().next() {
        Some(AdapterMessage::RateLimit { resets_at, .. }) => {
            assert_eq!(resets_at, Some(1738425600));
        }
        other => panic!("expected RateLimit, got {other:?}"),
    }
}

#[test]
fn parse_rate_limit_event_without_utilization_keeps_status_type_and_reset_time() {
    let (chunk, entry) = parse_rate_limit(
        r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1738425600,"rateLimitType":"seven_day","overageStatus":"rejected","isUsingOverage":false}}"#,
    );
    match chunk {
        AdapterMessage::RateLimit {
            status,
            rate_limit_type,
            utilization_percent,
            resets_at,
            ..
        } => {
            assert_eq!(status, "allowed");
            assert_eq!(rate_limit_type.as_deref(), Some("seven_day"));
            assert_eq!(utilization_percent, None);
            assert_eq!(resets_at, Some(1738425600));
        }
        other => panic!("expected RateLimit, got {other:?}"),
    }
    assert!(
        entry.message.contains("utilization=none"),
        "{}",
        entry.message
    );
}

#[test]
fn parse_rate_limit_event_with_only_a_status_leaves_every_other_field_absent() {
    match parse_rate_limit(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}"#)
        .0
    {
        AdapterMessage::RateLimit {
            status,
            rate_limit_type,
            utilization_percent,
            resets_at,
            overage_status,
            is_using_overage,
        } => {
            assert_eq!(status, "allowed");
            assert_eq!(rate_limit_type, None);
            assert_eq!(utilization_percent, None);
            assert_eq!(resets_at, None);
            assert_eq!(overage_status, None);
            assert_eq!(is_using_overage, None);
        }
        other => panic!("expected RateLimit, got {other:?}"),
    }
}

#[test]
fn parse_rate_limit_event_rejected_at_the_limit() {
    match parse_rate_limit(
        r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1738430000,"rateLimitType":"five_hour","utilization":1.0,"overageStatus":"allowed","isUsingOverage":true}}"#,
    )
    .0
    {
        AdapterMessage::RateLimit {
            status,
            utilization_percent,
            is_using_overage,
            overage_status,
            ..
        } => {
            assert_eq!(status, "rejected");
            assert!((utilization_percent.unwrap() - 100.0).abs() < 1e-9);
            assert_eq!(overage_status.as_deref(), Some("allowed"));
            assert_eq!(is_using_overage, Some(true));
        }
        other => panic!("expected RateLimit, got {other:?}"),
    }
}

#[test]
fn parse_invalid_json_is_skipped() {
    let mut parser = StreamParser::new();
    assert!(parse_line_str(&mut parser, "not json at all").is_none());
}

#[test]
fn parse_empty_line_is_skipped() {
    let mut parser = StreamParser::new();
    assert!(parse_line_str(&mut parser, "").is_none());
    assert!(parse_line_str(&mut parser, "   ").is_none());
    assert!(parse_line_str(&mut parser, "\t\n").is_none());
}

#[test]
fn parse_signature_delta_is_ignored() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"sig..."}}}"#;
    assert!(parse_line_str(&mut parser, line).is_none());
}

#[test]
fn full_turn_fixture_produces_expected_chunk_sequence() {
    let fixture = include_str!("../../tests/fixtures/full_turn.ndjson");
    let mut parser = StreamParser::new();
    let chunks: Vec<AdapterMessage> = fixture
        .lines()
        .filter_map(|line| parse_line_str(&mut parser, line))
        .collect();

    assert_eq!(chunks.len(), 10, "expected 10 chunks, got {}", chunks.len());

    match &chunks[0] {
        AdapterMessage::Text { content } => assert_eq!(content, "I'll read "),
        other => panic!("chunk 0: expected Text, got {other:?}"),
    }
    match &chunks[1] {
        AdapterMessage::Text { content } => assert_eq!(content, "the file."),
        other => panic!("chunk 1: expected Text, got {other:?}"),
    }
    match &chunks[2] {
        AdapterMessage::Thinking { content } => assert_eq!(content, ""),
        other => panic!("chunk 2: expected Thinking(''), got {other:?}"),
    }
    match &chunks[3] {
        AdapterMessage::Thinking { content } => assert_eq!(content, "Let me think about this..."),
        other => panic!("chunk 3: expected Thinking, got {other:?}"),
    }
    match &chunks[4] {
        AdapterMessage::ToolStart {
            tool_id,
            tool_name,
            kind,
        } => {
            assert_eq!(tool_id, "toolu_01ABC");
            assert_eq!(tool_name, "Read");
            assert_eq!(*kind, ToolKind::Read);
        }
        other => panic!("chunk 4: expected ToolStart, got {other:?}"),
    }
    match &chunks[5] {
        AdapterMessage::ToolInputDelta {
            tool_id,
            partial_json,
        } => {
            assert_eq!(tool_id, "toolu_01ABC");
            assert!(partial_json.contains("file_path"));
        }
        other => panic!("chunk 5: expected ToolInputDelta, got {other:?}"),
    }
    match &chunks[6] {
        AdapterMessage::ToolInputDelta { tool_id, .. } => {
            assert_eq!(tool_id, "toolu_01ABC");
        }
        other => panic!("chunk 6: expected ToolInputDelta, got {other:?}"),
    }
    match &chunks[7] {
        AdapterMessage::ToolResult {
            tool_id,
            content,
            is_error,
        } => {
            assert_eq!(tool_id, "toolu_01ABC");
            assert_eq!(content, "fn main() {}");
            assert!(!is_error);
        }
        other => panic!("chunk 7: expected ToolResult, got {other:?}"),
    }
    match &chunks[8] {
        AdapterMessage::Text { content } => {
            assert_eq!(content, "The file contains a main function.")
        }
        other => panic!("chunk 8: expected Text, got {other:?}"),
    }
    match &chunks[9] {
        AdapterMessage::TurnEnd {
            session_id,
            total_cost,
            usage,
            result_text,
            ..
        } => {
            assert_eq!(
                session_id.as_deref(),
                Some("550e8400-e29b-41d4-a716-446655440000")
            );
            assert_eq!(total_cost, &Some(0.003));
            let u = usage.as_ref().unwrap();
            assert_eq!(u.input_tokens, 100);
            assert_eq!(u.output_tokens, 50);
            assert!(result_text.is_none(), "empty result should produce None");
        }
        other => panic!("chunk 9: expected Result, got {other:?}"),
    }
}

#[test]
fn parse_ask_user_question_suppressed_in_stream_events() {
    let mut parser = StreamParser::new();

    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask1","name":"AskUserQuestion"}}}"#;
    let chunk = parse_line_str(&mut parser, start);
    assert!(chunk.is_none(), "AskUserQuestion should suppress ToolStart");

    let delta1 = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"question\":\"Pick a fruit\","}}}"#;
    assert!(
        parse_line_str(&mut parser, delta1).is_none(),
        "AskUserQuestion input_json_delta should be suppressed"
    );

    let delta2 = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"header\":\"Fruits\",\"multiSelect\":false,\"options\":[{\"label\":\"Apple\",\"value\":\"apple\"},{\"label\":\"Banana\",\"value\":\"banana\"}]}"}}}"#;
    assert!(
        parse_line_str(&mut parser, delta2).is_none(),
        "AskUserQuestion input_json_delta should be suppressed"
    );

    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
    assert!(
        parse_line_str(&mut parser, stop).is_none(),
        "AskUserQuestion should not be emitted from stream events (handled via control_request)"
    );
}

#[test]
fn parse_ask_user_question_cleans_up_active_blocks() {
    let mut parser = StreamParser::new();

    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask2","name":"AskUserQuestion"}}}"#;
    parse_line_str(&mut parser, start);

    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"question\":\"Yes or no?\",\"header\":\"\",\"multiSelect\":false,\"options\":[]}"}}}"#;
    parse_line_str(&mut parser, delta);

    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
    parse_line_str(&mut parser, stop);

    assert!(parser.active_blocks.is_empty());
}

#[test]
fn parse_ask_user_question_wrapped_format_suppressed_in_stream() {
    let mut parser = StreamParser::new();

    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask3","name":"AskUserQuestion"}}}"#;
    parse_line_str(&mut parser, start);

    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"questions\":[{\"question\":\"Co wolisz?\",\"header\":\"Owoc\",\"multiSelect\":false,\"options\":[{\"label\":\"Gruszki\",\"description\":\"Zielone\"},{\"label\":\"Banany\",\"description\":\"Żółte\"}]}]}"}}}"#;
    parse_line_str(&mut parser, delta);

    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
    assert!(
        parse_line_str(&mut parser, stop).is_none(),
        "AskUserQuestion should not be emitted from stream events"
    );
}

#[test]
fn try_parse_control_request_returns_none_for_stream_event() {
    let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}}"#;
    assert!(try_parse_control_request_str(line).is_none());
}

#[test]
fn try_parse_control_request_parses_ask_user_question() {
    let line = r#"{"type":"control_request","request_id":"req_1","request":{"tool_name":"AskUserQuestion","tool_use_id":"toolu_ask_ctrl","input":{"question":"Pick one","header":"Choice","multiSelect":false,"options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]}}}"#;
    let req = try_parse_control_request_str(line).unwrap();
    assert_eq!(req.request_id, "req_1");
    assert_eq!(req.tool_name, "AskUserQuestion");
    assert_eq!(req.tool_use_id, "toolu_ask_ctrl");
    assert_eq!(req.input["question"], "Pick one");
}

#[test]
fn try_parse_control_request_parses_regular_tool() {
    let line = r#"{"type":"control_request","request_id":"req_2","request":{"tool_name":"Bash","tool_use_id":"toolu_bash1","input":{"command":"ls"}}}"#;
    let req = try_parse_control_request_str(line).unwrap();
    assert_eq!(req.request_id, "req_2");
    assert_eq!(req.tool_name, "Bash");
    assert_eq!(req.tool_use_id, "toolu_bash1");
}

const SAFETY_CHECK_CAPTURE: &str =
    include_str!("../../tests/fixtures/cc-safety-check.sanitized.json");

fn safety_check_capture() -> serde_json::Value {
    serde_json::from_str(SAFETY_CHECK_CAPTURE).unwrap()
}

#[test]
fn a_tool_call_claude_codes_safety_check_holds_is_reported_with_its_reason() {
    let capture = safety_check_capture();
    let request = &capture["control_request"];
    let reason = request["request"]["decision_reason"].as_str().unwrap();
    assert_eq!(request["request"]["decision_reason_type"], "safetyCheck");
    let req = try_parse_control_request_str(&request.to_string()).unwrap();
    assert_eq!(req.safety_check.as_deref(), Some(reason));
    let Some(AdapterMessage::PermissionRequest {
        request_id,
        held_reason,
        ..
    }) = control_request_message(&req)
    else {
        panic!("expected a permission request");
    };
    assert_eq!(request_id, request["request_id"].as_str().unwrap());
    assert_eq!(held_reason.as_deref(), Some(reason));
}

#[test]
fn a_safety_check_nested_in_subcommand_results_is_reported() {
    let line = r#"{"type":"control_request","request_id":"req_3","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_bash2","input":{"command":"ls && rm -rf \"$V/\""},"decision_reason":"One subcommand needs manual approval","decision_reason_type":"subcommandResults","classifier_approvable":false}}"#;
    let req = try_parse_control_request_str(line).unwrap();
    assert!(req.safety_check.is_some());
}

#[test]
fn a_tool_call_without_a_safety_check_has_no_held_reason() {
    let line = r#"{"type":"control_request","request_id":"req_2","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_bash1","input":{"command":"ls"},"decision_reason_type":"mode"}}"#;
    let req = try_parse_control_request_str(line).unwrap();
    assert_eq!(req.safety_check, None);
    let Some(AdapterMessage::PermissionRequest { held_reason, .. }) = control_request_message(&req)
    else {
        panic!("expected a permission request");
    };
    assert_eq!(held_reason, None);
}

#[test]
fn tool_use_with_empty_id_returns_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"","name":"Read"}}}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "empty tool_use id should return None"
    );
}

#[test]
fn tool_use_with_missing_id_returns_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","name":"Read"}}}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "missing tool_use id should return None"
    );
}

#[test]
fn tool_use_with_empty_name_returns_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01","name":""}}}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "empty tool_use name should return None"
    );
}

#[test]
fn tool_use_with_missing_name_returns_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01"}}}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "missing tool_use name should return None"
    );
}

#[test]
fn tool_result_with_empty_tool_use_id_returns_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"","content":"file contents"}]}}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "empty tool_use_id in tool_result should return None"
    );
}

#[test]
fn tool_result_with_missing_tool_use_id_returns_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"file contents"}]}}"#;
    assert!(
        parse_line_str(&mut parser, line).is_none(),
        "missing tool_use_id in tool_result should return None"
    );
}

#[test]
fn result_with_missing_session_id_still_emits_result() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","is_error":false,"result":"","total_cost_usd":0.01}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { session_id, .. } => {
            assert_eq!(session_id, None, "a missing session_id stays absent");
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn control_request_turn_fixture_produces_expected_chunks() {
    let fixture = include_str!("../../tests/fixtures/control_request_turn.ndjson");
    let mut parser = StreamParser::new();
    let mut chunks: Vec<AdapterMessage> = Vec::new();

    for line in fixture.lines() {
        if let Some(ctrl) = try_parse_control_request_str(line) {
            if ctrl.tool_name == ASK_USER_TOOL_NAME {
                if let Some(chunk) = control_request_message(&ctrl) {
                    chunks.push(chunk);
                }
            }
            continue;
        }
        if let Some(chunk) = parse_line_str(&mut parser, line) {
            chunks.push(chunk);
        }
    }

    assert_eq!(chunks.len(), 4, "expected 4 chunks, got {}", chunks.len());

    match &chunks[0] {
        AdapterMessage::Text { content } => assert_eq!(content, "Let me check."),
        other => panic!("chunk 0: expected Text, got {other:?}"),
    }
    match &chunks[1] {
        AdapterMessage::AskUserQuestion {
            tool_id,
            questions,
            current_index,
        } => {
            assert_eq!(tool_id, "toolu_ask_ctrl1");
            assert_eq!(*current_index, 0);
            assert_eq!(questions.len(), 1);
            assert_eq!(questions[0].question, "Allow file read?");
        }
        other => panic!("chunk 1: expected AskUserQuestion, got {other:?}"),
    }
    match &chunks[2] {
        AdapterMessage::Text { content } => assert_eq!(content, "Done."),
        other => panic!("chunk 2: expected Text, got {other:?}"),
    }
    match &chunks[3] {
        AdapterMessage::TurnEnd { session_id, .. } => {
            assert_eq!(session_id.as_deref(), Some("ctrl-session-001"));
        }
        other => panic!("chunk 3: expected Result, got {other:?}"),
    }
}

#[test]
fn slash_command_result_includes_result_text() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"abc","total_cost_usd":0.0,"usage":{"input_tokens":0,"output_tokens":0},"is_error":false,"result":"Session cost: $0.003\nTotal cost: $0.015"}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { result_text, .. } => {
            assert_eq!(
                result_text.as_deref(),
                Some("Session cost: $0.003\nTotal cost: $0.015")
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn whitespace_only_result_is_none() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"  \n  "}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { result_text, .. } => {
            assert!(
                result_text.is_none(),
                "whitespace-only result should be None"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

fn assistant_line(input: u64, cr: u64, cw: u64, out: u64, parent: Option<&str>) -> String {
    let parent = parent.map_or("null".to_string(), |p| format!("\"{p}\""));
    format!(
        r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"id":"msg_1","role":"assistant","usage":{{"input_tokens":{input},"cache_read_input_tokens":{cr},"cache_creation_input_tokens":{cw},"output_tokens":{out}}}}}}}"#
    )
}

const RESULT_LINE: &str = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.01,"usage":{"input_tokens":10,"output_tokens":20}}"#;

#[test]
fn result_carries_last_assistant_call_usage_not_the_turn_sum() {
    let mut parser = StreamParser::new();
    for cr in [110_000, 120_000, 130_000] {
        parse_line_str(&mut parser, &assistant_line(5, cr, 100, 50, None));
    }
    let chunk = parse_line_str(&mut parser, RESULT_LINE).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { context_usage, .. } => {
            let cu = context_usage.expect("context_usage must be present");
            assert_eq!(cu.cache_read_tokens, 130_000);
            assert_eq!(cu.input_tokens, 5);
            assert_eq!(cu.cache_write_tokens, 100);
            assert_eq!(cu.output_tokens, 50);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn sidechain_assistant_usage_never_moves_the_context_meter() {
    let mut parser = StreamParser::new();
    parse_line_str(&mut parser, &assistant_line(5, 60_000, 100, 50, None));
    parse_line_str(
        &mut parser,
        &assistant_line(9, 180_000, 900, 90, Some("toolu_task_1")),
    );
    let chunk = parse_line_str(&mut parser, RESULT_LINE).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { context_usage, .. } => {
            assert_eq!(context_usage.unwrap().cache_read_tokens, 60_000);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn is_sidechain_event_true_via_parent_tool_use_id() {
    let v = serde_json::json!({"parent_tool_use_id": "toolu_1"});
    assert!(is_sidechain_event(&v));
}

#[test]
fn is_sidechain_event_true_via_is_sidechain_flag() {
    let v = serde_json::json!({"isSidechain": true});
    assert!(is_sidechain_event(&v));
}

#[test]
fn is_sidechain_event_true_when_both_signals_present() {
    let v = serde_json::json!({"parent_tool_use_id": "toolu_1", "isSidechain": true});
    assert!(is_sidechain_event(&v));
}

#[test]
fn is_sidechain_event_false_when_neither_signal_present() {
    let v = serde_json::json!({"type": "assistant"});
    assert!(!is_sidechain_event(&v));
}

#[test]
fn is_sidechain_event_false_for_null_parent_and_false_is_sidechain() {
    let v = serde_json::json!({"parent_tool_use_id": null, "isSidechain": false});
    assert!(!is_sidechain_event(&v));
}

#[test]
fn is_sidechain_event_false_for_non_boolean_is_sidechain() {
    let v = serde_json::json!({"isSidechain": "true"});
    assert!(!is_sidechain_event(&v));
}

#[test]
fn all_zero_assistant_usage_keeps_previous_context_usage() {
    let mut parser = StreamParser::new();
    parse_line_str(&mut parser, &assistant_line(5, 60_000, 100, 50, None));
    parse_line_str(&mut parser, &assistant_line(0, 0, 0, 0, None));
    let chunk = parse_line_str(&mut parser, RESULT_LINE).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { context_usage, .. } => {
            assert_eq!(context_usage.unwrap().cache_read_tokens, 60_000);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn context_usage_absent_before_any_assistant_call_then_persists_across_turns() {
    let mut parser = StreamParser::new();
    match parse_line_str(&mut parser, RESULT_LINE).unwrap() {
        AdapterMessage::TurnEnd { context_usage, .. } => assert!(context_usage.is_none()),
        other => panic!("expected Result, got {other:?}"),
    }
    parse_line_str(&mut parser, &assistant_line(5, 70_000, 100, 50, None));
    parse_line_str(&mut parser, RESULT_LINE).unwrap();
    match parse_line_str(&mut parser, RESULT_LINE).unwrap() {
        AdapterMessage::TurnEnd { context_usage, .. } => {
            assert_eq!(context_usage.unwrap().cache_read_tokens, 70_000);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn restore_session_snapshot_seeds_context_usage_for_first_result() {
    let mut parser = StreamParser::new();
    parser.restore_session_snapshot(
        TurnUsage::default(),
        None,
        None,
        Some(TurnUsage {
            input_tokens: 2,
            output_tokens: 1_660,
            cache_read_tokens: 66_844,
            cache_write_tokens: 4_920,
        }),
    );
    match parse_line_str(&mut parser, RESULT_LINE).unwrap() {
        AdapterMessage::TurnEnd { context_usage, .. } => {
            assert_eq!(context_usage.unwrap().cache_read_tokens, 66_844);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn slash_command_fixture_produces_result_with_text() {
    let fixture = include_str!("../../tests/fixtures/slash_command_turn.ndjson");
    let mut parser = StreamParser::new();
    let chunks: Vec<AdapterMessage> = fixture
        .lines()
        .filter_map(|line| parse_line_str(&mut parser, line))
        .collect();

    assert_eq!(chunks.len(), 1, "expected 1 chunk, got {}", chunks.len());
    match &chunks[0] {
        AdapterMessage::TurnEnd {
            result_text,
            session_id,
            ..
        } => {
            assert_eq!(
                session_id.as_deref(),
                Some("550e8400-e29b-41d4-a716-446655440000")
            );
            assert!(
                result_text.is_some(),
                "slash command should have result_text"
            );
            assert!(result_text.as_ref().unwrap().contains("Session cost"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn tool_use_start_produces_log_entry() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"Read","input":{}}}}"#;
    let (chunk, log_entry) = parse_line_full(&mut parser, line);
    assert!(chunk.is_some(), "should produce ToolStart chunk");
    let entry = log_entry.unwrap();
    assert_eq!(entry.prefix, "TOOL");
    assert!(
        entry.message.contains("start: Read (toolu_01ABC)"),
        "message: {}",
        entry.message
    );
}

#[test]
fn tool_use_stop_produces_log_entry() {
    let mut parser = StreamParser::new();
    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"Read","input":{}}}}"#;
    parse_line_full(&mut parser, start);
    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
    let (chunk, log_entry) = parse_line_full(&mut parser, stop);
    assert!(chunk.is_none(), "content_block_stop should not emit chunk");
    let entry = log_entry.unwrap();
    assert_eq!(entry.prefix, "TOOL");
    assert!(
        entry.message.contains("stop: Read (toolu_01ABC)"),
        "message: {}",
        entry.message
    );
}

#[test]
fn content_block_stop_without_tool_produces_no_log_entry() {
    let mut parser = StreamParser::new();
    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":99}}"#;
    let (chunk, log_entry) = parse_line_full(&mut parser, stop);
    assert!(chunk.is_none());
    assert!(log_entry.is_none());
}

#[test]
fn result_produces_log_entry() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"abc123","total_cost_usd":0.003,"is_error":false,"result":""}"#;
    let (chunk, log_entry) = parse_line_full(&mut parser, line);
    assert!(chunk.is_some(), "should produce Result chunk");
    let entry = log_entry.unwrap();
    assert_eq!(entry.prefix, "RESULT");
    assert_eq!(entry.message, "turn complete");
}

#[test]
fn text_delta_produces_no_log_entry() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}}"#;
    let (_chunk, log_entry) = parse_line_full(&mut parser, line);
    assert!(
        log_entry.is_none(),
        "text_delta should not produce log entry"
    );
}

#[test]
fn user_tool_result_produces_log_entry() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_01ABC","content":"output","is_error":true}]}}"#;
    let (chunk, log_entry) = parse_line_full(&mut parser, line);
    assert!(chunk.is_some(), "should produce ToolResult chunk");
    let entry = log_entry.unwrap();
    assert_eq!(entry.prefix, "TOOL");
    assert!(
        entry.message.contains("result: toolu_01ABC error=true"),
        "message: {}",
        entry.message
    );
}

#[test]
fn user_tool_result_no_error_produces_log_entry() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t2","content":"ok"}]}}"#;
    let (_chunk, log_entry) = parse_line_full(&mut parser, line);
    let entry = log_entry.unwrap();
    assert!(
        entry.message.contains("result: t2 error=false"),
        "message: {}",
        entry.message
    );
}

#[test]
fn turn_usage_from_jsonl_maps_all_fields() {
    let u = serde_json::json!({
        "input_tokens": 12,
        "output_tokens": 34,
        "cache_read_input_tokens": 56,
        "cache_creation_input_tokens": 78,
    });
    let turn = turn_usage_from_jsonl(&u).expect("object must parse");
    assert_eq!(turn.input_tokens, 12);
    assert_eq!(turn.output_tokens, 34);
    assert_eq!(turn.cache_read_tokens, 56);
    assert_eq!(turn.cache_write_tokens, 78);
}

#[test]
fn turn_usage_from_jsonl_zero_fills_missing_fields() {
    let u = serde_json::json!({ "input_tokens": 5 });
    let turn = turn_usage_from_jsonl(&u).expect("partial object must parse");
    assert_eq!(turn.input_tokens, 5);
    assert_eq!(turn.output_tokens, 0);
    assert_eq!(turn.cache_read_tokens, 0);
    assert_eq!(turn.cache_write_tokens, 0);
}

#[test]
fn turn_usage_from_jsonl_zero_fills_malformed_values() {
    let u = serde_json::json!({
        "input_tokens": "many",
        "output_tokens": -3,
        "cache_read_input_tokens": 1.5,
        "cache_creation_input_tokens": null,
    });
    let turn = turn_usage_from_jsonl(&u).expect("object must parse");
    assert_eq!(turn, TurnUsage::default());
}

#[test]
fn turn_usage_from_jsonl_non_object_is_none() {
    for v in [
        serde_json::Value::Null,
        serde_json::json!("usage"),
        serde_json::json!(7),
        serde_json::json!([1, 2]),
    ] {
        assert!(turn_usage_from_jsonl(&v).is_none(), "expected None for {v}");
    }
}

#[test]
fn parse_result_emits_turn_usage_from_flat_per_step_usage() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"s1","is_error":false,"result":"","total_cost_usd":0.003,"usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":30,"cache_creation_input_tokens":40}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            ..
        } => {
            let t = turn_usage.expect("turn_usage should be populated");
            assert_eq!(t.input_tokens, 10);
            assert_eq!(t.output_tokens, 20);
            assert_eq!(t.cache_read_tokens, 30);
            assert_eq!(t.cache_write_tokens, 40);
            assert_eq!(turn_cost, Some(0.003));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_three_turn_cumulative_modelusage_produces_correct_deltas() {
    let mut parser = StreamParser::new();
    let t1 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.01,"modelUsage":{"claude-opus-4-7":{"inputTokens":5,"outputTokens":3,"cacheReadInputTokens":0,"cacheCreationInputTokens":10}}}"#;
    let c1 = parse_line_str(&mut parser, t1).unwrap();
    match c1 {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            ..
        } => {
            let t = turn_usage.unwrap();
            assert_eq!(t.input_tokens, 5);
            assert_eq!(t.output_tokens, 3);
            assert_eq!(t.cache_read_tokens, 0);
            assert_eq!(t.cache_write_tokens, 10);
            assert_eq!(turn_cost, Some(0.01));
        }
        other => panic!("expected Result, got {other:?}"),
    }

    let t2 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.025,"modelUsage":{"claude-opus-4-7":{"inputTokens":12,"outputTokens":8,"cacheReadInputTokens":100,"cacheCreationInputTokens":10}}}"#;
    let c2 = parse_line_str(&mut parser, t2).unwrap();
    match c2 {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            ..
        } => {
            let t = turn_usage.unwrap();
            assert_eq!(t.input_tokens, 7);
            assert_eq!(t.output_tokens, 5);
            assert_eq!(t.cache_read_tokens, 100);
            assert_eq!(t.cache_write_tokens, 0);
            assert!((turn_cost.unwrap() - 0.015).abs() < 1e-9);
        }
        other => panic!("expected Result, got {other:?}"),
    }

    let t3 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.040,"modelUsage":{"claude-opus-4-7":{"inputTokens":20,"outputTokens":13,"cacheReadInputTokens":200,"cacheCreationInputTokens":10}}}"#;
    let c3 = parse_line_str(&mut parser, t3).unwrap();
    match c3 {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            ..
        } => {
            let t = turn_usage.unwrap();
            assert_eq!(t.input_tokens, 8);
            assert_eq!(t.output_tokens, 5);
            assert_eq!(t.cache_read_tokens, 100);
            assert_eq!(t.cache_write_tokens, 0);
            assert!((turn_cost.unwrap() - 0.015).abs() < 1e-9);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_resume_session_restores_snapshot_correctly() {
    let mut parser = StreamParser::new();
    parser.restore_session_snapshot(
        TurnUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 200,
            cache_write_tokens: 30,
        },
        Some(0.25),
        Some("claude-sonnet-4-6".to_string()),
        None,
    );

    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.30,"modelUsage":{"claude-sonnet-4-6":{"inputTokens":110,"outputTokens":55,"cacheReadInputTokens":200,"cacheCreationInputTokens":30}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            model,
            ..
        } => {
            let t = turn_usage.unwrap();
            assert_eq!(t.input_tokens, 10);
            assert_eq!(t.output_tokens, 5);
            assert_eq!(t.cache_read_tokens, 0);
            assert_eq!(t.cache_write_tokens, 0);
            assert!((turn_cost.unwrap() - 0.05).abs() < 1e-9);
            assert_eq!(model.as_deref(), Some("claude-sonnet-4-6"));
        }
        other => panic!("expected Result, got {other:?}"),
    }

    let snap = parser.previous_session_usage;
    assert_eq!(snap.input_tokens, 110);
    assert_eq!(snap.output_tokens, 55);
}

#[test]
fn parse_result_uses_systeminit_model_when_modelusage_absent() {
    let mut parser = StreamParser::new();
    let init = r#"{"type":"system","subtype":"init","model":"claude-haiku-4-5"}"#;
    parse_line_str(&mut parser, init);

    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.001,"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { model, .. } => {
            assert_eq!(model.as_deref(), Some("claude-haiku-4-5"));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_without_any_usage_emits_no_turn_usage() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":""}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            model,
            ..
        } => {
            assert!(turn_usage.is_none());
            assert!(turn_cost.is_none());
            assert!(model.is_none());
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_treats_missing_cache_fields_as_zero() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.001,"usage":{"input_tokens":3,"output_tokens":4}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { turn_usage, .. } => {
            let t = turn_usage.unwrap();
            assert_eq!(t.input_tokens, 3);
            assert_eq!(t.output_tokens, 4);
            assert_eq!(t.cache_read_tokens, 0);
            assert_eq!(t.cache_write_tokens, 0);
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_first_turn_cost_uses_total_cost_when_no_prior_snapshot() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.123,"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { turn_cost, .. } => {
            assert_eq!(turn_cost, Some(0.123));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_turn_cost_is_none_when_total_cost_absent() {
    let mut parser = StreamParser::new();
    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","usage":{"input_tokens":1,"output_tokens":1}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { turn_cost, .. } => {
            assert!(turn_cost.is_none());
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn new_session_resets_cumulative_snapshot_and_model() {
    let mut parser = StreamParser::new();
    parser.restore_session_snapshot(
        TurnUsage {
            input_tokens: 10,
            output_tokens: 10,
            cache_read_tokens: 10,
            cache_write_tokens: 10,
        },
        Some(0.5),
        Some("claude-opus-4-7".to_string()),
        None,
    );
    parser.new_session();
    assert_eq!(parser.previous_session_usage, TurnUsage::default());
    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.001,"usage":{"input_tokens":2,"output_tokens":3}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            ..
        } => {
            assert_eq!(turn_usage.unwrap().input_tokens, 2);
            assert_eq!(turn_cost, Some(0.001));
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn parse_result_with_negative_cost_delta_drops_turn_cost() {
    let mut parser = StreamParser::new();
    let t1 =
        r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.50}"#;
    parse_line_str(&mut parser, t1);
    let t2 =
        r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.30}"#;
    let chunk = parse_line_str(&mut parser, t2).unwrap();
    match chunk {
        AdapterMessage::TurnEnd { turn_cost, .. } => {
            assert!(
                turn_cost.is_none(),
                "negative delta should drop turn_cost, got {turn_cost:?}"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn extract_cumulative_usage_sums_multiple_models() {
    let parsed: serde_json::Value = serde_json::from_str(
        r#"{
            "modelUsage": {
                "claude-opus-4-7": {"inputTokens":5,"outputTokens":3,"cacheReadInputTokens":0,"cacheCreationInputTokens":0},
                "claude-sonnet-4-6": {"inputTokens":2,"outputTokens":1,"cacheReadInputTokens":10,"cacheCreationInputTokens":0}
            }
        }"#,
    )
    .unwrap();
    let cumulative = extract_cumulative_usage(&parsed).unwrap();
    assert_eq!(cumulative.input_tokens, 7);
    assert_eq!(cumulative.output_tokens, 4);
    assert_eq!(cumulative.cache_read_tokens, 10);
    assert_eq!(cumulative.cache_write_tokens, 0);
}

#[test]
fn extract_cumulative_usage_counts_json_float_counts() {
    let parsed: serde_json::Value = serde_json::from_str(
        r#"{
            "modelUsage": {
                "claude-opus-4-7": {"inputTokens":7.0,"outputTokens":20.0,"cacheReadInputTokens":5,"cacheCreationInputTokens":-1.0}
            }
        }"#,
    )
    .unwrap();

    let cumulative = extract_cumulative_usage(&parsed).unwrap();

    assert_eq!(
        (
            cumulative.input_tokens,
            cumulative.output_tokens,
            cumulative.cache_read_tokens,
            cumulative.cache_write_tokens
        ),
        (7, 20, 5, 0)
    );
}

#[test]
fn the_dominant_model_counts_a_json_float_output_count() {
    let parsed: serde_json::Value = serde_json::from_str(
        r#"{"claude-haiku-4-5": {"outputTokens": 3}, "claude-fable-5": {"outputTokens": 9.0}}"#,
    )
    .unwrap();

    assert_eq!(
        dominant_model_by_output_tokens(parsed.as_object()).as_deref(),
        Some("claude-fable-5")
    );
}

#[test]
fn extract_cumulative_usage_returns_none_for_absent_model_usage() {
    let parsed: serde_json::Value = serde_json::from_str(r#"{"modelUsage": {}}"#).unwrap();
    assert!(extract_cumulative_usage(&parsed).is_none());
    let parsed2: serde_json::Value = serde_json::from_str(r#"{}"#).unwrap();
    assert!(extract_cumulative_usage(&parsed2).is_none());
}

#[test]
fn first_turn_after_resume_seed_emits_delta_not_cumulative() {
    let mut parser = StreamParser::new();
    parser.restore_session_snapshot(
        TurnUsage {
            input_tokens: 90,
            output_tokens: 40,
            cache_read_tokens: 150,
            cache_write_tokens: 20,
        },
        Some(0.20),
        Some("claude-opus-4-7".to_string()),
        None,
    );

    let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.27,"modelUsage":{"claude-opus-4-7":{"inputTokens":95,"outputTokens":43,"cacheReadInputTokens":150,"cacheCreationInputTokens":20}}}"#;
    let chunk = parse_line_str(&mut parser, line).unwrap();
    match chunk {
        AdapterMessage::TurnEnd {
            turn_usage,
            turn_cost,
            ..
        } => {
            let t = turn_usage.expect("turn_usage must be present");
            assert_eq!(
                t.input_tokens, 5,
                "input delta must be 95-90, not full cumulative"
            );
            assert_eq!(
                t.output_tokens, 3,
                "output delta must be 43-40, not full cumulative"
            );
            assert_eq!(t.cache_read_tokens, 0);
            assert_eq!(t.cache_write_tokens, 0);
            let cost = turn_cost.expect("turn_cost must be present");
            assert!(
                (cost - 0.07).abs() < 1e-9,
                "cost delta must be 0.27-0.20, got {cost}"
            );
        }
        other => panic!("expected Result, got {other:?}"),
    }
}

#[test]
fn stream_parser_session_log_entries_carry_no_user_content() {
    const SENTINEL: &str = "SENTINEL-997-stream";
    let lines = [
        serde_json::json!({"type":"stream_event","event":{"type":"content_block_start","index":0,
            "content_block":{"type":"tool_use","id":"toolu_S1","name":"Write","input":{"content":SENTINEL}}}}),
        serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,
            "delta":{"type":"input_json_delta","partial_json":format!("{{\"file_path\":\"/tmp/{SENTINEL}\"}}")}}}),
        serde_json::json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}}),
        serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,
            "delta":{"type":"text_delta","text":SENTINEL}}}),
        serde_json::json!({"type":"assistant","message":{"id":"msg_S","role":"assistant","model":"claude-opus-4-6",
            "content":[{"type":"text","text":SENTINEL},
                       {"type":"tool_use","id":"toolu_S1","name":"Write","input":{"command":SENTINEL}}]}}),
        serde_json::json!({"type":"user","message":{"role":"user",
            "content":[{"type":"tool_result","tool_use_id":"toolu_S1","content":SENTINEL}]}}),
        serde_json::json!({"type":"user","message":{"role":"user",
            "content":[{"type":"tool_result","tool_use_id":"toolu_S2","is_error":true,
                        "content":[{"type":"text","text":SENTINEL}]}]}}),
        serde_json::json!({"type":"user","message":{"id":"msg_U","role":"user",
            "content":[{"type":"text","text":SENTINEL}]}}),
        serde_json::json!({"type":"system","subtype":"status","message":format!("Error: {SENTINEL}")}),
        serde_json::json!({"type":"system","subtype":"status","content":format!("Compacting {SENTINEL}")}),
        serde_json::json!({"type":"result","is_error":true,"result":SENTINEL}),
        serde_json::json!({"type":"result","is_error":false,"result":SENTINEL,"session_id":"sid"}),
    ];
    let mut parser = StreamParser::new();
    let mut logged = Vec::new();
    for line in &lines {
        let (_chunks, entry) = parser.parse_line(line);
        logged.extend(entry.map(|e| format!("{}: {}", e.prefix, e.message)));
    }
    assert!(
        logged.contains(&"TOOL: start: Write (toolu_S1)".to_string()),
        "tool metadata stays in the log: {logged:?}"
    );
    assert!(
        logged.contains(&"RESULT: error: 19 chars, kind=None".to_string()),
        "the error result is logged by size: {logged:?}"
    );
    for entry in &logged {
        assert!(
            !entry.contains("SENTINEL-997"),
            "a known value reached the session log: {entry}"
        );
    }
}

#[test]
fn system_message_log_entry_names_size_and_pattern_only() {
    let mut parser = StreamParser::new();
    let parsed = serde_json::json!({"type":"system","message":"You hit your limit"});
    let (chunk, entry) = parser.parse_system_message(&parsed);
    assert!(
        chunk.is_some(),
        "an actionable message still reaches the UI"
    );
    assert_eq!(
        entry.expect("system text is logged").message,
        "message: 18 chars, actionable pattern: hit your limit"
    );
}

#[test]
fn every_message_of_the_captures_is_a_valid_protocol_line() {
    let captures = [
        include_str!("../../tests/fixtures/full_turn.ndjson"),
        include_str!("../../tests/fixtures/control_request_turn.ndjson"),
        include_str!("../../tests/fixtures/slash_command_turn.ndjson"),
        SUBAGENT_CAPTURE,
        WORKFLOW_CAPTURE,
        SELF_STARTED_TURNS_CAPTURE,
    ];
    for capture in captures {
        let mut parser = StreamParser::new();
        for line in capture_lines(capture) {
            for message in parser.parse_line(&line).0 {
                let encoded = speedwave_harness_protocol::encode_adapter_line(&message);
                assert!(encoded.is_ok(), "{message:?}: {encoded:?}");
            }
        }
    }
}

#[test]
fn assistant_line_complete_input_of_an_unknown_tool_round_trips_unicode_and_nesting() {
    let mut parser = StreamParser::new();
    let input = serde_json::json!({
        "prompt": "zażółć gęślą jaźń ß \"quoted\"\n",
        "nested": {"list": [1, 2, {"k": null}]}
    });
    let line = assistant_tool_use_line(
        "null",
        &format!(r#"{{"type":"tool_use","id":"toolu_U","name":"Custom","input":{input}}}"#),
    );
    match parse_line_str(&mut parser, &line).expect("ToolInputComplete") {
        AdapterMessage::ToolInputComplete {
            input: NormalizedToolInput::Generic { raw_json },
            ..
        } => {
            let parsed: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
            assert_eq!(parsed, input);
        }
        other => panic!("expected a generic ToolInputComplete, got {other:?}"),
    }
}

#[test]
fn a_tool_that_is_not_ask_user_question_emits_nothing_at_block_stop() {
    let mut parser = StreamParser::new();
    let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_read1","name":"Read"}}}"#;
    parse_line_str(&mut parser, start);
    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/tmp/test.rs\"}"}}}"#;
    parse_line_str(&mut parser, delta);
    let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
    assert!(parse_line_str(&mut parser, stop).is_none());
}

#[test]
fn a_tool_start_carries_the_kind_of_its_tool_name() {
    let mut parser = StreamParser::new();
    let cases = [
        ("Bash", ToolKind::Bash),
        ("Task", ToolKind::Agent),
        ("Workflow", ToolKind::Workflow),
        ("mcp__hub__search", ToolKind::Generic),
    ];
    for (name, expected) in cases {
        let start = format!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_start","index":0,"content_block":{{"type":"tool_use","id":"toolu_k","name":"{name}"}}}}}}"#
        );
        match parse_line_str(&mut parser, &start) {
            Some(AdapterMessage::ToolStart { kind, .. }) => assert_eq!(kind, expected, "{name}"),
            other => panic!("expected ToolStart for {name}, got {other:?}"),
        }
    }
}
