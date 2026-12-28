use std::io::Read;

pub(crate) fn read_secret(reader: impl Read) -> anyhow::Result<String> {
    read_text(reader).and_then(non_empty)
}

pub(crate) fn read_text(mut reader: impl Read) -> anyhow::Result<String> {
    let mut raw = String::new();
    reader
        .read_to_string(&mut raw)
        .map_err(|_| anyhow::anyhow!("the value could not be read as UTF-8 text"))?;
    Ok(without_one_trailing_newline(&raw).to_string())
}

pub(crate) fn non_empty(value: String) -> anyhow::Result<String> {
    anyhow::ensure!(!value.is_empty(), "the secret value is empty");
    Ok(value)
}

fn without_one_trailing_newline(raw: &str) -> &str {
    match raw.strip_suffix('\n') {
        Some(line) => line.strip_suffix('\r').unwrap_or(line),
        None => raw,
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    fn read(text: &str) -> anyhow::Result<String> {
        read_secret(text.as_bytes())
    }

    #[test]
    fn a_value_without_a_newline_is_taken_as_is() {
        assert_eq!(read("token-123").unwrap(), "token-123");
    }

    #[test]
    fn exactly_one_trailing_line_feed_is_stripped() {
        assert_eq!(read("token-123\n").unwrap(), "token-123");
        assert_eq!(read("token-123\n\n").unwrap(), "token-123\n");
    }

    #[test]
    fn exactly_one_trailing_crlf_is_stripped() {
        assert_eq!(read("token-123\r\n").unwrap(), "token-123");
        assert_eq!(read("token-123\r\n\r\n").unwrap(), "token-123\r\n");
    }

    #[test]
    fn a_lone_carriage_return_and_inner_whitespace_are_kept() {
        assert_eq!(read("a b\r").unwrap(), "a b\r");
        assert_eq!(read("  padded  \n").unwrap(), "  padded  ");
        assert_eq!(read("line1\nline2\n").unwrap(), "line1\nline2");
    }

    #[test]
    fn plain_text_keeps_an_empty_value_and_strips_one_newline() {
        assert_eq!(read_text("".as_bytes()).unwrap(), "");
        assert_eq!(read_text("{\"a\":1}\n".as_bytes()).unwrap(), "{\"a\":1}");
        assert_eq!(read_text("v\r\n".as_bytes()).unwrap(), "v");
    }

    #[test]
    fn an_empty_value_is_rejected() {
        for text in ["", "\n", "\r\n"] {
            let message = read(text).unwrap_err().to_string();
            assert_eq!(message, "the secret value is empty", "{text:?}");
        }
    }

    #[test]
    fn a_prompted_value_is_kept_as_typed_unless_it_is_empty() {
        assert_eq!(non_empty("typed".to_string()).unwrap(), "typed");
        assert!(non_empty(String::new()).is_err());
    }

    #[test]
    fn bytes_that_are_not_text_are_rejected_without_echoing_them() {
        let message = read_secret(&[0xff, 0xfe, 0x41][..])
            .unwrap_err()
            .to_string();
        assert!(!message.contains('A'), "{message}");
        assert!(message.contains("UTF-8"), "{message}");
    }
}
