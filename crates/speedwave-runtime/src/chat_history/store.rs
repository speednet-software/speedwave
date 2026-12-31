use super::HistoryError;

use serde::{Deserialize, Serialize};

use serde_json::Value;

use speedwave_harness_protocol::{HistoryBlock, HistoryMessage, HistoryRole};
use speedwave_llm_config::ConversationPair;

use std::io::{BufRead, BufReader, Read};

use std::path::{Path, PathBuf};

const FILE_EXTENSION: &str = "jsonl";

const LOCK_EXTENSION: &str = "lock";

const MAX_ID_LEN: usize = 128;

const HEADER_ALLOWANCE: usize = 4096;

const LABEL_MAX_CHARS: usize = 200;

pub(super) const TRUNCATION_MARK: &str = "... [truncated]";

const STRING_CAPS: [usize; 5] = [256 * 1024, 64 * 1024, 16 * 1024, 4 * 1024, 1024];

const LINE_KEY: &str = "line";

const META_LINE: &str = "meta";

const MESSAGE_LINE: &str = "message";

pub(super) const MAX_LINE_BYTES: usize = 1024 * 1024;

pub(super) const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Meta {
    pub(super) session_id: String,
    #[serde(default)]
    pub(super) harness: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::llm_selection::stored_pair",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) pair: Option<ConversationPair>,
    #[serde(default)]
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) preview: String,
    #[serde(default)]
    pub(super) message_count: usize,
    #[serde(default)]
    user_message_count: usize,
    #[serde(default)]
    pub(super) timestamp: Option<String>,
}

pub(super) struct Stored {
    pub(super) meta: Meta,
    pub(super) messages: Vec<HistoryMessage>,
    pub(super) exists: bool,
    pub(super) skipped_lines: usize,
}

pub(super) enum Change {
    Keep,
    Save,
    Remove,
}

#[derive(Clone)]
pub(super) struct Store {
    root: PathBuf,
    dir: PathBuf,
}

enum RawLine {
    Text(String),
    Skipped,
}

enum Parsed {
    Meta(Meta),
    Message(HistoryMessage),
}

impl Meta {
    pub(super) fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            harness: None,
            model: None,
            pair: None,
            title: None,
            preview: String::new(),
            message_count: 0,
            user_message_count: 0,
            timestamp: None,
        }
    }

    pub(super) fn is_listed(&self) -> bool {
        self.message_count > 0
            && !(self.user_message_count == 1 && crate::slash::is_bare_slash(&self.preview))
    }

    fn refresh(&mut self, messages: &[HistoryMessage]) {
        let counted: Vec<&HistoryMessage> = messages.iter().filter(|m| !is_marker(m)).collect();
        self.message_count = counted.len();
        self.user_message_count = counted
            .iter()
            .filter(|m| m.role == HistoryRole::User)
            .count();
        self.preview = counted
            .iter()
            .find(|m| m.role == HistoryRole::User)
            .map(|m| clip(&m.content))
            .unwrap_or_default();
        self.timestamp = messages.iter().rev().find_map(|m| m.timestamp.clone());
        if self.model.is_none() {
            self.model = messages.iter().rev().find_map(|m| m.model.clone());
        }
    }
}

pub(super) fn clip(text: &str) -> String {
    if text.chars().count() <= LABEL_MAX_CHARS {
        return text.to_string();
    }
    let head: String = text.chars().take(LABEL_MAX_CHARS).collect();
    format!("{head}...")
}

fn is_marker(message: &HistoryMessage) -> bool {
    matches!(
        message.blocks.as_deref(),
        Some([HistoryBlock::ControlChip { .. }]) | Some([HistoryBlock::TurnOrigin { .. }])
    )
}

impl Stored {
    fn absent(session_id: &str) -> Self {
        Self {
            meta: Meta::new(session_id),
            messages: Vec::new(),
            exists: false,
            skipped_lines: 0,
        }
    }

