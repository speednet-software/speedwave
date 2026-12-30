#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use speedwave_harness_protocol::{NormalizedToolInput, ToolKind};

fn parse_jsonl_message(line: &str) -> Option<HistoryMessage> {
    parse_jsonl_entry(&parse_jsonl_line(line)?)
}

fn setup_sessions_dir(config_dir: &Path) -> PathBuf {
    let dir = config_dir.join("projects").join("-workspace");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_session(dir: &Path, session_id: &str, lines: &[&str]) {
    let path = dir.join(format!("{session_id}.jsonl"));
    fs::write(&path, lines.join("\n")).unwrap();
}

fn user_msg(uuid: &str, content: &str) -> HistoryMessage {
    HistoryMessage {
        role: HistoryRole::User,
        content: content.to_string(),
        blocks: Some(vec![HistoryBlock::Text {
            content: content.to_string(),
        }]),
        timestamp: None,
        uuid: Some(uuid.to_string()),
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn assistant_msg(model: Option<&str>, content: &str) -> HistoryMessage {
    HistoryMessage {
        role: HistoryRole::Assistant,
        content: content.to_string(),
        blocks: Some(vec![HistoryBlock::Text {
            content: content.to_string(),
        }]),
        timestamp: None,
        uuid: None,
        model: model.map(str::to_string),
        usage: None,
        response_ids: None,
    }
}

fn tool_uses(transcript: &[HistoryMessage]) -> Vec<(String, Option<String>, bool)> {
    transcript
        .iter()
        .flat_map(|m| m.blocks.iter().flatten())
        .filter_map(|b| match b {
            HistoryBlock::ToolUse {
                tool_id,
                result,
                is_error,
                ..
            } => Some((tool_id.clone(), result.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

const TURN_OF_THREE_RESPONSES: [&str; 9] = [
    r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"},"timestamp":"2026-11-19T10:00:00Z"}"#,
    r#"{"type":"assistant","uuid":"l1","message":{"id":"msg_1","role":"assistant","model":"claude-a","content":[{"type":"thinking","thinking":"plan"}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}},"timestamp":"2026-11-19T10:00:01Z"}"#,
    r#"{"type":"assistant","uuid":"l2","message":{"id":"msg_1","role":"assistant","model":"claude-a","content":[{"type":"tool_use","id":"toolu_a","name":"Bash","input":{"command":"echo ok"}}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}},"timestamp":"2026-11-19T10:00:02Z"}"#,
    r#"{"type":"user","uuid":"l3","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_a","content":"ok"}]},"timestamp":"2026-11-19T10:00:03Z"}"#,
    r#"{"type":"assistant","uuid":"l4","message":{"id":"msg_2","role":"assistant","model":"claude-b","content":[{"type":"tool_use","id":"toolu_b","name":"Read","input":{"file_path":"/a"}}],"usage":{"input_tokens":12,"output_tokens":6,"cache_read_input_tokens":110,"cache_creation_input_tokens":0}},"timestamp":"2026-11-19T10:00:04Z"}"#,
    r#"{"type":"user","uuid":"l5","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_b","content":"body","is_error":true}]},"timestamp":"2026-11-19T10:00:05Z"}"#,
    r#"{"type":"assistant","uuid":"l6","message":{"id":"msg_3","role":"assistant","model":"claude-c","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":15,"output_tokens":7,"cache_read_input_tokens":120,"cache_creation_input_tokens":0}},"timestamp":"2026-11-19T10:00:06Z"}"#,
    r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"next"},"timestamp":"2026-11-19T10:01:00Z"}"#,
    r#"{"type":"assistant","uuid":"l7","message":{"id":"msg_4","role":"assistant","model":"claude-c","content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"timestamp":"2026-11-19T10:01:01Z"}"#,
];

fn block_kinds(msg: &HistoryMessage) -> Vec<&'static str> {
    msg.blocks
        .iter()
        .flatten()
        .map(|b| match b {
            HistoryBlock::Text { .. } => "text",
            HistoryBlock::Thinking { .. } => "thinking",
            HistoryBlock::ToolUse { .. } => "tool_use",
            HistoryBlock::Error { .. } => "error",
            HistoryBlock::ControlChip { .. } => "control_chip",
            HistoryBlock::TurnOrigin { .. } => "turn_origin",
        })
        .collect()
}

const MAIN_TRANSCRIPT: [&str; 4] = [
    r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"delegate"}}"#,
    r#"{"type":"assistant","uuid":"a1","message":{"id":"msg_1","role":"assistant","content":[{"type":"tool_use","id":"toolu_agent","name":"Agent","input":{"description":"d"}}]}}"#,
    r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_agent","content":"done"}]}}"#,
    r#"{"type":"assistant","uuid":"a2","message":{"id":"msg_2","role":"assistant","content":[{"type":"text","text":"all done"}]}}"#,
];

const SUBAGENT_FILE: [&str; 5] = [
    r#"{"type":"user","isSidechain":true,"agentId":"a1","message":{"role":"user","content":"the subagent prompt"}}"#,
    r#"{"type":"attachment","isSidechain":true,"agentId":"a1"}"#,
    r#"{"type":"assistant","isSidechain":true,"agentId":"a1","message":{"id":"msg_s1","role":"assistant","content":[{"type":"text","text":"subagent text"},{"type":"tool_use","id":"toolu_sub","name":"Bash","input":{"command":"ls"}}]}}"#,
    r#"{"type":"user","isSidechain":true,"agentId":"a1","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_sub","content":"out"}]}}"#,
    r#"{"type":"assistant","isSidechain":true,"agentId":"a1","message":{"id":"msg_s2","role":"assistant","content":[{"type":"text","text":"sub done"}]}}"#,
];

fn write_subagent(dir: &Path, session_id: &str, agent: &str, meta: &str, lines: &[&str]) {
    let subagents = dir.join(session_id).join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    fs::write(subagents.join(format!("agent-{agent}.meta.json")), meta).unwrap();
    fs::write(
        subagents.join(format!("agent-{agent}.jsonl")),
        lines.join("\n"),
    )
    .unwrap();
}

const SUBAGENT_META: &str = r#"{"agentType":"general-purpose","description":"d","toolUseId":"toolu_agent","spawnDepth":1,"requestShape":"foreground"}"#;

fn agent_activities(transcript: &[HistoryMessage]) -> Vec<SubagentCall> {
    transcript
        .iter()
        .flat_map(|m| m.blocks.iter().flatten())
        .find_map(|b| match b {
            HistoryBlock::ToolUse {
                tool_name,
                activities,
                ..
            } if tool_name == "Agent" => Some(activities.clone()),
            _ => None,
        })
        .unwrap()
}

const SCHEDULED_TURN_LINE: &str = r#"{"type":"user","isMeta":true,"promptSource":"system","turnOrigin":"scheduled","uuid":"u-cron","message":{"role":"user","content":"reply with the word CRONFIRED only."},"timestamp":"2026-11-06T17:28:00Z"}"#;

const TASK_NOTIFICATION_TURN_LINE: &str = r#"{"type":"user","promptSource":"system","turnOrigin":"task_notification","origin":{"kind":"task-notification"},"uuid":"u-task","message":{"role":"user","content":"<task-notification>\n<task-id>b2s3bnh3p</task-id>\n<status>completed</status>\n</task-notification>"},"timestamp":"2026-11-06T17:25:57Z"}"#;

fn turn_origin_of(msg: &HistoryMessage) -> Option<TurnOrigin> {
    match msg.blocks.as_deref() {
        Some([HistoryBlock::TurnOrigin { origin }]) => Some(*origin),
        _ => None,
    }
}

const SKILL_COMMAND_LINE: &str = r#"{"type":"user","uuid":"u-skill","message":{"role":"user","content":"<command-name>/review</command-name>\n<command-message>review</command-message>\n<command-args>the branch</command-args>"},"timestamp":"2026-11-06T17:20:00Z"}"#;

#[test]
fn fold_history_control_chips_converts_matching_user_text() {
    let mut messages = vec![user_msg("u1", "/model claude-sonnet-5")];
    fold_history_control_chips(&mut messages);
    match &messages[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::ControlChip { command, argument } => {
            assert_eq!(command, "model");
            assert_eq!(argument, "claude-sonnet-5");
        }
        other => panic!("expected ControlChip, got {other:?}"),
    }
}

#[test]
fn fold_history_control_chips_removes_paired_synthetic_reply() {
    let mut messages = vec![
        user_msg("u1", "/model claude-sonnet-5"),
        assistant_msg(Some(SYNTHETIC_MODEL), "Set model to claude-sonnet-5"),
        assistant_msg(Some("claude-sonnet-5"), "Hello!"),
    ];
    fold_history_control_chips(&mut messages);
    assert_eq!(
        messages.len(),
        2,
        "the synthetic confirmation must be folded away"
    );
    assert!(matches!(
        messages[0].blocks.as_ref().unwrap()[0],
        HistoryBlock::ControlChip { .. }
    ));
    assert_eq!(messages[1].content, "Hello!");
}

#[test]
fn fold_history_control_chips_only_folds_synthetic_directly_after_a_chip() {
    let mut messages = vec![
        user_msg("u1", "hello"),
        assistant_msg(Some(SYNTHETIC_MODEL), "unrelated synthetic reply"),
    ];
    fold_history_control_chips(&mut messages);
    assert_eq!(
        messages.len(),
        2,
        "synthetic-fold only applies right after a chip"
    );
    match &messages[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::Text { content } => assert_eq!(content, "hello"),
        other => panic!("expected Text, got {other:?}"),
    }
}

#[test]
fn fold_history_control_chips_leaves_help_command_unchipped() {
    let mut messages = vec![user_msg("u1", "/help")];
    fold_history_control_chips(&mut messages);
    match &messages[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::Text { content } => assert_eq!(content, "/help"),
        other => panic!("expected Text, got {other:?}"),
    }
}

#[test]
fn fold_history_control_chips_preserves_retry_anchor_uuid() {
    let mut messages = vec![user_msg("u1", "/effort high")];
    fold_history_control_chips(&mut messages);
    assert_eq!(messages[0].uuid.as_deref(), Some("u1"));
}

#[test]
fn fold_history_control_chips_ignores_multi_block_user_messages() {
    let mut messages = vec![HistoryMessage {
        role: HistoryRole::User,
        content: "/model claude-sonnet-5".to_string(),
        blocks: Some(vec![
            HistoryBlock::Text {
                content: "/model claude-sonnet-5".to_string(),
            },
            HistoryBlock::Text {
                content: "extra".to_string(),
            },
        ]),
        timestamp: None,
        uuid: Some("u1".to_string()),
        model: None,
        usage: None,
        response_ids: None,
    }];
    fold_history_control_chips(&mut messages);
    assert!(matches!(
        messages[0].blocks.as_ref().unwrap()[0],
        HistoryBlock::Text { .. }
    ));
}

#[test]
fn fold_history_control_chips_classification_matches_parse_control_command_directly() {
    let source = [
        ("user", None, "/model claude-sonnet-5"),
        (
            "assistant",
            Some(SYNTHETIC_MODEL),
            "Set model to claude-sonnet-5",
        ),
        ("user", None, "what is 2+2?"),
        ("assistant", Some("claude-sonnet-5"), "4"),
    ];

    let mut history_side: Vec<HistoryMessage> = source
        .iter()
        .map(|(role, model, text)| {
            if *role == "user" {
                user_msg("uuid", text)
            } else {
                assistant_msg(*model, text)
            }
        })
        .collect();
    fold_history_control_chips(&mut history_side);

    assert_eq!(
        history_side.len(),
        3,
        "the paired synthetic confirmation must be folded away"
    );

    for (idx, (_role, _model, text)) in source
        .iter()
        .enumerate()
        .filter(|(_, (role, _, _))| *role == "user")
    {
        let live_path_is_chip = parse_control_command(text).is_some();
        let history_side_msg = history_side
            .iter()
            .find(|m| m.role == HistoryRole::User && m.content == *text);
        let history_is_chip = history_side_msg.is_some_and(|m| {
            matches!(
                m.blocks.as_deref(),
                Some([HistoryBlock::ControlChip { .. }])
            )
        });
        assert_eq!(
            live_path_is_chip, history_is_chip,
            "entry {idx} ('{text}'): live-path and history classification must agree"
        );
    }
}

#[test]
fn validate_session_id_accepts_valid_uuid() {
    assert!(validate_session_id("550e8400-e29b-41d4-a716-446655440000").is_ok());
}

#[test]
fn validate_session_id_accepts_all_hex_digits() {
    assert!(validate_session_id("abcdef01-2345-6789-abcd-ef0123456789").is_ok());
}

#[test]
fn validate_session_id_rejects_uppercase() {
    assert!(validate_session_id("550E8400-E29B-41D4-A716-446655440000").is_err());
}

#[test]
fn validate_session_id_rejects_path_traversal() {
    assert!(validate_session_id("../../../etc/passwd").is_err());
}

#[test]
fn validate_session_id_rejects_empty() {
    assert!(validate_session_id("").is_err());
}

#[test]
fn validate_session_id_rejects_short_segment() {
    assert!(validate_session_id("550e8400-e29b-41d4-a716-44665544000").is_err());
}

#[test]
fn validate_session_id_rejects_non_hex() {
    assert!(validate_session_id("550e8400-e29b-41d4-a716-44665544000g").is_err());
}

#[test]
fn resolve_workspace_dir_prefers_dash_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    fs::create_dir_all(projects.join("-workspace")).unwrap();
    fs::create_dir_all(projects.join("-other")).unwrap();

    let result = resolve_workspace_dir(&projects);
    assert_eq!(result, projects.join("-workspace"));
}

#[test]
fn resolve_workspace_dir_finds_single_subdir() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    fs::create_dir_all(projects.join("-custom-workspace")).unwrap();

    let result = resolve_workspace_dir(&projects);
    assert_eq!(result, projects.join("-custom-workspace"));
}

#[test]
fn resolve_workspace_dir_picks_deterministic_when_multiple() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    fs::create_dir_all(projects.join("-alpha")).unwrap();
    fs::create_dir_all(projects.join("-beta")).unwrap();

    let result1 = resolve_workspace_dir(&projects);
    let result2 = resolve_workspace_dir(&projects);
    assert_eq!(result1, result2);
}

