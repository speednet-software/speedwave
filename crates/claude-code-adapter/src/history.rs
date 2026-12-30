use std::collections::HashMap;

use std::fmt;

use std::fs;

use std::io::{BufRead, BufReader};

use std::path::{Path, PathBuf};

use speedwave_harness_protocol::{
    parse_control_command, HistoryBlock, HistoryMessage, HistoryRole, OperationError,
    OperationErrorCode, SubagentCall, TurnOrigin, TurnUsage,
};

use crate::lines::{is_sidechain_event, subagent_calls, tool_result_text};

use crate::session_id::check_session_id;

use crate::tool_input::{normalize_tool_input, tool_kind};

use crate::usage::turn_usage_from_jsonl;

const MAX_TRANSCRIPT_LINES: usize = 10_000;

const SYNTHETIC_MODEL: &str = "<synthetic>";

/// Why a Claude Code transcript could not be read.
#[derive(Debug)]
pub struct HistoryError {
    code: OperationErrorCode,
    message: &'static str,
}

/// What the opening lines of a transcript show of a conversation, counted as the history list counts.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TranscriptHead {
    /// Messages of the rebuilt conversation, leaving out control chips and turn-origin rows.
    pub message_count: usize,
    /// Counted messages that a person wrote.
    pub user_message_count: usize,
    /// Text of the first counted user message, empty when there is none.
    pub first_user_text: String,
    /// Timestamp of the last counted message that has one.
    pub last_timestamp: Option<String>,
}

#[derive(Default)]
struct HeadTally {
    dedupe: TranscriptDedupe,
    previous: Option<HistoryMessage>,
    head: TranscriptHead,
}

#[derive(Default)]
struct TranscriptDedupe {
    last_assistant_content: Option<String>,
    calls: HashMap<String, (usize, usize)>,
}

impl HistoryError {
    fn new(code: OperationErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }

    pub(crate) fn failure(&self) -> OperationError {
        OperationError {
            code: self.code,
            message: self.message.to_string(),
        }
    }
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for HistoryError {}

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

    fn admits(&mut self, parsed: &serde_json::Value, msg: &HistoryMessage) -> bool {
        !is_synthetic_chip_reply(msg) && self.dedupe.admit(parsed, msg, self.head.message_count)
    }

    fn count(&mut self, msg: HistoryMessage) {
        if !self.previous.as_ref().is_some_and(|p| joins_turn(p, &msg)) {
            self.head.message_count += 1;
        }
        if msg.role == HistoryRole::User {
            self.head.user_message_count += 1;
        }
        if msg.timestamp.is_some() {
            self.head.last_timestamp.clone_from(&msg.timestamp);
        }
        if self.head.first_user_text.is_empty() && msg.role == HistoryRole::User {
            self.head.first_user_text.clone_from(&msg.content);
        }
        self.previous = Some(msg);
    }
}

impl TranscriptDedupe {
    fn admit(&mut self, parsed: &serde_json::Value, msg: &HistoryMessage, position: usize) -> bool {
        let tool_ids: Vec<(usize, &str)> = if is_sidechain_event(parsed) {
            Vec::new()
        } else {
            msg.blocks
                .iter()
                .flatten()
                .enumerate()
                .filter_map(|(index, block)| match block {
                    HistoryBlock::ToolUse { tool_id, .. } if !tool_id.is_empty() => {
                        Some((index, tool_id.as_str()))
                    }
                    _ => None,
                })
                .collect()
        };
        let repeated = msg.role == HistoryRole::Assistant && self.repeats(&tool_ids, msg);
        if !repeated {
            self.last_assistant_content =
                (msg.role == HistoryRole::Assistant).then(|| msg.content.clone());
            for (index, tool_id) in tool_ids {
                self.calls
                    .entry(tool_id.to_string())
                    .or_insert((position, index));
            }
        }
        !repeated
    }

    fn repeats(&self, tool_ids: &[(usize, &str)], msg: &HistoryMessage) -> bool {
        let has_new_call = tool_ids.iter().any(|(_, id)| !self.calls.contains_key(*id));
        let repeats_previous = self
            .last_assistant_content
            .as_ref()
            .is_some_and(|prev| prev.contains(&msg.content));
        !has_new_call && repeats_previous
    }
}

