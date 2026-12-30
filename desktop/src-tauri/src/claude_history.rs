use std::fs;

use std::io::{BufRead, BufReader};

use std::path::{Path, PathBuf};

use crate::history::ConversationSummary;

use serde::Deserialize;

use speedwave_runtime::api::consts;

use speedwave_runtime::api::harness::{
    claude_code_sessions_dir, summarize_transcript_head, TranscriptHead,
};

use speedwave_runtime::api::harness_session::{self, TurnUsage};

const MAX_SCAN_LINES: usize = 50;

const MAX_HEAD_LINE_BYTES: usize = 1024 * 1024;

const TAIL_READ_BYTES: u64 = 64 * 1024;

const LABEL_MAX_CHARS: usize = 200;

const LAST_SESSION_MODEL_SCAN_CAP: usize = 20;

const COST_STATE_LINE: &str = "cost-state";

const MAX_RESTORED_COST_USD: f64 = 1e9;

const RESUME_SCAN_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct SessionTitles {
    custom: Option<String>,
    ai: Option<String>,
    malformed: bool,
}

struct TailScan {
    timestamp: Option<String>,
    titles: SessionTitles,
}

struct SessionScan {
    titles: SessionTitles,
    head_saw_whole_file: bool,
    tail_timestamp: Option<String>,
}

enum HeadLine {
    Text(String),
    TooLong,
    End,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResumeSnapshot {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_cost: Option<f64>,
    pub model: Option<String>,
    pub context_usage: Option<TurnUsage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CostState {
    session_id: String,
    #[serde(rename = "totalCostUSD")]
    total_cost_usd: f64,
    #[serde(rename = "totalAPIDuration")]
    total_api_duration: f64,
    #[serde(rename = "totalAPIDurationWithoutRetries")]
    total_api_duration_without_retries: f64,
    total_tool_duration: f64,
    total_lines_added: f64,
    total_lines_removed: f64,
    total_duration: f64,
    start_time: f64,
    model_usage: std::collections::BTreeMap<String, CostStateModelUsage>,
    #[serde(
        rename = "hasUnknownModelCost",
        default,
        deserialize_with = "zod_optional_not_nullable"
    )]
    _has_unknown_model_cost: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CostStateModelUsage {
    input_tokens: f64,
    output_tokens: f64,
    #[serde(default, deserialize_with = "zod_optional_not_nullable")]
    thinking_tokens: Option<f64>,
    cache_read_input_tokens: f64,
    cache_creation_input_tokens: f64,
    web_search_requests: f64,
    #[serde(rename = "costUSD")]
    cost_usd: f64,
}

impl SessionTitles {
    fn record(&mut self, line: &str) {
        if !line.contains("-title") {
            return;
        }
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        let target = match parsed["type"].as_str() {
            Some("custom-title") => Some((&mut self.custom, "customTitle")),
            Some("ai-title") => Some((&mut self.ai, "aiTitle")),
            _ => None,
        };
        if let Some((slot, key)) = target {
            match parsed[key].as_str() {
                Some(title) => *slot = Some(title.to_string()),
                None => self.malformed = true,
            }
        }
    }

    fn latest_over(self, earlier: SessionTitles) -> SessionTitles {
        SessionTitles {
            custom: self.custom.or(earlier.custom),
            ai: self.ai.or(earlier.ai),
            malformed: self.malformed || earlier.malformed,
        }
    }

    fn label(self) -> Option<String> {
        [self.custom, self.ai]
            .into_iter()
            .flatten()
            .map(|title| title.trim().to_string())
            .find(|title| !title.is_empty())
            .map(|title| truncate_preview(&title, LABEL_MAX_CHARS))
    }
}

impl ResumeSnapshot {
    pub(crate) fn usage(&self) -> TurnUsage {
        TurnUsage {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
        }
    }

    pub(crate) fn for_harness(&self) -> harness_session::ResumeSnapshot {
        harness_session::ResumeSnapshot {
            usage: self.usage(),
            total_cost: self.total_cost,
            model: self.model.clone(),
            context_usage: self.context_usage,
        }
    }

    fn with_usage(usage: TurnUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            ..Self::default()
        }
    }
}

impl CostState {
    fn restores(&self, session_id: &str) -> bool {
        self.session_id == session_id
            && self.total_cost_usd <= MAX_RESTORED_COST_USD
            && [
                self.total_cost_usd,
                self.total_api_duration,
                self.total_api_duration_without_retries,
                self.total_tool_duration,
                self.total_lines_added,
                self.total_lines_removed,
                self.total_duration,
                self.start_time,
            ]
            .into_iter()
            .all(is_count)
            && self
                .model_usage
                .iter()
                .all(|(model, usage)| is_model_usage_key(model) && usage.is_valid())
    }

    fn usage(&self) -> TurnUsage {
        let total = |count: fn(&CostStateModelUsage) -> f64| -> u64 {
            self.model_usage.values().map(count).sum::<f64>().round() as u64
        };
        TurnUsage {
            input_tokens: total(|u| u.input_tokens),
            output_tokens: total(|u| u.output_tokens),
            cache_read_tokens: total(|u| u.cache_read_input_tokens),
            cache_write_tokens: total(|u| u.cache_creation_input_tokens),
        }
    }

    fn dominant_model(&self) -> Option<&str> {
        self.model_usage
            .iter()
            .max_by(|(_, a), (_, b)| a.output_tokens.total_cmp(&b.output_tokens))
            .map(|(model, _)| model.as_str())
    }
}

impl CostStateModelUsage {
    fn is_valid(&self) -> bool {
        [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_input_tokens,
            self.cache_creation_input_tokens,
            self.web_search_requests,
            self.cost_usd,
        ]
        .into_iter()
        .chain(self.thinking_tokens)
        .all(is_count)
    }
}

pub fn list_conversations(project: &str) -> anyhow::Result<Vec<ConversationSummary>> {
    list_conversations_impl(consts::data_dir(), project)
}

pub(crate) fn list_conversations_impl(
    data_dir: &Path,
    project: &str,
) -> anyhow::Result<Vec<ConversationSummary>> {
    let dir = claude_code_sessions_dir(data_dir, project);
    if dir.is_dir() {
        summarize_sessions(&dir)
    } else {
        Ok(Vec::new())
    }
}

pub(crate) fn read_session_title(
    project: &str,
    session_id: &str,
) -> std::io::Result<Option<String>> {
    read_session_title_impl(consts::data_dir(), project, session_id)
}

pub fn get_project_memory(project: &str) -> anyhow::Result<String> {
    get_project_memory_impl(consts::data_dir(), project)
}

pub(crate) fn delete_conversation_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<()> {
    checked_session_id(session_id)?;
    let path = claude_code_sessions_dir(data_dir, project).join(format!("{session_id}.jsonl"));
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("cannot delete session {session_id}: {e}")),
    }
}

pub fn compute_resume_snapshot(project: &str, session_id: &str) -> anyhow::Result<ResumeSnapshot> {
    compute_resume_snapshot_impl(consts::data_dir(), project, session_id)
}

pub(crate) fn last_session_model_impl(
    data_dir: &Path,
    project: &str,
    accept: impl Fn(&str) -> bool,
) -> Option<String> {
    let dir = claude_code_sessions_dir(data_dir, project);
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .map(|e| {
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (modified, e.path())
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    entries
        .into_iter()
        .take(LAST_SESSION_MODEL_SCAN_CAP)
        .find_map(|(_, path)| session_start_model(&path).filter(|m| accept(m)))
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let end: String = s.chars().take(max_chars).collect();
        format!("{end}...")
    }
}

fn summarize_sessions(dir: &Path) -> anyhow::Result<Vec<ConversationSummary>> {
    let entries =
        fs::read_dir(dir).map_err(|e| anyhow::anyhow!("cannot read sessions dir: {e}"))?;
    let found: Vec<(ConversationSummary, bool)> = entries.filter_map(session_summary).collect();
    let malformed_title_sessions = found.iter().filter(|(_, malformed)| *malformed).count();
    let mut summaries: Vec<ConversationSummary> =
        found.into_iter().map(|(summary, _)| summary).collect();

    if malformed_title_sessions > 0 {
        log::warn!(
            "{malformed_title_sessions} sessions in {} carry a custom-title or ai-title line without a string title; the history labels them by their first user message",
            dir.display()
        );
    }

    summaries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));

    if dir.is_dir() && summaries.is_empty() {
        log::debug!(
            "sessions dir '{}' exists but contains no sessions",
            dir.display()
        );
    }

    Ok(summaries)
}

fn session_summary(entry: std::io::Result<fs::DirEntry>) -> Option<(ConversationSummary, bool)> {
    let path = entry
        .map_err(|e| log::debug!("skipping unreadable dir entry: {e}"))
        .ok()?
        .path();
    let session_id = Some(&path)
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .filter(|id| checked_session_id(id).is_ok())?
        .to_string();

    let mut head_lines: Vec<String> = Vec::new();
    let scan = scan_head_and_tail(&path, |line| head_lines.push(line.to_string()))
        .map_err(|e| log::debug!("cannot read session file {}: {e}", path.display()))
        .ok()?;
    let TranscriptHead {
        last_timestamp: head_timestamp,
        first_user_text,
        message_count,
        user_message_count,
    } = summarize_transcript_head(head_lines.iter().map(String::as_str));
    let preview = truncate_preview(&first_user_text, LABEL_MAX_CHARS);
    let last_timestamp = scan.tail_timestamp.or(head_timestamp);
    let titles = scan.titles;
    let malformed = titles.malformed;
    let bare_slash_only = scan.head_saw_whole_file
        && user_message_count == 1
        && speedwave_runtime::api::slash::is_bare_slash(&preview);

    (message_count != 0 && !bare_slash_only).then(|| {
        (
            ConversationSummary {
                session_id,
                timestamp: last_timestamp,
                title: titles.label(),
                preview,
                message_count,
            },
            malformed,
        )
    })
}

fn read_session_title_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> std::io::Result<Option<String>> {
    if checked_session_id(session_id).is_err() {
        return Ok(None);
    }
    let path = claude_code_sessions_dir(data_dir, project).join(format!("{session_id}.jsonl"));
    match scan_head_and_tail(&path, |_| {}) {
        Ok(scan) => Ok(scan.titles.label()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => {
            log::debug!("cannot read the title of {}: {e}", path.display());
            Err(e)
        }
    }
}

fn scan_head_and_tail(
    path: &Path,
    mut on_head_line: impl FnMut(&str),
) -> std::io::Result<SessionScan> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut titles = SessionTitles::default();
    let mut scanned_lines: usize = 0;
    let mut head_read_failed = false;
    while scanned_lines < MAX_SCAN_LINES {
        match read_head_line(&mut reader) {
            Ok(HeadLine::Text(line)) => {
                titles.record(&line);
                on_head_line(&line);
            }
            Ok(HeadLine::TooLong) => head_read_failed = true,
            Ok(HeadLine::End) => break,
            Err(e) => {
                log::debug!(
                    "stopped reading session file {} at line {}: {e}",
                    path.display(),
                    scanned_lines + 1
                );
                head_read_failed = true;
                break;
            }
        }
        scanned_lines += 1;
    }
    let head_saw_whole_file = !head_read_failed && scanned_lines < MAX_SCAN_LINES;
    let mut tail_timestamp = None;
    if !head_saw_whole_file {
        match scan_tail(path) {
            Ok(tail) => {
                tail_timestamp = tail.timestamp;
                titles = tail.titles.latest_over(titles);
            }
            Err(e) => log::debug!(
                "cannot read the end of session file {}: {e}",
                path.display()
            ),
        }
    }
    Ok(SessionScan {
        titles,
        head_saw_whole_file,
        tail_timestamp,
    })
}

