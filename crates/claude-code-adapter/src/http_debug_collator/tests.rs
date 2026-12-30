#![expect(
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use super::*;

fn drive_all(c: &mut Collator, lines: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for line in lines {
        out.extend(c.push((*line).into()));
    }
    out.extend(c.flush());
    out
}

#[test]
fn the_openers_of_a_debug_block_are_recognised() {
    assert!(opens_debug_block("[log_abc123] sending request {"));
    assert!(opens_debug_block(
        "[log_1f] post http://x succeeded with status 200 in 3ms"
    ));
    assert!(opens_debug_block("response 200 http://x Headers {"));
    assert!(!opens_debug_block("warning {a}"));
    assert!(!opens_debug_block("  url: \"http://x\","));
}

#[test]
fn a_collator_is_in_a_block_from_its_opening_line_to_the_closing_brace() {
    let mut c = Collator::default();

    assert!(!c.in_block());
    c.push("[log_a] sending request {".into());
    assert!(c.in_block());
    c.push("}".into());
    assert!(!c.in_block());
}

#[test]
fn single_log_line_succeeded_is_condensed() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "[log_abc123] post http://10.155.3.114:8888/v1/messages?beta=true \
             succeeded with status 200 in 261ms",
        ],
    );
    assert_eq!(out.len(), 1);
    assert!(out[0].contains("post"));
    assert!(out[0].contains("http://10.155.3.114:8888/v1/messages"));
    assert!(!out[0].contains("beta=true"));
    assert!(out[0].contains("200"));
    assert!(out[0].contains("261ms"));
    assert!(out[0].contains("log_abc123"));
}

#[test]
fn multi_line_sending_request_is_summarised() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "[log_abc] sending request {",
            r#"  method: "post","#,
            r#"  url: "http://10.155.3.114:8888/v1/messages?beta=true","#,
            "  options: {",
            r#"    body: {"#,
            r#"      model: "unsloth/Qwen3.6-35B","#,
            "      messages: [",
            "        [Object ...]",
            "      ],",
            "      system: [",
            "        [Object ...], [Object ...]",
            "      ],",
            "      tools: [",
            "        [Object ...], [Object ...], [Object ...]",
            "      ],",
            "      max_tokens: 32000,",
            "      stream: true,",
            "    },",
            "  },",
            "}",
        ],
    );
    assert_eq!(out.len(), 1);
    assert!(out[0].starts_with("→ POST"));
    assert!(out[0].contains("model=unsloth/Qwen3.6-35B"));
    assert!(out[0].contains("max_tokens=32000"));
    assert!(out[0].contains("stream=true"));
    assert!(out[0].contains("messages=1"));
    assert!(out[0].contains("system=2"));
    assert!(out[0].contains("tools=3"));
    assert!(out[0].contains("[log_abc]"));
}

#[test]
fn three_response_fragments_merge_into_one_line() {
    let mut c = Collator::default();
    let mut out = drive_all(
        &mut c,
        &[
            "[log_abc] response start {",
            r#"  url: "http://10.155.3.114:8888/v1/messages?beta=true","#,
            "  status: 200,",
            "  headers: {",
            r#"    "content-type": "text/event-stream; charset=utf-8","#,
            r#"    "server": "unsloth-studio","#,
            "  },",
            "  durationMs: 77,",
            "}",
            "response 200 http://10.155.3.114:8888/v1/messages?beta=true Headers {",
            r#"  "content-type": "text/event-stream; charset=utf-8","#,
            r#"  "server": "unsloth-studio","#,
            "} ReadableStream {",
            "  blob: [Function: blob],",
            "}",
            "[log_abc] response parsed {",
            r#"  url: "http://10.155.3.114:8888/v1/messages?beta=true","#,
            "  status: 200,",
            "  durationMs: 78,",
            "}",
        ],
    );
    out.extend(c.flush_all_pending_responses());

    let response_lines: Vec<_> = out.iter().filter(|l| l.starts_with("← 200")).collect();
    assert_eq!(response_lines.len(), 2, "got: {out:?}");
    let merged = response_lines
        .iter()
        .find(|l| l.contains("[log_abc]"))
        .expect("merged line with log_id present");
    assert!(merged.contains("text/event-stream"));
    assert!(merged.contains("from unsloth-studio"));
    assert!(merged.contains("in 77ms"));
}

