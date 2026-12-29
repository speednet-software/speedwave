use crate::control_request::ASK_USER_TOOL_NAME;
use crate::lines::{is_sidechain_event, subagent_calls, tool_result_text};
use crate::model_tracker::SessionModelTracker;
use crate::system::TrackedTask;
use crate::tool_input::{normalize_tool_input, tool_kind};
use crate::turn_error::classify_turn_error;
use crate::usage::turn_usage_from_jsonl;
use serde_json::Value;
use speedwave_harness_protocol::{
    AdapterMessage, CommandInfo, TurnErrorKind, TurnOrigin, TurnUsage, MAX_LINE_BYTES,
};
use std::collections::{HashMap, HashSet};

const MAX_TOOL_RESULT_BYTES: usize = MAX_LINE_BYTES / 8;
const TRUNCATION_MARK: &str = "... [truncated]";

type CommandSource = Box<dyn Fn(&Value) -> Option<Vec<CommandInfo>> + Send>;

pub(crate) struct LogEntry {
    pub prefix: &'static str,
    pub message: String,
}

pub(crate) fn option_to_vec(
    (message, log): (Option<AdapterMessage>, Option<LogEntry>),
) -> (Vec<AdapterMessage>, Option<LogEntry>) {
    (message.map(|m| vec![m]).unwrap_or_default(), log)
}

pub(crate) struct StreamParser {
    active_blocks: HashMap<u64, (String, String)>,
    pub(crate) pending_assistant_uuid: Option<String>,
    pub(crate) pending_response_ids: Vec<String>,
    pub(crate) pending_turn_error_kind: Option<TurnErrorKind>,
    committed_user_uuids: HashSet<String>,
    pub(crate) previous_session_usage: TurnUsage,
    pub(crate) last_context_usage: Option<TurnUsage>,
    pub(crate) previous_session_cost: Option<f64>,
    pub(crate) model_tracker: SessionModelTracker,
    seen_unknown_types: HashSet<String>,
    pub(crate) next_turn_origin: Option<TurnOrigin>,
    pub(crate) tracked_tasks: HashMap<String, TrackedTask>,
    pub(crate) command_source: Option<CommandSource>,
}

const MAX_TRACKED_UNKNOWN_TYPES: usize = 32;

impl Default for StreamParser {
    fn default() -> Self {
        Self::new()
    }
}

type StreamOutput = (Option<AdapterMessage>, Option<LogEntry>);

impl StreamParser {
    pub(crate) fn new() -> Self {
        Self {
            active_blocks: HashMap::new(),
            pending_assistant_uuid: None,
            pending_response_ids: Vec::new(),
            pending_turn_error_kind: None,
            committed_user_uuids: HashSet::new(),
            previous_session_usage: TurnUsage::default(),
            last_context_usage: None,
            previous_session_cost: None,
            model_tracker: SessionModelTracker::default(),
            seen_unknown_types: HashSet::new(),
            next_turn_origin: None,
            tracked_tasks: HashMap::new(),
            command_source: None,
        }
    }

    pub(crate) fn set_command_source(
        &mut self,
        source: impl Fn(&Value) -> Option<Vec<CommandInfo>> + Send + 'static,
    ) {
        self.command_source = Some(Box::new(source));
    }

    pub(crate) fn restore_session_snapshot(
        &mut self,
        usage: TurnUsage,
        total_cost: Option<f64>,
        model: Option<String>,
        context_usage: Option<TurnUsage>,
    ) {
        self.previous_session_usage = usage;
        self.previous_session_cost = total_cost;
        if let Some(m) = model.as_deref() {
            self.model_tracker.observe_init(m);
        }
        self.last_context_usage = context_usage;
    }

    pub(crate) fn parse_line(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Vec<AdapterMessage>, Option<LogEntry>) {
        let msg_type = parsed["type"].as_str().unwrap_or("");

        match msg_type {
            "stream_event" if is_sidechain_event(parsed) => (Vec::new(), None),
            "stream_event" => option_to_vec(self.parse_stream_event(&parsed["event"])),
            "user" if is_sidechain_event(parsed) => (Vec::new(), None),
            "user" => self.parse_user_message(parsed),
            "result" => {
                self.next_turn_origin = None;
                option_to_vec(self.parse_result(parsed))
            }
            "assistant" => {
                self.capture_assistant_uuid(parsed);
                self.capture_assistant_model(parsed);
                self.capture_context_usage(parsed);
                self.capture_turn_error_kind(parsed);
                (Self::assistant_tool_chunks(parsed), None)
            }
            "system" => self.parse_system_line(parsed),
            "rate_limit_event" => option_to_vec(Self::parse_rate_limit_event(parsed)),
            "command_lifecycle" => {
                if parsed["state"].as_str() == Some("started") {
                    self.next_turn_origin = Some(TurnOrigin::Scheduled);
                }
                (Vec::new(), None)
            }
            other => {
                let label = if other.is_empty() { "<none>" } else { other };
                if self.seen_unknown_types.len() < MAX_TRACKED_UNKNOWN_TYPES
                    && self.seen_unknown_types.insert(label.to_string())
                {
                    log::debug!("ignored unknown stream-json type '{label}'");
                    (
                        Vec::new(),
                        Some(LogEntry {
                            prefix: "STREAM",
                            message: format!(
                                "unknown stream-json type '{label}' ignored (logged once per session)"
                            ),
                        }),
                    )
                } else {
                    (Vec::new(), None)
                }
            }
        }
    }

