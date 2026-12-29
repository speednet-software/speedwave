use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use speedwave_harness_protocol::{
    HistoryBlock, HistoryMessage, HistoryRole, OperationError, OperationErrorCode, SubagentCall,
    TurnOrigin, TurnUsage,
};

use crate::lines::{is_sidechain_event, subagent_calls, tool_result_text};
use crate::tool_input::{normalize_tool_input, tool_kind};
use crate::usage::turn_usage_from_jsonl;

const MAX_TRANSCRIPT_LINES: usize = 10_000;
const SYNTHETIC_MODEL: &str = "<synthetic>";

#[derive(Debug)]
pub(crate) struct HistoryError {
    code: OperationErrorCode,
    message: &'static str,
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

pub(crate) fn read_conversation(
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
        let Some(parsed) = parse_jsonl_line(&line) else {
            continue;
        };
        attach_tool_results(&parsed, &mut messages, &dedupe.calls);
        if is_sidechain_event(&parsed) {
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
        read_subagent_calls(&workspace_dir.join(session_id)),
    );

    log::debug!("read conversation messages={}", messages.len());
    Ok(messages)
}

fn validate_session_id(id: &str) -> Result<(), HistoryError> {
    let parts: Vec<&str> = id.split('-').collect();
    if parts.len() != 5 {
        return Err(invalid_session_id());
    }
    let expected_lens = [8, 4, 4, 4, 12];
    for (part, &expected_len) in parts.iter().zip(&expected_lens) {
        if part.len() != expected_len {
            return Err(invalid_session_id());
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(invalid_session_id());
        }
    }
    Ok(())
}

fn invalid_session_id() -> HistoryError {
    HistoryError::new(
        OperationErrorCode::InvalidRequest,
        "the session id is not a lowercase UUID",
    )
}

fn resolve_workspace_dir(projects_dir: &Path) -> PathBuf {
    let default = projects_dir.join("-workspace");
    if default.is_dir() {
        return default;
    }
    if !projects_dir.is_dir() {
        return default;
    }
    let Ok(entries) = fs::read_dir(projects_dir) else {
        return default;
    };
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    if candidates.len() == 1 {
        log::info!("workspace dir fallback: using the only subdir of the projects dir");
        return candidates.remove(0);
    }
    if candidates.len() > 1 {
        candidates.sort_by(|a, b| {
            let ma = a.metadata().and_then(|m| m.modified()).ok();
            let mb = b.metadata().and_then(|m| m.modified()).ok();
            mb.cmp(&ma).then_with(|| a.cmp(b))
        });
        log::warn!(
            "multiple project dirs found count={}, using the newest",
            candidates.len()
        );
        return candidates.remove(0);
    }
    default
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

#[derive(Default)]
struct TranscriptDedupe {
    last_assistant_content: Option<String>,
    calls: HashMap<String, (usize, usize)>,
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
        if msg.role == HistoryRole::Assistant {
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

fn parse_jsonl_entry(parsed: &serde_json::Value) -> Option<HistoryMessage> {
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
    let is_control = parse_control_command(&line).is_some();
    (is_control || !is_meta).then_some(line)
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

    if let Some(text) = content.as_str() {
        if text.is_empty() {
            return None;
        }
        return Some(plain_message(
            parsed,
            HistoryRole::User,
            text.to_string(),
            vec![HistoryBlock::Text {
                content: text.to_string(),
            }],
        ));
    }

    let raw_blocks = content.as_array()?;
    if raw_blocks
        .iter()
        .all(|b| b["type"].as_str().unwrap_or("") == "tool_result")
    {
        return None;
    }
    let texts: Vec<&str> = raw_blocks
        .iter()
        .filter(|b| b["type"].as_str() == Some("text"))
        .filter_map(|b| b["text"].as_str())
        .collect();
    if texts.is_empty() {
        return None;
    }
    Some(plain_message(
        parsed,
        HistoryRole::User,
        texts.join("\n"),
        texts
            .iter()
            .map(|t| HistoryBlock::Text {
                content: (*t).to_string(),
            })
            .collect(),
    ))
}

fn parse_assistant_message(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    let message = &parsed["message"];
    let line_uuid = parsed["uuid"].as_str().map(String::from);

    let rich_blocks: Vec<HistoryBlock> = message["content"]
        .as_array()?
        .iter()
        .filter_map(assistant_block)
        .collect();
    if rich_blocks.is_empty() {
        return None;
    }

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

    Some(HistoryMessage {
        role: HistoryRole::Assistant,
        content: assistant_flat_content(&rich_blocks),
        blocks: Some(rich_blocks),
        timestamp: parsed["timestamp"].as_str().map(String::from),
        uuid,
        model,
        usage,
        response_ids,
    })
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

fn parse_result_message(parsed: &serde_json::Value) -> Option<HistoryMessage> {
    let result_text = parsed["result"].as_str().unwrap_or("");
    if result_text.trim().is_empty() {
        return None;
    }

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
    Some(message)
}

fn fold_history_control_chips(messages: &mut Vec<HistoryMessage>) {
    let mut i = 0;
    while i < messages.len() {
        let chip = match messages[i].blocks.as_deref() {
            Some([HistoryBlock::Text { content }]) if is_control_chip_user(&messages[i]) => {
                parse_control_command(content)
                    .map(|(command, argument)| (command.to_string(), argument.to_string()))
            }
            _ => None,
        };
        let Some((command, argument)) = chip else {
            i += 1;
            continue;
        };
        messages[i].blocks = Some(vec![HistoryBlock::ControlChip { command, argument }]);

        let next_is_synthetic = messages.get(i + 1).is_some_and(is_synthetic_chip_reply);
        if next_is_synthetic {
            messages.remove(i + 1);
        }
        i += 1;
    }
}

fn is_control_chip_user(msg: &HistoryMessage) -> bool {
    msg.role == HistoryRole::User && parse_control_command(&msg.content).is_some()
}

fn is_synthetic_chip_reply(msg: &HistoryMessage) -> bool {
    msg.role == HistoryRole::Assistant && msg.model.as_deref() == Some(SYNTHETIC_MODEL)
}

fn parse_control_command(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    parse_rename(trimmed).or_else(|| parse_single_token(trimmed))
}

fn parse_rename(trimmed: &str) -> Option<(&str, &str)> {
    let name = trimmed.strip_prefix("/rename ")?.trim();
    (!name.is_empty()).then_some(("rename", name))
}

fn parse_single_token(trimmed: &str) -> Option<(&str, &str)> {
    let (command, argument) = trimmed
        .strip_prefix("/model ")
        .map(|arg| ("model", arg))
        .or_else(|| trimmed.strip_prefix("/effort ").map(|arg| ("effort", arg)))?;
    let argument = argument.trim_start();
    let single_token = !argument.is_empty() && !argument.contains(char::is_whitespace);
    single_token.then_some((command, argument))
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
            log::debug!("subagent meta file has no transcript file next to it");
            continue;
        };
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
            });
        by_parent.entry(parent).or_default().extend(calls);
    }
    by_parent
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
