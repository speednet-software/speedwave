#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;

#[test]
fn every_line_reaches_the_writer_in_order() {
    let mut written = Vec::new();

    forward("first\nsecond\n".as_bytes(), &mut written).unwrap();

    assert_eq!(String::from_utf8(written).unwrap(), "first\nsecond\n");
}

#[test]
fn a_line_over_the_limit_is_replaced_by_its_size_and_the_next_line_still_arrives() {
    let long = "x".repeat(MAX_STDERR_LINE_BYTES + 1);
    let input = format!("{long}\nafter\n");
    let mut written = Vec::new();

    forward(input.as_bytes(), &mut written).unwrap();

    let text = String::from_utf8(written).unwrap();
    assert_eq!(
        text,
        format!("a line of {} bytes was left out\nafter\n", long.len())
    );
}

#[test]
fn a_line_at_the_limit_is_kept() {
    let line = "y".repeat(MAX_STDERR_LINE_BYTES);
    let mut written = Vec::new();

    forward(format!("{line}\n").as_bytes(), &mut written).unwrap();

    assert_eq!(String::from_utf8(written).unwrap(), format!("{line}\n"));
}

#[test]
fn a_last_line_without_a_line_break_is_written() {
    let mut written = Vec::new();

    forward("tail".as_bytes(), &mut written).unwrap();

    assert_eq!(String::from_utf8(written).unwrap(), "tail\n");
}

const SENTINEL: &str = "SENTINEL-997-stderr";

#[test]
fn a_debug_block_is_written_as_its_summary_without_its_content() {
    let input = format!(
        "[log_5e7] sending request {{\n  method: \"post\",\n  url: \"http://x/v1/messages?q={SENTINEL}\",\n  options: {{ body: {{ model: \"claude-sonnet-4-5\", note: \"{SENTINEL}\" }} }},\n}}\n"
    );
    let mut written = Vec::new();

    forward(input.as_bytes(), &mut written).unwrap();

    let text = String::from_utf8(written).unwrap();
    assert_eq!(
        text,
        "→ POST http://x/v1/messages (model=claude-sonnet-4-5)  [log_5e7]\n"
    );
}

#[test]
fn a_line_that_is_not_a_debug_block_is_written_unchanged_even_with_braces() {
    let mut written = Vec::new();

    forward("warning {a} and {b}\nplain\n".as_bytes(), &mut written).unwrap();

    assert_eq!(
        String::from_utf8(written).unwrap(),
        "warning {a} and {b}\nplain\n"
    );
}

#[test]
fn a_response_waits_for_its_fragments_and_is_written_before_the_next_plain_line() {
    let input = "[log_a1] response start {\n  url: \"http://x/v1/messages?t=1\",\n  status: 200,\n  durationMs: 41,\n}\nafter\n";
    let mut written = Vec::new();

    forward(input.as_bytes(), &mut written).unwrap();

    assert_eq!(
        String::from_utf8(written).unwrap(),
        "← 200 http://x/v1/messages (in 41ms)  [log_a1]\nafter\n"
    );
}

#[test]
fn a_block_cut_off_by_the_end_of_the_stream_is_still_summarised() {
    let mut written = Vec::new();

    forward(
        format!("[log_b2] sending request {{\n  body: \"{SENTINEL}\",\n").as_bytes(),
        &mut written,
    )
    .unwrap();

    let text = String::from_utf8(written).unwrap();
    assert!(text.starts_with("→ ?"), "{text}");
    assert!(!text.contains("SENTINEL-997"));
}
