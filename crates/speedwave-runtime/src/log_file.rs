use std::path::Path;

/// Open a log file for appending with chmod 600 on Unix. `None` on error
/// (logged via the `log` facade).
pub fn open_log_file(path: &Path) -> Option<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            log::warn!("cannot open log file {}: {e}", path.display());
            None
        }
    }
}

/// The log prefix of a stream of one chat tab: `<stream>:<first 8 characters of the tab id>`.
pub fn tab_tag(tab_id: &str, stream: &str) -> String {
    let short = tab_id.get(..8).unwrap_or(tab_id);
    format!("{stream}:{short}")
}

/// Write `<ISO> [prefix: ]line` to the log (errors silently ignored); unbracketed ISO so
/// `/logs`'s `ISO_TIME_RE` matches. `line` passes through `log_sanitizer::sanitize` first.
pub fn write_log_line(file: &mut Option<std::fs::File>, prefix: &str, line: &str) {
    use std::io::Write;
    if let Some(ref mut f) = file {
        let ts = crate::log_ts::log_timestamp();
        let sanitized = crate::log_sanitizer::sanitize(line);
        let entry = if prefix.is_empty() {
            format!("{ts} {sanitized}\n")
        } else {
            format!("{ts} {prefix}: {sanitized}\n")
        };
        let _ = f.write_all(entry.as_bytes());
    }
}