#[test]
fn new_request_flushes_pending_response_of_same_id() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "[log_abc] response start {",
            r#"  url: "http://x","#,
            "  status: 200,",
            "  durationMs: 50,",
            "}",
            "[log_abc] sending request {",
            r#"  method: "post","#,
            r#"  url: "http://y","#,
            "}",
        ],
    );
    assert!(out
        .iter()
        .any(|l| l.starts_with("← 200") && l.contains("[log_abc]")));
    assert!(out.iter().any(|l| l.starts_with("→ POST")));
}

#[test]
fn flush_drains_pending_response_on_eof() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "[log_aff] response start {",
            r#"  url: "http://x","#,
            "  status: 200,",
            "  durationMs: 50,",
            "}",
        ],
    );
    let merged = out
        .iter()
        .find(|l| l.starts_with("← 200") && l.contains("[log_aff]"))
        .expect("eof flush emits the pending response");
    assert!(merged.contains("in 50ms"));
}

#[test]
fn unknown_braced_block_is_reduced_to_its_size() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "weird new format {",
            "  some: value,",
            "  other: thing,",
            "}",
        ],
    );
    assert_eq!(out, vec!["unrecognised debug block (51 bytes)".to_string()]);
}

#[test]
fn non_block_line_passes_through_unchanged() {
    let mut c = Collator::default();
    assert_eq!(
        c.push("RESULT: turn complete".into()),
        vec!["RESULT: turn complete".to_string()]
    );
}