#[test]
fn resolve_workspace_dir_returns_default_when_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    fs::create_dir_all(&projects).unwrap();

    let result = resolve_workspace_dir(&projects);
    assert_eq!(result, projects.join("-workspace"));
}

#[test]
fn resolve_workspace_dir_returns_default_when_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("nonexistent");

    let result = resolve_workspace_dir(&projects);
    assert_eq!(result, projects.join("-workspace"));
}

#[test]
fn resolve_workspace_dir_skips_broken_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    fs::create_dir_all(&projects).unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/nonexistent/target", projects.join("-broken")).unwrap();
        fs::create_dir_all(projects.join("-valid")).unwrap();

        let result = resolve_workspace_dir(&projects);
        assert_eq!(result, projects.join("-valid"));
    }
}

#[cfg(unix)]
#[test]
fn resolve_workspace_dir_returns_default_on_read_dir_error() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    fs::create_dir_all(&projects).unwrap();

    fs::set_permissions(&projects, fs::Permissions::from_mode(0o000)).unwrap();

    let result = resolve_workspace_dir(&projects);
    assert_eq!(result, projects.join("-workspace"));

    fs::set_permissions(&projects, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn parse_user_message_with_string_content() {
    let line = r#"{"type":"user","message":{"role":"user","content":"hello world"},"timestamp":"2025-01-01T00:00:00Z"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::User);
    assert_eq!(msg.content, "hello world");
    assert_eq!(msg.timestamp.as_deref(), Some("2025-01-01T00:00:00Z"));
}

#[test]
fn parse_user_message_with_array_content() {
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"array msg"}]},"timestamp":"2025-01-01T00:00:00Z"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::User);
    assert_eq!(msg.content, "array msg");
}