/// Rotate a log file if it exceeds `max_bytes` by keeping the last half (line-aligned).
/// Best-effort; stat-only when under threshold, full read only if truncation is needed.
pub fn truncate_if_oversized(path: &Path, max_bytes: u64) {
    match std::fs::metadata(path) {
        Ok(m) if m.len() > max_bytes => {}
        _ => return,
    }
    let content = match std::fs::read(path) {
        Ok(c) => c,
        Err(_) => return,
    };
    let keep_from = content.len() / 2;
    let tail = match content[keep_from..].iter().position(|&b| b == b'\n') {
        Some(pos) => &content[keep_from + pos + 1..],
        None => &content[keep_from..],
    };
    let _ = std::fs::write(path, tail);
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    fn split_line(content: &str) -> (&str, &str) {
        let first = content.lines().next().expect("at least one line");
        let space = first
            .find(' ')
            .expect("line has a space after the timestamp");
        (&first[..space], &first[space + 1..])
    }

    #[test]
    fn open_log_file_creates_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.log");
        let file = open_log_file(&path);
        assert!(file.is_some(), "should open/create log file");
        assert!(path.exists(), "log file should exist on disk");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600,
                "log file must be chmod 600"
            );
        }
    }

    #[test]
    fn tab_tag_carries_the_stream_and_the_tab_prefix() {
        assert_eq!(
            tab_tag("550e8400-e29b-41d4-a716-446655440000", "ADAPTER"),
            "ADAPTER:550e8400"
        );
        assert_eq!(tab_tag("ab", "SESSION"), "SESSION:ab");
    }

    #[test]
    fn open_log_file_returns_none_for_invalid_path() {
        let path = std::path::Path::new("/nonexistent/dir/impossible.log");
        let file = open_log_file(path);
        assert!(file.is_none(), "should return None for invalid path");
    }

    #[test]
    fn write_log_line_with_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("prefixed.log");
        let mut file = open_log_file(&path);
        write_log_line(&mut file, "STDERR", "something went wrong");
        drop(file);

        let content = std::fs::read_to_string(&path).unwrap();
        let (ts, rest) = split_line(&content);
        assert!(
            chrono::DateTime::parse_from_rfc3339(ts).is_ok(),
            "line must start with an RFC-3339 timestamp: {content}"
        );
        assert_eq!(rest, "STDERR: something went wrong");
    }

    #[test]
    fn write_log_line_without_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("no-prefix.log");
        let mut file = open_log_file(&path);
        write_log_line(&mut file, "", "bare line");
        drop(file);

        let content = std::fs::read_to_string(&path).unwrap();
        let (ts, rest) = split_line(&content);
        assert!(
            chrono::DateTime::parse_from_rfc3339(ts).is_ok(),
            "line must start with an RFC-3339 timestamp: {content}"
        );
        assert_eq!(rest, "bare line");
        assert!(
            !content.contains(": bare line"),
            "no colon separator when prefix is empty: {content}"
        );
    }

    #[test]
    fn write_log_line_unicode_message() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("unicode.log");
        let mut file = open_log_file(&path);
        write_log_line(&mut file, "STDOUT", "🚀 héllo — café");
        drop(file);

        let content = std::fs::read_to_string(&path).unwrap();
        let (_ts, rest) = split_line(&content);
        assert_eq!(rest, "STDOUT: 🚀 héllo — café");
    }

    #[test]
    fn write_log_line_sanitizes_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret.log");
        let mut file = open_log_file(&path);
        write_log_line(
            &mut file,
            "STDOUT",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abc",
        );
        drop(file);

        let content = std::fs::read_to_string(&path).unwrap();
        assert!(
            !content.contains("eyJhbGciOiJIUzI1NiJ9.abc"),
            "token must not reach disk: {content}"
        );
        assert!(
            content.contains("***REDACTED***"),
            "sanitizer marker expected: {content}"
        );
    }

    #[test]
    fn write_log_line_noop_on_none() {
        let mut file: Option<std::fs::File> = None;
        write_log_line(&mut file, "TEST", "should not panic");
    }

    #[test]
    fn open_log_file_on_unreadable_path_yields_none_and_stays_quiet() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("audit.log");
        std::fs::write(&p, "x").unwrap();
        speedwave_fs::make_unreadable_for_test(&p);
        let mut f = open_log_file(&p);
        assert!(
            f.is_none(),
            "unreadable log must map to None (append-blind mode)"
        );
        write_log_line(&mut f, "TEST", "must not panic");
    }

    #[test]
    fn truncate_if_oversized_keeps_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.log");
        let mut content = String::new();
        for i in 0..100 {
            content.push_str(&format!("[{i}] line number {i} with some padding text\n"));
        }
        assert!(content.len() > 2000);
        std::fs::write(&path, &content).unwrap();

        truncate_if_oversized(&path, 2000);

        let result = std::fs::read_to_string(&path).unwrap();
        assert!(
            result.len() < content.len(),
            "file should be smaller after rotation"
        );
        assert!(
            result.contains("[99]"),
            "should keep the most recent entries: {result}"
        );
        assert!(
            !result.contains("[0] "),
            "should have dropped the oldest entries"
        );
    }

    #[test]
    fn truncate_if_oversized_survives_a_multibyte_char_at_the_midpoint() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("multibyte.log");
        let content = format!("{}é\nlast one\n", "a".repeat(9));
        assert_eq!(content.len() / 2, 10, "midpoint must split the 2-byte char");
        assert!(!content.is_char_boundary(content.len() / 2));
        std::fs::write(&path, &content).unwrap();

        truncate_if_oversized(&path, 5);

        assert_eq!(std::fs::read(&path).unwrap(), b"last one\n");
    }

    #[test]
    fn truncate_if_oversized_handles_invalid_utf8() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("binary.log");
        let mut content = b"first \xff\xfe line\n".to_vec();
        content.extend_from_slice(b"second \xff line\nlast line\n");
        std::fs::write(&path, &content).unwrap();

        truncate_if_oversized(&path, 5);

        assert_eq!(std::fs::read(&path).unwrap(), b"last line\n");
    }

    #[test]
    fn truncate_if_oversized_leaves_small_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("small.log");
        std::fs::write(&path, "x".repeat(100)).unwrap();

        truncate_if_oversized(&path, 2000);

        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            100,
            "should be unchanged"
        );
    }

    #[test]
    fn truncate_if_oversized_noop_for_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("missing.log");
        truncate_if_oversized(&path, 2000);
    }
}