#[test]
fn eof_flush_drains_unterminated_buffer() {
    let mut c = Collator::default();
    c.push("[log_a] sending request {".into());
    c.push(r#"  method: "post","#.into());
    c.push(r#"  url: "http://x","#.into());
    let drained = c.flush();
    assert_eq!(drained.len(), 1);
    assert!(drained[0].contains("POST"));
    assert!(drained[0].contains("http://x"));
    assert!(c.flush().is_empty());
}

#[test]
fn format_block_returns_input_verbatim_for_unrecognised() {
    let raw = "this is just some random log line";
    assert_eq!(format_block(raw), raw);
}

#[test]
fn format_block_extracts_post_succeeded() {
    let raw = "[log_aff] post http://example.com succeeded with status 200 in 100ms";
    let out = format_block(raw);
    assert!(out.contains("post"));
    assert!(out.contains("http://example.com"));
    assert!(out.contains("200"));
    assert!(out.contains("100ms"));
    assert!(out.contains("log_aff"));
}

#[test]
fn count_object_placeholders_respects_array_boundaries() {
    let block = "messages: [ [Object ...] ], system: [ [Object ...], [Object ...] ]";
    assert_eq!(count_object_placeholders(block, "messages:"), 1);
    assert_eq!(count_object_placeholders(block, "system:"), 2);
}

#[test]
fn count_object_placeholders_returns_zero_when_section_absent() {
    let block = "no such section here";
    assert_eq!(count_object_placeholders(block, "messages:"), 0);
}

#[test]
fn brace_delta_ignores_braces_inside_strings() {
    assert_eq!(brace_delta(r#"  url: "http://x/{tok}","#), 0);
    assert_eq!(brace_delta(r#"  options: { url: "x{y}","#), 1);
    assert_eq!(brace_delta(r#"  s: "a\"{b\"","#), 0);
}

#[test]
fn brace_delta_handles_close_then_open() {
    assert_eq!(brace_delta("} ReadableStream {"), 0);
}

#[test]
fn brace_delta_short_circuits_on_lines_without_braces() {
    assert_eq!(brace_delta("  some: value,"), 0);
    assert_eq!(brace_delta(""), 0);
    assert_eq!(brace_delta("RESULT: turn complete"), 0);
}

#[test]
fn buffer_overflow_releases_content_and_resets() {
    let mut c = Collator::default();
    c.push("[log_abc] sending request {".into());
    let mut emitted = None;
    for i in 0..MAX_BUFFERED_LINES + 5 {
        let out = c.push(format!("  field_{i}: x,"));
        if !out.is_empty() {
            emitted = Some(out);
            break;
        }
    }
    let entries = emitted.expect("overflow must release buffered content");
    assert_eq!(entries.len(), 1);
    assert!(entries[0].starts_with("→ ? ?"));
    assert!(!entries[0].contains("field_"));
    let next = c.push("RESULT: turn complete".into());
    assert_eq!(next, vec!["RESULT: turn complete".to_string()]);
}

#[test]
fn pending_response_overflow_evicts_oldest() {
    let mut c = Collator::default();
    for i in 0..MAX_PENDING_RESPONSES + 5 {
        c.push(format!("[log_{i:06x}] response start {{"));
        c.push(format!(r#"  url: "http://x/{i}","#));
        c.push("  status: 200,".into());
        c.push(format!("  durationMs: {i},"));
        c.push("}".into());
    }
    assert_eq!(c.pending_responses.len(), MAX_PENDING_RESPONSES);
    assert_eq!(c.pending_order.len(), MAX_PENDING_RESPONSES);
}

#[test]
fn multi_id_flush_returns_insertion_order() {
    let mut c = Collator::default();
    for (i, id) in ["aaa111", "bbb222", "ccc333"].iter().enumerate() {
        c.push(format!("[log_{id}] response start {{"));
        c.push(format!(r#"  url: "http://x/{i}","#));
        c.push("  status: 200,".into());
        c.push(format!("  durationMs: {},", i + 10));
        c.push("}".into());
    }
    let flushed = c.flush_all_pending_responses();
    assert_eq!(flushed.len(), 3);
    assert!(flushed[0].contains("[log_aaa111]"));
    assert!(flushed[1].contains("[log_bbb222]"));
    assert!(flushed[2].contains("[log_ccc333]"));
}

const SENTINEL: &str = "SENTINEL-997-collator";

fn assert_no_sentinel(entries: &[String]) {
    for entry in entries {
        assert!(
            !entry.contains("SENTINEL-997"),
            "a known value reached the log entry: {entry}"
        );
    }
}

#[test]
fn request_block_with_content_in_the_body_logs_no_content() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "[log_5e7] sending request {",
            r#"  method: "post","#,
            &format!(r#"  url: "http://10.0.0.1:8888/v1/messages?beta=true&q={SENTINEL}","#),
            "  options: {",
            "    body: {",
            r#"      model: "claude-sonnet-4-5","#,
            "      max_tokens: 64000,",
            "      messages: [ [Object ...] ],",
            &format!(r#"      note: "{SENTINEL}","#),
            "    },",
            "  },",
            "}",
        ],
    );
    assert_eq!(out.len(), 1);
    assert!(out[0].contains("model=claude-sonnet-4-5"));
    assert_no_sentinel(&out);
}

#[test]
fn response_fragments_with_content_log_no_content() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[
            "[log_7a1] response start {",
            &format!(r#"  url: "http://x/v1/messages?token={SENTINEL}","#),
            "  status: 200,",
            "  durationMs: 12,",
            &format!(r#"  body: "{SENTINEL}","#),
            "}",
            &format!("response 200 http://x/v1/messages?id={SENTINEL} Headers {{"),
            &format!(r#"  "content-type": "text/event-stream", "x-note": "{SENTINEL}""#),
            "}",
        ],
    );
    assert!(!out.is_empty());
    assert_no_sentinel(&out);
}

#[test]
fn post_succeeded_line_with_a_query_logs_no_query() {
    let mut c = Collator::default();
    let out = drive_all(
        &mut c,
        &[&format!(
            "[log_aff] post http://x/v1/messages?note={SENTINEL}#{SENTINEL} succeeded with status 200 in 3ms"
        )],
    );
    assert_eq!(out.len(), 1);
    assert!(out[0].contains("http://x/v1/messages"));
    assert_no_sentinel(&out);
}

#[test]
fn unrecognised_and_unterminated_blocks_log_no_content() {
    let mut c = Collator::default();
    let mut out = drive_all(
        &mut c,
        &[
            "[log_e1] response error {",
            &format!(r#"  message: "{SENTINEL}","#),
            "}",
            &format!(r#"{{"content":"{SENTINEL}"}}"#),
            "[log_e2] sending request {",
            &format!(r#"  body: "{SENTINEL}","#),
        ],
    );
    out.extend(c.flush());
    assert!(!out.is_empty());
    assert_no_sentinel(&out);
}

#[test]
fn buffer_overflow_logs_no_content() {
    let mut c = Collator::default();
    c.push("[log_abc] response error {".into());
    let mut emitted = Vec::new();
    for _ in 0..MAX_BUFFERED_LINES + 5 {
        emitted = c.push(format!("  field: {SENTINEL},"));
        if !emitted.is_empty() {
            break;
        }
    }
    assert_eq!(emitted.len(), 1);
    assert_no_sentinel(&emitted);
}