#[test]
fn parse_user_message_tool_result_only_is_skipped() {
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"abc","content":"result"}]}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_assistant_message_with_text_and_tool_use() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I will read the file"},{"type":"tool_use","name":"Read"}]},"timestamp":"2025-01-01T00:01:00Z"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::Assistant);
    assert_eq!(msg.content, "I will read the file\n[Tool: Read]");
}

#[test]
fn parse_assistant_message_text_only() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::Assistant);
    assert_eq!(msg.content, "done");
}

#[test]
fn parse_user_message_extracts_uuid_from_jsonl() {
    let line = r#"{"type":"user","uuid":"11111111-2222-3333-4444-555555555555","message":{"role":"user","content":"hi"}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(
        msg.uuid.as_deref(),
        Some("11111111-2222-3333-4444-555555555555")
    );
}

#[test]
fn parse_user_message_uuid_is_none_when_absent() {
    let line = r#"{"type":"user","message":{"role":"user","content":"hi"}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.uuid.is_none());
}

#[test]
fn parse_assistant_message_extracts_uuid_from_jsonl() {
    let line = r#"{"type":"assistant","uuid":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(
        msg.uuid.as_deref(),
        Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
    );
}

#[test]
fn parse_user_message_array_content_propagates_uuid() {
    let line = r#"{"type":"user","uuid":"deadbeef-1111-2222-3333-444444444444","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(
        msg.uuid.as_deref(),
        Some("deadbeef-1111-2222-3333-444444444444")
    );
}

#[test]
fn parse_result_message_uuid_is_always_none() {
    let line = r#"{"type":"result","is_error":false,"result":"summary"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.uuid.is_none());
}

#[test]
fn parse_assistant_message_extracts_model_and_usage() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-8","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":12,"output_tokens":34,"cache_read_input_tokens":56,"cache_creation_input_tokens":78}}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.model.as_deref(), Some("claude-opus-4-8"));
    let usage = msg.usage.unwrap();
    assert_eq!(usage.input_tokens, 12);
    assert_eq!(usage.output_tokens, 34);
    assert_eq!(usage.cache_read_tokens, 56);
    assert_eq!(usage.cache_write_tokens, 78);
}

#[test]
fn parse_assistant_message_sidechain_line_drops_usage() {
    let line = r#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","model":"claude-haiku-4-5-20251001","content":[{"type":"text","text":"subagent"}],"usage":{"input_tokens":9,"output_tokens":9,"cache_read_input_tokens":180000,"cache_creation_input_tokens":9}}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.usage.is_none());
    assert_eq!(msg.model.as_deref(), Some("claude-haiku-4-5-20251001"));
}

#[test]
fn parse_assistant_message_parent_tool_use_id_line_also_drops_usage() {
    let line = r#"{"type":"assistant","parent_tool_use_id":"toolu_task_1","message":{"role":"assistant","model":"claude-haiku-4-5-20251001","content":[{"type":"text","text":"subagent"}],"usage":{"input_tokens":9,"output_tokens":9,"cache_read_input_tokens":180000,"cache_creation_input_tokens":9}}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.usage.is_none());
}

#[test]
fn parse_assistant_message_usage_missing_fields_default_zero() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","model":"haiku-4.5","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":5}}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    let usage = msg.usage.unwrap();
    assert_eq!(usage.input_tokens, 5);
    assert_eq!(usage.output_tokens, 0);
    assert_eq!(usage.cache_read_tokens, 0);
    assert_eq!(usage.cache_write_tokens, 0);
}

#[test]
fn parse_assistant_message_without_usage_leaves_none() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-8","content":[{"type":"text","text":"hi"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.model.as_deref(), Some("claude-opus-4-8"));
    assert!(msg.usage.is_none());
}

#[test]
fn parse_assistant_message_null_usage_is_none() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"hi"}],"usage":null}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.usage.is_none());
}

#[test]
fn parse_user_message_has_no_model_or_usage() {
    let line = r#"{"type":"user","message":{"role":"user","content":"hello"}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.model.is_none());
    assert!(msg.usage.is_none());
}

#[test]
fn parse_result_message_has_no_model_or_usage() {
    let line = r#"{"type":"result","is_error":false,"result":"summary"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert!(msg.model.is_none());
    assert!(msg.usage.is_none());
}

#[test]
fn parse_system_type_is_skipped() {
    let line = r#"{"type":"system","message":"init"}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_file_history_snapshot_is_skipped() {
    let line = r#"{"type":"file-history-snapshot","files":{}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_progress_type_is_skipped() {
    let line = r#"{"type":"progress","percent":50}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_malformed_json_is_skipped() {
    assert!(parse_jsonl_message("not json {").is_none());
}

#[test]
fn parse_empty_user_content_is_skipped() {
    let line = r#"{"type":"user","message":{"role":"user","content":""}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_jsonl_message_respects_nested_is_meta_under_message() {
    let line = r#"{"type":"user","message":{"role":"user","isMeta":true,"content":"<local-command-caveat>x</local-command-caveat>"}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_jsonl_message_does_not_drop_is_meta_on_non_user_types() {
    let line = r#"{"type":"assistant","isMeta":true,"message":{"role":"assistant","content":[{"type":"text","text":"hi"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::Assistant);
    assert_eq!(msg.content, "hi");
}

#[test]
fn get_conversation_omits_is_meta_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: …</local-command-caveat>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(transcript.len(), 2);
    assert_eq!(transcript[0].role, HistoryRole::User);
    assert_eq!(transcript[0].content, "real question");
    assert_eq!(transcript[1].role, HistoryRole::Assistant);
}

#[test]
fn get_conversation_renders_control_chip_and_folds_synthetic_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/model claude-sonnet-5"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-sonnet-5"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"what is 2+2?"},"timestamp":"2025-01-01T00:00:02Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"4"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(
        transcript.len(),
        3,
        "the synthetic reply must be folded away"
    );
    match &transcript[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::ControlChip { command, argument } => {
            assert_eq!(command, "model");
            assert_eq!(argument, "claude-sonnet-5");
        }
        other => panic!(
            "expected ControlChip, got {:?}",
            std::mem::discriminant(other)
        ),
    }
    assert_eq!(transcript[0].uuid.as_deref(), Some("u1"));
    assert_eq!(transcript[1].content, "what is 2+2?");
    assert_eq!(transcript[2].content, "4");
}

#[test]
fn get_conversation_hand_typed_chip_gets_the_same_treatment() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/effort high"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(transcript.len(), 1);
    match &transcript[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::ControlChip { command, argument } => {
            assert_eq!(command, "effort");
            assert_eq!(argument, "high");
        }
        other => panic!(
            "expected ControlChip, got {:?}",
            std::mem::discriminant(other)
        ),
    }
}

