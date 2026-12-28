use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use speedwave_runtime::api::consts;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConversationSummary {
    pub session_id: String,
    pub timestamp: Option<String>,
    pub title: Option<String>,
    pub preview: String,
    pub message_count: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "type")]
pub enum MessageBlock {
    #[serde(rename = "text")]
    Text { content: String },
    #[serde(rename = "thinking")]
    Thinking { content: String },
    #[serde(rename = "tool_use")]
    ToolUse {
        tool_id: String,
        tool_name: String,
        input: String,
        result: Option<String>,
        is_error: bool,
        #[serde(default)]
        activities: Vec<crate::chat::SubagentCall>,
    },
    #[serde(rename = "error")]
    Error { content: String },
    #[serde(rename = "control_chip")]
    ControlChip { command: String, argument: String },
    #[serde(rename = "turn_origin")]
    TurnOrigin { origin: crate::chat::TurnOrigin },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConversationMessage {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<MessageBlock>>,
    pub timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::chat::TurnUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_ids: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConversationTranscript {
    pub session_id: String,
    pub messages: Vec<ConversationMessage>,
}

pub(crate) fn sessions_dir_impl(data_dir: &Path, project: &str) -> PathBuf {
    let projects_dir =
        speedwave_runtime::api::claude_home::claude_config_dir(data_dir, project).join("projects");
    resolve_workspace_dir(&projects_dir)
}

fn resolve_workspace_dir(projects_dir: &Path) -> PathBuf {
    let default = projects_dir.join("-workspace");
    if default.is_dir() {
        return default;
    }
    if projects_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(projects_dir) {
            let mut candidates: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            if candidates.len() == 1 {
                log::info!(
                    "workspace dir fallback: using '{}' (only subdir in '{}')",
                    candidates[0].display(),
                    projects_dir.display()
                );
                return candidates.remove(0);
            }
            if candidates.len() > 1 {
                candidates.sort_by(|a, b| {
                    let ma = a.metadata().and_then(|m| m.modified()).ok();
                    let mb = b.metadata().and_then(|m| m.modified()).ok();
                    mb.cmp(&ma).then_with(|| a.cmp(b))
                });
                log::warn!(
                    "multiple project dirs in '{}', using newest: '{}'",
                    projects_dir.display(),
                    candidates[0].display()
                );
                return candidates.remove(0);
            }
        }
    }
    default
}

pub fn validate_session_id(id: &str) -> anyhow::Result<()> {
    validate_session_id_impl(id)
}

fn validate_session_id_impl(id: &str) -> anyhow::Result<()> {
    let parts: Vec<&str> = id.split('-').collect();
    if parts.len() != 5 {
        anyhow::bail!("invalid session id: expected UUID format");
    }
    let expected_lens = [8, 4, 4, 4, 12];
    for (part, &expected_len) in parts.iter().zip(&expected_lens) {
        if part.len() != expected_len {
            anyhow::bail!("invalid session id: wrong segment length");
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            anyhow::bail!("invalid session id: non-hex or uppercase character");
        }
    }
    Ok(())
}

fn parse_jsonl_line(line: &str) -> Option<serde_json::Value> {
    match serde_json::from_str(line) {
        Ok(v) => Some(v),
        Err(e) => {
            log::debug!("skipping malformed JSONL line: {e}");
            None
        }
    }
}

#[derive(Default)]
struct TranscriptDedupe {
    last_assistant_content: Option<String>,
    calls: HashMap<String, (usize, usize)>,
}

impl TranscriptDedupe {
    fn admit(
        &mut self,
        parsed: &serde_json::Value,
        msg: &ConversationMessage,
        position: usize,
    ) -> bool {
        let tool_ids: Vec<(usize, &str)> = if crate::chat::is_sidechain_event(parsed) {
            Vec::new()
        } else {
            msg.blocks
                .iter()
                .flatten()
                .enumerate()
                .filter_map(|(index, block)| match block {
                    MessageBlock::ToolUse { tool_id, .. } if !tool_id.is_empty() => {
                        Some((index, tool_id.as_str()))
                    }
                    _ => None,
                })
                .collect()
        };
        if msg.role == "assistant" {
            let has_new_call = tool_ids.iter().any(|(_, id)| !self.calls.contains_key(*id));
            let repeats_previous = self
                .last_assistant_content
                .as_ref()
                .is_some_and(|prev| prev.contains(&msg.content));
            if !has_new_call && repeats_previous {
                return false;
            }
            self.last_assistant_content = Some(msg.content.clone());
        } else {
            self.last_assistant_content = None;
        }
        for (index, tool_id) in tool_ids {
            self.calls
                .entry(tool_id.to_string())
                .or_insert((position, index));
        }
        true
    }
}

#[derive(Default)]
struct HeadTally {
    last_timestamp: Option<String>,
    preview: String,
    message_count: usize,
    user_message_count: usize,
    previous: Option<ConversationMessage>,
    dedupe: TranscriptDedupe,
}

impl HeadTally {
    fn record(&mut self, line: &str) {
        let Some((parsed, msg)) = counted_candidate(line) else {
            return;
        };
        if is_control_chip_user(&msg) || is_turn_origin_message(&msg) {
            self.previous = None;
        } else if self.admits(&parsed, &msg) {
            self.count(msg);
        }
    }

    fn admits(&mut self, parsed: &serde_json::Value, msg: &ConversationMessage) -> bool {
        !is_synthetic_chip_reply(msg) && self.dedupe.admit(parsed, msg, self.message_count)
    }