fn scan_tail(path: &Path) -> std::io::Result<TailScan> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_READ_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let tail = String::from_utf8_lossy(&buf);
    let scan_from = if start > 0 { 1 } else { 0 };
    let lines: Vec<&str> = tail.lines().skip(scan_from).collect();
    let mut titles = SessionTitles::default();
    for line in &lines {
        titles.record(line);
    }
    let timestamp = lines.iter().rev().find_map(|line| {
        serde_json::from_str::<serde_json::Value>(line)
            .ok()?
            .get("timestamp")?
            .as_str()
            .map(String::from)
    });
    Ok(TailScan { timestamp, titles })
}

fn read_head_line(reader: &mut impl BufRead) -> std::io::Result<HeadLine> {
    use std::io::Read;
    let mut buf = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_HEAD_LINE_BYTES as u64 + 1)
        .read_until(b'\n', &mut buf)?;
    let terminated = buf.ends_with(b"\n");
    let line = if read == 0 {
        HeadLine::End
    } else if !terminated && buf.len() > MAX_HEAD_LINE_BYTES {
        discard_rest_of_line(reader)?;
        HeadLine::TooLong
    } else {
        if terminated {
            buf.pop();
            if buf.ends_with(b"\r") {
                buf.pop();
            }
        }
        let text = String::from_utf8(buf)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        HeadLine::Text(text)
    };
    Ok(line)
}

fn discard_rest_of_line(reader: &mut impl BufRead) -> std::io::Result<()> {
    loop {
        let chunk = reader.fill_buf()?;
        let newline = chunk.iter().position(|&b| b == b'\n');
        let used = newline.map_or(chunk.len(), |at| at + 1);
        reader.consume(used);
        if newline.is_some() || used == 0 {
            break;
        }
    }
    Ok(())
}

fn get_project_memory_impl(data_dir: &Path, project: &str) -> anyhow::Result<String> {
    let path = claude_code_sessions_dir(data_dir, project)
        .join("memory")
        .join("MEMORY.md");
    match fs::read_to_string(&path) {
        Ok(content) => Ok(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(anyhow::anyhow!("cannot read project memory: {e}")),
    }
}

fn session_start_model(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    BufReader::new(file)
        .lines()
        .take(10_000)
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(&line).ok())
        .find_map(|parsed| start_model_of(&parsed))
}

fn start_model_of(parsed: &serde_json::Value) -> Option<String> {
    let model = match parsed["type"].as_str().unwrap_or("") {
        "system" if parsed["subtype"].as_str() == Some("init") => parsed["model"].as_str(),
        "assistant" => parsed["message"]["model"].as_str(),
        _ => None,
    };
    model
        .filter(|m| !m.is_empty() && *m != crate::session_model::SYNTHETIC_MODEL)
        .map(str::to_string)
}

fn zod_optional_not_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("null in a field Claude Code allows only to omit"))
}