#[test]
fn get_conversation_rebuilds_the_chip_from_claude_codes_synthetic_command_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"<command-name>/model</command-name>\n            <command-message>model</command-message>\n            <command-args>openai/gpt-4o-mini</command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"system","uuid":"s1","subtype":"local_command","content":"Set model to openai/gpt-4o-mini","timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"what is 2+2?"},"timestamp":"2025-01-01T00:00:02Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"4"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(transcript.len(), 3);
    match &transcript[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::ControlChip { command, argument } => {
            assert_eq!(command, "model");
            assert_eq!(argument, "openai/gpt-4o-mini");
        }
        other => panic!(
            "expected ControlChip, got {:?}",
            std::mem::discriminant(other)
        ),
    }
    assert_eq!(transcript[0].uuid.as_deref(), Some("u1"));
    assert_eq!(transcript[1].content, "what is 2+2?");
    assert_eq!(transcript[2].content, "4");
}

#[test]
fn a_set_model_switch_is_rebuilt_as_a_model_chip_between_the_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"17332c55-943a-4a57-8f86-a0e9685d6a11","message":{"role":"user","content":[{"type":"text","text":"Say hello in one word."}]},"timestamp":"2026-09-24T04:54:21.215Z","isSidechain":false,"parentUuid":null}"#,
            r#"{"type":"assistant","uuid":"47762bfa-223f-4551-bb63-df30c0a476e1","message":{"role":"assistant","model":"openrouter/anthropic/claude-sonnet-5","content":[{"type":"tool_use","id":"toolu_stub_1","name":"Read","input":{"file_path":"/workspace/notes.txt"}}]},"timestamp":"2026-09-24T04:54:21.547Z","isSidechain":false,"parentUuid":"8eb92599-6243-4dc8-a32e-ecf85e523aab"}"#,
            r#"{"type":"user","uuid":"3082c0a0-0fea-4c5f-bcce-01edeb236f02","message":{"role":"user","content":[{"tool_use_id":"toolu_stub_1","type":"tool_result","content":"1\tfile body for the Read tool\n2\t"}]},"timestamp":"2026-09-24T04:54:21.571Z","isSidechain":false,"parentUuid":"47762bfa-223f-4551-bb63-df30c0a476e1"}"#,
            r#"{"type":"assistant","uuid":"e13b637d-1738-444c-8a6e-d94c4ed11aa2","message":{"role":"assistant","model":"openrouter/openai/gpt-4o-mini","content":[{"type":"text","text":"stub reply"}]},"timestamp":"2026-09-24T04:54:21.890Z","isSidechain":false,"parentUuid":"222c3a61-ca7f-4c65-9843-fcfcec7c00d5"}"#,
            r#"{"type":"user","uuid":"eeb8bcc4-1f16-4070-86ae-24ac529e41de","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: The messages below were generated by the user while running local commands. DO NOT respond to these messages or otherwise consider them in your response unless the user explicitly asks you to.</local-command-caveat>"},"timestamp":"2026-09-24T04:54:21.231Z","isSidechain":false,"parentUuid":"e13b637d-1738-444c-8a6e-d94c4ed11aa2"}"#,
            r#"{"type":"user","uuid":"602c6477-f20b-4ec9-bc4a-b5a70823fba8","message":{"role":"user","content":"<command-name>/model</command-name>\n            <command-message>model</command-message>\n            <command-args>openrouter/openai/gpt-4o-mini</command-args>"},"timestamp":"2026-09-24T04:54:21.231Z","isSidechain":false,"parentUuid":"eeb8bcc4-1f16-4070-86ae-24ac529e41de"}"#,
            r#"{"type":"user","uuid":"4aad17e6-e632-4c4a-932e-f2dcd5761680","message":{"role":"user","content":"<local-command-stdout>Set model to `openrouter/openai/gpt-4o-mini`</local-command-stdout>"},"timestamp":"2026-09-24T04:54:21.231Z","isSidechain":false,"parentUuid":"602c6477-f20b-4ec9-bc4a-b5a70823fba8"}"#,
            r#"{"type":"user","uuid":"ca30f52b-236f-4eff-8614-438d4ebb6931","message":{"role":"user","content":[{"type":"text","text":"Second message."}]},"timestamp":"2026-09-24T04:54:21.913Z","isSidechain":false,"parentUuid":"4aad17e6-e632-4c4a-932e-f2dcd5761680"}"#,
            r#"{"type":"assistant","uuid":"61e55f15-5b60-44dc-820c-c969e574eb47","message":{"role":"assistant","model":"openrouter/openai/gpt-4o-mini","content":[{"type":"text","text":"stub reply"}]},"timestamp":"2026-09-24T04:54:22.223Z","isSidechain":false,"parentUuid":"c6c5a443-5b77-46bc-8f75-051fd7a1836c"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    let shapes: Vec<String> = transcript
        .iter()
        .map(|m| match m.blocks.as_ref().and_then(|b| b.first()) {
            Some(HistoryBlock::ControlChip { command, argument }) => {
                format!("/{command} {argument}")
            }
            _ => m.content.clone(),
        })
        .collect();
    let chip = shapes
        .iter()
        .position(|s| s == "/model openrouter/openai/gpt-4o-mini")
        .unwrap();
    assert_eq!(shapes.iter().filter(|s| s.starts_with("/model")).count(), 1);
    assert_eq!(shapes[chip - 1], "[Tool: Read]\nstub reply", "{shapes:?}");
    assert_eq!(shapes[chip + 1], "Second message.", "{shapes:?}");
    assert_eq!(
        shapes.first().map(String::as_str),
        Some("Say hello in one word.")
    );
}

#[test]
fn get_conversation_rebuilds_an_effort_chip_from_a_text_block_array_entry_marked_meta() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"<command-name>/effort</command-name>\n<command-message>effort</command-message>\n<command-args>high</command-args>"}]},"timestamp":"2025-01-01T00:00:00Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(transcript.len(), 1);
    match &transcript[0].blocks.as_ref().unwrap()[0] {
        HistoryBlock::ControlChip { command, argument } => {
            assert_eq!(command, "effort");
            assert_eq!(argument, "high");
        }
        other => panic!(
            "expected ControlChip, got {:?}",
            std::mem::discriminant(other)
        ),
    }
    assert_eq!(transcript[0].uuid.as_deref(), Some("u1"));
}

#[test]
fn get_conversation_restores_non_control_command_entries_as_typed_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>"},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>claude-sonnet-5 extra</command-args>"},"timestamp":"2025-01-01T00:00:02Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args>   </command-args>"},"timestamp":"2025-01-01T00:00:03Z"}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:04Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    let contents: Vec<&str> = transcript.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        [
            "/clear",
            "/model",
            "/model claude-sonnet-5 extra",
            "/compact",
            "real question"
        ]
    );
    assert!(
        transcript.iter().all(|m| m.role == HistoryRole::User
            && !m
                .blocks
                .iter()
                .flatten()
                .any(|b| matches!(b, HistoryBlock::ControlChip { .. }))),
        "a command line that is not a control command must stay a plain user message"
    );
}

