#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]

use super::*;
use speedwave_harness_protocol::{CommandInfo, CommandKind};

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