/// Rebuilds the conversation of a session from the transcript Claude Code wrote under `config_dir`.
pub fn read_conversation(
    config_dir: &Path,
    session_id: &str,
) -> Result<Vec<HistoryMessage>, HistoryError> {
    validate_session_id(session_id)?;

    let workspace_dir = resolve_workspace_dir(&config_dir.join("projects"));
    let path = workspace_dir.join(format!("{session_id}.jsonl"));
    let file = fs::File::open(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            HistoryError::new(
                OperationErrorCode::NotFound,
                "the session file does not exist",
            )
        } else {
            HistoryError::new(
                OperationErrorCode::Unreadable,
                "the session file cannot be opened",
            )
        }
    })?;

    let mut messages: Vec<HistoryMessage> = Vec::new();
    let mut dedupe = TranscriptDedupe::default();
    for line in BufReader::new(file).lines().take(MAX_TRANSCRIPT_LINES) {
        let line = line.map_err(|_| {
            HistoryError::new(
                OperationErrorCode::Unreadable,
                "the session file cannot be read",
            )
        })?;
        if let Some(parsed) = parse_jsonl_line(&line) {
            attach_tool_results(&parsed, &mut messages, &dedupe.calls);
            let entry = parse_jsonl_entry(&parsed).filter(|_| !is_sidechain_event(&parsed));
            if let Some(msg) = entry {
                if dedupe.admit(&parsed, &msg, messages.len()) {
                    messages.push(msg);
                }
            }
        }
    }

    fold_history_control_chips(&mut messages);
    fold_assistant_turns(&mut messages);
    attach_subagent_calls(
        &mut messages,
        read_subagent_calls(&workspace_dir.join(session_id)),
    );

    log::debug!("read conversation messages={}", messages.len());
    Ok(messages)
}

/// Counts the messages and finds the first user text in the given transcript lines.
pub fn summarize_transcript_head<'a>(lines: impl IntoIterator<Item = &'a str>) -> TranscriptHead {
    let mut tally = HeadTally::default();
    for line in lines {
        tally.record(line);
    }
    tally.head
}

/// Directory under `config_dir` that holds the session transcripts of the workspace.
pub fn session_dir(config_dir: &Path) -> PathBuf {
    resolve_workspace_dir(&config_dir.join("projects"))
}

fn counted_candidate(line: &str) -> Option<(serde_json::Value, HistoryMessage)> {
    let parsed = parse_jsonl_line(line).filter(|p| !is_sidechain_event(p));
    let msg = parsed.as_ref().and_then(parse_jsonl_entry);
    parsed.zip(msg)
}

fn is_turn_origin_message(msg: &HistoryMessage) -> bool {
    matches!(
        msg.blocks.as_deref(),
        Some([HistoryBlock::TurnOrigin { .. }])
    )
}

fn validate_session_id(id: &str) -> Result<(), HistoryError> {
    check_session_id(id).map_err(|_| invalid_session_id())
}

fn invalid_session_id() -> HistoryError {
    HistoryError::new(
        OperationErrorCode::InvalidRequest,
        "the session id is not a lowercase UUID",
    )
}

fn resolve_workspace_dir(projects_dir: &Path) -> PathBuf {
    let default = projects_dir.join("-workspace");
    if default.is_dir() || !projects_dir.is_dir() {
        default
    } else {
        only_or_newest_project_dir(projects_dir).unwrap_or(default)
    }
}

fn only_or_newest_project_dir(projects_dir: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = fs::read_dir(projects_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    match candidates.len() {
        0 => None,
        1 => {
            log::info!("workspace dir fallback: using the only subdir of the projects dir");
            Some(candidates.remove(0))
        }
        count => {
            candidates.sort_by(|a, b| {
                let ma = a.metadata().and_then(|m| m.modified()).ok();
                let mb = b.metadata().and_then(|m| m.modified()).ok();
                mb.cmp(&ma).then_with(|| a.cmp(b))
            });
            log::warn!("multiple project dirs found count={count}, using the newest");
            Some(candidates.remove(0))
        }
    }
}

fn attach_tool_results(
    parsed: &serde_json::Value,
    messages: &mut [HistoryMessage],
    calls: &HashMap<String, (usize, usize)>,
) {
    let Some(blocks) = parsed["message"]["content"].as_array() else {
        return;
    };
    let main_thread = !is_sidechain_event(parsed);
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
            Some(HistoryBlock::ToolUse {
                result, is_error, ..
            }) => {
                *result = Some(tool_result_text(block));
                *is_error = block["is_error"].as_bool().unwrap_or(false);
            }
            _ => log::debug!(
                "skipping tool_result without a matching main-thread tool_use tool_use_id={tool_use_id}"
            ),
        }
    }
}

