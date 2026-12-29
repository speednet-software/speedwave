use std::path::{Path, PathBuf};

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const MIN_HELD_START_BYTES: usize = 3;
const MIN_HELD_END_BYTES: usize = 1;
const MIN_UNMARKED_BYTES: usize = 2;
const FILE_URL_PREFIX: &str = "file://";
const FILE_URL_LOCAL_HOST: &str = "localhost";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    Unix,
    Windows,
}

impl Dialect {
    pub(crate) const NATIVE: Dialect = if cfg!(windows) {
        Dialect::Windows
    } else {
        Dialect::Unix
    };
}

pub(crate) struct Imported {
    pub(crate) container_path: String,
    pub(crate) bytes: u64,
}

pub(crate) trait DropStore {
    fn holds_file(&self, path: &Path) -> bool;
    fn import(&mut self, source: &Path) -> Option<Imported>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Copied { files: usize, bytes: u64 },
    CopyFailed,
}

impl Event {
    pub(crate) fn line(&self) -> String {
        match self {
            Self::Copied { files, bytes } => {
                format!("pasted files copied: count={files} bytes={bytes}")
            }
            Self::CopyFailed => "pasted file copy failed".to_string(),
        }
    }

    fn of_import(imported: Option<&[Imported]>) -> Self {
        match imported {
            Some(files) => Self::Copied {
                files: files.len(),
                bytes: files.iter().map(|file| file.bytes).sum(),
            },
            None => Self::CopyFailed,
        }
    }
}

#[derive(Default)]
pub(crate) struct Fed {
    pub(crate) output: Vec<u8>,
    pub(crate) events: Vec<Event>,
}

pub(crate) struct InputFilter {
    dialect: Dialect,
    pending: Vec<u8>,
    paste: Option<Vec<u8>>,
    whole_read: bool,
}