fn is_count(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn is_model_usage_key(key: &str) -> bool {
    !key.is_empty()
        && !key
            .chars()
            .any(|c| c.is_control() || is_unicode_format_char(c))
}

fn is_unicode_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

fn compute_resume_snapshot_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<ResumeSnapshot> {
    checked_session_id(session_id)?;

    let path = claude_code_sessions_dir(data_dir, project).join(format!("{session_id}.jsonl"));
    let mut file = fs::File::open(&path)
        .map_err(|e| anyhow::anyhow!("cannot read session {session_id}: {e}"))?;

    resume_snapshot_from_end(&mut file, session_id, RESUME_SCAN_CHUNK_BYTES)
}

fn checked_session_id(id: &str) -> anyhow::Result<()> {
    harness_session::validate_session_id(id).map_err(|e| anyhow::anyhow!(e))
}

fn resume_snapshot_from_end(
    file: &mut fs::File,
    session_id: &str,
    chunk_bytes: usize,
) -> anyhow::Result<ResumeSnapshot> {
    use std::ops::ControlFlow;

    let mut cost_state: Option<CostState> = None;
    let mut cost_state_model: Option<String> = None;
    let mut context_usage: Option<TurnUsage> = None;
    let mut tracker = crate::session_model::SessionModelTracker::default();

    for_each_line_from_end(file, chunk_bytes, |raw_line| {
        let decoded = String::from_utf8_lossy(raw_line);
        let line = decoded
            .trim_end_matches(['\n', '\r'])
            .trim_start_matches('\0');
        if !snapshot_reads(line) {
            return ControlFlow::Continue(());
        }
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(line) else {
            return ControlFlow::Continue(());
        };

        match parsed["type"].as_str().unwrap_or("") {
            COST_STATE_LINE if cost_state_model.is_none() => {
                if let Some(state) = restored_cost_state(&parsed, session_id) {
                    cost_state_model = state.dominant_model().map(str::to_string);
                    cost_state.get_or_insert(state);
                }
            }
            "system" if tracker.resolve().is_none() => {
                if parsed["subtype"].as_str() == Some("init") {
                    if let Some(model) = parsed["model"].as_str() {
                        tracker.observe_init(model);
                    }
                }
            }
            "assistant" if !crate::claude_history_lines::is_sidechain_event(&parsed) => {
                if tracker.resolve().is_none() {
                    if let Some(model) = parsed["message"]["model"].as_str() {
                        tracker.observe_assistant(model);
                    }
                }
                if context_usage.is_none() {
                    context_usage = crate::claude_history_lines::turn_usage_from_jsonl(
                        &parsed["message"]["usage"],
                    )
                    .filter(|u| *u != TurnUsage::default());
                }
            }
            _ => {}
        }

        if cost_state.is_some() && tracker.resolve().is_some() && context_usage.is_some() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .map_err(|e| anyhow::anyhow!("io error reading session: {e}"))?;

    let mut snap = cost_state
        .as_ref()
        .map(|state| ResumeSnapshot::with_usage(state.usage()))
        .unwrap_or_default();
    snap.total_cost = cost_state.map(|state| state.total_cost_usd);
    snap.model = tracker.resolve().map(str::to_string).or(cost_state_model);
    snap.context_usage = context_usage;
    Ok(snap)
}

fn restored_cost_state(parsed: &serde_json::Value, session_id: &str) -> Option<CostState> {
    CostState::deserialize(parsed)
        .ok()
        .filter(|state| state.restores(session_id))
}

fn snapshot_reads(line: &str) -> bool {
    [COST_STATE_LINE, "\"assistant\"", "\"system\""]
        .into_iter()
        .any(|marker| line.contains(marker))
}

fn for_each_line_from_end(
    file: &mut fs::File,
    chunk_bytes: usize,
    mut visit: impl FnMut(&[u8]) -> std::ops::ControlFlow<()>,
) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut end = file.metadata()?.len();
    let mut tail: Vec<Vec<u8>> = Vec::new();
    let mut stopped = false;
    while end > 0 && !stopped {
        let start = end.saturating_sub(chunk_bytes.max(1) as u64);
        let mut chunk = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk)?;
        end = start;
        let mut line_end = chunk.len();
        while let Some(newline) = chunk[..line_end]
            .iter()
            .rposition(|&b| b == b'\n')
            .filter(|_| !stopped)
        {
            let line = joined_line(&chunk[newline + 1..line_end], &mut tail);
            stopped = visit(&line).is_break();
            line_end = newline;
        }
        chunk.truncate(line_end);
        tail.push(chunk);
    }
    if !stopped {
        let _ = visit(&joined_line(&[], &mut tail));
    }
    Ok(())
}

fn joined_line<'a>(head: &'a [u8], tail: &mut Vec<Vec<u8>>) -> std::borrow::Cow<'a, [u8]> {
    if tail.is_empty() {
        return std::borrow::Cow::Borrowed(head);
    }
    let mut line = head.to_vec();
    for piece in tail.drain(..).rev() {
        line.extend_from_slice(&piece);
    }
    std::borrow::Cow::Owned(line)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;
    use crate::history::MessageBlock;
    use speedwave_runtime::api::harness::claude_code_conversation;
    use speedwave_runtime::api::harness_session::{
        HistoryBlock, HistoryRole, NormalizedToolInput, ToolInput, ToolKind,
    };

    #[test]
    fn a_resume_snapshot_reaches_the_harness_with_its_totals_and_context() {
        let snapshot = ResumeSnapshot {
            input_tokens: 11,
            output_tokens: 22,
            cache_read_tokens: 33,
            cache_write_tokens: 44,
            total_cost: Some(1.5),
            model: Some("claude-sonnet".to_string()),
            context_usage: Some(TurnUsage {
                input_tokens: 5,
                ..TurnUsage::default()
            }),
        };
        let sent = snapshot.for_harness();
        assert_eq!(sent.usage.input_tokens, 11);
        assert_eq!(sent.usage.output_tokens, 22);
        assert_eq!(sent.usage.cache_read_tokens, 33);
        assert_eq!(sent.usage.cache_write_tokens, 44);
        assert_eq!(sent.total_cost, Some(1.5));
        assert_eq!(sent.model.as_deref(), Some("claude-sonnet"));
        assert_eq!(sent.context_usage.map(|u| u.input_tokens), Some(5));
    }

    fn setup_sessions_dir(data_dir: &Path, project: &str) -> PathBuf {
        let dir = claude_code_sessions_dir(data_dir, project);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_session(dir: &Path, session_id: &str, lines: &[&str]) {
        let path = dir.join(format!("{session_id}.jsonl"));
        fs::write(&path, lines.join("\n")).unwrap();
    }

    fn tail_timestamp(path: &Path) -> Option<String> {
        scan_tail(path).ok().and_then(|tail| tail.timestamp)
    }

    #[test]
    fn get_project_memory_works_with_autodiscovered_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let custom_ws = tmp
            .path()
            .join(speedwave_runtime::api::consts::CLAUDE_HOME_SUBDIR)
            .join("proj")
            .join(".claude")
            .join("projects")
            .join("-custom-workspace");
        let memory_dir = custom_ws.join("memory");
        fs::create_dir_all(&memory_dir).unwrap();
        fs::write(memory_dir.join("MEMORY.md"), "# Auto-discovered memory").unwrap();

        let result = get_project_memory_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result, "# Auto-discovered memory");
    }

    #[test]
    fn list_conversations_returns_empty_when_autodiscovered_dir_has_no_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let custom_ws = tmp
            .path()
            .join(speedwave_runtime::api::consts::CLAUDE_HOME_SUBDIR)
            .join("proj")
            .join(".claude")
            .join("projects")
            .join("-renamed-workspace");
        fs::create_dir_all(&custom_ws).unwrap();

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn list_conversations_returns_empty_for_missing_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let result = list_conversations_impl(tmp.path(), "noproject").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn list_conversations_finds_sessions_sorted_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "acme");

        let id_old = "00000000-0000-0000-0000-000000000001";
        let id_new = "00000000-0000-0000-0000-000000000002";

        write_session(
            &dir,
            id_old,
            &[
                r#"{"type":"user","message":{"role":"user","content":"old msg"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            ],
        );
        write_session(
            &dir,
            id_new,
            &[
                r#"{"type":"user","message":{"role":"user","content":"new msg"},"timestamp":"2025-06-15T00:00:00Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "acme").unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].session_id, id_new);
        assert_eq!(result[1].session_id, id_old);
    }

    #[test]
    fn list_conversations_sorts_by_last_activity_not_first_message() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "acme");

        let id_started_early = "00000000-0000-0000-0000-00000000000a";
        let id_started_late = "00000000-0000-0000-0000-00000000000b";

        write_session(
            &dir,
            id_started_early,
            &[
                r#"{"type":"user","message":{"role":"user","content":"begun monday"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"hi"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"replied friday"},"timestamp":"2025-01-05T12:00:00Z"}"#,
            ],
        );
        write_session(
            &dir,
            id_started_late,
            &[
                r#"{"type":"user","message":{"role":"user","content":"begun wednesday"},"timestamp":"2025-01-03T00:00:00Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "acme").unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].session_id, id_started_early);
        assert_eq!(result[1].session_id, id_started_late);
    }

    #[test]
    fn list_conversations_timestamp_skips_trailing_metadata_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "acme");
        let id = "00000000-0000-0000-0000-00000000000d";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"yo"}]},"timestamp":"2025-02-02T02:02:02Z"}"#,
                r#"{"type":"last-prompt"}"#,
                r#"{"type":"ai-title","aiTitle":"chat","sessionId":"x"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "acme").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].timestamp.as_deref(), Some("2025-02-02T02:02:02Z"));
    }

    #[test]
    fn list_conversations_timestamp_is_last_activity() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "acme");
        let id = "00000000-0000-0000-0000-00000000000c";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"start"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-09T09:09:09Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "acme").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].timestamp.as_deref(), Some("2025-01-09T09:09:09Z"));
    }

    #[test]
    fn list_conversations_extracts_preview_from_first_user_message() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"hello"}]},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"my question"},"timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result[0].preview, "my question");
        assert_eq!(result[0].message_count, 2);
    }

    #[test]
    fn list_conversations_skips_non_uuid_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");

        fs::write(
            dir.join("not-a-uuid.jsonl"),
            r#"{"type":"user","message":{"role":"user","content":"test"}}"#,
        )
        .unwrap();

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn list_conversations_skips_empty_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(&dir, id, &[r#"{"type":"system","message":"init"}"#]);

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn list_conversations_truncates_long_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        let long_msg = "x".repeat(300);
        let line = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{long_msg}"}},"timestamp":"2025-01-01T00:00:00Z"}}"#
        );
        write_session(&dir, id, &[&line]);

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result[0].preview.len(), 203);
        assert!(result[0].preview.ends_with("..."));
    }

    #[test]
    fn list_conversations_drops_bare_slash_session() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"/"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn list_conversations_drops_bare_slash_session_with_reply() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"/"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"You typed / with no command."}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn list_conversations_keeps_slash_session_with_real_message_past_head_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        let mut lines: Vec<String> = Vec::new();
        lines.push(
            r#"{"type":"user","message":{"role":"user","content":"/"},"timestamp":"2025-01-01T00:00:00Z"}"#
                .to_string(),
        );
        for i in 0..MAX_SCAN_LINES + 10 {
            lines.push(format!(
                r#"{{"type":"system","message":"step {i}","timestamp":"2025-01-01T00:00:01Z"}}"#
            ));
        }
        lines.push(
            r#"{"type":"user","message":{"role":"user","content":"the real question"},"timestamp":"2025-01-01T00:01:00Z"}"#
                .to_string(),
        );
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_session(&dir, id, &refs);

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(
            result.len(),
            1,
            "a real message past the head-scan cap must keep the session"
        );
    }

    #[test]
    fn list_conversations_keeps_session_where_slash_is_followed_by_real_message() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"/"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"actually, summarize this repo"},"timestamp":"2025-01-01T00:00:05Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Sure."}]},"timestamp":"2025-01-01T00:00:06Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(
            result.len(),
            1,
            "a 2nd real user message must keep the session"
        );
    }

    #[test]
    fn tail_timestamp_skips_trailing_metadata_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2025-03-03T03:03:03Z"}"#,
                r#"{"type":"last-prompt"}"#,
                r#"{"type":"ai-title","aiTitle":"chat","sessionId":"x"}"#,
            ],
        );
        let path = dir.join(format!("{id}.jsonl"));
        assert_eq!(
            tail_timestamp(&path).as_deref(),
            Some("2025-03-03T03:03:03Z")
        );
    }

    #[test]
    fn tail_timestamp_none_when_no_line_has_a_timestamp() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, "{\"type\":\"last-prompt\"}\n{\"type\":\"ai-title\"}").unwrap();
        assert!(tail_timestamp(&path).is_none());
    }

    #[test]
    fn tail_timestamp_does_not_panic_on_single_huge_line() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let huge = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{}"}},"timestamp":"2025-01-01T00:00:00Z"}}"#,
            "x".repeat((TAIL_READ_BYTES as usize) + 1000)
        );
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, huge).unwrap();
        assert!(tail_timestamp(&path).is_none());
    }

    #[test]
    fn tail_timestamp_reads_final_line_without_trailing_newline() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(
            &path,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"},\"timestamp\":\"2027-07-07T07:07:07Z\"}",
        )
        .unwrap();
        assert_eq!(
            tail_timestamp(&path).as_deref(),
            Some("2027-07-07T07:07:07Z")
        );
    }

    #[test]
    fn tail_timestamp_none_for_unreadable_or_empty() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(tail_timestamp(&tmp.path().join("nope.jsonl")).is_none());
        let empty = tmp.path().join("empty.jsonl");
        fs::write(&empty, "").unwrap();
        assert!(tail_timestamp(&empty).is_none());
    }

    #[test]
    fn tail_timestamp_reads_only_the_tail_of_a_large_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let filler = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{}"}},"timestamp":"2024-01-01T00:00:00Z"}}"#,
            "x".repeat(2000)
        );
        let mut lines: Vec<String> = (0..200).map(|_| filler.clone()).collect();
        lines.push(
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]},"timestamp":"2026-12-12T12:12:12Z"}"#
                .to_string(),
        );
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, lines.join("\n")).unwrap();
        assert!(path.metadata().unwrap().len() > TAIL_READ_BYTES);
        assert_eq!(
            tail_timestamp(&path).as_deref(),
            Some("2026-12-12T12:12:12Z")
        );
    }

    const TITLED_SESSION_ID: &str = "abcdef01-2345-6789-abcd-ef0123456789";
    const FIRST_QUESTION: &str = r#"{"type":"user","message":{"role":"user","content":"spojrz w moje notatki"},"timestamp":"2026-07-01T10:00:00Z"}"#;
    const REPLY: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]},"timestamp":"2026-07-01T10:00:05Z"}"#;

    fn ai_title_line(title: &str) -> String {
        serde_json::json!({"type": "ai-title", "aiTitle": title, "sessionId": TITLED_SESSION_ID})
            .to_string()
    }

    fn custom_title_line(title: &str) -> String {
        serde_json::json!({"type": "custom-title", "customTitle": title, "sessionId": TITLED_SESSION_ID})
            .to_string()
    }

    fn list_one(data_dir: &Path, lines: &[&str]) -> ConversationSummary {
        let dir = setup_sessions_dir(data_dir, "proj");
        write_session(&dir, TITLED_SESSION_ID, lines);
        let mut result = list_conversations_impl(data_dir, "proj").unwrap();
        assert_eq!(result.len(), 1);
        result.remove(0)
    }

    #[test]
    fn list_conversations_titles_a_session_with_the_ai_title_claude_code_wrote() {
        let tmp = tempfile::tempdir().unwrap();
        let title = ai_title_line("Sprawdzenie notatek uzytkownika");
        let summary = list_one(tmp.path(), &[FIRST_QUESTION, title.as_str(), REPLY]);
        assert_eq!(
            summary.title.as_deref(),
            Some("Sprawdzenie notatek uzytkownika")
        );
        assert_eq!(summary.preview, "spojrz w moje notatki");
    }

    #[test]
    fn list_conversations_has_no_title_without_a_title_line() {
        let tmp = tempfile::tempdir().unwrap();
        let summary = list_one(tmp.path(), &[FIRST_QUESTION, REPLY]);
        assert_eq!(summary.title, None);
        assert_eq!(summary.preview, "spojrz w moje notatki");
    }

    #[test]
    fn list_conversations_ignores_a_title_line_without_a_string_ai_title() {
        let tmp = tempfile::tempdir().unwrap();
        let summary = list_one(
            tmp.path(),
            &[
                FIRST_QUESTION,
                REPLY,
                r#"{"type":"ai-title","title":"chat"}"#,
                r#"{"type":"ai-title"}"#,
                r#"{"type":"ai-title","aiTitle":42}"#,
            ],
        );
        assert_eq!(summary.title, None);
    }

    #[test]
    fn list_conversations_takes_the_latest_ai_title() {
        let tmp = tempfile::tempdir().unwrap();
        let first = ai_title_line("First guess");
        let last = ai_title_line("Final title");
        let summary = list_one(
            tmp.path(),
            &[FIRST_QUESTION, first.as_str(), REPLY, last.as_str()],
        );
        assert_eq!(summary.title.as_deref(), Some("Final title"));
    }

    #[test]
    fn list_conversations_prefers_the_custom_title_over_a_later_ai_title() {
        let tmp = tempfile::tempdir().unwrap();
        let custom = custom_title_line("Renamed by the user");
        let ai = ai_title_line("Generated");
        let summary = list_one(
            tmp.path(),
            &[FIRST_QUESTION, custom.as_str(), REPLY, ai.as_str()],
        );
        assert_eq!(summary.title.as_deref(), Some("Renamed by the user"));
    }

    #[test]
    fn list_conversations_falls_back_to_the_ai_title_once_the_custom_title_is_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let named = custom_title_line("Old name");
        let cleared = custom_title_line("");
        let ai = ai_title_line("Generated");
        let summary = list_one(
            tmp.path(),
            &[
                FIRST_QUESTION,
                named.as_str(),
                ai.as_str(),
                REPLY,
                cleared.as_str(),
            ],
        );
        assert_eq!(summary.title.as_deref(), Some("Generated"));
    }

    #[test]
    fn list_conversations_skips_a_malformed_title_line() {
        let tmp = tempfile::tempdir().unwrap();
        let summary = list_one(
            tmp.path(),
            &[
                FIRST_QUESTION,
                r#"{"type":"ai-title","aiTitle":"Brok"#,
                REPLY,
            ],
        );
        assert_eq!(summary.title, None);
        assert_eq!(summary.message_count, 2);
    }

    #[test]
    fn list_conversations_reads_titles_only_from_title_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]},"toolUseResult":{"type":"ai-title","aiTitle":"nested"}}"#;
        let top_level = r#"{"type":"assistant","aiTitle":"top level","message":{"role":"assistant","content":[{"type":"text","text":"an ai-title line looks like this"}]}}"#;
        let summary = list_one(tmp.path(), &[FIRST_QUESTION, nested, REPLY, top_level]);
        assert_eq!(summary.title, None);
    }

    #[test]
    fn session_titles_flag_a_title_line_without_a_string_title() {
        let mut titles = SessionTitles::default();
        titles.record(&ai_title_line("Real"));
        titles.record(r#"{"type":"user","message":{"role":"user","content":"ai-title"}}"#);
        titles.record(r#"{"type":"ai-title","aiTitle":"Brok"#);
        assert!(!titles.malformed);
        titles.record(r#"{"type":"ai-title","title":"renamed key"}"#);
        assert!(titles.malformed);
        assert_eq!(titles.label().as_deref(), Some("Real"));
    }

    #[test]
    fn list_conversations_trims_and_truncates_a_long_title_by_characters() {
        let tmp = tempfile::tempdir().unwrap();
        let long = "żółć ".repeat(60);
        let title = ai_title_line(&format!("  {long}  "));
        let summary = list_one(tmp.path(), &[FIRST_QUESTION, title.as_str(), REPLY]);
        let got = summary.title.unwrap();
        assert_eq!(got.chars().count(), LABEL_MAX_CHARS + 3);
        assert!(got.starts_with("żółć żółć"));
        assert!(got.ends_with("..."));
    }

    #[test]
    fn list_conversations_does_not_list_a_session_holding_only_a_title() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let title = ai_title_line("Nothing said yet");
        write_session(&dir, TITLED_SESSION_ID, &[title.as_str()]);
        assert!(list_conversations_impl(tmp.path(), "proj")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn list_conversations_reads_the_latest_title_from_the_tail_of_a_long_session() {
        let tmp = tempfile::tempdir().unwrap();
        let early = ai_title_line("Early title");
        let late = ai_title_line("Late title");
        let mut lines = vec![FIRST_QUESTION, early.as_str()];
        lines.extend(std::iter::repeat_n(REPLY, MAX_SCAN_LINES + 10));
        lines.push(late.as_str());
        assert!(lines.len() > MAX_SCAN_LINES);
        let summary = list_one(tmp.path(), &lines);
        assert_eq!(summary.title.as_deref(), Some("Late title"));
    }

    fn long_session(head: &[&str], tail: &[&str]) -> Vec<String> {
        let filler = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{}"}},"timestamp":"2026-07-01T11:00:00Z"}}"#,
            "x".repeat(2000)
        );
        let mut lines: Vec<String> = std::iter::once(FIRST_QUESTION)
            .chain(head.iter().copied())
            .map(String::from)
            .collect();
        lines.extend(std::iter::repeat_n(filler, MAX_SCAN_LINES + 10));
        lines.extend(tail.iter().map(|line| line.to_string()));
        assert!(lines.len() > MAX_SCAN_LINES);
        lines
    }

    fn list_one_long(data_dir: &Path, head: &[&str], tail: &[&str]) -> ConversationSummary {
        let lines = long_session(head, tail);
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let summary = list_one(data_dir, &refs);
        let path =
            claude_code_sessions_dir(data_dir, "proj").join(format!("{TITLED_SESSION_ID}.jsonl"));
        assert!(path.metadata().unwrap().len() > TAIL_READ_BYTES);
        summary
    }

    #[test]
    fn list_conversations_keeps_the_head_title_when_the_tail_does_not_repeat_it() {
        let tmp = tempfile::tempdir().unwrap();
        let title = ai_title_line("Head title");
        let summary = list_one_long(tmp.path(), &[title.as_str()], &[]);
        assert_eq!(summary.title.as_deref(), Some("Head title"));
        assert_eq!(summary.timestamp.as_deref(), Some("2026-07-01T11:00:00Z"));
    }

    #[test]
    fn list_conversations_keeps_a_head_custom_title_over_a_tail_ai_title() {
        let tmp = tempfile::tempdir().unwrap();
        let custom = custom_title_line("Renamed early");
        let ai = ai_title_line("Generated later");
        let summary = list_one_long(tmp.path(), &[custom.as_str()], &[ai.as_str()]);
        assert_eq!(summary.title.as_deref(), Some("Renamed early"));
    }

    #[test]
    fn list_conversations_lets_a_tail_cleared_custom_title_reveal_the_head_ai_title() {
        let tmp = tempfile::tempdir().unwrap();
        let custom = custom_title_line("Head name");
        let ai = ai_title_line("Head AI title");
        let cleared = custom_title_line("");
        let summary = list_one_long(
            tmp.path(),
            &[custom.as_str(), ai.as_str()],
            &[cleared.as_str()],
        );
        assert_eq!(summary.title.as_deref(), Some("Head AI title"));
    }

    #[test]
    fn list_conversations_reads_the_tail_when_the_head_stops_on_invalid_utf8() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let later = r#"{"type":"user","message":{"role":"user","content":"later"},"timestamp":"2026-07-02T09:00:00Z"}"#;
        let title = ai_title_line("After the bad line");
        let mut bytes = [FIRST_QUESTION, REPLY].join("\n").into_bytes();
        bytes.extend_from_slice(
            b"\n{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"\xff\"}}\n",
        );
        bytes.extend_from_slice(later.as_bytes());
        bytes.push(b'\n');
        bytes.extend_from_slice(title.as_bytes());
        fs::write(dir.join(format!("{TITLED_SESSION_ID}.jsonl")), bytes).unwrap();

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].title.as_deref(), Some("After the bad line"));
        assert_eq!(result[0].timestamp.as_deref(), Some("2026-07-02T09:00:00Z"));
        assert_eq!(result[0].preview, "spojrz w moje notatki");
    }

    #[test]
    fn list_conversations_keeps_real_slash_command_session() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"/code-review"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reviewing"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].preview, "/code-review");
    }

    #[test]
    fn truncate_preview_is_utf8_safe() {
        let emoji_msg = "\u{1F600}".repeat(300);
        let result = truncate_preview(&emoji_msg, 200);
        assert_eq!(result.chars().count(), 203);
        assert!(result.ends_with("..."));
    }

    #[test]
    fn truncate_preview_short_string_unchanged() {
        assert_eq!(truncate_preview("hello", 200), "hello");
    }

    #[test]
    fn get_project_memory_reads_memory_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");

        let memory_dir = dir.join("memory");
        fs::create_dir_all(&memory_dir).unwrap();
        fs::write(memory_dir.join("MEMORY.md"), "# My Memory\nHello").unwrap();

        let result = get_project_memory_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result, "# My Memory\nHello");
    }

    #[test]
    fn get_project_memory_returns_empty_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let result = get_project_memory_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result, "");
    }

    #[test]
    fn get_project_memory_propagates_non_not_found_io_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");

        let memory_dir = dir.join("memory").join("MEMORY.md");
        fs::create_dir_all(&memory_dir).unwrap();

        let result = get_project_memory_impl(tmp.path(), "proj");
        assert!(
            result.is_err(),
            "non-NotFound I/O error should propagate as Err"
        );
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("cannot read project memory"),
            "error message should mention 'cannot read project memory', got: {err_msg}"
        );
    }

    #[test]
    fn list_conversations_ignores_non_jsonl_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");

        fs::write(dir.join("abcdef01-2345-6789-abcd-ef0123456789.json"), "{}").unwrap();

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn message_block_control_chip_serializes_with_type_tag() {
        let block = MessageBlock::ControlChip {
            command: "model".to_string(),
            argument: "claude-sonnet-5".to_string(),
        };
        let encoded = serde_json::to_value(&block).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "type": "control_chip",
                "command": "model",
                "argument": "claude-sonnet-5",
            })
        );
    }

    #[test]
    fn message_block_control_chip_roundtrips() {
        let line = r#"{"type":"control_chip","command":"effort","argument":"high"}"#;
        let decoded: MessageBlock = serde_json::from_str(line).unwrap();
        match decoded {
            MessageBlock::ControlChip { command, argument } => {
                assert_eq!(command, "effort");
                assert_eq!(argument, "high");
            }
            other => panic!("expected ControlChip, got {other:?}"),
        }
    }

    fn read_input() -> ToolInput {
        ToolInput::from(NormalizedToolInput::Read {
            file_path: "/a".to_string(),
            offset: None,
            limit: None,
        })
    }

    #[test]
    fn history_tool_use_has_the_live_tool_use_fields() {
        let history = serde_json::to_value(MessageBlock::ToolUse {
            tool_id: "toolu_1".to_string(),
            tool_name: "Read".to_string(),
            tool_kind: ToolKind::Read,
            input: read_input(),
            result: None,
            is_error: false,
            activities: Vec::new(),
        })
        .unwrap();
        let live = serde_json::to_value(
            speedwave_runtime::api::stream::state_tree::MessageBlock::ToolUse {
                tool_id: "toolu_1".to_string(),
                tool_name: "Read".to_string(),
                tool_kind: ToolKind::Read,
                input: read_input(),
                result: None,
                is_error: false,
            },
        )
        .unwrap();
        let fields = |value: &serde_json::Value| -> Vec<String> {
            let mut keys: Vec<String> = value
                .as_object()
                .unwrap()
                .keys()
                .filter(|k| *k != "type" && *k != "kind" && *k != "activities")
                .cloned()
                .collect();
            keys.sort_unstable();
            keys
        };
        assert_eq!(fields(&history), fields(&live));
    }

    const RESUME_TRANSCRIPT: &str =
        include_str!("../tests/fixtures/cc-resume-transcript.sanitized.jsonl");
    const RESUME_TRANSCRIPT_AFTER: &str =
        include_str!("../tests/fixtures/cc-resume-transcript-after.sanitized.jsonl");
    const RESUMED_SESSION: &str = "9508f013-fcd6-404e-873c-1695662ee20a";
    const SNAPSHOT_SESSION: &str = "abcdef01-2345-6789-abcd-ef0123456789";

    fn is_cost_state(line: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(line)
            .is_ok_and(|l| l["type"].as_str() == Some(COST_STATE_LINE))
    }

    fn cost_state_line(session: &str, cost: f64, model_usage: serde_json::Value) -> String {
        serde_json::json!({
            "type": "cost-state",
            "sessionId": session,
            "totalCostUSD": cost,
            "totalAPIDuration": 436,
            "totalAPIDurationWithoutRetries": 434,
            "totalToolDuration": 0,
            "totalLinesAdded": 0,
            "totalLinesRemoved": 0,
            "totalDuration": 792,
            "startTime": 1_790_282_904_783_u64,
            "modelUsage": model_usage,
            "hasUnknownModelCost": false,
        })
        .to_string()
    }

    fn model_usage_entry(
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
    ) -> serde_json::Value {
        serde_json::json!({
            "inputTokens": input,
            "outputTokens": output,
            "thinkingTokens": 0,
            "cacheReadInputTokens": cache_read,
            "cacheCreationInputTokens": cache_write,
            "webSearchRequests": 0,
            "costUSD": 0.0,
        })
    }

    fn snapshot_of_lines(lines: &[String]) -> ResumeSnapshot {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_session(&dir, SNAPSHOT_SESSION, &refs);
        compute_resume_snapshot_impl(tmp.path(), "proj", SNAPSHOT_SESSION).unwrap()
    }

    fn last_cost_state(transcript: &str) -> serde_json::Value {
        transcript
            .lines()
            .rfind(|l| is_cost_state(l))
            .map(|l| serde_json::from_str(l).unwrap())
            .expect("the capture holds a cost-state line")
    }

    fn last_assistant_model(transcript: &str) -> String {
        transcript
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|l| l["type"] == "assistant")
            .filter_map(|l| l["message"]["model"].as_str().map(str::to_string))
            .next_back()
            .expect("the capture holds an assistant model")
    }

    fn snapshot_of_capture(transcript: &str) -> ResumeSnapshot {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let lines: Vec<&str> = transcript.lines().collect();
        write_session(&dir, RESUMED_SESSION, &lines);
        compute_resume_snapshot_impl(tmp.path(), "proj", RESUMED_SESSION).unwrap()
    }

    fn model_usage_sum(line: &serde_json::Value) -> TurnUsage {
        let models = line["modelUsage"].as_object().unwrap();
        let total = |key: &str| models.values().map(|m| m[key].as_u64().unwrap()).sum();
        TurnUsage {
            input_tokens: total("inputTokens"),
            output_tokens: total("outputTokens"),
            cache_read_tokens: total("cacheReadInputTokens"),
            cache_write_tokens: total("cacheCreationInputTokens"),
        }
    }

    #[test]
    fn the_resume_snapshot_starts_from_the_cost_state_claude_code_wrote_at_exit() {
        let exit_state = last_cost_state(RESUME_TRANSCRIPT);

        let snapshot = snapshot_of_capture(RESUME_TRANSCRIPT);

        assert_eq!(snapshot.total_cost, exit_state["totalCostUSD"].as_f64());
        assert_eq!(snapshot.usage(), model_usage_sum(&exit_state));
        assert_eq!(
            snapshot.model.as_deref(),
            Some(last_assistant_model(RESUME_TRANSCRIPT).as_str())
        );
    }

    #[test]
    fn the_last_of_several_cost_state_lines_wins() {
        assert_eq!(
            RESUME_TRANSCRIPT_AFTER
                .lines()
                .filter(|l| is_cost_state(l))
                .count(),
            2
        );
        let last = last_cost_state(RESUME_TRANSCRIPT_AFTER);
        assert_ne!(last, last_cost_state(RESUME_TRANSCRIPT));

        let snapshot = snapshot_of_capture(RESUME_TRANSCRIPT_AFTER);

        assert_eq!(snapshot.total_cost, last["totalCostUSD"].as_f64());
        assert_eq!(snapshot.usage(), model_usage_sum(&last));
    }

    #[test]
    fn the_snapshot_reads_a_cost_state_line_far_down_a_long_transcript() {
        let mut lines: Vec<String> = (0..12_000)
            .map(|i| {
                format!(r#"{{"type":"user","message":{{"role":"user","content":"line {i}"}}}}"#)
            })
            .collect();
        lines.push(cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "claude-opus-5-5": model_usage_entry(7, 3, 5, 1) }),
        ));

        let snapshot = snapshot_of_lines(&lines);

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (7, 3));
    }

    fn snapshot_of_bytes(bytes: &[u8], session_id: &str, chunk_bytes: usize) -> ResumeSnapshot {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.jsonl");
        fs::write(&path, bytes).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        resume_snapshot_from_end(&mut file, session_id, chunk_bytes).unwrap()
    }

    fn lines_from_end(bytes: &[u8], chunk_bytes: usize, take: usize) -> Vec<String> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lines.jsonl");
        fs::write(&path, bytes).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        let mut seen = Vec::new();
        for_each_line_from_end(&mut file, chunk_bytes, |line| {
            seen.push(String::from_utf8_lossy(line).into_owned());
            if seen.len() == take {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        })
        .unwrap();
        seen
    }

    #[test]
    fn lines_are_read_from_the_last_to_the_first_across_chunk_boundaries() {
        for chunk_bytes in [1, 2, 3, 4, 5, 64] {
            assert_eq!(
                lines_from_end(b"a\nbb\n\nccc", chunk_bytes, usize::MAX),
                ["ccc", "", "bb", "a"],
                "chunk of {chunk_bytes} bytes"
            );
            assert_eq!(
                lines_from_end(b"a\nbb\n", chunk_bytes, usize::MAX),
                ["", "bb", "a"],
                "chunk of {chunk_bytes} bytes"
            );
        }
    }

    #[test]
    fn the_backward_read_stops_where_the_visitor_asks() {
        assert_eq!(
            lines_from_end(b"first\nsecond\nthird", 4, 2),
            ["third", "second"]
        );
    }

    #[test]
    fn an_empty_file_yields_one_empty_line() {
        assert_eq!(lines_from_end(b"", 8, usize::MAX), [""]);
    }

    #[test]
    fn the_resume_snapshot_is_the_same_for_every_chunk_size() {
        let mut transcript = format!("{RESUME_TRANSCRIPT_AFTER}\n").into_bytes();
        transcript.extend_from_slice(b"\0\0{\"type\":\"assistant\",\"isSidechain\":true}\r\n");
        let whole = snapshot_of_bytes(&transcript, RESUMED_SESSION, transcript.len());
        let last = last_cost_state(RESUME_TRANSCRIPT_AFTER);
        assert_eq!(whole.total_cost, last["totalCostUSD"].as_f64());
        assert_eq!(whole.usage(), model_usage_sum(&last));
        assert!(whole.context_usage.is_some());

        for chunk_bytes in [1, 2, 3, 7, 64, 1_000, RESUME_SCAN_CHUNK_BYTES] {
            assert_eq!(
                snapshot_of_bytes(&transcript, RESUMED_SESSION, chunk_bytes),
                whole,
                "chunk of {chunk_bytes} bytes"
            );
        }
    }

    #[test]
    fn a_cost_state_line_longer_than_a_chunk_is_read_whole() {
        let line = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "claude-opus-5-5": model_usage_entry(7, 3, 5, 1) }),
        );
        let bytes = format!("{line}\n{}\n{line}", r#"{"type":"user"}"#).into_bytes();

        let snapshot = snapshot_of_bytes(&bytes, SNAPSHOT_SESSION, 16);

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (7, 3));
        assert_eq!(snapshot.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn the_last_cost_state_line_far_from_the_end_of_a_transcript_is_restored() {
        let mut lines = vec![cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "claude-opus-5-5": model_usage_entry(7, 3, 5, 1) }),
        )];
        lines.extend((0..12_000).map(|i| {
            format!(r#"{{"type":"user","message":{{"role":"user","content":"line {i}"}}}}"#)
        }));
        lines.push(
            r#"{"type":"assistant","message":{"model":"claude-fable-5","usage":{"input_tokens":2,"output_tokens":9}}}"#
                .to_string(),
        );
        assert!(lines.iter().map(String::len).sum::<usize>() > 4 * RESUME_SCAN_CHUNK_BYTES);

        let snapshot = snapshot_of_lines(&lines);

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (7, 3));
        assert_eq!(snapshot.model.as_deref(), Some("claude-fable-5"));
        assert_eq!(snapshot.context_usage.map(|u| u.output_tokens), Some(9));
    }

    #[test]
    fn the_last_valid_cost_state_line_wins_over_an_invalid_one_after_it() {
        let valid = cost_state_line(
            SNAPSHOT_SESSION,
            0.25,
            serde_json::json!({ "claude-opus-5-5": model_usage_entry(4, 2, 0, 0) }),
        );
        let negative = cost_state_line(
            SNAPSHOT_SESSION,
            -1.0,
            serde_json::json!({ "claude-fable-5": model_usage_entry(9, 9, 0, 0) }),
        );
        let other_session = cost_state_line(
            RESUMED_SESSION,
            0.9,
            serde_json::json!({ "claude-fable-5": model_usage_entry(9, 9, 0, 0) }),
        );
        let bytes = [valid, negative, other_session].join("\n").into_bytes();

        for chunk_bytes in [5, RESUME_SCAN_CHUNK_BYTES] {
            let snapshot = snapshot_of_bytes(&bytes, SNAPSHOT_SESSION, chunk_bytes);

            assert_eq!(
                snapshot.total_cost,
                Some(0.25),
                "chunk of {chunk_bytes} bytes"
            );
            assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (4, 2));
            assert_eq!(snapshot.model.as_deref(), Some("claude-opus-5-5"));
        }
    }

    #[test]
    fn a_transcript_reads_the_same_with_or_without_a_trailing_newline() {
        let lines = [
            r#"{"type":"system","subtype":"init","model":"claude-opus-5-5"}"#.to_string(),
            cost_state_line(
                SNAPSHOT_SESSION,
                0.42,
                serde_json::json!({ "claude-opus-5-5": model_usage_entry(7, 3, 5, 1) }),
            ),
        ];
        let without = lines.join("\n");
        let with = format!("{without}\n");

        let snapshot = snapshot_of_bytes(without.as_bytes(), SNAPSHOT_SESSION, 7);

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!(snapshot.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(
            snapshot_of_bytes(with.as_bytes(), SNAPSHOT_SESSION, 7),
            snapshot
        );
    }

    #[test]
    fn an_empty_transcript_starts_from_an_empty_snapshot() {
        for chunk_bytes in [1, RESUME_SCAN_CHUNK_BYTES] {
            assert_eq!(
                snapshot_of_bytes(b"", SNAPSHOT_SESSION, chunk_bytes),
                ResumeSnapshot::default()
            );
        }
    }

    #[test]
    fn a_cost_state_line_of_another_session_is_not_restored() {
        let mut missing_id: serde_json::Value = serde_json::from_str(&cost_state_line(
            SNAPSHOT_SESSION,
            9.0,
            serde_json::json!({ "m": model_usage_entry(90, 90, 0, 0) }),
        ))
        .unwrap();
        missing_id.as_object_mut().unwrap().remove("sessionId");
        let lines = vec![
            cost_state_line(
                SNAPSHOT_SESSION,
                0.25,
                serde_json::json!({ "m": model_usage_entry(4, 2, 0, 0) }),
            ),
            cost_state_line(
                "11111111-2222-3333-4444-555555555555",
                7.0,
                serde_json::json!({ "m": model_usage_entry(70, 70, 0, 0) }),
            ),
            missing_id.to_string(),
        ];

        let snapshot = snapshot_of_lines(&lines);

        assert_eq!(snapshot.total_cost, Some(0.25));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (4, 2));
    }

    #[test]
    fn a_cost_state_line_claude_code_would_reject_is_not_restored() {
        let valid = cost_state_line(
            SNAPSHOT_SESSION,
            0.25,
            serde_json::json!({ "m": model_usage_entry(4, 2, 0, 0) }),
        );
        let minimal = serde_json::json!({
            "type": "cost-state",
            "sessionId": SNAPSHOT_SESSION,
            "totalCostUSD": 17.0,
            "modelUsage": { "m": model_usage_entry(170, 170, 0, 0) },
        })
        .to_string();
        let negative = cost_state_line(
            SNAPSHOT_SESSION,
            13.0,
            serde_json::json!({ "m": model_usage_entry(130, 130, 0, 0) }),
        )
        .replace(r#""totalDuration":792"#, r#""totalDuration":-1"#);
        let over_the_cap = cost_state_line(
            SNAPSHOT_SESSION,
            2e9,
            serde_json::json!({ "m": model_usage_entry(20, 20, 0, 0) }),
        );
        let incomplete_usage = cost_state_line(
            SNAPSHOT_SESSION,
            11.0,
            serde_json::json!({ "m": { "inputTokens": 110, "outputTokens": 110 } }),
        );
        let control_key = cost_state_line(
            SNAPSHOT_SESSION,
            12.0,
            serde_json::json!({ "m\u{7}": model_usage_entry(120, 120, 0, 0) }),
        );
        let format_key = cost_state_line(
            SNAPSHOT_SESSION,
            14.0,
            serde_json::json!({ "m\u{200b}": model_usage_entry(140, 140, 0, 0) }),
        );
        assert!(negative.contains(r#""totalDuration":-1"#));

        let snapshot = snapshot_of_lines(&[
            valid,
            minimal,
            negative,
            over_the_cap,
            incomplete_usage,
            control_key,
            format_key,
        ]);

        assert_eq!(snapshot.total_cost, Some(0.25));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (4, 2));
    }

    #[test]
    fn a_cost_state_line_missing_optional_fields_still_restores() {
        let line = serde_json::json!({
            "type": "cost-state",
            "sessionId": SNAPSHOT_SESSION,
            "totalCostUSD": 0.42,
            "totalAPIDuration": 436,
            "totalAPIDurationWithoutRetries": 434,
            "totalToolDuration": 0,
            "totalLinesAdded": 0,
            "totalLinesRemoved": 0,
            "totalDuration": 792,
            "startTime": 1_790_282_904_783_u64,
            "modelUsage": {
                "m": {
                    "inputTokens": 7,
                    "outputTokens": 3,
                    "cacheReadInputTokens": 5,
                    "cacheCreationInputTokens": 1,
                    "webSearchRequests": 0,
                    "costUSD": 0.0,
                }
            },
        })
        .to_string();
        assert!(!line.contains("thinkingTokens"));
        assert!(!line.contains("hasUnknownModelCost"));

        let snapshot = snapshot_of_lines(&[line]);

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (7, 3));
    }

    #[test]
    fn a_cost_state_line_with_null_has_unknown_model_cost_is_not_restored() {
        let mut line: serde_json::Value = serde_json::from_str(&cost_state_line(
            SNAPSHOT_SESSION,
            0.25,
            serde_json::json!({ "m": model_usage_entry(4, 2, 0, 0) }),
        ))
        .unwrap();
        line["hasUnknownModelCost"] = serde_json::Value::Null;
        assert!(line.to_string().contains(r#""hasUnknownModelCost":null"#));

        let snapshot = snapshot_of_lines(&[line.to_string()]);

        assert_eq!(snapshot.total_cost, None);
    }

    #[test]
    fn a_cost_state_line_with_null_thinking_tokens_is_not_restored() {
        let mut line: serde_json::Value = serde_json::from_str(&cost_state_line(
            SNAPSHOT_SESSION,
            0.25,
            serde_json::json!({ "m": model_usage_entry(4, 2, 0, 0) }),
        ))
        .unwrap();
        line["modelUsage"]["m"]["thinkingTokens"] = serde_json::Value::Null;
        assert!(line.to_string().contains(r#""thinkingTokens":null"#));

        let snapshot = snapshot_of_lines(&[line.to_string()]);

        assert_eq!(snapshot.total_cost, None);
    }

    #[test]
    fn a_cost_state_line_with_leading_nul_bytes_still_restores() {
        let valid = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "m": model_usage_entry(7, 3, 5, 1) }),
        );
        let padded = format!("\0\0\0{valid}");

        let snapshot = snapshot_of_lines(&[padded]);

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (7, 3));
    }

    #[test]
    fn a_cost_state_line_with_trailing_nul_bytes_is_skipped_as_claude_code_skips_it() {
        let earlier = cost_state_line(
            SNAPSHOT_SESSION,
            0.25,
            serde_json::json!({ "m": model_usage_entry(4, 2, 0, 0) }),
        );
        let later = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "m": model_usage_entry(7, 3, 5, 1) }),
        );

        let snapshot = snapshot_of_lines(&[earlier, format!("{later}\0\0")]);

        assert_eq!(snapshot.total_cost, Some(0.25));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (4, 2));
    }

    #[test]
    fn token_counts_written_as_json_floats_are_restored() {
        let line = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({
                "claude-opus-5-5": {
                    "inputTokens": 7.0,
                    "outputTokens": 20.0,
                    "cacheReadInputTokens": 5e0,
                    "cacheCreationInputTokens": 1,
                    "webSearchRequests": 0,
                    "costUSD": 0.42,
                },
            }),
        );
        assert!(line.contains(r#""outputTokens":20.0"#));

        let snapshot = snapshot_of_lines(&[line]);

        assert_eq!(
            snapshot.usage(),
            TurnUsage {
                input_tokens: 7,
                output_tokens: 20,
                cache_read_tokens: 5,
                cache_write_tokens: 1,
            }
        );
        assert_eq!(snapshot.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn the_model_with_the_most_output_tokens_wins_even_when_its_count_is_a_json_float() {
        let line = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({
                "claude-haiku-4-5": model_usage_entry(1, 3, 0, 0),
                "claude-fable-5": {
                    "inputTokens": 1,
                    "outputTokens": 9.0,
                    "cacheReadInputTokens": 0,
                    "cacheCreationInputTokens": 0,
                    "webSearchRequests": 0,
                    "costUSD": 0.4,
                },
            }),
        );

        let snapshot = snapshot_of_lines(&[line]);

        assert_eq!(snapshot.model.as_deref(), Some("claude-fable-5"));
        assert_eq!(snapshot.output_tokens, 12);
    }

    #[test]
    fn float_counts_are_summed_across_models_and_then_rounded() {
        let entry = |output: f64| {
            serde_json::json!({
                "inputTokens": 0,
                "outputTokens": output,
                "cacheReadInputTokens": 0,
                "cacheCreationInputTokens": 0,
                "webSearchRequests": 0,
                "costUSD": 0.0,
            })
        };
        let line = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "a": entry(1.4), "b": entry(1.4) }),
        );

        let snapshot = snapshot_of_lines(&[line]);

        assert_eq!(snapshot.output_tokens, 3);
    }

    #[test]
    fn an_optional_field_rejects_null_even_when_its_type_would_take_it() {
        #[derive(Deserialize)]
        struct Probe {
            #[serde(default, deserialize_with = "zod_optional_not_nullable")]
            _value: Option<serde_json::Value>,
        }

        assert!(serde_json::from_str::<Probe>(r#"{"_value":null}"#).is_err());
        assert!(serde_json::from_str::<Probe>(r#"{"_value":1}"#).is_ok());
        assert!(serde_json::from_str::<Probe>("{}").is_ok());
    }

    #[test]
    fn a_later_cost_state_without_model_usage_keeps_the_model_seen_before() {
        let snapshot = snapshot_of_lines(&[
            cost_state_line(
                SNAPSHOT_SESSION,
                0.25,
                serde_json::json!({ "claude-opus-5-5": model_usage_entry(4, 2, 0, 0) }),
            ),
            cost_state_line(SNAPSHOT_SESSION, 0.5, serde_json::json!({})),
        ]);

        assert_eq!(snapshot.total_cost, Some(0.5));
        assert_eq!(snapshot.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn a_cost_state_line_at_the_cost_cap_still_restores() {
        let snapshot = snapshot_of_lines(&[cost_state_line(
            SNAPSHOT_SESSION,
            MAX_RESTORED_COST_USD,
            serde_json::json!({ "m": model_usage_entry(4, 2, 0, 0) }),
        )]);

        assert_eq!(snapshot.total_cost, Some(MAX_RESTORED_COST_USD));
    }

    #[test]
    fn a_torn_non_utf8_line_is_skipped_after_a_valid_cost_state() {
        let valid = cost_state_line(
            SNAPSHOT_SESSION,
            0.42,
            serde_json::json!({ "m": model_usage_entry(7, 3, 5, 1) }),
        );
        let torn_source = cost_state_line(
            SNAPSHOT_SESSION,
            99.0,
            serde_json::json!({ "m": model_usage_entry(1, 1, 1, 1) }),
        );
        let marker = torn_source
            .find(COST_STATE_LINE)
            .expect("the source line names its type");
        let mut torn = torn_source.into_bytes();
        torn.truncate(marker + COST_STATE_LINE.len() + 2);
        torn.push(0xFF);
        torn.push(0xFE);

        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let path = dir.join(format!("{SNAPSHOT_SESSION}.jsonl"));
        let mut bytes = valid.into_bytes();
        bytes.push(b'\n');
        bytes.extend_from_slice(&torn);
        fs::write(&path, &bytes).unwrap();

        let snapshot = compute_resume_snapshot_impl(tmp.path(), "proj", SNAPSHOT_SESSION).unwrap();

        assert_eq!(snapshot.total_cost, Some(0.42));
        assert_eq!((snapshot.input_tokens, snapshot.output_tokens), (7, 3));
    }

    #[test]
    fn cost_and_tokens_come_from_the_same_cost_state_line() {
        let snapshot = snapshot_of_lines(&[
            cost_state_line(
                SNAPSHOT_SESSION,
                0.25,
                serde_json::json!({ "m": model_usage_entry(4, 2, 1, 1) }),
            ),
            cost_state_line(SNAPSHOT_SESSION, 0.5, serde_json::json!({})),
        ]);

        assert_eq!(snapshot.total_cost, Some(0.5));
        assert_eq!(snapshot.usage(), TurnUsage::default());
    }

    #[test]
    fn a_transcript_without_cost_state_starts_without_a_cost() {
        let without: String = RESUME_TRANSCRIPT
            .lines()
            .filter(|l| !is_cost_state(l))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(without.len() < RESUME_TRANSCRIPT.len());

        let snapshot = snapshot_of_capture(&without);

        assert_eq!(snapshot.total_cost, None);
        assert_eq!(snapshot.input_tokens, 0);
        assert_eq!(snapshot.output_tokens, 0);
        assert_eq!(snapshot.cache_read_tokens, 0);
        assert_eq!(snapshot.cache_write_tokens, 0);
        assert_eq!(
            snapshot.model.as_deref(),
            Some(last_assistant_model(&without).as_str())
        );
    }

    #[test]
    fn a_result_line_in_a_transcript_moves_neither_cost_nor_tokens() {
        let snapshot = snapshot_of_lines(&[
            cost_state_line(
                SNAPSHOT_SESSION,
                0.09,
                serde_json::json!({ "m": model_usage_entry(12, 6, 3, 1) }),
            ),
            r#"{"type":"result","session_id":"s","is_error":false,"result":"ok","total_cost_usd":0.5,"modelUsage":{"m":{"inputTokens":50,"outputTokens":50}}}"#.to_string(),
        ]);

        assert_eq!(snapshot.total_cost, Some(0.09));
        assert_eq!(
            snapshot.usage(),
            TurnUsage {
                input_tokens: 12,
                output_tokens: 6,
                cache_read_tokens: 3,
                cache_write_tokens: 1,
            }
        );
    }

    #[test]
    fn compute_resume_snapshot_uses_latest_modelusage_for_tokens_and_cost() {
        let snap = snapshot_of_lines(&[
            r#"{"type":"system","subtype":"init","model":"claude-opus-4-7"}"#.to_string(),
            cost_state_line(
                SNAPSHOT_SESSION,
                0.05,
                serde_json::json!({ "claude-opus-4-7": model_usage_entry(10, 5, 0, 2) }),
            ),
            cost_state_line(
                SNAPSHOT_SESSION,
                0.18,
                serde_json::json!({ "claude-opus-4-7": model_usage_entry(17, 8, 50, 2) }),
            ),
        ]);

        assert_eq!(snap.input_tokens, 17);
        assert_eq!(snap.output_tokens, 8);
        assert_eq!(snap.cache_read_tokens, 50);
        assert_eq!(snap.cache_write_tokens, 2);
        assert_eq!(snap.total_cost, Some(0.18));
        assert_eq!(snap.model.as_deref(), Some("claude-opus-4-7"));
    }

    #[test]
    fn compute_resume_snapshot_takes_context_usage_from_last_mainchain_assistant() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","isSidechain":false,"message":{"role":"assistant","usage":{"input_tokens":5,"output_tokens":9,"cache_read_input_tokens":30000,"cache_creation_input_tokens":100}}}"#,
                r#"{"type":"assistant","isSidechain":false,"message":{"role":"assistant","usage":{"input_tokens":2,"output_tokens":1660,"cache_read_input_tokens":66844,"cache_creation_input_tokens":4920}}}"#,
                r#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","usage":{"input_tokens":9,"output_tokens":9,"cache_read_input_tokens":180000,"cache_creation_input_tokens":9}}}"#,
                r#"{"type":"assistant","isSidechain":false,"message":{"role":"assistant","usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        let cu = snap.context_usage.expect("context_usage must be present");
        assert_eq!(cu.input_tokens, 2);
        assert_eq!(cu.output_tokens, 1660);
        assert_eq!(cu.cache_read_tokens, 66844);
        assert_eq!(cu.cache_write_tokens, 4920);
    }

    #[test]
    fn compute_resume_snapshot_skips_sidechain_marked_via_parent_tool_use_id_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","message":{"role":"assistant","usage":{"input_tokens":2,"output_tokens":1660,"cache_read_input_tokens":66844,"cache_creation_input_tokens":4920}}}"#,
                r#"{"type":"assistant","parent_tool_use_id":"toolu_task_1","message":{"role":"assistant","usage":{"input_tokens":9,"output_tokens":9,"cache_read_input_tokens":180000,"cache_creation_input_tokens":9}}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        let cu = snap.context_usage.expect("context_usage must be present");
        assert_eq!(cu.cache_read_tokens, 66844);
    }

    #[test]
    fn compute_resume_snapshot_context_usage_none_without_assistant_usage() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"hi"}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"no usage here"}]}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert!(snap.context_usage.is_none());
    }

    #[test]
    fn compute_resume_snapshot_returns_zero_for_empty_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[r#"{"type":"user","message":{"role":"user","content":"hi"}}"#],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap, ResumeSnapshot::default());
    }

    #[test]
    fn compute_resume_snapshot_skips_malformed_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                "garbage that is not json",
                &cost_state_line(
                    id,
                    0.01,
                    serde_json::json!({ "claude-opus-4-7": model_usage_entry(3, 2, 0, 0) }),
                ),
                "{ broken json",
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.input_tokens, 3);
        assert_eq!(snap.output_tokens, 2);
        assert_eq!(snap.total_cost, Some(0.01));
        assert_eq!(snap.model.as_deref(), Some("claude-opus-4-7"));
    }

    #[test]
    fn compute_resume_snapshot_rejects_invalid_session_id() {
        let tmp = tempfile::tempdir().unwrap();
        let result = compute_resume_snapshot_impl(tmp.path(), "proj", "../escape");
        assert!(result.is_err());
    }

    #[test]
    fn compute_resume_snapshot_returns_error_for_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let result = compute_resume_snapshot_impl(
            tmp.path(),
            "proj",
            "abcdef01-2345-6789-abcd-ef0123456789",
        );
        assert!(result.is_err());
    }

    #[test]
    fn compute_resume_snapshot_chronological_model_wins_over_usage_dominant_old_model() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"model-a"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"model-a","usage":{"input_tokens":100,"output_tokens":900}}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"model-a","usage":{"input_tokens":100,"output_tokens":900}}}"#,
                r#"{"type":"system","subtype":"init","model":"model-b"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"model-b","usage":{"input_tokens":1,"output_tokens":1}}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("model-b"));
    }

    #[test]
    fn compute_resume_snapshot_chronological_tracker_wins_over_usage_dominant_model_never_observed_chronologically(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"model-a"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","usage":{"input_tokens":1,"output_tokens":1}}}"#,
                &cost_state_line(
                    id,
                    0.10,
                    serde_json::json!({ "model-b": model_usage_entry(100, 900, 0, 0) }),
                ),
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(
            snap.model.as_deref(),
            Some("model-a"),
            "chronological tracker (init-observed model-a) must win over usage-dominant model-b, \
             which was never chronologically observed"
        );
    }

    #[test]
    fn compute_resume_snapshot_synthetic_assistant_model_without_later_init_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"model-a"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>"}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("model-a"));
    }

    #[test]
    fn compute_resume_snapshot_assistant_model_wins_when_no_init_line() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[r#"{"type":"assistant","message":{"role":"assistant","model":"claude-haiku-4-5"}}"#],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("claude-haiku-4-5"));
    }

    #[test]
    fn compute_resume_snapshot_sidechain_assistant_model_does_not_override_main_chain() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"model-a"}"#,
                r#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","model":"claude-haiku-4-5-20251001"}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("model-a"));
    }

    #[test]
    fn compute_resume_snapshot_main_chain_assistant_model_supersedes_init() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"claude-opus-4-7"}"#,
                r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","model":"claude-sonnet-4-7","role":"assistant"}}"#,
                &cost_state_line(
                    id,
                    0.10,
                    serde_json::json!({ "claude-sonnet-4-7": model_usage_entry(1, 1, 0, 0) }),
                ),
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("claude-sonnet-4-7"));
    }

    #[test]
    fn compute_resume_snapshot_ignores_sidechain_assistant_model() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
                r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_1","model":"claude-haiku-4-5","role":"assistant"}}"#,
                r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"msg_2","model":"claude-haiku-4-5","role":"assistant"}}"#,
                &cost_state_line(
                    id,
                    0.10,
                    serde_json::json!({
                        "claude-haiku-4-5": model_usage_entry(10, 5000, 0, 0),
                        "claude-fable-5": model_usage_entry(100, 100, 0, 0),
                    }),
                ),
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(
            snap.model.as_deref(),
            Some("claude-fable-5"),
            "a sidechain assistant model must never move the conversation model"
        );
    }

    #[test]
    fn compute_resume_snapshot_later_init_supersedes_earlier_assistant_model() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"claude-opus-4-7"}"#,
                r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","model":"claude-opus-4-7","role":"assistant"}}"#,
                r#"{"type":"system","subtype":"init","model":"claude-sonnet-4-7"}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("claude-sonnet-4-7"));
    }
    #[test]
    fn compute_resume_snapshot_picks_dominant_model_from_modelusage() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456790";

        write_session(
            &dir,
            id,
            &[&cost_state_line(
                id,
                0.10,
                serde_json::json!({
                    "claude-haiku-4-5-20251001": model_usage_entry(10, 50, 0, 0),
                    "claude-opus-4-7": model_usage_entry(100, 500, 0, 0),
                }),
            )],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(
            snap.model.as_deref(),
            Some("claude-opus-4-7"),
            "must pick the model with the highest outputTokens, not the alphabetically first key"
        );
    }

    #[test]
    fn compute_resume_snapshot_ignores_chip_exchange_when_a_real_turn_follows() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","subtype":"init","model":"claude-opus-4-7"}"#,
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/model claude-sonnet-5"}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-sonnet-5"}]}}"#,
                r#"{"type":"system","subtype":"init","model":"claude-sonnet-5"}"#,
                r#"{"type":"assistant","isSidechain":false,"message":{"role":"assistant","usage":{"input_tokens":5,"output_tokens":9,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
            ],
        );

        let snap = compute_resume_snapshot_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(snap.model.as_deref(), Some("claude-sonnet-5"));
        let cu = snap.context_usage.expect("context_usage must be present");
        assert_eq!(cu.input_tokens, 5);
        assert_eq!(cu.output_tokens, 9);
    }

    #[test]
    fn delete_conversation_removes_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &[r#"{"type":"user"}"#]);
        let path = dir.join(format!("{id}.jsonl"));
        assert!(path.exists());

        delete_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn delete_conversation_is_idempotent_when_file_missing() {
        let tmp = tempfile::tempdir().unwrap();
        setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        let result = delete_conversation_impl(tmp.path(), "proj", id);
        assert!(result.is_ok());
    }

    #[test]
    fn delete_conversation_rejects_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        setup_sessions_dir(tmp.path(), "proj");

        let result = delete_conversation_impl(tmp.path(), "proj", "../escape");
        assert!(result.is_err());
    }

    #[test]
    fn delete_conversation_rejects_empty_session_id() {
        let tmp = tempfile::tempdir().unwrap();
        setup_sessions_dir(tmp.path(), "proj");

        let result = delete_conversation_impl(tmp.path(), "proj", "");
        assert!(result.is_err());
    }

    #[test]
    fn delete_conversation_does_not_touch_other_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id_a = "abcdef01-2345-6789-abcd-ef0123456789";
        let id_b = "abcdef01-2345-6789-abcd-ef012345678a";
        write_session(&dir, id_a, &[r#"{"type":"user"}"#]);
        write_session(&dir, id_b, &[r#"{"type":"user"}"#]);

        delete_conversation_impl(tmp.path(), "proj", id_a).unwrap();
        assert!(!dir.join(format!("{id_a}.jsonl")).exists());
        assert!(dir.join(format!("{id_b}.jsonl")).exists());
    }

    #[test]
    fn control_chip_tag_matches_ts() {
        let json = serde_json::to_string(&MessageBlock::ControlChip {
            command: "model".to_string(),
            argument: "claude-sonnet-5".to_string(),
        })
        .unwrap();
        assert!(
            json.contains(r#""type":"control_chip""#),
            "Rust MessageBlock::ControlChip must serialize with tag control_chip, got: {json}"
        );

        let ts = include_str!("../../src/src/app/services/chat-session-store.ts");
        assert!(
            ts.contains("'control_chip'"),
            "TS normalizeHistoryBlocks must match the 'control_chip' history tag"
        );
        assert!(
            ts.contains("type: 'chip'"),
            "TS normalizeHistoryBlocks must map control_chip to the chip view-model (type: 'chip')"
        );
    }

    #[test]
    fn last_session_model_resolves_the_session_start_model_ignoring_a_later_switch() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            "s1",
            &[
                r#"{"type":"system","subtype":"init","model":"claude-opus-4-8"}"#,
                r#"{"type":"assistant","message":{"model":"claude-fable-5"}}"#,
            ],
        );
        assert_eq!(
            last_session_model_impl(tmp.path(), "proj", |_| true),
            Some("claude-opus-4-8".to_string())
        );
    }

    #[test]
    fn last_session_model_uses_the_first_assistant_model_when_no_init_is_persisted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            "s1",
            &[
                r#"{"type":"assistant","message":{"model":"claude-opus-4-8"}}"#,
                r#"{"type":"assistant","message":{"model":"claude-sonnet-5"}}"#,
            ],
        );
        assert_eq!(
            last_session_model_impl(tmp.path(), "proj", |_| true),
            Some("claude-opus-4-8".to_string())
        );
    }

    #[test]
    fn last_session_model_none_for_missing_dir_or_empty_transcripts() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(last_session_model_impl(tmp.path(), "proj", |_| true), None);
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(&dir, "s1", &[r#"{"type":"result"}"#]);
        assert_eq!(last_session_model_impl(tmp.path(), "proj", |_| true), None);
    }

    fn set_session_mtime(dir: &Path, session_id: &str, secs_ago: u64) {
        let path = dir.join(format!("{session_id}.jsonl"));
        let f = fs::File::options().write(true).open(path).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs_ago))
            .unwrap();
    }

    #[test]
    fn last_session_model_walks_past_a_model_less_newest_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            "old-real",
            &[r#"{"type":"system","subtype":"init","model":"claude-opus-4-8"}"#],
        );
        write_session(
            &dir,
            "new-garbage",
            &[r#"{"type":"queue-operation","operation":"enqueue","content":"/"}"#],
        );
        set_session_mtime(&dir, "old-real", 60);
        set_session_mtime(&dir, "new-garbage", 1);
        assert_eq!(
            last_session_model_impl(tmp.path(), "proj", |_| true),
            Some("claude-opus-4-8".to_string())
        );
    }

    #[test]
    fn last_session_model_walks_past_a_predicate_rejected_model() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            "old-claude",
            &[r#"{"type":"system","subtype":"init","model":"claude-sonnet-5"}"#],
        );
        write_session(
            &dir,
            "new-foreign",
            &[r#"{"type":"assistant","message":{"model":"unsloth/qwen-x"}}"#],
        );
        set_session_mtime(&dir, "old-claude", 60);
        set_session_mtime(&dir, "new-foreign", 1);
        assert_eq!(
            last_session_model_impl(tmp.path(), "proj", |m| m.starts_with("claude-")),
            Some("claude-sonnet-5".to_string())
        );
        assert_eq!(
            last_session_model_impl(tmp.path(), "proj", |_| true),
            Some("unsloth/qwen-x".to_string())
        );
    }

    #[test]
    fn last_session_model_scan_is_capped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            "beyond-cap",
            &[r#"{"type":"system","subtype":"init","model":"claude-opus-4-8"}"#],
        );
        set_session_mtime(&dir, "beyond-cap", 10_000);
        for i in 0..LAST_SESSION_MODEL_SCAN_CAP {
            let id = format!("garbage-{i}");
            write_session(&dir, &id, &[r#"{"type":"result"}"#]);
            set_session_mtime(&dir, &id, 100 + i as u64);
        }
        assert_eq!(last_session_model_impl(tmp.path(), "proj", |_| true), None);
    }

    #[test]
    fn last_session_model_skips_the_synthetic_control_reply_model() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            "s1",
            &[
                r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
                r#"{"type":"assistant","message":{"model":"<synthetic>"}}"#,
            ],
        );
        assert_eq!(
            last_session_model_impl(tmp.path(), "proj", |_| true),
            Some("claude-fable-5".to_string())
        );
    }

    fn session_title_capture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/cc-session-title.sanitized.json"
        ))
        .unwrap()
    }

    fn capture_lines(value: &serde_json::Value) -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(serde_json::Value::to_string)
            .collect()
    }

    #[test]
    fn read_session_title_prefers_the_custom_title_over_the_ai_title() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let ai = ai_title_line("Auth login fix");
        let custom = custom_title_line("Auth fix");
        write_session(
            &dir,
            TITLED_SESSION_ID,
            &[FIRST_QUESTION, ai.as_str(), REPLY, custom.as_str()],
        );
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", TITLED_SESSION_ID)
                .unwrap()
                .as_deref(),
            Some("Auth fix")
        );
    }

    #[test]
    fn read_session_title_is_none_without_a_title_line_a_file_or_a_valid_id() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(&dir, TITLED_SESSION_ID, &[FIRST_QUESTION, REPLY]);
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", TITLED_SESSION_ID).unwrap(),
            None
        );
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", "abcdef01-2345-6789-abcd-ef0123456780")
                .unwrap(),
            None,
            "a session file that does not exist yet is a session without a title, not a read failure"
        );
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", "../etc/passwd").unwrap(),
            None
        );
        assert_eq!(
            read_session_title_impl(tmp.path(), "other", TITLED_SESSION_ID).unwrap(),
            None
        );
    }

    #[test]
    fn read_session_title_reads_the_latest_title_from_the_tail_of_a_long_session() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let mut lines = vec![FIRST_QUESTION.to_string(), ai_title_line("Early")];
        lines.extend(std::iter::repeat_n(REPLY.to_string(), MAX_SCAN_LINES * 2));
        lines.push(custom_title_line("Late"));
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_session(&dir, TITLED_SESSION_ID, &refs);
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", TITLED_SESSION_ID)
                .unwrap()
                .as_deref(),
            Some("Late")
        );
    }

    #[test]
    fn an_over_long_head_line_is_skipped_and_the_lines_after_it_are_still_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let over_long = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{}"}}}}"#,
            "x".repeat(MAX_HEAD_LINE_BYTES * 3)
        );
        let title = ai_title_line("After the long line");
        write_session(
            &dir,
            TITLED_SESSION_ID,
            &[FIRST_QUESTION, over_long.as_str(), title.as_str()],
        );
        let path = dir.join(format!("{TITLED_SESSION_ID}.jsonl"));
        let mut longest = 0;
        let scan = scan_head_and_tail(&path, |line| longest = longest.max(line.len())).unwrap();
        assert!(longest <= MAX_HEAD_LINE_BYTES);
        assert_eq!(scan.titles.label().as_deref(), Some("After the long line"));
        assert!(!scan.head_saw_whole_file);
    }

    #[test]
    fn the_head_line_reader_skips_an_over_long_line_without_losing_the_next_one() {
        let mut input = "y".repeat(MAX_HEAD_LINE_BYTES * 2 + 7).into_bytes();
        input.extend_from_slice(b"\nnext\r\nlast");
        let mut reader = BufReader::with_capacity(512, std::io::Cursor::new(input));
        assert!(matches!(
            read_head_line(&mut reader).unwrap(),
            HeadLine::TooLong
        ));
        assert!(matches!(read_head_line(&mut reader).unwrap(), HeadLine::Text(t) if t == "next"));
        assert!(matches!(read_head_line(&mut reader).unwrap(), HeadLine::Text(t) if t == "last"));
        assert!(matches!(
            read_head_line(&mut reader).unwrap(),
            HeadLine::End
        ));
    }

    #[test]
    fn a_head_line_of_exactly_the_cap_is_read_whole() {
        let line = "z".repeat(MAX_HEAD_LINE_BYTES);
        let mut input = line.clone().into_bytes();
        input.push(b'\n');
        let mut reader = BufReader::new(std::io::Cursor::new(input));
        assert!(matches!(read_head_line(&mut reader).unwrap(), HeadLine::Text(t) if t == line));
    }

    #[test]
    fn a_persisted_title_is_written_twice_and_read_once() {
        let capture = session_title_capture();
        let lines = capture["generate_session_title"]["transcript_lines_after_first_turn"]
            .as_array()
            .unwrap();
        assert_eq!(lines.len(), 2);
        let session_id = lines[0]["sessionId"].as_str().unwrap();
        let (first, second) = (lines[0].to_string(), lines[1].to_string());
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            session_id,
            &[FIRST_QUESTION, first.as_str(), REPLY, second.as_str()],
        );
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", session_id)
                .unwrap()
                .as_deref(),
            Some("Auth login fix 2")
        );
    }

    #[test]
    fn the_rename_capture_titles_the_session_and_rebuilds_a_multi_word_chip() {
        let capture = session_title_capture();
        let session_id = capture["rename"]["transcript_lines"][0]["sessionId"]
            .as_str()
            .unwrap();
        let mut lines = vec![FIRST_QUESTION.to_string(), REPLY.to_string()];
        lines.extend(capture_lines(
            &capture["generate_session_title"]["transcript_lines_after_first_turn"],
        ));
        lines.extend(capture_lines(&capture["rename"]["transcript_lines"]));
        lines.extend(capture_lines(
            &capture["rename"]["bare"]["transcript_lines"],
        ));
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(&dir, session_id, &refs);

        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", session_id)
                .unwrap()
                .as_deref(),
            Some("Auth fix"),
            "the custom title written by /rename wins over the AI title"
        );
        let transcript = claude_code_conversation(tmp.path(), "proj", session_id).unwrap();
        let chips: Vec<(String, String)> = transcript
            .iter()
            .filter_map(|m| match m.blocks.as_deref() {
                Some([HistoryBlock::ControlChip { command, argument }]) => {
                    Some((command.clone(), argument.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            chips,
            vec![("rename".to_string(), "Auth fix".to_string())],
            "the typed /rename Auth fix is rebuilt as a chip; the bare /rename is no chip"
        );
        assert!(
            transcript.iter().any(|m| m.role == HistoryRole::User
                && m.content == "/rename"
                && m.blocks
                    .as_deref()
                    .is_some_and(|b| matches!(b, [HistoryBlock::Text { .. }]))),
            "the bare /rename entry comes back as the typed line, like any other command"
        );
        assert!(
            transcript
                .iter()
                .all(|m| !m.content.contains("Session renamed")),
            "Claude Code's confirmation is not a message"
        );
    }

    #[test]
    fn agent_name_lines_are_not_read_as_a_title() {
        let capture = session_title_capture();
        let agent = capture["rename"]["transcript_lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|line| line["type"] == "agent-name")
            .expect("/rename also writes an agent-name line")
            .to_string();
        assert!(agent.contains("\"agentName\":\"Auth fix\""));
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        write_session(
            &dir,
            TITLED_SESSION_ID,
            &[FIRST_QUESTION, agent.as_str(), REPLY],
        );
        assert_eq!(
            read_session_title_impl(tmp.path(), "proj", TITLED_SESSION_ID).unwrap(),
            None
        );
    }
}
