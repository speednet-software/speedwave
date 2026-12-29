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