    fn capture_assistant_uuid(&mut self, parsed: &serde_json::Value) {
        if is_sidechain_event(parsed) {
            return;
        }
        let Some(id) = parsed["message"]["id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        self.pending_assistant_uuid = Some(id.to_string());
        if !self.pending_response_ids.iter().any(|known| known == id) {
            self.pending_response_ids.push(id.to_string());
        }
    }

    fn capture_assistant_model(&mut self, parsed: &serde_json::Value) {
        if is_sidechain_event(parsed) {
            return;
        }
        if let Some(model) = parsed["message"]["model"].as_str() {
            self.model_tracker.observe_assistant(model);
        }
    }

    fn capture_turn_error_kind(&mut self, parsed: &serde_json::Value) {
        if is_sidechain_event(parsed) {
            return;
        }
        if let Some(kind) = parsed["error"].as_str().and_then(classify_turn_error) {
            self.pending_turn_error_kind = Some(kind);
        }
    }

    fn capture_context_usage(&mut self, parsed: &serde_json::Value) {
        if is_sidechain_event(parsed) {
            return;
        }
        if let Some(u) = turn_usage_from_jsonl(&parsed["message"]["usage"]) {
            if u != TurnUsage::default() {
                self.last_context_usage = Some(u);
            }
        }
    }

    fn assistant_tool_chunks(parsed: &serde_json::Value) -> Vec<AdapterMessage> {
        match parsed["parent_tool_use_id"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            Some(parent) => Self::subagent_activities(parsed, parent),
            None => Self::complete_tool_inputs(parsed),
        }
    }

    fn subagent_activities(parsed: &serde_json::Value, parent: &str) -> Vec<AdapterMessage> {
        subagent_calls(parsed)
            .into_iter()
            .map(|call| AdapterMessage::SubagentActivity {
                parent_tool_id: parent.to_string(),
                tool_id: call.tool_id,
                kind: tool_kind(&call.tool_name),
                input: normalize_tool_input(&call.tool_name, &call.input_json),
                tool_name: call.tool_name,
            })
            .collect()
    }

    fn complete_tool_inputs(parsed: &serde_json::Value) -> Vec<AdapterMessage> {
        if is_sidechain_event(parsed) {
            return Vec::new();
        }
        let Some(blocks) = parsed["message"]["content"].as_array() else {
            return Vec::new();
        };
        blocks
            .iter()
            .filter(|b| b["type"].as_str() == Some("tool_use"))
            .filter(|b| b["name"].as_str() != Some(ASK_USER_TOOL_NAME))
            .filter_map(|b| {
                let id = b["id"].as_str().filter(|s| !s.is_empty())?;
                let name = b["name"].as_str().unwrap_or_default();
                let input = &b["input"];
                input
                    .is_object()
                    .then(|| AdapterMessage::ToolInputComplete {
                        tool_id: id.to_string(),
                        input: normalize_tool_input(name, &input.to_string()),
                    })
            })
            .collect()
    }

    pub(crate) fn reset(&mut self) {
        self.active_blocks.clear();
    }

    fn parse_stream_event(
        &mut self,
        event: &serde_json::Value,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let parsed = match event["type"].as_str().unwrap_or("") {
            "content_block_start" => self.block_start(event),
            "content_block_delta" => self.block_delta(event),
            "content_block_stop" => self.block_stop(event),
            "message_start" | "message_stop" => {
                self.reset();
                None
            }
            _ => None,
        };
        parsed.unwrap_or((None, None))
    }

    fn block_start(&mut self, event: &serde_json::Value) -> Option<StreamOutput> {
        let index = event["index"].as_u64()?;
        let block = &event["content_block"];
        match block["type"].as_str().unwrap_or("") {
            "tool_use" => self.tool_use_start(index, block),
            "thinking" => Some((
                Some(AdapterMessage::Thinking {
                    content: String::new(),
                }),
                None,
            )),
            _ => None,
        }
    }

    fn tool_use_start(&mut self, index: u64, block: &serde_json::Value) -> Option<StreamOutput> {
        let id = non_empty_field(block, "id")?;
        let name = non_empty_field(block, "name")?;
        let log_entry = Some(LogEntry {
            prefix: "TOOL",
            message: format!("start: {} ({})", name, id),
        });
        self.active_blocks.insert(index, (id.clone(), name.clone()));
        let message = (name != ASK_USER_TOOL_NAME).then(|| AdapterMessage::ToolStart {
            tool_id: id,
            kind: tool_kind(&name),
            tool_name: name,
        });
        Some((message, log_entry))
    }

    fn block_delta(&self, event: &serde_json::Value) -> Option<StreamOutput> {
        let delta = &event["delta"];
        match delta["type"].as_str().unwrap_or("") {
            "text_delta" => Some((
                Some(AdapterMessage::Text {
                    content: delta["text"].as_str()?.to_string(),
                }),
                None,
            )),
            "thinking_delta" => Some((
                Some(AdapterMessage::Thinking {
                    content: delta["thinking"].as_str()?.to_string(),
                }),
                None,
            )),
            "input_json_delta" => {
                let index = event["index"].as_u64()?;
                let partial = delta["partial_json"].as_str()?;
                let (tool_id, tool_name) = self.active_blocks.get(&index)?;
                let message =
                    (tool_name != ASK_USER_TOOL_NAME).then(|| AdapterMessage::ToolInputDelta {
                        tool_id: tool_id.clone(),
                        partial_json: partial.to_string(),
                    });
                Some((message, None))
            }
            _ => None,
        }
    }

    fn block_stop(&mut self, event: &serde_json::Value) -> Option<StreamOutput> {
        let index = event["index"].as_u64()?;
        let (tool_id, tool_name) = self.active_blocks.remove(&index)?;
        let log_entry = Some(LogEntry {
            prefix: "TOOL",
            message: format!("stop: {} ({})", tool_name, tool_id),
        });
        Some((None, log_entry))
    }

    fn parse_user_message(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Vec<AdapterMessage>, Option<LogEntry>) {
        let message = &parsed["message"];
        match message["content"].as_array() {
            Some(blocks) => self
                .user_commit(message, blocks)
                .unwrap_or_else(|| tool_result_messages(blocks)),
            None => (Vec::new(), None),
        }
    }

    fn user_commit(
        &mut self,
        message: &serde_json::Value,
        blocks: &[serde_json::Value],
    ) -> Option<(Vec<AdapterMessage>, Option<LogEntry>)> {
        let has_block = |kind: &str| blocks.iter().any(|b| b["type"].as_str() == Some(kind));
        let id = message["id"].as_str().filter(|id| !id.is_empty())?;
        let commits = has_block("text") && !has_block("tool_result");
        if commits && self.committed_user_uuids.insert(id.to_string()) {
            Some((
                vec![AdapterMessage::UserMessageCommit {
                    uuid: id.to_string(),
                }],
                Some(LogEntry {
                    prefix: "USER",
                    message: format!("commit uuid={id}"),
                }),
            ))
        } else {
            None
        }
    }
}

fn non_empty_field(block: &serde_json::Value, key: &str) -> Option<String> {
    let value = block[key].as_str().filter(|s| !s.is_empty());
    if value.is_none() {
        log::warn!("content_block_start tool_use block missing '{key}' field");
    }
    value.map(str::to_string)
}

fn tool_result_messages(blocks: &[serde_json::Value]) -> (Vec<AdapterMessage>, Option<LogEntry>) {
    let (messages, log_lines): (Vec<AdapterMessage>, Vec<String>) = blocks
        .iter()
        .filter(|block| block["type"].as_str().unwrap_or("") == "tool_result")
        .filter_map(tool_result_message)
        .unzip();
    let log_entry = (!log_lines.is_empty()).then(|| LogEntry {
        prefix: "TOOL",
        message: log_lines.join("; "),
    });
    (messages, log_entry)
}

fn tool_result_message(block: &serde_json::Value) -> Option<(AdapterMessage, String)> {
    let tool_use_id = block["tool_use_id"].as_str().filter(|s| !s.is_empty());
    if tool_use_id.is_none() {
        log::warn!("user message tool_result block missing 'tool_use_id'");
    }
    tool_use_id.map(|tool_use_id| {
        let is_error = block["is_error"].as_bool().unwrap_or(false);
        (
            AdapterMessage::ToolResult {
                tool_id: tool_use_id.to_string(),
                content: capped(tool_result_text(block)),
                is_error,
            },
            format!("result: {} error={}", tool_use_id, is_error),
        )
    })
}

fn capped(mut text: String) -> String {
    if text.len() > MAX_TOOL_RESULT_BYTES {
        let mut end = MAX_TOOL_RESULT_BYTES - TRUNCATION_MARK.len();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(TRUNCATION_MARK);
    }
    text
}

#[cfg(test)]
mod tests;
