#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use speedwave_harness_protocol::{AdapterReader, ToolKind};

const FULL_TURN: &str = include_str!("../../tests/fixtures/full_turn.ndjson");

fn relayed(input: &str) -> Vec<AdapterMessage> {
    let mut output = Vec::new();
    relay(input.as_bytes(), &mut output).unwrap();
    let mut reader = AdapterReader::new();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| reader.accept(line).unwrap())
        .collect()
}

#[test]
fn the_first_line_is_ready_with_the_protocol_version() {
    assert_eq!(
        relayed("")[0],
        AdapterMessage::Ready {
            protocol_version: PROTOCOL_VERSION
        }
    );
}

#[test]
fn every_line_of_a_full_turn_is_a_valid_protocol_line_in_order() {
    let messages = relayed(FULL_TURN);
    assert!(matches!(messages[0], AdapterMessage::Ready { .. }));
    assert!(messages.iter().any(|m| matches!(
        m,
        AdapterMessage::ToolStart {
            kind: ToolKind::Read | ToolKind::Bash | ToolKind::Glob | ToolKind::Grep,
            ..
        }
    )));
    assert!(matches!(
        messages.last(),
        Some(AdapterMessage::TurnEnd { .. })
    ));
}

#[test]
fn a_line_that_is_not_json_is_skipped() {
    let messages = relayed("not json\n\n{\"type\":\"unknown\"}\n");
    assert_eq!(messages.len(), 1);
}

#[test]
fn a_message_the_protocol_rejects_is_dropped_and_the_next_one_goes_out() {
    let rejected = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"bad id","name":"Bash"}}}"#;
    let accepted = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}}"#;
    let messages = relayed(&format!("{rejected}\n{accepted}\n"));
    assert_eq!(
        messages[1..],
        [AdapterMessage::Text {
            content: "hi".to_string()
        }]
    );
}