    fn render(&mut self) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(self.messages.len());
        let mut kept: Vec<HistoryMessage> = Vec::with_capacity(self.messages.len());
        for message in std::mem::take(&mut self.messages) {
            match bounded_line(&message) {
                Some(line) => {
                    lines.push(line);
                    kept.push(message);
                }
                None => log::warn!("dropped a chat history message that does not fit a line"),
            }
        }
        let mut total: usize = lines.iter().map(|l| l.len() + 1).sum();
        let mut first = 0;
        while total + HEADER_ALLOWANCE > MAX_FILE_BYTES && first < lines.len() {
            total -= lines[first].len() + 1;
            first += 1;
        }
        if first > 0 {
            log::warn!("chat history is over the size limit, dropped {first} oldest messages");
        }
        self.messages = kept.split_off(first);
        self.meta.refresh(&self.messages);
        let mut out = tagged(&self.meta, META_LINE).to_string();
        out.push('\n');
        for line in &lines[first..] {
            out.push_str(line);
            out.push('\n');
        }
        out
    }
}

fn bounded_line(message: &HistoryMessage) -> Option<String> {
    let mut value = tagged(message, MESSAGE_LINE);
    let mut line = value.to_string();
    for cap in STRING_CAPS {
        if line.len() > MAX_LINE_BYTES {
            shrink_strings(&mut value, cap);
            line = value.to_string();
        }
    }
    (line.len() <= MAX_LINE_BYTES).then_some(line)
}

fn tagged<T: Serialize>(value: &T, tag: &str) -> Value {
    let mut value = serde_json::to_value(value).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert(LINE_KEY.to_string(), Value::String(tag.to_string()));
    }
    value
}

fn shrink_strings(value: &mut Value, cap: usize) {
    match value {
        Value::String(text) if text.len() > cap => {
            let mut end = cap;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str(TRUNCATION_MARK);
        }
        Value::Array(items) => items.iter_mut().for_each(|v| shrink_strings(v, cap)),
        Value::Object(map) => map.values_mut().for_each(|v| shrink_strings(v, cap)),
        _ => {}
    }
}

impl Store {
    pub(super) fn new(data_dir: &Path, project: &str) -> Result<Self, HistoryError> {
        speedwave_fs::validate_project_name(project)
            .map_err(|e| HistoryError::InvalidProject(e.to_string()))?;
        let root = data_dir.join(crate::consts::CHAT_HISTORY_SUBDIR);
        let dir = root.join(project);
        Ok(Self { root, dir })
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        check_id(id).is_ok() && self.path(id).is_file()
    }

    pub(super) fn ids(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|entry| id_of(&entry.path()))
            .collect()
    }

    pub(super) fn header(&self, id: &str) -> Option<Meta> {
        let file = speedwave_fs::open_regular_file_no_follow(&self.path(id)).ok()?;
        let mut reader = BufReader::new(file);
        match next_line(&mut reader).ok()?? {
            RawLine::Text(text) => match parse_line(&text)? {
                Parsed::Meta(meta) if meta.session_id == id => Some(meta),
                _ => None,
            },
            RawLine::Skipped => None,
        }
    }

    pub(super) fn read(&self, id: &str) -> Result<Option<Stored>, HistoryError> {
        check_id(id)?;
        read_file(&self.path(id), id)
    }

    pub(super) fn update<T>(
        &self,
        id: &str,
        edit: impl FnOnce(&mut Stored) -> (Change, T),
    ) -> Result<T, HistoryError> {
        check_id(id)?;
        self.ensure_dir()?;
        let path = self.path(id);
        let outcome = speedwave_fs::with_file_lock_in(&self.lock_path(id), || {
            let mut stored = read_file(&path, id)?.unwrap_or_else(|| Stored::absent(id));
            let (change, out) = edit(&mut stored);
            match change {
                Change::Keep => Ok(()),
                Change::Save => speedwave_fs::write_restricted_file_atomic(&path, &stored.render()),
                Change::Remove => remove_if_present(&path),
            }?;
            Ok(out)
        });
        outcome.map_err(|e| {
            e.downcast::<HistoryError>()
                .unwrap_or_else(|other| HistoryError::Io(other.to_string()))
        })
    }

    pub(super) fn sweep_temp_files(&self) {
        speedwave_fs::sweep_stale_atomic_write_temp_files(&self.dir);
    }

    fn ensure_dir(&self) -> Result<(), HistoryError> {
        speedwave_fs::ensure_owner_only_dir(&self.root)
            .and_then(|()| speedwave_fs::ensure_owner_only_dir(&self.dir))
            .map_err(|e| HistoryError::Io(e.to_string()))
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.{FILE_EXTENSION}"))
    }

    fn lock_path(&self, id: &str) -> PathBuf {
        self.dir
            .join(format!("{id}.{FILE_EXTENSION}.{LOCK_EXTENSION}"))
    }
}