fn parse_jsonl_entry(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    match parsed["type"].as_str().unwrap_or("") {
        "user" => parse_user_entry(parsed),
        "assistant" => parse_assistant_message(parsed),
        "result" => parse_result_message(parsed),
        _ => None,
    }
}

fn parse_user_entry(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    match self_started_turn_origin(parsed) {
        Some(origin) => Some(turn_origin_message(parsed, origin)),
        None => parse_user_line_entry(parsed),
    }
}

fn parse_user_line_entry(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    let meta_reason = if parsed["isMeta"].as_bool().unwrap_or(false) {
        Some("isMeta")
    } else if parsed["message"]["isMeta"].as_bool().unwrap_or(false) {
        Some("message.isMeta")
    } else {
        None
    };
    match command_line_from_synthetic_entry(parsed, meta_reason.is_some()) {
        Some(line) => Some(command_line_message(parsed, line)),
        None => parse_plain_user_entry(parsed, meta_reason),
    }
}

fn parse_plain_user_entry(
    parsed: &serde_json::Value,
    meta_reason: Option<&str>,
) -> Option<HistoryMessage> {
    let reason =
        meta_reason.or_else(|| is_synthetic_user_entry(parsed).then_some("synthetic-content"));
    match reason {
        Some(reason) => {
            log::debug!(
                "skipping synthetic user JSONL entry reason={reason} uuid={}",
                parsed["uuid"].as_str().unwrap_or("?")
            );
            None
        }
        None => parse_user_message(parsed),
    }
}

fn self_started_turn_origin(parsed: &serde_json::Value) -> Option<TurnOrigin> {
    if parsed["promptSource"].as_str() != Some("system") {
        return None;
    }
    match parsed["turnOrigin"].as_str()? {
        "scheduled" => Some(TurnOrigin::Scheduled),
        "task_notification" => Some(TurnOrigin::TaskNotification),
        _ => None,
    }
}