#[test]
fn get_conversation_restores_a_skill_command_with_its_arguments_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"first question"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"first answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"<command-message>yt-subs</command-message>\n<command-name>/yt-subs</command-name>\n<command-args>https://www.youtube.com/watch?v=kspZP5BgkEU o czym to jest? zażółć</command-args>"},"timestamp":"2025-01-01T00:00:02Z"}"#,
            r#"{"type":"user","uuid":"u3","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"Base directory for this skill: /home/speedwave/.claude/skills/yt-subs\n\nFetch the subtitles."}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"the video is about X"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    let contents: Vec<&str> = transcript.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        [
            "first question",
            "first answer",
            "/yt-subs https://www.youtube.com/watch?v=kspZP5BgkEU o czym to jest? zażółć",
            "the video is about X"
        ]
    );
    let restored = &transcript[2];
    assert_eq!(restored.role, HistoryRole::User);
    assert_eq!(restored.uuid.as_deref(), Some("u2"));
    assert_eq!(restored.timestamp.as_deref(), Some("2025-01-01T00:00:02Z"));
    match restored.blocks.as_deref() {
        Some([HistoryBlock::Text { content }]) => assert_eq!(content, &restored.content),
        _ => panic!("expected a single text block"),
    }
}

#[test]
fn parse_jsonl_message_drops_a_non_control_command_entry_marked_meta() {
    for line in [
        r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-args></command-args>"}}"#,
        r#"{"type":"user","message":{"role":"user","isMeta":true,"content":"<command-name>/yt-subs</command-name>\n<command-args>question</command-args>"}}"#,
    ] {
        assert!(parse_jsonl_message(line).is_none(), "{line}");
    }
}

#[test]
fn parse_jsonl_message_drops_a_command_entry_with_an_empty_name() {
    let line = r#"{"type":"user","message":{"role":"user","content":"<command-name> </command-name>\n<command-args>question</command-args>"}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_jsonl_message_still_drops_local_command_output() {
    for tag in [
        "local-command-stdout",
        "local-command-stderr",
        "command-result",
    ] {
        let line = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"<{tag}>output</{tag}>"}}}}"#
        );
        assert!(parse_jsonl_message(&line).is_none(), "{tag}");
    }
}

#[test]
fn get_conversation_keeps_a_typed_message_that_merely_mentions_command_tags() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"Can you explain what <command-name>/model</command-name> and <command-args>sonnet</command-args> mean?"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(transcript.len(), 1);
    assert_eq!(
        transcript[0].content,
        "Can you explain what <command-name>/model</command-name> and <command-args>sonnet</command-args> mean?"
    );
    assert!(
        !transcript[0]
            .blocks
            .iter()
            .flatten()
            .any(|b| matches!(b, HistoryBlock::ControlChip { .. })),
        "a typed question must never be rebuilt into a control chip"
    );
}

#[test]
fn tag_body_requires_both_tags() {
    assert_eq!(tag_body("<a>x</a>", "a"), Some("x"));
    assert_eq!(tag_body("<a>x", "a"), None);
    assert_eq!(tag_body("x</a>", "a"), None);
    assert_eq!(
        tag_body("<command-args></command-args>", "command-args"),
        Some("")
    );
}

#[test]
fn parse_jsonl_message_drops_command_args_and_command_result_prefixes() {
    for tag in ["<command-args>", "<command-result>"] {
        let line =
            format!(r#"{{"type":"user","message":{{"role":"user","content":"{tag}foo</X>"}}}}"#);
        assert!(
            parse_jsonl_message(&line).is_none(),
            "expected {tag} to be filtered"
        );
    }
}

#[test]
fn parse_jsonl_message_drops_boilerplate_with_trailing_punctuation() {
    let line = r#"{"type":"user","message":{"role":"user","content":"Commands are in the form `/command [args]`\n\nMore context."}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_jsonl_message_drops_synthetic_tag_in_non_first_text_block() {
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"preamble"},{"type":"text","text":"<command-name>/clear</command-name>"}]}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn get_conversation_returns_full_transcript() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","message":{"role":"user","content":"question"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
        ],
    );

    let result = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].role, HistoryRole::User);
    assert_eq!(result[0].content, "question");
    assert_eq!(result[1].role, HistoryRole::Assistant);
    assert_eq!(result[1].content, "answer");
}

#[test]
fn get_conversation_rejects_invalid_session_id() {
    let tmp = tempfile::tempdir().unwrap();
    setup_sessions_dir(tmp.path());

    let error = read_conversation(tmp.path(), "../escape").unwrap_err();
    assert_eq!(error.failure().code, OperationErrorCode::InvalidRequest);
}

#[test]
fn get_conversation_returns_error_for_missing_file() {
    let tmp = tempfile::tempdir().unwrap();
    setup_sessions_dir(tmp.path());

    let error = read_conversation(tmp.path(), "abcdef01-2345-6789-abcd-ef0123456789").unwrap_err();
    assert_eq!(error.failure().code, OperationErrorCode::NotFound);
}

#[test]
fn get_conversation_skips_system_and_progress_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"system","message":"init"}"#,
            r#"{"type":"progress","percent":50}"#,
            r#"{"type":"user","message":{"role":"user","content":"real msg"}}"#,
        ],
    );

    let result = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].content, "real msg");
}

#[test]
fn parse_user_message_with_mixed_text_and_tool_result() {
    let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"here is my input"},{"type":"tool_result","tool_use_id":"abc","content":"ok"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::User);
    assert_eq!(msg.content, "here is my input");
}

#[test]
fn parse_assistant_empty_content_array_is_skipped() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","content":[]}}"#;
    assert!(parse_jsonl_message(line).is_none());
}

#[test]
fn parse_result_message_extracts_slash_command_output() {
    let line = r#"{"type":"result","is_error":false,"result":"Session cost: $0.003","timestamp":"2025-06-01T00:00:00Z"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::Assistant);
    assert_eq!(msg.content, "Session cost: $0.003");
    let blocks = msg.blocks.unwrap();
    assert_eq!(blocks.len(), 1);
    match &blocks[0] {
        HistoryBlock::Text { content } => assert_eq!(content, "Session cost: $0.003"),
        other => panic!("expected Text block, got {other:?}"),
    }
}

#[test]
fn parse_result_message_renders_error_as_error_block() {
    let line = r#"{"type":"result","is_error":true,"result":"Command not found","timestamp":"2025-06-01T00:00:00Z"}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.role, HistoryRole::Assistant);
    let blocks = msg.blocks.unwrap();
    assert_eq!(blocks.len(), 1);
    match &blocks[0] {
        HistoryBlock::Error { content } => assert_eq!(content, "Command not found"),
        other => panic!("expected Error block, got {other:?}"),
    }
}

#[test]
fn parse_result_message_skips_empty() {
    let line = r#"{"type":"result","is_error":false,"result":""}"#;
    assert!(parse_jsonl_message(line).is_none());

    let line_ws = r#"{"type":"result","is_error":false,"result":"   "}"#;
    assert!(parse_jsonl_message(line_ws).is_none());
}

#[test]
fn get_conversation_deduplicates_assistant_and_result() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","message":{"role":"user","content":"hello"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"result","is_error":false,"result":"answer","timestamp":"2025-01-01T00:00:02Z"}"#,
        ],
    );

    let result = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].role, HistoryRole::User);
    assert_eq!(result[1].role, HistoryRole::Assistant);
    assert_eq!(result[1].content, "answer");
}

#[test]
fn get_conversation_shows_result_when_no_assistant() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","message":{"role":"user","content":"/cost"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"result","is_error":false,"result":"Session cost: $0.003","timestamp":"2025-01-01T00:00:01Z"}"#,
        ],
    );

    let result = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].role, HistoryRole::User);
    assert_eq!(result[0].content, "/cost");
    assert_eq!(result[1].role, HistoryRole::Assistant);
    assert_eq!(result[1].content, "Session cost: $0.003");
}