    fn count(&mut self, msg: ConversationMessage) {
        if !self.previous.as_ref().is_some_and(|p| joins_turn(p, &msg)) {
            self.message_count += 1;
        }
        if msg.role == "user" {
            self.user_message_count += 1;
        }
        if msg.timestamp.is_some() {
            self.last_timestamp.clone_from(&msg.timestamp);
        }
        if self.preview.is_empty() && msg.role == "user" {
            self.preview = truncate_preview(&msg.content, LABEL_MAX_CHARS);
        }
        self.previous = Some(msg);
    }
}

fn counted_candidate(line: &str) -> Option<(serde_json::Value, ConversationMessage)> {
    let parsed = parse_jsonl_line(line).filter(|p| !crate::chat::is_sidechain_event(p));
    let msg = parsed.as_ref().and_then(parse_jsonl_entry);
    parsed.zip(msg)
}

fn is_control_chip_user(msg: &ConversationMessage) -> bool {
    msg.role == "user"
        && speedwave_runtime::api::slash::parse_control_command(&msg.content).is_some()
}

fn is_synthetic_chip_reply(msg: &ConversationMessage) -> bool {
    msg.role == "assistant" && msg.model.as_deref() == Some(crate::session_model::SYNTHETIC_MODEL)
}

fn parse_jsonl_entry(parsed: &serde_json::Value) -> Option<ConversationMessage> {
    let msg_type = parsed["type"].as_str().unwrap_or("");

    if msg_type == "user" {
        if let Some(origin) = self_started_turn_origin(parsed) {
            return Some(turn_origin_message(parsed, origin));
        }
        let meta_reason = if parsed["isMeta"].as_bool().unwrap_or(false) {
            Some("isMeta")
        } else if parsed["message"]["isMeta"].as_bool().unwrap_or(false) {
            Some("message.isMeta")
        } else {
            None
        };
        if let Some(line) = command_line_from_synthetic_entry(parsed, meta_reason.is_some()) {
            return Some(command_line_message(parsed, line));
        }
        let reason =
            meta_reason.or_else(|| is_synthetic_user_entry(parsed).then_some("synthetic-content"));
        if let Some(reason) = reason {
            log::debug!(
                "skipping synthetic user JSONL entry reason={reason} uuid={}",
                parsed["uuid"].as_str().unwrap_or("?")
            );
            return None;
        }
    }

    match msg_type {
        "user" => parse_user_message(parsed),
        "assistant" => parse_assistant_message(parsed),
        "result" => parse_result_message(parsed),
        _ => None,
    }
}

const MAX_SCAN_LINES: usize = 50;
const MAX_HEAD_LINE_BYTES: usize = 1024 * 1024;
const TAIL_READ_BYTES: u64 = 64 * 1024;
const LABEL_MAX_CHARS: usize = 200;

#[derive(Default)]
struct SessionTitles {
    custom: Option<String>,
    ai: Option<String>,
    malformed: bool,
}

impl SessionTitles {
    fn record(&mut self, line: &str) {
        if !line.contains("-title") {
            return;
        }
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        let (slot, key) = match parsed["type"].as_str() {
            Some("custom-title") => (&mut self.custom, "customTitle"),
            Some("ai-title") => (&mut self.ai, "aiTitle"),
            _ => return,
        };
        match parsed[key].as_str() {
            Some(title) => *slot = Some(title.to_string()),
            None => self.malformed = true,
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

struct TailScan {
    timestamp: Option<String>,
    titles: SessionTitles,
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

fn self_started_turn_origin(parsed: &serde_json::Value) -> Option<crate::chat::TurnOrigin> {
    if parsed["promptSource"].as_str() != Some("system") {
        return None;
    }
    match parsed["turnOrigin"].as_str()? {
        "scheduled" => Some(crate::chat::TurnOrigin::Scheduled),
        "task_notification" => Some(crate::chat::TurnOrigin::TaskNotification),
        _ => None,
    }
}

fn turn_origin_message(
    parsed: &serde_json::Value,
    origin: crate::chat::TurnOrigin,
) -> ConversationMessage {
    ConversationMessage {
        role: "user".to_string(),
        content: String::new(),
        blocks: Some(vec![MessageBlock::TurnOrigin { origin }]),
        timestamp: parsed["timestamp"].as_str().map(String::from),
        uuid: parsed["uuid"].as_str().map(String::from),
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn is_synthetic_user_entry(parsed: &serde_json::Value) -> bool {
    let content = &parsed["message"]["content"];
    if let Some(s) = content.as_str() {
        text_is_synthetic(s)
    } else if let Some(arr) = content.as_array() {
        arr.iter()
            .filter(|b| b["type"].as_str() == Some("text"))
            .filter_map(|b| b["text"].as_str())
            .any(text_is_synthetic)
    } else {
        false
    }
}

fn text_is_synthetic(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.starts_with("<command-name>")
        || trimmed.starts_with("<command-message>")
        || trimmed.starts_with("<command-args>")
        || trimmed.starts_with("<command-result>")
        || trimmed.starts_with("<local-command-stdout>")
        || trimmed.starts_with("<local-command-stderr>")
        || trimmed.starts_with("Commands are in the form `/command [args]`")
}

fn command_line_from_synthetic_entry(parsed: &serde_json::Value, is_meta: bool) -> Option<String> {
    let content = &parsed["message"]["content"];
    let text = match content.as_str() {
        Some(s) => s.to_string(),
        None => content
            .as_array()?
            .iter()
            .filter(|b| b["type"].as_str() == Some("text"))
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    if !text_is_synthetic(&text) {
        return None;
    }
    let name = tag_body(&text, "command-name")?.trim();
    if name.is_empty() {
        return None;
    }
    let args = tag_body(&text, "command-args").unwrap_or("").trim();
    let line = if args.is_empty() {
        name.to_string()
    } else {
        format!("{name} {args}")
    };
    let is_control = speedwave_runtime::api::slash::parse_control_command(&line).is_some();
    (is_control || !is_meta).then_some(line)
}

fn tag_body<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{tag}>"))? + start;
    Some(&text[start..end])
}

fn command_line_message(parsed: &serde_json::Value, line: String) -> ConversationMessage {
    ConversationMessage {
        role: "user".to_string(),
        content: line.clone(),
        blocks: Some(vec![MessageBlock::Text { content: line }]),
        timestamp: parsed["timestamp"].as_str().map(String::from),
        uuid: parsed["uuid"].as_str().map(String::from),
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn parse_user_message(parsed: &serde_json::Value) -> Option<ConversationMessage> {
    let message = &parsed["message"];
    let content = &message["content"];
    let timestamp = parsed["timestamp"].as_str().map(String::from);
    let uuid = parsed["uuid"].as_str().map(String::from);

    if let Some(text) = content.as_str() {
        if text.is_empty() {
            return None;
        }
        return Some(ConversationMessage {
            role: "user".to_string(),
            content: text.to_string(),
            blocks: Some(vec![MessageBlock::Text {
                content: text.to_string(),
            }]),
            timestamp,
            uuid,
            model: None,
            usage: None,
            response_ids: None,
        });
    }

    if let Some(raw_blocks) = content.as_array() {
        let has_non_tool_result = raw_blocks
            .iter()
            .any(|b| b["type"].as_str().unwrap_or("") != "tool_result");
        if !has_non_tool_result {
            return None;
        }

        let mut text_parts = Vec::new();
        let mut rich_blocks = Vec::new();
        for block in raw_blocks {
            let block_type = block["type"].as_str().unwrap_or("");
            if block_type == "text" {
                if let Some(t) = block["text"].as_str() {
                    text_parts.push(t.to_string());
                    rich_blocks.push(MessageBlock::Text {
                        content: t.to_string(),
                    });
                }
            }
        }

        if text_parts.is_empty() {
            return None;
        }

        return Some(ConversationMessage {
            role: "user".to_string(),
            content: text_parts.join("\n"),
            blocks: Some(rich_blocks),
            timestamp,
            uuid,
            model: None,
            usage: None,
            response_ids: None,
        });
    }

    None
}

fn parse_assistant_message(parsed: &serde_json::Value) -> Option<ConversationMessage> {
    let message = &parsed["message"];
    let content = &message["content"];
    let timestamp = parsed["timestamp"].as_str().map(String::from);
    let line_uuid = parsed["uuid"].as_str().map(String::from);

    let raw_blocks = content.as_array()?;

    let mut rich_blocks = Vec::new();
    for block in raw_blocks {
        let block_type = block["type"].as_str().unwrap_or("");
        match block_type {
            "text" => {
                if let Some(t) = block["text"].as_str() {
                    rich_blocks.push(MessageBlock::Text {
                        content: t.to_string(),
                    });
                }
            }
            "thinking" => {
                if let Some(t) = block["thinking"].as_str() {
                    rich_blocks.push(MessageBlock::Thinking {
                        content: t.to_string(),
                    });
                }
            }
            "tool_use" => {
                if let Some(name) = block["name"].as_str() {
                    rich_blocks.push(MessageBlock::ToolUse {
                        tool_id: block["id"].as_str().unwrap_or_default().to_string(),
                        tool_name: name.to_string(),
                        input: block["input"].to_string(),
                        result: None,
                        is_error: false,
                        activities: Vec::new(),
                    });
                }
            }
            _ => {}
        }
    }

    if rich_blocks.is_empty() {
        return None;
    }

    let model = message["model"].as_str().map(String::from);
    let main_thread = !crate::chat::is_sidechain_event(parsed);
    let response_id = message["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(String::from);
    let (uuid, response_ids, usage) = if main_thread {
        (
            response_id.clone().or(line_uuid),
            Some(response_id.into_iter().collect::<Vec<_>>()),
            message
                .get("usage")
                .and_then(crate::chat::turn_usage_from_jsonl),
        )
    } else {
        (line_uuid, None, None)
    };

    Some(ConversationMessage {
        role: "assistant".to_string(),
        content: assistant_flat_content(&rich_blocks),
        blocks: Some(rich_blocks),
        timestamp,
        uuid,
        model,
        usage,
        response_ids,
    })
}

fn assistant_flat_content(blocks: &[MessageBlock]) -> String {
    let parts: Vec<String> = blocks
        .iter()
        .filter_map(|block| match block {
            MessageBlock::Text { content } => Some(content.clone()),
            MessageBlock::ToolUse { tool_name, .. } => Some(format!("[Tool: {tool_name}]")),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        "[thinking]".to_string()
    } else {
        parts.join("\n")
    }
}

fn parse_result_message(parsed: &serde_json::Value) -> Option<ConversationMessage> {
    let is_error = parsed["is_error"].as_bool().unwrap_or(false);
    let result_text = parsed["result"].as_str().unwrap_or("");

    if result_text.trim().is_empty() {
        return None;
    }

    let timestamp = parsed["timestamp"].as_str().map(String::from);
    let uuid = None;

    if is_error {
        return Some(ConversationMessage {
            role: "assistant".to_string(),
            content: result_text.to_string(),
            blocks: Some(vec![MessageBlock::Error {
                content: result_text.to_string(),
            }]),
            timestamp,
            uuid: uuid.clone(),
            model: None,
            usage: None,
            response_ids: None,
        });
    }

    Some(ConversationMessage {
        role: "assistant".to_string(),
        content: result_text.to_string(),
        blocks: Some(vec![MessageBlock::Text {
            content: result_text.to_string(),
        }]),
        timestamp,
        uuid,
        model: None,
        usage: None,
        response_ids: None,
    })
}

fn attach_tool_results(
    parsed: &serde_json::Value,
    messages: &mut [ConversationMessage],
    calls: &HashMap<String, (usize, usize)>,
) {
    let Some(blocks) = parsed["message"]["content"].as_array() else {
        return;
    };
    let main_thread = !crate::chat::is_sidechain_event(parsed);
    for block in blocks
        .iter()
        .filter(|b| b["type"].as_str() == Some("tool_result"))
    {
        let tool_use_id = block["tool_use_id"].as_str().unwrap_or_default();
        let call = match calls.get(tool_use_id) {
            Some(&(message, index)) if main_thread => messages
                .get_mut(message)
                .and_then(|m| m.blocks.as_mut())
                .and_then(|blocks| blocks.get_mut(index)),
            _ => None,
        };
        match call {
            Some(MessageBlock::ToolUse {
                result, is_error, ..
            }) => {
                *result = Some(crate::chat::tool_result_text(block));
                *is_error = block["is_error"].as_bool().unwrap_or(false);
            }
            _ => log::debug!(
                "skipping tool_result without a matching main-thread tool_use tool_use_id={tool_use_id}"
            ),
        }
    }
}

const MAX_TRANSCRIPT_LINES: usize = 10_000;

fn read_subagent_calls(session_dir: &Path) -> HashMap<String, Vec<crate::chat::SubagentCall>> {
    let mut by_parent: HashMap<String, Vec<crate::chat::SubagentCall>> = HashMap::new();
    let Ok(entries) = fs::read_dir(session_dir.join("subagents")) else {
        return by_parent;
    };
    let mut metas: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".meta.json"))
        })
        .collect();
    metas.sort();
    for meta_path in metas {
        let parent = fs::read_to_string(&meta_path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|meta| meta["toolUseId"].as_str().map(String::from))
            .filter(|id| !id.is_empty());
        let Some(parent) = parent else {
            continue;
        };
        let transcript = meta_path.with_file_name(
            meta_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .replace(".meta.json", ".jsonl"),
        );
        let Ok(file) = fs::File::open(&transcript) else {
            log::debug!(
                "subagent has no transcript file next to {}",
                meta_path.display()
            );
            continue;
        };
        let calls = BufReader::new(file)
            .lines()
            .take(MAX_TRANSCRIPT_LINES)
            .map_while(Result::ok)
            .filter_map(|line| parse_jsonl_line(&line))
            .filter(|parsed| parsed["type"].as_str() == Some("assistant"))
            .flat_map(|parsed| crate::chat::subagent_calls(&parsed));
        by_parent.entry(parent).or_default().extend(calls);
    }
    by_parent
}

fn attach_subagent_calls(
    messages: &mut [ConversationMessage],
    mut by_parent: HashMap<String, Vec<crate::chat::SubagentCall>>,
) {
    for message in messages {
        for block in message.blocks.iter_mut().flatten() {
            if let MessageBlock::ToolUse {
                tool_id,
                activities,
                ..
            } = block
            {
                if let Some(calls) = by_parent.remove(tool_id.as_str()) {
                    *activities = calls;
                }
            }
        }
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let char_count = s.chars().count();
    if char_count <= max_chars {
        return s.to_string();
    }
    let end: String = s.chars().take(max_chars).collect();
    format!("{end}...")
}

fn fold_history_control_chips(messages: &mut Vec<ConversationMessage>) {
    let mut i = 0;
    while i < messages.len() {
        let chip = match messages[i].blocks.as_deref() {
            Some([MessageBlock::Text { content }]) if is_control_chip_user(&messages[i]) => {
                speedwave_runtime::api::slash::parse_control_command(content)
                    .map(|(command, argument)| (command.to_string(), argument.to_string()))
            }
            _ => None,
        };
        let Some((command, argument)) = chip else {
            i += 1;
            continue;
        };
        messages[i].blocks = Some(vec![MessageBlock::ControlChip { command, argument }]);

        let next_is_synthetic = messages.get(i + 1).is_some_and(is_synthetic_chip_reply);
        if next_is_synthetic {
            messages.remove(i + 1);
        }
        i += 1;
    }
}

pub fn list_conversations(project: &str) -> anyhow::Result<Vec<ConversationSummary>> {
    list_conversations_impl(consts::data_dir(), project)
}

fn list_conversations_impl(
    data_dir: &Path,
    project: &str,
) -> anyhow::Result<Vec<ConversationSummary>> {
    let dir = sessions_dir_impl(data_dir, project);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut summaries = Vec::new();
    let mut malformed_title_sessions: usize = 0;

    let entries =
        fs::read_dir(&dir).map_err(|e| anyhow::anyhow!("cannot read sessions dir: {e}"))?;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                log::debug!("skipping unreadable dir entry: {e}");
                continue;
            }
        };
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }

        let session_id = match path.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };

        if validate_session_id_impl(&session_id).is_err() {
            continue;
        }

        let mut tally = HeadTally::default();

        let scan = match scan_head_and_tail(&path, |line| tally.record(line)) {
            Ok(scan) => scan,
            Err(e) => {
                log::debug!("cannot read session file {}: {e}", path.display());
                continue;
            }
        };
        let HeadTally {
            mut last_timestamp,
            preview,
            message_count,
            user_message_count,
            ..
        } = tally;
        if scan.tail_timestamp.is_some() {
            last_timestamp = scan.tail_timestamp;
        }
        let titles = scan.titles;
        let head_saw_whole_file = scan.head_saw_whole_file;

        if message_count == 0 {
            continue;
        }

        if head_saw_whole_file
            && user_message_count == 1
            && speedwave_runtime::api::slash::is_bare_slash(&preview)
        {
            continue;
        }

        if titles.malformed {
            malformed_title_sessions += 1;
        }
        summaries.push(ConversationSummary {
            session_id,
            timestamp: last_timestamp,
            title: titles.label(),
            preview,
            message_count,
        });
    }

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

pub(crate) fn read_session_title(
    project: &str,
    session_id: &str,
) -> std::io::Result<Option<String>> {
    read_session_title_impl(consts::data_dir(), project, session_id)
}

fn read_session_title_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> std::io::Result<Option<String>> {
    if validate_session_id_impl(session_id).is_err() {
        return Ok(None);
    }
    let path = sessions_dir_impl(data_dir, project).join(format!("{session_id}.jsonl"));
    match scan_head_and_tail(&path, |_| {}) {
        Ok(scan) => Ok(scan.titles.label()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => {
            log::debug!("cannot read the title of {}: {e}", path.display());
            Err(e)
        }
    }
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

fn is_turn_origin_message(msg: &ConversationMessage) -> bool {
    matches!(
        msg.blocks.as_deref(),
        Some([MessageBlock::TurnOrigin { .. }])
    )
}

pub fn get_conversation(project: &str, session_id: &str) -> anyhow::Result<ConversationTranscript> {
    get_conversation_impl(consts::data_dir(), project, session_id)
}

fn get_conversation_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<ConversationTranscript> {
    validate_session_id_impl(session_id)?;

    let path = sessions_dir_impl(data_dir, project).join(format!("{session_id}.jsonl"));
    let file = fs::File::open(&path)
        .map_err(|e| anyhow::anyhow!("cannot read session {session_id}: {e}"))?;

    let reader = BufReader::new(file);
    let mut messages: Vec<ConversationMessage> = Vec::new();
    let mut dedupe = TranscriptDedupe::default();
    for line in reader.lines().take(MAX_TRANSCRIPT_LINES) {
        let line = line.map_err(|e| anyhow::anyhow!("io error reading session: {e}"))?;
        let Some(parsed) = parse_jsonl_line(&line) else {
            continue;
        };
        attach_tool_results(&parsed, &mut messages, &dedupe.calls);
        if crate::chat::is_sidechain_event(&parsed) {
            continue;
        }
        if let Some(msg) = parse_jsonl_entry(&parsed) {
            if dedupe.admit(&parsed, &msg, messages.len()) {
                messages.push(msg);
            }
        }
    }

    fold_history_control_chips(&mut messages);
    fold_assistant_turns(&mut messages);
    attach_subagent_calls(
        &mut messages,
        read_subagent_calls(&sessions_dir_impl(data_dir, project).join(session_id)),
    );

    Ok(ConversationTranscript {
        session_id: session_id.to_string(),
        messages,
    })
}

fn fold_assistant_turns(messages: &mut Vec<ConversationMessage>) {
    let mut folded: Vec<ConversationMessage> = Vec::with_capacity(messages.len());
    for message in messages.drain(..) {
        match folded.last_mut() {
            Some(turn) if joins_turn(turn, &message) => absorb_response(turn, message),
            _ => folded.push(message),
        }
    }
    *messages = folded;
}

fn joins_turn(previous: &ConversationMessage, next: &ConversationMessage) -> bool {
    is_turn_response(previous) && is_turn_response(next)
}

fn is_turn_response(message: &ConversationMessage) -> bool {
    message.role == "assistant" && message.response_ids.is_some()
}

fn absorb_response(turn: &mut ConversationMessage, next: ConversationMessage) {
    let turn_ids = turn.response_ids.get_or_insert_with(Vec::new);
    let next_ids = next.response_ids.unwrap_or_default();
    let already_counted = if next_ids.is_empty() {
        turn.usage.is_some()
    } else {
        next_ids.iter().all(|id| turn_ids.contains(id))
    };
    for id in next_ids {
        if !turn_ids.contains(&id) {
            turn_ids.push(id);
        }
    }
    if !already_counted {
        turn.usage = match (turn.usage, next.usage) {
            (Some(counted), Some(added)) => Some(counted.plus(added)),
            (counted, added) => counted.or(added),
        };
    }
    turn.blocks
        .get_or_insert_with(Vec::new)
        .extend(next.blocks.unwrap_or_default());
    turn.content = assistant_flat_content(turn.blocks.as_deref().unwrap_or_default());
    turn.timestamp = next.timestamp.or(turn.timestamp.take());
    turn.uuid = next.uuid.or(turn.uuid.take());
    turn.model = next.model.or(turn.model.take());
}

pub fn get_project_memory(project: &str) -> anyhow::Result<String> {
    get_project_memory_impl(consts::data_dir(), project)
}

fn get_project_memory_impl(data_dir: &Path, project: &str) -> anyhow::Result<String> {
    let path = sessions_dir_impl(data_dir, project)
        .join("memory")
        .join("MEMORY.md");
    match fs::read_to_string(&path) {
        Ok(content) => Ok(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(anyhow::anyhow!("cannot read project memory: {e}")),
    }
}

pub fn delete_conversation(project: &str, session_id: &str) -> anyhow::Result<()> {
    delete_conversation_impl(consts::data_dir(), project, session_id)
}

fn delete_conversation_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<()> {
    validate_session_id_impl(session_id)?;
    let path = sessions_dir_impl(data_dir, project).join(format!("{session_id}.jsonl"));
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("cannot delete session {session_id}: {e}")),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResumeSnapshot {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_cost: Option<f64>,
    pub model: Option<String>,
    pub context_usage: Option<crate::chat::TurnUsage>,
}

impl ResumeSnapshot {
    pub(crate) fn usage(&self) -> crate::chat::TurnUsage {
        crate::chat::TurnUsage {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
        }
    }

    fn with_usage(usage: crate::chat::TurnUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            ..Self::default()
        }
    }
}

pub fn compute_resume_snapshot(project: &str, session_id: &str) -> anyhow::Result<ResumeSnapshot> {
    compute_resume_snapshot_impl(consts::data_dir(), project, session_id)
}

const LAST_SESSION_MODEL_SCAN_CAP: usize = 20;

pub(crate) fn last_session_model_impl(
    data_dir: &Path,
    project: &str,
    accept: impl Fn(&str) -> bool,
) -> Option<String> {
    let dir = sessions_dir_impl(data_dir, project);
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

fn session_start_model(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    for line in BufReader::new(file)
        .lines()
        .take(10_000)
        .map_while(Result::ok)
    {
        let parsed: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let model = match parsed["type"].as_str().unwrap_or("") {
            "system" if parsed["subtype"].as_str() == Some("init") => parsed["model"].as_str(),
            "assistant" => parsed["message"]["model"].as_str(),
            _ => None,
        };
        match model {
            Some(m) if !m.is_empty() && m != crate::session_model::SYNTHETIC_MODEL => {
                return Some(m.to_string());
            }
            _ => {}
        }
    }
    None
}

const COST_STATE_LINE: &str = "cost-state";

const MAX_RESTORED_COST_USD: f64 = 1e9;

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

fn is_model_usage_key(key: &str) -> bool {
    !key.is_empty()
        && !key
            .chars()
            .any(|c| c.is_control() || is_unicode_format_char(c))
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

    fn usage(&self) -> crate::chat::TurnUsage {
        let total = |count: fn(&CostStateModelUsage) -> f64| -> u64 {
            self.model_usage.values().map(count).sum::<f64>().round() as u64
        };
        crate::chat::TurnUsage {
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

const RESUME_SCAN_CHUNK_BYTES: usize = 64 * 1024;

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

fn for_each_line_from_end(
    file: &mut fs::File,
    chunk_bytes: usize,
    mut visit: impl FnMut(&[u8]) -> std::ops::ControlFlow<()>,
) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut end = file.metadata()?.len();
    let mut tail: Vec<Vec<u8>> = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(chunk_bytes.max(1) as u64);
        let mut chunk = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk)?;
        end = start;
        let mut line_end = chunk.len();
        while let Some(newline) = chunk[..line_end].iter().rposition(|&b| b == b'\n') {
            let line = joined_line(&chunk[newline + 1..line_end], &mut tail);
            if visit(&line).is_break() {
                return Ok(());
            }
            line_end = newline;
        }
        chunk.truncate(line_end);
        tail.push(chunk);
    }
    let _ = visit(&joined_line(&[], &mut tail));
    Ok(())
}

fn compute_resume_snapshot_impl(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<ResumeSnapshot> {
    validate_session_id_impl(session_id)?;

    let path = sessions_dir_impl(data_dir, project).join(format!("{session_id}.jsonl"));
    let mut file = fs::File::open(&path)
        .map_err(|e| anyhow::anyhow!("cannot read session {session_id}: {e}"))?;

    resume_snapshot_from_end(&mut file, session_id, RESUME_SCAN_CHUNK_BYTES)
}

fn resume_snapshot_from_end(
    file: &mut fs::File,
    session_id: &str,
    chunk_bytes: usize,
) -> anyhow::Result<ResumeSnapshot> {
    use std::ops::ControlFlow;

    let mut cost_state: Option<CostState> = None;
    let mut cost_state_model: Option<String> = None;
    let mut context_usage: Option<crate::chat::TurnUsage> = None;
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
            "assistant" if !crate::chat::is_sidechain_event(&parsed) => {
                if tracker.resolve().is_none() {
                    if let Some(model) = parsed["message"]["model"].as_str() {
                        tracker.observe_assistant(model);
                    }
                }
                if context_usage.is_none() {
                    context_usage = crate::chat::turn_usage_from_jsonl(&parsed["message"]["usage"])
                        .filter(|u| *u != crate::chat::TurnUsage::default());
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

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;

    fn parse_jsonl_message(line: &str) -> Option<ConversationMessage> {
        parse_jsonl_entry(&parse_jsonl_line(line)?)
    }

    fn setup_sessions_dir(data_dir: &Path, project: &str) -> PathBuf {
        let dir = sessions_dir_impl(data_dir, project);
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

    fn user_msg(uuid: &str, content: &str) -> ConversationMessage {
        ConversationMessage {
            role: "user".to_string(),
            content: content.to_string(),
            blocks: Some(vec![MessageBlock::Text {
                content: content.to_string(),
            }]),
            timestamp: None,
            uuid: Some(uuid.to_string()),
            model: None,
            usage: None,
            response_ids: None,
        }
    }

    fn assistant_msg(model: Option<&str>, content: &str) -> ConversationMessage {
        ConversationMessage {
            role: "assistant".to_string(),
            content: content.to_string(),
            blocks: Some(vec![MessageBlock::Text {
                content: content.to_string(),
            }]),
            timestamp: None,
            uuid: None,
            model: model.map(str::to_string),
            usage: None,
            response_ids: None,
        }
    }

    #[test]
    fn fold_history_control_chips_converts_matching_user_text() {
        let mut messages = vec![user_msg("u1", "/model claude-sonnet-5")];
        fold_history_control_chips(&mut messages);
        match &messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::ControlChip { command, argument } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "claude-sonnet-5");
            }
            other => panic!("expected ControlChip, got {other:?}"),
        }
    }

    #[test]
    fn fold_history_control_chips_removes_paired_synthetic_reply() {
        let mut messages = vec![
            user_msg("u1", "/model claude-sonnet-5"),
            assistant_msg(
                Some(crate::session_model::SYNTHETIC_MODEL),
                "Set model to claude-sonnet-5",
            ),
            assistant_msg(Some("claude-sonnet-5"), "Hello!"),
        ];
        fold_history_control_chips(&mut messages);
        assert_eq!(
            messages.len(),
            2,
            "the synthetic confirmation must be folded away"
        );
        assert!(matches!(
            messages[0].blocks.as_ref().unwrap()[0],
            MessageBlock::ControlChip { .. }
        ));
        assert_eq!(messages[1].content, "Hello!");
    }

    #[test]
    fn fold_history_control_chips_only_folds_synthetic_directly_after_a_chip() {
        let mut messages = vec![
            user_msg("u1", "hello"),
            assistant_msg(
                Some(crate::session_model::SYNTHETIC_MODEL),
                "unrelated synthetic reply",
            ),
        ];
        fold_history_control_chips(&mut messages);
        assert_eq!(
            messages.len(),
            2,
            "synthetic-fold only applies right after a chip"
        );
        match &messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::Text { content } => assert_eq!(content, "hello"),
            other => panic!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn fold_history_control_chips_leaves_help_command_unchipped() {
        let mut messages = vec![user_msg("u1", "/help")];
        fold_history_control_chips(&mut messages);
        match &messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::Text { content } => assert_eq!(content, "/help"),
            other => panic!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn fold_history_control_chips_preserves_retry_anchor_uuid() {
        let mut messages = vec![user_msg("u1", "/effort high")];
        fold_history_control_chips(&mut messages);
        assert_eq!(messages[0].uuid.as_deref(), Some("u1"));
    }

    #[test]
    fn fold_history_control_chips_ignores_multi_block_user_messages() {
        let mut messages = vec![ConversationMessage {
            role: "user".to_string(),
            content: "/model claude-sonnet-5".to_string(),
            blocks: Some(vec![
                MessageBlock::Text {
                    content: "/model claude-sonnet-5".to_string(),
                },
                MessageBlock::Text {
                    content: "extra".to_string(),
                },
            ]),
            timestamp: None,
            uuid: Some("u1".to_string()),
            model: None,
            usage: None,
            response_ids: None,
        }];
        fold_history_control_chips(&mut messages);
        assert!(matches!(
            messages[0].blocks.as_ref().unwrap()[0],
            MessageBlock::Text { .. }
        ));
    }

    #[test]
    fn fold_history_control_chips_classification_matches_parse_control_command_directly() {
        let source = [
            ("user", None, "/model claude-sonnet-5"),
            (
                "assistant",
                Some(crate::session_model::SYNTHETIC_MODEL),
                "Set model to claude-sonnet-5",
            ),
            ("user", None, "what is 2+2?"),
            ("assistant", Some("claude-sonnet-5"), "4"),
        ];

        let mut history_side: Vec<ConversationMessage> = source
            .iter()
            .map(|(role, model, text)| {
                if *role == "user" {
                    user_msg("uuid", text)
                } else {
                    assistant_msg(*model, text)
                }
            })
            .collect();
        fold_history_control_chips(&mut history_side);

        assert_eq!(
            history_side.len(),
            3,
            "the paired synthetic confirmation must be folded away"
        );

        for (idx, (role, _model, text)) in source.iter().enumerate() {
            if *role != "user" {
                continue;
            }
            let live_path_is_chip =
                speedwave_runtime::api::slash::parse_control_command(text).is_some();
            let history_side_msg = history_side
                .iter()
                .find(|m| m.role == "user" && m.content == *text);
            let history_is_chip = history_side_msg.is_some_and(|m| {
                matches!(
                    m.blocks.as_deref(),
                    Some([MessageBlock::ControlChip { .. }])
                )
            });
            assert_eq!(
                live_path_is_chip, history_is_chip,
                "entry {idx} ('{text}'): live-path and history classification must agree"
            );
        }
    }

    #[test]
    fn validate_session_id_accepts_valid_uuid() {
        assert!(validate_session_id_impl("550e8400-e29b-41d4-a716-446655440000").is_ok());
    }

    #[test]
    fn validate_session_id_accepts_all_hex_digits() {
        assert!(validate_session_id_impl("abcdef01-2345-6789-abcd-ef0123456789").is_ok());
    }

    #[test]
    fn validate_session_id_rejects_uppercase() {
        assert!(validate_session_id_impl("550E8400-E29B-41D4-A716-446655440000").is_err());
    }

    #[test]
    fn validate_session_id_rejects_path_traversal() {
        assert!(validate_session_id_impl("../../../etc/passwd").is_err());
    }

    #[test]
    fn validate_session_id_rejects_empty() {
        assert!(validate_session_id_impl("").is_err());
    }

    #[test]
    fn validate_session_id_rejects_short_segment() {
        assert!(validate_session_id_impl("550e8400-e29b-41d4-a716-44665544000").is_err());
    }

    #[test]
    fn validate_session_id_rejects_non_hex() {
        assert!(validate_session_id_impl("550e8400-e29b-41d4-a716-44665544000g").is_err());
    }

    #[test]
    fn sessions_dir_resolves_dash_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp
            .path()
            .join(speedwave_runtime::api::consts::CLAUDE_HOME_SUBDIR)
            .join("acme")
            .join(".claude")
            .join("projects")
            .join("-workspace");
        fs::create_dir_all(&workspace).unwrap();

        let result = sessions_dir_impl(tmp.path(), "acme");
        assert_eq!(result, workspace);
    }

    #[test]
    fn sessions_dir_works_with_data_dir_directly() {
        let data_dir = PathBuf::from("/opt/custom-speedwave");
        let result = sessions_dir_impl(&data_dir, "proj");
        assert_eq!(
            result,
            PathBuf::from("/opt/custom-speedwave/claude-home/proj/.claude/projects/-workspace")
        );
    }

    #[test]
    fn resolve_workspace_dir_prefers_dash_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        fs::create_dir_all(projects.join("-workspace")).unwrap();
        fs::create_dir_all(projects.join("-other")).unwrap();

        let result = resolve_workspace_dir(&projects);
        assert_eq!(result, projects.join("-workspace"));
    }

    #[test]
    fn resolve_workspace_dir_finds_single_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        fs::create_dir_all(projects.join("-custom-workspace")).unwrap();

        let result = resolve_workspace_dir(&projects);
        assert_eq!(result, projects.join("-custom-workspace"));
    }

    #[test]
    fn resolve_workspace_dir_picks_deterministic_when_multiple() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        fs::create_dir_all(projects.join("-alpha")).unwrap();
        fs::create_dir_all(projects.join("-beta")).unwrap();

        let result1 = resolve_workspace_dir(&projects);
        let result2 = resolve_workspace_dir(&projects);
        assert_eq!(result1, result2);
    }

    #[test]
    fn resolve_workspace_dir_returns_default_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        fs::create_dir_all(&projects).unwrap();

        let result = resolve_workspace_dir(&projects);
        assert_eq!(result, projects.join("-workspace"));
    }

    #[test]
    fn resolve_workspace_dir_returns_default_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("nonexistent");

        let result = resolve_workspace_dir(&projects);
        assert_eq!(result, projects.join("-workspace"));
    }

    #[test]
    fn resolve_workspace_dir_skips_broken_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        fs::create_dir_all(&projects).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/nonexistent/target", projects.join("-broken")).unwrap();
            fs::create_dir_all(projects.join("-valid")).unwrap();

            let result = resolve_workspace_dir(&projects);
            assert_eq!(result, projects.join("-valid"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_workspace_dir_returns_default_on_read_dir_error() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        fs::create_dir_all(&projects).unwrap();

        fs::set_permissions(&projects, fs::Permissions::from_mode(0o000)).unwrap();

        let result = resolve_workspace_dir(&projects);
        assert_eq!(result, projects.join("-workspace"));

        fs::set_permissions(&projects, fs::Permissions::from_mode(0o755)).unwrap();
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
    fn parse_user_message_with_string_content() {
        let line = r#"{"type":"user","message":{"role":"user","content":"hello world"},"timestamp":"2025-01-01T00:00:00Z"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "user");
        assert_eq!(msg.content, "hello world");
        assert_eq!(msg.timestamp.as_deref(), Some("2025-01-01T00:00:00Z"));
    }

    #[test]
    fn parse_user_message_with_array_content() {
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"array msg"}]},"timestamp":"2025-01-01T00:00:00Z"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "user");
        assert_eq!(msg.content, "array msg");
    }

    #[test]
    fn parse_user_message_tool_result_only_is_skipped() {
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"abc","content":"result"}]}}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_assistant_message_with_text_and_tool_use() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I will read the file"},{"type":"tool_use","name":"Read"}]},"timestamp":"2025-01-01T00:01:00Z"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "assistant");
        assert_eq!(msg.content, "I will read the file\n[Tool: Read]");
    }

    #[test]
    fn parse_assistant_message_text_only() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "assistant");
        assert_eq!(msg.content, "done");
    }

    #[test]
    fn parse_user_message_extracts_uuid_from_jsonl() {
        let line = r#"{"type":"user","uuid":"11111111-2222-3333-4444-555555555555","message":{"role":"user","content":"hi"}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(
            msg.uuid.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
    }

    #[test]
    fn parse_user_message_uuid_is_none_when_absent() {
        let line = r#"{"type":"user","message":{"role":"user","content":"hi"}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.uuid.is_none());
    }

    #[test]
    fn parse_assistant_message_extracts_uuid_from_jsonl() {
        let line = r#"{"type":"assistant","uuid":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(
            msg.uuid.as_deref(),
            Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
    }

    #[test]
    fn parse_user_message_array_content_propagates_uuid() {
        let line = r#"{"type":"user","uuid":"deadbeef-1111-2222-3333-444444444444","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(
            msg.uuid.as_deref(),
            Some("deadbeef-1111-2222-3333-444444444444")
        );
    }

    #[test]
    fn parse_result_message_uuid_is_always_none() {
        let line = r#"{"type":"result","is_error":false,"result":"summary"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.uuid.is_none());
    }

    #[test]
    fn parse_assistant_message_extracts_model_and_usage() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-8","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":12,"output_tokens":34,"cache_read_input_tokens":56,"cache_creation_input_tokens":78}}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.model.as_deref(), Some("claude-opus-4-8"));
        let usage = msg.usage.expect("usage must be present");
        assert_eq!(usage.input_tokens, 12);
        assert_eq!(usage.output_tokens, 34);
        assert_eq!(usage.cache_read_tokens, 56);
        assert_eq!(usage.cache_write_tokens, 78);
    }

    #[test]
    fn parse_assistant_message_sidechain_line_drops_usage() {
        let line = r#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","model":"claude-haiku-4-5-20251001","content":[{"type":"text","text":"subagent"}],"usage":{"input_tokens":9,"output_tokens":9,"cache_read_input_tokens":180000,"cache_creation_input_tokens":9}}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.usage.is_none());
        assert_eq!(msg.model.as_deref(), Some("claude-haiku-4-5-20251001"));
    }

    #[test]
    fn parse_assistant_message_parent_tool_use_id_line_also_drops_usage() {
        let line = r#"{"type":"assistant","parent_tool_use_id":"toolu_task_1","message":{"role":"assistant","model":"claude-haiku-4-5-20251001","content":[{"type":"text","text":"subagent"}],"usage":{"input_tokens":9,"output_tokens":9,"cache_read_input_tokens":180000,"cache_creation_input_tokens":9}}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.usage.is_none());
    }

    #[test]
    fn parse_assistant_message_usage_missing_fields_default_zero() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","model":"haiku-4.5","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":5}}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        let usage = msg.usage.expect("usage must be present");
        assert_eq!(usage.input_tokens, 5);
        assert_eq!(usage.output_tokens, 0);
        assert_eq!(usage.cache_read_tokens, 0);
        assert_eq!(usage.cache_write_tokens, 0);
    }

    #[test]
    fn parse_assistant_message_without_usage_leaves_none() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-8","content":[{"type":"text","text":"hi"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.model.as_deref(), Some("claude-opus-4-8"));
        assert!(msg.usage.is_none());
    }

    #[test]
    fn parse_assistant_message_null_usage_is_none() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"hi"}],"usage":null}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.usage.is_none());
    }

    #[test]
    fn parse_user_message_has_no_model_or_usage() {
        let line = r#"{"type":"user","message":{"role":"user","content":"hello"}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.model.is_none());
        assert!(msg.usage.is_none());
    }

    #[test]
    fn parse_result_message_has_no_model_or_usage() {
        let line = r#"{"type":"result","is_error":false,"result":"summary"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert!(msg.model.is_none());
        assert!(msg.usage.is_none());
    }

    #[test]
    fn parse_system_type_is_skipped() {
        let line = r#"{"type":"system","message":"init"}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_file_history_snapshot_is_skipped() {
        let line = r#"{"type":"file-history-snapshot","files":{}}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_progress_type_is_skipped() {
        let line = r#"{"type":"progress","percent":50}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_malformed_json_is_skipped() {
        assert!(parse_jsonl_message("not json {").is_none());
    }

    #[test]
    fn parse_empty_user_content_is_skipped() {
        let line = r#"{"type":"user","message":{"role":"user","content":""}}"#;
        assert!(parse_jsonl_message(line).is_none());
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
    fn list_conversations_deduplicates_tool_use_turn_result() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"read it"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I will read"},{"type":"tool_use","name":"Read","input":{}}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"result","is_error":false,"result":"I will read","timestamp":"2025-01-01T00:00:02Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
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
    fn list_conversations_skips_is_meta_for_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: …</local-command-caveat>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].preview, "real question");
        assert_eq!(result[0].message_count, 2);
    }

    #[test]
    fn parse_jsonl_message_respects_nested_is_meta_under_message() {
        let line = r#"{"type":"user","message":{"role":"user","isMeta":true,"content":"<local-command-caveat>x</local-command-caveat>"}}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_jsonl_message_does_not_drop_is_meta_on_non_user_types() {
        let line = r#"{"type":"assistant","isMeta":true,"message":{"role":"assistant","content":[{"type":"text","text":"hi"}]}}"#;
        let msg = parse_jsonl_message(line).expect("assistant with isMeta should parse");
        assert_eq!(msg.role, "assistant");
        assert_eq!(msg.content, "hi");
    }

    #[test]
    fn list_conversations_drops_session_with_only_meta_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: …</local-command-caveat>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<command-name>/clear</command-name>"},"timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn get_conversation_omits_is_meta_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: …</local-command-caveat>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(transcript.messages.len(), 2);
        assert_eq!(transcript.messages[0].role, "user");
        assert_eq!(transcript.messages[0].content, "real question");
        assert_eq!(transcript.messages[1].role, "assistant");
    }

    #[test]
    fn get_conversation_renders_control_chip_and_folds_synthetic_reply() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/model claude-sonnet-5"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-sonnet-5"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"what is 2+2?"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"4"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(
            transcript.messages.len(),
            3,
            "the synthetic reply must be folded away"
        );
        match &transcript.messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::ControlChip { command, argument } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "claude-sonnet-5");
            }
            other => panic!(
                "expected ControlChip, got {:?}",
                std::mem::discriminant(other)
            ),
        }
        assert_eq!(transcript.messages[0].uuid.as_deref(), Some("u1"));
        assert_eq!(transcript.messages[1].content, "what is 2+2?");
        assert_eq!(transcript.messages[2].content, "4");
    }

    #[test]
    fn get_conversation_hand_typed_chip_gets_the_same_treatment() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/effort high"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(transcript.messages.len(), 1);
        match &transcript.messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::ControlChip { command, argument } => {
                assert_eq!(command, "effort");
                assert_eq!(argument, "high");
            }
            other => panic!(
                "expected ControlChip, got {:?}",
                std::mem::discriminant(other)
            ),
        }
    }

    #[test]
    fn get_conversation_rebuilds_the_chip_from_claude_codes_synthetic_command_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"<command-name>/model</command-name>\n            <command-message>model</command-message>\n            <command-args>openai/gpt-4o-mini</command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"system","uuid":"s1","subtype":"local_command","content":"Set model to openai/gpt-4o-mini","timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"what is 2+2?"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"4"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(transcript.messages.len(), 3);
        match &transcript.messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::ControlChip { command, argument } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "openai/gpt-4o-mini");
            }
            other => panic!(
                "expected ControlChip, got {:?}",
                std::mem::discriminant(other)
            ),
        }
        assert_eq!(transcript.messages[0].uuid.as_deref(), Some("u1"));
        assert_eq!(transcript.messages[1].content, "what is 2+2?");
        assert_eq!(transcript.messages[2].content, "4");
    }

    #[test]
    fn a_set_model_switch_is_rebuilt_as_a_model_chip_between_the_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"17332c55-943a-4a57-8f86-a0e9685d6a11","message":{"role":"user","content":[{"type":"text","text":"Say hello in one word."}]},"timestamp":"2026-09-24T04:54:21.215Z","isSidechain":false,"parentUuid":null}"#,
                r#"{"type":"assistant","uuid":"47762bfa-223f-4551-bb63-df30c0a476e1","message":{"role":"assistant","model":"openrouter/anthropic/claude-sonnet-5","content":[{"type":"tool_use","id":"toolu_stub_1","name":"Read","input":{"file_path":"/workspace/notes.txt"}}]},"timestamp":"2026-09-24T04:54:21.547Z","isSidechain":false,"parentUuid":"8eb92599-6243-4dc8-a32e-ecf85e523aab"}"#,
                r#"{"type":"user","uuid":"3082c0a0-0fea-4c5f-bcce-01edeb236f02","message":{"role":"user","content":[{"tool_use_id":"toolu_stub_1","type":"tool_result","content":"1\tfile body for the Read tool\n2\t"}]},"timestamp":"2026-09-24T04:54:21.571Z","isSidechain":false,"parentUuid":"47762bfa-223f-4551-bb63-df30c0a476e1"}"#,
                r#"{"type":"assistant","uuid":"e13b637d-1738-444c-8a6e-d94c4ed11aa2","message":{"role":"assistant","model":"openrouter/openai/gpt-4o-mini","content":[{"type":"text","text":"stub reply"}]},"timestamp":"2026-09-24T04:54:21.890Z","isSidechain":false,"parentUuid":"222c3a61-ca7f-4c65-9843-fcfcec7c00d5"}"#,
                r#"{"type":"user","uuid":"eeb8bcc4-1f16-4070-86ae-24ac529e41de","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: The messages below were generated by the user while running local commands. DO NOT respond to these messages or otherwise consider them in your response unless the user explicitly asks you to.</local-command-caveat>"},"timestamp":"2026-09-24T04:54:21.231Z","isSidechain":false,"parentUuid":"e13b637d-1738-444c-8a6e-d94c4ed11aa2"}"#,
                r#"{"type":"user","uuid":"602c6477-f20b-4ec9-bc4a-b5a70823fba8","message":{"role":"user","content":"<command-name>/model</command-name>\n            <command-message>model</command-message>\n            <command-args>openrouter/openai/gpt-4o-mini</command-args>"},"timestamp":"2026-09-24T04:54:21.231Z","isSidechain":false,"parentUuid":"eeb8bcc4-1f16-4070-86ae-24ac529e41de"}"#,
                r#"{"type":"user","uuid":"4aad17e6-e632-4c4a-932e-f2dcd5761680","message":{"role":"user","content":"<local-command-stdout>Set model to `openrouter/openai/gpt-4o-mini`</local-command-stdout>"},"timestamp":"2026-09-24T04:54:21.231Z","isSidechain":false,"parentUuid":"602c6477-f20b-4ec9-bc4a-b5a70823fba8"}"#,
                r#"{"type":"user","uuid":"ca30f52b-236f-4eff-8614-438d4ebb6931","message":{"role":"user","content":[{"type":"text","text":"Second message."}]},"timestamp":"2026-09-24T04:54:21.913Z","isSidechain":false,"parentUuid":"4aad17e6-e632-4c4a-932e-f2dcd5761680"}"#,
                r#"{"type":"assistant","uuid":"61e55f15-5b60-44dc-820c-c969e574eb47","message":{"role":"assistant","model":"openrouter/openai/gpt-4o-mini","content":[{"type":"text","text":"stub reply"}]},"timestamp":"2026-09-24T04:54:22.223Z","isSidechain":false,"parentUuid":"c6c5a443-5b77-46bc-8f75-051fd7a1836c"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        let shapes: Vec<String> = transcript
            .messages
            .iter()
            .map(|m| match m.blocks.as_ref().and_then(|b| b.first()) {
                Some(MessageBlock::ControlChip { command, argument }) => {
                    format!("/{command} {argument}")
                }
                _ => m.content.clone(),
            })
            .collect();
        let chip = shapes
            .iter()
            .position(|s| s == "/model openrouter/openai/gpt-4o-mini")
            .expect("the switch is rebuilt as a /model chip");
        assert_eq!(shapes.iter().filter(|s| s.starts_with("/model")).count(), 1);
        assert_eq!(shapes[chip - 1], "[Tool: Read]\nstub reply", "{shapes:?}");
        assert_eq!(shapes[chip + 1], "Second message.", "{shapes:?}");
        assert_eq!(
            shapes.first().map(String::as_str),
            Some("Say hello in one word.")
        );
    }

    #[test]
    fn get_conversation_rebuilds_an_effort_chip_from_a_text_block_array_entry_marked_meta() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"<command-name>/effort</command-name>\n<command-message>effort</command-message>\n<command-args>high</command-args>"}]},"timestamp":"2025-01-01T00:00:00Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(transcript.messages.len(), 1);
        match &transcript.messages[0].blocks.as_ref().unwrap()[0] {
            MessageBlock::ControlChip { command, argument } => {
                assert_eq!(command, "effort");
                assert_eq!(argument, "high");
            }
            other => panic!(
                "expected ControlChip, got {:?}",
                std::mem::discriminant(other)
            ),
        }
        assert_eq!(transcript.messages[0].uuid.as_deref(), Some("u1"));
    }

    #[test]
    fn get_conversation_restores_non_control_command_entries_as_typed_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>"},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>claude-sonnet-5 extra</command-args>"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args>   </command-args>"},"timestamp":"2025-01-01T00:00:03Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:04Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        let contents: Vec<&str> = transcript
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(
            contents,
            [
                "/clear",
                "/model",
                "/model claude-sonnet-5 extra",
                "/compact",
                "real question"
            ]
        );
        assert!(
            transcript.messages.iter().all(|m| m.role == "user"
                && !m
                    .blocks
                    .iter()
                    .flatten()
                    .any(|b| matches!(b, MessageBlock::ControlChip { .. }))),
            "a command line that is not a control command must stay a plain user message"
        );
    }

    #[test]
    fn get_conversation_restores_a_skill_command_with_its_arguments_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"first question"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"first answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"<command-message>yt-subs</command-message>\n<command-name>/yt-subs</command-name>\n<command-args>https://www.youtube.com/watch?v=kspZP5BgkEU o czym to jest? zażółć</command-args>"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"user","uuid":"u3","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"Base directory for this skill: /home/speedwave/.claude/skills/yt-subs\n\nFetch the subtitles."}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"the video is about X"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        let contents: Vec<&str> = transcript
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(
            contents,
            [
                "first question",
                "first answer",
                "/yt-subs https://www.youtube.com/watch?v=kspZP5BgkEU o czym to jest? zażółć",
                "the video is about X"
            ]
        );
        let restored = &transcript.messages[2];
        assert_eq!(restored.role, "user");
        assert_eq!(restored.uuid.as_deref(), Some("u2"));
        assert_eq!(restored.timestamp.as_deref(), Some("2025-01-01T00:00:02Z"));
        match restored.blocks.as_deref() {
            Some([MessageBlock::Text { content }]) => assert_eq!(content, &restored.content),
            _ => panic!("expected a single text block"),
        }
    }

    #[test]
    fn parse_jsonl_message_drops_a_non_control_command_entry_marked_meta() {
        for line in [
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-args></command-args>"}}"#,
            r#"{"type":"user","message":{"role":"user","isMeta":true,"content":"<command-name>/yt-subs</command-name>\n<command-args>question</command-args>"}}"#,
        ] {
            assert!(parse_jsonl_message(line).is_none(), "{line}");
        }
    }

    #[test]
    fn parse_jsonl_message_drops_a_command_entry_with_an_empty_name() {
        let line = r#"{"type":"user","message":{"role":"user","content":"<command-name> </command-name>\n<command-args>question</command-args>"}}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_jsonl_message_still_drops_local_command_output() {
        for tag in [
            "local-command-stdout",
            "local-command-stderr",
            "command-result",
        ] {
            let line = format!(
                r#"{{"type":"user","message":{{"role":"user","content":"<{tag}>output</{tag}>"}}}}"#
            );
            assert!(parse_jsonl_message(&line).is_none(), "{tag}");
        }
    }

    #[test]
    fn get_conversation_keeps_a_typed_message_that_merely_mentions_command_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"Can you explain what <command-name>/model</command-name> and <command-args>sonnet</command-args> mean?"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(
            transcript.messages[0].content,
            "Can you explain what <command-name>/model</command-name> and <command-args>sonnet</command-args> mean?"
        );
        assert!(
            !transcript.messages[0]
                .blocks
                .iter()
                .flatten()
                .any(|b| matches!(b, MessageBlock::ControlChip { .. })),
            "a typed question must never be rebuilt into a control chip"
        );
    }

    #[test]
    fn list_conversations_preview_skips_a_synthetic_control_command_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>claude-sonnet-5</command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"system","uuid":"s1","subtype":"local_command","content":"Set model to claude-sonnet-5","timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"real answer"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].preview, "real question");
        assert_eq!(result[0].message_count, 2);
    }

    #[test]
    fn tag_body_requires_both_tags() {
        assert_eq!(tag_body("<a>x</a>", "a"), Some("x"));
        assert_eq!(tag_body("<a>x", "a"), None);
        assert_eq!(tag_body("x</a>", "a"), None);
        assert_eq!(
            tag_body("<command-args></command-args>", "command-args"),
            Some("")
        );
    }

    #[test]
    fn list_conversations_previews_a_restored_command_line_and_skips_its_output() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout></local-command-stdout>"},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"reply"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].preview, "/clear");
        assert_eq!(result[0].message_count, 3);
    }

    #[test]
    fn list_conversations_preview_falls_back_past_a_leading_control_chip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/model claude-sonnet-5"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-sonnet-5"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"real answer"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0].preview, "real question",
            "the chip and its synthetic reply must never be chosen as the preview"
        );
        assert_eq!(
            result[0].message_count, 2,
            "the chip/synthetic-reply pair must not count toward message_count"
        );
    }

    #[test]
    fn list_conversations_synthetic_model_exclusion_is_only_ever_adjacent_to_a_control_chip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"real question"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"real answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"/model claude-opus-4-7"},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to claude-opus-4-7"}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
                r#"{"type":"user","uuid":"u3","message":{"role":"user","content":"/effort high"},"timestamp":"2025-01-01T00:00:04Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set effort to high"}]},"timestamp":"2025-01-01T00:00:05Z"}"#,
                r#"{"type":"user","uuid":"u4","message":{"role":"user","content":"another real question"},"timestamp":"2025-01-01T00:00:06Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"claude-opus-4-7","content":[{"type":"text","text":"another real answer"}]},"timestamp":"2025-01-01T00:00:07Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0].message_count, 4,
            "only the two chip exchanges are excluded; both real turns count"
        );
    }

    #[test]
    fn list_conversations_chip_only_session_is_dropped_like_any_other_empty_session() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"/effort high"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set effort to high"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(
            result.len(),
            0,
            "a chip-only session has zero real messages and is dropped, matching any other empty session"
        );
    }

    #[test]
    fn list_conversations_drops_sdk_cli_boilerplate_session() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"Commands are in the form `/command [args]`"},"timestamp":"2025-01-01T00:00:00Z"}"#,
            ],
        );

        let result = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert!(result.is_empty());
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
        let path = sessions_dir_impl(data_dir, "proj").join(format!("{TITLED_SESSION_ID}.jsonl"));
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
    fn parse_jsonl_message_drops_command_args_and_command_result_prefixes() {
        for tag in ["<command-args>", "<command-result>"] {
            let line = format!(
                r#"{{"type":"user","message":{{"role":"user","content":"{tag}foo</X>"}}}}"#
            );
            assert!(
                parse_jsonl_message(&line).is_none(),
                "expected {tag} to be filtered"
            );
        }
    }

    #[test]
    fn parse_jsonl_message_drops_boilerplate_with_trailing_punctuation() {
        let line = r#"{"type":"user","message":{"role":"user","content":"Commands are in the form `/command [args]`\n\nMore context."}}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_jsonl_message_drops_synthetic_tag_in_non_first_text_block() {
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"preamble"},{"type":"text","text":"<command-name>/clear</command-name>"}]}}"#;
        assert!(parse_jsonl_message(line).is_none());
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
    fn get_conversation_returns_full_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"question"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(result.session_id, id);
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].role, "user");
        assert_eq!(result.messages[0].content, "question");
        assert_eq!(result.messages[1].role, "assistant");
        assert_eq!(result.messages[1].content, "answer");
    }

    #[test]
    fn get_conversation_detokenizes_returned_copy_but_leaves_source_file_tokenized() {
        use speedwave_pii_engine::{compile_policy_v3, default_policy_json, scan_text, EngineKey};

        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        speedwave_runtime::api::pii_key::ensure_project_key_in(tmp.path(), "proj").unwrap();
        let key_bytes =
            speedwave_runtime::api::pii_key::read_project_key_in(tmp.path(), "proj").unwrap();
        let key = EngineKey::from_bytes(key_bytes);
        let policy = compile_policy_v3(&default_policy_json()).unwrap();
        let tokenized = scan_text(&policy, &key, "contact jan@example.com")
            .unwrap()
            .text;
        assert!(
            tokenized.contains("TOKEN_"),
            "fixture must actually tokenize"
        );

        let line =
            format!(r#"{{"type":"user","message":{{"role":"user","content":"{tokenized}"}}}}"#);
        write_session(&dir, id, &[&line]);

        let mut transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert!(
            transcript.messages[0].content.contains("TOKEN_"),
            "history.rs must read the tokenized source as-is"
        );

        crate::pii_display::detokenize_transcript(
            &mut transcript,
            &crate::pii_display::DisplayPolicy::new(Some(key), Vec::new()),
        );
        assert_eq!(transcript.messages[0].content, "contact jan@example.com");

        let raw = fs::read_to_string(dir.join(format!("{id}.jsonl"))).unwrap();
        assert!(
            raw.contains("TOKEN_"),
            "source JSONL must never be rewritten with a detokenized value"
        );
    }

    #[test]
    fn get_conversation_rejects_invalid_session_id() {
        let tmp = tempfile::tempdir().unwrap();
        setup_sessions_dir(tmp.path(), "proj");

        let result = get_conversation_impl(tmp.path(), "proj", "../escape");
        assert!(result.is_err());
    }

    #[test]
    fn get_conversation_returns_error_for_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        setup_sessions_dir(tmp.path(), "proj");

        let result =
            get_conversation_impl(tmp.path(), "proj", "abcdef01-2345-6789-abcd-ef0123456789");
        assert!(result.is_err());
    }

    #[test]
    fn get_conversation_skips_system_and_progress_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"system","message":"init"}"#,
                r#"{"type":"progress","percent":50}"#,
                r#"{"type":"user","message":{"role":"user","content":"real msg"}}"#,
            ],
        );

        let result = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].content, "real msg");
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
    fn parse_user_message_with_mixed_text_and_tool_result() {
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"here is my input"},{"type":"tool_result","tool_use_id":"abc","content":"ok"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "user");
        assert_eq!(msg.content, "here is my input");
    }

    #[test]
    fn parse_assistant_empty_content_array_is_skipped() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[]}}"#;
        assert!(parse_jsonl_message(line).is_none());
    }

    #[test]
    fn parse_result_message_extracts_slash_command_output() {
        let line = r#"{"type":"result","is_error":false,"result":"Session cost: $0.003","timestamp":"2025-06-01T00:00:00Z"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "assistant");
        assert_eq!(msg.content, "Session cost: $0.003");
        let blocks = msg.blocks.unwrap();
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            MessageBlock::Text { content } => assert_eq!(content, "Session cost: $0.003"),
            other => panic!("expected Text block, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_message_renders_error_as_error_block() {
        let line = r#"{"type":"result","is_error":true,"result":"Command not found","timestamp":"2025-06-01T00:00:00Z"}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.role, "assistant");
        let blocks = msg.blocks.unwrap();
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            MessageBlock::Error { content } => assert_eq!(content, "Command not found"),
            other => panic!("expected Error block, got {other:?}"),
        }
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

    #[test]
    fn parse_result_message_skips_empty() {
        let line = r#"{"type":"result","is_error":false,"result":""}"#;
        assert!(parse_jsonl_message(line).is_none());

        let line_ws = r#"{"type":"result","is_error":false,"result":"   "}"#;
        assert!(parse_jsonl_message(line_ws).is_none());
    }

    #[test]
    fn get_conversation_deduplicates_assistant_and_result() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"hello"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"result","is_error":false,"result":"answer","timestamp":"2025-01-01T00:00:02Z"}"#,
            ],
        );

        let result = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].role, "user");
        assert_eq!(result.messages[1].role, "assistant");
        assert_eq!(result.messages[1].content, "answer");
    }

    #[test]
    fn get_conversation_shows_result_when_no_assistant() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"/cost"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"result","is_error":false,"result":"Session cost: $0.003","timestamp":"2025-01-01T00:00:01Z"}"#,
            ],
        );

        let result = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].role, "user");
        assert_eq!(result.messages[0].content, "/cost");
        assert_eq!(result.messages[1].role, "assistant");
        assert_eq!(result.messages[1].content, "Session cost: $0.003");
    }

    #[test]
    fn get_conversation_deduplicates_tool_use_turn_result() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"read it"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I will read"},{"type":"tool_use","name":"Read","input":{}}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"result","is_error":false,"result":"I will read","timestamp":"2025-01-01T00:00:02Z"}"#,
            ],
        );

        let result = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].role, "user");
        assert_eq!(result.messages[1].role, "assistant");
        assert_eq!(result.messages[1].content, "I will read\n[Tool: Read]");
    }

    fn tool_uses(transcript: &ConversationTranscript) -> Vec<(String, Option<String>, bool)> {
        transcript
            .messages
            .iter()
            .flat_map(|m| m.blocks.iter().flatten())
            .filter_map(|b| match b {
                MessageBlock::ToolUse {
                    tool_id,
                    result,
                    is_error,
                    ..
                } => Some((tool_id.clone(), result.clone(), *is_error)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn get_conversation_pairs_tool_results_by_id_across_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"go"},"timestamp":"2025-01-01T00:00:00Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_ok","name":"Read","input":{"file_path":"/a"}}]},"timestamp":"2025-01-01T00:00:01Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_bad","name":"Bash","input":{"command":"boom"}}]},"timestamp":"2025-01-01T00:00:02Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_open","name":"Bash","input":{"command":"sleep"}}]},"timestamp":"2025-01-01T00:00:03Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_bad","content":"command not found","is_error":true},{"type":"tool_result","tool_use_id":"toolu_ok","content":[{"type":"text","text":"line 1"},{"type":"text","text":"line 2"}]}]},"timestamp":"2025-01-01T00:00:04Z"}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_subagent","content":"from a subagent"}]},"timestamp":"2025-01-01T00:00:05Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]},"timestamp":"2025-01-01T00:00:06Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(
            tool_uses(&transcript),
            vec![
                (
                    "toolu_ok".to_string(),
                    Some("line 1\nline 2".to_string()),
                    false
                ),
                (
                    "toolu_bad".to_string(),
                    Some("command not found".to_string()),
                    true
                ),
                ("toolu_open".to_string(), None, false),
            ]
        );
        let roles: Vec<&str> = transcript
            .messages
            .iter()
            .map(|m| m.role.as_str())
            .collect();
        assert_eq!(
            roles,
            ["user", "assistant"],
            "a user message holding only tool_result blocks adds no message, and the calls of one turn fold into one"
        );
    }

    const TURN_OF_THREE_RESPONSES: [&str; 9] = [
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"},"timestamp":"2026-11-19T10:00:00Z"}"#,
        r#"{"type":"assistant","uuid":"l1","message":{"id":"msg_1","role":"assistant","model":"claude-a","content":[{"type":"thinking","thinking":"plan"}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}},"timestamp":"2026-11-19T10:00:01Z"}"#,
        r#"{"type":"assistant","uuid":"l2","message":{"id":"msg_1","role":"assistant","model":"claude-a","content":[{"type":"tool_use","id":"toolu_a","name":"Bash","input":{"command":"echo ok"}}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}},"timestamp":"2026-11-19T10:00:02Z"}"#,
        r#"{"type":"user","uuid":"l3","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_a","content":"ok"}]},"timestamp":"2026-11-19T10:00:03Z"}"#,
        r#"{"type":"assistant","uuid":"l4","message":{"id":"msg_2","role":"assistant","model":"claude-b","content":[{"type":"tool_use","id":"toolu_b","name":"Read","input":{"file_path":"/a"}}],"usage":{"input_tokens":12,"output_tokens":6,"cache_read_input_tokens":110,"cache_creation_input_tokens":0}},"timestamp":"2026-11-19T10:00:04Z"}"#,
        r#"{"type":"user","uuid":"l5","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_b","content":"body","is_error":true}]},"timestamp":"2026-11-19T10:00:05Z"}"#,
        r#"{"type":"assistant","uuid":"l6","message":{"id":"msg_3","role":"assistant","model":"claude-c","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":15,"output_tokens":7,"cache_read_input_tokens":120,"cache_creation_input_tokens":0}},"timestamp":"2026-11-19T10:00:06Z"}"#,
        r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"next"},"timestamp":"2026-11-19T10:01:00Z"}"#,
        r#"{"type":"assistant","uuid":"l7","message":{"id":"msg_4","role":"assistant","model":"claude-c","content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"timestamp":"2026-11-19T10:01:01Z"}"#,
    ];

    fn block_kinds(msg: &ConversationMessage) -> Vec<&'static str> {
        msg.blocks
            .iter()
            .flatten()
            .map(|b| match b {
                MessageBlock::Text { .. } => "text",
                MessageBlock::Thinking { .. } => "thinking",
                MessageBlock::ToolUse { .. } => "tool_use",
                MessageBlock::Error { .. } => "error",
                MessageBlock::ControlChip { .. } => "control_chip",
                MessageBlock::TurnOrigin { .. } => "turn_origin",
            })
            .collect()
    }

    #[test]
    fn get_conversation_folds_the_responses_of_one_turn_into_one_assistant_message() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        let roles: Vec<&str> = transcript
            .messages
            .iter()
            .map(|m| m.role.as_str())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
        let turn = &transcript.messages[1];
        assert_eq!(
            block_kinds(turn),
            ["thinking", "tool_use", "tool_use", "text"]
        );
        assert_eq!(turn.content, "[Tool: Bash]\n[Tool: Read]\ndone");
        assert_eq!(
            tool_uses(&transcript),
            vec![
                ("toolu_a".to_string(), Some("ok".to_string()), false),
                ("toolu_b".to_string(), Some("body".to_string()), true),
            ]
        );
        assert_eq!(turn.timestamp.as_deref(), Some("2026-11-19T10:00:06Z"));
    }

    #[test]
    fn a_folded_turn_counts_the_usage_of_each_response_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(
            transcript.messages[1].usage,
            Some(crate::chat::TurnUsage {
                input_tokens: 37,
                output_tokens: 18,
                cache_read_tokens: 330,
                cache_write_tokens: 20,
            })
        );
        assert_eq!(transcript.messages[1].model.as_deref(), Some("claude-c"));
    }

    #[test]
    fn a_folded_turn_is_identified_by_its_last_response_and_lists_every_response() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        let turn = &transcript.messages[1];
        assert_eq!(turn.uuid.as_deref(), Some("msg_3"));
        assert_eq!(
            turn.response_ids,
            Some(vec![
                "msg_1".to_string(),
                "msg_2".to_string(),
                "msg_3".to_string()
            ])
        );
        let next = &transcript.messages[3];
        assert_eq!(next.uuid.as_deref(), Some("msg_4"));
        assert_eq!(next.response_ids, Some(vec!["msg_4".to_string()]));
        assert_eq!(transcript.messages[0].uuid.as_deref(), Some("u1"));
        assert_eq!(transcript.messages[0].response_ids, None);
        assert_eq!(transcript.messages[2].uuid.as_deref(), Some("u2"));
    }

    #[test]
    fn a_sidechain_line_between_two_responses_leaves_the_turn_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
                r#"{"type":"assistant","uuid":"l1","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"first"}]}}"#,
                r#"{"type":"assistant","uuid":"s1","isSidechain":true,"message":{"id":"msg_s","role":"assistant","content":[{"type":"text","text":"subagent"}]}}"#,
                r#"{"type":"assistant","uuid":"l2","message":{"id":"msg_2","role":"assistant","content":[{"type":"text","text":"second"}]}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        let rows: Vec<(&str, Option<&str>)> = transcript
            .messages
            .iter()
            .map(|m| (m.content.as_str(), m.uuid.as_deref()))
            .collect();
        assert_eq!(rows, [("go", Some("u1")), ("first\nsecond", Some("msg_2"))]);
        assert_eq!(
            transcript.messages[1].response_ids,
            Some(vec!["msg_1".to_string(), "msg_2".to_string()])
        );
    }

    #[test]
    fn an_error_result_line_after_a_response_stays_a_message_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
                r#"{"type":"assistant","uuid":"l1","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"partial"}]}}"#,
                r#"{"type":"result","is_error":true,"result":"API error"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(transcript.messages.len(), 3);
        assert_eq!(block_kinds(&transcript.messages[2]), ["error"]);
    }

    #[test]
    fn a_turn_of_lines_without_a_message_id_counts_usage_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"go"}}"#,
                r#"{"type":"assistant","uuid":"l1","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_a","name":"Bash","input":{}}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
                r#"{"type":"assistant","uuid":"l2","message":{"role":"assistant","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(transcript.messages.len(), 2);
        let turn = &transcript.messages[1];
        assert_eq!(
            turn.usage,
            Some(crate::chat::TurnUsage {
                input_tokens: 10,
                output_tokens: 5,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            })
        );
        assert_eq!(turn.uuid.as_deref(), Some("l2"));
        assert_eq!(turn.response_ids, Some(Vec::new()));
    }

    #[test]
    fn list_conversations_counts_a_folded_turn_like_the_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &TURN_OF_THREE_RESPONSES);

        let summaries = list_conversations_impl(tmp.path(), "proj").unwrap();
        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(transcript.messages.len(), 4);
        assert_eq!(summaries[0].message_count, transcript.messages.len());
    }

    #[test]
    fn parse_assistant_message_takes_the_message_id_as_its_uuid_and_response() {
        let line = r#"{"type":"assistant","uuid":"line-uuid","message":{"id":"msg_9","role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.uuid.as_deref(), Some("msg_9"));
        assert_eq!(msg.response_ids, Some(vec!["msg_9".to_string()]));
    }

    #[test]
    fn parse_assistant_message_without_a_message_id_keeps_its_line_uuid() {
        let line = r#"{"type":"assistant","uuid":"line-uuid","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.uuid.as_deref(), Some("line-uuid"));
        assert_eq!(msg.response_ids, Some(Vec::new()));
    }

    #[test]
    fn parse_assistant_message_on_a_sidechain_line_lists_no_response() {
        let line = r#"{"type":"assistant","uuid":"line-uuid","isSidechain":true,"message":{"id":"msg_9","role":"assistant","content":[{"type":"text","text":"ok"}]}}"#;
        let msg = parse_jsonl_message(line).unwrap();
        assert_eq!(msg.uuid.as_deref(), Some("line-uuid"));
        assert_eq!(msg.response_ids, None);
    }

    #[test]
    fn conversation_message_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let message = ConversationMessage {
            role: "assistant".to_string(),
            content: String::new(),
            blocks: Some(Vec::new()),
            timestamp: None,
            uuid: Some("msg_1".to_string()),
            model: Some("claude-a".to_string()),
            usage: Some(crate::chat::TurnUsage::default()),
            response_ids: Some(vec!["msg_1".to_string()]),
        };
        let ts_fields: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "ConversationMessage")
            .into_iter()
            .map(|f| f.trim_end_matches('?'))
            .collect();
        assert_eq!(crate::ts_mirror::rust_fields(&message), ts_fields);
    }

    #[test]
    fn get_conversation_keeps_a_repeated_tool_call_after_its_result() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_2","name":"Read","input":{}}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_2","content":"second"}]}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(
            tool_uses(&transcript),
            vec![
                ("toolu_1".to_string(), Some("first".to_string()), false),
                ("toolu_2".to_string(), Some("second".to_string()), false),
            ]
        );
    }

    #[test]
    fn get_conversation_dedups_an_assistant_entry_written_twice_with_the_same_tool_id() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let call = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#;

        write_session(
            &dir,
            id,
            &[
                call,
                call,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(
            tool_uses(&transcript),
            vec![("toolu_1".to_string(), Some("first".to_string()), false)]
        );
    }

    #[test]
    fn get_conversation_pairs_a_result_with_the_first_block_of_a_repeated_tool_id() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"again"},{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(
            tool_uses(&transcript),
            vec![
                ("toolu_1".to_string(), Some("first".to_string()), false),
                ("toolu_1".to_string(), None, false),
            ]
        );
    }

    #[test]
    fn list_conversations_counts_a_repeated_tool_call_like_the_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","message":{"role":"user","content":"read twice"}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"first"}]}}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_2","name":"Read","input":{}}]}}"#,
            ],
        );

        let summaries = list_conversations_impl(tmp.path(), "proj").unwrap();
        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(transcript.messages.len(), 2);
        assert_eq!(summaries[0].message_count, transcript.messages.len());
    }

    #[test]
    fn get_conversation_ignores_sidechain_tool_results() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_main","name":"Agent","input":{}}]}}"#,
                r#"{"type":"assistant","parent_tool_use_id":"toolu_main","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_side","name":"Read","input":{}}]}}"#,
                r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_side","content":"from a subagent"}]}}"#,
                r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_main","content":"forged by a subagent"}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_main","content":"main result"}]}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(
            tool_uses(&transcript),
            vec![(
                "toolu_main".to_string(),
                Some("main result".to_string()),
                false
            )]
        );
    }

    const MAIN_TRANSCRIPT: [&str; 4] = [
        r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"delegate"}}"#,
        r#"{"type":"assistant","uuid":"a1","message":{"id":"msg_1","role":"assistant","content":[{"type":"tool_use","id":"toolu_agent","name":"Agent","input":{"description":"d"}}]}}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_agent","content":"done"}]}}"#,
        r#"{"type":"assistant","uuid":"a2","message":{"id":"msg_2","role":"assistant","content":[{"type":"text","text":"all done"}]}}"#,
    ];

    const SUBAGENT_FILE: [&str; 5] = [
        r#"{"type":"user","isSidechain":true,"agentId":"a1","message":{"role":"user","content":"the subagent prompt"}}"#,
        r#"{"type":"attachment","isSidechain":true,"agentId":"a1"}"#,
        r#"{"type":"assistant","isSidechain":true,"agentId":"a1","message":{"id":"msg_s1","role":"assistant","content":[{"type":"text","text":"subagent text"},{"type":"tool_use","id":"toolu_sub","name":"Bash","input":{"command":"ls"}}]}}"#,
        r#"{"type":"user","isSidechain":true,"agentId":"a1","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_sub","content":"out"}]}}"#,
        r#"{"type":"assistant","isSidechain":true,"agentId":"a1","message":{"id":"msg_s2","role":"assistant","content":[{"type":"text","text":"sub done"}]}}"#,
    ];

    fn write_subagent(dir: &Path, session_id: &str, agent: &str, meta: &str, lines: &[&str]) {
        let subagents = dir.join(session_id).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::write(subagents.join(format!("agent-{agent}.meta.json")), meta).unwrap();
        fs::write(
            subagents.join(format!("agent-{agent}.jsonl")),
            lines.join("\n"),
        )
        .unwrap();
    }

    const SUBAGENT_META: &str = r#"{"agentType":"general-purpose","description":"d","toolUseId":"toolu_agent","spawnDepth":1,"requestShape":"foreground"}"#;

    fn agent_activities(transcript: &ConversationTranscript) -> Vec<crate::chat::SubagentCall> {
        transcript
            .messages
            .iter()
            .flat_map(|m| m.blocks.iter().flatten())
            .find_map(|b| match b {
                MessageBlock::ToolUse {
                    tool_name,
                    activities,
                    ..
                } if tool_name == "Agent" => Some(activities.clone()),
                _ => None,
            })
            .expect("the transcript holds an Agent call")
    }

    #[test]
    fn get_conversation_puts_the_tool_calls_of_a_subagent_under_its_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &MAIN_TRANSCRIPT);
        write_subagent(&dir, id, "a1", SUBAGENT_META, &SUBAGENT_FILE);

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        let roles: Vec<&str> = transcript
            .messages
            .iter()
            .map(|m| m.role.as_str())
            .collect();
        assert_eq!(roles, ["user", "assistant"]);
        assert_eq!(block_kinds(&transcript.messages[1]), ["tool_use", "text"]);
        assert_eq!(
            tool_uses(&transcript),
            vec![("toolu_agent".to_string(), Some("done".to_string()), false)]
        );
        assert_eq!(
            agent_activities(&transcript),
            vec![crate::chat::SubagentCall {
                tool_id: "toolu_sub".to_string(),
                tool_name: "Bash".to_string(),
                input_json: r#"{"command":"ls"}"#.to_string(),
            }]
        );
    }

    #[test]
    fn a_subagent_file_without_a_known_parent_adds_no_activity() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &MAIN_TRANSCRIPT);
        write_subagent(
            &dir,
            id,
            "a1",
            r#"{"toolUseId":"toolu_unknown"}"#,
            &SUBAGENT_FILE,
        );
        write_subagent(
            &dir,
            id,
            "a2",
            r#"{"agentType":"general-purpose"}"#,
            &SUBAGENT_FILE,
        );
        write_subagent(&dir, id, "a3", "not json", &SUBAGENT_FILE);
        let orphan = dir.join(id).join("subagents").join("agent-a4.meta.json");
        fs::write(orphan, SUBAGENT_META).unwrap();

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert!(agent_activities(&transcript).is_empty());
        assert_eq!(tool_uses(&transcript).len(), 1);
    }

    #[test]
    fn a_session_without_subagent_files_has_no_activities() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(&dir, id, &MAIN_TRANSCRIPT);

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert!(agent_activities(&transcript).is_empty());
    }

    #[test]
    fn a_sidechain_line_in_the_main_transcript_is_not_a_message() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let mut lines: Vec<&str> = MAIN_TRANSCRIPT[..2].to_vec();
        lines.extend(SUBAGENT_FILE);
        lines.extend(&MAIN_TRANSCRIPT[2..]);
        write_session(&dir, id, &lines);

        let summaries = list_conversations_impl(tmp.path(), "proj").unwrap();
        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(transcript.messages.len(), 2);
        assert_eq!(block_kinds(&transcript.messages[1]), ["tool_use", "text"]);
        assert_eq!(summaries[0].message_count, transcript.messages.len());
        assert_eq!(summaries[0].preview, "delegate");
    }

    #[test]
    fn subagent_call_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let call = crate::chat::SubagentCall {
            tool_id: String::new(),
            tool_name: String::new(),
            input_json: String::new(),
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&call),
            crate::ts_mirror::ts_interface_fields(ts, "SubagentCall")
        );
    }

    #[test]
    fn get_conversation_keeps_the_text_of_a_user_message_that_also_holds_a_tool_result() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        write_session(
            &dir,
            id,
            &[
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"file body"},{"type":"text","text":"and now continue"}]}}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();

        assert_eq!(
            tool_uses(&transcript),
            vec![("toolu_1".to_string(), Some("file body".to_string()), false)]
        );
        assert_eq!(transcript.messages.len(), 2);
        assert_eq!(transcript.messages[1].role, "user");
        assert_eq!(transcript.messages[1].content, "and now continue");
    }

    #[test]
    fn history_tool_use_has_the_live_tool_use_fields() {
        let history = serde_json::to_value(MessageBlock::ToolUse {
            tool_id: "toolu_1".to_string(),
            tool_name: "Read".to_string(),
            input: "{}".to_string(),
            result: None,
            is_error: false,
            activities: Vec::new(),
        })
        .unwrap();
        let live = serde_json::to_value(
            speedwave_runtime::api::stream::state_tree::MessageBlock::ToolUse {
                tool_id: "toolu_1".to_string(),
                tool_name: "Read".to_string(),
                input: "{}".to_string(),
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

    #[test]
    fn history_tool_use_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/state-tree.ts");
        let block = MessageBlock::ToolUse {
            tool_id: "toolu_1".to_string(),
            tool_name: "Read".to_string(),
            input: "{}".to_string(),
            result: None,
            is_error: false,
            activities: Vec::new(),
        };
        let mut expected: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "ToolUseState");
        expected.push("type");
        expected.push("activities");
        expected.sort_unstable();
        assert_eq!(crate::ts_mirror::rust_fields(&block), expected);
        assert!(
            include_str!("../../src/src/app/models/chat.ts")
                .contains("  activities: readonly SubagentCall[];"),
            "HistoryToolUse must declare the activities of a subagent call"
        );
    }

    #[test]
    fn history_message_block_variants_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let samples = [
            MessageBlock::Text {
                content: String::new(),
            },
            MessageBlock::Thinking {
                content: String::new(),
            },
            MessageBlock::Error {
                content: String::new(),
            },
            MessageBlock::ControlChip {
                command: String::new(),
                argument: String::new(),
            },
            MessageBlock::TurnOrigin {
                origin: crate::chat::TurnOrigin::Scheduled,
            },
            MessageBlock::ToolUse {
                tool_id: String::new(),
                tool_name: String::new(),
                input: String::new(),
                result: None,
                is_error: false,
                activities: Vec::new(),
            },
        ];
        let union = crate::ts_mirror::ts_tagged_union(ts, "HistoryMessageBlock");
        assert_eq!(union.named, ["HistoryToolUse"]);
        let mut rust_tags = Vec::new();
        for sample in &samples {
            let json = serde_json::to_value(sample).unwrap();
            let tag = json["type"].as_str().unwrap().to_string();
            if tag == "tool_use" {
                assert!(ts.contains(
                    "export interface HistoryToolUse extends ToolUseState {\n  type: 'tool_use';"
                ));
            } else {
                assert_eq!(
                    union.inline.get(&tag),
                    Some(&crate::ts_mirror::rust_fields(sample)),
                    "HistoryMessageBlock member `{tag}` must carry the fields of the Rust variant"
                );
            }
            rust_tags.push(tag);
        }
        let mut ts_tags: Vec<String> = union.inline.keys().cloned().collect();
        ts_tags.push("tool_use".to_string());
        ts_tags.sort_unstable();
        rust_tags.sort_unstable();
        assert_eq!(rust_tags, ts_tags);
    }

    const RESUME_TRANSCRIPT: &str =
        include_str!("../tests/fixtures/cc-resume-transcript.sanitized.jsonl");
    const RESUME_TRANSCRIPT_AFTER: &str =
        include_str!("../tests/fixtures/cc-resume-transcript-after.sanitized.jsonl");
    const RESUME_STDOUT: &str = include_str!("../tests/fixtures/cc-resume-stdout.sanitized.ndjson");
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

    fn resumed_result() -> serde_json::Value {
        RESUME_STDOUT
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .find(|l| l["type"] == "result")
            .expect("the resumed run ends in a result")
    }

    fn snapshot_of_capture(transcript: &str) -> ResumeSnapshot {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let lines: Vec<&str> = transcript.lines().collect();
        write_session(&dir, RESUMED_SESSION, &lines);
        compute_resume_snapshot_impl(tmp.path(), "proj", RESUMED_SESSION).unwrap()
    }

    fn resumed_results(
        parser: &mut crate::chat::StreamParser,
        stdout: &[serde_json::Value],
    ) -> Vec<crate::chat::StreamChunk> {
        stdout
            .iter()
            .flat_map(|l| parser.parse_line(l).0)
            .filter(|c| matches!(c, crate::chat::StreamChunk::Result { .. }))
            .collect()
    }

    fn model_usage_sum(line: &serde_json::Value) -> crate::chat::TurnUsage {
        let models = line["modelUsage"].as_object().unwrap();
        let total = |key: &str| models.values().map(|m| m[key].as_u64().unwrap()).sum();
        crate::chat::TurnUsage {
            input_tokens: total("inputTokens"),
            output_tokens: total("outputTokens"),
            cache_read_tokens: total("cacheReadInputTokens"),
            cache_write_tokens: total("cacheCreationInputTokens"),
        }
    }

    fn usage_between(
        after: crate::chat::TurnUsage,
        before: crate::chat::TurnUsage,
    ) -> crate::chat::TurnUsage {
        crate::chat::TurnUsage {
            input_tokens: after.input_tokens - before.input_tokens,
            output_tokens: after.output_tokens - before.output_tokens,
            cache_read_tokens: after.cache_read_tokens - before.cache_read_tokens,
            cache_write_tokens: after.cache_write_tokens - before.cache_write_tokens,
        }
    }

    #[test]
    fn a_resumed_first_turn_is_charged_only_for_itself() {
        let exit_state = last_cost_state(RESUME_TRANSCRIPT);
        let result = resumed_result();
        let expected_turn_cost = result["total_cost_usd"].as_f64().unwrap()
            - exit_state["totalCostUSD"].as_f64().unwrap();
        let expected_turn_usage =
            usage_between(model_usage_sum(&result), model_usage_sum(&exit_state));
        assert!(expected_turn_cost > 0.0);
        let mut parser = crate::chat::StreamParser::new();
        parser.restore_resume_snapshot(snapshot_of_capture(RESUME_TRANSCRIPT));
        assert_eq!(
            parser.previous_session_usage(),
            model_usage_sum(&exit_state)
        );

        let stdout: Vec<serde_json::Value> = RESUME_STDOUT
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let results = resumed_results(&mut parser, &stdout);

        let [crate::chat::StreamChunk::Result {
            total_cost,
            turn_cost,
            turn_usage,
            ..
        }] = results.as_slice()
        else {
            panic!("the resumed turn must end in one result: {results:?}");
        };
        assert_eq!(*total_cost, result["total_cost_usd"].as_f64());
        assert!(
            (turn_cost.unwrap() - expected_turn_cost).abs() < 1e-12,
            "the first turn after a resume was charged {turn_cost:?}"
        );
        assert_eq!(*turn_usage, Some(expected_turn_usage));
    }

    #[test]
    fn a_resumed_first_turn_takes_its_tokens_from_the_restored_model_usage() {
        let exit_state = last_cost_state(RESUME_TRANSCRIPT);
        let result = resumed_result();
        let mut parser = crate::chat::StreamParser::new();
        parser.restore_resume_snapshot(snapshot_of_capture(RESUME_TRANSCRIPT));

        let stdout: Vec<serde_json::Value> = RESUME_STDOUT
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .map(|mut l| {
                if l["type"] == "result" {
                    l.as_object_mut().unwrap().remove("usage");
                }
                l
            })
            .collect();
        let results = resumed_results(&mut parser, &stdout);

        let [crate::chat::StreamChunk::Result { turn_usage, .. }] = results.as_slice() else {
            panic!("the resumed turn must end in one result: {results:?}");
        };
        assert_eq!(
            *turn_usage,
            Some(usage_between(
                model_usage_sum(&result),
                model_usage_sum(&exit_state)
            ))
        );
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
            crate::chat::TurnUsage {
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
        assert_eq!(snapshot.usage(), crate::chat::TurnUsage::default());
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
            crate::chat::TurnUsage {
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

    const SCHEDULED_TURN_LINE: &str = r#"{"type":"user","isMeta":true,"promptSource":"system","turnOrigin":"scheduled","uuid":"u-cron","message":{"role":"user","content":"reply with the word CRONFIRED only."},"timestamp":"2026-11-06T17:28:00Z"}"#;
    const TASK_NOTIFICATION_TURN_LINE: &str = r#"{"type":"user","promptSource":"system","turnOrigin":"task_notification","origin":{"kind":"task-notification"},"uuid":"u-task","message":{"role":"user","content":"<task-notification>\n<task-id>b2s3bnh3p</task-id>\n<status>completed</status>\n</task-notification>"},"timestamp":"2026-11-06T17:25:57Z"}"#;

    fn turn_origin_of(msg: &ConversationMessage) -> Option<crate::chat::TurnOrigin> {
        match msg.blocks.as_deref() {
            Some([MessageBlock::TurnOrigin { origin }]) => Some(*origin),
            _ => None,
        }
    }

    #[test]
    fn parse_jsonl_message_turns_a_scheduled_prompt_into_a_turn_origin_row() {
        let msg = parse_jsonl_message(SCHEDULED_TURN_LINE).expect("scheduled turn must be kept");
        assert_eq!(msg.role, "user");
        assert_eq!(
            turn_origin_of(&msg),
            Some(crate::chat::TurnOrigin::Scheduled)
        );
        assert_eq!(msg.uuid.as_deref(), Some("u-cron"));
        assert_eq!(msg.timestamp.as_deref(), Some("2026-11-06T17:28:00Z"));
        assert!(msg.content.is_empty(), "the prompt text is not shown");
    }

    #[test]
    fn parse_jsonl_message_turns_a_task_notification_into_a_turn_origin_row() {
        let msg = parse_jsonl_message(TASK_NOTIFICATION_TURN_LINE)
            .expect("task notification turn must be kept");
        assert_eq!(
            turn_origin_of(&msg),
            Some(crate::chat::TurnOrigin::TaskNotification)
        );
        assert!(
            msg.content.is_empty(),
            "the notification markup is not shown"
        );
    }

    #[test]
    fn parse_jsonl_message_keeps_composer_messages_and_unknown_origins_as_they_were() {
        let sdk = r#"{"type":"user","promptSource":"sdk","turnOrigin":"sdk","message":{"role":"user","content":"hello"}}"#;
        let msg = parse_jsonl_message(sdk).unwrap();
        assert_eq!(msg.content, "hello");
        assert_eq!(turn_origin_of(&msg), None);

        let unknown = r#"{"type":"user","isMeta":true,"promptSource":"system","turnOrigin":"something_new","message":{"role":"user","content":"x"}}"#;
        assert!(parse_jsonl_message(unknown).is_none());

        let not_system = r#"{"type":"user","promptSource":"sdk","turnOrigin":"scheduled","message":{"role":"user","content":"typed"}}"#;
        assert_eq!(parse_jsonl_message(not_system).unwrap().content, "typed");
    }

    #[test]
    fn get_conversation_starts_a_self_started_turn_with_its_origin_row() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                r#"{"type":"user","uuid":"u1","promptSource":"sdk","message":{"role":"user","content":"run it in the background"},"timestamp":"2026-11-06T17:25:40Z"}"#,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"STARTED"}]},"timestamp":"2026-11-06T17:25:42Z"}"#,
                TASK_NOTIFICATION_TURN_LINE,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"FINISHED"}]},"timestamp":"2026-11-06T17:25:59Z"}"#,
                SCHEDULED_TURN_LINE,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        let rows: Vec<(String, Option<crate::chat::TurnOrigin>, String)> = transcript
            .messages
            .iter()
            .map(|m| (m.role.clone(), turn_origin_of(m), m.content.clone()))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("user".into(), None, "run it in the background".into()),
                ("assistant".into(), None, "STARTED".into()),
                (
                    "user".into(),
                    Some(crate::chat::TurnOrigin::TaskNotification),
                    String::new()
                ),
                ("assistant".into(), None, "FINISHED".into()),
                (
                    "user".into(),
                    Some(crate::chat::TurnOrigin::Scheduled),
                    String::new()
                ),
                ("assistant".into(), None, "CRONFIRED".into()),
            ]
        );
    }

    #[test]
    fn list_conversations_does_not_count_or_preview_turn_origin_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                SCHEDULED_TURN_LINE,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"first typed question"},"timestamp":"2026-11-06T17:29:00Z"}"#,
            ],
        );

        let list = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].preview, "first typed question");
        assert_eq!(list[0].message_count, 2);
    }

    const SKILL_COMMAND_LINE: &str = r#"{"type":"user","uuid":"u-skill","message":{"role":"user","content":"<command-name>/review</command-name>\n<command-message>review</command-message>\n<command-args>the branch</command-args>"},"timestamp":"2026-11-06T17:20:00Z"}"#;

    #[test]
    fn a_restored_command_line_and_a_turn_origin_row_keep_their_order_and_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = setup_sessions_dir(tmp.path(), "proj");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        write_session(
            &dir,
            id,
            &[
                SKILL_COMMAND_LINE,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"REVIEWED"}]},"timestamp":"2026-11-06T17:20:05Z"}"#,
                SCHEDULED_TURN_LINE,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"CRONFIRED"}]},"timestamp":"2026-11-06T17:28:01Z"}"#,
            ],
        );

        let transcript = get_conversation_impl(tmp.path(), "proj", id).unwrap();
        let rows: Vec<(String, Option<crate::chat::TurnOrigin>, String)> = transcript
            .messages
            .iter()
            .map(|m| (m.role.clone(), turn_origin_of(m), m.content.clone()))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("user".into(), None, "/review the branch".into()),
                ("assistant".into(), None, "REVIEWED".into()),
                (
                    "user".into(),
                    Some(crate::chat::TurnOrigin::Scheduled),
                    String::new()
                ),
                ("assistant".into(), None, "CRONFIRED".into()),
            ]
        );

        let list = list_conversations_impl(tmp.path(), "proj").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].preview, "/review the branch");
        assert_eq!(
            list[0].message_count, 3,
            "the command line counts, the turn-origin row does not"
        );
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
    fn conversation_summary_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let summary = ConversationSummary {
            session_id: "s1".to_string(),
            timestamp: None,
            title: None,
            preview: String::new(),
            message_count: 0,
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&summary),
            crate::ts_mirror::ts_interface_fields(ts, "ConversationSummary")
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
        serde_json::from_str(crate::control_channel::test_support::SESSION_TITLE_FIXTURE).unwrap()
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
        let transcript = get_conversation_impl(tmp.path(), "proj", session_id).unwrap();
        let chips: Vec<(String, String)> = transcript
            .messages
            .iter()
            .filter_map(|m| match m.blocks.as_deref() {
                Some([MessageBlock::ControlChip { command, argument }]) => {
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
            transcript.messages.iter().any(|m| m.role == "user"
                && m.content == "/rename"
                && m.blocks
                    .as_deref()
                    .is_some_and(|b| matches!(b, [MessageBlock::Text { .. }]))),
            "the bare /rename entry comes back as the typed line, like any other command"
        );
        assert!(
            transcript
                .messages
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
