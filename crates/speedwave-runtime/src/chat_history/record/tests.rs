#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use crate::harness_session::ToolInput;

fn recorder(dir: &tempfile::TempDir) -> Recorder {
    let store = Store::new(dir.path(), "demo").unwrap();
    Recorder::new(store, "claude-code".to_string(), None, false)
}

fn text(content: &str) -> StreamEvent {
    StreamEvent::Text {
        content: content.to_string(),
    }
}

fn buffered_text(recorder: &Recorder) -> String {
    recorder
        .lock()
        .turn
        .blocks
        .iter()
        .filter_map(|block| match block {
            HistoryBlock::Text { content } => Some(content.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_text_of_a_turn_is_buffered_up_to_the_line_limit_and_ends_with_the_truncation_mark() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);
    let piece = "a".repeat(100 * 1024);

    for _ in 0..40 {
        recorder.record(&text(&piece));
    }

    let kept = buffered_text(&recorder);
    assert!(kept.len() <= MAX_LINE_BYTES);
    assert!(kept.ends_with(TRUNCATION_MARK));
    assert_eq!(kept.matches(TRUNCATION_MARK).count(), 1);
}

#[test]
fn text_below_the_limit_is_kept_whole() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);

    recorder.record(&text("first "));
    recorder.record(&text("second"));

    assert_eq!(buffered_text(&recorder), "first second");
}

#[test]
fn a_multibyte_character_at_the_cut_is_not_split() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);

    recorder.record(&text(&"ż".repeat(MAX_LINE_BYTES)));

    let kept = buffered_text(&recorder);
    assert!(kept.len() <= MAX_LINE_BYTES);
    assert!(kept.ends_with(TRUNCATION_MARK));
}

#[test]
fn thinking_a_tool_result_and_text_share_the_turn_budget() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);
    let big = "t".repeat(MAX_LINE_BYTES * 2);

    recorder.record(&StreamEvent::Thinking {
        content: big.clone(),
    });
    recorder.record(&StreamEvent::ToolStart {
        tool_id: "t1".to_string(),
        tool_name: "Bash".to_string(),
        kind: speedwave_harness_protocol::ToolKind::Bash,
    });
    recorder.record(&StreamEvent::ToolResult {
        tool_id: "t1".to_string(),
        content: big.clone(),
        is_error: false,
    });
    recorder.record(&text(&big));

    let inner = recorder.lock();
    let total: usize = inner
        .turn
        .blocks
        .iter()
        .map(|block| match block {
            HistoryBlock::Text { content } | HistoryBlock::Thinking { content } => content.len(),
            HistoryBlock::ToolUse {
                result: Some(result),
                ..
            } => result.len(),
            _ => 0,
        })
        .sum();
    assert!(total <= MAX_LINE_BYTES, "{total}");
    let tool_result = inner.turn.blocks.iter().find_map(|block| match block {
        HistoryBlock::ToolUse { result, .. } => result.clone(),
        _ => None,
    });
    assert_eq!(tool_result.as_deref(), Some(""));
}

#[test]
fn a_tool_input_that_does_not_fit_the_budget_leaves_the_placeholder() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);
    recorder.record(&StreamEvent::ToolStart {
        tool_id: "t1".to_string(),
        tool_name: "Bash".to_string(),
        kind: speedwave_harness_protocol::ToolKind::Bash,
    });
    recorder.record(&text(&"a".repeat(MAX_LINE_BYTES)));

    recorder.record(&StreamEvent::ToolInputComplete {
        tool_id: "t1".to_string(),
        input: ToolInput::from(NormalizedToolInput::Bash {
            command: "ls".to_string(),
        }),
    });

    let inner = recorder.lock();
    let input = inner.turn.blocks.iter().find_map(|block| match block {
        HistoryBlock::ToolUse { input, .. } => Some(input.clone()),
        _ => None,
    });
    assert!(matches!(input, Some(NormalizedToolInput::Generic { .. })));
}

#[test]
fn a_new_turn_starts_with_an_empty_budget() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);
    recorder.record(&text(&"a".repeat(MAX_LINE_BYTES * 2)));
    recorder.finish_turn();

    recorder.record(&text("again"));

    assert_eq!(buffered_text(&recorder), "again");
}

#[test]
fn messages_that_wait_for_a_session_id_stop_being_kept_over_the_file_limit() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = recorder(&dir);
    let turn = "a".repeat(MAX_LINE_BYTES - 1024);

    for _ in 0..(MAX_FILE_BYTES / MAX_LINE_BYTES + 2) {
        recorder.record(&text(&turn));
        recorder.finish_turn();
    }

    let inner = recorder.lock();
    assert!(inner.disabled);
    assert!(inner.ready.is_empty());
}