#[test]
fn get_conversation_deduplicates_tool_use_turn_result() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","message":{"role":"user","content":"read it"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I will read"},{"type":"tool_use","name":"Read","input":{}}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"result","is_error":false,"result":"I will read","timestamp":"2025-01-01T00:00:02Z"}"#,
        ],
    );

    let result = read_conversation(tmp.path(), id).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].role, HistoryRole::User);
    assert_eq!(result[1].role, HistoryRole::Assistant);
    assert_eq!(result[1].content, "I will read\n[Tool: Read]");
}

#[test]
fn get_conversation_pairs_tool_results_by_id_across_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","message":{"role":"user","content":"go"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_ok","name":"Read","input":{"file_path":"/a"}}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_bad","name":"Bash","input":{"command":"boom"}}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_open","name":"Bash","input":{"command":"sleep"}}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_bad","content":"command not found","is_error":true},{"type":"tool_result","tool_use_id":"toolu_ok","content":[{"type":"text","text":"line 1"},{"type":"text","text":"line 2"}]}]},"timestamp":"2025-01-01T00:00:04Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_subagent","content":"from a subagent"}]},"timestamp":"2025-01-01T00:00:05Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]},"timestamp":"2025-01-01T00:00:06Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(
        tool_uses(&transcript),
        vec![
            (
                "toolu_ok".to_string(),
                Some("line 1\nline 2".to_string()),
                false
            ),
            (
                "toolu_bad".to_string(),
                Some("command not found".to_string()),
                true
            ),
            ("toolu_open".to_string(), None, false),
        ]
    );
    let roles: Vec<HistoryRole> = transcript.iter().map(|m| m.role).collect();
    assert_eq!(
        roles,
        [HistoryRole::User, HistoryRole::Assistant],
        "a user message holding only tool_result blocks adds no message, and the calls of one turn fold into one"
    );
}

#[test]
fn get_conversation_folds_the_responses_of_one_turn_into_one_assistant_message() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

    let transcript = read_conversation(tmp.path(), id).unwrap();

    let roles: Vec<HistoryRole> = transcript.iter().map(|m| m.role).collect();
    assert_eq!(
        roles,
        [
            HistoryRole::User,
            HistoryRole::Assistant,
            HistoryRole::User,
            HistoryRole::Assistant
        ]
    );
    let turn = &transcript[1];
    assert_eq!(
        block_kinds(turn),
        ["thinking", "tool_use", "tool_use", "text"]
    );
    assert_eq!(turn.content, "[Tool: Bash]\n[Tool: Read]\ndone");
    assert_eq!(
        tool_uses(&transcript),
        vec![
            ("toolu_a".to_string(), Some("ok".to_string()), false),
            ("toolu_b".to_string(), Some("body".to_string()), true),
        ]
    );
    assert_eq!(turn.timestamp.as_deref(), Some("2026-11-19T10:00:06Z"));
}

#[test]
fn a_folded_turn_counts_the_usage_of_each_response_once() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(
        transcript[1].usage,
        Some(TurnUsage {
            input_tokens: 37,
            output_tokens: 18,
            cache_read_tokens: 330,
            cache_write_tokens: 20,
        })
    );
    assert_eq!(transcript[1].model.as_deref(), Some("claude-c"));
}

#[test]
fn a_folded_turn_is_identified_by_its_last_response_and_lists_every_response() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

    let transcript = read_conversation(tmp.path(), id).unwrap();

    let turn = &transcript[1];
    assert_eq!(turn.uuid.as_deref(), Some("msg_3"));
    assert_eq!(
        turn.response_ids,
        Some(vec![
            "msg_1".to_string(),
            "msg_2".to_string(),
            "msg_3".to_string()
        ])
    );
    let next = &transcript[3];
    assert_eq!(next.uuid.as_deref(), Some("msg_4"));
    assert_eq!(next.response_ids, Some(vec!["msg_4".to_string()]));
    assert_eq!(transcript[0].uuid.as_deref(), Some("u1"));
    assert_eq!(transcript[0].response_ids, None);
    assert_eq!(transcript[2].uuid.as_deref(), Some("u2"));
}

#[test]
fn a_sidechain_line_between_two_responses_leaves_the_turn_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
            r#"{"type":"assistant","uuid":"l1","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"first"}]}}"#,
            r#"{"type":"assistant","uuid":"s1","isSidechain":true,"message":{"id":"msg_s","role":"assistant","content":[{"type":"text","text":"subagent"}]}}"#,
            r#"{"type":"assistant","uuid":"l2","message":{"id":"msg_2","role":"assistant","content":[{"type":"text","text":"second"}]}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    let rows: Vec<(&str, Option<&str>)> = transcript
        .iter()
        .map(|m| (m.content.as_str(), m.uuid.as_deref()))
        .collect();
    assert_eq!(rows, [("go", Some("u1")), ("first\nsecond", Some("msg_2"))]);
    assert_eq!(
        transcript[1].response_ids,
        Some(vec!["msg_1".to_string(), "msg_2".to_string()])
    );
}

#[test]
fn an_error_result_line_after_a_response_stays_a_message_of_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
            r#"{"type":"assistant","uuid":"l1","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"partial"}]}}"#,
            r#"{"type":"result","is_error":true,"result":"API error"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(transcript.len(), 3);
    assert_eq!(block_kinds(&transcript[2]), ["error"]);
}

#[test]
fn a_turn_of_lines_without_a_message_id_counts_usage_once() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
            r#"{"type":"assistant","uuid":"l1","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_a","name":"Bash","input":{}}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
            r#"{"type":"assistant","uuid":"l2","message":{"role":"assistant","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(transcript.len(), 2);
    let turn = &transcript[1];
    assert_eq!(
        turn.usage,
        Some(TurnUsage {
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
        })
    );
    assert_eq!(turn.uuid.as_deref(), Some("l2"));
    assert_eq!(turn.response_ids, Some(Vec::new()));
}

#[test]
fn parse_assistant_message_takes_the_message_id_as_its_uuid_and_response() {
    let line = r#"{"type":"assistant","uuid":"line-uuid","message":{"id":"msg_9","role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.uuid.as_deref(), Some("msg_9"));
    assert_eq!(msg.response_ids, Some(vec!["msg_9".to_string()]));
}

#[test]
fn parse_assistant_message_without_a_message_id_keeps_its_line_uuid() {
    let line = r#"{"type":"assistant","uuid":"line-uuid","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.uuid.as_deref(), Some("line-uuid"));
    assert_eq!(msg.response_ids, Some(Vec::new()));
}

#[test]
fn parse_assistant_message_on_a_sidechain_line_lists_no_response() {
    let line = r#"{"type":"assistant","uuid":"line-uuid","isSidechain":true,"message":{"id":"msg_9","role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
    let msg = parse_jsonl_message(line).unwrap();
    assert_eq!(msg.uuid.as_deref(), Some("line-uuid"));
    assert_eq!(msg.response_ids, None);
}

#[test]
fn get_conversation_keeps_a_repeated_tool_call_after_its_result() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_2","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_2","content":"second"}]}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(
        tool_uses(&transcript),
        vec![
            ("toolu_1".to_string(), Some("first".to_string()), false),
            ("toolu_2".to_string(), Some("second".to_string()), false),
        ]
    );
}

