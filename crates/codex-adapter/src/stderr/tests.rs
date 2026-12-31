use super::*;

fn forwarded(input: &[u8]) -> String {
    let mut out = Vec::new();
    assert!(forward(input, &mut out).is_ok());
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn lines_pass_through_unchanged() {
    assert_eq!(forwarded(b"one\ntwo\n"), "one\ntwo\n");
}

#[test]
fn a_line_over_the_limit_is_replaced_by_a_note_with_its_size() {
    let mut input = vec![b'x'; MAX_STDERR_LINE_BYTES + 5];
    input.push(b'\n');
    let out = forwarded(&input);
    assert_eq!(
        out,
        format!(
            "a line of {} bytes was left out\n",
            MAX_STDERR_LINE_BYTES + 5
        )
    );
}