fn turn_origin_message(parsed: &serde_json::Value, origin: TurnOrigin) -> HistoryMessage {
    plain_message(
        parsed,
        HistoryRole::User,
        String::new(),
        vec![HistoryBlock::TurnOrigin { origin }],
    )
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

fn command_line_from_synthetic_entry(parsed: &serde_json::Value, is_meta: bool) -> Option<String> {
    let text = synthetic_entry_text(&parsed["message"]["content"])?;
    let line = command_line_of(&text)?;
    let is_control = parse_control_command(&line).is_some();
    (is_control || !is_meta).then_some(line)
}

fn synthetic_entry_text(content: &serde_json::Value) -> Option<String> {
    match content.as_str() {
        Some(s) => Some(s.to_string()),
        None => Some(
            content
                .as_array()?
                .iter()
                .filter(|b| b["type"].as_str() == Some("text"))
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

fn command_line_of(text: &str) -> Option<String> {
    Some(text).filter(|t| text_is_synthetic(t))?;
    let name = Some(tag_body(text, "command-name")?.trim()).filter(|n| !n.is_empty())?;
    let args = tag_body(text, "command-args").unwrap_or("").trim();
    Some(if args.is_empty() {
        name.to_string()
    } else {
        format!("{name} {args}")
    })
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

fn tag_body<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{tag}>"))? + start;
    Some(&text[start..end])
}

fn command_line_message(parsed: &serde_json::Value, line: String) -> HistoryMessage {
    plain_message(
        parsed,
        HistoryRole::User,
        line.clone(),
        vec![HistoryBlock::Text { content: line }],
    )
}

fn parse_user_message(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    let content = &parsed["message"]["content"];
    match content.as_str() {
        Some(text) => (!text.is_empty()).then(|| {
            plain_message(
                parsed,
                HistoryRole::User,
                text.to_string(),
                vec![HistoryBlock::Text {
                    content: text.to_string(),
                }],
            )
        }),
        None => parse_user_blocks(parsed, content.as_array()?),
    }
}

fn parse_user_blocks(
    parsed: &serde_json::Value,
    raw_blocks: &[serde_json::Value],
) -> Option<HistoryMessage> {
    let only_tool_results = raw_blocks
        .iter()
        .all(|b| b["type"].as_str().unwrap_or("") == "tool_result");
    let texts: Vec<&str> = raw_blocks
        .iter()
        .filter(|b| b["type"].as_str() == Some("text"))
        .filter_map(|b| b["text"].as_str())
        .collect();
    (!only_tool_results && !texts.is_empty()).then(|| {
        plain_message(
            parsed,
            HistoryRole::User,
            texts.join("\n"),
            texts
                .iter()
                .map(|t| HistoryBlock::Text {
                    content: (*t).to_string(),
                })
                .collect(),
        )
    })
}

fn parse_assistant_message(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    let rich_blocks: Vec<HistoryBlock> = parsed["message"]["content"]
        .as_array()?
        .iter()
        .filter_map(assistant_block)
        .collect();
    (!rich_blocks.is_empty()).then(|| assistant_message(parsed, rich_blocks))
}

fn assistant_message(parsed: &serde_json::Value, rich_blocks: Vec<HistoryBlock>) -> HistoryMessage {
    let message = &parsed["message"];
    let line_uuid = parsed["uuid"].as_str().map(String::from);
    let model = message["model"].as_str().map(String::from);
    let main_thread = !is_sidechain_event(parsed);
    let response_id = message["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(String::from);
    let (uuid, response_ids, usage) = if main_thread {
        (
            response_id.clone().or(line_uuid),
            Some(response_id.into_iter().collect::<Vec<_>>()),
            message.get("usage").and_then(turn_usage_from_jsonl),
        )
    } else {
        (line_uuid, None, None)
    };

    HistoryMessage {
        role: HistoryRole::Assistant,
        content: assistant_flat_content(&rich_blocks),
        blocks: Some(rich_blocks),
        timestamp: parsed["timestamp"].as_str().map(String::from),
        uuid,
        model,
        usage,
        response_ids,
    }
}

fn assistant_block(block: &serde_json::Value) -> Option<HistoryBlock> {
    match block["type"].as_str().unwrap_or("") {
        "text" => block["text"].as_str().map(|t| HistoryBlock::Text {
            content: t.to_string(),
        }),
        "thinking" => block["thinking"].as_str().map(|t| HistoryBlock::Thinking {
            content: t.to_string(),
        }),
        "tool_use" => block["name"].as_str().map(|name| HistoryBlock::ToolUse {
            tool_id: block["id"].as_str().unwrap_or_default().to_string(),
            tool_name: name.to_string(),
            kind: tool_kind(name),
            input: normalize_tool_input(name, &block["input"].to_string()),
            result: None,
            is_error: false,
            activities: Vec::new(),
        }),
        _ => None,
    }
}

fn parse_result_message(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    let result_text = parsed["result"].as_str().unwrap_or("");
    (!result_text.trim().is_empty()).then(|| result_message(parsed, result_text))
}

fn result_message(parsed: &serde_json::Value, result_text: &str) -> HistoryMessage {
    let block = if parsed["is_error"].as_bool().unwrap_or(false) {
        HistoryBlock::Error {
            content: result_text.to_string(),
        }
    } else {
        HistoryBlock::Text {
            content: result_text.to_string(),
        }
    };
    let mut message = plain_message(
        parsed,
        HistoryRole::Assistant,
        result_text.to_string(),
        vec![block],
    );
    message.uuid = None;
    message
}

fn plain_message(
    parsed: &serde_json::Value,
    role: HistoryRole,
    content: String,
    blocks: Vec<HistoryBlock>,
) -> HistoryMessage {
    HistoryMessage {
        role,
        content,
        blocks: Some(blocks),
        timestamp: parsed["timestamp"].as_str().map(String::from),
        uuid: parsed["uuid"].as_str().map(String::from),
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn fold_history_control_chips(messages: &mut Vec<HistoryMessage>) {
    let mut i = 0;
    while i < messages.len() {
        if let Some((command, argument)) = control_chip_at(messages, i) {
            messages[i].blocks = Some(vec![HistoryBlock::ControlChip { command, argument }]);

            let next_is_synthetic = messages.get(i + 1).is_some_and(is_synthetic_chip_reply);
            if next_is_synthetic {
                messages.remove(i + 1);
            }
        }
        i += 1;
    }
}

fn control_chip_at(messages: &[HistoryMessage], i: usize) -> Option<(String, String)> {
    match messages.get(i)?.blocks.as_deref() {
        Some([HistoryBlock::Text { content }]) if is_control_chip_user(&messages[i]) => {
            parse_control_command(content)
                .map(|(command, argument)| (command.to_string(), argument.to_string()))
        }
        _ => None,
    }
}

fn is_control_chip_user(msg: &HistoryMessage) -> bool {
    msg.role == HistoryRole::User && parse_control_command(&msg.content).is_some()
}

fn is_synthetic_chip_reply(msg: &HistoryMessage) -> bool {
    msg.role == HistoryRole::Assistant && msg.model.as_deref() == Some(SYNTHETIC_MODEL)
}

fn fold_assistant_turns(messages: &mut Vec<HistoryMessage>) {
    let mut folded: Vec<HistoryMessage> = Vec::with_capacity(messages.len());
    for message in messages.drain(..) {
        match folded.last_mut() {
            Some(turn) if joins_turn(turn, &message) => absorb_response(turn, message),
            _ => folded.push(message),
        }
    }
    *messages = folded;
}

fn joins_turn(previous: &HistoryMessage, next: &HistoryMessage) -> bool {
    is_turn_response(previous) && is_turn_response(next)
}

fn is_turn_response(message: &HistoryMessage) -> bool {
    message.role == HistoryRole::Assistant && message.response_ids.is_some()
}

fn absorb_response(turn: &mut HistoryMessage, next: HistoryMessage) {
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
            (Some(counted), Some(added)) => Some(sum_usage(counted, added)),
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

fn assistant_flat_content(blocks: &[HistoryBlock]) -> String {
    let parts: Vec<String> = blocks
        .iter()
        .filter_map(|block| match block {
            HistoryBlock::Text { content } => Some(content.clone()),
            HistoryBlock::ToolUse { tool_name, .. } => Some(format!("[Tool: {tool_name}]")),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        "[thinking]".to_string()
    } else {
        parts.join("\n")
    }
}

fn sum_usage(a: TurnUsage, b: TurnUsage) -> TurnUsage {
    TurnUsage {
        input_tokens: a.input_tokens + b.input_tokens,
        output_tokens: a.output_tokens + b.output_tokens,
        cache_read_tokens: a.cache_read_tokens + b.cache_read_tokens,
        cache_write_tokens: a.cache_write_tokens + b.cache_write_tokens,
    }
}

fn read_subagent_calls(session_dir: &Path) -> HashMap<String, Vec<SubagentCall>> {
    let mut by_parent: HashMap<String, Vec<SubagentCall>> = HashMap::new();
    if let Ok(entries) = fs::read_dir(session_dir.join("subagents")) {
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
        for (parent, calls) in metas
            .iter()
            .filter_map(|meta| subagent_transcript_calls(meta))
        {
            by_parent.entry(parent).or_default().extend(calls);
        }
    }
    by_parent
}

fn subagent_transcript_calls(meta_path: &Path) -> Option<(String, Vec<SubagentCall>)> {
    let parent = fs::read_to_string(meta_path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|meta| meta["toolUseId"].as_str().map(String::from))
        .filter(|id| !id.is_empty())?;
    let transcript = meta_path.with_file_name(
        meta_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .replace(".meta.json", ".jsonl"),
    );
    let file = fs::File::open(&transcript)
        .map_err(|_| log::debug!("subagent meta file has no transcript file next to it"))
        .ok()?;
    let calls = BufReader::new(file)
        .lines()
        .take(MAX_TRANSCRIPT_LINES)
        .map_while(Result::ok)
        .filter_map(|line| parse_jsonl_line(&line))
        .filter(|parsed| parsed["type"].as_str() == Some("assistant"))
        .flat_map(|parsed| subagent_calls(&parsed))
        .map(|call| SubagentCall {
            kind: tool_kind(&call.tool_name),
            input: normalize_tool_input(&call.tool_name, &call.input_json),
            tool_id: call.tool_id,
            tool_name: call.tool_name,
        })
        .collect();
    Some((parent, calls))
}

fn parse_jsonl_line(line: &str) -> Option<serde_json::Value> {
    match serde_json::from_str(line) {
        Ok(v) => Some(v),
        Err(e) => {
            log::debug!("skipping malformed JSONL line class={:?}", e.classify());
            None
        }
    }
}

fn attach_subagent_calls(
    messages: &mut [HistoryMessage],
    mut by_parent: HashMap<String, Vec<SubagentCall>>,
) {
    for message in messages {
        for block in message.blocks.iter_mut().flatten() {
            if let HistoryBlock::ToolUse {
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

#[cfg(test)]
mod tests;