#[test]
fn get_conversation_dedups_an_assistant_entry_written_twice_with_the_same_tool_id() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    let call = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#;

    write_session(
        &dir,
        id,
        &[
            call,
            call,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(transcript.len(), 1);
    assert_eq!(
        tool_uses(&transcript),
        vec![("toolu_1".to_string(), Some("first".to_string()), false)]
    );
}

#[test]
fn get_conversation_pairs_a_result_with_the_first_block_of_a_repeated_tool_id() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"again"},{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(
        tool_uses(&transcript),
        vec![
            ("toolu_1".to_string(), Some("first".to_string()), false),
            ("toolu_1".to_string(), None, false),
        ]
    );
}

#[test]
fn get_conversation_ignores_sidechain_tool_results() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_main","name":"Agent","input":{}}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_main","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_side","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_side","content":"from a subagent"}]}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_main","content":"forged by a subagent"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_main","content":"main result"}]}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(
        tool_uses(&transcript),
        vec![(
            "toolu_main".to_string(),
            Some("main result".to_string()),
            false
        )]
    );
}

#[test]
fn get_conversation_puts_the_tool_calls_of_a_subagent_under_its_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, &MAIN_TRANSCRIPT);
    write_subagent(&dir, id, "a1", SUBAGENT_META, &SUBAGENT_FILE);

    let transcript = read_conversation(tmp.path(), id).unwrap();

    let roles: Vec<HistoryRole> = transcript.iter().map(|m| m.role).collect();
    assert_eq!(roles, [HistoryRole::User, HistoryRole::Assistant]);
    assert_eq!(block_kinds(&transcript[1]), ["tool_use", "text"]);
    assert_eq!(
        tool_uses(&transcript),
        vec![("toolu_agent".to_string(), Some("done".to_string()), false)]
    );
    assert_eq!(
        agent_activities(&transcript),
        vec![SubagentCall {
            tool_id: "toolu_sub".to_string(),
            tool_name: "Bash".to_string(),
            kind: ToolKind::Bash,
            input: NormalizedToolInput::Bash {
                command: "ls".to_string()
            },
        }]
    );
}

#[test]
fn a_subagent_file_without_a_known_parent_adds_no_activity() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, &MAIN_TRANSCRIPT);
    write_subagent(
        &dir,
        id,
        "a1",
        r#"{"toolUseId":"toolu_unknown"}"#,
        &SUBAGENT_FILE,
    );
    write_subagent(
        &dir,
        id,
        "a2",
        r#"{"agentType":"general-purpose"}"#,
        &SUBAGENT_FILE,
    );
    write_subagent(&dir, id, "a3", "not json", &SUBAGENT_FILE);
    let orphan = dir.join(id).join("subagents").join("agent-a4.meta.json");
    fs::write(orphan, SUBAGENT_META).unwrap();

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert!(agent_activities(&transcript).is_empty());
    assert_eq!(tool_uses(&transcript).len(), 1);
}

#[test]
fn a_session_without_subagent_files_has_no_activities() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, &MAIN_TRANSCRIPT);

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert!(agent_activities(&transcript).is_empty());
}

#[test]
fn a_sidechain_line_in_the_main_transcript_is_not_a_message() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    let mut lines: Vec<&str> = MAIN_TRANSCRIPT[..2].to_vec();
    lines.extend(SUBAGENT_FILE);
    lines.extend(&MAIN_TRANSCRIPT[2..]);
    write_session(&dir, id, &lines);

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(transcript.len(), 2);
    assert_eq!(block_kinds(&transcript[1]), ["tool_use", "text"]);
}

#[test]
fn get_conversation_keeps_the_text_of_a_user_message_that_also_holds_a_tool_result() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";

    write_session(
        &dir,
        id,
        &[
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"file body"},{"type":"text","text":"and now continue"}]}}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();

    assert_eq!(
        tool_uses(&transcript),
        vec![("toolu_1".to_string(), Some("file body".to_string()), false)]
    );
    assert_eq!(transcript.len(), 2);
    assert_eq!(transcript[1].role, HistoryRole::User);
    assert_eq!(transcript[1].content, "and now continue");
}

#[test]
fn parse_jsonl_message_turns_a_scheduled_prompt_into_a_turn_origin_row() {
    let msg = parse_jsonl_message(SCHEDULED_TURN_LINE).unwrap();
    assert_eq!(msg.role, HistoryRole::User);
    assert_eq!(turn_origin_of(&msg), Some(TurnOrigin::Scheduled));
    assert_eq!(msg.uuid.as_deref(), Some("u-cron"));
    assert_eq!(msg.timestamp.as_deref(), Some("2026-11-06T17:28:00Z"));
    assert!(msg.content.is_empty(), "the prompt text is not shown");
}

#[test]
fn parse_jsonl_message_turns_a_task_notification_into_a_turn_origin_row() {
    let msg = parse_jsonl_message(TASK_NOTIFICATION_TURN_LINE).unwrap();
    assert_eq!(turn_origin_of(&msg), Some(TurnOrigin::TaskNotification));
    assert!(
        msg.content.is_empty(),
        "the notification markup is not shown"
    );
}

#[test]
fn parse_jsonl_message_keeps_composer_messages_and_unknown_origins_as_they_were() {
    let sdk = r#"{"type":"user","promptSource":"sdk","turnOrigin":"sdk","message":{"role":"user","content":"hello"}}"#;
    let msg = parse_jsonl_message(sdk).unwrap();
    assert_eq!(msg.content, "hello");
    assert_eq!(turn_origin_of(&msg), None);

    let unknown = r#"{"type":"user","isMeta":true,"promptSource":"system","turnOrigin":"something_new","message":{"role":"user","content":"x"}}"#;
    assert!(parse_jsonl_message(unknown).is_none());

    let not_system = r#"{"type":"user","promptSource":"sdk","turnOrigin":"scheduled","message":{"role":"user","content":"typed"}}"#;
    assert_eq!(parse_jsonl_message(not_system).unwrap().content, "typed");
}

#[test]
fn get_conversation_starts_a_self_started_turn_with_its_origin_row() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(
        &dir,
        id,
        &[
            r#"{"type":"user","uuid":"u1","promptSource":"sdk","message":{"role":"user","content":"run it in the background"},"timestamp":"2026-11-06T17:25:40Z"}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"STARTED"}]},"timestamp":"2026-11-06T17:25:42Z"}"#,
            TASK_NOTIFICATION_TURN_LINE,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"FINISHED"}]},"timestamp":"2026-11-06T17:25:59Z"}"#,
            SCHEDULED_TURN_LINE,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    let rows: Vec<(HistoryRole, Option<TurnOrigin>, String)> = transcript
        .iter()
        .map(|m| (m.role, turn_origin_of(m), m.content.clone()))
        .collect();
    assert_eq!(
        rows,
        vec![
            (HistoryRole::User, None, "run it in the background".into()),
            (HistoryRole::Assistant, None, "STARTED".into()),
            (
                HistoryRole::User,
                Some(TurnOrigin::TaskNotification),
                String::new()
            ),
            (HistoryRole::Assistant, None, "FINISHED".into()),
            (
                HistoryRole::User,
                Some(TurnOrigin::Scheduled),
                String::new()
            ),
            (HistoryRole::Assistant, None, "CRONFIRED".into()),
        ]
    );
}

