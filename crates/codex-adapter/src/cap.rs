use speedwave_harness_protocol::MAX_LINE_BYTES;

const MAX_TEXT_BYTES: usize = MAX_LINE_BYTES / 8;
const TRUNCATION_MARK: &str = "... [truncated]";

pub(crate) fn capped(mut text: String) -> String {
    if text.len() > MAX_TEXT_BYTES {
        let mut end = MAX_TEXT_BYTES - TRUNCATION_MARK.len();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(TRUNCATION_MARK);
    }
    text
}

pub(crate) fn safe_id(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':') {
                c
            } else {
                '_'
            }
        })
        .collect()
}