impl InputFilter {
    pub(crate) fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            pending: Vec::new(),
            paste: None,
            whole_read: false,
        }
    }

    pub(crate) fn feed(&mut self, data: &[u8], store: &mut impl DropStore) -> Fed {
        self.whole_read = self.pending.is_empty() && self.paste.is_none();
        self.pending.extend_from_slice(data);
        let mut fed = Fed::default();
        while self.advance(store, &mut fed) {}
        fed
    }

    fn advance(&mut self, store: &mut impl DropStore, fed: &mut Fed) -> bool {
        match self.paste {
            None => self.advance_outside(store, fed),
            Some(_) => self.advance_inside(store, fed),
        }
    }

    fn advance_outside(&mut self, store: &mut impl DropStore, fed: &mut Fed) -> bool {
        let start = find(&self.pending, PASTE_START);
        match start {
            Some(at) => self.enter_paste(at, fed),
            None => self.flush_unmarked(store, fed),
        }
        start.is_some()
    }

    fn enter_paste(&mut self, start: usize, fed: &mut Fed) {
        fed.output.extend_from_slice(&self.pending[..start]);
        self.pending.drain(..start + PASTE_START.len());
        self.paste = Some(Vec::new());
        self.whole_read = false;
    }

    fn flush_unmarked(&mut self, store: &mut impl DropStore, fed: &mut Fed) {
        let held = held_marker_len(&self.pending, PASTE_START, MIN_HELD_START_BYTES);
        let emit: Vec<u8> = self.pending.drain(..self.pending.len() - held).collect();
        let rewritten = if self.whole_read && held == 0 && looks_like_paths(&emit, self.dialect) {
            self.rewrite(&emit, store, fed)
        } else {
            None
        };
        fed.output
            .extend_from_slice(rewritten.as_deref().map_or(emit.as_slice(), str::as_bytes));
    }

    fn advance_inside(&mut self, store: &mut impl DropStore, fed: &mut Fed) -> bool {
        let end = find(&self.pending, PASTE_END);
        match end {
            Some(at) => self.leave_paste(at, store, fed),
            None => self.hold_paste_bytes(),
        }
        end.is_some()
    }

    fn leave_paste(&mut self, end: usize, store: &mut impl DropStore, fed: &mut Fed) {
        let mut body = self.paste.take().unwrap_or_default();
        body.extend_from_slice(&self.pending[..end]);
        self.pending.drain(..end + PASTE_END.len());
        let rewritten = self.rewrite(&body, store, fed);
        fed.output.extend_from_slice(PASTE_START);
        fed.output
            .extend_from_slice(rewritten.as_deref().map_or(body.as_slice(), str::as_bytes));
        fed.output.extend_from_slice(PASTE_END);
    }

    fn hold_paste_bytes(&mut self) {
        let held = held_marker_len(&self.pending, PASTE_END, MIN_HELD_END_BYTES);
        let moved: Vec<u8> = self.pending.drain(..self.pending.len() - held).collect();
        if let Some(paste) = self.paste.as_mut() {
            paste.extend_from_slice(&moved);
        }
    }

    fn rewrite(&self, body: &[u8], store: &mut impl DropStore, fed: &mut Fed) -> Option<String> {
        let text = std::str::from_utf8(body).ok()?;
        let sources = existing_files(text.trim(), self.dialect, store)?;
        let imported = import_all(&sources, store);
        fed.events.push(Event::of_import(imported.as_deref()));
        imported.map(|files| replace_paths(text, &files))
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn held_marker_len(data: &[u8], marker: &[u8], min: usize) -> usize {
    (min..marker.len())
        .rev()
        .find(|&len| data.len() >= len && data[data.len() - len..] == marker[..len])
        .unwrap_or(0)
}

fn looks_like_paths(data: &[u8], dialect: Dialect) -> bool {
    let first = data.iter().position(|b| !b.is_ascii_whitespace());
    let long_enough = data.len() >= MIN_UNMARKED_BYTES;
    let printable = data.iter().all(|&b| b >= 0x20 && b != 0x7f);
    let starts_like_path = first.is_some_and(|at| match data[at] {
        b'/' | b'\'' | b'"' => true,
        letter => {
            dialect == Dialect::Windows
                && letter.is_ascii_alphabetic()
                && data.get(at + 1) == Some(&b':')
        }
    });
    long_enough && printable && starts_like_path
}

fn existing_files(trimmed: &str, dialect: Dialect, store: &impl DropStore) -> Option<Vec<PathBuf>> {
    let tokens = Some(trimmed)
        .filter(|text| is_plain_list(text, dialect))
        .and_then(|text| split_tokens(text, dialect))
        .filter(|tokens| !tokens.is_empty())?;
    let paths: Vec<PathBuf> = tokens
        .iter()
        .map(|token| token_path(token, dialect))
        .collect();
    paths
        .iter()
        .all(|path| store.holds_file(path))
        .then_some(paths)
}

fn is_plain_list(text: &str, dialect: Dialect) -> bool {
    let single_spaced = text.chars().all(|c| c == ' ' || !c.is_whitespace());
    let has_comment = dialect == Dialect::Unix && text.split(' ').any(|word| word.starts_with('#'));
    single_spaced && !has_comment
}

fn import_all(sources: &[PathBuf], store: &mut impl DropStore) -> Option<Vec<Imported>> {
    sources.iter().map(|source| store.import(source)).collect()
}

fn replace_paths(text: &str, files: &[Imported]) -> String {
    let lead = &text[..text.len() - text.trim_start().len()];
    let tail = &text[text.trim_end().len()..];
    let paths: Vec<&str> = files.iter().map(|f| f.container_path.as_str()).collect();
    format!("{lead}{}{tail}", paths.join(" "))
}

fn split_tokens(text: &str, dialect: Dialect) -> Option<Vec<String>> {
    match dialect {
        Dialect::Unix => shlex::split(text),
        Dialect::Windows => split_windows(text),
    }
}

fn split_windows(text: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    (!quoted).then_some(tokens)
}

fn token_path(token: &str, dialect: Dialect) -> PathBuf {
    let text = match token.strip_prefix(FILE_URL_PREFIX) {
        Some(rest) => url_path(&percent_decode(without_local_host(rest)), dialect),
        None => token.to_string(),
    };
    PathBuf::from(text)
}

fn without_local_host(rest: &str) -> &str {
    let host_len = FILE_URL_LOCAL_HOST.len();
    let local = rest.len() > host_len
        && rest.as_bytes()[host_len] == b'/'
        && rest[..host_len].eq_ignore_ascii_case(FILE_URL_LOCAL_HOST);
    if local {
        &rest[host_len..]
    } else {
        rest
    }
}

fn url_path(decoded: &str, dialect: Dialect) -> String {
    let drive = decoded.strip_prefix('/').filter(|rest| {
        let bytes = rest.as_bytes();
        bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
    });
    match (dialect, drive) {
        (Dialect::Windows, Some(rest)) => rest.to_string(),
        _ => decoded.to_string(),
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let decoded = hex_byte(bytes, at);
        out.push(decoded.unwrap_or(bytes[at]));
        at += if decoded.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_byte(bytes: &[u8], at: usize) -> Option<u8> {
    let escape = bytes.get(at..at + 3).filter(|chunk| chunk[0] == b'%')?;
    let digits = [escape[1], escape[2]].map(|digit| char::from(digit).to_digit(16));
    match digits {
        [Some(high), Some(low)] => u8::try_from(high * 16 + low).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    const MOUNT: &str = "/workspace/.speedwave/pastes";

    #[derive(Default)]
    struct FakeStore {
        files: HashSet<PathBuf>,
        imported: Vec<PathBuf>,
        failing: bool,
    }

    impl FakeStore {
        fn with(paths: &[&str]) -> Self {
            Self {
                files: paths.iter().map(PathBuf::from).collect(),
                ..Self::default()
            }
        }
    }

    impl DropStore for FakeStore {
        fn holds_file(&self, path: &Path) -> bool {
            self.files.contains(path)
        }

        fn import(&mut self, source: &Path) -> Option<Imported> {
            let number = self.imported.len() + 1;
            self.imported.push(source.to_path_buf());
            (!self.failing).then(|| Imported {
                container_path: format!("{MOUNT}/{number}"),
                bytes: 10 * number as u64,
            })
        }
    }

    fn bracketed(body: &str) -> Vec<u8> {
        [START, body.as_bytes(), END].concat()
    }

    fn feed_all(dialect: Dialect, store: &mut FakeStore, reads: &[&[u8]]) -> (Vec<u8>, Vec<Event>) {
        let mut filter = InputFilter::new(dialect);
        let mut output = Vec::new();
        let mut events = Vec::new();
        for read in reads {
            let fed = filter.feed(read, store);
            output.extend(fed.output);
            events.extend(fed.events);
        }
        (output, events)
    }

    fn unix(store: &mut FakeStore, reads: &[&[u8]]) -> (Vec<u8>, Vec<Event>) {
        feed_all(Dialect::Unix, store, reads)
    }

    #[test]
    fn a_bracketed_path_with_an_escaped_space_and_a_trailing_space_is_replaced() {
        let mut store = FakeStore::with(&["/Users/a/My File.png"]);

        let (out, events) = unix(&mut store, &[&bracketed(r"/Users/a/My\ File.png ")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1 ")));
        assert_eq!(
            events,
            vec![Event::Copied {
                files: 1,
                bytes: 10
            }]
        );
    }

    #[test]
    fn leading_and_trailing_whitespace_of_the_paste_is_kept() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("  /tmp/a.png\n")]);

        assert_eq!(out, bracketed(&format!("  {MOUNT}/1\n")));
    }

    #[test]
    fn a_single_quoted_path_is_replaced() {
        let mut store = FakeStore::with(&["/Users/a/My File.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("'/Users/a/My File.png'")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1")));
    }

    #[test]
    fn a_name_with_parentheses_is_replaced() {
        let mut store = FakeStore::with(&["/Users/a/shot (1).png"]);

        let (out, _) = unix(&mut store, &[&bracketed(r"/Users/a/shot\ \(1\).png ")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1 ")));
    }

    #[test]
    fn two_files_are_both_replaced_and_counted_together() {
        let mut store = FakeStore::with(&["/tmp/a.png", "/tmp/b b.pdf"]);

        let (out, events) = unix(&mut store, &[&bracketed(r"/tmp/a.png /tmp/b\ b.pdf ")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1 {MOUNT}/2 ")));
        assert_eq!(
            events,
            vec![Event::Copied {
                files: 2,
                bytes: 30
            }]
        );
    }

    #[test]
    fn plain_text_passes_through_unchanged() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);

        let (out, events) = unix(&mut store, &[&bracketed("hello world\nsecond line")]);

        assert_eq!(out, bracketed("hello world\nsecond line"));
        assert!(events.is_empty());
        assert!(store.imported.is_empty());
    }

    #[test]
    fn a_path_to_a_missing_file_passes_through_unchanged() {
        let mut store = FakeStore::with(&[]);

        let (out, events) = unix(&mut store, &[&bracketed("/tmp/missing.png ")]);

        assert_eq!(out, bracketed("/tmp/missing.png "));
        assert!(events.is_empty());
    }

    #[test]
    fn one_missing_file_among_several_leaves_the_whole_paste_and_copies_nothing() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("/tmp/a.png /tmp/missing.png")]);

        assert_eq!(out, bracketed("/tmp/a.png /tmp/missing.png"));
        assert!(store.imported.is_empty());
    }

    #[test]
    fn a_failed_copy_passes_the_paste_through_and_reports_the_failure() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);
        store.failing = true;

        let (out, events) = unix(&mut store, &[&bracketed("/tmp/a.png")]);

        assert_eq!(out, bracketed("/tmp/a.png"));
        assert_eq!(events, vec![Event::CopyFailed]);
    }

    #[test]
    fn a_paste_that_is_not_utf8_passes_through_unchanged() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);
        let raw = [START, &[0xff, 0xfe, b'/'][..], END].concat();

        let (out, _) = unix(&mut store, &[&raw]);

        assert_eq!(out, raw);
    }

    #[test]
    fn an_unbalanced_quote_passes_through_unchanged() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("'/tmp/a.png")]);

        assert_eq!(out, bracketed("'/tmp/a.png"));
    }

    #[test]
    fn a_file_url_is_decoded_and_replaced() {
        let mut store = FakeStore::with(&["/Users/a/My File.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("file:///Users/a/My%20File.png")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1")));
    }

    #[test]
    fn a_file_url_with_the_local_host_is_decoded_and_replaced() {
        let mut store = FakeStore::with(&["/Users/a/b.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("file://localhost/Users/a/b.png")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1")));
    }

    #[test]
    fn a_file_url_with_another_host_passes_through_unchanged() {
        let mut store = FakeStore::with(&["/Users/a/b.png"]);
        let paste = bracketed("file://nas/Users/a/b.png");

        let (out, _) = unix(&mut store, &[&paste]);

        assert_eq!(out, paste);
    }

    #[test]
    fn a_comment_after_the_path_leaves_the_paste_unchanged() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);
        let paste = bracketed("/tmp/a.png # note");

        let (out, events) = unix(&mut store, &[&paste]);

        assert_eq!(out, paste);
        assert!(events.is_empty());
    }

    #[test]
    fn paths_on_separate_lines_leave_the_paste_unchanged() {
        let mut store = FakeStore::with(&["/tmp/a.png", "/tmp/b.png"]);
        let paste = bracketed("/tmp/a.png\n/tmp/b.png\n");

        let (out, events) = unix(&mut store, &[&paste]);

        assert_eq!(out, paste);
        assert!(events.is_empty());
    }

    #[test]
    fn a_hash_inside_a_word_is_not_a_comment() {
        let mut store = FakeStore::with(&["/tmp/a#1.png"]);

        let (out, _) = unix(&mut store, &[&bracketed("/tmp/a#1.png")]);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1")));
    }

    #[test]
    fn markers_split_between_reads_are_still_recognised_at_every_cut() {
        let stream = [b"ab".as_slice(), START, b"/tmp/a.png ", END, b"cd"].concat();
        let start_at = 2;
        let unheld = start_at + 1..start_at + MIN_HELD_START_BYTES;
        for cut in (1..stream.len()).filter(|cut| !unheld.contains(cut)) {
            let mut store = FakeStore::with(&["/tmp/a.png"]);

            let (out, _) = unix(&mut store, &[&stream[..cut], &stream[cut..]]);

            let expected = [b"ab".as_slice(), &bracketed(&format!("{MOUNT}/1 ")), b"cd"].concat();
            assert_eq!(out, expected, "cut at {cut}");
        }
    }

    #[test]
    fn a_paste_delivered_in_three_byte_reads_is_replaced() {
        let stream = bracketed("/tmp/a.png ");
        let reads: Vec<&[u8]> = stream.chunks(3).collect();
        let mut store = FakeStore::with(&["/tmp/a.png"]);

        let (out, _) = unix(&mut store, &reads);

        assert_eq!(out, bracketed(&format!("{MOUNT}/1 ")));
    }

    #[test]
    fn a_single_escape_is_forwarded_at_once() {
        let mut store = FakeStore::default();
        let mut filter = InputFilter::new(Dialect::Unix);

        assert_eq!(filter.feed(b"\x1b", &mut store).output, b"\x1b");
        assert_eq!(filter.feed(b"\x1b[", &mut store).output, b"\x1b[");
        assert_eq!(filter.feed(b"\x1b[A", &mut store).output, b"\x1b[A");
    }

    #[test]
    fn only_an_unfinished_start_marker_of_three_bytes_or_more_is_held() {
        let mut store = FakeStore::default();
        let mut filter = InputFilter::new(Dialect::Unix);

        assert!(filter.feed(b"\x1b[2", &mut store).output.is_empty());
        assert_eq!(filter.feed(b"x", &mut store).output, b"\x1b[2x");
    }

    #[test]
    fn keys_and_text_outside_a_paste_pass_through_unchanged() {
        let mut store = FakeStore::with(&["/"]);

        let (out, events) = unix(&mut store, &[b"a", b"/", b"\r", b"\x03", b"hello"]);

        assert_eq!(out, b"a/\r\x03hello");
        assert!(events.is_empty());
    }

    #[test]
    fn an_unmarked_read_that_is_a_path_is_replaced() {
        let mut store = FakeStore::with(&["/Users/a/My File.png"]);

        let (out, _) = unix(&mut store, &[br"/Users/a/My\ File.png "]);

        assert_eq!(out, format!("{MOUNT}/1 ").into_bytes());
    }

    #[test]
    fn an_unmarked_read_with_a_control_byte_is_not_copied() {
        let mut store = FakeStore::with(&["/tmp/a.png"]);

        let (out, _) = unix(&mut store, &[b"/tmp/a.png\r"]);

        assert_eq!(out, b"/tmp/a.png\r");
        assert!(store.imported.is_empty());
    }

    #[test]
    fn a_single_typed_character_is_never_copied() {
        let mut store = FakeStore::with(&["/"]);

        let (out, _) = unix(&mut store, &[b"/"]);

        assert_eq!(out, b"/");
        assert!(store.imported.is_empty());
    }

    #[test]
    fn text_after_a_paste_in_the_same_read_is_not_treated_as_a_drop() {
        let mut store = FakeStore::with(&["/tmp/b.png"]);
        let stream = [bracketed("x").as_slice(), b"/tmp/b.png"].concat();

        let (out, _) = unix(&mut store, &[&stream]);

        assert_eq!(out, stream);
        assert!(store.imported.is_empty());
    }

    #[test]
    fn a_windows_path_in_double_quotes_is_replaced() {
        let mut store = FakeStore::with(&[r"C:\Users\a\My File.png"]);

        let (out, _) = feed_all(
            Dialect::Windows,
            &mut store,
            &[&bracketed(r#""C:\Users\a\My File.png""#)],
        );

        assert_eq!(out, bracketed(&format!("{MOUNT}/1")));
    }

    #[test]
    fn two_quoted_windows_paths_are_both_replaced() {
        let mut store = FakeStore::with(&[r"C:\a b\x.png", r"D:\y.txt"]);

        let (out, _) = feed_all(
            Dialect::Windows,
            &mut store,
            &[&bracketed(r#""C:\a b\x.png" "D:\y.txt""#)],
        );

        assert_eq!(out, bracketed(&format!("{MOUNT}/1 {MOUNT}/2")));
    }

    #[test]
    fn an_unclosed_windows_quote_passes_through_unchanged() {
        let mut store = FakeStore::with(&[r"C:\Users\a\x.png"]);

        let (out, _) = feed_all(
            Dialect::Windows,
            &mut store,
            &[&bracketed(r#""C:\Users\a\x.png"#)],
        );

        assert_eq!(out, bracketed(r#""C:\Users\a\x.png"#));
    }

    #[test]
    fn a_windows_file_url_drops_the_slash_before_the_drive() {
        let mut store = FakeStore::with(&[r"C:/Users/a/x y.png"]);

        let (out, _) = feed_all(
            Dialect::Windows,
            &mut store,
            &[&bracketed("file:///C:/Users/a/x%20y.png")],
        );

        assert_eq!(out, bracketed(&format!("{MOUNT}/1")));
    }

    #[test]
    fn an_unmarked_windows_drive_path_is_a_candidate_only_on_windows() {
        let mut windows_store = FakeStore::with(&[r"C:\x.png"]);
        let mut unix_store = FakeStore::with(&[r"C:\x.png"]);

        let (windows_out, _) = feed_all(Dialect::Windows, &mut windows_store, &[br"C:\x.png "]);
        let (unix_out, _) = feed_all(Dialect::Unix, &mut unix_store, &[br"C:\x.png "]);

        assert_eq!(windows_out, format!("{MOUNT}/1 ").into_bytes());
        assert_eq!(unix_out, br"C:\x.png ");
    }

    #[test]
    fn a_truncated_percent_escape_is_kept_as_text() {
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("a%zzb%41"), "a%zzbA");
        assert_eq!(percent_decode("%e2%82%ac"), "\u{20ac}");
        assert_eq!(percent_decode("a%+1b%-1"), "a%+1b%-1");
    }
}