#[test]
fn a_restored_command_line_and_a_turn_origin_row_keep_their_order_and_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(
        &dir,
        id,
        &[
            SKILL_COMMAND_LINE,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"REVIEWED"}]},"timestamp":"2026-11-06T17:20:05Z"}"#,
            SCHEDULED_TURN_LINE,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
        ],
    );

    let transcript = read_conversation(tmp.path(), id).unwrap();
    let rows: Vec<(HistoryRole, Option<TurnOrigin>, String)> = transcript
        .iter()
        .map(|m| (m.role, turn_origin_of(m), m.content.clone()))
        .collect();
    assert_eq!(
        rows,
        vec![
            (HistoryRole::User, None, "/review the branch".into()),
            (HistoryRole::Assistant, None, "REVIEWED".into()),
            (
                HistoryRole::User,
                Some(TurnOrigin::Scheduled),
                String::new()
            ),
            (HistoryRole::Assistant, None, "CRONFIRED".into()),
        ]
    );
}

#[test]
fn a_session_file_that_is_a_directory_is_unreadable_not_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    std::fs::create_dir_all(dir.join(format!("{id}.jsonl"))).unwrap();

    let error = read_conversation(tmp.path(), id).unwrap_err();

    assert_eq!(error.failure().code, OperationErrorCode::Unreadable);
}

fn head_of(lines: &[&str]) -> TranscriptHead {
    summarize_transcript_head(lines.iter().copied())
}

fn head_matches_transcript(lines: &[&str]) -> (TranscriptHead, usize) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = setup_sessions_dir(tmp.path());
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    write_session(&dir, id, lines);
    let transcript = read_conversation(tmp.path(), id).unwrap();
    (head_of(lines), transcript.len())
}

#[test]
fn the_head_takes_the_first_user_text_and_the_last_timestamp() {
    let head = head_of(&[
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"hello"}]},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"user","message":{"role":"user","content":"my question"},"timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"user","message":{"role":"user","content":"second question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "my question");
    assert_eq!(head.message_count, 3);
    assert_eq!(head.user_message_count, 2);
    assert_eq!(head.last_timestamp.as_deref(), Some("2025-01-01T00:00:02Z"));
}

#[test]
fn the_head_of_an_empty_transcript_counts_nothing() {
    assert_eq!(head_of(&[]), TranscriptHead::default());
}

#[test]
fn the_head_skips_a_malformed_line() {
    let head = head_of(&[
        "not json",
        r#"{"type":"user","message":{"role":"user","content":"real question"}}"#,
    ]);

    assert_eq!(head.message_count, 1);
}

#[test]
fn the_head_counts_a_tool_use_turn_and_its_result_once() {
    let head = head_of(&[
        r#"{"type":"user","message":{"role":"user","content":"read it"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I will read"},{"type":"tool_use","name":"Read","input":{}}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"result","is_error":false,"result":"I will read","timestamp":"2025-01-01T00:00:02Z"}"#,
    ]);

    assert_eq!(head.message_count, 2);
}

#[test]
fn the_head_skips_a_meta_entry_for_the_first_user_text() {
    let head = head_of(&[
        r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: …</local-command-caveat>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"user","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "real question");
    assert_eq!(head.message_count, 2);
}

#[test]
fn the_head_of_a_session_with_only_meta_entries_is_empty() {
    let head = head_of(&[
        r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: …</local-command-caveat>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<command-name>/clear</command-name>"},"timestamp":"2025-01-01T00:00:01Z"}"#,
    ]);

    assert_eq!(head.message_count, 0);
}

#[test]
fn the_head_of_an_sdk_boilerplate_session_is_empty() {
    let head = head_of(&[
        r#"{"type":"user","message":{"role":"user","content":"Commands are in the form `/command [args]`"},"timestamp":"2025-01-01T00:00:00Z"}"#,
    ]);

    assert_eq!(head.message_count, 0);
}

#[test]
fn the_head_skips_a_synthetic_control_command_entry_for_the_first_user_text() {
    let head = head_of(&[
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>claude-sonnet-5</command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"system","uuid":"s1","subtype":"local_command","content":"Set model to claude-sonnet-5","timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"real answer"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "real question");
    assert_eq!(head.message_count, 2);
}

#[test]
fn the_head_takes_a_restored_command_line_as_the_first_user_text_and_skips_its_output() {
    let head = head_of(&[
        r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout></local-command-stdout>"},"timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"user","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "/clear");
    assert_eq!(head.message_count, 3);
}

#[test]
fn the_head_leaves_a_control_chip_and_its_synthetic_reply_uncounted() {
    let head = head_of(&[
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/model claude-sonnet-5"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-sonnet-5"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"real answer"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "real question");
    assert_eq!(head.message_count, 2);
    assert_eq!(head.user_message_count, 1);
}

#[test]
fn the_head_counts_both_real_turns_around_two_chip_exchanges() {
    let head = head_of(&[
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"real answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
        r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"/model claude-opus-4-7"},"timestamp":"2025-01-01T00:00:02Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-opus-4-7"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
        r#"{"type":"user","uuid":"u3","message":{"role":"user","content":"/effort high"},"timestamp":"2025-01-01T00:00:04Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set effort to high"}]},"timestamp":"2025-01-01T00:00:05Z"}"#,
        r#"{"type":"user","uuid":"u4","message":{"role":"user","content":"another real question"},"timestamp":"2025-01-01T00:00:06Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-7","content":[{"type":"text","text":"another real answer"}]},"timestamp":"2025-01-01T00:00:07Z"}"#,
    ]);

    assert_eq!(head.message_count, 4);
}

#[test]
fn the_head_of_a_chip_only_session_is_empty() {
    let head = head_of(&[
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/effort high"},"timestamp":"2025-01-01T00:00:00Z"}"#,
        r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set effort to high"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
    ]);

    assert_eq!(head.message_count, 0);
}

#[test]
fn the_head_counts_a_folded_turn_like_the_transcript() {
    let (head, transcript_len) = head_matches_transcript(&TURN_OF_THREE_RESPONSES);

    assert_eq!(transcript_len, 4);
    assert_eq!(head.message_count, transcript_len);
}

#[test]
fn the_head_counts_a_repeated_tool_call_like_the_transcript() {
    let (head, transcript_len) = head_matches_transcript(&[
        r#"{"type":"user","message":{"role":"user","content":"read twice"}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_2","name":"Read","input":{}}]}}"#,
    ]);

    assert_eq!(transcript_len, 2);
    assert_eq!(head.message_count, transcript_len);
}

#[test]
fn the_head_leaves_a_sidechain_line_out_like_the_transcript() {
    let mut lines: Vec<&str> = MAIN_TRANSCRIPT[..2].to_vec();
    lines.extend(SUBAGENT_FILE);
    lines.extend(&MAIN_TRANSCRIPT[2..]);

    let (head, transcript_len) = head_matches_transcript(&lines);

    assert_eq!(transcript_len, 2);
    assert_eq!(head.message_count, transcript_len);
    assert_eq!(head.first_user_text, "delegate");
}

#[test]
fn the_head_counts_neither_a_turn_origin_row_nor_uses_it_as_the_first_user_text() {
    let head = head_of(&[
        SCHEDULED_TURN_LINE,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"first typed question"},"timestamp":"2026-11-06T17:29:00Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "first typed question");
    assert_eq!(head.message_count, 2);
}

#[test]
fn the_head_counts_a_restored_command_line_but_not_a_turn_origin_row() {
    let head = head_of(&[
        SKILL_COMMAND_LINE,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"REVIEWED"}]},"timestamp":"2026-11-06T17:20:05Z"}"#,
        SCHEDULED_TURN_LINE,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
    ]);

    assert_eq!(head.first_user_text, "/review the branch");
    assert_eq!(head.message_count, 3);
}

#[test]
fn the_sessions_dir_follows_the_workspace_dir_resolution() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("projects").join("-other")).unwrap();

    assert_eq!(
        session_dir(tmp.path()),
        tmp.path().join("projects").join("-other")
    );
}