fn id_of(path: &Path) -> Option<String> {
    if path.extension()?.to_str()? != FILE_EXTENSION {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    check_id(stem).ok().map(|_| stem.to_string())
}

pub(super) fn check_id(id: &str) -> Result<(), HistoryError> {
    let fits = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !is_windows_device_name(id);
    if fits {
        Ok(())
    } else {
        Err(HistoryError::InvalidId)
    }
}

fn is_windows_device_name(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let numbered = |prefix: &str| {
        id.strip_prefix(prefix)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    matches!(id.as_str(), "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt")
}

fn remove_if_present(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(HistoryError::Io(e.to_string()).into()),
    }
}

fn read_file(path: &Path, id: &str) -> Result<Option<Stored>, HistoryError> {
    match speedwave_fs::open_regular_file_no_follow(path) {
        Ok(file) => read_open_file(file, id).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(HistoryError::Io(format!(
            "cannot open {}: {e}",
            path.display()
        ))),
    }
}

fn read_open_file(file: std::fs::File, id: &str) -> Result<Stored, HistoryError> {
    let limit = (MAX_FILE_BYTES + MAX_LINE_BYTES) as u64;
    let mut reader = BufReader::new(file.take(limit));
    let mut meta: Option<Meta> = None;
    let mut messages = Vec::new();
    let mut skipped_lines = 0;
    loop {
        match next_line(&mut reader) {
            Ok(None) => break,
            Ok(Some(RawLine::Text(text))) => match parse_line(&text) {
                Some(Parsed::Meta(found)) if meta.is_none() && found.session_id == id => {
                    meta = Some(found);
                }
                Some(Parsed::Message(message)) => messages.push(message),
                _ => skipped_lines += 1,
            },
            Ok(Some(RawLine::Skipped)) => skipped_lines += 1,
            Err(e) => {
                log::warn!("stopped reading a chat history file: {e}");
                skipped_lines += 1;
                break;
            }
        }
    }
    let meta = meta.unwrap_or_else(|| {
        let mut derived = Meta::new(id);
        derived.refresh(&messages);
        derived
    });
    Ok(Stored {
        meta,
        messages,
        exists: true,
        skipped_lines,
    })
}

fn parse_line(text: &str) -> Option<Parsed> {
    let mut value: Value = serde_json::from_str(text).ok()?;
    let tag = value.get(LINE_KEY)?.as_str()?.to_string();
    value.as_object_mut()?.remove(LINE_KEY);
    match tag.as_str() {
        META_LINE => serde_json::from_value(value).ok().map(Parsed::Meta),
        MESSAGE_LINE => serde_json::from_value(value).ok().map(Parsed::Message),
        _ => None,
    }
}

fn next_line(reader: &mut impl BufRead) -> std::io::Result<Option<RawLine>> {
    let mut buf = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', &mut buf)?;
    if read == 0 {
        Ok(None)
    } else {
        line_from(reader, buf).map(Some)
    }
}

fn line_from(reader: &mut impl BufRead, mut buf: Vec<u8>) -> std::io::Result<RawLine> {
    let terminated = buf.ends_with(b"\n");
    if !terminated && buf.len() > MAX_LINE_BYTES {
        discard_rest_of_line(reader)?;
        Ok(RawLine::Skipped)
    } else {
        if terminated {
            buf.pop();
        }
        if buf.ends_with(b"\r") {
            buf.pop();
        }
        Ok(match String::from_utf8(buf) {
            Ok(text) => RawLine::Text(text),
            Err(_) => RawLine::Skipped,
        })
    }
}

fn discard_rest_of_line(reader: &mut impl BufRead) -> std::io::Result<()> {
    let mut done = false;
    while !done {
        let chunk = reader.fill_buf()?;
        let newline = chunk.iter().position(|&b| b == b'\n');
        let used = newline.map_or(chunk.len(), |at| at + 1);
        reader.consume(used);
        done = newline.is_some() || used == 0;
    }
    Ok(())
}
