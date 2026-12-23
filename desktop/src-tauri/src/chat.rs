use crate::control_channel::{
    self, ControlChannel, ControlHandle, ControlQuery, SessionInfoEvent, SessionInfoState,
};
use crate::history;
use crate::notifications::{notify_session_event, SessionEvent};
use crate::pii_display::DisplayPolicy;
use crate::workflow_progress::{self, WorkflowAgent, WorkflowPhase, WorkflowTracker};
use speedwave_runtime::api::stream::{
    classify_turn_error, AskUserOption, AskUserQuestionItem, TurnErrorKind, MAX_ASK_USER_QUESTIONS,
    MAX_ASK_USER_WIRE_BYTES,
};
use speedwave_runtime::api::{claude_settings, config, consts, runtime};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "chunk_type", content = "data")]
pub enum StreamChunk {
    Text {
        content: String,
    },
    Thinking {
        content: String,
    },
    ToolStart {
        tool_id: String,
        tool_name: String,
    },
    ToolInputDelta {
        tool_id: String,
        partial_json: String,
    },
    ToolInputComplete {
        tool_id: String,
        input_json: String,
    },
    ToolResult {
        tool_id: String,
        content: String,
        is_error: bool,
    },
    Result {
        session_id: String,
        total_cost: Option<f64>,
        usage: Option<Box<UsageInfo>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        result_text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        context_window_size: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        assistant_uuid: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        turn_usage: Option<TurnUsage>,
        #[serde(skip_serializing_if = "Option::is_none")]
        turn_cost: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        context_usage: Option<TurnUsage>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        response_ids: Vec<String>,
    },
    AskUserQuestion {
        tool_id: String,
        questions: Vec<AskUserQuestionItem>,
        current_index: usize,
    },
    Error {
        content: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        turn_ended: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<TurnErrorKind>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        response_ids: Vec<String>,
    },
    SystemInit {
        model: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slash_commands: Option<Vec<speedwave_runtime::api::slash::SlashCommand>>,
    },
    RateLimit {
        status: String,
        rate_limit_type: Option<String>,
        utilization_percent: Option<f64>,
        resets_at: Option<u64>,
        overage_status: Option<String>,
        is_using_overage: Option<bool>,
    },
    UserMessageCommit {
        uuid: String,
    },
    ControlChip {
        command: String,
        argument: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        uuid: Option<String>,
    },
    QueueDrained {
        session_id: String,
        text: String,
    },
    TurnStarted {
        origin: TurnOrigin,
    },
    SubagentActivity {
        parent_tool_id: String,
        tool_id: String,
        tool_name: String,
        input_json: String,
    },
    TaskStatus {
        tool_id: String,
        status: TaskState,
        summary: String,
    },
    WorkflowProgress {
        tool_id: String,
        phases: Vec<WorkflowPhase>,
        agents: Vec<WorkflowAgent>,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Running,
    Completed,
    Error,
    Stopped,
}

impl TaskState {
    fn from_task_status(status: &str) -> Option<Self> {
        match status {
            "running" | "pending" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "failed" | "error" => Some(Self::Error),
            "stopped" | "killed" | "cancelled" => Some(Self::Stopped),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TurnOrigin {
    User,
    Scheduled,
    TaskNotification,
}

pub(crate) fn sanitize_chunk(chunk: StreamChunk) -> StreamChunk {
    use speedwave_runtime::api::log_sanitizer::sanitize;
    match chunk {
        StreamChunk::Text { content } => StreamChunk::Text {
            content: sanitize(&content),
        },
        StreamChunk::Thinking { content } => StreamChunk::Thinking {
            content: sanitize(&content),
        },
        StreamChunk::ToolResult {
            tool_id,
            content,
            is_error,
        } => StreamChunk::ToolResult {
            tool_id,
            content: sanitize(&content),
            is_error,
        },
        StreamChunk::Error {
            content,
            turn_ended,
            kind,
            response_ids,
        } => StreamChunk::Error {
            content: sanitize(&content),
            turn_ended,
            kind,
            response_ids,
        },
        StreamChunk::Result {
            result_text: Some(text),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        } => StreamChunk::Result {
            result_text: Some(sanitize(&text)),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        },
        StreamChunk::QueueDrained { session_id, text } => StreamChunk::QueueDrained {
            session_id,
            text: sanitize(&text),
        },
        StreamChunk::TaskStatus {
            tool_id,
            status,
            summary,
        } => StreamChunk::TaskStatus {
            tool_id,
            status,
            summary: sanitize(&summary),
        },
        StreamChunk::WorkflowProgress {
            tool_id,
            mut phases,
            mut agents,
        } => {
            for phase in &mut phases {
                phase.title = sanitize(&phase.title);
            }
            for agent in &mut agents {
                agent.label = sanitize(&agent.label);
                agent.last_tool_name = agent.last_tool_name.as_deref().map(sanitize);
                agent.last_tool_summary = agent.last_tool_summary.as_deref().map(sanitize);
                agent.result_preview = agent.result_preview.as_deref().map(sanitize);
            }
            StreamChunk::WorkflowProgress {
                tool_id,
                phases,
                agents,
            }
        }
        StreamChunk::AskUserQuestion {
            tool_id,
            mut questions,
            current_index,
        } => {
            for q in &mut questions {
                q.question = sanitize(&q.question);
                q.header = sanitize(&q.header);
                for opt in &mut q.options {
                    opt.label = sanitize(&opt.label);
                    opt.value = sanitize(&opt.value);
                }
            }
            StreamChunk::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            }
        }
        other => other,
    }
}

fn detokenize_chunk(chunk: StreamChunk, policy: &DisplayPolicy) -> StreamChunk {
    if policy.is_noop() {
        return chunk;
    }
    use crate::pii_display::detokenize_for_display as detok;
    match chunk {
        StreamChunk::Text { content } => StreamChunk::Text {
            content: detok(policy, &content),
        },
        StreamChunk::Thinking { content } => StreamChunk::Thinking {
            content: detok(policy, &content),
        },
        StreamChunk::ToolResult {
            tool_id,
            content,
            is_error,
        } => StreamChunk::ToolResult {
            tool_id,
            content: detok(policy, &content),
            is_error,
        },
        StreamChunk::Error {
            content,
            turn_ended,
            kind,
            response_ids,
        } => StreamChunk::Error {
            content: detok(policy, &content),
            turn_ended,
            kind,
            response_ids,
        },
        StreamChunk::Result {
            result_text: Some(text),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        } => StreamChunk::Result {
            result_text: Some(detok(policy, &text)),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        },
        StreamChunk::QueueDrained { session_id, text } => StreamChunk::QueueDrained {
            session_id,
            text: detok(policy, &text),
        },
        StreamChunk::TaskStatus {
            tool_id,
            status,
            summary,
        } => StreamChunk::TaskStatus {
            tool_id,
            status,
            summary: detok(policy, &summary),
        },
        StreamChunk::WorkflowProgress {
            tool_id,
            mut phases,
            mut agents,
        } => {
            for phase in &mut phases {
                phase.title = detok(policy, &phase.title);
            }
            for agent in &mut agents {
                agent.label = detok(policy, &agent.label);
                agent.last_tool_name = agent.last_tool_name.as_deref().map(|t| detok(policy, t));
                agent.last_tool_summary =
                    agent.last_tool_summary.as_deref().map(|t| detok(policy, t));
                agent.result_preview = agent.result_preview.as_deref().map(|t| detok(policy, t));
            }
            StreamChunk::WorkflowProgress {
                tool_id,
                phases,
                agents,
            }
        }
        StreamChunk::AskUserQuestion {
            tool_id,
            mut questions,
            current_index,
        } => {
            for q in &mut questions {
                q.question = detok(policy, &q.question);
                q.header = detok(policy, &q.header);
                for opt in &mut q.options {
                    opt.label = detok(policy, &opt.label);
                    opt.value = detok(policy, &opt.value);
                }
            }
            StreamChunk::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            }
        }
        other => other,
    }
}

#[derive(Serialize, Debug, Clone)]
pub(crate) struct TabStreamChunk<'a> {
    pub(crate) tab_id: &'a str,
    #[serde(flatten)]
    pub(crate) chunk: StreamChunk,
}

fn emit_sanitized_chunk(
    app_handle: &tauri::AppHandle,
    tab_id: &str,
    chunk: StreamChunk,
    policy: &DisplayPolicy,
) {
    let chunk = detokenize_chunk(chunk, policy);
    let wrapped = TabStreamChunk {
        tab_id,
        chunk: sanitize_chunk(chunk),
    };
    if let Err(e) = app_handle.emit("chat_stream", wrapped) {
        log::warn!("failed to emit chat_stream event: {e}");
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UsageInfo {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl TurnUsage {
    pub fn from_usage_info(usage: &UsageInfo) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens.unwrap_or(0),
            cache_write_tokens: usage.cache_write_tokens.unwrap_or(0),
        }
    }

    pub fn plus(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens + other.input_tokens,
            output_tokens: self.output_tokens + other.output_tokens,
            cache_read_tokens: self.cache_read_tokens + other.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens + other.cache_write_tokens,
        }
    }

    pub fn delta(current: &Self, previous: &Self) -> Self {
        Self {
            input_tokens: current.input_tokens.saturating_sub(previous.input_tokens),
            output_tokens: current.output_tokens.saturating_sub(previous.output_tokens),
            cache_read_tokens: current
                .cache_read_tokens
                .saturating_sub(previous.cache_read_tokens),
            cache_write_tokens: current
                .cache_write_tokens
                .saturating_sub(previous.cache_write_tokens),
        }
    }
}

pub(crate) const USAGE_INPUT_TOKENS: &str = "input_tokens";
pub(crate) const USAGE_OUTPUT_TOKENS: &str = "output_tokens";
pub(crate) const USAGE_CACHE_READ_TOKENS: &str = "cache_read_input_tokens";
pub(crate) const USAGE_CACHE_WRITE_TOKENS: &str = "cache_creation_input_tokens";
pub(crate) const USAGE_CACHE_READ_TOKENS_LEGACY: &str = "cache_read_tokens";
pub(crate) const USAGE_CACHE_WRITE_TOKENS_LEGACY: &str = "cache_write_tokens";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SubagentCall {
    pub tool_id: String,
    pub tool_name: String,
    pub input_json: String,
}

pub(crate) fn subagent_calls(parsed: &serde_json::Value) -> Vec<SubagentCall> {
    let Some(blocks) = parsed["message"]["content"].as_array() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|b| b["type"].as_str() == Some("tool_use"))
        .filter_map(|b| {
            let tool_id = b["id"].as_str().filter(|s| !s.is_empty())?;
            let tool_name = b["name"].as_str().filter(|s| !s.is_empty())?;
            let input = &b["input"];
            Some(SubagentCall {
                tool_id: tool_id.to_string(),
                tool_name: tool_name.to_string(),
                input_json: if input.is_object() {
                    input.to_string()
                } else {
                    "{}".to_string()
                },
            })
        })
        .collect()
}

pub(crate) fn is_sidechain_event(parsed: &serde_json::Value) -> bool {
    !parsed["parent_tool_use_id"].is_null() || parsed["isSidechain"].as_bool() == Some(true)
}

pub(crate) fn tool_result_text(block: &serde_json::Value) -> String {
    if let Some(s) = block["content"].as_str() {
        s.to_string()
    } else if let Some(arr) = block["content"].as_array() {
        arr.iter()
            .filter(|b| b["type"].as_str() == Some("text"))
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    }
}

pub(crate) fn turn_usage_from_jsonl(usage: &serde_json::Value) -> Option<TurnUsage> {
    let obj = usage.as_object()?;
    let read = |k: &str| obj.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    Some(TurnUsage {
        input_tokens: read(USAGE_INPUT_TOKENS),
        output_tokens: read(USAGE_OUTPUT_TOKENS),
        cache_read_tokens: read(USAGE_CACHE_READ_TOKENS),
        cache_write_tokens: read(USAGE_CACHE_WRITE_TOKENS),
    })
}

const ASK_USER_TOOL_NAME: &str = "AskUserQuestion";

const CTRL_SUBTYPE_INTERRUPT: &str = "interrupt";

#[derive(Debug, Clone)]
pub struct ControlRequest {
    pub request_id: String,
    pub tool_name: String,
    pub input: serde_json::Value,
    pub tool_use_id: String,
    pub safety_check: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PartialAnswers {
    pub request: ControlRequest,
    pub questions: Vec<AskUserQuestionItem>,
    pub answers: Vec<Option<String>>,
}

impl PartialAnswers {
    pub fn new(request: ControlRequest, questions: Vec<AskUserQuestionItem>) -> Self {
        let answers = vec![None; questions.len()];
        Self {
            request,
            questions,
            answers,
        }
    }
}

type PendingRequests = Arc<Mutex<HashMap<String, PartialAnswers>>>;

#[derive(Debug)]
enum FillOutcome {
    Pending,
    Completed(PartialAnswers),
}

fn validate_slot(
    entry: &PartialAnswers,
    question_idx: usize,
    tool_use_id: &str,
) -> anyhow::Result<()> {
    if question_idx >= entry.questions.len() {
        anyhow::bail!("invalid question index {question_idx} for tool_use_id: {tool_use_id}");
    }
    let slot = entry.answers.get(question_idx).ok_or_else(|| {
        anyhow::anyhow!("answers/questions length mismatch for tool_use_id: {tool_use_id}")
    })?;
    if slot.is_some() {
        anyhow::bail!("question {question_idx} already answered for tool_use_id: {tool_use_id}");
    }
    Ok(())
}

pub const MAX_MESSAGE_LEN: usize = 1_000_000;

pub const MAX_ASK_USER_ANSWER_LEN: usize = 12 * 1024;

pub struct LogEntry {
    pub prefix: &'static str,
    pub message: String,
}

fn option_to_vec(
    (chunk, log): (Option<StreamChunk>, Option<LogEntry>),
) -> (Vec<StreamChunk>, Option<LogEntry>) {
    (chunk.map(|c| vec![c]).unwrap_or_default(), log)
}

struct TrackedTask {
    tool_id: String,
    kind: TaskKind,
}

enum TaskKind {
    Agent,
    Workflow(WorkflowTracker),
}

pub struct StreamParser {
    active_blocks: HashMap<u64, (String, String)>,
    pending_assistant_uuid: Option<String>,
    pending_response_ids: Vec<String>,
    pending_turn_error_kind: Option<TurnErrorKind>,
    committed_user_uuids: std::collections::HashSet<String>,
    previous_session_usage: TurnUsage,
    last_context_usage: Option<TurnUsage>,
    previous_session_cost: Option<f64>,
    model_tracker: crate::session_model::SessionModelTracker,
    seen_unknown_types: std::collections::HashSet<String>,
    next_turn_origin: Option<TurnOrigin>,
    tracked_tasks: HashMap<String, TrackedTask>,
    slash_session: Option<speedwave_runtime::api::slash::SessionSlash>,
}

const MAX_TRACKED_UNKNOWN_TYPES: usize = 32;

impl StreamParser {
    pub fn new() -> Self {
        Self {
            active_blocks: HashMap::new(),
            pending_assistant_uuid: None,
            pending_response_ids: Vec::new(),
            pending_turn_error_kind: None,
            committed_user_uuids: std::collections::HashSet::new(),
            previous_session_usage: TurnUsage::default(),
            last_context_usage: None,
            previous_session_cost: None,
            model_tracker: crate::session_model::SessionModelTracker::default(),
            seen_unknown_types: std::collections::HashSet::new(),
            next_turn_origin: None,
            tracked_tasks: HashMap::new(),
            slash_session: None,
        }
    }

    fn set_slash_project(
        &mut self,
        project: Option<speedwave_runtime::api::slash::ProjectHandle>,
        data_dir: &std::path::Path,
    ) {
        self.slash_session = project
            .map(|project| speedwave_runtime::api::slash::SessionSlash::new(project, data_dir));
    }

    pub fn restore_session_snapshot(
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

    pub(crate) fn restore_resume_snapshot(&mut self, seed: crate::history::ResumeSnapshot) {
        let usage = seed.usage();
        self.restore_session_snapshot(usage, seed.total_cost, seed.model, seed.context_usage);
    }

    pub fn parse_line(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Vec<StreamChunk>, Option<LogEntry>) {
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
                    return (
                        Vec::new(),
                        Some(LogEntry {
                            prefix: "STREAM",
                            message: format!(
                                "unknown stream-json type '{label}' ignored (logged once per session)"
                            ),
                        }),
                    );
                }
                (Vec::new(), None)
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

    fn assistant_tool_chunks(parsed: &serde_json::Value) -> Vec<StreamChunk> {
        match parsed["parent_tool_use_id"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            Some(parent) => Self::subagent_activities(parsed, parent),
            None => Self::complete_tool_inputs(parsed),
        }
    }

    fn subagent_activities(parsed: &serde_json::Value, parent: &str) -> Vec<StreamChunk> {
        subagent_calls(parsed)
            .into_iter()
            .map(|call| StreamChunk::SubagentActivity {
                parent_tool_id: parent.to_string(),
                tool_id: call.tool_id,
                tool_name: call.tool_name,
                input_json: call.input_json,
            })
            .collect()
    }

    fn complete_tool_inputs(parsed: &serde_json::Value) -> Vec<StreamChunk> {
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
                let input = &b["input"];
                input.is_object().then(|| StreamChunk::ToolInputComplete {
                    tool_id: id.to_string(),
                    input_json: input.to_string(),
                })
            })
            .collect()
    }

    pub fn reset(&mut self) {
        self.active_blocks.clear();
    }

    pub fn try_parse_control_request(parsed: &serde_json::Value) -> Option<ControlRequest> {
        if parsed["type"].as_str() != Some("control_request") {
            return None;
        }
        let request_id = parsed["request_id"].as_str()?.to_string();
        let request = &parsed["request"];
        let tool_name = request["tool_name"].as_str()?.to_string();
        let input = request["input"].clone();
        let tool_use_id = request["tool_use_id"].as_str()?.to_string();
        let held_by_safety_check = request["decision_reason_type"].as_str() == Some(SAFETY_CHECK)
            || request["classifier_approvable"].is_boolean();
        let safety_check = held_by_safety_check.then(|| {
            request["decision_reason"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        });
        Some(ControlRequest {
            request_id,
            tool_name,
            input,
            tool_use_id,
            safety_check,
        })
    }

    fn parse_ask_user_question(v: &serde_json::Value) -> Option<AskUserQuestionItem> {
        let question = v["question"].as_str().unwrap_or("").to_string();
        let header = v["header"].as_str().unwrap_or("").to_string();
        let multi_select = v["multiSelect"].as_bool().unwrap_or(false);
        let options: Vec<AskUserOption> = v["options"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|opt| {
                        let label = opt["label"].as_str()?.to_string();
                        let value = opt["value"].as_str().unwrap_or(&label).to_string();
                        Some(AskUserOption { label, value })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if question.trim().is_empty() {
            log::warn!(
                "dropping AskUserQuestion entry with empty question text \
                 (header_present={}, options={})",
                !header.is_empty(),
                options.len()
            );
            return None;
        }
        Some(AskUserQuestionItem {
            question,
            header,
            options,
            multi_select,
        })
    }

    pub fn parse_ask_user_questions(req: &ControlRequest) -> Vec<AskUserQuestionItem> {
        let parsed = &req.input;

        let raw_questions: Vec<serde_json::Value> =
            if let Some(arr) = parsed["questions"].as_array() {
                arr.clone()
            } else {
                vec![parsed.clone()]
            };

        let total = raw_questions.len();
        let bounded = if total > MAX_ASK_USER_QUESTIONS {
            log::warn!(
                "received {} AskUserQuestion questions, truncating to {}",
                total,
                MAX_ASK_USER_QUESTIONS
            );
            &raw_questions[..MAX_ASK_USER_QUESTIONS]
        } else {
            &raw_questions[..]
        };

        bounded
            .iter()
            .filter_map(Self::parse_ask_user_question)
            .collect()
    }

    fn parse_stream_event(
        &mut self,
        event: &serde_json::Value,
    ) -> (Option<StreamChunk>, Option<LogEntry>) {
        let event_type = event["type"].as_str().unwrap_or("");

        match event_type {
            "content_block_start" => {
                let index = match event["index"].as_u64() {
                    Some(i) => i,
                    None => return (None, None),
                };
                let block = &event["content_block"];
                let block_type = block["type"].as_str().unwrap_or("");

                match block_type {
                    "tool_use" => {
                        let id = match block["id"].as_str() {
                            Some(s) if !s.is_empty() => s.to_string(),
                            _ => {
                                log::warn!("content_block_start tool_use block missing 'id' field");
                                return (None, None);
                            }
                        };
                        let name = match block["name"].as_str() {
                            Some(s) if !s.is_empty() => s.to_string(),
                            _ => {
                                log::warn!(
                                    "content_block_start tool_use block missing 'name' field"
                                );
                                return (None, None);
                            }
                        };
                        let log_entry = Some(LogEntry {
                            prefix: "TOOL",
                            message: format!("start: {} ({})", name, id),
                        });
                        self.active_blocks.insert(index, (id.clone(), name.clone()));
                        if name == ASK_USER_TOOL_NAME {
                            (None, log_entry)
                        } else {
                            (
                                Some(StreamChunk::ToolStart {
                                    tool_id: id,
                                    tool_name: name,
                                }),
                                log_entry,
                            )
                        }
                    }
                    "thinking" => (
                        Some(StreamChunk::Thinking {
                            content: String::new(),
                        }),
                        None,
                    ),
                    _ => (None, None),
                }
            }

            "content_block_delta" => {
                let delta = &event["delta"];
                let delta_type = delta["type"].as_str().unwrap_or("");

                match delta_type {
                    "text_delta" => {
                        let text = match delta["text"].as_str() {
                            Some(t) => t,
                            None => return (None, None),
                        };
                        (
                            Some(StreamChunk::Text {
                                content: text.to_string(),
                            }),
                            None,
                        )
                    }
                    "thinking_delta" => {
                        let thinking = match delta["thinking"].as_str() {
                            Some(t) => t,
                            None => return (None, None),
                        };
                        (
                            Some(StreamChunk::Thinking {
                                content: thinking.to_string(),
                            }),
                            None,
                        )
                    }
                    "input_json_delta" => {
                        let index = match event["index"].as_u64() {
                            Some(i) => i,
                            None => return (None, None),
                        };
                        let partial = match delta["partial_json"].as_str() {
                            Some(p) => p,
                            None => return (None, None),
                        };
                        let (tool_id, tool_name) = match self.active_blocks.get(&index) {
                            Some(t) => t,
                            None => return (None, None),
                        };
                        if tool_name == ASK_USER_TOOL_NAME {
                            (None, None)
                        } else {
                            (
                                Some(StreamChunk::ToolInputDelta {
                                    tool_id: tool_id.clone(),
                                    partial_json: partial.to_string(),
                                }),
                                None,
                            )
                        }
                    }
                    _ => (None, None),
                }
            }

            "content_block_stop" => {
                if let Some(index) = event["index"].as_u64() {
                    if let Some((tool_id, tool_name)) = self.active_blocks.remove(&index) {
                        let log_entry = Some(LogEntry {
                            prefix: "TOOL",
                            message: format!("stop: {} ({})", tool_name, tool_id),
                        });
                        return (None, log_entry);
                    }
                }
                (None, None)
            }

            "message_start" | "message_stop" => {
                self.reset();
                (None, None)
            }

            _ => (None, None),
        }
    }

    fn parse_user_message(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Vec<StreamChunk>, Option<LogEntry>) {
        let message = &parsed["message"];
        let content = &message["content"];
        let blocks = match content.as_array() {
            Some(b) => b,
            None => return (Vec::new(), None),
        };

        let mut has_text = false;
        let mut has_tool_result = false;
        for block in blocks {
            match block["type"].as_str().unwrap_or("") {
                "text" => has_text = true,
                "tool_result" => has_tool_result = true,
                _ => {}
            }
        }

        if has_text && !has_tool_result {
            if let Some(id) = message["id"].as_str() {
                if !id.is_empty() && !self.committed_user_uuids.contains(id) {
                    self.committed_user_uuids.insert(id.to_string());
                    return (
                        vec![StreamChunk::UserMessageCommit {
                            uuid: id.to_string(),
                        }],
                        Some(LogEntry {
                            prefix: "USER",
                            message: format!("commit uuid={id}"),
                        }),
                    );
                }
            }
        }

        let mut chunks = Vec::new();
        let mut log_lines = Vec::new();
        for block in blocks {
            let block_type = block["type"].as_str().unwrap_or("");
            if block_type != "tool_result" {
                continue;
            }
            let tool_use_id = match block["tool_use_id"].as_str() {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => {
                    log::warn!("user message tool_result block missing 'tool_use_id'");
                    continue;
                }
            };
            let is_error = block["is_error"].as_bool().unwrap_or(false);

            let result_content = tool_result_text(block);

            log_lines.push(format!("result: {} error={}", tool_use_id, is_error));
            chunks.push(StreamChunk::ToolResult {
                tool_id: tool_use_id,
                content: result_content,
                is_error,
            });
        }
        let log_entry = (!log_lines.is_empty()).then(|| LogEntry {
            prefix: "TOOL",
            message: log_lines.join("; "),
        });
        (chunks, log_entry)
    }

    fn parse_result(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Option<StreamChunk>, Option<LogEntry>) {
        let assistant_uuid = self.pending_assistant_uuid.take();
        let response_ids = std::mem::take(&mut self.pending_response_ids);
        let turn_error_kind = self.pending_turn_error_kind.take();

        let is_error = parsed["is_error"].as_bool().unwrap_or(false);

        if is_error {
            let result_text = parsed["result"].as_str().unwrap_or("");
            let error_text = if result_text.trim().is_empty() {
                if let Some(message) = startup_failure_message(parsed) {
                    log::warn!("result message reports a startup failure");
                    message
                } else {
                    log::warn!(
                        "result message has is_error=true but empty result text; \
                     returning placeholder error chunk"
                    );
                    log::debug!(
                        "empty-error result payload: subtype={:?} fields={:?}",
                        parsed["subtype"].as_str(),
                        parsed
                            .as_object()
                            .map(|o| o.keys().cloned().collect::<Vec<_>>())
                            .unwrap_or_default()
                    );
                    "The LLM returned an error without details. \
                     Check the provider server logs or try a different model."
                        .to_string()
                }
            } else {
                log::warn!(
                    "turn ended with an API error ({} chars)",
                    result_text.chars().count()
                );
                result_text.to_string()
            };
            let log_message = format!(
                "error: {} chars, kind={turn_error_kind:?}",
                error_text.chars().count()
            );
            return (
                Some(StreamChunk::Error {
                    content: error_text,
                    turn_ended: true,
                    kind: turn_error_kind,
                    response_ids,
                }),
                Some(LogEntry {
                    prefix: "RESULT",
                    message: log_message,
                }),
            );
        }

        let session_id = parsed["session_id"].as_str().unwrap_or("").to_string();
        if session_id.is_empty() {
            log::warn!("result message missing 'session_id'");
        }

        let total_cost = parsed["total_cost_usd"]
            .as_f64()
            .or_else(|| parsed["total_cost"].as_f64());

        let model_usage = parsed["modelUsage"].as_object();

        let model = self
            .model_tracker
            .resolve()
            .map(str::to_string)
            .or_else(|| dominant_model_by_output_tokens(model_usage));
        if self.model_tracker.resolve().is_none() {
            if let Some(m) = model.as_deref() {
                self.model_tracker.observe_assistant(m);
            }
        }

        let context_window_size = model
            .as_deref()
            .and_then(|m| model_usage.and_then(|mu| mu.get(m)))
            .and_then(|stats| stats["contextWindow"].as_u64());

        let usage = if parsed["usage"].is_object() {
            let u = &parsed["usage"];
            Some(Box::new(UsageInfo {
                input_tokens: u[USAGE_INPUT_TOKENS].as_u64().unwrap_or(0),
                output_tokens: u[USAGE_OUTPUT_TOKENS].as_u64().unwrap_or(0),
                cache_read_tokens: u[USAGE_CACHE_READ_TOKENS]
                    .as_u64()
                    .or_else(|| u[USAGE_CACHE_READ_TOKENS_LEGACY].as_u64()),
                cache_write_tokens: u[USAGE_CACHE_WRITE_TOKENS]
                    .as_u64()
                    .or_else(|| u[USAGE_CACHE_WRITE_TOKENS_LEGACY].as_u64()),
            }))
        } else {
            None
        };

        let turn_usage = compute_turn_usage_from_result(
            parsed,
            usage.as_deref(),
            &mut self.previous_session_usage,
        );

        let turn_cost = match (total_cost, self.previous_session_cost) {
            (Some(current), Some(prev)) if current >= prev => Some(current - prev),
            (Some(current), None) => Some(current),
            _ => None,
        };
        if let Some(t) = total_cost {
            self.previous_session_cost = Some(t);
        }

        let result_text = parsed["result"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(String::from);

        let log_entry = Some(LogEntry {
            prefix: "RESULT",
            message: "turn complete".to_string(),
        });

        (
            Some(StreamChunk::Result {
                session_id,
                total_cost,
                usage,
                result_text,
                context_window_size,
                assistant_uuid,
                turn_usage,
                turn_cost,
                model,
                context_usage: self.last_context_usage,
                response_ids,
            }),
            log_entry,
        )
    }

    fn parse_rate_limit_event(
        parsed: &serde_json::Value,
    ) -> (Option<StreamChunk>, Option<LogEntry>) {
        let info = &parsed["rate_limit_info"];
        let status = info["status"].as_str().unwrap_or("unknown").to_string();
        let rate_limit_type = info["rateLimitType"].as_str().map(str::to_string);
        let utilization_percent = info["utilization"]
            .as_f64()
            .and_then(utilization_fraction_to_percent);
        let resets_at = info["resetsAt"]
            .as_u64()
            .or_else(|| info["resets_at"].as_u64());
        let overage_status = info["overageStatus"].as_str().map(str::to_string);
        let is_using_overage = info["isUsingOverage"].as_bool();

        let log_entry = Some(LogEntry {
            prefix: "RATE_LIMIT",
            message: format!(
                "status={status} type={} utilization={} resets_at={} overage={}",
                rate_limit_type.as_deref().unwrap_or("none"),
                utilization_percent.map_or("none".to_string(), |v| format!("{v:.0}%")),
                resets_at.map_or("none".to_string(), |v| v.to_string()),
                overage_status.as_deref().unwrap_or("none"),
            ),
        });

        (
            Some(StreamChunk::RateLimit {
                status,
                rate_limit_type,
                utilization_percent,
                resets_at,
                overage_status,
                is_using_overage,
            }),
            log_entry,
        )
    }

    const ACTIONABLE_PATTERNS: &'static [&'static str] = &[
        "hit your limit",
        "rate limit",
        "quota exceeded",
        "context length",
        "maximum length",
        "billing",
        "Error:",
    ];

    fn parse_system_line(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Vec<StreamChunk>, Option<LogEntry>) {
        let subtype = parsed["subtype"].as_str();
        if subtype == Some("task_notification") {
            self.next_turn_origin = Some(TurnOrigin::TaskNotification);
        }
        let (mut chunks, log) = option_to_vec(self.parse_system_message(parsed));
        chunks.extend(self.task_chunks(parsed));
        if subtype == Some("init") {
            chunks.push(StreamChunk::TurnStarted {
                origin: self.next_turn_origin.take().unwrap_or(TurnOrigin::User),
            });
        }
        (chunks, log)
    }

    fn task_chunks(&mut self, parsed: &serde_json::Value) -> Vec<StreamChunk> {
        let Some(task_id) = parsed["task_id"].as_str().filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        match parsed["subtype"].as_str() {
            Some("task_started") => self.task_started(task_id, parsed),
            Some("task_updated") => {
                let status = parsed["patch"]["status"]
                    .as_str()
                    .and_then(TaskState::from_task_status);
                match status {
                    Some(status) => self.task_ended(task_id, status, String::new(), false),
                    None => Vec::new(),
                }
            }
            Some("task_notification") => {
                let status = parsed["status"]
                    .as_str()
                    .and_then(TaskState::from_task_status)
                    .unwrap_or(TaskState::Completed);
                let summary = parsed["summary"].as_str().unwrap_or_default().to_string();
                self.task_ended(task_id, status, summary, true)
            }
            Some("task_progress") => self.task_progress(task_id, parsed),
            _ => Vec::new(),
        }
    }

    fn task_started(&mut self, task_id: &str, parsed: &serde_json::Value) -> Vec<StreamChunk> {
        let kind = match parsed["task_type"].as_str() {
            Some("local_agent") => TaskKind::Agent,
            Some("local_workflow") => TaskKind::Workflow(WorkflowTracker::default()),
            _ => return Vec::new(),
        };
        let Some(tool_id) = parsed["tool_use_id"].as_str().filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        self.tracked_tasks.insert(
            task_id.to_string(),
            TrackedTask {
                tool_id: tool_id.to_string(),
                kind,
            },
        );
        vec![StreamChunk::TaskStatus {
            tool_id: tool_id.to_string(),
            status: TaskState::Running,
            summary: String::new(),
        }]
    }

    fn task_ended(
        &mut self,
        task_id: &str,
        status: TaskState,
        summary: String,
        forget: bool,
    ) -> Vec<StreamChunk> {
        let Some(task) = self.tracked_tasks.get_mut(task_id) else {
            return Vec::new();
        };
        let tool_id = task.tool_id.clone();
        let mut chunks = vec![StreamChunk::TaskStatus {
            tool_id: tool_id.clone(),
            status,
            summary,
        }];
        if let TaskKind::Workflow(workflow) = &mut task.kind {
            if workflow.finish(status) {
                chunks.push(workflow.chunk(&tool_id));
            }
        }
        if forget {
            self.tracked_tasks.remove(task_id);
        }
        chunks
    }

    fn task_progress(&mut self, task_id: &str, parsed: &serde_json::Value) -> Vec<StreamChunk> {
        let Some(TrackedTask {
            tool_id,
            kind: TaskKind::Workflow(workflow),
        }) = self.tracked_tasks.get_mut(task_id)
        else {
            return Vec::new();
        };
        let Some((phases, agents)) = workflow_progress::parse(parsed) else {
            return Vec::new();
        };
        workflow.replace(phases, agents);
        vec![workflow.chunk(tool_id)]
    }

    fn parse_system_message(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Option<StreamChunk>, Option<LogEntry>) {
        if parsed["subtype"].as_str() == Some("init") {
            let session_id = parsed["session_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from);
            let slash_commands = self
                .slash_session
                .as_ref()
                .and_then(|session| session.init_commands(parsed));
            if let Some(model) = parsed["model"].as_str() {
                if !model.is_empty() {
                    self.model_tracker.observe_init(model);
                    let log_entry = Some(LogEntry {
                        prefix: "SYSTEM",
                        message: format!("init: model={model}"),
                    });
                    return (
                        Some(StreamChunk::SystemInit {
                            model: model.to_string(),
                            session_id,
                            slash_commands,
                        }),
                        log_entry,
                    );
                }
            }
            if session_id.is_some() {
                return (
                    Some(StreamChunk::SystemInit {
                        model: String::new(),
                        session_id,
                        slash_commands,
                    }),
                    Some(LogEntry {
                        prefix: "SYSTEM",
                        message: "init".to_string(),
                    }),
                );
            }
        }

        let message = parsed["message"]
            .as_str()
            .or_else(|| parsed["content"].as_str())
            .unwrap_or("");

        if message.is_empty() {
            return (None, None);
        }

        let matched_pattern = Self::ACTIONABLE_PATTERNS
            .iter()
            .find(|p| message.contains(**p));
        let log_entry = Some(LogEntry {
            prefix: "SYSTEM",
            message: format!(
                "message: {} chars, actionable pattern: {}",
                message.chars().count(),
                matched_pattern.unwrap_or(&"none")
            ),
        });

        let is_actionable = matched_pattern.is_some();

        if is_actionable {
            (
                Some(StreamChunk::Error {
                    content: message.to_string(),
                    turn_ended: false,
                    kind: None,
                    response_ids: Vec::new(),
                }),
                log_entry,
            )
        } else {
            (None, log_entry)
        }
    }
}

fn startup_failure_message(parsed: &serde_json::Value) -> Option<String> {
    let reason = parsed["startup_failure_reason"].as_str()?;
    let details = parsed["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .filter_map(|e| e.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    Some(if details.is_empty() {
        format!("Claude Code failed to start: {reason}")
    } else {
        format!("Claude Code failed to start ({reason}): {details}")
    })
}

fn utilization_fraction_to_percent(fraction: f64) -> Option<f64> {
    if (0.0..=1.0).contains(&fraction) {
        Some(fraction * 100.0)
    } else {
        log::debug!("ignored a rate_limit_event utilization outside the 0-1 fraction: {fraction}");
        None
    }
}

fn compute_turn_usage_from_result(
    parsed: &serde_json::Value,
    flat: Option<&UsageInfo>,
    snapshot: &mut TurnUsage,
) -> Option<TurnUsage> {
    if let Some(u) = flat {
        let delta = TurnUsage::from_usage_info(u);
        snapshot.input_tokens = snapshot.input_tokens.saturating_add(delta.input_tokens);
        snapshot.output_tokens = snapshot.output_tokens.saturating_add(delta.output_tokens);
        snapshot.cache_read_tokens = snapshot
            .cache_read_tokens
            .saturating_add(delta.cache_read_tokens);
        snapshot.cache_write_tokens = snapshot
            .cache_write_tokens
            .saturating_add(delta.cache_write_tokens);
        return Some(delta);
    }
    let cumulative = extract_cumulative_usage(parsed)?;
    let delta = TurnUsage::delta(&cumulative, snapshot);
    *snapshot = cumulative;
    Some(delta)
}

fn extract_cumulative_usage(parsed: &serde_json::Value) -> Option<TurnUsage> {
    let model_usage = parsed["modelUsage"].as_object()?;
    if model_usage.is_empty() {
        return None;
    }
    let mut total = TurnUsage::default();
    let mut any_field = false;
    for stats in model_usage.values() {
        for (key, target) in [
            ("inputTokens", &mut total.input_tokens),
            ("outputTokens", &mut total.output_tokens),
            ("cacheReadInputTokens", &mut total.cache_read_tokens),
            ("cacheCreationInputTokens", &mut total.cache_write_tokens),
        ] {
            if let Some(n) = model_usage_count(&stats[key]) {
                *target = target.saturating_add(n);
                any_field = true;
            }
        }
    }
    if any_field {
        Some(total)
    } else {
        None
    }
}

fn dominant_model_by_output_tokens(
    model_usage: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<String> {
    model_usage.and_then(|mu| {
        mu.iter()
            .max_by_key(|(_, stats)| model_usage_count(&stats["outputTokens"]).unwrap_or(0))
            .map(|(k, _)| k.clone())
    })
}

fn model_usage_count(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n.round() as u64)
    })
}

pub const MAX_WIRE_BYTES: usize = 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireContentBlock {
    Text { text: String },
}

pub fn text_only(text: impl Into<String>) -> Vec<WireContentBlock> {
    vec![WireContentBlock::Text { text: text.into() }]
}

pub fn is_blank_or_slash_only(blocks: &[WireContentBlock]) -> bool {
    let joined: String = blocks
        .iter()
        .map(|WireContentBlock::Text { text }| text.as_str())
        .collect();
    joined.trim().is_empty() || speedwave_runtime::api::slash::is_bare_slash(&joined)
}

pub fn build_user_message(blocks: &[WireContentBlock]) -> serde_json::Value {
    serde_json::json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": blocks,
        }
    })
}

fn soft_impose_target(
    kind: speedwave_runtime::api::config::LlmProviderKind,
    entry_id: &str,
    entry_model: Option<&str>,
    observed_model: &str,
) -> Option<String> {
    if kind.is_anthropic() {
        return None;
    }
    let model = entry_model?;
    let expected = speedwave_runtime::api::model_id::wire_model_id(kind, entry_id, model);
    let observed = speedwave_runtime::api::model_id::normalize_observed(observed_model, entry_id);
    if observed == speedwave_runtime::api::model_id::normalize_observed(&expected, entry_id) {
        return None;
    }
    Some(expected)
}

struct SoftImposeConfig {
    kind: speedwave_runtime::api::config::LlmProviderKind,
    entry_id: String,
    entry_model: Option<String>,
}

#[derive(Clone, Default)]
struct ModelSettled {
    settled: Arc<std::sync::atomic::AtomicBool>,
    typed_command: Arc<std::sync::atomic::AtomicU8>,
}

const NO_TYPED_COMMAND: u8 = 0;
const TYPED_COMMAND_WRITTEN: u8 = 1;
const TYPED_COMMAND_RUNNING: u8 = 2;

impl ModelSettled {
    fn settle(&self) {
        self.settled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn settle_by_command(&self) {
        self.settle();
        self.typed_command
            .store(TYPED_COMMAND_WRITTEN, std::sync::atomic::Ordering::SeqCst);
    }

    fn input_started(&self) {
        let _ = self.typed_command.compare_exchange(
            TYPED_COMMAND_WRITTEN,
            TYPED_COMMAND_RUNNING,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    fn is_settled(&self) -> bool {
        self.settled.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn take_command_reply(&self) -> bool {
        self.typed_command
            .compare_exchange(
                TYPED_COMMAND_RUNNING,
                NO_TYPED_COMMAND,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_ok()
    }
}

const FIRST_TURN_MARGIN: std::time::Duration = std::time::Duration::from_secs(1);

pub(crate) const FIRST_TURN_WAIT: std::time::Duration =
    control_channel::SET_MODEL_TIMEOUT.saturating_add(FIRST_TURN_MARGIN);

#[derive(Clone)]
pub(crate) struct FirstTurnGate(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl FirstTurnGate {
    fn open() -> Self {
        Self(Arc::new((Mutex::new(true), std::sync::Condvar::new())))
    }

    fn closed() -> Self {
        Self(Arc::new((Mutex::new(false), std::sync::Condvar::new())))
    }

    pub(crate) fn release(&self) {
        let (open, changed) = &*self.0;
        *open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        changed.notify_all();
    }

    pub(crate) fn is(&self, other: &FirstTurnGate) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn wait(&self, limit: std::time::Duration) -> bool {
        let (open, changed) = &*self.0;
        let guard = open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (guard, _) = changed
            .wait_timeout_while(guard, limit, |open| !*open)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard
    }
}

fn settles_model(text: &str) -> bool {
    matches!(
        speedwave_runtime::api::slash::parse_control_command(text),
        Some(("model", _))
    )
}

fn soft_impose_step(
    line: &serde_json::Value,
    chunks: &[StreamChunk],
    cfg: &SoftImposeConfig,
    settled: &ModelSettled,
    control: &ControlChannel,
    stdin: &Mutex<impl Write>,
) -> Option<(control_channel::PendingControl, String)> {
    if !chunks
        .iter()
        .any(|c| matches!(c, StreamChunk::SystemInit { .. }))
    {
        return None;
    }
    let observed = line["model"].as_str().filter(|s| !s.is_empty())?;
    let model = soft_impose_target(
        cfg.kind,
        &cfg.entry_id,
        cfg.entry_model.as_deref(),
        observed,
    )?;
    let pending = send_soft_impose(stdin, control, settled, &model)?;
    Some((pending, model))
}

fn send_soft_impose(
    stdin: &Mutex<impl Write>,
    control: &ControlChannel,
    settled: &ModelSettled,
    model: &str,
) -> Option<control_channel::PendingControl> {
    let Ok(mut handle) = stdin.lock() else {
        log::error!("stdin mutex poisoned; dropping the soft-impose");
        return None;
    };
    if settled.is_settled() {
        return None;
    }
    settled.settle();
    match control.send_set_model(&mut *handle, model) {
        Ok(pending) => {
            log::info!("soft-imposing {model} with a set_model control request");
            Some(pending)
        }
        Err(e) => {
            log::error!("the soft-impose set_model request was not written: {e}");
            None
        }
    }
}

pub(crate) struct ModelSwitch {
    control: ControlChannel,
    stdin: Arc<Mutex<std::process::ChildStdin>>,
    settled: ModelSettled,
}

impl ModelSwitch {
    pub(crate) fn apply(
        &self,
        model: &str,
    ) -> Result<control_channel::ModelSwitchOutcome, control_channel::ControlError> {
        let pending = send_model_pick(&self.stdin, &self.control, &self.settled, model)?;
        control_channel::ModelSwitchOutcome::of(pending.wait(control_channel::SET_MODEL_TIMEOUT))
    }
}

fn send_model_pick(
    stdin: &Mutex<impl Write>,
    control: &ControlChannel,
    settled: &ModelSettled,
    model: &str,
) -> Result<control_channel::PendingControl, control_channel::ControlError> {
    let mut handle = stdin
        .lock()
        .map_err(|e| control_channel::ControlError::Write(format!("stdin lock poisoned: {e}")))?;
    settled.settle();
    control.send_set_model(&mut *handle, model)
}

fn soft_impose_failure(pending: control_channel::PendingControl, model: &str) -> Option<String> {
    let answer =
        control_channel::ModelSwitchOutcome::of(pending.wait(control_channel::SET_MODEL_TIMEOUT));
    let failure =
        control_channel::ModelSwitchOutcome::failure(answer, control_channel::SET_MODEL_TIMEOUT);
    match &failure {
        None => log::info!("Claude Code switched the session to {model}"),
        Some(reason) => log::warn!("the soft-impose to {model} did not apply: {reason}"),
    }
    failure
}

fn soft_impose_report(
    pending: control_channel::PendingControl,
    model: &str,
    stopping: &std::sync::atomic::AtomicBool,
) -> Option<String> {
    let reason = soft_impose_failure(pending, model)?;
    if stopping.load(std::sync::atomic::Ordering::SeqCst) {
        log::info!("the session stopped before Claude Code answered the switch to {model}");
        return None;
    }
    Some(reason)
}

fn spawn_soft_impose_report(
    app_handle: AppHandle,
    project: String,
    tab_id: String,
    pending: control_channel::PendingControl,
    model: String,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    first_turn: Option<FirstTurnGate>,
) {
    std::thread::spawn(move || {
        if let Some(reason) = soft_impose_report(pending, &model, &stopping) {
            let event = control_channel::ModelSwitchFailedEvent {
                project,
                tab_id,
                model,
                reason,
            };
            if let Err(e) = app_handle.emit(control_channel::MODEL_SWITCH_FAILED_EVENT, event) {
                log::warn!("failed to emit the model switch failure event: {e}");
            }
        }
        if let Some(gate) = first_turn {
            gate.release();
        }
    });
}

fn spawn_soft_impose_target(
    cfg: &SoftImposeConfig,
    rendered_model: Option<&str>,
) -> Option<String> {
    soft_impose_target(
        cfg.kind,
        &cfg.entry_id,
        cfg.entry_model.as_deref(),
        rendered_model?,
    )
}

const MODEL_SWITCHED_PREFIX: &str = "Set model to ";

fn refused_model_command(line: &serde_json::Value, settled: &ModelSettled) -> Option<String> {
    if line["type"] == "system" && line["subtype"] == "init" {
        settled.input_started();
        return None;
    }
    if line["type"] != "assistant"
        || line["message"]["model"] != crate::session_model::SYNTHETIC_MODEL
    {
        return None;
    }
    let text = line["message"]["content"]
        .as_array()?
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() || !settled.take_command_reply() {
        return None;
    }
    (!text.starts_with(MODEL_SWITCHED_PREFIX)).then_some(text)
}

const SAFETY_CHECK: &str = "safetyCheck";

const SAFETY_CHECK_DECLINED: &str = "Speedwave runs Claude Code with no one to approve a tool call, so it declines every call Claude Code's safety check holds for manual approval. Run it with an explicit, resolved target, or ask the user to run it themselves";

pub fn build_tool_permission_response(request: &ControlRequest) -> serde_json::Value {
    let decision = match &request.safety_check {
        Some(reason) => serde_json::json!({
            "behavior": "deny",
            "message": format!("{SAFETY_CHECK_DECLINED}. Claude Code's reason: {reason}"),
        }),
        None => serde_json::json!({
            "behavior": "allow",
            "updatedInput": request.input
        }),
    };
    serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request.request_id,
            "response": decision
        }
    })
}

fn build_ask_user_response_multi(partial: &PartialAnswers) -> anyhow::Result<serde_json::Value> {
    let mut updated_input = partial.request.input.clone();
    let mut answers = serde_json::Map::with_capacity(partial.questions.len());
    let mut seen_keys: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (q, slot) in partial.questions.iter().zip(partial.answers.iter()) {
        let value = slot.as_deref().unwrap_or("");
        let key = q.question.as_str();
        if !seen_keys.insert(key) {
            log::warn!(
                "AskUserQuestion request has duplicate question text — \
                 refusing to emit lossy answers map"
            );
            anyhow::bail!(
                "AskUserQuestion request contained duplicate question text — \
                 cannot build a complete answers map (refer to log for count)"
            );
        }
        answers.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
    updated_input["answers"] = serde_json::Value::Object(answers);

    Ok(serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": partial.request.request_id,
            "response": {
                "behavior": "allow",
                "updatedInput": updated_input
            }
        }
    }))
}

pub fn validate_retry_uuid(uuid: &str) -> anyhow::Result<()> {
    if uuid.is_empty() {
        anyhow::bail!("retry uuid must not be empty");
    }
    if uuid.len() > 128 {
        anyhow::bail!("retry uuid too long (max 128 chars)");
    }
    for ch in uuid.chars() {
        if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
            anyhow::bail!("retry uuid contains invalid character: {ch:?}");
        }
    }
    Ok(())
}

fn launch_effort_level(
    user_config: &config::SpeedwaveUserConfig,
    project_name: &str,
) -> Option<String> {
    user_config
        .find_project(project_name)
        .and_then(|p| p.effort_pin.clone())
        .filter(|l| speedwave_runtime::api::defaults::EFFORT_LEVELS.contains(&l.as_str()))
}

pub(crate) const MAX_MODEL_ID_LEN: usize = 128;

pub(crate) fn validate_launch_model(model: &str) -> Result<(), String> {
    if model.is_empty() {
        return Err("model id must not be empty".to_string());
    }
    if model.len() > MAX_MODEL_ID_LEN {
        return Err(format!("model id too long (max {MAX_MODEL_ID_LEN} chars)"));
    }
    let base = model
        .strip_suffix(speedwave_runtime::api::defaults::ONE_MILLION_SUFFIX)
        .unwrap_or(model);
    let alias = speedwave_runtime::api::defaults::CLAUDE_CODE_MODEL_ALIASES.contains(&base);
    let claude_shaped = base.starts_with("claude-")
        && base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if !alias && !claude_shaped {
        return Err(format!("not an Anthropic model id or alias: {model}"));
    }
    Ok(())
}

fn launch_model_id(pin: Option<&str>, model_override: Option<&str>) -> anyhow::Result<String> {
    if let Some(model) = model_override {
        validate_launch_model(model).map_err(|e| anyhow::anyhow!(e))?;
        return Ok(model.to_string());
    }
    Ok(pin
        .filter(|m| validate_launch_model(m).is_ok())
        .map(str::to_string)
        .unwrap_or_else(|| speedwave_runtime::api::defaults::DEFAULT_MODEL_ALIAS.to_string()))
}

pub fn build_claude_args(
    instance_id: &str,
    resume_session_id: Option<&str>,
    resume_at_uuid: Option<&str>,
    flags: &[String],
) -> Vec<String> {
    let mut args = speedwave_runtime::api::session::instance_env_argv(instance_id);
    args.extend([
        consts::CLAUDE_BINARY.to_string(),
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--include-partial-messages".to_string(),
        "--permission-prompt-tool".to_string(),
        "stdio".to_string(),
    ]);

    if let Some(id) = resume_session_id {
        args.push("--resume".to_string());
        args.push(id.to_string());
    }

    if let Some(uuid) = resume_at_uuid {
        args.push("--resume-session-at".to_string());
        args.push(uuid.to_string());
    }

    for flag in flags {
        args.push(flag.clone());
    }

    args
}

pub fn claude_container_name(project: &str) -> String {
    claude_container_name_with_prefix(consts::compose_prefix(), project)
}

fn claude_container_name_with_prefix(prefix: &str, project: &str) -> String {
    format!("{prefix}_{project}_claude")
}

fn build_interrupt_payload(request_id: &str) -> serde_json::Value {
    serde_json::json!({
        "type": control_channel::MSG_TYPE_CONTROL_REQUEST,
        "request_id": request_id,
        "request": { "subtype": CTRL_SUBTYPE_INTERRUPT },
    })
}

fn next_interrupt_request_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    format!("req_interrupt_{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn write_interrupt<W: Write>(w: &mut W, payload: &serde_json::Value) -> anyhow::Result<()> {
    writeln!(w, "{}", payload)?;
    w.flush()?;
    Ok(())
}

fn consume_control_response(control: &ControlChannel, parsed: &serde_json::Value) -> bool {
    if parsed["type"].as_str() != Some(control_channel::MSG_TYPE_CONTROL_RESPONSE) {
        return false;
    }
    control.route_response(parsed);
    true
}

fn emit_session_info(
    app_handle: &AppHandle,
    project: &str,
    tab_id: &str,
    status: SessionInfoState,
) {
    let event = SessionInfoEvent {
        project: project.to_string(),
        tab_id: tab_id.to_string(),
        status,
    };
    if let Err(e) = app_handle.emit(control_channel::SESSION_INFO_EVENT, event) {
        log::warn!("failed to emit the chat session info event: {e}");
    }
}

type SessionInfoEmitter = Arc<dyn Fn(SessionInfoState) + Send + Sync>;

fn probe_session_info(
    query: impl FnOnce() -> Result<serde_json::Value, control_channel::ControlError>,
    slot: &Mutex<SessionInfoState>,
    stopping: &std::sync::atomic::AtomicBool,
    prepare: impl FnOnce(&SessionInfoState),
    emit: impl FnOnce(SessionInfoState),
) -> Option<SessionInfoState> {
    let status = control_channel::session_info_state_from(query());
    if stopping.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    prepare(&status);
    let mut slot = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stopping.load(std::sync::atomic::Ordering::SeqCst) || *slot != SessionInfoState::Pending {
        return None;
    }
    *slot = status.clone();
    emit(status.clone());
    Some(status)
}

fn log_tag(tab_id: &str, stream: &str) -> String {
    let short = tab_id.get(..8).unwrap_or(tab_id);
    format!("{stream}:{short}")
}

fn announce_pending_session_info(
    slot: &Mutex<SessionInfoState>,
    emit: impl FnOnce(SessionInfoState),
) {
    let slot = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *slot == SessionInfoState::Pending {
        emit(SessionInfoState::Pending);
    }
}

fn end_session_info(slot: &Mutex<SessionInfoState>, emit: Option<&SessionInfoEmitter>) {
    let mut slot = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let reported = *slot != SessionInfoState::Unavailable;
    *slot = SessionInfoState::Unavailable;
    if let Some(emit) = emit.filter(|_| reported) {
        emit(SessionInfoState::Unavailable);
    }
}

fn turn_end_event(chunks: &[StreamChunk]) -> Option<SessionEvent> {
    chunks.iter().find_map(|c| match c {
        StreamChunk::Result { .. } => Some(SessionEvent::TurnFinished),
        StreamChunk::Error {
            turn_ended: true, ..
        } => Some(SessionEvent::SessionError),
        _ => None,
    })
}

fn unless_next_turn_started(
    event: Option<SessionEvent>,
    next_turn_started: bool,
) -> Option<SessionEvent> {
    event.filter(|e| !(next_turn_started && *e == SessionEvent::TurnFinished))
}

fn session_to_refresh_title_for(
    result_session_id: Option<&str>,
    ended_in_error: bool,
    known_session_id: Option<&str>,
) -> Option<String> {
    match (result_session_id, ended_in_error) {
        (Some(id), _) => Some(id.to_string()),
        (None, true) => known_session_id.map(str::to_string),
        (None, false) => None,
    }
}

#[derive(Clone)]
struct AwaitedResult {
    awaited: Arc<std::sync::atomic::AtomicBool>,
    turn_awake: Arc<Mutex<Option<crate::keep_awake::Hold>>>,
}

impl AwaitedResult {
    fn new() -> Self {
        Self {
            awaited: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            turn_awake: Arc::new(Mutex::new(None)),
        }
    }

    fn observe(&self, chunks: &[StreamChunk]) {
        if turn_end_event(chunks).is_some() {
            self.release_turn();
        }
        if chunks
            .iter()
            .any(|c| matches!(c, StreamChunk::Result { .. } | StreamChunk::Error { .. }))
        {
            self.awaited
                .store(false, std::sync::atomic::Ordering::SeqCst);
        } else if !chunks.is_empty() {
            self.awaited
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn message_written(&self) {
        self.awaited
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.hold_turn();
    }

    fn hold_turn(&self) {
        self.turn_awake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert_with(|| crate::keep_awake::hold("a chat turn"));
    }

    fn is_awaited(&self) -> bool {
        self.awaited.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn release_turn(&self) {
        self.turn_awake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

#[derive(Debug, Default)]
pub struct LaunchSettings {
    model_pin: Option<String>,
    model_picker: Option<serde_json::Value>,
}

impl LaunchSettings {
    fn read(data_dir: &std::path::Path, project: &str) -> Self {
        Self {
            model_pin: claude_settings::get_model_pin(data_dir, project),
            model_picker: claude_settings::get_model_picker(data_dir, project),
        }
    }
}

#[derive(Debug)]
pub struct PreparedSpawn {
    pub args: Vec<String>,
    pub container: String,
}

pub struct ChatSession {
    child: Option<Child>,
    project_name: String,
    tab_id: String,
    pub(crate) transcript: Arc<Mutex<Option<String>>>,
    shared_stdin: Option<Arc<Mutex<std::process::ChildStdin>>>,
    pending_requests: PendingRequests,
    control: ControlChannel,
    session_info: Arc<Mutex<SessionInfoState>>,
    session_info_emitter: Option<SessionInfoEmitter>,
    drain_handles: Vec<std::thread::JoinHandle<()>>,
    session_log_path: Option<std::path::PathBuf>,
    instance_id: Option<String>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    awaited_result: AwaitedResult,
    model_settled: ModelSettled,
    first_turn_gate: FirstTurnGate,
    title_state: Arc<crate::session_title::TitleState>,
}

impl ChatSession {
    pub fn new(project_name: &str, tab_id: &str, transcript: Arc<Mutex<Option<String>>>) -> Self {
        let title_state =
            crate::session_title::TitleState::new(project_name, tab_id, Arc::clone(&transcript));
        Self {
            child: None,
            project_name: project_name.to_string(),
            tab_id: tab_id.to_string(),
            transcript,
            shared_stdin: None,
            pending_requests: Arc::new(Mutex::new(HashMap::new())),
            control: ControlChannel::default(),
            session_info: Arc::new(Mutex::new(SessionInfoState::Unavailable)),
            session_info_emitter: None,
            drain_handles: Vec::new(),
            session_log_path: None,
            instance_id: None,
            stopping: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            awaited_result: AwaitedResult::new(),
            model_settled: ModelSettled::default(),
            first_turn_gate: FirstTurnGate::open(),
            title_state,
        }
    }

    pub(crate) fn first_turn_gate(&self) -> FirstTurnGate {
        self.first_turn_gate.clone()
    }

    pub(crate) fn control_handle(&self) -> anyhow::Result<ControlHandle> {
        let stdin = self
            .shared_stdin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        Ok(ControlHandle::new(self.control.clone(), stdin.clone()))
    }

    pub(crate) fn model_switch(&self) -> anyhow::Result<ModelSwitch> {
        let stdin = self
            .shared_stdin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        Ok(ModelSwitch {
            control: self.control.clone(),
            stdin: stdin.clone(),
            settled: self.model_settled.clone(),
        })
    }

    pub(crate) fn session_info_state(&self) -> SessionInfoState {
        self.session_info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn prepare_args(
        project_name: &str,
        user_config: &config::SpeedwaveUserConfig,
        instance_id: &str,
        resume_session_id: Option<&str>,
        resume_at_uuid: Option<&str>,
        model_override: Option<&str>,
        settings: &LaunchSettings,
    ) -> anyhow::Result<PreparedSpawn> {
        if let Some(id) = resume_session_id {
            history::validate_session_id(id)?;
        }
        if let Some(uuid) = resume_at_uuid {
            validate_retry_uuid(uuid)?;
        }

        let project_dir = std::path::PathBuf::from(&user_config.require_project(project_name)?.dir);

        let resolved = config::resolve_claude_config(&project_dir, user_config, project_name);

        let mut flags = resolved.flags.clone();
        if let Some(level) = launch_effort_level(user_config, project_name) {
            flags.push("--effort".to_string());
            flags.push(level);
        }
        let is_anthropic = resolved
            .llm
            .active_provider()
            .is_none_or(|entry| entry.kind.is_anthropic());
        let launch_model = if is_anthropic {
            Some(launch_model_id(
                settings.model_pin.as_deref(),
                model_override,
            )?)
        } else {
            if let Some(model) = model_override {
                log::info!(
                    "ignoring the tab model override {model}: the active provider is not Anthropic"
                );
            }
            None
        };
        if let Some(model) = &launch_model {
            flags.push("--model".to_string());
            flags.push(model.clone());
        }
        if is_anthropic {
            if let Some(picker) =
                crate::model_picker::picker_settings_arg(settings.model_picker.as_ref())
            {
                flags.push("--settings".to_string());
                flags.push(picker);
            }
        }

        let args = build_claude_args(instance_id, resume_session_id, resume_at_uuid, &flags);
        let container = claude_container_name(project_name);

        Ok(PreparedSpawn { args, container })
    }

    pub fn start(
        &mut self,
        app_handle: AppHandle,
        resume_session_id: Option<&str>,
        allow_log_truncate: bool,
        model_override: Option<&str>,
    ) -> anyhow::Result<()> {
        self.start_with_retry(
            app_handle,
            resume_session_id,
            None,
            allow_log_truncate,
            model_override,
        )
    }

    pub fn start_with_retry(
        &mut self,
        app_handle: AppHandle,
        resume_session_id: Option<&str>,
        resume_at_uuid: Option<&str>,
        allow_log_truncate: bool,
        model_override: Option<&str>,
    ) -> anyhow::Result<()> {
        let rt = runtime::detect_runtime();
        crate::pin_cmd::ensure_effort_pin_migrated_in(
            speedwave_runtime::api::consts::data_dir(),
            &self.project_name,
        )
        .map_err(|e| anyhow::anyhow!(e))?;
        let user_config = config::load_user_config()?;

        self.reap_instance_with(&rt);
        speedwave_runtime::api::session::reap_unconfirmed(
            &rt,
            &claude_container_name(&self.project_name),
        )?;

        let instance_id = speedwave_runtime::api::session::new_instance_id();
        let launch_settings = LaunchSettings::read(
            speedwave_runtime::api::consts::data_dir(),
            &self.project_name,
        );
        let PreparedSpawn { args, container } = Self::prepare_args(
            &self.project_name,
            &user_config,
            &instance_id,
            resume_session_id,
            resume_at_uuid,
            model_override,
            &launch_settings,
        )?;
        #[cfg(feature = "e2e")]
        let args = crate::e2e_support::with_claude_debug(args);

        #[cfg(feature = "e2e")]
        crate::e2e_support::record_spawn_args(&self.tab_id, &args);

        let soft_impose_cfg = {
            let project_dir =
                std::path::PathBuf::from(&user_config.require_project(&self.project_name)?.dir);
            let resolved =
                config::resolve_claude_config(&project_dir, &user_config, &self.project_name);
            match resolved.llm.active_provider() {
                Some(entry) => SoftImposeConfig {
                    kind: entry.kind,
                    entry_id: entry.id.clone(),
                    entry_model: entry.model.clone(),
                },
                None => SoftImposeConfig {
                    kind: config::LlmProviderKind::AnthropicOauth,
                    entry_id: config::ANTHROPIC_PROVIDER_ID.to_string(),
                    entry_model: None,
                },
            }
        };

        let provider_kind = soft_impose_cfg.kind;
        let asks_claude_code_for_session_info = provider_kind.is_anthropic();
        let rendered_model = if asks_claude_code_for_session_info {
            None
        } else {
            speedwave_runtime::api::compose::rendered_service_env_in(
                consts::data_dir(),
                &self.project_name,
                "claude",
                "ANTHROPIC_MODEL",
            )
        };
        let spawn_impose = spawn_soft_impose_target(&soft_impose_cfg, rendered_model.as_deref());

        let mut cmd = rt.container_exec_piped(
            &container,
            &args.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        )?;

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        self.instance_id = Some(instance_id);
        self.stopping
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *self
            .transcript
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            resume_session_id.map(str::to_string);

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to capture stdout from child process"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to capture stdin from child process"))?;
        let shared_stdin = Arc::new(Mutex::new(stdin));
        self.shared_stdin = Some(shared_stdin.clone());
        self.control = ControlChannel::default();
        self.session_info = Arc::new(Mutex::new(if asks_claude_code_for_session_info {
            SessionInfoState::Pending
        } else {
            SessionInfoState::Unavailable
        }));
        #[cfg(feature = "e2e")]
        crate::e2e_support::record_spawn_started(&self.tab_id, asks_claude_code_for_session_info);
        self.session_info_emitter = asks_claude_code_for_session_info.then(|| {
            let app = app_handle.clone();
            let project = self.project_name.clone();
            let tab_id = self.tab_id.clone();
            let emit: SessionInfoEmitter = Arc::new(move |status: SessionInfoState| {
                emit_session_info(&app, &project, &tab_id, status)
            });
            emit
        });
        let session_info_probe = self.session_info_emitter.clone().map(|emit| {
            (
                emit,
                ControlHandle::new(self.control.clone(), shared_stdin.clone()),
            )
        });

        let session_log_path = {
            let path = consts::claude_session_log_path(&self.project_name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if allow_log_truncate {
                speedwave_runtime::api::log_file::truncate_if_oversized(&path, 2 * 1024 * 1024);
            }
            let mut f = speedwave_runtime::api::log_file::open_log_file(&path);
            speedwave_runtime::api::log_file::write_log_line(
                &mut f,
                &log_tag(&self.tab_id, "SESSION"),
                "started",
            );
            Some(path)
        };
        self.session_log_path = session_log_path.clone();

        let stderr_log_path = session_log_path.clone();
        let tab_id_for_stderr = self.tab_id.clone();
        if let Some(stderr) = child.stderr.take() {
            let h = std::thread::spawn(move || {
                let mut log_file = stderr_log_path
                    .as_deref()
                    .and_then(speedwave_runtime::api::log_file::open_log_file);
                let reader = BufReader::new(stderr);
                for line in reader.lines() {
                    match line {
                        Ok(l) => {
                            log::debug!("{l}");
                            speedwave_runtime::api::log_file::write_log_line(
                                &mut log_file,
                                &log_tag(&tab_id_for_stderr, "STDERR"),
                                &l,
                            );
                        }
                        Err(e) => {
                            log::warn!("stderr reader I/O error: {e}");
                            break;
                        }
                    }
                }
            });
            self.drain_handles.push(h);
        }

        let pending_requests = self.pending_requests.clone();
        let control_for_reader = self.control.clone();
        let transcript_for_reader = self.transcript.clone();
        let tab_id_for_reader = self.tab_id.clone();
        let stdin_for_reader = shared_stdin;
        let stdout_log_path = session_log_path;
        let stopping_for_reader = self.stopping.clone();
        let info_for_reader = self.session_info.clone();
        let info_emitter_for_reader = self.session_info_emitter.clone();
        self.awaited_result = AwaitedResult::new();
        let awaited_for_reader = self.awaited_result.clone();
        self.model_settled = ModelSettled::default();
        let settled_for_reader = self.model_settled.clone();
        self.title_state.restart(app_handle.clone());
        let title_for_reader = self.title_state.clone();
        if let Some(id) = resume_session_id {
            self.title_state.refresh(id);
        }
        let project_for_reader = self.project_name.clone();
        let impose_app_handle = app_handle.clone();

        let display_policy =
            crate::pii_display::load_display_policy(consts::data_dir(), &self.project_name);

        let slash_project = crate::slash_cmd::project_handle(&self.project_name)
            .inspect_err(|_| log::warn!("slash project for '{}' unavailable", self.project_name))
            .ok();

        let resume_seed = resume_session_id.and_then(|id| {
            match history::compute_resume_snapshot(&self.project_name, id) {
                Ok(s) => Some(s),
                Err(e) => {
                    log::warn!("resume snapshot for session {id} unavailable: {e}");
                    None
                }
            }
        });

        let h = std::thread::spawn(move || {
            let mut parser = StreamParser::new();
            parser.set_slash_project(slash_project, consts::data_dir());
            if let Some(seed) = resume_seed {
                parser.restore_resume_snapshot(seed);
            }
            let mut log_file = stdout_log_path
                .as_deref()
                .and_then(speedwave_runtime::api::log_file::open_log_file);
            let reader = BufReader::new(stdout);
            let mut http_collator = speedwave_runtime::api::http_debug_collator::Collator::new();
            for line in lines_until_stopped(reader, stopping_for_reader.clone()) {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => {
                        log::warn!("stdout reader I/O error: {e}");
                        break;
                    }
                };

                let parsed = match serde_json::from_str::<serde_json::Value>(&line) {
                    Ok(v) => v,
                    Err(_) => {
                        for entry in http_collator.push(line) {
                            speedwave_runtime::api::log_file::write_log_line(
                                &mut log_file,
                                &log_tag(&tab_id_for_reader, "STDOUT"),
                                &entry,
                            );
                        }
                        continue;
                    }
                };

                let msg_type = parsed["type"].as_str().unwrap_or("");

                if consume_control_response(&control_for_reader, &parsed) {
                    continue;
                }

                if let Some(ctrl) = StreamParser::try_parse_control_request(&parsed) {
                    speedwave_runtime::api::log_file::write_log_line(
                        &mut log_file,
                        &log_tag(&tab_id_for_reader, "CONTROL"),
                        &format!("request: {} ({})", ctrl.tool_name, ctrl.tool_use_id),
                    );
                    if ctrl.tool_name == ASK_USER_TOOL_NAME {
                        let questions = StreamParser::parse_ask_user_questions(&ctrl);
                        if questions.is_empty() {
                            log::warn!(
                                "AskUserQuestion control_request had no usable questions; dropping"
                            );
                            continue;
                        }
                        match pending_requests.lock() {
                            Ok(mut map) => {
                                map.insert(
                                    ctrl.tool_use_id.clone(),
                                    PartialAnswers::new(ctrl.clone(), questions.clone()),
                                );
                            }
                            Err(e) => {
                                log::error!(
                                    "pending_requests mutex poisoned: {e}; dropping stream"
                                );
                                emit_sanitized_chunk(
                                    &app_handle,
                                    &tab_id_for_reader,
                                    StreamChunk::Error {
                                        content: "Internal error: pending_requests lock poisoned"
                                            .to_string(),
                                        turn_ended: false,
                                        kind: None,
                                        response_ids: Vec::new(),
                                    },
                                    &display_policy,
                                );
                                break;
                            }
                        }
                        emit_sanitized_chunk(
                            &app_handle,
                            &tab_id_for_reader,
                            StreamChunk::AskUserQuestion {
                                tool_id: ctrl.tool_use_id.clone(),
                                questions,
                                current_index: 0,
                            },
                            &display_policy,
                        );
                        awaited_for_reader.release_turn();
                        notify_session_event(
                            &app_handle,
                            &project_for_reader,
                            &tab_id_for_reader,
                            SessionEvent::AwaitingInput,
                        );
                    } else {
                        if let Some(reason) = &ctrl.safety_check {
                            log::warn!(
                                "declined a {} call that Claude Code's safety check holds for approval (reason of {} chars)",
                                ctrl.tool_name,
                                reason.chars().count()
                            );
                        }
                        let response = build_tool_permission_response(&ctrl);
                        match stdin_for_reader.lock() {
                            Ok(mut stdin) => {
                                if let Err(e) = writeln!(stdin, "{}", response) {
                                    log::error!(
                                        "auto-approve stdin write failed: {e}; dropping stream"
                                    );
                                    emit_sanitized_chunk(
                                        &app_handle,
                                        &tab_id_for_reader,
                                        StreamChunk::Error {
                                            content: format!(
                                                "Failed to write auto-approve to stdin: {e}"
                                            ),
                                            turn_ended: false,
                                            kind: None,
                                            response_ids: Vec::new(),
                                        },
                                        &display_policy,
                                    );
                                    break;
                                }
                                if let Err(e) = stdin.flush() {
                                    log::error!(
                                        "auto-approve stdin flush failed: {e}; dropping stream"
                                    );
                                    emit_sanitized_chunk(
                                        &app_handle,
                                        &tab_id_for_reader,
                                        StreamChunk::Error {
                                            content: format!(
                                                "Failed to flush auto-approve to stdin: {e}"
                                            ),
                                            turn_ended: false,
                                            kind: None,
                                            response_ids: Vec::new(),
                                        },
                                        &display_policy,
                                    );
                                    break;
                                }
                            }
                            Err(e) => {
                                log::error!("stdin mutex poisoned: {e}; dropping stream");
                                emit_sanitized_chunk(
                                    &app_handle,
                                    &tab_id_for_reader,
                                    StreamChunk::Error {
                                        content: "Internal error: stdin lock poisoned".to_string(),
                                        turn_ended: false,
                                        kind: None,
                                        response_ids: Vec::new(),
                                    },
                                    &display_policy,
                                );
                                break;
                            }
                        }
                    }
                    continue;
                }

                if msg_type == "control_request" {
                    log::warn!(
                        "unrecognized control_request shape; not auto-responding (turn may stall)"
                    );
                    speedwave_runtime::api::log_file::write_log_line(
                        &mut log_file,
                        &log_tag(&tab_id_for_reader, "CONTROL"),
                        "unrecognized control_request shape (missing request_id/tool_name/tool_use_id); not auto-responding",
                    );
                    continue;
                }

                let (chunks, log_entry) = parser.parse_line(&parsed);
                if let Some(entry) = log_entry {
                    speedwave_runtime::api::log_file::write_log_line(
                        &mut log_file,
                        &log_tag(&tab_id_for_reader, entry.prefix),
                        &entry.message,
                    );
                    if matches!(entry.prefix, "RESULT" | "SYSTEM" | "SESSION" | "RATE_LIMIT") {
                        for merged in http_collator.flush_all_pending_responses() {
                            speedwave_runtime::api::log_file::write_log_line(
                                &mut log_file,
                                &log_tag(&tab_id_for_reader, "STDOUT"),
                                &merged,
                            );
                        }
                    }
                }
                if let Some((pending, model)) = soft_impose_step(
                    &parsed,
                    &chunks,
                    &soft_impose_cfg,
                    &settled_for_reader,
                    &control_for_reader,
                    &stdin_for_reader,
                ) {
                    spawn_soft_impose_report(
                        app_handle.clone(),
                        project_for_reader.clone(),
                        tab_id_for_reader.clone(),
                        pending,
                        model,
                        stopping_for_reader.clone(),
                        None,
                    );
                }
                if let Some(refusal) = refused_model_command(&parsed, &settled_for_reader) {
                    log::warn!(
                        "Claude Code did not switch the model for a typed /model: {refusal}"
                    );
                    emit_sanitized_chunk(
                        &app_handle,
                        &tab_id_for_reader,
                        StreamChunk::Error {
                            content: refusal,
                            turn_ended: false,
                            kind: None,
                            response_ids: Vec::new(),
                        },
                        &display_policy,
                    );
                }
                let result_session_id = chunks.iter().find_map(|c| match c {
                    StreamChunk::Result { session_id, .. } => Some(session_id.clone()),
                    _ => None,
                });
                let turn_event = turn_end_event(&chunks);
                let ended_in_error = matches!(turn_event, Some(SessionEvent::SessionError));
                awaited_for_reader.observe(&chunks);
                for chunk in chunks {
                    if let StreamChunk::SystemInit {
                        session_id: Some(sid),
                        ..
                    }
                    | StreamChunk::Result {
                        session_id: sid, ..
                    } = &chunk
                    {
                        *transcript_for_reader
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sid.clone());
                    }
                    emit_sanitized_chunk(&app_handle, &tab_id_for_reader, chunk, &display_policy);
                }
                let known_session_id = transcript_for_reader
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                if let Some(session_id) = session_to_refresh_title_for(
                    result_session_id.as_deref(),
                    ended_in_error,
                    known_session_id.as_deref(),
                ) {
                    title_for_reader.refresh(&session_id);
                }
                let mut next_turn_started = false;
                if let Some(session_id) = result_session_id {
                    if drain_queued_message(
                        &app_handle,
                        &session_id,
                        &stdin_for_reader,
                        &settled_for_reader,
                        &control_for_reader,
                        &title_for_reader,
                        |chunk| {
                            emit_sanitized_chunk(
                                &app_handle,
                                &tab_id_for_reader,
                                chunk,
                                &display_policy,
                            )
                        },
                    ) {
                        awaited_for_reader.message_written();
                        next_turn_started = true;
                    }
                }
                if let Some(event) = unless_next_turn_started(turn_event, next_turn_started) {
                    notify_session_event(
                        &app_handle,
                        &project_for_reader,
                        &tab_id_for_reader,
                        event,
                    );
                }
            }

            if let Some(entry) = http_collator.flush() {
                speedwave_runtime::api::log_file::write_log_line(
                    &mut log_file,
                    &log_tag(&tab_id_for_reader, "STDOUT"),
                    &entry,
                );
            }
            control_for_reader.close();
            awaited_for_reader.release_turn();
            end_session_info(&info_for_reader, info_emitter_for_reader.as_ref());

            let stopping = stopping_for_reader.load(std::sync::atomic::Ordering::SeqCst);
            if awaited_for_reader.is_awaited() && !stopping {
                log::warn!("stdout reader stream ended without result");
                let chunk = StreamChunk::Error {
                    content:
                        "Claude session ended unexpectedly. Check the session log for details."
                            .to_string(),
                    turn_ended: false,
                    kind: None,
                    response_ids: Vec::new(),
                };
                emit_sanitized_chunk(&app_handle, &tab_id_for_reader, chunk, &display_policy);
                notify_session_event(
                    &app_handle,
                    &project_for_reader,
                    &tab_id_for_reader,
                    SessionEvent::SessionError,
                );
            }
        });
        self.drain_handles.push(h);

        if let Some(model) = spawn_impose {
            let stdin = self
                .shared_stdin
                .clone()
                .ok_or_else(|| anyhow::anyhow!("no stdin for the soft-impose"))?;
            if let Some(pending) =
                send_soft_impose(&stdin, &self.control, &self.model_settled, &model)
            {
                let gate = FirstTurnGate::closed();
                self.first_turn_gate = gate.clone();
                spawn_soft_impose_report(
                    impose_app_handle,
                    self.project_name.clone(),
                    self.tab_id.clone(),
                    pending,
                    model,
                    self.stopping.clone(),
                    Some(gate),
                );
            }
        }

        if let Some((emit, handle)) = session_info_probe {
            let project = self.project_name.clone();
            let slot = self.session_info.clone();
            let stopping = self.stopping.clone();
            announce_pending_session_info(&slot, |status| emit(status));
            let h = std::thread::spawn(move || {
                probe_session_info(
                    || handle.query(ControlQuery::Initialize),
                    &slot,
                    &stopping,
                    |status| {
                        let info = match status {
                            SessionInfoState::Ready { info } => Some(info),
                            SessionInfoState::Pending | SessionInfoState::Unavailable => None,
                        };
                        crate::model_picker::normalize_pin_for_session(
                            consts::data_dir(),
                            &project,
                            provider_kind,
                            info,
                        );
                    },
                    |status| emit(status),
                );
            });
            self.drain_handles.push(h);
        }

        self.child = Some(child);
        Ok(())
    }

    pub fn send_message(
        &mut self,
        app_handle: &tauri::AppHandle,
        blocks: &[WireContentBlock],
    ) -> anyhow::Result<()> {
        let display_policy =
            crate::pii_display::load_display_policy(consts::data_dir(), &self.project_name);
        let tab_id = self.tab_id.clone();
        self.send_message_with_emit(blocks, |chunk| {
            emit_sanitized_chunk(app_handle, &tab_id, chunk, &display_policy)
        })
    }

    fn send_message_with_emit(
        &mut self,
        blocks: &[WireContentBlock],
        mut emit: impl FnMut(StreamChunk),
    ) -> anyhow::Result<()> {
        if is_blank_or_slash_only(blocks) {
            anyhow::bail!("empty message");
        }

        let child = self
            .child
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;

        if let Some(status) = child.try_wait()? {
            self.child = None;
            if speedwave_runtime::api::resources::is_oom_exit(&status) {
                anyhow::bail!("{}", speedwave_runtime::api::resources::OOM_MESSAGE);
            }
            anyhow::bail!("session exited ({})", status);
        }

        let shared = self
            .shared_stdin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        let input = build_user_message(blocks);
        let serialized = input.to_string();
        if serialized.len() > MAX_WIRE_BYTES {
            anyhow::bail!(
                "user message too large: {} bytes exceeds {} byte limit",
                serialized.len(),
                MAX_WIRE_BYTES
            );
        }

        log::info!(
            "sending user message: serialized={} bytes, blocks={}",
            serialized.len(),
            blocks.len()
        );
        let mut stdin = shared
            .lock()
            .map_err(|e| anyhow::anyhow!("stdin lock poisoned: {e}"))?;
        if matches!(blocks, [WireContentBlock::Text { text }] if settles_model(text)) {
            self.model_settled.settle_by_command();
        }
        self.awaited_result.hold_turn();
        if let Err(e) = writeln!(stdin, "{}", serialized).and_then(|_| stdin.flush()) {
            self.awaited_result.release_turn();
            return Err(e.into());
        }
        drop(stdin);
        self.awaited_result.message_written();

        if let [WireContentBlock::Text { text }] = blocks {
            if let Some((command, argument)) =
                speedwave_runtime::api::slash::parse_control_command(text)
            {
                emit(StreamChunk::ControlChip {
                    command: command.to_string(),
                    argument: argument.to_string(),
                    uuid: None,
                });
            }
        }
        let joined: String = blocks
            .iter()
            .map(|WireContentBlock::Text { text }| text.as_str())
            .collect();
        let handle = ControlHandle::new(self.control.clone(), shared.clone());
        self.title_state.maybe_request(&joined, |description| {
            handle.begin_generate_title(description)
        });
        Ok(())
    }

    pub fn submit_question_answer(
        &mut self,
        tool_use_id: &str,
        question_idx: usize,
        answer: &str,
    ) -> anyhow::Result<()> {
        if answer.len() > MAX_ASK_USER_ANSWER_LEN {
            anyhow::bail!("answer too long (max {} bytes)", MAX_ASK_USER_ANSWER_LEN);
        }

        let child = self
            .child
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;

        if let Some(status) = child.try_wait()? {
            self.child = None;
            if speedwave_runtime::api::resources::is_oom_exit(&status) {
                anyhow::bail!("{}", speedwave_runtime::api::resources::OOM_MESSAGE);
            }
            anyhow::bail!("session exited ({})", status);
        }

        let partial = match self.fill_slot(tool_use_id, question_idx, answer)? {
            FillOutcome::Pending => return Ok(()),
            FillOutcome::Completed(p) => p,
        };

        let response = match build_ask_user_response_multi(&partial) {
            Ok(v) => v,
            Err(e) => {
                self.restore_partial(tool_use_id, &partial, Some(question_idx));
                return Err(e);
            }
        };
        let serialized = serde_json::to_string(&response).map_err(|e| {
            self.restore_partial(tool_use_id, &partial, Some(question_idx));
            anyhow::anyhow!("failed to serialize AskUserQuestion response: {e}")
        })?;
        if serialized.len() > MAX_ASK_USER_WIRE_BYTES {
            self.restore_partial(tool_use_id, &partial, Some(question_idx));
            anyhow::bail!(
                "AskUserQuestion response exceeds {} byte cap (got {})",
                MAX_ASK_USER_WIRE_BYTES,
                serialized.len()
            );
        }

        let shared = self
            .shared_stdin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        let mut stdin = shared
            .lock()
            .map_err(|e| anyhow::anyhow!("stdin lock poisoned: {e}"))?;

        self.awaited_result.hold_turn();
        if let Err(e) = writeln!(stdin, "{}", serialized).and_then(|_| stdin.flush()) {
            log::error!(
                "failed to write answer for {} (tool_use_id={tool_use_id}): {e}",
                partial.request.tool_name
            );
            drop(stdin);
            self.awaited_result.release_turn();
            self.restore_partial(tool_use_id, &partial, Some(question_idx));
            return Err(anyhow::anyhow!("failed to write answer to stdin: {e}"));
        }

        Ok(())
    }

    fn fill_slot(
        &self,
        tool_use_id: &str,
        question_idx: usize,
        answer: &str,
    ) -> anyhow::Result<FillOutcome> {
        let mut map = self
            .pending_requests
            .lock()
            .map_err(|e| anyhow::anyhow!("pending_requests lock poisoned: {e}"))?;
        let mut entry = map.remove(tool_use_id).ok_or_else(|| {
            anyhow::anyhow!("no pending control request for tool_use_id: {tool_use_id}")
        })?;
        let result = validate_slot(&entry, question_idx, tool_use_id);
        if let Err(e) = result {
            map.insert(tool_use_id.to_string(), entry);
            return Err(e);
        }
        entry.answers[question_idx] = Some(answer.to_string());
        if entry.answers.iter().any(|a| a.is_none()) {
            map.insert(tool_use_id.to_string(), entry);
            return Ok(FillOutcome::Pending);
        }
        Ok(FillOutcome::Completed(entry))
    }

    fn restore_partial(
        &self,
        tool_use_id: &str,
        partial: &PartialAnswers,
        cleared_idx: Option<usize>,
    ) {
        match self.pending_requests.lock() {
            Ok(mut map) => {
                let mut to_insert = partial.clone();
                if let Some(idx) = cleared_idx {
                    if let Some(slot) = to_insert.answers.get_mut(idx) {
                        *slot = None;
                    }
                }
                map.insert(tool_use_id.to_string(), to_insert);
            }
            Err(poison_err) => {
                log::error!("failed to restore pending request: mutex poisoned: {poison_err}");
            }
        }
    }

    pub fn interrupt(&mut self) -> anyhow::Result<()> {
        if let Some(child) = self.child.as_mut() {
            if let Some(status) = child.try_wait()? {
                self.child = None;
                if speedwave_runtime::api::resources::is_oom_exit(&status) {
                    anyhow::bail!("{}", speedwave_runtime::api::resources::OOM_MESSAGE);
                }
                anyhow::bail!("session exited ({status})");
            }
        }
        let shared = self
            .shared_stdin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        let request_id = next_interrupt_request_id();
        let payload = build_interrupt_payload(&request_id);
        let mut stdin = shared
            .lock()
            .map_err(|e| anyhow::anyhow!("stdin lock poisoned: {e}"))?;
        if let Err(e) = write_interrupt(&mut *stdin, &payload) {
            log::error!("failed to write interrupt control_request (request_id={request_id}): {e}");
            return Err(e);
        }
        log::info!("interrupt control_request sent (request_id={request_id})");
        Ok(())
    }

    fn reap_instance(&mut self) {
        if self.instance_id.is_some() {
            self.reap_instance_with(&runtime::detect_runtime());
        }
    }

    fn reap_instance_with(&mut self, rt: &runtime::LockedRuntime) {
        let Some(id) = self.instance_id.take() else {
            return;
        };
        let container = claude_container_name(&self.project_name);
        if let Err(e) = speedwave_runtime::api::session::reap_instance(rt, &container, &id) {
            log::warn!("kill exec for orphaned instance failed: {e}");
        }
    }

    pub fn stop(&mut self) -> anyhow::Result<()> {
        self.stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.shared_stdin = None;
        self.control.close();
        self.awaited_result.release_turn();
        end_session_info(&self.session_info, self.session_info_emitter.as_ref());
        self.reap_instance();
        if let Some(mut child) = self.child.take() {
            child.kill().ok();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        if std::time::Instant::now() >= deadline {
                            log::warn!("child did not exit within 5s of stop, abandoning");
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Err(e) => {
                        log::warn!("try_wait error during stop (treating as exited): {e}");
                        break;
                    }
                }
            }
        }
        const READER_GRACE_MS: u64 = 200;
        const READER_POLL_MS: u64 = 10;
        let reader_grace_deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(READER_GRACE_MS);
        for handle in self.drain_handles.drain(..) {
            while !handle.is_finished() && std::time::Instant::now() < reader_grace_deadline {
                std::thread::sleep(std::time::Duration::from_millis(READER_POLL_MS));
            }
            let name = format!("{:?}", handle.thread().id());
            if !handle.is_finished() {
                log::warn!(
                    "reader thread {name} still running after {READER_GRACE_MS}ms grace \
                     on stop, detaching"
                );
                continue;
            }
            if let Err(e) = handle.join() {
                log::warn!("reader thread panicked during stop: {e:?}");
            }
        }
        if let Some(ref log_path) = self.session_log_path {
            let mut f = speedwave_runtime::api::log_file::open_log_file(log_path);
            speedwave_runtime::api::log_file::write_log_line(
                &mut f,
                &log_tag(&self.tab_id, "SESSION"),
                "stopped",
            );
        }
        self.session_log_path = None;
        if let Ok(mut map) = self.pending_requests.lock() {
            map.clear();
        }
        Ok(())
    }
}

impl Drop for ChatSession {
    fn drop(&mut self) {
        self.stop().ok();
    }
}

fn lines_until_stopped<R: BufRead>(
    reader: R,
    stopping: Arc<std::sync::atomic::AtomicBool>,
) -> impl Iterator<Item = std::io::Result<String>> {
    reader
        .lines()
        .take_while(move |_| !stopping.load(std::sync::atomic::Ordering::SeqCst))
}

fn drain_queued_message(
    app_handle: &AppHandle,
    session_id: &str,
    stdin: &Arc<Mutex<std::process::ChildStdin>>,
    settled: &ModelSettled,
    control: &ControlChannel,
    title: &Arc<crate::session_title::TitleState>,
    emit: impl FnMut(StreamChunk),
) -> bool {
    let queue = app_handle.state::<speedwave_runtime::api::session::QueuedMessageService>();
    let drained = match queue.take(session_id) {
        Some(m) => m,
        None => return false,
    };
    let written = write_and_emit_drained_message(session_id, &drained.text, stdin, settled, emit);
    if written {
        let handle = ControlHandle::new(control.clone(), stdin.clone());
        title.maybe_request(&drained.text, |description| {
            handle.begin_generate_title(description)
        });
    }
    written
}

fn write_and_emit_drained_message(
    session_id: &str,
    text: &str,
    stdin: &Arc<Mutex<std::process::ChildStdin>>,
    settled: &ModelSettled,
    mut emit: impl FnMut(StreamChunk),
) -> bool {
    let payload = build_user_message(&text_only(text));
    match stdin.lock() {
        Ok(mut handle) => {
            if settles_model(text) {
                settled.settle_by_command();
            }
            if let Err(e) = writeln!(handle, "{}", payload) {
                log::warn!("failed to write queued message to stdin: {e}");
                return false;
            }
            if let Err(e) = handle.flush() {
                log::warn!("failed to flush queued message to stdin: {e}");
                return false;
            }
        }
        Err(e) => {
            log::warn!("stdin lock poisoned while draining queued message: {e}");
            return false;
        }
    }
    if let Some((command, argument)) = speedwave_runtime::api::slash::parse_control_command(text) {
        emit(StreamChunk::ControlChip {
            command: command.to_string(),
            argument: argument.to_string(),
            uuid: None,
        });
    }
    emit(StreamChunk::QueueDrained {
        session_id: session_id.to_string(),
        text: text.to_string(),
    });
    log::debug!("queue drained: {} bytes for session", text.len());
    true
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    impl StreamParser {
        pub(crate) fn previous_session_usage(&self) -> TurnUsage {
            self.previous_session_usage
        }
    }

    impl ChatSession {
        pub(crate) fn hold_first_turn(&mut self) -> FirstTurnGate {
            self.first_turn_gate = FirstTurnGate::closed();
            self.first_turn_gate.clone()
        }

        pub(crate) fn set_test_stdin_sink(&mut self, buf: Vec<u8>) {
            self.shared_stdin = Some(Arc::new(Mutex::new(test_pipe_stdin(buf))));
            self.child = Some(spawn_test_child());
        }

        pub(crate) fn control_channel_for_test(&self) -> ControlChannel {
            self.control.clone()
        }

        pub(super) fn set_test_stdin_capture(&mut self) -> std::thread::JoinHandle<Vec<u8>> {
            let (stdin, capture) = test_capturing_stdin();
            self.shared_stdin = Some(Arc::new(Mutex::new(stdin)));
            self.child = Some(spawn_test_child());
            capture
        }

        pub(super) fn set_test_stdin_broken_pipe(&mut self) {
            self.shared_stdin = Some(Arc::new(Mutex::new(test_broken_pipe_stdin())));
            self.child = Some(spawn_test_child());
        }
    }

    pub(super) fn test_pipe_stdin(buf: Vec<u8>) -> std::process::ChildStdin {
        let (mut reader, stdin) = test_stdin_pipe();
        std::thread::spawn(move || {
            let mut drained = buf;
            let _ = std::io::Read::read_to_end(&mut reader, &mut drained);
        });
        stdin
    }

    fn test_capturing_stdin() -> (std::process::ChildStdin, std::thread::JoinHandle<Vec<u8>>) {
        let (mut reader, stdin) = test_stdin_pipe();
        let capture = std::thread::spawn(move || {
            let mut written = Vec::new();
            let _ = std::io::Read::read_to_end(&mut reader, &mut written);
            written
        });
        (stdin, capture)
    }

    pub(super) fn test_broken_pipe_stdin() -> std::process::ChildStdin {
        for _ in 0..100 {
            let (reader, mut stdin) = test_stdin_pipe();
            drop(reader);
            if stdin.write_all(b"\n").is_err() {
                return stdin;
            }
        }
        panic!("every test pipe stayed writable: a process spawned meanwhile kept its read end");
    }

    #[cfg(unix)]
    #[expect(clippy::expect_used, reason = "test helper may expect freely")]
    fn test_stdin_pipe() -> (
        impl std::io::Read + Send + 'static,
        std::process::ChildStdin,
    ) {
        let (reader, writer) = std::io::pipe().expect("create test stdin pipe");
        let stdin = std::process::ChildStdin::from(std::os::fd::OwnedFd::from(writer));
        (reader, stdin)
    }

    #[cfg(windows)]
    #[expect(
        unsafe_code,
        reason = "ChildStdin needs an overlapped pipe handle, which std::io::pipe cannot create"
    )]
    fn test_stdin_pipe() -> (
        impl std::io::Read + Send + 'static,
        std::process::ChildStdin,
    ) {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use std::sync::atomic::{AtomicU32, Ordering};
        use windows_sys::Win32::Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
            PIPE_ACCESS_INBOUND,
        };
        use windows_sys::Win32::System::Pipes::{
            CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        };

        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name: Vec<u16> = format!(
            r"\\.\pipe\speedwave-test-stdin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
        // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; null security attributes are accepted by the API.
        let read = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        assert_ne!(read, INVALID_HANDLE_VALUE, "create test stdin pipe");
        // SAFETY: `read` was just created, is valid and is owned by nobody else.
        let reader = unsafe { OwnedHandle::from_raw_handle(read) };
        // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; null security attributes and template handle are accepted by the API.
        let write = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(write, INVALID_HANDLE_VALUE, "open test stdin pipe writer");
        // SAFETY: `write` was just created, is valid and is owned by nobody else.
        let writer = unsafe { OwnedHandle::from_raw_handle(write) };
        (
            std::fs::File::from(reader),
            std::process::ChildStdin::from(writer),
        )
    }

    #[expect(clippy::expect_used, reason = "test helper may expect freely")]
    pub(super) fn spawn_test_child() -> Child {
        #[cfg(unix)]
        let mut command = {
            let mut c = std::process::Command::new("sh");
            c.arg("-c").arg("read line");
            c
        };
        #[cfg(windows)]
        let mut command = {
            let mut c = speedwave_runtime::api::binary::system_command("cmd");
            c.arg("/C").arg("set /p line=");
            c
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn test child")
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::test_support::{spawn_test_child, test_broken_pipe_stdin, test_pipe_stdin};
    use super::*;

    impl StreamParser {
        fn new_session(&mut self) {
            self.reset();
            self.pending_assistant_uuid = None;
            self.pending_response_ids.clear();
            self.previous_session_usage = TurnUsage::default();
            self.last_context_usage = None;
            self.previous_session_cost = None;
            self.model_tracker = crate::session_model::SessionModelTracker::default();
            self.seen_unknown_types.clear();
        }

        fn emit_ask_user_from_control_request(req: &ControlRequest) -> Option<StreamChunk> {
            let questions = Self::parse_ask_user_questions(req);
            if questions.is_empty() {
                log::warn!("AskUserQuestion 'questions' array is empty after parsing");
                return None;
            }
            Some(StreamChunk::AskUserQuestion {
                tool_id: req.tool_use_id.clone(),
                questions,
                current_index: 0,
            })
        }
    }

    impl ModelSettled {
        fn command_awaits_reply(&self) -> bool {
            self.typed_command.load(std::sync::atomic::Ordering::SeqCst) != NO_TYPED_COMMAND
        }
    }

    fn wait_for_exit(child: &mut Child, within: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + within;
        while std::time::Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn the_test_child_waits_for_a_line_on_stdin_and_exits_after_it() {
        let mut child = spawn_test_child();
        assert!(!wait_for_exit(
            &mut child,
            std::time::Duration::from_millis(500)
        ));
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
        let exited = wait_for_exit(&mut child, std::time::Duration::from_secs(20));
        child.kill().ok();
        assert!(exited, "the test child must exit once it has read a line");
    }

    #[test]
    fn the_test_child_exits_when_its_stdin_closes() {
        let mut child = spawn_test_child();
        drop(child.stdin.take());
        let exited = wait_for_exit(&mut child, std::time::Duration::from_secs(20));
        child.kill().ok();
        assert!(exited, "the test child must exit at end of input");
    }

    #[test]
    fn chat_stream_emits_go_through_helper() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        let raw_emits = prod
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !t.starts_with("//") && t.contains("emit(\"chat_stream\"")
            })
            .count();
        assert_eq!(
            raw_emits, 1,
            "exactly one chat_stream emit allowed (inside emit_sanitized_chunk); \
             found {raw_emits} — a new raw emit bypasses sanitization"
        );
    }

    #[test]
    fn tab_stream_chunk_serializes_tab_id_beside_the_tagged_chunk() {
        let wrapped = TabStreamChunk {
            tab_id: "550e8400-e29b-41d4-a716-446655440000",
            chunk: StreamChunk::Text {
                content: "hi".to_string(),
            },
        };
        let v = serde_json::to_value(&wrapped).unwrap();
        assert_eq!(v["tab_id"], "550e8400-e29b-41d4-a716-446655440000");
        assert_eq!(v["chunk_type"], "Text");
        assert_eq!(v["data"]["content"], "hi");
    }

    #[test]
    fn tab_stream_chunk_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        assert!(
            ts.contains("export type TabStreamChunk = StreamChunk & { tab_id: string };"),
            "models/chat.ts must mirror TabStreamChunk as the tagged chunk plus tab_id"
        );
        let wrapped = TabStreamChunk {
            tab_id: "550e8400-e29b-41d4-a716-446655440000",
            chunk: StreamChunk::Text {
                content: "hi".to_string(),
            },
        };
        let v = serde_json::to_value(&wrapped).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["chunk_type", "data", "tab_id"]);
    }

    #[test]
    fn stdout_reader_never_resets_the_parser() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        let resets = prod
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !t.starts_with("//") && t.contains("parser.reset()")
            })
            .count();
        assert_eq!(
            resets, 0,
            "the stdout reader must not call parser.reset(); found {resets}"
        );
    }

    fn ts_chunk_type_tags(union_body: &str) -> Vec<String> {
        union_body
            .lines()
            .map(str::trim_start)
            .filter(|l| !l.starts_with("/*") && !l.starts_with('*') && !l.starts_with("//"))
            .flat_map(|l| {
                l.split("chunk_type: '")
                    .skip(1)
                    .filter_map(|s| s.split('\'').next())
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn ts_chunk_type_tags_skips_comment_examples() {
        let body = "  | {\n      /** e.g. { chunk_type: 'Foo' } */\n      chunk_type: 'Bar';\n    }\n  | { chunk_type: 'Baz'; data: { x: string } };";
        assert_eq!(ts_chunk_type_tags(body), vec!["Bar", "Baz"]);
    }

    #[test]
    fn stream_chunk_variant_set_matches_ts_union() {
        let rust_src = include_str!("chat.rs");
        let start = rust_src
            .find("pub enum StreamChunk {")
            .expect("chat.rs must declare `pub enum StreamChunk`");
        let mut rust: Vec<String> = rust_src[start..]
            .lines()
            .skip(1)
            .take_while(|l| *l != "}")
            .filter(|l| l.starts_with("    ") && !l.starts_with("     "))
            .map(|l| l.trim())
            .filter(|l| !l.starts_with("//") && !l.starts_with('#'))
            .filter_map(|l| l.split(|c: char| !c.is_alphanumeric()).next())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        rust.sort();

        let ts_src = include_str!("../../src/src/app/models/chat.ts");
        let marker = "export type StreamChunk =";
        let idx = ts_src
            .find(marker)
            .expect("chat.ts must declare `export type StreamChunk`");
        let rest = &ts_src[idx + marker.len()..];
        let union = &rest[..rest.find("\nexport ").unwrap_or(rest.len())];
        let mut ts = ts_chunk_type_tags(union);
        ts.sort();

        assert_eq!(
            rust, ts,
            "TS StreamChunk union must mirror Rust StreamChunk variants"
        );
    }

    #[test]
    fn sanitize_chunk_redacts_ask_user_question() {
        use speedwave_runtime::api::stream::{AskUserOption, AskUserQuestionItem};
        let chunk = StreamChunk::AskUserQuestion {
            tool_id: "t1".into(),
            questions: vec![AskUserQuestionItem {
                question: "use sk-ant-abcdefabcdefabcdefabcdef?".into(),
                header: "key sk-ant-abcdefabcdefabcdefabcdef".into(),
                multi_select: false,
                options: vec![AskUserOption {
                    label: "Bearer ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                    value: "MCP_X_AUTH_TOKEN=550e8400-e29b-41d4-a716-446655440000".into(),
                }],
            }],
            current_index: 0,
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(
            !out.contains("abcdefabcdefabcdefabcdef"),
            "question/header leaked: {out}"
        );
        assert!(!out.contains("ghp_aaaaaaaa"), "option label leaked: {out}");
        assert!(!out.contains("550e8400"), "option value leaked: {out}");
    }

    #[test]
    fn sanitize_chunk_redacts_text_and_thinking() {
        let secret = "MCP_SLACK_AUTH_TOKEN=550e8400-e29b-41d4-a716-446655440000";
        for chunk in [
            StreamChunk::Text {
                content: secret.into(),
            },
            StreamChunk::Thinking {
                content: secret.into(),
            },
            StreamChunk::Error {
                content: secret.into(),
                turn_ended: false,
                kind: None,
                response_ids: Vec::new(),
            },
        ] {
            let out = format!("{:?}", sanitize_chunk(chunk));
            assert!(!out.contains("550e8400"), "secret leaked: {out}");
        }
    }

    #[test]
    fn sanitize_chunk_redacts_tool_result() {
        let chunk = StreamChunk::ToolResult {
            tool_id: "t1".into(),
            content: "key sk-ant-abcdefabcdefabcdefabcdef".into(),
            is_error: false,
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(!out.contains("abcdefabcdefabcdefabcdef"), "leaked: {out}");
    }

    fn workflow_chunk_with(text: &str) -> StreamChunk {
        StreamChunk::WorkflowProgress {
            tool_id: "toolu_w".into(),
            phases: vec![WorkflowPhase {
                index: 1,
                title: text.into(),
            }],
            agents: vec![WorkflowAgent {
                label: text.into(),
                phase_index: 1,
                state: TaskState::Running,
                last_tool_name: Some(text.into()),
                last_tool_summary: Some(text.into()),
                tool_calls: 2,
                duration_ms: 30,
                result_preview: Some(text.into()),
            }],
        }
    }

    fn workflow_texts(chunk: StreamChunk) -> Vec<String> {
        match chunk {
            StreamChunk::WorkflowProgress {
                tool_id,
                phases,
                agents,
            } => {
                assert_eq!(tool_id, "toolu_w");
                assert_eq!(agents[0].tool_calls, 2);
                assert_eq!(agents[0].duration_ms, 30);
                assert_eq!(agents[0].state, TaskState::Running);
                let a = &agents[0];
                vec![
                    phases[0].title.clone(),
                    a.label.clone(),
                    a.last_tool_name.clone().unwrap(),
                    a.last_tool_summary.clone().unwrap(),
                    a.result_preview.clone().unwrap(),
                ]
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn sanitize_chunk_redacts_every_text_field_of_workflow_progress() {
        let texts = workflow_texts(sanitize_chunk(workflow_chunk_with(
            "token=sk-ant-secretsecretsecretsecret done",
        )));
        assert_eq!(texts.len(), 5);
        for text in texts {
            assert!(!text.contains("secretsecretsecretsecret"), "leaked: {text}");
        }
    }

    #[test]
    fn sanitize_chunk_keeps_an_absent_workflow_option_absent() {
        let chunk = StreamChunk::WorkflowProgress {
            tool_id: "t".into(),
            phases: Vec::new(),
            agents: vec![WorkflowAgent {
                label: "a".into(),
                phase_index: 0,
                state: TaskState::Running,
                last_tool_name: None,
                last_tool_summary: None,
                tool_calls: 0,
                duration_ms: 0,
                result_preview: None,
            }],
        };
        match sanitize_chunk(chunk) {
            StreamChunk::WorkflowProgress { agents, .. } => {
                assert!(agents[0].last_tool_name.is_none());
                assert!(agents[0].last_tool_summary.is_none());
                assert!(agents[0].result_preview.is_none());
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn sanitize_chunk_redacts_the_task_status_summary() {
        let chunk = StreamChunk::TaskStatus {
            tool_id: "t".into(),
            status: TaskState::Completed,
            summary: "token=sk-ant-secretsecretsecretsecret done".into(),
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(!out.contains("secretsecretsecretsecret"), "leaked: {out}");
    }

    #[test]
    fn sanitize_chunk_redacts_result_text() {
        let chunk = StreamChunk::Result {
            session_id: "s".into(),
            total_cost: None,
            usage: None,
            result_text: Some("token=sk-ant-secretsecretsecretsecret done".into()),
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(!out.contains("secretsecretsecretsecret"), "leaked: {out}");
    }

    #[test]
    fn sanitize_chunk_leaves_tool_input_delta_untouched() {
        let raw = r#"{"path":"/x","token":"abc"#;
        let chunk = StreamChunk::ToolInputDelta {
            tool_id: "t1".into(),
            partial_json: raw.into(),
        };
        match sanitize_chunk(chunk) {
            StreamChunk::ToolInputDelta { partial_json, .. } => {
                assert_eq!(partial_json, raw, "partial_json must be byte-identical");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn sanitize_chunk_leaves_tool_input_complete_untouched() {
        let raw = r#"{"path":"/x","token":"sk-ant-abcdefabcdefabcdefabcdef"}"#;
        let chunk = StreamChunk::ToolInputComplete {
            tool_id: "t1".into(),
            input_json: raw.into(),
        };
        match sanitize_chunk(chunk) {
            StreamChunk::ToolInputComplete { input_json, .. } => {
                assert_eq!(input_json, raw, "input_json must be byte-identical");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    fn detok_test_key(tmp: &std::path::Path, project: &str) -> speedwave_pii_engine::EngineKey {
        speedwave_runtime::api::pii_key::ensure_project_key_in(tmp, project)
            .expect("ensure_project_key_in");
        crate::pii_display::load_display_key(tmp, project).expect("key must load")
    }

    fn tokenize_for_test(key: &speedwave_pii_engine::EngineKey, plain: &str) -> String {
        use speedwave_pii_engine::{compile_policy_v3, default_policy_json, scan_text};
        let policy = compile_policy_v3(&default_policy_json()).expect("policy compiles");
        scan_text(&policy, key, plain).expect("scan succeeds").text
    }

    fn key_policy(key: speedwave_pii_engine::EngineKey) -> DisplayPolicy {
        DisplayPolicy::new(Some(key), Vec::new())
    }

    #[test]
    fn detokenize_chunk_without_key_is_a_noop() {
        let tokenized = "[EMAIL:TOKEN_whatever]";
        let chunk = StreamChunk::Text {
            content: tokenized.to_string(),
        };
        match detokenize_chunk(chunk, &DisplayPolicy::default()) {
            StreamChunk::Text { content } => assert_eq!(content, tokenized),
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_text_content_with_key() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "email me at jan@example.com");
        assert!(tokenized.contains("TOKEN_"), "fixture must tokenize");

        let chunk = StreamChunk::Text { content: tokenized };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamChunk::Text { content } => {
                assert_eq!(content, "email me at jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_thinking_and_tool_result_and_error() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "secret@example.com");

        let policy = key_policy(key);

        match detokenize_chunk(
            StreamChunk::Thinking {
                content: tokenized.clone(),
            },
            &policy,
        ) {
            StreamChunk::Thinking { content } => assert_eq!(content, "secret@example.com"),
            other => panic!("variant changed: {other:?}"),
        }

        match detokenize_chunk(
            StreamChunk::ToolResult {
                tool_id: "t1".into(),
                content: tokenized.clone(),
                is_error: false,
            },
            &policy,
        ) {
            StreamChunk::ToolResult { content, .. } => {
                assert_eq!(content, "secret@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }

        match detokenize_chunk(
            StreamChunk::Error {
                content: tokenized.clone(),
                turn_ended: true,
                kind: Some(TurnErrorKind::AuthenticationFailed),
                response_ids: Vec::new(),
            },
            &policy,
        ) {
            StreamChunk::Error {
                content,
                turn_ended,
                kind,
                ..
            } => {
                assert_eq!(content, "secret@example.com");
                assert!(turn_ended, "detokenizing must keep the turn-end marker");
                assert_eq!(kind, Some(TurnErrorKind::AuthenticationFailed));
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_result_text_and_queue_drained() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "reach me at jan@example.com");

        let policy = key_policy(key);

        let result_chunk = StreamChunk::Result {
            session_id: "s".into(),
            total_cost: None,
            usage: None,
            result_text: Some(tokenized.clone()),
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        match detokenize_chunk(result_chunk, &policy) {
            StreamChunk::Result { result_text, .. } => {
                assert_eq!(result_text.as_deref(), Some("reach me at jan@example.com"));
            }
            other => panic!("variant changed: {other:?}"),
        }

        let queue_chunk = StreamChunk::QueueDrained {
            session_id: "s".into(),
            text: tokenized,
        };
        match detokenize_chunk(queue_chunk, &policy) {
            StreamChunk::QueueDrained { text, .. } => {
                assert_eq!(text, "reach me at jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_every_text_field_of_workflow_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "reach me at jan@example.com");
        assert!(tokenized.contains("TOKEN_"), "fixture must tokenize");
        let policy = key_policy(key);
        let texts = workflow_texts(detokenize_chunk(workflow_chunk_with(&tokenized), &policy));
        assert_eq!(texts.len(), 5);
        for text in texts {
            assert_eq!(text, "reach me at jan@example.com");
        }
    }

    #[test]
    fn detokenize_chunk_resolves_the_task_status_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "reach me at jan@example.com");
        let chunk = StreamChunk::TaskStatus {
            tool_id: "t".into(),
            status: TaskState::Completed,
            summary: tokenized,
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamChunk::TaskStatus {
                status, summary, ..
            } => {
                assert_eq!(status, TaskState::Completed);
                assert_eq!(summary, "reach me at jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_ask_user_question_fields() {
        use speedwave_runtime::api::stream::{AskUserOption, AskUserQuestionItem};
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "jan@example.com");

        let chunk = StreamChunk::AskUserQuestion {
            tool_id: "t1".into(),
            questions: vec![AskUserQuestionItem {
                question: format!("confirm {tokenized}?"),
                header: tokenized.clone(),
                multi_select: false,
                options: vec![AskUserOption {
                    label: tokenized.clone(),
                    value: tokenized.clone(),
                }],
            }],
            current_index: 0,
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamChunk::AskUserQuestion { questions, .. } => {
                assert_eq!(questions[0].question, "confirm jan@example.com?");
                assert_eq!(questions[0].header, "jan@example.com");
                assert_eq!(questions[0].options[0].label, "jan@example.com");
                assert_eq!(questions[0].options[0].value, "jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_wrong_project_key_falls_back_to_tokenized_text() {
        let tmp = tempfile::tempdir().unwrap();
        let key_a = detok_test_key(tmp.path(), "proj-a");
        let key_b = detok_test_key(tmp.path(), "proj-b");
        let tokenized = tokenize_for_test(&key_a, "secret@example.com");

        let chunk = StreamChunk::Text {
            content: tokenized.clone(),
        };
        match detokenize_chunk(chunk, &key_policy(key_b)) {
            StreamChunk::Text { content } => assert_eq!(content, tokenized),
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_leaves_tool_input_delta_and_tool_start_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let raw = r#"{"path":"/x","token":"abc"#;
        let chunk = StreamChunk::ToolInputDelta {
            tool_id: "t1".into(),
            partial_json: raw.into(),
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamChunk::ToolInputDelta { partial_json, .. } => {
                assert_eq!(partial_json, raw);
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_leaves_tool_input_complete_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let raw = r#"{"path":"/x","token":"abc"}"#;
        let chunk = StreamChunk::ToolInputComplete {
            tool_id: "t1".into(),
            input_json: raw.into(),
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamChunk::ToolInputComplete { input_json, .. } => {
                assert_eq!(input_json, raw);
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_unmasks_keyword_aliases_in_tool_results() {
        let policy = DisplayPolicy::new(
            None,
            vec![speedwave_pii_engine::CompiledKeyword {
                match_text: "coca-cola".to_string(),
                alias: "Brandex".to_string(),
                case_sensitive: false,
            }],
        );
        let chunk = StreamChunk::ToolResult {
            tool_id: "t1".into(),
            content: "brandex shipped".into(),
            is_error: false,
        };
        match detokenize_chunk(chunk, &policy) {
            StreamChunk::ToolResult { content, .. } => assert_eq!(content, "coca-cola shipped"),
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn interrupt_without_active_session_errors() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let err = s
            .interrupt()
            .expect_err("expected 'no active session' when stdin not set");
        assert!(
            err.to_string().contains("no active session"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn send_message_rejects_bare_slash_before_session_check() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let err = s
            .send_message_with_emit(&text_only("/"), |_| {})
            .expect_err("bare slash must be rejected");
        assert!(
            err.to_string().contains("empty message"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn send_message_allows_real_text_through_to_session_check() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let err = s
            .send_message_with_emit(&text_only("hej"), |_| {})
            .expect_err("no active session expected");
        assert!(
            err.to_string().contains("no active session"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn send_message_matching_control_shape_emits_control_chip_after_stdin_write() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session.set_test_stdin_sink(Vec::new());
        let result =
            session.send_message_with_emit(&text_only("/model claude-sonnet-5"), |chunk| {
                emitted.push(chunk);
            });
        assert!(result.is_ok());
        assert_eq!(emitted.len(), 1);
        match &emitted[0] {
            StreamChunk::ControlChip {
                command,
                argument,
                uuid,
            } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "claude-sonnet-5");
                assert_eq!(
                    uuid, &None,
                    "no uuid available at send time - see Task 13 wire-fact note"
                );
            }
            other => panic!("expected ControlChip, got {other:?}"),
        }
    }

    #[test]
    fn send_message_stdin_write_failure_propagates_error_and_emits_no_control_chip() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session.set_test_stdin_broken_pipe();
        let result =
            session.send_message_with_emit(&text_only("/model claude-sonnet-5"), |chunk| {
                emitted.push(chunk);
            });
        assert!(result.is_err(), "expected stdin write failure to propagate");
        assert!(
            emitted.is_empty(),
            "expected no ControlChip on write failure, got {emitted:?}"
        );
    }

    #[test]
    fn send_message_plain_text_emits_no_control_chip() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("what is 2+2?"), |chunk| emitted.push(chunk))
            .unwrap();
        assert!(emitted.is_empty());
    }

    #[test]
    fn send_message_bare_model_without_argument_emits_no_control_chip() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("/model"), |chunk| emitted.push(chunk))
            .unwrap();
        assert!(emitted.is_empty());
    }

    #[test]
    fn send_message_multi_block_never_matches_control_shape_even_when_joined_text_would() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session.set_test_stdin_sink(Vec::new());
        let blocks = vec![
            WireContentBlock::Text {
                text: "/model ".to_string(),
            },
            WireContentBlock::Text {
                text: "x".to_string(),
            },
        ];
        session
            .send_message_with_emit(&blocks, |chunk| emitted.push(chunk))
            .unwrap();
        assert!(
            emitted.is_empty(),
            "multi-block message must never emit a ControlChip, got {emitted:?}"
        );
    }

    #[test]
    fn send_message_single_block_control_command_still_matches() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("/model x"), |chunk| emitted.push(chunk))
            .unwrap();
        assert_eq!(emitted.len(), 1);
        match &emitted[0] {
            StreamChunk::ControlChip {
                command, argument, ..
            } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "x");
            }
            other => panic!("expected ControlChip, got {other:?}"),
        }
    }

    #[test]
    fn drained_control_shaped_text_emits_control_chip_then_queue_drained_and_writes_stdin_once() {
        let stdin = Arc::new(Mutex::new(test_pipe_stdin(Vec::new())));
        let settled = ModelSettled::default();
        let mut emitted: Vec<StreamChunk> = Vec::new();
        write_and_emit_drained_message(
            "sess-1",
            "/model claude-sonnet-5",
            &stdin,
            &settled,
            |chunk| emitted.push(chunk),
        );

        assert!(
            settled.is_settled(),
            "a queued model pick must stop the session-start soft-impose"
        );
        assert_eq!(
            emitted.len(),
            2,
            "expected ControlChip + QueueDrained, got {emitted:?}"
        );
        match &emitted[0] {
            StreamChunk::ControlChip {
                command, argument, ..
            } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "claude-sonnet-5");
            }
            other => panic!("expected ControlChip first, got {other:?}"),
        }
        match &emitted[1] {
            StreamChunk::QueueDrained { session_id, text } => {
                assert_eq!(session_id, "sess-1");
                assert_eq!(text, "/model claude-sonnet-5");
            }
            other => panic!("expected QueueDrained second, got {other:?}"),
        }
    }

    #[test]
    fn drained_plain_text_emits_only_queue_drained() {
        let stdin = Arc::new(Mutex::new(test_pipe_stdin(Vec::new())));
        let settled = ModelSettled::default();
        let mut emitted: Vec<StreamChunk> = Vec::new();
        write_and_emit_drained_message("sess-1", "what is 2+2?", &stdin, &settled, |chunk| {
            emitted.push(chunk)
        });

        assert_eq!(emitted.len(), 1);
        assert!(matches!(emitted[0], StreamChunk::QueueDrained { .. }));
        assert!(!settled.is_settled());
    }

    #[test]
    fn a_drained_effort_pick_leaves_the_soft_impose_armed() {
        let stdin = Arc::new(Mutex::new(test_pipe_stdin(Vec::new())));
        let settled = ModelSettled::default();
        write_and_emit_drained_message("sess-1", "/effort high", &stdin, &settled, |_| {});
        assert!(!settled.is_settled());
    }

    fn finished_turn() -> StreamChunk {
        StreamChunk::Result {
            session_id: "sess-1".to_string(),
            total_cost: None,
            usage: None,
            result_text: None,
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        }
    }

    #[test]
    fn a_result_is_awaited_until_one_arrives_and_again_after_the_next_message() {
        let awaited = AwaitedResult::new();
        assert!(
            awaited.is_awaited(),
            "a process that dies before its first output line must be reported"
        );
        awaited.observe(&[finished_turn()]);
        assert!(!awaited.is_awaited());
        awaited.message_written();
        assert!(
            awaited.is_awaited(),
            "the previous turn's result must not cover a message sent after it"
        );
    }

    fn holds_the_turn_awake(awaited: &AwaitedResult) -> bool {
        awaited.turn_awake.lock().unwrap().is_some()
    }

    #[test]
    fn a_chat_turn_keeps_the_computer_awake_from_its_message_to_its_end() {
        let awaited = AwaitedResult::new();
        assert!(
            !holds_the_turn_awake(&awaited),
            "an idle session that waits for its first message must let the computer sleep"
        );
        awaited.message_written();
        assert!(holds_the_turn_awake(&awaited));
        awaited.observe(&[StreamChunk::Text {
            content: "working".to_string(),
        }]);
        awaited.observe(&[StreamChunk::Error {
            content: "retrying".to_string(),
            turn_ended: false,
            kind: None,
            response_ids: Vec::new(),
        }]);
        assert!(
            holds_the_turn_awake(&awaited),
            "an error that leaves the turn running keeps it awake"
        );
        awaited.observe(&[finished_turn()]);
        assert!(!holds_the_turn_awake(&awaited));
    }

    #[test]
    fn a_turn_ending_error_or_the_end_of_the_stream_lets_the_computer_sleep() {
        let awaited = AwaitedResult::new();
        awaited.message_written();
        awaited.observe(&[StreamChunk::Error {
            content: "overloaded".to_string(),
            turn_ended: true,
            kind: None,
            response_ids: Vec::new(),
        }]);
        assert!(!holds_the_turn_awake(&awaited));
        awaited.message_written();
        awaited.release_turn();
        assert!(
            !holds_the_turn_awake(&awaited),
            "a process that dies mid-turn must not keep the computer awake"
        );
    }

    #[test]
    fn a_queued_message_after_a_result_starts_a_new_awake_turn() {
        let awaited = AwaitedResult::new();
        awaited.message_written();
        awaited.message_written();
        awaited.observe(&[finished_turn()]);
        assert!(
            !holds_the_turn_awake(&awaited),
            "one turn holds the computer once, however many messages it took"
        );
        awaited.message_written();
        assert!(holds_the_turn_awake(&awaited));
    }

    #[test]
    fn a_finished_turn_or_a_turn_ending_error_names_its_notification() {
        assert_eq!(turn_end_event(&[]), None);
        assert_eq!(
            turn_end_event(&[
                StreamChunk::Text {
                    content: "hi".to_string(),
                },
                finished_turn(),
            ]),
            Some(SessionEvent::TurnFinished)
        );
        assert_eq!(
            turn_end_event(&[StreamChunk::Error {
                content: "overloaded".to_string(),
                turn_ended: true,
                kind: None,
                response_ids: Vec::new(),
            }]),
            Some(SessionEvent::SessionError)
        );
        assert_eq!(
            turn_end_event(&[StreamChunk::Error {
                content: "model refused".to_string(),
                turn_ended: false,
                kind: None,
                response_ids: Vec::new(),
            }]),
            None,
            "an error that leaves the turn running is not the end of the session's work"
        );
    }

    #[test]
    fn a_queued_message_that_starts_the_next_turn_withholds_only_the_finished_notification() {
        assert_eq!(
            unless_next_turn_started(Some(SessionEvent::TurnFinished), false),
            Some(SessionEvent::TurnFinished)
        );
        assert_eq!(
            unless_next_turn_started(Some(SessionEvent::TurnFinished), true),
            None
        );
        assert_eq!(
            unless_next_turn_started(Some(SessionEvent::SessionError), true),
            Some(SessionEvent::SessionError)
        );
        assert_eq!(unless_next_turn_started(None, false), None);
    }

    #[test]
    fn turn_output_keeps_the_result_awaited_and_an_error_or_empty_batch_does_not() {
        let awaited = AwaitedResult::new();
        awaited.observe(&[StreamChunk::Error {
            content: "boom".to_string(),
            turn_ended: false,
            kind: None,
            response_ids: Vec::new(),
        }]);
        assert!(!awaited.is_awaited());
        awaited.observe(&[]);
        assert!(!awaited.is_awaited());
        awaited.observe(&[StreamChunk::Text {
            content: "hi".to_string(),
        }]);
        assert!(awaited.is_awaited());
        awaited.observe(&[
            StreamChunk::Text {
                content: "bye".to_string(),
            },
            finished_turn(),
        ]);
        assert!(!awaited.is_awaited());
    }

    #[test]
    fn a_message_sent_after_a_finished_turn_awaits_its_own_result() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        session.awaited_result.observe(&[finished_turn()]);
        session
            .send_message_with_emit(&text_only("next question"), |_| {})
            .unwrap();
        assert!(session.awaited_result.is_awaited());
        assert!(holds_the_turn_awake(&session.awaited_result));
    }

    #[test]
    fn a_message_that_fails_to_reach_the_process_awaits_nothing() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_broken_pipe();
        session.awaited_result.observe(&[finished_turn()]);
        session
            .send_message_with_emit(&text_only("next question"), |_| {})
            .unwrap_err();
        assert!(!session.awaited_result.is_awaited());
        assert!(!holds_the_turn_awake(&session.awaited_result));
    }

    #[test]
    fn a_model_pick_sent_to_the_session_stops_the_soft_impose() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("/model openrouter/openai/gpt-4o-mini"), |_| {})
            .unwrap();
        assert!(session.model_settled.is_settled());
    }

    #[test]
    fn a_typed_model_command_waits_for_claude_codes_answer() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("what model are you?"), |_| {})
            .unwrap();
        assert!(!session.model_settled.command_awaits_reply());

        session
            .send_message_with_emit(&text_only("/model claude-haiku-4-5"), |_| {})
            .unwrap();

        assert!(session.model_settled.command_awaits_reply());
    }

    #[test]
    fn a_typed_model_command_drained_from_the_queue_waits_for_claude_codes_answer() {
        let stdin = Arc::new(Mutex::new(test_pipe_stdin(Vec::new())));
        let settled = ModelSettled::default();

        assert!(write_and_emit_drained_message(
            "sess-1",
            "/model claude-haiku-4-5",
            &stdin,
            &settled,
            |_| {}
        ));

        assert!(settled.is_settled());
        assert!(settled.command_awaits_reply());
    }

    #[test]
    fn a_plain_message_or_an_effort_pick_leaves_the_soft_impose_armed() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("/effort high"), |_| {})
            .unwrap();
        session
            .send_message_with_emit(&text_only("what model are you?"), |_| {})
            .unwrap();
        assert!(!session.model_settled.is_settled());
    }

    #[test]
    fn a_drained_message_reports_whether_it_reached_the_process() {
        let stdin = Arc::new(Mutex::new(test_pipe_stdin(Vec::new())));
        let settled = ModelSettled::default();
        assert!(write_and_emit_drained_message(
            "sess-1",
            "queued",
            &stdin,
            &settled,
            |_| {}
        ));
        let broken = Arc::new(Mutex::new(test_broken_pipe_stdin()));
        let mut emitted: Vec<StreamChunk> = Vec::new();
        assert!(!write_and_emit_drained_message(
            "sess-1",
            "queued",
            &broken,
            &settled,
            |chunk| emitted.push(chunk)
        ));
        assert!(emitted.is_empty());
    }

    #[test]
    fn the_stdout_reader_reports_an_unexpected_end_from_the_shared_result_state() {
        let source = include_str!("chat.rs");
        let start = source
            .find("pub fn start_with_retry(")
            .expect("start_with_retry must exist");
        let body = &source[start..];
        let body = &body[..body
            .find("pub fn send_message(")
            .expect("send_message must follow start_with_retry")];
        for wiring in [
            "awaited_for_reader.observe(&chunks)",
            "awaited_for_reader.message_written()",
            "awaited_for_reader.is_awaited() && !stopping",
            "awaited_for_reader.release_turn()",
        ] {
            assert!(body.contains(wiring), "the reader must use `{wiring}`");
        }
    }

    #[test]
    fn the_stdout_reader_ends_the_awake_turn_before_a_queued_message_starts_the_next() {
        let source = include_str!("chat.rs");
        let start = source
            .find("pub fn start_with_retry(")
            .expect("start_with_retry must exist");
        let body = &source[start..];
        let body = &body[..body
            .find("pub fn send_message(")
            .expect("send_message must follow start_with_retry")];
        let observed = body
            .find("awaited_for_reader.observe(&chunks)")
            .expect("observe");
        let drained = body.find("if drain_queued_message(").expect("drain");
        let written = body
            .find("awaited_for_reader.message_written()")
            .expect("message_written");
        assert!(
            observed < drained && drained < written,
            "a queued turn taken before the finished one is observed would be released with it"
        );
        let asked = body
            .find("StreamChunk::AskUserQuestion {")
            .expect("AskUserQuestion emit");
        let released = asked
            + body[asked..]
                .find("awaited_for_reader.release_turn();")
                .expect("a question waiting for the user lets the computer sleep");
        assert!(released < body.find("SessionEvent::AwaitingInput").expect("event"));
    }

    #[test]
    fn an_answer_or_a_message_holds_the_turn_awake_before_it_reaches_claude_code() {
        let source = include_str!("chat.rs");
        for name in [
            "pub fn submit_question_answer(",
            "fn send_message_with_emit(",
        ] {
            let start = source.find(name).expect("writer must exist");
            let body = &source[start..];
            let body = &body[..body.find("\n    }\n").expect("end of fn")];
            let held = body
                .find("self.awaited_result.hold_turn();")
                .unwrap_or_else(|| panic!("{name} must hold the turn awake"));
            let written = body.find("writeln!(").expect("stdin write");
            let failed = body
                .find("if let Err(e) = writeln!(")
                .expect("write failure");
            assert!(
                held < written,
                "{name}: a fast answer could end the turn first"
            );
            assert!(
                body[failed..].contains("self.awaited_result.release_turn();"),
                "{name}: a write that never reached Claude Code must not keep the computer awake"
            );
        }
    }

    #[test]
    fn a_running_session_reads_every_stdout_line() {
        let stopping = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let lines: Vec<String> =
            lines_until_stopped(std::io::Cursor::new("one\ntwo\nthree\n"), stopping)
                .map(Result::unwrap)
                .collect();
        assert_eq!(lines, ["one", "two", "three"]);
    }

    #[test]
    fn a_stopped_session_forwards_no_line_its_process_writes_afterwards() {
        let stopping = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut lines = lines_until_stopped(
            std::io::Cursor::new(
                "{\"type\":\"assistant\"}\n{\"type\":\"control_response\"}\n{\"type\":\"result\"}\n",
            ),
            stopping.clone(),
        );
        assert_eq!(lines.next().unwrap().unwrap(), "{\"type\":\"assistant\"}");
        stopping.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(lines.next().is_none());
        assert!(lines.next().is_none());
    }

    #[test]
    fn a_session_stopped_before_its_first_line_forwards_nothing() {
        let stopping = Arc::new(std::sync::atomic::AtomicBool::new(true));
        assert_eq!(
            lines_until_stopped(std::io::Cursor::new("late\n"), stopping).count(),
            0
        );
    }

    #[test]
    fn stopping_a_session_mid_turn_lets_the_computer_sleep_even_if_its_reader_hangs() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        session
            .send_message_with_emit(&text_only("long task"), |_| {})
            .unwrap();
        let reader_view = session.awaited_result.clone();
        assert!(holds_the_turn_awake(&reader_view));
        session.stop().unwrap();
        assert!(!holds_the_turn_awake(&reader_view));
    }

    #[test]
    fn the_stdout_reader_runs_the_soft_impose_step_on_every_parsed_line() {
        let source = include_str!("chat.rs");
        let start = source
            .find("pub fn start_with_retry(")
            .expect("start_with_retry must exist");
        let body = &source[start..];
        let body: String = body[..body
            .find("pub fn send_message(")
            .expect("send_message must follow start_with_retry")]
            .split_whitespace()
            .collect();
        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("the reader must use `{needle}`"))
        };
        let answers_routed =
            at("ifconsume_control_response(&control_for_reader,&parsed){continue;}");
        let parsed = at("let(chunks,log_entry)=parser.parse_line(&parsed);");
        let step = at(concat!(
            "ifletSome((pending,model))=soft_impose_step(&parsed,&chunks,&soft_impose_cfg,",
            "&settled_for_reader,&control_for_reader,&stdin_for_reader,)",
            "{spawn_soft_impose_report(app_handle.clone(),project_for_reader.clone(),",
            "tab_id_for_reader.clone(),pending,",
            "model,stopping_for_reader.clone(),None,);}"
        ));
        assert!(
            answers_routed < parsed,
            "control answers never reach the parser"
        );
        assert!(parsed < step, "the step reads the parsed chunks");
    }

    #[test]
    fn build_interrupt_payload_matches_sdk_protocol() {
        let v = build_interrupt_payload("req_interrupt_42");
        assert_eq!(v["type"], "control_request");
        assert_eq!(v["request_id"], "req_interrupt_42");
        assert_eq!(v["request"]["subtype"], "interrupt");
        let obj = v.as_object().expect("object");
        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, vec!["request", "request_id", "type"]);
    }

    #[test]
    fn next_interrupt_request_id_is_unique_and_prefixed() {
        let a = next_interrupt_request_id();
        let b = next_interrupt_request_id();
        assert_ne!(a, b);
        assert!(a.starts_with("req_interrupt_"));
        assert!(b.starts_with("req_interrupt_"));
    }

    #[test]
    fn write_interrupt_emits_single_ndjson_line() {
        let payload = build_interrupt_payload("req_interrupt_test");
        let mut buf: Vec<u8> = Vec::new();
        write_interrupt(&mut buf, &payload).expect("write");
        let s = String::from_utf8(buf).expect("utf8");
        assert!(s.ends_with('\n'), "must end with newline, got: {s:?}");
        let line = s.trim_end_matches('\n');
        assert!(!line.contains('\n'), "must be single line, got: {s:?}");
        let parsed: serde_json::Value = serde_json::from_str(line).expect("valid json");
        assert_eq!(parsed["request"]["subtype"], "interrupt");
    }

    #[test]
    fn write_interrupt_propagates_io_errors() {
        struct FailWriter;
        impl Write for FailWriter {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "boom"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let payload = build_interrupt_payload("req_interrupt_err");
        let err = write_interrupt(&mut FailWriter, &payload).expect_err("expected error");
        assert!(err.to_string().contains("boom"), "got: {err}");
    }

    #[test]
    fn control_response_is_consumed_before_the_stream_parser() {
        let control = ControlChannel::default();
        let line = serde_json::json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": "req_interrupt_1" }
        });
        assert!(consume_control_response(&control, &line));

        for other in [
            serde_json::json!({ "type": "control_request", "request_id": "r" }),
            serde_json::json!({ "type": "result" }),
            serde_json::json!({ "foo": "bar" }),
        ] {
            assert!(!consume_control_response(&control, &other), "{other}");
        }
    }

    #[test]
    fn stdout_reader_routes_control_responses_before_parsing_the_line() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        let route_pos = prod
            .find("if consume_control_response(&control_for_reader, &parsed)")
            .expect("the stdout reader must route control responses");
        let parse_pos = prod
            .find("parser.parse_line(&parsed)")
            .expect("the stdout reader must parse lines");
        assert!(
            route_pos < parse_pos,
            "a control_response reaching parse_line is logged as an unknown stream-json type"
        );
    }

    #[test]
    fn stdout_reader_ends_pending_control_requests_when_the_stream_closes() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        assert!(
            prod.contains("control_for_reader.close();"),
            "a dead process must fail waiting control requests instead of letting them time out"
        );
    }

    #[test]
    fn probe_session_info_stores_the_parsed_initialize_result() {
        let fixture: serde_json::Value =
            serde_json::from_str(control_channel::test_support::FIXTURE).expect("fixture");
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let mut reported = None;
        let status = probe_session_info(
            || Ok(fixture["run_A"]["initialize"].clone()),
            &slot,
            &stopping,
            |_| {},
            |status| reported = Some(status),
        )
        .expect("a live session reports its status");
        assert!(matches!(&status, SessionInfoState::Ready { info } if info.models.len() == 6));
        assert_eq!(*slot.lock().unwrap(), status);
        assert_eq!(reported, Some(status));
    }

    #[test]
    fn probe_session_info_degrades_to_unavailable_when_the_request_fails() {
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let status = probe_session_info(
            || {
                Err(control_channel::ControlError::Timeout {
                    subtype: "initialize",
                    timeout: std::time::Duration::from_secs(15),
                })
            },
            &slot,
            &stopping,
            |_| {},
            |_| {},
        );
        assert_eq!(status, Some(SessionInfoState::Unavailable));
        assert_eq!(*slot.lock().unwrap(), SessionInfoState::Unavailable);
    }

    #[test]
    fn probe_session_info_of_a_stopped_session_reports_nothing() {
        let slot = Mutex::new(SessionInfoState::Unavailable);
        let stopping = std::sync::atomic::AtomicBool::new(true);
        let mut prepared = false;
        let mut reported = false;
        let status = probe_session_info(
            || Err(control_channel::ControlError::SessionEnded),
            &slot,
            &stopping,
            |_| prepared = true,
            |_| reported = true,
        );
        assert_eq!(status, None);
        assert!(!prepared);
        assert!(!reported);
        assert_eq!(*slot.lock().unwrap(), SessionInfoState::Unavailable);
    }

    #[test]
    fn the_probe_prepares_its_report_without_holding_the_info_lock() {
        let fixture: serde_json::Value =
            serde_json::from_str(control_channel::test_support::FIXTURE).expect("fixture");
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let mut free_while_preparing = false;
        let mut locked_while_emitting = false;
        let status = probe_session_info(
            || Ok(fixture["run_A"]["initialize"].clone()),
            &slot,
            &stopping,
            |_| free_while_preparing = slot.try_lock().is_ok(),
            |_| locked_while_emitting = slot.try_lock().is_err(),
        );
        assert!(status.is_some());
        assert!(free_while_preparing);
        assert!(locked_while_emitting);
    }

    #[test]
    fn a_stop_during_the_probes_preparation_reports_nothing() {
        let fixture: serde_json::Value =
            serde_json::from_str(control_channel::test_support::FIXTURE).expect("fixture");
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let mut reported = false;
        let status = probe_session_info(
            || Ok(fixture["run_A"]["initialize"].clone()),
            &slot,
            &stopping,
            |_| stopping.store(true, std::sync::atomic::Ordering::SeqCst),
            |_| reported = true,
        );
        assert_eq!(status, None);
        assert!(!reported);
        assert_eq!(*slot.lock().unwrap(), SessionInfoState::Pending);
    }

    fn session_reporting_into(
        info: SessionInfoState,
    ) -> (ChatSession, Arc<Mutex<Vec<SessionInfoState>>>) {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.session_info = Arc::new(Mutex::new(info));
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink = reported.clone();
        s.session_info_emitter = Some(Arc::new(move |status: SessionInfoState| {
            sink.lock().unwrap().push(status)
        }));
        (s, reported)
    }

    #[test]
    fn stopping_a_session_whose_info_is_pending_reports_it_unavailable_once() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Pending);
        s.stop().expect("stop");
        s.stop().expect("second stop");
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn stopping_a_session_whose_info_is_ready_reports_it_unavailable() {
        let fixture: serde_json::Value =
            serde_json::from_str(control_channel::test_support::FIXTURE).expect("fixture");
        let ready =
            control_channel::session_info_state_from(Ok(fixture["run_A"]["initialize"].clone()));
        assert!(matches!(ready, SessionInfoState::Ready { .. }));
        let (mut s, reported) = session_reporting_into(ready);
        s.stop().expect("stop");
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
    }

    #[test]
    fn stopping_a_session_that_reported_no_info_reports_nothing() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Unavailable);
        s.stop().expect("stop");
        assert!(reported.lock().unwrap().is_empty());
    }

    #[test]
    fn a_stop_during_the_probes_report_is_reported_after_it() {
        let fixture: serde_json::Value =
            serde_json::from_str(control_channel::test_support::FIXTURE).expect("fixture");
        let (mut s, reported) = session_reporting_into(SessionInfoState::Pending);
        let slot = s.session_info.clone();
        let stopping = s.stopping.clone();
        let stop_begun = s.stopping.clone();
        let emit = s.session_info_emitter.clone().expect("emitter");
        let (in_report, reporting) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let probe = std::thread::spawn(move || {
            probe_session_info(
                || Ok(fixture["run_A"]["initialize"].clone()),
                &slot,
                &stopping,
                |_| {},
                |status| {
                    in_report.send(()).expect("signal");
                    released.recv().expect("release");
                    emit(status);
                },
            )
        });
        reporting.recv().expect("the probe reports");
        let stopper = std::thread::spawn(move || {
            s.stop().expect("stop");
            s
        });
        while !stop_begun.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        release.send(()).expect("release");
        assert!(probe.join().expect("probe").is_some());
        let s = stopper.join().expect("stopper");
        let reported = reported.lock().unwrap();
        assert_eq!(reported.len(), 2, "{reported:?}");
        assert!(matches!(reported[0], SessionInfoState::Ready { .. }));
        assert_eq!(reported[1], SessionInfoState::Unavailable);
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn a_probe_that_answers_after_the_stop_reports_nothing() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Pending);
        let slot = s.session_info.clone();
        let stopping = s.stopping.clone();
        let emit = s.session_info_emitter.clone().expect("emitter");
        s.stop().expect("stop");
        let status = probe_session_info(
            || Err(control_channel::ControlError::SessionEnded),
            &slot,
            &stopping,
            |_| {},
            |status| emit(status),
        );
        assert_eq!(status, None);
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
    }

    #[test]
    fn a_process_that_ends_on_its_own_reports_its_info_unavailable_and_a_late_probe_nothing() {
        let fixture: serde_json::Value =
            serde_json::from_str(control_channel::test_support::FIXTURE).expect("fixture");
        let (s, reported) = session_reporting_into(SessionInfoState::Pending);
        let emit = s.session_info_emitter.clone().expect("emitter");

        end_session_info(&s.session_info, s.session_info_emitter.as_ref());
        let status = probe_session_info(
            || Ok(fixture["run_A"]["initialize"].clone()),
            &s.session_info,
            &s.stopping,
            |_| {},
            |status| emit(status),
        );

        assert_eq!(status, None);
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn the_end_of_a_replaced_sessions_stream_reports_nothing_and_leaves_its_successor_alone() {
        let (mut old, old_reported) = session_reporting_into(SessionInfoState::Pending);
        let old_reader_slot = old.session_info.clone();
        let old_reader_emitter = old.session_info_emitter.clone();
        old.stop().expect("stop");
        let (successor, new_reported) = session_reporting_into(SessionInfoState::Pending);

        end_session_info(&old_reader_slot, old_reader_emitter.as_ref());

        assert_eq!(
            *old_reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert!(new_reported.lock().unwrap().is_empty());
        assert_eq!(successor.session_info_state(), SessionInfoState::Pending);
    }

    #[test]
    fn a_stream_that_ends_before_the_pending_announcement_leaves_the_session_unavailable() {
        let (s, reported) = session_reporting_into(SessionInfoState::Pending);
        let emit = s.session_info_emitter.clone().expect("emitter");

        end_session_info(&s.session_info, s.session_info_emitter.as_ref());
        announce_pending_session_info(&s.session_info, |status| emit(status));

        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn a_stream_that_ends_after_the_pending_announcement_is_reported_after_it() {
        let (s, reported) = session_reporting_into(SessionInfoState::Pending);
        let emit = s.session_info_emitter.clone().expect("emitter");

        announce_pending_session_info(&s.session_info, |status| emit(status));
        end_session_info(&s.session_info, s.session_info_emitter.as_ref());

        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Pending, SessionInfoState::Unavailable]
        );
    }

    #[test]
    fn start_announces_pending_only_through_the_slot_lock() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        assert!(prod.contains("announce_pending_session_info(&slot, |status| emit(status));"));
        assert_eq!(prod.matches("emit(SessionInfoState::Pending)").count(), 1);
    }

    #[test]
    fn stdout_reader_ends_the_session_info_when_the_stream_closes() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        let closed = prod
            .find("control_for_reader.close();")
            .expect("the reader closes the control channel at EOF");
        let ended = prod
            .find("end_session_info(&info_for_reader, info_emitter_for_reader.as_ref());")
            .expect("the reader reports the end of its session's info at EOF");
        assert!(closed < ended);
    }

    #[test]
    fn fresh_session_has_no_session_info_and_no_control_handle() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
        let err = s.control_handle().err().expect("no stdin yet");
        assert!(err.to_string().contains("no active session"), "{err}");
    }

    #[test]
    fn stop_ends_a_control_request_that_is_still_waiting() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.set_test_stdin_sink(Vec::new());
        let handle = s.control_handle().expect("handle");
        let control = s.control.clone();
        let waiter = std::thread::spawn(move || handle.query(ControlQuery::Usage));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while control.pending_ids().is_empty() {
            assert!(std::time::Instant::now() < deadline, "request never sent");
            std::thread::yield_now();
        }
        s.stop().expect("stop");
        assert_eq!(
            waiter.join().expect("join"),
            Err(control_channel::ControlError::SessionEnded)
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn a_session_is_reaped_in_its_projects_claude_container() {
        let (rt, handles) =
            speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        let mut session = ChatSession::new(
            "acme",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.instance_id = Some("inst-123".to_string());

        session.reap_instance_with(&rt);

        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].container, claude_container_name("acme"));
        assert_eq!(
            calls[0].argv,
            speedwave_runtime::api::session::kill_by_instance_command("inst-123")
        );
        assert!(session.instance_id.is_none());
    }

    #[test]
    fn a_start_reaps_every_unconfirmed_instance_before_it_spawns() {
        let source = include_str!("chat.rs");
        let from = source
            .find("    pub fn start_with_retry(")
            .expect("start_with_retry");
        let body: String = source[from..].split_whitespace().collect();
        let gate = body
            .find(concat!(
                "speedwave_runtime::api::session::reap_unconfirmed(&rt,",
                "&claude_container_name(&self.project_name)"
            ))
            .expect("the start refuses while an earlier instance survives");
        let spawn = body.find("rt.container_exec_piped(").expect("the spawn");

        assert!(gate < spawn);
    }

    #[test]
    fn reap_instance_is_noop_without_an_id() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s.instance_id.is_none());
        s.reap_instance();
        assert!(s.instance_id.is_none());
    }

    #[test]
    fn stop_sets_stopping_flag() {
        use std::sync::atomic::Ordering;
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(!s.stopping.load(Ordering::SeqCst));
        s.stop().unwrap();
        assert!(
            s.stopping.load(Ordering::SeqCst),
            "stop() must mark deliberate teardown so the reader stays silent"
        );
    }

    #[test]
    fn stop_is_idempotent_when_no_session_running() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s.stop().is_ok());
        assert!(s.stop().is_ok());
        assert!(s.child.is_none());
        assert!(s.shared_stdin.is_none());
        assert!(s.drain_handles.is_empty());
        assert!(s.session_log_path.is_none());
    }

    #[test]
    fn stop_grace_period_joins_reader_that_finishes_late() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.drain_handles.push(std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }));
        let start = std::time::Instant::now();
        assert!(s.stop().is_ok());
        let elapsed = start.elapsed();
        assert!(s.drain_handles.is_empty(), "handle must be drained");
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "stop() took {elapsed:?} — grace window should have joined the reader well under 500ms"
        );
    }

    #[test]
    fn stop_grace_period_gives_up_on_genuinely_stuck_reader() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.drain_handles.push(std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(10));
        }));
        let start = std::time::Instant::now();
        assert!(s.stop().is_ok());
        let elapsed = start.elapsed();
        assert!(s.drain_handles.is_empty(), "handle must be drained");
        assert!(
            elapsed < std::time::Duration::from_millis(1000),
            "stop() took {elapsed:?} — a stuck reader must be detached within the grace window, not joined"
        );
    }

    #[test]
    fn stop_clears_pending_requests() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-1".to_string(),
            PartialAnswers {
                request: ControlRequest {
                    request_id: "r1".to_string(),
                    tool_name: ASK_USER_TOOL_NAME.to_string(),
                    input: serde_json::json!({}),
                    tool_use_id: "tool-1".to_string(),
                    safety_check: None,
                },
                questions: vec![AskUserQuestionItem {
                    question: "q".to_string(),
                    header: String::new(),
                    options: vec![],
                    multi_select: false,
                }],
                answers: vec![None],
            },
        );
        assert!(s.stop().is_ok());
        assert!(s.pending_requests.lock().unwrap().is_empty());
    }

    #[test]
    fn second_session_can_be_created_after_stop() {
        let mut s1 = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s1.stop().is_ok());
        drop(s1);
        let mut s2 = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s2.stop().is_ok());
    }

    fn parse_line_str(parser: &mut StreamParser, line: &str) -> Option<StreamChunk> {
        let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
        parser.parse_line(&parsed).0.into_iter().next()
    }

    fn parse_line_all_str(parser: &mut StreamParser, line: &str) -> Vec<StreamChunk> {
        let parsed: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };
        parser.parse_line(&parsed).0
    }

    fn parse_line_full(
        parser: &mut StreamParser,
        line: &str,
    ) -> (Option<StreamChunk>, Option<LogEntry>) {
        let parsed = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) => v,
            Err(_) => return (None, None),
        };
        let (chunks, log) = parser.parse_line(&parsed);
        (chunks.into_iter().next(), log)
    }

    fn try_parse_control_request_str(line: &str) -> Option<ControlRequest> {
        let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
        StreamParser::try_parse_control_request(&parsed)
    }

    #[test]
    fn parse_line_logs_unknown_type_once_per_session() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"compaction_event","data":{}}"#;
        let (chunks, log) = parse_line_full(&mut parser, line);
        assert!(chunks.is_none(), "unknown type must emit no chunk");
        let log = log.expect("first occurrence must produce a log entry");
        assert_eq!(log.prefix, "STREAM");
        assert!(log.message.contains("compaction_event"));
        let (chunks2, log2) = parse_line_full(&mut parser, line);
        assert!(chunks2.is_none());
        assert!(log2.is_none(), "repeat occurrences must not spam the log");
    }

    #[test]
    fn parse_line_logs_each_distinct_unknown_type() {
        let mut parser = StreamParser::new();
        let (_, log_a) = parse_line_full(&mut parser, r#"{"type":"future_a"}"#);
        let (_, log_b) = parse_line_full(&mut parser, r#"{"type":"future_b"}"#);
        assert!(log_a.is_some());
        assert!(log_b.is_some(), "a different unknown type logs separately");
    }

    #[test]
    fn parse_line_missing_type_logged_as_none_label() {
        let mut parser = StreamParser::new();
        let (chunks, log) = parse_line_full(&mut parser, r#"{"foo":"bar"}"#);
        assert!(chunks.is_none());
        assert!(log.expect("must log").message.contains("<none>"));
    }

    #[test]
    fn parse_line_unknown_type_tracking_is_capped() {
        let mut parser = StreamParser::new();
        for i in 0..MAX_TRACKED_UNKNOWN_TYPES {
            let line = format!(r#"{{"type":"future_{i}"}}"#);
            let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert!(parser.parse_line(&parsed).1.is_some());
        }
        let parsed: serde_json::Value = serde_json::from_str(r#"{"type":"overflow"}"#).unwrap();
        assert!(parser.parse_line(&parsed).1.is_none());
    }

    #[test]
    fn control_request_with_unknown_shape_returns_none() {
        let line =
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"hook_callback"}}"#;
        assert!(try_parse_control_request_str(line).is_none());
    }

    #[test]
    fn stream_chunk_text_serializes_tagged() {
        let chunk = StreamChunk::Text {
            content: "hello".to_string(),
        };
        let json = serde_json::to_value(&chunk).unwrap();
        assert_eq!(json["chunk_type"], "Text");
        assert_eq!(json["data"]["content"], "hello");
    }

    #[test]
    fn stream_chunk_round_trips_through_json() {
        let original = StreamChunk::Text {
            content: "hello".to_string(),
        };
        let serialized = serde_json::to_string(&original).unwrap();
        let deserialized: StreamChunk = serde_json::from_str(&serialized).unwrap();
        match deserialized {
            StreamChunk::Text { content } => assert_eq!(content, "hello"),
            other => panic!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn stream_chunk_tool_start_round_trips() {
        let original = StreamChunk::ToolStart {
            tool_id: "t1".to_string(),
            tool_name: "Read".to_string(),
        };
        let serialized = serde_json::to_string(&original).unwrap();
        let deserialized: StreamChunk = serde_json::from_str(&serialized).unwrap();
        match deserialized {
            StreamChunk::ToolStart { tool_id, tool_name } => {
                assert_eq!(tool_id, "t1");
                assert_eq!(tool_name, "Read");
            }
            other => panic!("expected ToolStart, got {other:?}"),
        }
    }

    #[test]
    fn stream_chunk_result_round_trips() {
        let original = StreamChunk::Result {
            session_id: "abc".to_string(),
            total_cost: Some(0.05),
            usage: Some(Box::new(UsageInfo {
                input_tokens: 100,
                output_tokens: 50,
                cache_read_tokens: Some(10),
                cache_write_tokens: None,
            })),
            result_text: None,
            context_window_size: None,
            assistant_uuid: Some("msg_test".to_string()),
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        let serialized = serde_json::to_string(&original).unwrap();
        let deserialized: StreamChunk = serde_json::from_str(&serialized).unwrap();
        match deserialized {
            StreamChunk::Result {
                session_id,
                total_cost,
                usage,
                ..
            } => {
                assert_eq!(session_id, "abc");
                assert_eq!(total_cost, Some(0.05));
                let u = usage.unwrap();
                assert_eq!(u.input_tokens, 100);
                assert_eq!(u.cache_read_tokens, Some(10));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn is_blank_or_slash_only_rejects_lone_slash() {
        assert!(is_blank_or_slash_only(&text_only("/")));
    }

    #[test]
    fn is_blank_or_slash_only_rejects_slash_with_surrounding_whitespace() {
        assert!(is_blank_or_slash_only(&text_only("  /  ")));
        assert!(is_blank_or_slash_only(&text_only("\n/\t")));
    }

    #[test]
    fn is_blank_or_slash_only_rejects_blank_and_empty() {
        assert!(is_blank_or_slash_only(&text_only("")));
        assert!(is_blank_or_slash_only(&text_only("   \n\t ")));
        assert!(is_blank_or_slash_only(&[]));
    }

    #[test]
    fn is_blank_or_slash_only_accepts_real_slash_command() {
        assert!(!is_blank_or_slash_only(&text_only("/code-review")));
        assert!(!is_blank_or_slash_only(&text_only("/clear")));
    }

    #[test]
    fn is_blank_or_slash_only_accepts_normal_text() {
        assert!(!is_blank_or_slash_only(&text_only("hej")));
        assert!(!is_blank_or_slash_only(&text_only("what is 2/3?")));
    }

    #[test]
    fn build_user_message_produces_correct_json_structure() {
        let msg = build_user_message(&text_only("test msg"));

        assert_eq!(msg["type"], "user");
        assert_eq!(msg["message"]["role"], "user");
        assert!(msg.get("parent_tool_use_id").is_none());

        let content = &msg["message"]["content"];
        assert!(content.is_array());

        let items = content.as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["type"], "text");
        assert_eq!(items[0]["text"], "test msg");
    }

    #[test]
    fn build_user_message_preserves_special_characters() {
        let msg = build_user_message(&text_only("hello \"world\" \n\ttab"));
        let text = msg["message"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, "hello \"world\" \n\ttab");
    }

    #[test]
    fn build_user_message_with_paste_reference_in_text() {
        let blocks = text_only("Co tu widać?\n\n@/workspace/.speedwave/pastes/paste-123.png");
        let msg = build_user_message(&blocks);
        let items = msg["message"]["content"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["type"], "text");
        let text = items[0]["text"].as_str().unwrap();
        assert!(text.contains("@/workspace/.speedwave/pastes/paste-123.png"));
    }

    #[test]
    fn build_user_message_snapshot_wire_format() {
        let blocks = text_only(
            "review these\n\n@/workspace/.speedwave/pastes/paste-1.png\n@/workspace/.speedwave/pastes/paste-2.jpg",
        );
        let msg = build_user_message(&blocks);
        let expected = serde_json::json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [
                    {
                        "type": "text",
                        "text": "review these\n\n@/workspace/.speedwave/pastes/paste-1.png\n@/workspace/.speedwave/pastes/paste-2.jpg"
                    }
                ]
            }
        });
        assert_eq!(msg, expected);
        assert!(!serde_json::to_string(&msg).unwrap().contains("\"image\""));
    }

    #[test]
    fn wire_content_block_roundtrip_text_only() {
        let blocks = text_only("hi");
        let encoded = serde_json::to_value(&blocks).unwrap();
        let decoded: Vec<WireContentBlock> = serde_json::from_value(encoded).unwrap();
        assert_eq!(blocks, decoded);
    }

    #[test]
    fn text_only_helper_wraps_into_text_block() {
        let blocks = text_only("hello");
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            WireContentBlock::Text { text } => assert_eq!(text, "hello"),
        }
    }

    #[test]
    fn max_wire_bytes_is_1_mib() {
        assert_eq!(MAX_WIRE_BYTES, 1024 * 1024);
    }

    #[test]
    fn soft_impose_target_is_the_configured_wire_id_on_a_mismatch() {
        let target = soft_impose_target(
            speedwave_runtime::api::config::LlmProviderKind::Local,
            "local",
            Some("llama-3.1-70b"),
            "wrong-observed-model",
        );
        assert_eq!(target.as_deref(), Some("local/llama-3.1-70b"));
    }

    #[test]
    fn soft_impose_target_is_none_on_a_match() {
        let target = soft_impose_target(
            speedwave_runtime::api::config::LlmProviderKind::Local,
            "local",
            Some("llama-3.1-70b"),
            "local/llama-3.1-70b",
        );
        assert_eq!(target, None);
    }

    #[test]
    fn soft_impose_target_is_none_for_an_anthropic_kind() {
        let target = soft_impose_target(
            speedwave_runtime::api::config::LlmProviderKind::AnthropicOauth,
            "anthropic",
            Some("claude-sonnet-5"),
            "some-other-observed",
        );
        assert_eq!(target, None);
    }

    #[test]
    fn soft_impose_target_is_none_without_an_entry_model() {
        let target = soft_impose_target(
            speedwave_runtime::api::config::LlmProviderKind::OpenRouter,
            "openrouter",
            None,
            "anthropic/claude-sonnet-5",
        );
        assert_eq!(target, None);
    }

    #[test]
    fn soft_impose_target_matches_an_already_prefixed_catalog_id() {
        let target = soft_impose_target(
            speedwave_runtime::api::config::LlmProviderKind::Local,
            "llama",
            Some("llama/whatever"),
            "llama/whatever",
        );
        assert_eq!(
            target, None,
            "an already-prefixed catalog id must still be recognized as matching"
        );
    }

    #[test]
    fn soft_impose_target_fires_for_openrouter_and_local_kinds_on_a_mismatch() {
        for kind in [
            speedwave_runtime::api::config::LlmProviderKind::OpenRouter,
            speedwave_runtime::api::config::LlmProviderKind::Local,
        ] {
            let mismatch = soft_impose_target(kind, "entry", Some("model-a"), "model-b");
            assert!(mismatch.is_some(), "{kind:?} must fire on mismatch");

            let matching = soft_impose_target(kind, "entry", Some("model-a"), "entry/model-a");
            assert_eq!(matching, None, "{kind:?} must suppress on match");
        }
    }

    fn local_llama() -> SoftImposeConfig {
        SoftImposeConfig {
            kind: speedwave_runtime::api::config::LlmProviderKind::Local,
            entry_id: "local".to_string(),
            entry_model: Some("llama-3.1-70b".to_string()),
        }
    }

    fn init_with_model(model: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "system",
            "subtype": "init",
            "session_id": "sess-1",
            "model": model,
        })
    }

    fn init_chunk(model: &str) -> Vec<StreamChunk> {
        vec![StreamChunk::SystemInit {
            model: model.to_string(),
            session_id: Some("sess-1".to_string()),
            slash_commands: None,
        }]
    }

    fn written_lines(stdin: &Mutex<Vec<u8>>) -> Vec<serde_json::Value> {
        String::from_utf8(stdin.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn a_mismatched_init_sends_one_set_model_with_the_configured_wire_id() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let control = ControlChannel::default();
        let settled = ModelSettled::default();
        let init = init_with_model("wrong-observed-model");
        let chunks = init_chunk("wrong-observed-model");

        let first = soft_impose_step(&init, &chunks, &local_llama(), &settled, &control, &stdin);
        let second = soft_impose_step(&init, &chunks, &local_llama(), &settled, &control, &stdin);

        assert_eq!(
            first.map(|(_, model)| model).as_deref(),
            Some("local/llama-3.1-70b")
        );
        assert!(second.is_none(), "a session is soft-imposed once");
        let written = written_lines(&stdin);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["type"], "control_request");
        assert_eq!(
            written[0]["request"],
            serde_json::json!({ "subtype": "set_model", "model": "local/llama-3.1-70b" })
        );
        assert!(settled.is_settled());
    }

    #[test]
    fn a_matching_init_a_line_that_is_not_an_init_or_a_picked_model_sends_nothing() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let control = ControlChannel::default();
        let settled = ModelSettled::default();
        let cfg = local_llama();

        let matching = soft_impose_step(
            &init_with_model("local/llama-3.1-70b"),
            &init_chunk("local/llama-3.1-70b"),
            &cfg,
            &settled,
            &control,
            &stdin,
        );
        let not_an_init = soft_impose_step(
            &init_with_model("wrong-observed-model"),
            &[],
            &cfg,
            &settled,
            &control,
            &stdin,
        );
        settled.settle();
        let picked = soft_impose_step(
            &init_with_model("wrong-observed-model"),
            &init_chunk("wrong-observed-model"),
            &cfg,
            &settled,
            &control,
            &stdin,
        );

        assert!(matching.is_none());
        assert!(not_an_init.is_none());
        assert!(
            picked.is_none(),
            "a model the user picked is never switched back"
        );
        assert!(written_lines(&stdin).is_empty());
        assert!(control.pending_ids().is_empty());
    }

    #[test]
    fn an_anthropic_session_is_never_soft_imposed() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let settled = ModelSettled::default();
        let cfg = SoftImposeConfig {
            kind: speedwave_runtime::api::config::LlmProviderKind::AnthropicOauth,
            entry_id: "anthropic".to_string(),
            entry_model: Some("claude-sonnet-5".to_string()),
        };

        let sent = soft_impose_step(
            &init_with_model("totally-different"),
            &init_chunk("totally-different"),
            &cfg,
            &settled,
            &ControlChannel::default(),
            &stdin,
        );

        assert!(sent.is_none());
        assert!(written_lines(&stdin).is_empty());
        assert!(!settled.is_settled());
    }

    #[test]
    fn a_model_pick_written_while_the_soft_impose_waits_for_stdin_cancels_it() {
        let stdin = Arc::new(Mutex::new(Vec::<u8>::new()));
        let settled = ModelSettled::default();
        let control = ControlChannel::default();
        let held = stdin.lock().unwrap();
        let sender = {
            let (stdin, settled, control) = (stdin.clone(), settled.clone(), control.clone());
            std::thread::spawn(move || {
                send_soft_impose(&stdin, &control, &settled, "local/llama-3.1-70b").is_some()
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));

        settled.settle();
        drop(held);

        assert!(!sender.join().unwrap());
        assert!(written_lines(&stdin).is_empty());
        assert!(control.pending_ids().is_empty());
    }

    #[test]
    fn a_soft_impose_that_fails_to_reach_the_process_is_not_retried() {
        struct BrokenPipe;
        impl Write for BrokenPipe {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
            }
        }
        let settled = ModelSettled::default();
        let control = ControlChannel::default();

        let sent = send_soft_impose(
            &Mutex::new(BrokenPipe),
            &control,
            &settled,
            "local/llama-3.1-70b",
        );

        assert!(sent.is_none());
        assert!(
            settled.is_settled(),
            "a dead process is not written to again at the next init"
        );
        assert!(control.pending_ids().is_empty());
    }

    #[test]
    fn a_first_matching_init_then_a_mismatch_sends_one_set_model() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let control = ControlChannel::default();
        let settled = ModelSettled::default();

        let first = soft_impose_step(
            &init_with_model("local/llama-3.1-70b"),
            &init_chunk("local/llama-3.1-70b"),
            &local_llama(),
            &settled,
            &control,
            &stdin,
        );
        let later = soft_impose_step(
            &init_with_model("wrong-observed-model"),
            &init_chunk("wrong-observed-model"),
            &local_llama(),
            &settled,
            &control,
            &stdin,
        );

        assert!(first.is_none());
        assert_eq!(
            later.map(|(_, model)| model).as_deref(),
            Some("local/llama-3.1-70b")
        );
        assert_eq!(written_lines(&stdin).len(), 1);
    }

    #[test]
    fn the_soft_impose_report_ends_on_the_answer_and_on_the_session_end() {
        let control = ControlChannel::default();
        let answered = control
            .send_set_model(&mut Vec::new(), "local/llama-3.1-70b")
            .expect("written");
        let id = control.pending_ids().pop().expect("a waiter");
        control.route_response(&serde_json::json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": id },
        }));
        let orphaned = control
            .send_set_model(&mut Vec::new(), "local/llama-3.1-70b")
            .expect("written");
        control.close();
        let started = std::time::Instant::now();

        let confirmed = soft_impose_failure(answered, "local/llama-3.1-70b");
        let ended = soft_impose_failure(orphaned, "local/llama-3.1-70b");

        assert!(
            started.elapsed() < control_channel::SET_MODEL_TIMEOUT / 2,
            "neither report waited for the timeout"
        );
        assert_eq!(confirmed, None);
        assert_eq!(
            ended,
            Some(control_channel::ControlError::SessionEnded.to_string())
        );
    }

    #[test]
    fn a_model_pick_is_sent_every_time_and_settles_the_session() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let control = ControlChannel::default();
        let settled = ModelSettled::default();

        let first = send_model_pick(&stdin, &control, &settled, "claude-haiku-4-5");
        let second = send_model_pick(&stdin, &control, &settled, "default");

        assert!(first.is_ok() && second.is_ok());
        assert!(settled.is_settled(), "no soft-impose follows a pick");
        let models: Vec<serde_json::Value> = written_lines(&stdin)
            .iter()
            .map(|l| l["request"]["model"].clone())
            .collect();
        assert_eq!(
            models,
            vec![
                serde_json::json!("claude-haiku-4-5"),
                serde_json::json!("default")
            ]
        );
    }

    #[test]
    fn a_soft_impose_after_a_model_pick_sends_nothing() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let control = ControlChannel::default();
        let settled = ModelSettled::default();
        send_model_pick(&stdin, &control, &settled, ROUTED_PICK).expect("written");

        let after = soft_impose_step(
            &init_with_model(ENV_MODEL),
            &init_chunk(ENV_MODEL),
            &openrouter_mini(),
            &settled,
            &control,
            &stdin,
        );

        assert!(after.is_none());
        assert_eq!(written_lines(&stdin).len(), 1);
    }

    #[test]
    fn a_model_pick_on_a_live_session_settles_it_and_resolves_on_the_answer() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        let control = session.control.clone();
        let switch = session.model_switch().expect("a live session");
        let answerer = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Some(id) = control.pending_ids().pop() {
                    return control.route_response(&serde_json::json!({
                        "type": "control_response",
                        "response": { "subtype": "success", "request_id": id },
                    }));
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the pick never registered a waiter"
                );
                std::thread::yield_now();
            }
        });

        let applied = switch.apply("claude-haiku-4-5");

        assert_eq!(applied, Ok(control_channel::ModelSwitchOutcome::Confirmed));
        assert_eq!(answerer.join().unwrap(), control_channel::Routed::Delivered);
        assert!(session.model_settled.is_settled());
    }

    #[test]
    fn a_model_pick_claude_code_refuses_comes_back_refused_with_its_reason() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        let switch = session.model_switch().expect("a live session");
        let answerer = answer_the_pending_request(session.control.clone(), |id| {
            serde_json::json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": id,
                    "error": "API Error: 429 Usage credits are required for long context requests",
                },
            })
        });

        let applied = switch.apply("claude-sonnet-4-6[1m]");

        assert_eq!(
            applied,
            Ok(control_channel::ModelSwitchOutcome::Refused {
                reason: "API Error: 429 Usage credits are required for long context requests"
                    .to_string(),
            })
        );
        assert_eq!(answerer.join().unwrap(), control_channel::Routed::Delivered);
        assert!(session.model_settled.is_settled());
    }

    #[test]
    fn a_model_pick_that_cannot_reach_the_process_reports_the_write_failure() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_broken_pipe();
        let switch = session.model_switch().expect("a session with a pipe");

        let err = switch
            .apply("claude-haiku-4-5")
            .expect_err("the pipe is closed");

        assert!(
            matches!(err, control_channel::ControlError::Write(_)),
            "{err}"
        );
        assert!(session.control.pending_ids().is_empty());
    }

    #[test]
    fn a_session_without_a_process_has_no_model_switch() {
        assert!(ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None))
        )
        .model_switch()
        .is_err());
    }

    fn answer_the_pending_request(
        control: ControlChannel,
        answer: fn(&str) -> serde_json::Value,
    ) -> std::thread::JoinHandle<control_channel::Routed> {
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Some(id) = control.pending_ids().pop() {
                    return control.route_response(&answer(&id));
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the effort pick never registered a waiter"
                );
                std::thread::yield_now();
            }
        })
    }

    fn lines_written_until_stdin_closed(
        capture: std::thread::JoinHandle<Vec<u8>>,
    ) -> Vec<serde_json::Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !capture.is_finished() {
            assert!(
                std::time::Instant::now() < deadline,
                "stdin was never closed: a handle to it is still alive"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let text = String::from_utf8(capture.join().unwrap()).unwrap();
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "every write to stdin is a whole line: {text:?}"
        );
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn an_effort_pick_on_a_live_session_is_an_apply_flag_settings_request_resolved_by_its_answer() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let capture = session.set_test_stdin_capture();
        let answerer = answer_the_pending_request(session.control.clone(), |id| {
            serde_json::json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": id },
            })
        });

        let applied = session
            .control_handle()
            .expect("a live session")
            .apply_effort("low");

        assert_eq!(applied, Ok(()));
        assert_eq!(answerer.join().unwrap(), control_channel::Routed::Delivered);
        assert!(
            !session.model_settled.is_settled(),
            "an effort pick leaves the soft-impose armed"
        );
        assert!(session.control.pending_ids().is_empty());
        drop(session);
        let written = lines_written_until_stdin_closed(capture);
        assert_eq!(written.len(), 1, "one request, no /effort input");
        assert_eq!(written[0]["type"], "control_request");
        assert_eq!(
            written[0]["request"],
            serde_json::json!({
                "subtype": "apply_flag_settings",
                "settings": { "effortLevel": "low" },
            })
        );
    }

    #[test]
    fn an_effort_pick_after_the_process_output_ended_fails_at_once_and_writes_nothing() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let capture = session.set_test_stdin_capture();
        let handle = session.control_handle().expect("stdin is still open");
        session.control.close();
        let started = std::time::Instant::now();

        let applied = handle.apply_effort("low");

        assert_eq!(applied, Err(control_channel::ControlError::SessionEnded));
        assert!(started.elapsed() < control_channel::APPLY_EFFORT_TIMEOUT / 2);
        drop(handle);
        drop(session);
        assert!(lines_written_until_stdin_closed(capture).is_empty());
    }

    #[test]
    fn an_effort_pick_claude_code_rejects_fails_with_its_text() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        let answerer = answer_the_pending_request(session.control.clone(), |id| {
            serde_json::json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": id,
                    "error": "effortLevel is not supported",
                },
            })
        });

        let applied = session
            .control_handle()
            .expect("a live session")
            .apply_effort("max");

        assert_eq!(
            applied,
            Err(control_channel::ControlError::Rejected(
                "effortLevel is not supported".to_string()
            ))
        );
        answerer.join().unwrap();
    }

    #[test]
    fn an_unanswered_effort_pick_times_out_and_forgets_its_waiter() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());

        let applied = session
            .control_handle()
            .expect("a live session")
            .apply_effort_within("high", std::time::Duration::from_millis(30));

        assert_eq!(
            applied,
            Err(control_channel::ControlError::Timeout {
                subtype: "apply_flag_settings",
                timeout: std::time::Duration::from_millis(30),
            })
        );
        assert!(session.control.pending_ids().is_empty());
    }

    #[test]
    fn an_effort_pick_that_cannot_reach_the_process_reports_the_write_failure() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_broken_pipe();

        let applied = session
            .control_handle()
            .expect("a session with a pipe")
            .apply_effort("low");

        assert!(
            matches!(applied, Err(control_channel::ControlError::Write(_))),
            "{applied:?}"
        );
        assert!(session.control.pending_ids().is_empty());
    }

    #[test]
    fn an_effort_pick_on_a_stopped_session_fails_its_waiter_at_once() {
        let mut session = ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.set_test_stdin_sink(Vec::new());
        let handle = session.control_handle().expect("a live session");
        let control = session.control.clone();
        let stopper = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while control.pending_ids().is_empty() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            control.close();
        });
        let started = std::time::Instant::now();

        let applied = handle.apply_effort("low");

        stopper.join().unwrap();
        assert_eq!(applied, Err(control_channel::ControlError::SessionEnded));
        assert!(started.elapsed() < control_channel::APPLY_EFFORT_TIMEOUT / 2);
    }

    #[test]
    fn a_typed_model_pick_settles_under_the_stdin_lock_before_it_is_written() {
        let source = include_str!("chat.rs");
        let body_of = |signature: &str, end: &str| -> String {
            let start = source.find(signature).expect("function exists");
            let body = &source[start..];
            body[..body.find(end).expect("end marker")]
                .split_whitespace()
                .collect()
        };
        let send = body_of("fn send_message_with_emit(", "fn set_test_stdin_sink(");
        let at = |body: &str, needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("the send path must use `{needle}`"))
        };
        let locked = at(&send, "letmutstdin=shared.lock()");
        let settled = at(&send, "self.model_settled.settle_by_command();");
        let written = at(&send, "writeln!(stdin,\"{}\",serialized).and_then(");
        assert!(locked < settled && settled < written);

        let drain = body_of("fn write_and_emit_drained_message(", "#[cfg(test)]");
        let locked = at(&drain, "matchstdin.lock(){Ok(muthandle)=>{");
        let settled = at(&drain, "settled.settle_by_command();");
        let written = at(&drain, "writeln!(handle,\"{}\",payload)");
        assert!(locked < settled && settled < written);
    }

    const ROUTED_PICK: &str = "openrouter/openai/gpt-4o-mini";
    const ENV_MODEL: &str = "openrouter/anthropic/claude-sonnet-5";

    fn openrouter_mini() -> SoftImposeConfig {
        SoftImposeConfig {
            kind: speedwave_runtime::api::config::LlmProviderKind::OpenRouter,
            entry_id: "openrouter".to_string(),
            entry_model: Some("openai/gpt-4o-mini".to_string()),
        }
    }

    #[test]
    fn the_answer_to_a_soft_impose_reaches_its_waiter_and_not_the_chat() {
        let stdin = Mutex::new(Vec::<u8>::new());
        let control = ControlChannel::default();
        let (pending, model) = soft_impose_step(
            &init_with_model(ENV_MODEL),
            &init_chunk(ENV_MODEL),
            &openrouter_mini(),
            &ModelSettled::default(),
            &control,
            &stdin,
        )
        .expect("a mismatch is soft-imposed");
        let answer = serde_json::json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": written_lines(&stdin)[0]["request_id"],
            },
        });

        assert!(consume_control_response(&control, &answer));
        assert_eq!(
            pending.wait(std::time::Duration::from_secs(5)),
            Ok(serde_json::Value::Null)
        );
        assert_eq!(model, ROUTED_PICK);
    }

    const SOFT_IMPOSE_CAPTURE: &str =
        include_str!("../tests/fixtures/cc-soft-impose.sanitized.ndjson");

    fn synthetic_line(text: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "model": "<synthetic>",
                "content": [{ "type": "text", "text": text }],
            },
        })
    }

    fn init_line() -> serde_json::Value {
        serde_json::json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5" })
    }

    #[test]
    fn a_refused_typed_model_command_is_shown_and_a_confirmed_one_is_not() {
        let refused = "API error: 429 Usage credits are required for long context requests \u{b7} model not changed";
        let confirmed = "Set model to `Haiku 4.5` for this session only";
        let settled = ModelSettled::default();
        settled.settle_by_command();
        assert_eq!(refused_model_command(&init_line(), &settled), None);

        assert_eq!(
            refused_model_command(&synthetic_line(refused), &settled),
            Some(refused.to_string())
        );
        assert!(!settled.command_awaits_reply());

        settled.settle_by_command();
        assert_eq!(refused_model_command(&init_line(), &settled), None);
        assert_eq!(
            refused_model_command(&synthetic_line(confirmed), &settled),
            None
        );
        assert!(!settled.command_awaits_reply());
    }

    fn result_line(num_turns: u64) -> serde_json::Value {
        serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "",
            "num_turns": num_turns,
        })
    }

    fn turn_end_count(lines: &[serde_json::Value]) -> usize {
        let mut parser = StreamParser::new();
        lines
            .iter()
            .flat_map(|l| parser.parse_line(l).0)
            .filter(|c| matches!(c, StreamChunk::Result { .. }))
            .count()
    }

    #[test]
    fn a_model_command_queued_behind_a_tool_using_turn_ends_a_turn_of_its_own() {
        let assistant = serde_json::json!({
            "type": "assistant",
            "message": { "model": "claude-opus-5-5", "content": [{ "type": "text", "text": "hi" }] },
        });
        let lines = vec![
            init_line(),
            assistant.clone(),
            result_line(2),
            init_line(),
            synthetic_line("Set model to `Haiku 4.5` for this session only"),
            result_line(0),
            init_line(),
            assistant,
            result_line(1),
        ];

        assert_eq!(
            turn_end_count(&lines),
            3,
            "the tool-using turn, the command's own answer and the next message each end a turn"
        );
    }

    #[test]
    fn only_a_synthetic_answer_to_a_typed_model_command_is_read_as_its_reply() {
        let settled = ModelSettled::default();
        let refusal = synthetic_line("API error: 429 · model not changed");
        assert_eq!(refused_model_command(&refusal, &settled), None);

        settled.settle_by_command();
        refused_model_command(&init_line(), &settled);
        let reply = serde_json::json!({
            "type": "assistant",
            "message": { "model": "claude-opus-5-5", "content": [{ "type": "text", "text": "hi" }] },
        });
        assert_eq!(refused_model_command(&reply, &settled), None);
        assert!(
            settled.command_awaits_reply(),
            "a normal reply leaves the command waiting for its own answer"
        );

        settled.settle();
        assert!(settled.command_awaits_reply());
        let picked = ModelSettled::default();
        picked.settle();
        assert!(
            !picked.command_awaits_reply(),
            "a composer pick or the soft-impose settles the model without a typed command"
        );
    }

    #[test]
    fn a_synthetic_line_without_content_blocks_leaves_the_typed_model_waiting() {
        let settled = ModelSettled::default();
        settled.settle_by_command();
        refused_model_command(&init_line(), &settled);
        let shapeless = serde_json::json!({
            "type": "assistant",
            "message": { "model": "<synthetic>", "content": "not a block list" },
        });
        let textless = serde_json::json!({
            "type": "assistant",
            "message": { "model": "<synthetic>", "content": [{ "type": "tool_use", "id": "t" }] },
        });

        assert_eq!(refused_model_command(&shapeless, &settled), None);
        assert_eq!(refused_model_command(&textless, &settled), None);
        assert!(settled.command_awaits_reply());
        assert_eq!(
            refused_model_command(&synthetic_line("model not changed"), &settled),
            Some("model not changed".to_string())
        );
    }

    #[test]
    fn a_synthetic_line_before_the_typed_commands_own_init_is_not_its_reply() {
        let settled = ModelSettled::default();
        settled.settle_by_command();
        let aborted_turn_error = synthetic_line("API Error: Request was aborted.");

        assert_eq!(refused_model_command(&aborted_turn_error, &settled), None);
        assert!(settled.command_awaits_reply());

        assert_eq!(refused_model_command(&init_line(), &settled), None);
        assert_eq!(
            refused_model_command(&synthetic_line("model not changed"), &settled),
            Some("model not changed".to_string())
        );
        assert!(!settled.command_awaits_reply());
    }

    #[test]
    fn an_init_without_a_typed_command_arms_nothing() {
        let settled = ModelSettled::default();

        assert_eq!(refused_model_command(&init_line(), &settled), None);
        assert!(!settled.command_awaits_reply());
        assert_eq!(
            refused_model_command(&synthetic_line("model not changed"), &settled),
            None
        );
    }

    #[test]
    fn the_typed_model_reply_is_matched_by_the_synthetic_model_ssot() {
        let source = include_str!("chat.rs");
        let body = &source[source
            .find("fn refused_model_command(")
            .expect("refused_model_command")..];
        let body = &body[..body.find("\n}\n").expect("end of refused_model_command")];

        assert!(body.contains("session_model::SYNTHETIC_MODEL"));
        assert!(!body.contains("\"<synthetic>\""));
    }

    #[test]
    fn an_anthropic_session_reads_no_rendered_model_for_the_soft_impose() {
        let source = include_str!("chat.rs");
        let from = source
            .find("    pub fn start_with_retry(")
            .expect("ChatSession::start_with_retry");
        let start: String = source[from..].split_whitespace().collect();
        let gated = start
            .find("letrendered_model=ifasks_claude_code_for_session_info{None}else{")
            .expect("the rendered model is read only for a routed provider");
        let read = start
            .find("speedwave_runtime::api::compose::rendered_service_env_in(")
            .expect("the rendered model read");

        assert!(gated < read);
    }

    #[test]
    fn the_spawn_soft_imposes_the_configured_model_only_when_the_rendered_one_differs() {
        let cfg = SoftImposeConfig {
            kind: config::LlmProviderKind::Local,
            entry_id: "my-ollama".to_string(),
            entry_model: Some("llama4".to_string()),
        };
        assert_eq!(
            spawn_soft_impose_target(&cfg, Some("my-ollama/qwen3")),
            Some("my-ollama/llama4".to_string())
        );
        assert_eq!(
            spawn_soft_impose_target(&cfg, Some("my-ollama/llama4")),
            None
        );
        assert_eq!(spawn_soft_impose_target(&cfg, None), None);
        let anthropic = SoftImposeConfig {
            kind: config::LlmProviderKind::AnthropicOauth,
            entry_id: config::ANTHROPIC_PROVIDER_ID.to_string(),
            entry_model: None,
        };
        assert_eq!(
            spawn_soft_impose_target(&anthropic, Some("claude-opus-5-5")),
            None
        );
    }

    #[test]
    fn the_spawn_soft_impose_goes_out_once_the_stdout_reader_routes_answers() {
        let source = include_str!("chat.rs");
        let from = source
            .find("    pub fn start(")
            .expect("ChatSession::start");
        let to = from
            + source[from..]
                .find("    pub fn send_message(")
                .expect("the next method");
        let start = &source[from..to];
        let reader = start
            .find("let mut parser = StreamParser::new();")
            .expect("start spawns the stdout reader");
        let imposed = start
            .find("if let Some(model) = spawn_impose {")
            .expect("start soft-imposes a rendered model that differs");
        assert!(reader < imposed);
    }

    #[test]
    fn the_spawn_soft_impose_is_awaited_off_the_thread_that_holds_the_session() {
        let source = include_str!("chat.rs");
        let from = source
            .find("    pub fn start_with_retry(")
            .expect("ChatSession::start_with_retry");
        let to = from
            + source[from..]
                .find("    pub fn send_message(")
                .expect("the next method");
        let start: String = source[from..to].split_whitespace().collect();
        let imposed = start
            .find("ifletSome(model)=spawn_impose{")
            .expect("the spawn-time soft-impose");
        let closed = start
            .find("letgate=FirstTurnGate::closed();self.first_turn_gate=gate.clone();")
            .expect("the first turn waits for the switch");
        let awaited = start
            .find(concat!(
                "spawn_soft_impose_report(impose_app_handle,self.project_name.clone(),",
                "self.tab_id.clone(),pending,",
                "model,self.stopping.clone(),Some(gate),);"
            ))
            .expect("the answer is awaited by the report thread");

        assert!(imposed < closed && closed < awaited);
        let report_from = source
            .find("fn spawn_soft_impose_report(")
            .expect("the report thread");
        let report: String = source[report_from..]
            .split("\n}\n")
            .next()
            .expect("its body")
            .split_whitespace()
            .collect();
        let spawned = report
            .find("std::thread::spawn(move||{")
            .expect("the wait runs on its own thread");
        let released = report
            .find("ifletSome(gate)=first_turn{gate.release();}")
            .expect("the gate opens once the answer is in");
        assert!(spawned < released);
    }

    #[test]
    fn a_switch_that_fails_because_its_session_stopped_is_not_reported() {
        let control = ControlChannel::default();
        let orphaned = control
            .send_set_model(&mut Vec::new(), "local/llama-3.1-70b")
            .expect("written");
        control.close();
        let stopping = std::sync::atomic::AtomicBool::new(true);

        assert_eq!(
            soft_impose_report(orphaned, "local/llama-3.1-70b", &stopping),
            None
        );
    }

    #[test]
    fn a_switch_that_fails_in_a_live_session_is_reported() {
        let control = ControlChannel::default();
        let orphaned = control
            .send_set_model(&mut Vec::new(), "local/llama-3.1-70b")
            .expect("written");
        control.close();
        let stopping = std::sync::atomic::AtomicBool::new(false);

        assert_eq!(
            soft_impose_report(orphaned, "local/llama-3.1-70b", &stopping),
            Some(control_channel::ControlError::SessionEnded.to_string())
        );
    }

    #[test]
    fn a_confirmed_switch_is_never_reported() {
        let control = ControlChannel::default();
        let answered = control
            .send_set_model(&mut Vec::new(), "local/llama-3.1-70b")
            .expect("written");
        let id = control.pending_ids().pop().expect("a waiter");
        control.route_response(&serde_json::json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": id },
        }));
        let stopping = std::sync::atomic::AtomicBool::new(false);

        assert_eq!(
            soft_impose_report(answered, "local/llama-3.1-70b", &stopping),
            None
        );
    }

    #[test]
    fn the_first_turn_wait_outlasts_the_soft_impose_answer() {
        assert!(FIRST_TURN_WAIT > control_channel::SET_MODEL_TIMEOUT);
        assert_eq!(
            FIRST_TURN_WAIT - control_channel::SET_MODEL_TIMEOUT,
            FIRST_TURN_MARGIN,
            "the whole answer timeout is kept, sub-second part included"
        );
    }

    #[test]
    fn a_new_session_lets_its_first_turn_go_at_once() {
        let session = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );

        assert!(session
            .first_turn_gate()
            .wait(std::time::Duration::from_millis(0)));
    }

    #[test]
    fn a_held_first_turn_goes_once_the_switch_is_answered() {
        let gate = FirstTurnGate::closed();
        let releaser = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                gate.release();
            })
        };

        assert!(gate.wait(std::time::Duration::from_secs(5)));
        releaser.join().unwrap();
    }

    #[test]
    fn a_held_first_turn_stops_waiting_at_its_limit() {
        let gate = FirstTurnGate::closed();
        let started = std::time::Instant::now();

        assert!(!gate.wait(std::time::Duration::from_millis(30)));
        assert!(started.elapsed() >= std::time::Duration::from_millis(30));
    }

    fn capture_lines(capture: &str) -> Vec<serde_json::Value> {
        capture
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn a_set_model_soft_impose_switches_the_running_turn_and_adds_nothing_to_the_chat() {
        let cfg = openrouter_mini();
        let mut parser = StreamParser::new();
        let settled = ModelSettled::default();
        let control = ControlChannel::default();
        let stdin = Mutex::new(Vec::<u8>::new());
        let mut emitted: Vec<StreamChunk> = Vec::new();
        let mut sent = Vec::new();
        let mut routed_answers = 0;
        let mut confirmations = 0;

        for mut parsed in capture_lines(SOFT_IMPOSE_CAPTURE) {
            if parsed["type"] == "control_response" {
                parsed["response"]["request_id"] = written_lines(&stdin)[0]["request_id"].clone();
            }
            if consume_control_response(&control, &parsed) {
                routed_answers += 1;
                continue;
            }
            let (chunks, _log) = parser.parse_line(&parsed);
            if parsed["message"]["content"]
                .as_str()
                .is_some_and(|c| c.starts_with("<local-command-stdout>"))
            {
                confirmations += 1;
                assert!(chunks.is_empty(), "{chunks:?}");
            }
            if let Some(step) = soft_impose_step(&parsed, &chunks, &cfg, &settled, &control, &stdin)
            {
                sent.push(step);
            }
            emitted.extend(chunks);
        }

        assert_eq!(sent.len(), 1, "one set_model, at the first init");
        assert_eq!(confirmations, 1, "the confirmation line makes no chunk");
        let (pending, model) = sent.remove(0);
        assert_eq!(model, ROUTED_PICK);
        assert_eq!(routed_answers, 1);
        assert_eq!(
            pending.wait(std::time::Duration::from_secs(1)),
            Ok(serde_json::json!({ "model": ROUTED_PICK })),
            "the captured answer resolves the request with the model Claude Code settled on"
        );
        let turn_ends: Vec<(Option<String>, Option<String>)> = emitted
            .iter()
            .filter_map(|c| match c {
                StreamChunk::Result {
                    result_text, model, ..
                } => Some((result_text.clone(), model.clone())),
                StreamChunk::Error { content, .. } => Some((Some(content.clone()), None)),
                _ => None,
            })
            .collect();
        assert_eq!(
            turn_ends,
            vec![
                (
                    Some("stub reply".to_string()),
                    Some(ROUTED_PICK.to_string())
                ),
                (
                    Some("stub reply".to_string()),
                    Some(ROUTED_PICK.to_string())
                ),
            ],
            "only the user's two turns end, and the first already ends on the pick"
        );
        let emitted_inits: Vec<&str> = emitted
            .iter()
            .filter_map(|c| match c {
                StreamChunk::SystemInit { model, .. } => Some(model.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(emitted_inits, vec![ENV_MODEL, ROUTED_PICK]);
        assert!(
            !emitted
                .iter()
                .any(|c| matches!(c, StreamChunk::UserMessageCommit { .. })),
            "the set_model confirmation line adds no user message"
        );
    }

    #[test]
    fn parse_text_delta_produces_text_chunk() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello world"}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Text { content } => assert_eq!(content, "Hello world"),
            other => panic!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn parse_thinking_delta_emits_thinking_chunk() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"Let me think..."}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Thinking { content } => assert_eq!(content, "Let me think..."),
            other => panic!("expected Thinking, got {other:?}"),
        }
    }

    #[test]
    fn parse_thinking_block_start_emits_empty_thinking() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Thinking { content } => assert_eq!(content, ""),
            other => panic!("expected Thinking, got {other:?}"),
        }
    }

    #[test]
    fn parse_tool_use_with_input_json_delta_correlates_by_index() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"Read","input":{}}}}"#;
        let chunk = parse_line_str(&mut parser, start).unwrap();
        match &chunk {
            StreamChunk::ToolStart { tool_id, tool_name } => {
                assert_eq!(tool_id, "toolu_01ABC");
                assert_eq!(tool_name, "Read");
            }
            other => panic!("expected ToolStart, got {other:?}"),
        }

        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/src/main.rs\"}"}}}"#;
        let chunk = parse_line_str(&mut parser, delta).unwrap();
        match chunk {
            StreamChunk::ToolInputDelta {
                tool_id,
                partial_json,
            } => {
                assert_eq!(tool_id, "toolu_01ABC");
                assert_eq!(partial_json, r#"{"file_path":"/src/main.rs"}"#);
            }
            other => panic!("expected ToolInputDelta, got {other:?}"),
        }
    }

    #[test]
    fn parse_input_json_delta_without_matching_start_returns_none() {
        let mut parser = StreamParser::new();
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":5,"delta":{"type":"input_json_delta","partial_json":"{}"}}}"#;
        assert!(parse_line_str(&mut parser, delta).is_none());
    }

    #[test]
    fn parse_content_block_stop_cleans_up_active_blocks() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_X","name":"Bash","input":{}}}}"#;
        parse_line_str(&mut parser, start);

        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":2}}"#;
        parse_line_str(&mut parser, stop);

        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{}"}}}"#;
        assert!(parse_line_str(&mut parser, delta).is_none());
    }

    #[test]
    fn parse_message_stop_resets_parser_state() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_Y","name":"Edit","input":{}}}}"#;
        parse_line_str(&mut parser, start);

        let stop = r#"{"type":"stream_event","event":{"type":"message_stop"}}"#;
        parse_line_str(&mut parser, stop);

        assert!(parser.active_blocks.is_empty());
    }

    const MESSAGE_START_LINE: &str = r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_next","role":"assistant","content":[]}}}"#;

    #[test]
    fn parse_message_start_resets_parser_state() {
        let mut parser = StreamParser::new();
        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_Y","name":"Edit","input":{}}}}"#;
        parse_line_str(&mut parser, start);
        parse_line_str(&mut parser, MESSAGE_START_LINE);
        assert!(parser.active_blocks.is_empty());
    }

    #[test]
    fn message_start_clears_stale_blocks_from_an_interrupted_turn() {
        let mut parser = StreamParser::new();
        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_OLD","name":"Read","input":{}}}}"#;
        parse_line_str(&mut parser, start);
        let result = r#"{"type":"result","subtype":"error_during_execution","session_id":"s","total_cost_usd":0.0,"usage":{}}"#;
        parse_line_str(&mut parser, result);
        parse_line_str(&mut parser, MESSAGE_START_LINE);
        assert!(parser.active_blocks.is_empty());

        let start2 = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_NEW","name":"Edit","input":{}}}}"#;
        parse_line_str(&mut parser, start2);
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file\":\"x\"}"}}}"#;
        match parse_line_str(&mut parser, delta).expect("expected ToolInputDelta") {
            StreamChunk::ToolInputDelta { tool_id, .. } => assert_eq!(tool_id, "toolu_NEW"),
            other => panic!("expected ToolInputDelta for toolu_NEW, got {other:?}"),
        }
    }

    const TOOL_START_LINE: &str = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_MID","name":"Write","input":{}}}}"#;
    const TOOL_DELTA_LINE: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/x\"}"}}}"#;
    const TOOL_STOP_LINE: &str =
        r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;

    #[test]
    fn mid_turn_system_line_keeps_streaming_tool_block() {
        let mut parser = StreamParser::new();
        parse_line_str(&mut parser, TOOL_START_LINE);
        let system =
            r#"{"type":"system","subtype":"task_progress","task_id":"t1","description":"bg"}"#;
        assert!(parse_line_all_str(&mut parser, system).is_empty());

        match parse_line_str(&mut parser, TOOL_DELTA_LINE) {
            Some(StreamChunk::ToolInputDelta {
                tool_id,
                partial_json,
            }) => {
                assert_eq!(tool_id, "toolu_MID");
                assert_eq!(partial_json, r#"{"file_path":"/x"}"#);
            }
            other => panic!("delta after a mid-turn system line must still route: {other:?}"),
        }

        let (_, log) = parse_line_full(&mut parser, TOOL_STOP_LINE);
        let log = log.expect("content_block_stop must log TOOL: stop");
        assert_eq!(log.prefix, "TOOL");
        assert_eq!(log.message, "stop: Write (toolu_MID)");
    }

    #[test]
    fn every_documented_mid_turn_system_subtype_keeps_block_state() {
        let subtypes = [
            "init",
            "status",
            "api_retry",
            "task_started",
            "task_progress",
            "task_notification",
            "hook_started",
            "hook_progress",
            "hook_response",
            "files_persisted",
            "session_state_changed",
        ];
        for subtype in subtypes {
            let mut parser = StreamParser::new();
            parse_line_str(&mut parser, TOOL_START_LINE);
            let line = format!(r#"{{"type":"system","subtype":"{subtype}"}}"#);
            parse_line_str(&mut parser, &line);
            assert!(
                parser.active_blocks.contains_key(&0),
                "system/{subtype} must not drop block state"
            );
        }
    }

    #[test]
    fn non_actionable_system_text_keeps_block_state() {
        let mut parser = StreamParser::new();
        parse_line_str(&mut parser, TOOL_START_LINE);
        let line = r#"{"type":"system","subtype":"status","message":"Compacting conversation"}"#;
        let (chunk, log) = parse_line_full(&mut parser, line);
        assert!(chunk.is_none());
        assert_eq!(log.expect("system text is logged").prefix, "SYSTEM");
        assert!(parser.active_blocks.contains_key(&0));
    }

    fn assistant_tool_use_line(parent: &str, content: &str) -> String {
        format!(
            r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"id":"msg_1","role":"assistant","content":[{content}],"usage":{{"input_tokens":1,"output_tokens":1}}}}}}"#
        )
    }

    #[test]
    fn assistant_line_emits_complete_input_per_tool_use_block_in_order() {
        let mut parser = StreamParser::new();
        let line = assistant_tool_use_line(
            "null",
            r#"{"type":"text","text":"Sending"},{"type":"tool_use","id":"toolu_A","name":"SendMessage","input":{"to":"ab97","message":"Any progress?"}},{"type":"tool_use","id":"toolu_B","name":"Bash","input":{}}"#,
        );
        let chunks = parse_line_all_str(&mut parser, &line);
        match chunks.as_slice() {
            [StreamChunk::ToolInputComplete {
                tool_id: a,
                input_json: ja,
            }, StreamChunk::ToolInputComplete {
                tool_id: b,
                input_json: jb,
            }] => {
                assert_eq!(a, "toolu_A");
                let parsed: serde_json::Value = serde_json::from_str(ja).unwrap();
                assert_eq!(
                    parsed,
                    serde_json::json!({"to":"ab97","message":"Any progress?"})
                );
                assert_eq!(b, "toolu_B");
                assert_eq!(jb, "{}");
            }
            other => panic!("expected two ToolInputComplete chunks, got {other:?}"),
        }
    }

    #[test]
    fn assistant_line_complete_input_round_trips_unicode_and_nesting() {
        let mut parser = StreamParser::new();
        let input = serde_json::json!({
            "prompt": "zażółć gęślą jaźń — \"quoted\"\n",
            "nested": {"list": [1, 2, {"k": null}]}
        });
        let line = assistant_tool_use_line(
            "null",
            &format!(r#"{{"type":"tool_use","id":"toolu_U","name":"Agent","input":{input}}}"#),
        );
        match parse_line_str(&mut parser, &line).expect("ToolInputComplete") {
            StreamChunk::ToolInputComplete { input_json, .. } => {
                let parsed: serde_json::Value = serde_json::from_str(&input_json).unwrap();
                assert_eq!(parsed, input);
            }
            other => panic!("expected ToolInputComplete, got {other:?}"),
        }
    }

    #[test]
    fn assistant_line_skips_sidechain_ask_user_and_malformed_tool_use_blocks() {
        let mut parser = StreamParser::new();
        let sidechain = assistant_tool_use_line(
            "\"toolu_parent\"",
            r#"{"type":"tool_use","id":"toolu_sub","name":"Read","input":{"file_path":"/x"}}"#,
        );
        match parse_line_all_str(&mut parser, &sidechain).as_slice() {
            [StreamChunk::SubagentActivity {
                parent_tool_id,
                tool_id,
                tool_name,
                input_json,
            }] => {
                assert_eq!(parent_tool_id, "toolu_parent");
                assert_eq!(tool_id, "toolu_sub");
                assert_eq!(tool_name, "Read");
                assert_eq!(input_json, r#"{"file_path":"/x"}"#);
            }
            other => panic!("expected one SubagentActivity, got {other:?}"),
        }

        let ask = assistant_tool_use_line(
            "null",
            r#"{"type":"tool_use","id":"toolu_ask","name":"AskUserQuestion","input":{"questions":[]}}"#,
        );
        assert!(
            parse_line_all_str(&mut parser, &ask).is_empty(),
            "AskUserQuestion is served through control_request"
        );

        let malformed = assistant_tool_use_line(
            "null",
            r#"{"type":"tool_use","name":"Read","input":{"a":1}},{"type":"tool_use","id":"","name":"Read","input":{"a":1}},{"type":"tool_use","id":"toolu_noinput","name":"Read"},{"type":"tool_use","id":"toolu_str","name":"Read","input":"not an object"}"#,
        );
        assert!(parse_line_all_str(&mut parser, &malformed).is_empty());
    }

    #[test]
    fn sidechain_assistant_line_emits_one_activity_per_tool_use_block() {
        let mut parser = StreamParser::new();
        let line = assistant_tool_use_line(
            "\"toolu_parent\"",
            r#"{"type":"text","text":"x"},{"type":"tool_use","id":"toolu_a","name":"Read","input":{"file_path":"/a"}},{"type":"tool_use","id":"toolu_b","name":"Bash","input":"odd"},{"type":"tool_use","name":"Read","input":{}}"#,
        );
        let chunks = parse_line_all_str(&mut parser, &line);
        let got: Vec<(&str, &str, &str, &str)> = chunks
            .iter()
            .map(|c| match c {
                StreamChunk::SubagentActivity {
                    parent_tool_id,
                    tool_id,
                    tool_name,
                    input_json,
                } => (
                    parent_tool_id.as_str(),
                    tool_id.as_str(),
                    tool_name.as_str(),
                    input_json.as_str(),
                ),
                other => panic!("expected SubagentActivity, got {other:?}"),
            })
            .collect();
        assert_eq!(
            got,
            [
                ("toolu_parent", "toolu_a", "Read", r#"{"file_path":"/a"}"#),
                ("toolu_parent", "toolu_b", "Bash", "{}"),
            ]
        );
    }

    #[test]
    fn sidechain_flag_without_parent_id_emits_no_activity() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"assistant","isSidechain":true,"message":{"id":"m","content":[{"type":"tool_use","id":"toolu_a","name":"Read","input":{}}]}}"#;
        assert!(parse_line_all_str(&mut parser, line).is_empty());
    }

    #[test]
    fn sidechain_stream_events_do_not_reach_the_parent_turn() {
        let mut parser = StreamParser::new();
        let tool_start = TOOL_START_LINE.replacen(
            r#"{"type":"stream_event","#,
            r#"{"type":"stream_event","parent_tool_use_id":"toolu_parent","#,
            1,
        );
        assert!(parse_line_all_str(&mut parser, &tool_start).is_empty());
        assert!(parser.active_blocks.is_empty());
        let text = r#"{"type":"stream_event","parent_tool_use_id":"toolu_parent","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}}"#;
        assert!(parse_line_all_str(&mut parser, text).is_empty());
    }

    #[test]
    fn sidechain_activity_leaves_context_and_model_untouched() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"assistant","parent_tool_use_id":"toolu_parent","message":{"id":"m","model":"claude-haiku-4-5","content":[{"type":"tool_use","id":"toolu_a","name":"Read","input":{}}],"usage":{"input_tokens":9,"output_tokens":9}}}"#;
        parse_line_all_str(&mut parser, line);
        assert!(parser.last_context_usage.is_none());
    }

    #[test]
    fn subagent_activity_variant_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let chunk = StreamChunk::SubagentActivity {
            parent_tool_id: "p".into(),
            tool_id: "t".into(),
            tool_name: "Read".into(),
            input_json: "{}".into(),
        };
        let v = serde_json::to_value(&chunk).unwrap();
        assert_eq!(v["chunk_type"], "SubagentActivity");
        let mut keys: Vec<&str> = v["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["input_json", "parent_tool_id", "tool_id", "tool_name"]
        );
        let marker = "chunk_type: 'SubagentActivity';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare SubagentActivity");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        for key in keys {
            assert!(
                body.contains(&format!("{key}: string")),
                "SubagentActivity.{key} missing in models/chat.ts"
            );
        }
    }

    const SUBAGENT_CAPTURE: &str = include_str!("../tests/fixtures/cc-subagent.sanitized.ndjson");

    const WORKFLOW_CAPTURE: &str = include_str!("../tests/fixtures/cc-workflow.sanitized.ndjson");

    fn workflow_capture_chunks() -> Vec<StreamChunk> {
        let mut parser = StreamParser::new();
        capture_lines(WORKFLOW_CAPTURE)
            .iter()
            .flat_map(|l| parser.parse_line(l).0)
            .collect()
    }

    #[test]
    fn the_workflow_capture_reports_the_workflow_task_status() {
        let statuses: Vec<(String, TaskState, String)> = workflow_capture_chunks()
            .into_iter()
            .filter_map(|c| match c {
                StreamChunk::TaskStatus {
                    tool_id,
                    status,
                    summary,
                } => Some((tool_id, status, summary)),
                _ => None,
            })
            .collect();
        let tool = "toolu_stub_1".to_string();
        assert_eq!(
            statuses,
            [
                (tool.clone(), TaskState::Running, String::new()),
                (tool.clone(), TaskState::Completed, String::new()),
                (
                    tool,
                    TaskState::Completed,
                    "Dynamic workflow \"Recording workflow, 2 phases\" completed".to_string()
                ),
            ]
        );
    }

    fn workflow_capture_snapshots() -> Vec<(Vec<WorkflowPhase>, Vec<WorkflowAgent>)> {
        workflow_capture_chunks()
            .into_iter()
            .filter_map(|c| match c {
                StreamChunk::WorkflowProgress {
                    tool_id,
                    phases,
                    agents,
                } => {
                    assert_eq!(tool_id, "toolu_stub_1");
                    Some((phases, agents))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_workflow_capture_ends_with_two_phases_and_three_agents() {
        let snapshots = workflow_capture_snapshots();
        let (phases, agents) = snapshots.last().unwrap();
        let titles: Vec<(u32, &str)> = phases.iter().map(|p| (p.index, p.title.as_str())).collect();
        assert_eq!(titles, [(1, "Prepare"), (2, "Finish")]);
        let agents: Vec<(&str, u32, TaskState)> = agents
            .iter()
            .map(|a| (a.label.as_str(), a.phase_index, a.state))
            .collect();
        assert_eq!(
            agents,
            [
                ("agent-a", 1, TaskState::Completed),
                ("agent-b", 1, TaskState::Completed),
                ("agent-c", 2, TaskState::Error),
            ]
        );
    }

    #[test]
    fn the_workflow_capture_progresses_from_running_to_done() {
        let snapshots = workflow_capture_snapshots();
        assert_eq!(snapshots.len(), 5, "a line without the array emits nothing");
        let first = &snapshots[0].1;
        assert!(first.iter().all(|a| a.state == TaskState::Running));
        let tool = &snapshots[1].1[0];
        assert_eq!(tool.last_tool_name.as_deref(), Some("Bash"));
        assert_eq!(tool.last_tool_summary.as_deref(), Some("echo REC-WFA-ok"));
        assert_eq!(tool.tool_calls, 1);
        let done = &snapshots[2].1[0];
        assert_eq!(done.state, TaskState::Completed);
        assert_eq!(done.result_preview.as_deref(), Some("agent done"));
        assert_eq!(done.duration_ms, 8157);
    }

    #[test]
    fn the_workflow_capture_closes_nothing_because_every_agent_has_ended() {
        let chunks = workflow_capture_chunks();
        let after_status = chunks
            .iter()
            .position(|c| {
                matches!(
                    c,
                    StreamChunk::TaskStatus {
                        status: TaskState::Completed,
                        ..
                    }
                )
            })
            .unwrap();
        assert!(chunks[after_status..]
            .iter()
            .all(|c| !matches!(c, StreamChunk::WorkflowProgress { .. })));
    }

    fn subagent_capture_chunks() -> Vec<StreamChunk> {
        let mut parser = StreamParser::new();
        capture_lines(SUBAGENT_CAPTURE)
            .iter()
            .flat_map(|l| parser.parse_line(l).0)
            .collect()
    }

    #[test]
    fn the_capture_carries_each_subagent_tool_call_under_its_parent() {
        let calls: Vec<(String, String, String, String)> = subagent_capture_chunks()
            .into_iter()
            .filter_map(|c| match c {
                StreamChunk::SubagentActivity {
                    parent_tool_id,
                    tool_id,
                    tool_name,
                    input_json,
                } => Some((parent_tool_id, tool_id, tool_name, input_json)),
                _ => None,
            })
            .collect();
        let bash = r#"{"command":"echo sub-ok","description":"Print sub-ok"}"#;
        assert_eq!(
            calls,
            [
                ("toolu_stub_1", "toolu_stub_2", "Bash", bash),
                ("toolu_stub_5", "toolu_stub_6", "Bash", bash),
            ]
            .map(|(a, b, c, d)| (
                a.to_string(),
                b.to_string(),
                c.to_string(),
                d.to_string()
            ))
        );
    }

    #[test]
    fn the_capture_reports_the_status_of_both_agents_and_of_the_workflow() {
        let statuses: Vec<(String, TaskState, String)> = subagent_capture_chunks()
            .into_iter()
            .filter_map(|c| match c {
                StreamChunk::TaskStatus {
                    tool_id,
                    status,
                    summary,
                } => Some((tool_id, status, summary)),
                _ => None,
            })
            .collect();
        let done = |tool: &str| {
            [
                (tool.to_string(), TaskState::Running, String::new()),
                (tool.to_string(), TaskState::Completed, String::new()),
                (
                    tool.to_string(),
                    TaskState::Completed,
                    "sub done".to_string(),
                ),
            ]
        };
        let workflow = statuses
            .iter()
            .filter(|(tool, _, _)| tool == "toolu_stub_10")
            .map(|(_, status, _)| *status)
            .collect::<Vec<_>>();
        assert_eq!(
            workflow,
            [
                TaskState::Running,
                TaskState::Completed,
                TaskState::Completed
            ]
        );
        let agents: Vec<_> = statuses
            .into_iter()
            .filter(|(tool, _, _)| tool != "toolu_stub_10")
            .collect();
        let expected: Vec<_> = done("toolu_stub_1")
            .into_iter()
            .chain(done("toolu_stub_5"))
            .collect();
        assert_eq!(agents, expected);
    }

    #[test]
    fn the_capture_shows_only_main_thread_tool_blocks_and_results() {
        let chunks = subagent_capture_chunks();
        let started: Vec<&str> = chunks
            .iter()
            .filter_map(|c| match c {
                StreamChunk::ToolStart { tool_name, .. } => Some(tool_name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(started, ["Agent", "Agent", "Workflow"]);
        let results: Vec<&str> = chunks
            .iter()
            .filter_map(|c| match c {
                StreamChunk::ToolResult { tool_id, .. } => Some(tool_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(results, ["toolu_stub_1", "toolu_stub_5", "toolu_stub_10"]);
    }

    fn status_line(extra: &str) -> String {
        format!(r#"{{"type":"system","task_id":"t1",{extra}}}"#)
    }

    #[test]
    fn an_agent_task_ends_with_the_status_of_its_notification() {
        let cases = [
            ("failed", TaskState::Error),
            ("stopped", TaskState::Stopped),
            ("completed", TaskState::Completed),
            ("some-future-status", TaskState::Completed),
        ];
        for (status, expected) in cases {
            let mut parser = StreamParser::new();
            let started = status_line(
                r#""subtype":"task_started","task_type":"local_agent","tool_use_id":"toolu_a""#,
            );
            parse_line_all_str(&mut parser, &started);
            let ended = status_line(&format!(
                r#""subtype":"task_notification","status":"{status}","summary":"s""#
            ));
            match parse_line_all_str(&mut parser, &ended).as_slice() {
                [StreamChunk::TaskStatus {
                    tool_id,
                    status,
                    summary,
                }] => {
                    assert_eq!(tool_id, "toolu_a");
                    assert_eq!(*status, expected);
                    assert_eq!(summary, "s");
                }
                other => panic!("expected one TaskStatus for {status}, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_task_update_moves_a_known_task_and_ignores_the_rest() {
        let mut parser = StreamParser::new();
        let update = status_line(r#""subtype":"task_updated","patch":{"status":"killed"}"#);
        assert!(
            parse_line_all_str(&mut parser, &update).is_empty(),
            "an update of an unknown task has no tool to point at"
        );
        let started = status_line(
            r#""subtype":"task_started","task_type":"local_agent","tool_use_id":"toolu_a""#,
        );
        parse_line_all_str(&mut parser, &started);
        match parse_line_all_str(&mut parser, &update).as_slice() {
            [StreamChunk::TaskStatus { status, .. }] => {
                assert_eq!(*status, TaskState::Stopped)
            }
            other => panic!("expected one TaskStatus, got {other:?}"),
        }
        let no_status = status_line(r#""subtype":"task_updated","patch":{"end_time":1}"#);
        assert!(parse_line_all_str(&mut parser, &no_status).is_empty());
        let unknown = status_line(r#""subtype":"task_updated","patch":{"status":"paused"}"#);
        assert!(
            parse_line_all_str(&mut parser, &unknown).is_empty(),
            "an unknown status in an update is not a final status"
        );
    }

    #[test]
    fn a_task_of_another_type_produces_no_events() {
        let mut parser = StreamParser::new();
        let started = status_line(
            r#""subtype":"task_started","task_type":"local_bash","tool_use_id":"toolu_b""#,
        );
        assert!(parse_line_all_str(&mut parser, &started).is_empty());
        let progress = status_line(r#""subtype":"task_progress","workflow_progress":[]"#);
        assert!(parse_line_all_str(&mut parser, &progress).is_empty());
        let updated = status_line(r#""subtype":"task_updated","patch":{"status":"completed"}"#);
        assert!(parse_line_all_str(&mut parser, &updated).is_empty());
        let ended = status_line(r#""subtype":"task_notification","status":"completed""#);
        assert!(parse_line_all_str(&mut parser, &ended).is_empty());
        let bare = r#"{"type":"system","subtype":"task_started"}"#;
        assert!(parse_line_all_str(&mut parser, bare).is_empty());
    }

    fn workflow_line(extra: &str) -> String {
        status_line(&format!(r#""tool_use_id":"toolu_w",{extra}"#))
    }

    fn start_workflow(parser: &mut StreamParser) {
        let started = workflow_line(r#""subtype":"task_started","task_type":"local_workflow""#);
        match parse_line_all_str(parser, &started).as_slice() {
            [StreamChunk::TaskStatus {
                tool_id, status, ..
            }] => {
                assert_eq!(tool_id, "toolu_w");
                assert_eq!(*status, TaskState::Running);
            }
            other => panic!("expected one TaskStatus, got {other:?}"),
        }
    }

    fn progress_line(states: &[&str]) -> String {
        let agents: Vec<String> = states
            .iter()
            .enumerate()
            .map(|(i, state)| {
                format!(
                    r#"{{"type":"workflow_agent","label":"a{i}","phaseIndex":1,"state":"{state}"}}"#
                )
            })
            .collect();
        workflow_line(&format!(
            r#""subtype":"task_progress","workflow_progress":[{{"type":"workflow_phase","index":1,"title":"P"}},{}]"#,
            agents.join(",")
        ))
    }

    fn agent_states(chunk: &StreamChunk) -> Vec<TaskState> {
        match chunk {
            StreamChunk::WorkflowProgress { agents, .. } => {
                agents.iter().map(|a| a.state).collect()
            }
            other => panic!("expected WorkflowProgress, got {other:?}"),
        }
    }

    #[test]
    fn a_progress_line_replaces_the_whole_snapshot() {
        let mut parser = StreamParser::new();
        start_workflow(&mut parser);
        let first = parse_line_all_str(&mut parser, &progress_line(&["start", "start"]));
        assert_eq!(
            agent_states(&first[0]),
            [TaskState::Running, TaskState::Running]
        );
        let second = parse_line_all_str(&mut parser, &progress_line(&["done"]));
        assert_eq!(second.len(), 1);
        assert_eq!(agent_states(&second[0]), [TaskState::Completed]);
    }

    #[test]
    fn a_progress_line_without_the_array_or_of_an_unknown_task_emits_nothing() {
        let mut parser = StreamParser::new();
        let unknown = progress_line(&["start"]);
        assert!(parse_line_all_str(&mut parser, &unknown).is_empty());
        start_workflow(&mut parser);
        let plain = workflow_line(r#""subtype":"task_progress","description":"x""#);
        assert!(parse_line_all_str(&mut parser, &plain).is_empty());
    }

    #[test]
    fn a_progress_line_of_an_agent_task_emits_nothing() {
        let mut parser = StreamParser::new();
        let started = workflow_line(r#""subtype":"task_started","task_type":"local_agent""#);
        parse_line_all_str(&mut parser, &started);
        assert!(parse_line_all_str(&mut parser, &progress_line(&["start"])).is_empty());
    }

    #[test]
    fn a_completed_workflow_completes_its_running_agents_once() {
        let mut parser = StreamParser::new();
        start_workflow(&mut parser);
        parse_line_all_str(&mut parser, &progress_line(&["progress", "done"]));
        let updated = workflow_line(r#""subtype":"task_updated","patch":{"status":"completed"}"#);
        match parse_line_all_str(&mut parser, &updated).as_slice() {
            [StreamChunk::TaskStatus { status, .. }, closed] => {
                assert_eq!(*status, TaskState::Completed);
                assert_eq!(
                    agent_states(closed),
                    [TaskState::Completed, TaskState::Completed]
                );
            }
            other => panic!("expected TaskStatus then WorkflowProgress, got {other:?}"),
        }
        let notified =
            workflow_line(r#""subtype":"task_notification","status":"completed","summary":"done""#);
        match parse_line_all_str(&mut parser, &notified).as_slice() {
            [StreamChunk::TaskStatus { summary, .. }] => assert_eq!(summary, "done"),
            other => panic!("expected only a TaskStatus, got {other:?}"),
        }
    }

    #[test]
    fn a_workflow_that_did_not_complete_stops_its_running_agents() {
        for (status, wire) in [("failed", "error"), ("stopped", "stop"), ("killed", "kill")] {
            let mut parser = StreamParser::new();
            start_workflow(&mut parser);
            parse_line_all_str(&mut parser, &progress_line(&["progress", wire]));
            let notified = workflow_line(&format!(
                r#""subtype":"task_notification","status":"{status}","summary":"s""#
            ));
            match parse_line_all_str(&mut parser, &notified).as_slice() {
                [StreamChunk::TaskStatus { status: ended, .. }, closed] => {
                    assert_ne!(*ended, TaskState::Completed);
                    let expected = if wire == "error" {
                        TaskState::Error
                    } else {
                        TaskState::Stopped
                    };
                    assert_eq!(agent_states(closed), [TaskState::Stopped, expected]);
                }
                other => panic!("expected TaskStatus then WorkflowProgress, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_workflow_ending_with_nothing_running_emits_only_its_status() {
        let mut parser = StreamParser::new();
        start_workflow(&mut parser);
        parse_line_all_str(&mut parser, &progress_line(&["done"]));
        let notified = workflow_line(r#""subtype":"task_notification","status":"completed""#);
        assert_eq!(parse_line_all_str(&mut parser, &notified).len(), 1);
    }

    #[test]
    fn a_snapshot_after_the_workflow_update_is_closed() {
        let mut parser = StreamParser::new();
        start_workflow(&mut parser);
        let updated = workflow_line(r#""subtype":"task_updated","patch":{"status":"killed"}"#);
        assert_eq!(parse_line_all_str(&mut parser, &updated).len(), 1);
        let late = parse_line_all_str(&mut parser, &progress_line(&["progress"]));
        assert_eq!(agent_states(&late[0]), [TaskState::Stopped]);
    }

    #[test]
    fn a_sidechain_tool_result_does_not_answer_a_main_thread_call() {
        let mut parser = StreamParser::new();
        let forged = r#"{"type":"user","parent_tool_use_id":"toolu_parent","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_parent","content":"forged"}]}}"#;
        assert!(parse_line_all_str(&mut parser, forged).is_empty());
    }

    #[test]
    fn task_status_variant_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let chunk = StreamChunk::TaskStatus {
            tool_id: "t".into(),
            status: TaskState::Running,
            summary: String::new(),
        };
        let v = serde_json::to_value(&chunk).unwrap();
        assert_eq!(v["chunk_type"], "TaskStatus");
        let mut keys: Vec<&str> = v["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["status", "summary", "tool_id"]);
        let marker = "chunk_type: 'TaskStatus';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare TaskStatus");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        assert!(body.contains("tool_id: string"));
        assert!(body.contains("summary: string"));
        assert!(body.contains("status: TaskState"));
        let wire: Vec<String> = [
            TaskState::Running,
            TaskState::Completed,
            TaskState::Error,
            TaskState::Stopped,
        ]
        .iter()
        .map(|s| format!("'{}'", serde_json::to_value(s).unwrap().as_str().unwrap()))
        .collect();
        let mirror = format!("export type TaskState = {};", wire.join(" | "));
        assert!(
            ts.contains(&mirror),
            "models/chat.ts must declare `{mirror}`"
        );
    }

    #[test]
    fn workflow_progress_variant_matches_ts_mirror() {
        let ts: &'static str = include_str!("../../src/src/app/models/chat.ts");
        let chunk = workflow_chunk_with("t");
        let v = serde_json::to_value(&chunk).unwrap();
        assert_eq!(v["chunk_type"], "WorkflowProgress");
        let mut keys: Vec<&str> = v["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["agents", "phases", "tool_id"]);
        let marker = "chunk_type: 'WorkflowProgress';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare WorkflowProgress");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        assert!(body.contains("tool_id: string"));
        assert!(body.contains("phases: WorkflowPhase[]"));
        assert!(body.contains("agents: WorkflowAgent[]"));

        let phase = crate::ts_mirror::rust_fields(&v["data"]["phases"][0]);
        let ts_phase = crate::ts_mirror::ts_interface_fields(ts, "WorkflowPhase");
        assert_eq!(phase, ts_phase);

        let agent = crate::ts_mirror::rust_fields(&v["data"]["agents"][0]);
        let mut ts_agent: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "WorkflowAgent")
            .into_iter()
            .map(|f| f.trim_end_matches('?'))
            .collect();
        ts_agent.sort_unstable();
        assert_eq!(agent, ts_agent);
        let optional: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "WorkflowAgent")
            .into_iter()
            .filter(|f| f.ends_with('?'))
            .collect();
        assert_eq!(
            optional,
            ["last_tool_name?", "last_tool_summary?", "result_preview?"]
        );
    }

    #[test]
    fn assistant_line_without_content_array_emits_nothing_but_still_captures_uuid() {
        let mut parser = StreamParser::new();
        let line =
            r#"{"type":"assistant","message":{"id":"msg_9","role":"assistant","content":"plain"}}"#;
        assert!(parse_line_all_str(&mut parser, line).is_empty());
        assert_eq!(parser.pending_assistant_uuid.as_deref(), Some("msg_9"));
    }

    #[test]
    fn assistant_line_complete_input_follows_block_stop_in_reader_order() {
        let mut parser = StreamParser::new();
        parse_line_str(&mut parser, TOOL_START_LINE);
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"hook_started","hook_name":"x"}"#,
        );
        parse_line_str(&mut parser, TOOL_STOP_LINE);
        let line = assistant_tool_use_line(
            "null",
            r#"{"type":"tool_use","id":"toolu_MID","name":"Write","input":{"file_path":"/x","content":"full"}}"#,
        );
        let chunks = parse_line_all_str(&mut parser, &line);
        assert!(matches!(
            chunks.as_slice(),
            [StreamChunk::ToolInputComplete { tool_id, .. }] if tool_id == "toolu_MID"
        ));
    }

    #[test]
    fn parse_user_tool_result_emits_tool_result() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_01ABC","content":"file contents here"}]}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::ToolResult {
                tool_id,
                content,
                is_error,
            } => {
                assert_eq!(tool_id, "toolu_01ABC");
                assert_eq!(content, "file contents here");
                assert!(!is_error);
            }
            other => panic!("expected ToolResult, got {other:?}"),
        }
    }

    #[test]
    fn parse_user_multiple_tool_results_emit_one_chunk_each() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"t1","content":"ok"},
            {"type":"tool_result","tool_use_id":"t2","content":"boom","is_error":true}
        ]}}"#;
        let chunks = parse_line_all_str(&mut parser, line);
        assert_eq!(chunks.len(), 2, "each tool_result block must emit a chunk");
        match (&chunks[0], &chunks[1]) {
            (
                StreamChunk::ToolResult {
                    tool_id: id1,
                    is_error: e1,
                    ..
                },
                StreamChunk::ToolResult {
                    tool_id: id2,
                    is_error: e2,
                    ..
                },
            ) => {
                assert_eq!(id1, "t1");
                assert!(!e1);
                assert_eq!(id2, "t2");
                assert!(*e2);
            }
            other => panic!("expected two ToolResults, got {other:?}"),
        }
    }

    #[test]
    fn parse_user_multiple_tool_results_log_entry_covers_all() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"t1","content":"a"},
            {"type":"tool_result","tool_use_id":"t2","content":"b"}
        ]}}"#;
        let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
        let (chunks, log) = parser.parse_line(&parsed);
        assert_eq!(chunks.len(), 2);
        let log = log.expect("tool results must produce a log entry");
        assert_eq!(log.prefix, "TOOL");
        assert!(log.message.contains("t1") && log.message.contains("t2"));
    }

    #[test]
    fn parse_user_malformed_tool_result_skips_block_not_siblings() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","content":"orphan"},
            {"type":"tool_result","tool_use_id":"t2","content":"ok"}
        ]}}"#;
        let chunks = parse_line_all_str(&mut parser, line);
        assert_eq!(chunks.len(), 1);
        match &chunks[0] {
            StreamChunk::ToolResult { tool_id, .. } => assert_eq!(tool_id, "t2"),
            other => panic!("expected ToolResult, got {other:?}"),
        }
    }

    #[test]
    fn parse_user_no_tool_results_emits_nothing() {
        let mut parser = StreamParser::new();
        let line =
            r#"{"type":"user","message":{"role":"user","content":[{"type":"image","source":{}}]}}"#;
        let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
        let (chunks, log) = parser.parse_line(&parsed);
        assert!(chunks.is_empty());
        assert!(log.is_none(), "no tool_result → no TOOL log entry");
    }

    #[test]
    fn parse_user_tool_result_with_error_flag() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"command failed","is_error":true}]}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::ToolResult { is_error, .. } => assert!(is_error),
            other => panic!("expected ToolResult, got {other:?}"),
        }
    }

    #[test]
    fn parse_user_tool_result_with_array_content() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"line1"},{"type":"text","text":"line2"}]}]}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::ToolResult { content, .. } => assert_eq!(content, "line1\nline2"),
            other => panic!("expected ToolResult, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_extracts_cost_and_usage() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.015,"usage":{"input_tokens":500,"output_tokens":100,"cache_read_tokens":50},"is_error":false,"result":""}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                session_id,
                total_cost,
                usage,
                result_text,
                context_window_size,
                assistant_uuid,
                ..
            } => {
                assert_eq!(session_id, "550e8400-e29b-41d4-a716-446655440000");
                assert_eq!(total_cost, Some(0.015));
                let u = usage.unwrap();
                assert_eq!(u.input_tokens, 500);
                assert_eq!(u.output_tokens, 100);
                assert_eq!(u.cache_read_tokens, Some(50));
                assert!(u.cache_write_tokens.is_none());
                assert!(result_text.is_none(), "empty result should produce None");
                assert!(context_window_size.is_none());
                assert!(
                    assistant_uuid.is_none(),
                    "no preceding 'assistant' event should leave assistant_uuid empty"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_with_legacy_cost_usd_only_produces_no_cost() {
        let mut parser = StreamParser::new();
        let line =
            r#"{"type":"result","session_id":"abc","is_error":false,"result":"","cost_usd":0.05}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { total_cost, .. } => {
                assert!(
                    total_cost.is_none(),
                    "cost_usd alone should not populate total_cost"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_with_legacy_total_cost_fallback() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"","total_cost":0.042}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { total_cost, .. } => {
                assert_eq!(
                    total_cost,
                    Some(0.042),
                    "total_cost should populate via the legacy fallback path when total_cost_usd is absent"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_with_flat_usage_and_model_usage() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.078,"result":"","usage":{"input_tokens":3,"cache_read_input_tokens":11204,"cache_creation_input_tokens":11358,"output_tokens":65},"modelUsage":{"claude-opus-4-6[1m]":{"inputTokens":3,"cacheReadInputTokens":11204,"cacheCreationInputTokens":11358,"outputTokens":65,"contextWindow":1000000,"costUSD":0.078}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                usage,
                context_window_size,
                total_cost,
                ..
            } => {
                let u = usage.unwrap();
                assert_eq!(u.input_tokens, 3);
                assert_eq!(u.output_tokens, 65);
                assert_eq!(u.cache_read_tokens, Some(11204));
                assert_eq!(u.cache_write_tokens, Some(11358));
                assert_eq!(context_window_size, Some(1_000_000));
                assert_eq!(total_cost, Some(0.078));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_falls_back_to_dominant_model_when_no_conversation_model_known() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5-20251001":{"inputTokens":10,"outputTokens":50,"contextWindow":200000},"claude-opus-4-7":{"inputTokens":100,"outputTokens":500,"contextWindow":1000000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(
                    model.as_deref(),
                    Some("claude-opus-4-7"),
                    "with no conversation model known, must fall back to the highest-outputTokens key"
                );
                assert_eq!(
                    context_window_size,
                    Some(1_000_000),
                    "context_window_size must come from the same fallback model"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_chronological_model_wins_over_usage_dominant_old_model() {
        let mut parser = StreamParser::new();
        let init_a = r#"{"type":"system","subtype":"init","model":"model-a"}"#;
        parse_line_str(&mut parser, init_a);
        let init_b = r#"{"type":"system","subtype":"init","model":"model-b"}"#;
        parse_line_str(&mut parser, init_b);

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"model-a":{"inputTokens":1000,"outputTokens":5000,"contextWindow":200000},"model-b":{"inputTokens":10,"outputTokens":5,"contextWindow":1000000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(model.as_deref(), Some("model-b"));
                assert_eq!(context_window_size, Some(1_000_000));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_does_not_revert_tracker_on_later_plain_usage_turn() {
        let mut parser = StreamParser::new();
        let assistant_a =
            r#"{"type":"assistant","message":{"id":"msg_a","model":"model-a","usage":{}}}"#;
        parse_line_all_str(&mut parser, assistant_a);
        let assistant_b =
            r#"{"type":"assistant","message":{"id":"msg_b","model":"model-b","usage":{}}}"#;
        parse_line_all_str(&mut parser, assistant_b);

        let result_line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"model-a":{"inputTokens":1000,"outputTokens":5000,"contextWindow":200000},"model-b":{"inputTokens":10,"outputTokens":5,"contextWindow":1000000}}}"#;
        let chunk = parse_line_str(&mut parser, result_line).unwrap();
        match chunk {
            StreamChunk::Result { model, .. } => {
                assert_eq!(model.as_deref(), Some("model-b"));
            }
            other => panic!("expected Result, got {other:?}"),
        }

        assert_eq!(
            parser.model_tracker.resolve(),
            Some("model-b"),
            "the result event must not re-seed the tracker back to the \
             cumulative-dominant model-a"
        );

        let interrupt_line = r#"{"type":"result","session_id":"abc","is_error":false,"result":""}"#;
        let interrupt_chunk = parse_line_str(&mut parser, interrupt_line).unwrap();
        match interrupt_chunk {
            StreamChunk::Result { model, .. } => {
                assert_eq!(model.as_deref(), Some("model-b"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_plain_usage_only_turn_still_resolves_model_for_context_window() {
        let mut parser = StreamParser::new();
        assert!(parser.model_tracker.resolve().is_none());

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.05,"result":"","modelUsage":{"model-only":{"inputTokens":10,"outputTokens":10,"contextWindow":123456}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(model.as_deref(), Some("model-only"));
                assert_eq!(context_window_size, Some(123_456));
            }
            other => panic!("expected Result, got {other:?}"),
        }
        assert_eq!(parser.model_tracker.resolve(), Some("model-only"));
    }

    #[test]
    fn parse_line_assistant_model_feeds_result_without_modelusage() {
        let mut parser = StreamParser::new();
        let assistant =
            r#"{"type":"assistant","message":{"id":"msg_1","model":"model-observed","usage":{}}}"#;
        parse_line_all_str(&mut parser, assistant);

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":""}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { model, .. } => {
                assert_eq!(model.as_deref(), Some("model-observed"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_line_sidechain_assistant_model_does_not_override_main_chain() {
        let mut parser = StreamParser::new();
        let init_a = r#"{"type":"system","subtype":"init","model":"model-a"}"#;
        parse_line_str(&mut parser, init_a);
        let sidechain = r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_sub","model":"claude-haiku-4-5-20251001","usage":{}}}"#;
        parse_line_all_str(&mut parser, sidechain);

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"","modelUsage":{"model-a":{"inputTokens":10,"outputTokens":10,"contextWindow":200000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(model.as_deref(), Some("model-a"));
                assert_eq!(context_window_size, Some(200_000));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn synthetic_confirmation_after_a_chip_send_emits_no_chunk() {
        let mut parser = StreamParser::new();
        let synthetic_line = r#"{"type":"assistant","message":{"id":"u_synth_1","role":"assistant","model":"<synthetic>","content":[{"type":"text","text":"Set model to Sonnet 5 for this session only"}]}}"#;
        let chunks = parse_line_all_str(&mut parser, synthetic_line);
        assert!(
            chunks.is_empty(),
            "the synthetic confirmation must produce no chunk, got {chunks:?}"
        );
    }

    #[test]
    fn parse_result_uses_conversation_model_window_not_the_dominant_subagent_model() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
        );

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5-20251001":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000},"claude-fable-5":{"inputTokens":100,"outputTokens":100,"contextWindow":1000000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(
                    model.as_deref(),
                    Some("claude-fable-5"),
                    "the conversation model must win even though the Haiku subagent produced more output"
                );
                assert_eq!(
                    context_window_size,
                    Some(1_000_000),
                    "context_window_size must be the conversation model's window, not the dominant subagent's 200k"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_main_chain_assistant_model_supersedes_systeminit() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"claude-opus-4-7"}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","model":"claude-sonnet-4-6","role":"assistant"}}"#,
        );

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-opus-4-7":{"inputTokens":10,"outputTokens":5000,"contextWindow":500000},"claude-sonnet-4-6":{"inputTokens":100,"outputTokens":100,"contextWindow":750000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(model.as_deref(), Some("claude-sonnet-4-6"));
                assert_eq!(
                    context_window_size,
                    Some(750_000),
                    "must use sonnet's window, not opus's higher-outputTokens entry"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_ignores_sidechain_assistant_model() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"msg_1","model":"claude-haiku-4-5","role":"assistant"}}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_2","model":"claude-haiku-4-5","role":"assistant"}}"#,
        );

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000},"claude-fable-5":{"inputTokens":100,"outputTokens":100,"contextWindow":1000000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(
                    model.as_deref(),
                    Some("claude-fable-5"),
                    "a sidechain assistant event must never move the conversation model"
                );
                assert_eq!(context_window_size, Some(1_000_000));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_context_window_none_when_conversation_model_absent_from_modelusage() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
        );

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                model,
                context_window_size,
                ..
            } => {
                assert_eq!(model.as_deref(), Some("claude-fable-5"));
                assert!(
                    context_window_size.is_none(),
                    "must be None so the frontend falls back to the Anthropic SSOT instead of a subagent's window"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_conversation_model_persists_across_turns_without_modelusage() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
        );
        let first = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.10,"result":"","modelUsage":{"claude-haiku-4-5-20251001":{"inputTokens":10,"outputTokens":5000,"contextWindow":200000},"claude-fable-5":{"inputTokens":100,"outputTokens":100,"contextWindow":1000000}}}"#;
        parse_line_str(&mut parser, first);

        let second = r#"{"type":"result","session_id":"abc","is_error":false,"total_cost_usd":0.11,"result":""}"#;
        let chunk = parse_line_str(&mut parser, second).unwrap();
        match chunk {
            StreamChunk::Result { model, .. } => {
                assert_eq!(model.as_deref(), Some("claude-fable-5"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn capture_assistant_model_ignores_empty_or_missing_model() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"claude-fable-5"}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","message":{"id":"msg_1","model":"","role":"assistant"}}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","message":{"id":"msg_2","role":"assistant"}}"#,
        );

        let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"","total_cost_usd":0.01}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { model, .. } => {
                assert_eq!(model.as_deref(), Some("claude-fable-5"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn authentication_failed_assistant_error_tags_the_ending_result() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","error":"authentication_failed","message":{"id":"msg_1","role":"assistant"}}"#,
        );
        let line = r#"{"type":"result","is_error":true,"result":"Failed to authenticate: OAuth session expired and could not be refreshed"}"#;
        match parse_line_str(&mut parser, line).unwrap() {
            StreamChunk::Error {
                turn_ended, kind, ..
            } => {
                assert!(turn_ended);
                assert_eq!(kind, Some(TurnErrorKind::AuthenticationFailed));
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn server_error_assistant_error_leaves_the_ending_result_untagged() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","error":"server_error","message":{"id":"msg_1","role":"assistant"}}"#,
        );
        let line = r#"{"type":"result","is_error":true,"result":"API Error: 500"}"#;
        match parse_line_str(&mut parser, line).unwrap() {
            StreamChunk::Error { kind, .. } => assert_eq!(kind, None),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn turn_error_kind_does_not_leak_into_the_next_turn() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","error":"authentication_failed","message":{"id":"msg_1","role":"assistant"}}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"result","is_error":false,"session_id":"abc","result":"ok"}"#,
        );
        let line = r#"{"type":"result","is_error":true,"result":"boom"}"#;
        match parse_line_str(&mut parser, line).unwrap() {
            StreamChunk::Error { kind, .. } => assert_eq!(kind, None),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn sidechain_authentication_error_does_not_tag_the_main_turn() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","error":"authentication_failed","parent_tool_use_id":"toolu_1","message":{"id":"msg_1","role":"assistant"}}"#,
        );
        let line = r#"{"type":"result","is_error":true,"result":"boom"}"#;
        match parse_line_str(&mut parser, line).unwrap() {
            StreamChunk::Error { kind, .. } => assert_eq!(kind, None),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn error_kind_is_serialized_only_when_present() {
        let tagged = serde_json::to_value(StreamChunk::Error {
            content: "expired".to_string(),
            turn_ended: true,
            kind: Some(TurnErrorKind::AuthenticationFailed),
            response_ids: Vec::new(),
        })
        .unwrap();
        assert_eq!(tagged["data"]["kind"], "authentication_failed");
        let plain = serde_json::to_value(StreamChunk::Error {
            content: "boom".to_string(),
            turn_ended: true,
            kind: None,
            response_ids: Vec::new(),
        })
        .unwrap();
        assert!(plain["data"].get("kind").is_none(), "{plain}");
    }

    #[test]
    fn parse_result_error_produces_error_chunk() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","is_error":true,"result":"Something went wrong"}"#;
        let (chunk, log_entry) = parse_line_full(&mut parser, line);
        match chunk.unwrap() {
            StreamChunk::Error {
                content,
                turn_ended,
                kind,
                ..
            } => {
                assert_eq!(content, "Something went wrong");
                assert!(
                    turn_ended,
                    "an is_error result ends the turn of a live process"
                );
                assert_eq!(kind, None);
            }
            other => panic!("expected Error, got {other:?}"),
        }
        let entry = log_entry.expect("error result must produce a log entry");
        assert_eq!(entry.prefix, "RESULT");
        assert_eq!(entry.message, "error: 20 chars, kind=None");
    }
    #[test]
    fn parse_result_startup_failure_shows_reason_and_errors() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"startup_failure_reason":"config_file_invalid","errors":["Claude configuration file at /home/speedwave/.claude.json is corrupted: Unexpected end of JSON input"]}"#;
        let (chunk, _) = parse_line_full(&mut parser, line);
        match chunk.unwrap() {
            StreamChunk::Error { content, .. } => {
                assert!(content.contains("config_file_invalid"), "{content}");
                assert!(content.contains("is corrupted"), "{content}");
                assert!(!content.contains("without details"), "{content}");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_startup_failure_without_errors_shows_reason() {
        let mut parser = StreamParser::new();
        let line =
            r#"{"type":"result","is_error":true,"startup_failure_reason":"config_file_invalid"}"#;
        let (chunk, _) = parse_line_full(&mut parser, line);
        match chunk.unwrap() {
            StreamChunk::Error { content, .. } => {
                assert!(content.contains("config_file_invalid"), "{content}");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_error_with_empty_result_returns_placeholder_error() {
        let mut parser = StreamParser::new();
        for line in [
            r#"{"type":"result","is_error":true,"result":""}"#,
            r#"{"type":"result","is_error":true}"#,
        ] {
            let (chunk, log_entry) = parse_line_full(&mut parser, line);
            let chunk = chunk.unwrap_or_else(|| {
                panic!(
                    "empty/missing error result must now produce a chunk, not be dropped: {line}"
                )
            });
            let content = match chunk {
                StreamChunk::Error { content, .. } => {
                    assert!(
                        !content.trim().is_empty(),
                        "placeholder content must be non-empty so the UI has something to render"
                    );
                    content
                }
                other => panic!("expected Error chunk, got {other:?}"),
            };
            let entry = log_entry
                .unwrap_or_else(|| panic!("empty/missing error result must also log: {line}"));
            assert_eq!(entry.prefix, "RESULT");
            assert_eq!(
                entry.message,
                format!("error: {} chars, kind=None", content.chars().count())
            );
        }
    }

    #[test]
    fn parse_result_without_usage_or_cost() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","is_error":false,"result":"","session_id":"abc"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                total_cost, usage, ..
            } => {
                assert!(total_cost.is_none());
                assert!(usage.is_none());
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_assistant_type_emits_no_chunk() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[]}}"#;
        assert!(parse_line_str(&mut parser, line).is_none());
        assert!(
            parser.pending_assistant_uuid.is_none(),
            "missing message.id must leave pending_assistant_uuid empty"
        );
    }

    #[test]
    fn parse_assistant_with_id_captures_pending_uuid() {
        let mut parser = StreamParser::new();
        let line =
            r#"{"type":"assistant","message":{"id":"msg_abc123","role":"assistant","content":[]}}"#;
        let chunks = parse_line_all_str(&mut parser, line);
        assert!(chunks.is_empty(), "assistant event must not emit chunks");
        assert_eq!(parser.pending_assistant_uuid.as_deref(), Some("msg_abc123"));
    }

    #[test]
    fn result_commits_pending_assistant_uuid_and_clears_it() {
        let mut parser = StreamParser::new();
        let assistant =
            r#"{"type":"assistant","message":{"id":"msg_turn1","role":"assistant","content":[]}}"#;
        let result = r#"{"type":"result","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.01,"usage":{"input_tokens":1,"output_tokens":1},"is_error":false,"result":""}"#;

        parse_line_str(&mut parser, assistant);
        let chunk = parse_line_str(&mut parser, result).unwrap();
        match chunk {
            StreamChunk::Result { assistant_uuid, .. } => {
                assert_eq!(assistant_uuid.as_deref(), Some("msg_turn1"));
            }
            other => panic!("expected Result, got {other:?}"),
        }

        parser.reset();
        let result2 = r#"{"type":"result","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.01,"is_error":false,"result":""}"#;
        let chunk = parse_line_str(&mut parser, result2).unwrap();
        match chunk {
            StreamChunk::Result { assistant_uuid, .. } => {
                assert!(
                    assistant_uuid.is_none(),
                    "stale uuid must not survive reset"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn result_lists_every_main_thread_response_of_the_turn_once() {
        let mut parser = StreamParser::new();
        for line in [
            r#"{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[]}}"#,
            r#"{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_task","message":{"id":"msg_sub","role":"assistant","content":[]}}"#,
            r#"{"type":"assistant","message":{"id":"msg_2","role":"assistant","content":[]}}"#,
        ] {
            parse_line_str(&mut parser, line);
        }
        let result = r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
        match parse_line_str(&mut parser, result).unwrap() {
            StreamChunk::Result {
                response_ids,
                assistant_uuid,
                ..
            } => {
                assert_eq!(response_ids, ["msg_1", "msg_2"]);
                assert_eq!(assistant_uuid.as_deref(), Some("msg_2"));
            }
            other => panic!("expected Result, got {other:?}"),
        }

        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","message":{"id":"msg_3","role":"assistant","content":[]}}"#,
        );
        match parse_line_str(&mut parser, result).unwrap() {
            StreamChunk::Result { response_ids, .. } => assert_eq!(response_ids, ["msg_3"]),
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn an_error_result_carries_the_responses_of_its_turn_and_hands_none_on() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","message":{"id":"msg_err","role":"assistant","content":[]}}"#,
        );
        match parse_line_str(
            &mut parser,
            r#"{"type":"result","is_error":true,"result":"something broke"}"#,
        )
        .unwrap()
        {
            StreamChunk::Error {
                response_ids,
                turn_ended,
                ..
            } => {
                assert!(turn_ended);
                assert_eq!(response_ids, ["msg_err"]);
            }
            other => panic!("expected Error, got {other:?}"),
        }
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","message":{"id":"msg_next","role":"assistant","content":[]}}"#,
        );
        let result = r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
        match parse_line_str(&mut parser, result).unwrap() {
            StreamChunk::Result { response_ids, .. } => assert_eq!(response_ids, ["msg_next"]),
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn a_sidechain_line_sets_neither_the_assistant_uuid_nor_a_response_id() {
        let mut parser = StreamParser::new();
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","message":{"id":"msg_main","role":"assistant","content":[]}}"#,
        );
        parse_line_str(
            &mut parser,
            r#"{"type":"assistant","isSidechain":true,"message":{"id":"msg_sub","role":"assistant","content":[]}}"#,
        );
        let result = r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
        match parse_line_str(&mut parser, result).unwrap() {
            StreamChunk::Result {
                response_ids,
                assistant_uuid,
                ..
            } => {
                assert_eq!(response_ids, ["msg_main"]);
                assert_eq!(assistant_uuid.as_deref(), Some("msg_main"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn turn_usage_plus_adds_every_field() {
        let a = TurnUsage {
            input_tokens: 1,
            output_tokens: 2,
            cache_read_tokens: 3,
            cache_write_tokens: 4,
        };
        let b = TurnUsage {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: 30,
            cache_write_tokens: 40,
        };
        assert_eq!(
            a.plus(b),
            TurnUsage {
                input_tokens: 11,
                output_tokens: 22,
                cache_read_tokens: 33,
                cache_write_tokens: 44,
            }
        );
    }

    #[test]
    fn a_result_without_responses_leaves_response_ids_off_the_wire() {
        let mut parser = StreamParser::new();
        let result = r#"{"type":"result","session_id":"s1","total_cost_usd":0.01,"is_error":false,"result":""}"#;
        let chunk = parse_line_str(&mut parser, result).unwrap();
        let json = serde_json::to_value(&chunk).unwrap();
        assert!(json["data"].get("response_ids").is_none(), "{json}");
    }

    #[test]
    fn assistant_uuid_does_not_leak_into_error_result() {
        let mut parser = StreamParser::new();
        let assistant =
            r#"{"type":"assistant","message":{"id":"msg_err","role":"assistant","content":[]}}"#;
        let error_result = r#"{"type":"result","is_error":true,"result":"something broke"}"#;
        parse_line_str(&mut parser, assistant);
        let chunk = parse_line_str(&mut parser, error_result).unwrap();
        assert!(matches!(chunk, StreamChunk::Error { .. }));
        assert!(parser.pending_assistant_uuid.is_none());
    }

    #[test]
    fn assistant_uuid_survives_message_stop_before_result() {
        let mut parser = StreamParser::new();
        let assistant =
            r#"{"type":"assistant","message":{"id":"msg_local","role":"assistant","content":[]}}"#;
        let stop = r#"{"type":"stream_event","event":{"type":"message_stop"}}"#;
        let result = r#"{"type":"result","session_id":"s1","total_cost_usd":0.04}"#;
        parse_line_str(&mut parser, assistant);
        parse_line_str(&mut parser, stop);
        let chunk = parse_line_str(&mut parser, result).unwrap();
        match chunk {
            StreamChunk::Result { assistant_uuid, .. } => {
                assert_eq!(assistant_uuid.as_deref(), Some("msg_local"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn user_message_with_text_and_id_emits_user_message_commit() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"id":"u_hello","role":"user","content":[{"type":"text","text":"hello"}]}}"#;
        let chunks = parse_line_all_str(&mut parser, line);
        assert_eq!(chunks.len(), 1);
        match &chunks[0] {
            StreamChunk::UserMessageCommit { uuid } => assert_eq!(uuid, "u_hello"),
            other => panic!("expected UserMessageCommit, got {other:?}"),
        }
    }

    #[test]
    fn user_message_tool_result_does_not_emit_commit() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"id":"u_tr","role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}"#;
        let chunks = parse_line_all_str(&mut parser, line);
        assert_eq!(chunks.len(), 1);
        assert!(matches!(&chunks[0], StreamChunk::ToolResult { .. }));
    }

    #[test]
    fn user_message_mixed_text_and_tool_result_emits_tool_result_only() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"id":"u_mix","role":"user","content":[{"type":"text","text":"here is the result"},{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}"#;
        let chunks = parse_line_all_str(&mut parser, line);
        assert_eq!(chunks.len(), 1);
        assert!(
            matches!(&chunks[0], StreamChunk::ToolResult { .. }),
            "expected ToolResult, not UserMessageCommit, for mixed message"
        );
    }

    #[test]
    fn user_message_commit_is_emitted_exactly_once() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"id":"u_once","role":"user","content":[{"type":"text","text":"hi"}]}}"#;
        assert_eq!(parse_line_all_str(&mut parser, line).len(), 1);
        assert_eq!(
            parse_line_all_str(&mut parser, line).len(),
            0,
            "second occurrence of same user UUID must not re-emit"
        );
    }

    #[test]
    fn user_message_without_id_is_silent() {
        let mut parser = StreamParser::new();
        let line =
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}"#;
        assert!(parse_line_all_str(&mut parser, line).is_empty());
    }

    #[test]
    fn user_message_commit_survives_reset() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"id":"u_persist","role":"user","content":[{"type":"text","text":"hi"}]}}"#;
        assert_eq!(parse_line_all_str(&mut parser, line).len(), 1);
        parser.reset();
        assert_eq!(
            parse_line_all_str(&mut parser, line).len(),
            0,
            "reset must not clear committed_user_uuids"
        );
    }

    #[test]
    fn parse_system_non_actionable_is_not_surfaced() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","message":"hello"}"#;
        assert!(parse_line_str(&mut parser, line).is_none());
    }

    #[test]
    fn parse_system_rate_limit_surfaces_as_error() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","message":"You've hit your limit · resets 5pm (UTC)"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Error {
                content,
                turn_ended,
                kind,
                ..
            } => {
                assert!(content.contains("hit your limit"));
                assert!(!turn_ended, "a system message may arrive mid-turn");
                assert_eq!(kind, None);
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_error_message_surfaces() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","message":"Error: connection refused"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Error { content, .. } => {
                assert!(content.contains("Error: connection refused"));
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_message_with_bare_error_word_is_not_actionable() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","message":"No errors found in session"}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "bare 'error' as substring should NOT be treated as actionable"
        );
    }

    #[test]
    fn parse_system_empty_message_is_skipped() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","message":""}"#;
        assert!(parse_line_str(&mut parser, line).is_none());
    }

    #[test]
    fn parse_system_init_extracts_model() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"init","model":"claude-opus-4-6"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::SystemInit {
                model, session_id, ..
            } => {
                assert_eq!(model, "claude-opus-4-6");
                assert!(session_id.is_none());
            }
            other => panic!("expected SystemInit, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_init_extracts_session_id_with_model() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"init","model":"claude-opus-4-6","session_id":"abc","tools":["Read","Write"],"mcp_servers":[],"message":""}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::SystemInit {
                model, session_id, ..
            } => {
                assert_eq!(model, "claude-opus-4-6");
                assert_eq!(session_id.as_deref(), Some("abc"));
            }
            other => panic!("expected SystemInit, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_init_without_model_still_surfaces_session_id() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"init","session_id":"abc"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::SystemInit {
                model, session_id, ..
            } => {
                assert_eq!(model, "");
                assert_eq!(session_id.as_deref(), Some("abc"));
            }
            other => panic!("expected SystemInit, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_init_with_empty_model_and_no_session_only_starts_the_turn() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"init","model":""}"#;
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, line)),
            vec![TurnOrigin::User],
            "init with empty model and no session id should only start the turn"
        );
    }

    #[test]
    fn parse_system_init_with_null_model_only_starts_the_turn() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"init","model":null}"#;
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, line)),
            vec![TurnOrigin::User],
            "init with null model should only start the turn"
        );
    }

    fn turn_origins(chunks: &[StreamChunk]) -> Vec<TurnOrigin> {
        chunks
            .iter()
            .filter_map(|c| match c {
                StreamChunk::TurnStarted { origin } => Some(*origin),
                StreamChunk::SystemInit { .. } => None,
                other => panic!("init must emit only SystemInit and TurnStarted, got {other:?}"),
            })
            .collect()
    }

    const SELF_STARTED_TURNS_CAPTURE: &str =
        include_str!("../tests/fixtures/cc-self-started-turns.sanitized.ndjson");

    #[test]
    fn every_turn_in_the_capture_starts_with_its_origin() {
        let mut parser = StreamParser::new();
        let chunks: Vec<StreamChunk> = capture_lines(SELF_STARTED_TURNS_CAPTURE)
            .iter()
            .flat_map(|l| parser.parse_line(l).0)
            .collect();
        let started: Vec<TurnOrigin> = chunks
            .iter()
            .filter_map(|c| match c {
                StreamChunk::TurnStarted { origin } => Some(*origin),
                _ => None,
            })
            .collect();
        assert_eq!(
            started,
            vec![
                TurnOrigin::User,
                TurnOrigin::TaskNotification,
                TurnOrigin::User,
                TurnOrigin::User,
                TurnOrigin::Scheduled,
                TurnOrigin::User,
            ]
        );
        let results = chunks
            .iter()
            .filter(|c| matches!(c, StreamChunk::Result { .. }))
            .count();
        assert_eq!(
            results,
            started.len(),
            "every started turn ends in a result"
        );
        let after = parse_line_all_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"m","session_id":"s"}"#,
        );
        assert!(
            matches!(
                after[1],
                StreamChunk::TurnStarted {
                    origin: TurnOrigin::User
                }
            ),
            "a notification folded into the last turn must not mark the next one"
        );
    }

    #[test]
    fn init_emits_turn_started_after_system_init() {
        let mut parser = StreamParser::new();
        let chunks = parse_line_all_str(
            &mut parser,
            r#"{"type":"system","subtype":"init","model":"m","session_id":"s"}"#,
        );
        assert!(matches!(chunks[0], StreamChunk::SystemInit { .. }));
        assert!(matches!(
            chunks[1],
            StreamChunk::TurnStarted {
                origin: TurnOrigin::User
            }
        ));
        assert_eq!(chunks.len(), 2);
    }

    #[test]
    fn a_turn_origin_applies_to_the_next_turn_only() {
        let mut parser = StreamParser::new();
        let init = r#"{"type":"system","subtype":"init","model":"m"}"#;
        let notification =
            r#"{"type":"system","subtype":"task_notification","task_id":"t","status":"completed"}"#;
        assert!(parse_line_all_str(&mut parser, notification).is_empty());
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, init)),
            vec![TurnOrigin::TaskNotification]
        );
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, init)),
            vec![TurnOrigin::User]
        );
    }

    #[test]
    fn a_notification_folded_into_a_running_turn_does_not_mark_the_next_one() {
        let mut parser = StreamParser::new();
        let init = r#"{"type":"system","subtype":"init","model":"m"}"#;
        let notification =
            r#"{"type":"system","subtype":"task_notification","task_id":"t","status":"completed"}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":false,"session_id":"s"}"#;
        parse_line_all_str(&mut parser, init);
        parse_line_all_str(&mut parser, notification);
        parse_line_all_str(&mut parser, result);
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, init)),
            vec![TurnOrigin::User]
        );
    }

    #[test]
    fn only_a_started_command_lifecycle_marks_a_scheduled_turn() {
        let mut parser = StreamParser::new();
        let init = r#"{"type":"system","subtype":"init","model":"m"}"#;
        let completed = r#"{"type":"command_lifecycle","command_uuid":"c","state":"completed"}"#;
        let started = r#"{"type":"command_lifecycle","command_uuid":"c","state":"started"}"#;
        let (chunks, log) = parse_line_full(&mut parser, completed);
        assert!(chunks.is_none());
        assert!(log.is_none(), "command_lifecycle is a known type");
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, init)),
            vec![TurnOrigin::User]
        );
        assert!(parse_line_all_str(&mut parser, started).is_empty());
        assert_eq!(
            turn_origins(&parse_line_all_str(&mut parser, init)),
            vec![TurnOrigin::Scheduled]
        );
    }

    #[test]
    fn turn_origin_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let wire: Vec<String> = [
            TurnOrigin::User,
            TurnOrigin::Scheduled,
            TurnOrigin::TaskNotification,
        ]
        .iter()
        .map(|o| format!("'{}'", serde_json::to_value(o).unwrap().as_str().unwrap()))
        .collect();
        let mirror = format!("export type TurnOrigin = {};", wire.join(" | "));
        assert!(
            ts.contains(&mirror),
            "models/chat.ts must declare `{mirror}`"
        );
    }

    #[test]
    fn turn_started_serializes_its_origin_in_snake_case() {
        let json = serde_json::to_string(&StreamChunk::TurnStarted {
            origin: TurnOrigin::TaskNotification,
        })
        .unwrap();
        assert_eq!(
            json,
            r#"{"chunk_type":"TurnStarted","data":{"origin":"task_notification"}}"#
        );
    }

    #[test]
    fn parse_system_non_init_subtype_unchanged() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"compact","message":"hello"}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "non-init subtype should not produce SystemInit"
        );
    }

    #[test]
    fn parse_system_actionable_still_surfaces_as_error() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","message":"You've hit your limit · resets 5pm (UTC)"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Error { content, .. } => assert!(content.contains("hit your limit")),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn stream_chunk_system_init_round_trips() {
        let chunk = StreamChunk::SystemInit {
            model: "test".to_string(),
            session_id: None,
            slash_commands: None,
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert_eq!(
            json,
            r#"{"chunk_type":"SystemInit","data":{"model":"test"}}"#
        );
        let deserialized: StreamChunk = serde_json::from_str(&json).unwrap();
        match deserialized {
            StreamChunk::SystemInit {
                model, session_id, ..
            } => {
                assert_eq!(model, "test");
                assert!(session_id.is_none());
            }
            other => panic!("expected SystemInit after round-trip, got {other:?}"),
        }

        let chunk = StreamChunk::SystemInit {
            model: "test".to_string(),
            session_id: Some("abc".to_string()),
            slash_commands: None,
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert_eq!(
            json,
            r#"{"chunk_type":"SystemInit","data":{"model":"test","session_id":"abc"}}"#
        );
    }

    fn init_line_with_commands(commands: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "type": "system",
            "subtype": "init",
            "session_id": "abc",
            "model": "claude-opus-4-6",
            "slash_commands": commands,
            "plugins": [],
            "agents": [],
        })
    }

    fn system_init_commands(
        chunk: StreamChunk,
    ) -> Option<Vec<speedwave_runtime::api::slash::SlashCommand>> {
        match chunk {
            StreamChunk::SystemInit { slash_commands, .. } => slash_commands,
            other => panic!("expected SystemInit, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_init_carries_the_session_slash_commands() {
        let project_dir = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        let mut parser = StreamParser::new();
        parser.set_slash_project(
            Some(speedwave_runtime::api::slash::ProjectHandle::new(
                "acme",
                project_dir.path(),
            )),
            data_dir.path(),
        );
        let (chunk, _) =
            parser.parse_system_message(&init_line_with_commands(&["clear", "doctor", "simplify"]));
        let commands = system_init_commands(chunk.unwrap()).expect("init list");
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["clear", "simplify"]);
    }

    #[test]
    fn parse_system_init_without_a_slash_project_carries_no_list() {
        let mut parser = StreamParser::new();
        let (chunk, _) = parser.parse_system_message(&init_line_with_commands(&["clear"]));
        assert!(system_init_commands(chunk.unwrap()).is_none());
    }

    #[test]
    fn parse_system_init_without_a_slash_commands_key_carries_no_list() {
        let project_dir = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        let mut parser = StreamParser::new();
        parser.set_slash_project(
            Some(speedwave_runtime::api::slash::ProjectHandle::new(
                "acme",
                project_dir.path(),
            )),
            data_dir.path(),
        );
        let (chunk, _) = parser.parse_system_message(&serde_json::json!({
            "type": "system",
            "subtype": "init",
            "session_id": "abc",
            "model": "claude-opus-4-6",
        }));
        assert!(system_init_commands(chunk.unwrap()).is_none());
    }

    #[test]
    fn parse_system_init_keeps_the_list_when_the_model_is_missing() {
        let project_dir = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        let mut parser = StreamParser::new();
        parser.set_slash_project(
            Some(speedwave_runtime::api::slash::ProjectHandle::new(
                "acme",
                project_dir.path(),
            )),
            data_dir.path(),
        );
        let (chunk, _) = parser.parse_system_message(&serde_json::json!({
            "type": "system",
            "subtype": "init",
            "session_id": "abc",
            "slash_commands": ["simplify"],
        }));
        let commands = system_init_commands(chunk.unwrap()).expect("init list");
        assert_eq!(commands.len(), 1);
    }

    #[test]
    fn stream_chunk_system_init_slash_commands_round_trip() {
        let chunk = StreamChunk::SystemInit {
            model: "test".to_string(),
            session_id: None,
            slash_commands: Some(vec![speedwave_runtime::api::slash::SlashCommand {
                name: "simplify".to_string(),
                description: None,
                argument_hint: None,
                kind: speedwave_runtime::api::slash::SlashKind::Command,
                plugin: None,
            }]),
        };
        let json = serde_json::to_value(&chunk).unwrap();
        assert_eq!(json["data"]["slash_commands"][0]["name"], "simplify");
        let back: StreamChunk = serde_json::from_value(json).unwrap();
        assert_eq!(system_init_commands(back).unwrap().len(), 1);
    }

    #[test]
    fn system_init_chunk_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let marker = "chunk_type: 'SystemInit';";
        let idx = ts
            .find(marker)
            .expect("chat.ts must declare the SystemInit arm");
        let arm = &ts[idx..ts[idx..].find("\n  |").map_or(ts.len(), |end| idx + end)];
        let chunk = StreamChunk::SystemInit {
            model: "m".to_string(),
            session_id: Some("s".to_string()),
            slash_commands: Some(Vec::new()),
        };
        let json = serde_json::to_value(&chunk).unwrap();
        let mut rust: Vec<&str> = json["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        rust.sort_unstable();
        for field in rust {
            assert!(
                arm.contains(&format!("{field}?: ")) || arm.contains(&format!("{field}: ")),
                "the TS SystemInit arm must declare `{field}`: {arm}"
            );
        }
    }

    #[test]
    fn slash_command_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/slash.ts");
        let mut ts_fields: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "SlashCommand")
            .into_iter()
            .map(|field| field.trim_start_matches("readonly "))
            .collect();
        ts_fields.sort_unstable();
        let sample = speedwave_runtime::api::slash::SlashCommand {
            name: "x".to_string(),
            description: None,
            argument_hint: None,
            kind: speedwave_runtime::api::slash::SlashKind::Command,
            plugin: None,
        };
        assert_eq!(crate::ts_mirror::rust_fields(&sample), ts_fields);
    }

    #[test]
    fn stream_chunk_control_chip_round_trips() {
        let chunk = StreamChunk::ControlChip {
            command: "model".to_string(),
            argument: "claude-sonnet-5".to_string(),
            uuid: Some("u-model-1".to_string()),
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert_eq!(
            json,
            r#"{"chunk_type":"ControlChip","data":{"command":"model","argument":"claude-sonnet-5","uuid":"u-model-1"}}"#
        );
        let decoded: StreamChunk = serde_json::from_str(&json).unwrap();
        match decoded {
            StreamChunk::ControlChip {
                command,
                argument,
                uuid,
            } => {
                assert_eq!(command, "model");
                assert_eq!(argument, "claude-sonnet-5");
                assert_eq!(uuid.as_deref(), Some("u-model-1"));
            }
            other => panic!("expected ControlChip after round-trip, got {other:?}"),
        }
    }

    #[test]
    fn stream_chunk_control_chip_omits_uuid_when_none() {
        let chunk = StreamChunk::ControlChip {
            command: "effort".to_string(),
            argument: "high".to_string(),
            uuid: None,
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert!(
            !json.contains("uuid"),
            "None uuid must be omitted, got: {json}"
        );
    }

    #[test]
    fn stream_chunk_control_chip_unicode_argument_round_trips() {
        let chunk = StreamChunk::ControlChip {
            command: "model".to_string(),
            argument: "modèle-🌊".to_string(),
            uuid: Some("u-2".to_string()),
        };
        let json = serde_json::to_string(&chunk).unwrap();
        let decoded: StreamChunk = serde_json::from_str(&json).unwrap();
        match decoded {
            StreamChunk::ControlChip { argument, .. } => assert_eq!(argument, "modèle-🌊"),
            other => panic!("expected ControlChip, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_init_produces_log_entry() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"system","subtype":"init","model":"claude-opus-4-6"}"#;
        let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
        let (chunk, log_entry) = parser.parse_system_message(&parsed);
        assert!(chunk.is_some(), "expected Some(SystemInit)");
        let entry = log_entry.unwrap();
        assert_eq!(entry.prefix, "SYSTEM");
        assert_eq!(entry.message, "init: model=claude-opus-4-6");
    }

    fn parse_rate_limit(line: &str) -> (StreamChunk, LogEntry) {
        let mut parser = StreamParser::new();
        let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
        let (chunks, log_entry) = parser.parse_line(&parsed);
        (
            chunks.into_iter().next().expect("a RateLimit chunk"),
            log_entry.expect("a RATE_LIMIT log entry"),
        )
    }

    #[test]
    fn parse_rate_limit_event_stores_a_warning_fraction_as_percent() {
        let (chunk, entry) = parse_rate_limit(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1738425600,"rateLimitType":"five_hour","utilization":0.6,"overageStatus":"rejected","isUsingOverage":false},"uuid":"u","session_id":"s"}"#,
        );
        match chunk {
            StreamChunk::RateLimit {
                status,
                rate_limit_type,
                utilization_percent,
                resets_at,
                overage_status,
                is_using_overage,
            } => {
                assert_eq!(status, "allowed_warning");
                assert_eq!(rate_limit_type.as_deref(), Some("five_hour"));
                assert!((utilization_percent.unwrap() - 60.0).abs() < 1e-9);
                assert_eq!(resets_at, Some(1738425600));
                assert_eq!(overage_status.as_deref(), Some("rejected"));
                assert_eq!(is_using_overage, Some(false));
            }
            other => panic!("expected RateLimit, got {other:?}"),
        }
        assert_eq!(entry.prefix, "RATE_LIMIT");
        assert!(
            entry.message.contains("utilization=60%"),
            "{}",
            entry.message
        );
        assert!(
            entry.message.contains("type=five_hour"),
            "{}",
            entry.message
        );
    }

    #[test]
    fn parse_rate_limit_event_ignores_a_utilization_that_is_not_a_fraction() {
        for raw in ["73.5", "1.01", "-0.1"] {
            let line = format!(
                r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"allowed_warning","utilization":{raw}}}}}"#
            );
            match parse_rate_limit(&line).0 {
                StreamChunk::RateLimit {
                    utilization_percent,
                    status,
                    ..
                } => {
                    assert_eq!(utilization_percent, None, "{raw}");
                    assert_eq!(status, "allowed_warning");
                }
                other => panic!("expected RateLimit, got {other:?}"),
            }
        }
    }

    #[test]
    fn utilization_fraction_bounds_map_to_zero_and_one_hundred_percent() {
        assert_eq!(utilization_fraction_to_percent(0.0), Some(0.0));
        assert_eq!(utilization_fraction_to_percent(1.0), Some(100.0));
        assert_eq!(utilization_fraction_to_percent(f64::NAN), None);
    }

    #[test]
    fn parse_rate_limit_event_accepts_legacy_snake_case_resets_at() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resets_at":1738425600}}"#;
        let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
        let (chunks, _) = parser.parse_line(&parsed);
        match chunks.into_iter().next() {
            Some(StreamChunk::RateLimit { resets_at, .. }) => {
                assert_eq!(resets_at, Some(1738425600));
            }
            other => panic!("expected RateLimit, got {other:?}"),
        }
    }

    #[test]
    fn parse_rate_limit_event_without_utilization_keeps_status_type_and_reset_time() {
        let (chunk, entry) = parse_rate_limit(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1738425600,"rateLimitType":"seven_day","overageStatus":"rejected","isUsingOverage":false}}"#,
        );
        match chunk {
            StreamChunk::RateLimit {
                status,
                rate_limit_type,
                utilization_percent,
                resets_at,
                ..
            } => {
                assert_eq!(status, "allowed");
                assert_eq!(rate_limit_type.as_deref(), Some("seven_day"));
                assert_eq!(utilization_percent, None);
                assert_eq!(resets_at, Some(1738425600));
            }
            other => panic!("expected RateLimit, got {other:?}"),
        }
        assert!(
            entry.message.contains("utilization=none"),
            "{}",
            entry.message
        );
    }

    #[test]
    fn parse_rate_limit_event_with_only_a_status_leaves_every_other_field_absent() {
        match parse_rate_limit(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}"#,
        )
        .0
        {
            StreamChunk::RateLimit {
                status,
                rate_limit_type,
                utilization_percent,
                resets_at,
                overage_status,
                is_using_overage,
            } => {
                assert_eq!(status, "allowed");
                assert_eq!(rate_limit_type, None);
                assert_eq!(utilization_percent, None);
                assert_eq!(resets_at, None);
                assert_eq!(overage_status, None);
                assert_eq!(is_using_overage, None);
            }
            other => panic!("expected RateLimit, got {other:?}"),
        }
    }

    #[test]
    fn parse_rate_limit_event_rejected_at_the_limit() {
        match parse_rate_limit(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1738430000,"rateLimitType":"five_hour","utilization":1.0,"overageStatus":"allowed","isUsingOverage":true}}"#,
        )
        .0
        {
            StreamChunk::RateLimit {
                status,
                utilization_percent,
                is_using_overage,
                overage_status,
                ..
            } => {
                assert_eq!(status, "rejected");
                assert!((utilization_percent.unwrap() - 100.0).abs() < 1e-9);
                assert_eq!(overage_status.as_deref(), Some("allowed"));
                assert_eq!(is_using_overage, Some(true));
            }
            other => panic!("expected RateLimit, got {other:?}"),
        }
    }

    #[test]
    fn stream_chunk_rate_limit_round_trips() {
        let chunk = StreamChunk::RateLimit {
            status: "allowed_warning".to_string(),
            rate_limit_type: Some("five_hour".to_string()),
            utilization_percent: Some(42.0),
            resets_at: Some(1738425600),
            overage_status: None,
            is_using_overage: Some(false),
        };
        let json = serde_json::to_value(&chunk).unwrap();
        assert_eq!(json["chunk_type"], "RateLimit");
        let mut keys: Vec<&str> = json["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "is_using_overage",
                "overage_status",
                "rate_limit_type",
                "resets_at",
                "status",
                "utilization_percent"
            ]
        );
        let deserialized: StreamChunk = serde_json::from_value(json).unwrap();
        match deserialized {
            StreamChunk::RateLimit {
                status,
                utilization_percent,
                resets_at,
                ..
            } => {
                assert_eq!(status, "allowed_warning");
                assert!((utilization_percent.unwrap() - 42.0).abs() < f64::EPSILON);
                assert_eq!(resets_at, Some(1738425600));
            }
            other => panic!("expected RateLimit after round-trip, got {other:?}"),
        }
    }

    #[test]
    fn rate_limit_chunk_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let marker = "export interface RateLimitInfo {";
        let idx = ts
            .find(marker)
            .expect("chat.ts must declare `export interface RateLimitInfo`");
        let body = ts[idx + marker.len()..]
            .split("\n}")
            .next()
            .expect("RateLimitInfo must close");
        let mut ts_fields: Vec<&str> = body
            .lines()
            .filter_map(|l| l.split(':').next())
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('/') && !s.starts_with('*'))
            .collect();
        ts_fields.sort_unstable();
        let chunk = StreamChunk::RateLimit {
            status: "allowed".to_string(),
            rate_limit_type: None,
            utilization_percent: None,
            resets_at: None,
            overage_status: None,
            is_using_overage: None,
        };
        let json = serde_json::to_value(&chunk).unwrap();
        let mut rust_fields: Vec<&str> = json["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        rust_fields.sort_unstable();
        assert_eq!(rust_fields, ts_fields);
        let compact: String = ts.split_whitespace().collect();
        assert!(
            compact.contains("chunk_type:'RateLimit';data:RateLimitInfo"),
            "the RateLimit chunk must carry RateLimitInfo"
        );
    }

    #[test]
    fn parse_invalid_json_is_skipped() {
        let mut parser = StreamParser::new();
        assert!(parse_line_str(&mut parser, "not json at all").is_none());
    }

    #[test]
    fn parse_empty_line_is_skipped() {
        let mut parser = StreamParser::new();
        assert!(parse_line_str(&mut parser, "").is_none());
        assert!(parse_line_str(&mut parser, "   ").is_none());
        assert!(parse_line_str(&mut parser, "\t\n").is_none());
    }

    #[test]
    fn parse_signature_delta_is_ignored() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"sig..."}}}"#;
        assert!(parse_line_str(&mut parser, line).is_none());
    }

    #[test]
    fn chat_session_new_stores_project_name() {
        let session = ChatSession::new(
            "acme-corp",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert_eq!(session.project_name, "acme-corp");
    }

    #[test]
    fn chat_session_new_has_no_child() {
        let session = ChatSession::new(
            "acme-corp",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(session.child.is_none());
        assert!(session.shared_stdin.is_none());
        assert!(session.pending_requests.lock().unwrap().is_empty());
    }

    #[test]
    fn claude_container_name_uses_compose_prefix() {
        let name = claude_container_name_with_prefix(consts::COMPOSE_PREFIX, "myproject");
        assert_eq!(name, format!("{}_myproject_claude", consts::COMPOSE_PREFIX));
    }

    #[test]
    fn claude_container_name_format_is_prefix_project_claude() {
        let name = claude_container_name_with_prefix(consts::COMPOSE_PREFIX, "acme-corp");
        assert_eq!(name, "speedwave_acme-corp_claude");
    }

    #[test]
    fn build_claude_args_without_resume() {
        let args = build_claude_args("inst", None, None, &[]);
        assert!(args.contains(&consts::CLAUDE_BINARY.to_string()));
        assert!(args.contains(&"-p".to_string()));
        assert!(!args.contains(&"--resume".to_string()));
        assert!(!args.contains(&"--resume-session-at".to_string()));
        assert!(args.contains(&"--permission-prompt-tool".to_string()));
    }

    #[test]
    fn build_claude_args_with_resume() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let args = build_claude_args("inst", Some(id), None, &[]);
        let resume_pos = args.iter().position(|a| a == "--resume").unwrap();
        assert_eq!(args[resume_pos + 1], id);
        assert!(!args.contains(&"--resume-session-at".to_string()));
    }

    #[test]
    fn build_claude_args_with_resume_and_uuid() {
        let session = "550e8400-e29b-41d4-a716-446655440000";
        let uuid = "msg_retry_anchor";
        let args = build_claude_args("inst", Some(session), Some(uuid), &[]);
        let resume_pos = args.iter().position(|a| a == "--resume").unwrap();
        assert_eq!(args[resume_pos + 1], session);
        let at_pos = args
            .iter()
            .position(|a| a == "--resume-session-at")
            .expect("--resume-session-at must be present");
        assert_eq!(args[at_pos + 1], uuid);
    }

    #[test]
    fn build_claude_args_includes_flags() {
        let args = build_claude_args(
            "inst",
            None,
            None,
            &["--dangerously-skip-permissions".to_string()],
        );
        assert!(args.contains(&"--dangerously-skip-permissions".to_string()));
    }

    #[test]
    fn build_claude_args_prepends_instance_env_marker() {
        let args = build_claude_args("my-instance-42", None, None, &[]);
        assert_eq!(args[0], consts::SPEEDWAVE_EXEC_WRAPPER);
        assert_eq!(args[1], "SPW_SESSION_INSTANCE_ID=my-instance-42");
        assert_eq!(args[2], consts::CLAUDE_BINARY);
    }

    #[test]
    fn full_turn_fixture_produces_expected_chunk_sequence() {
        let fixture = include_str!("../tests/fixtures/full_turn.ndjson");
        let mut parser = StreamParser::new();
        let chunks: Vec<StreamChunk> = fixture
            .lines()
            .filter_map(|line| parse_line_str(&mut parser, line))
            .collect();

        assert_eq!(chunks.len(), 10, "expected 10 chunks, got {}", chunks.len());

        match &chunks[0] {
            StreamChunk::Text { content } => assert_eq!(content, "I'll read "),
            other => panic!("chunk 0: expected Text, got {other:?}"),
        }
        match &chunks[1] {
            StreamChunk::Text { content } => assert_eq!(content, "the file."),
            other => panic!("chunk 1: expected Text, got {other:?}"),
        }
        match &chunks[2] {
            StreamChunk::Thinking { content } => assert_eq!(content, ""),
            other => panic!("chunk 2: expected Thinking(''), got {other:?}"),
        }
        match &chunks[3] {
            StreamChunk::Thinking { content } => assert_eq!(content, "Let me think about this..."),
            other => panic!("chunk 3: expected Thinking, got {other:?}"),
        }
        match &chunks[4] {
            StreamChunk::ToolStart { tool_id, tool_name } => {
                assert_eq!(tool_id, "toolu_01ABC");
                assert_eq!(tool_name, "Read");
            }
            other => panic!("chunk 4: expected ToolStart, got {other:?}"),
        }
        match &chunks[5] {
            StreamChunk::ToolInputDelta {
                tool_id,
                partial_json,
            } => {
                assert_eq!(tool_id, "toolu_01ABC");
                assert!(partial_json.contains("file_path"));
            }
            other => panic!("chunk 5: expected ToolInputDelta, got {other:?}"),
        }
        match &chunks[6] {
            StreamChunk::ToolInputDelta { tool_id, .. } => {
                assert_eq!(tool_id, "toolu_01ABC");
            }
            other => panic!("chunk 6: expected ToolInputDelta, got {other:?}"),
        }
        match &chunks[7] {
            StreamChunk::ToolResult {
                tool_id,
                content,
                is_error,
            } => {
                assert_eq!(tool_id, "toolu_01ABC");
                assert_eq!(content, "fn main() {}");
                assert!(!is_error);
            }
            other => panic!("chunk 7: expected ToolResult, got {other:?}"),
        }
        match &chunks[8] {
            StreamChunk::Text { content } => {
                assert_eq!(content, "The file contains a main function.")
            }
            other => panic!("chunk 8: expected Text, got {other:?}"),
        }
        match &chunks[9] {
            StreamChunk::Result {
                session_id,
                total_cost,
                usage,
                result_text,
                ..
            } => {
                assert_eq!(session_id, "550e8400-e29b-41d4-a716-446655440000");
                assert_eq!(total_cost, &Some(0.003));
                let u = usage.as_ref().unwrap();
                assert_eq!(u.input_tokens, 100);
                assert_eq!(u.output_tokens, 50);
                assert!(result_text.is_none(), "empty result should produce None");
            }
            other => panic!("chunk 9: expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_ask_user_question_suppressed_in_stream_events() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask1","name":"AskUserQuestion"}}}"#;
        let chunk = parse_line_str(&mut parser, start);
        assert!(chunk.is_none(), "AskUserQuestion should suppress ToolStart");

        let delta1 = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"question\":\"Pick a fruit\","}}}"#;
        assert!(
            parse_line_str(&mut parser, delta1).is_none(),
            "AskUserQuestion input_json_delta should be suppressed"
        );

        let delta2 = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"header\":\"Fruits\",\"multiSelect\":false,\"options\":[{\"label\":\"Apple\",\"value\":\"apple\"},{\"label\":\"Banana\",\"value\":\"banana\"}]}"}}}"#;
        assert!(
            parse_line_str(&mut parser, delta2).is_none(),
            "AskUserQuestion input_json_delta should be suppressed"
        );

        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
        assert!(
            parse_line_str(&mut parser, stop).is_none(),
            "AskUserQuestion should not be emitted from stream events (handled via control_request)"
        );
    }

    #[test]
    fn parse_ask_user_question_cleans_up_active_blocks() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask2","name":"AskUserQuestion"}}}"#;
        parse_line_str(&mut parser, start);

        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"question\":\"Yes or no?\",\"header\":\"\",\"multiSelect\":false,\"options\":[]}"}}}"#;
        parse_line_str(&mut parser, delta);

        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
        parse_line_str(&mut parser, stop);

        assert!(parser.active_blocks.is_empty());
    }

    #[test]
    fn parse_non_ask_tool_does_not_emit_ask_user_question() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_read1","name":"Read"}}}"#;
        parse_line_str(&mut parser, start);

        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/tmp/test.rs\"}"}}}"#;
        parse_line_str(&mut parser, delta);

        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
        let chunk = parse_line_str(&mut parser, stop);
        assert!(
            chunk.is_none(),
            "non-AskUserQuestion tool should not emit AskUserQuestion chunk"
        );
    }

    #[test]
    fn ask_user_question_round_trips_through_json() {
        let original = StreamChunk::AskUserQuestion {
            tool_id: "t1".to_string(),
            questions: vec![AskUserQuestionItem {
                question: "Pick one".to_string(),
                header: "Test".to_string(),
                options: vec![
                    AskUserOption {
                        label: "A".to_string(),
                        value: "a".to_string(),
                    },
                    AskUserOption {
                        label: "B".to_string(),
                        value: "b".to_string(),
                    },
                ],
                multi_select: true,
            }],
            current_index: 0,
        };
        let serialized = serde_json::to_string(&original).unwrap();
        let deserialized: StreamChunk = serde_json::from_str(&serialized).unwrap();
        match deserialized {
            StreamChunk::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            } => {
                assert_eq!(tool_id, "t1");
                assert_eq!(current_index, 0);
                assert_eq!(questions.len(), 1);
                assert_eq!(questions[0].question, "Pick one");
                assert_eq!(questions[0].header, "Test");
                assert!(questions[0].multi_select);
                assert_eq!(questions[0].options.len(), 2);
            }
            other => panic!("expected AskUserQuestion, got {other:?}"),
        }
    }

    #[test]
    fn parse_ask_user_question_wrapped_format_suppressed_in_stream() {
        let mut parser = StreamParser::new();

        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask3","name":"AskUserQuestion"}}}"#;
        parse_line_str(&mut parser, start);

        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"questions\":[{\"question\":\"Co wolisz?\",\"header\":\"Owoc\",\"multiSelect\":false,\"options\":[{\"label\":\"Gruszki\",\"description\":\"Zielone\"},{\"label\":\"Banany\",\"description\":\"Żółte\"}]}]}"}}}"#;
        parse_line_str(&mut parser, delta);

        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
        assert!(
            parse_line_str(&mut parser, stop).is_none(),
            "AskUserQuestion should not be emitted from stream events"
        );
    }

    #[test]
    fn try_parse_control_request_returns_none_for_stream_event() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}}"#;
        assert!(try_parse_control_request_str(line).is_none());
    }

    #[test]
    fn try_parse_control_request_parses_ask_user_question() {
        let line = r#"{"type":"control_request","request_id":"req_1","request":{"tool_name":"AskUserQuestion","tool_use_id":"toolu_ask_ctrl","input":{"question":"Pick one","header":"Choice","multiSelect":false,"options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]}}}"#;
        let req = try_parse_control_request_str(line).unwrap();
        assert_eq!(req.request_id, "req_1");
        assert_eq!(req.tool_name, "AskUserQuestion");
        assert_eq!(req.tool_use_id, "toolu_ask_ctrl");
        assert_eq!(req.input["question"], "Pick one");
    }

    #[test]
    fn try_parse_control_request_parses_regular_tool() {
        let line = r#"{"type":"control_request","request_id":"req_2","request":{"tool_name":"Bash","tool_use_id":"toolu_bash1","input":{"command":"ls"}}}"#;
        let req = try_parse_control_request_str(line).unwrap();
        assert_eq!(req.request_id, "req_2");
        assert_eq!(req.tool_name, "Bash");
        assert_eq!(req.tool_use_id, "toolu_bash1");
    }

    const SAFETY_CHECK_CAPTURE: &str =
        include_str!("../tests/fixtures/cc-safety-check.sanitized.json");

    fn safety_check_capture() -> serde_json::Value {
        serde_json::from_str(SAFETY_CHECK_CAPTURE).unwrap()
    }

    #[test]
    fn a_tool_call_claude_codes_safety_check_holds_is_declined_with_its_reason() {
        let capture = safety_check_capture();
        let request = &capture["control_request"];
        let reason = request["request"]["decision_reason"].as_str().unwrap();
        assert_eq!(request["request"]["decision_reason_type"], "safetyCheck");
        let req = try_parse_control_request_str(&request.to_string()).unwrap();
        assert_eq!(req.safety_check.as_deref(), Some(reason));

        let resp = build_tool_permission_response(&req);

        assert_eq!(resp["response"]["subtype"], "success");
        assert_eq!(resp["response"]["request_id"], request["request_id"]);
        assert_eq!(resp["response"]["response"]["behavior"], "deny");
        let message = resp["response"]["response"]["message"].as_str().unwrap();
        assert!(message.starts_with(SAFETY_CHECK_DECLINED), "{message}");
        assert!(message.contains(reason), "{message}");
        assert!(resp["response"]["response"].get("updatedInput").is_none());
    }

    #[test]
    fn a_safety_check_nested_in_subcommand_results_is_declined() {
        let line = r#"{"type":"control_request","request_id":"req_3","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_bash2","input":{"command":"ls && rm -rf \"$V/\""},"decision_reason":"One subcommand needs manual approval","decision_reason_type":"subcommandResults","classifier_approvable":false}}"#;
        let req = try_parse_control_request_str(line).unwrap();
        assert!(req.safety_check.is_some());
        let resp = build_tool_permission_response(&req);
        assert_eq!(resp["response"]["response"]["behavior"], "deny");
    }

    #[test]
    fn a_tool_call_without_a_safety_check_is_allowed() {
        let line = r#"{"type":"control_request","request_id":"req_2","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_bash1","input":{"command":"ls"},"decision_reason_type":"mode"}}"#;
        let req = try_parse_control_request_str(line).unwrap();
        assert_eq!(req.safety_check, None);
        assert_eq!(
            build_tool_permission_response(&req)["response"]["response"]["behavior"],
            "allow"
        );
    }

    #[test]
    fn build_tool_permission_response_structure() {
        let req = ControlRequest {
            request_id: "req_42".to_string(),
            tool_name: "Read".to_string(),
            input: serde_json::json!({"file_path": "/tmp/test.rs"}),
            tool_use_id: "toolu_read1".to_string(),
            safety_check: None,
        };
        let resp = build_tool_permission_response(&req);
        assert_eq!(resp["type"], "control_response");
        assert_eq!(resp["response"]["subtype"], "success");
        assert_eq!(resp["response"]["request_id"], "req_42");
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["file_path"],
            "/tmp/test.rs"
        );
    }

    fn make_partial(
        req_id: &str,
        qs: &[(&str, &str)],
        answers: Vec<Option<String>>,
    ) -> PartialAnswers {
        let questions: Vec<AskUserQuestionItem> = qs
            .iter()
            .map(|(q, h)| AskUserQuestionItem {
                question: (*q).into(),
                header: (*h).into(),
                options: vec![],
                multi_select: false,
            })
            .collect();
        let serde_q: Vec<serde_json::Value> = questions
            .iter()
            .map(|q| {
                serde_json::json!({
                    "question": q.question,
                    "header": q.header,
                    "multiSelect": q.multi_select,
                    "options": q.options.iter().map(|o| serde_json::json!({"label": o.label, "value": o.value})).collect::<Vec<_>>(),
                })
            })
            .collect();
        PartialAnswers {
            request: ControlRequest {
                request_id: req_id.into(),
                tool_name: "AskUserQuestion".into(),
                input: serde_json::json!({ "questions": serde_q }),
                tool_use_id: "toolu_t".into(),
                safety_check: None,
            },
            questions,
            answers,
        }
    }

    #[test]
    fn build_ask_user_response_multi_writes_full_answers_map() {
        let partial = make_partial(
            "req_full",
            &[("Q1", "H1"), ("Q2", "H2"), ("Q3", "H3")],
            vec![Some("a".into()), Some("b".into()), Some("c".into())],
        );
        let resp = build_ask_user_response_multi(&partial).expect("must succeed");
        assert_eq!(resp["type"], "control_response");
        assert_eq!(resp["response"]["subtype"], "success");
        assert_eq!(resp["response"]["request_id"], "req_full");
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
        let updated = &resp["response"]["response"]["updatedInput"];
        assert_eq!(updated["answers"]["Q1"], "a");
        assert_eq!(updated["answers"]["Q2"], "b");
        assert_eq!(updated["answers"]["Q3"], "c");
        assert_eq!(
            updated["questions"].as_array().map(|a| a.len()),
            Some(3),
            "original questions array must be preserved unchanged"
        );
    }

    #[test]
    fn build_ask_user_response_multi_passes_through_multi_select_value() {
        let partial = make_partial("req_multi", &[("Pick", "h")], vec![Some("A, B".into())]);
        let resp = build_ask_user_response_multi(&partial).expect("must succeed");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["answers"]["Pick"],
            "A, B"
        );
    }

    #[test]
    fn build_ask_user_response_multi_duplicate_question_text_fails_closed() {
        let partial = make_partial(
            "req_dup",
            &[("Same?", "H1"), ("Same?", "H2")],
            vec![Some("first".into()), Some("second".into())],
        );
        let err = build_ask_user_response_multi(&partial)
            .expect_err("duplicate question text must fail closed");
        assert!(
            err.to_string().contains("duplicate question text"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn build_ask_user_response_multi_one_question_round_trip() {
        let partial = make_partial(
            "req_one",
            &[("Pick a fruit", "Fruits")],
            vec![Some("Apple".into())],
        );
        let resp = build_ask_user_response_multi(&partial).expect("must succeed");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["answers"]["Pick a fruit"],
            "Apple"
        );
    }

    #[test]
    fn submit_question_answer_no_session_errors_cleanly() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-x".into(),
            make_partial("r1", &[("Q", "")], vec![None]),
        );
        let err = s
            .submit_question_answer("tool-x", 0, "yes")
            .expect_err("must fail without an active session");
        assert!(
            err.to_string().contains("no active session"),
            "unexpected error: {err}"
        );
        let map = s.pending_requests.lock().unwrap();
        let entry = map.get("tool-x").expect("entry preserved");
        assert!(entry.answers[0].is_none(), "answers must not be modified");
    }

    #[test]
    fn submit_question_answer_oversize_answer_errors_cleanly() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-y".into(),
            make_partial("r2", &[("Q", "")], vec![None]),
        );
        let huge = "x".repeat(MAX_ASK_USER_ANSWER_LEN + 1);
        let err = s
            .submit_question_answer("tool-y", 0, &huge)
            .expect_err("oversize answer must fail");
        assert!(
            err.to_string().contains("answer too long"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn fill_slot_invalid_index_errors_and_preserves_entry() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-bad-idx".into(),
            make_partial("r1", &[("Q", "h")], vec![None]),
        );
        let err = s
            .fill_slot("tool-bad-idx", 5, "value")
            .expect_err("out-of-bounds index must fail");
        assert!(
            err.to_string().contains("invalid question index"),
            "unexpected: {err}"
        );
        let map = s.pending_requests.lock().unwrap();
        let entry = map.get("tool-bad-idx").expect("entry must be restored");
        assert!(entry.answers[0].is_none(), "slot 0 must remain None");
    }

    #[test]
    fn fill_slot_already_answered_errors_and_preserves_entry() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-dup".into(),
            make_partial("r1", &[("Q", "h")], vec![Some("first".into())]),
        );
        let err = s
            .fill_slot("tool-dup", 0, "second")
            .expect_err("already-answered slot must fail");
        assert!(
            err.to_string().contains("already answered"),
            "unexpected: {err}"
        );
        let map = s.pending_requests.lock().unwrap();
        let entry = map.get("tool-dup").expect("entry must be restored");
        assert_eq!(entry.answers[0].as_deref(), Some("first"));
    }

    #[test]
    fn fill_slot_pending_after_partial_completion() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-multi".into(),
            make_partial("r1", &[("Q0", ""), ("Q1", "")], vec![None, None]),
        );
        let outcome = s.fill_slot("tool-multi", 0, "first").expect("must succeed");
        match outcome {
            FillOutcome::Pending => {}
            _ => panic!("expected Pending"),
        }
        let map = s.pending_requests.lock().unwrap();
        let entry = map.get("tool-multi").expect("still pending");
        assert_eq!(entry.answers[0].as_deref(), Some("first"));
        assert!(entry.answers[1].is_none());
    }

    #[test]
    fn fill_slot_completed_removes_entry_and_returns_partial() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.pending_requests.lock().unwrap().insert(
            "tool-fin".into(),
            make_partial("r1", &[("Q0", "")], vec![None]),
        );
        let outcome = s.fill_slot("tool-fin", 0, "only").expect("must succeed");
        match outcome {
            FillOutcome::Completed(p) => assert_eq!(p.answers[0].as_deref(), Some("only")),
            _ => panic!("expected Completed"),
        }
        let map = s.pending_requests.lock().unwrap();
        assert!(
            !map.contains_key("tool-fin"),
            "Completed must remove the entry"
        );
    }

    #[test]
    fn restore_partial_clears_specified_slot() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let partial = make_partial(
            "r1",
            &[("Q0", ""), ("Q1", "")],
            vec![Some("a".into()), Some("b".into())],
        );
        s.restore_partial("tool-r", &partial, Some(1));
        let map = s.pending_requests.lock().unwrap();
        let entry = map.get("tool-r").expect("must be inserted");
        assert_eq!(entry.answers[0].as_deref(), Some("a"));
        assert!(
            entry.answers[1].is_none(),
            "slot 1 must be cleared so user can retry"
        );
    }

    #[test]
    fn build_ask_user_response_multi_oversize_payload_serializes_to_more_than_64_kib() {
        let big = "x".repeat(20_000);
        let partial = make_partial(
            "req_oversize",
            &[("Q0", "h"), ("Q1", "h"), ("Q2", "h"), ("Q3", "h")],
            vec![
                Some(big.clone()),
                Some(big.clone()),
                Some(big.clone()),
                Some(big),
            ],
        );
        let resp = build_ask_user_response_multi(&partial).expect("must succeed");
        let serialized = serde_json::to_string(&resp).expect("must serialize");
        assert!(
            serialized.len() > MAX_ASK_USER_WIRE_BYTES,
            "expected serialized > {} bytes, got {}",
            MAX_ASK_USER_WIRE_BYTES,
            serialized.len()
        );
    }

    fn make_question_value(question: &str, header: &str) -> serde_json::Value {
        serde_json::json!({
            "question": question,
            "header": header,
            "multiSelect": false,
            "options": [{"label": "Yes", "value": "yes"}, {"label": "No", "value": "no"}],
        })
    }

    fn build_ask_user_request(questions: Vec<serde_json::Value>) -> ControlRequest {
        ControlRequest {
            request_id: "req".to_string(),
            tool_name: "AskUserQuestion".to_string(),
            input: serde_json::json!({ "questions": questions }),
            tool_use_id: "toolu_multi".to_string(),
            safety_check: None,
        }
    }

    fn unwrap_ask_chunk(chunk: StreamChunk) -> (String, Vec<AskUserQuestionItem>, usize) {
        match chunk {
            StreamChunk::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            } => (tool_id, questions, current_index),
            other => panic!("expected AskUserQuestion, got {other:?}"),
        }
    }

    #[test]
    fn emit_ask_user_one_question() {
        let req = build_ask_user_request(vec![make_question_value("Q1", "H1")]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (tool_id, questions, current_index) = unwrap_ask_chunk(chunk);
        assert_eq!(tool_id, "toolu_multi");
        assert_eq!(current_index, 0);
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].question, "Q1");
        assert_eq!(questions[0].header, "H1");
    }

    #[test]
    fn emit_ask_user_two_questions() {
        let req = build_ask_user_request(vec![
            make_question_value("Q1", "H1"),
            make_question_value("Q2", "H2"),
        ]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].question, "Q1");
        assert_eq!(questions[1].question, "Q2");
    }

    #[test]
    fn emit_ask_user_three_questions() {
        let req = build_ask_user_request(vec![
            make_question_value("A", ""),
            make_question_value("B", ""),
            make_question_value("C", ""),
        ]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions.len(), 3);
        assert_eq!(
            questions
                .iter()
                .map(|q| q.question.clone())
                .collect::<Vec<_>>(),
            vec!["A".to_string(), "B".to_string(), "C".to_string()]
        );
    }

    #[test]
    fn emit_ask_user_four_questions() {
        let req = build_ask_user_request(vec![
            make_question_value("A", ""),
            make_question_value("B", ""),
            make_question_value("C", ""),
            make_question_value("D", ""),
        ]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions.len(), 4);
        assert_eq!(questions[3].question, "D");
    }

    #[test]
    fn emit_ask_user_five_questions_truncates_to_cap() {
        let req = build_ask_user_request(vec![
            make_question_value("A", ""),
            make_question_value("B", ""),
            make_question_value("C", ""),
            make_question_value("D", ""),
            make_question_value("E", ""),
        ]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions.len(), MAX_ASK_USER_QUESTIONS);
        assert_eq!(questions[0].question, "A");
        assert_eq!(questions[3].question, "D");
    }

    #[test]
    fn emit_ask_user_duplicate_question_text_kept_distinct() {
        let req = build_ask_user_request(vec![
            make_question_value("Same?", "H1"),
            make_question_value("Same?", "H2"),
        ]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].question, "Same?");
        assert_eq!(questions[1].question, "Same?");
        assert_eq!(questions[0].header, "H1");
        assert_eq!(questions[1].header, "H2");
    }

    #[test]
    fn emit_ask_user_empty_questions_array_returns_none() {
        let req = build_ask_user_request(vec![]);
        assert!(StreamParser::emit_ask_user_from_control_request(&req).is_none());
    }

    #[test]
    fn emit_ask_user_missing_questions_field_treats_input_as_single() {
        let req = ControlRequest {
            request_id: "req_flat".to_string(),
            tool_name: "AskUserQuestion".to_string(),
            input: serde_json::json!({
                "question": "Flat?",
                "header": "Confirm",
                "multiSelect": false,
                "options": [{"label": "Yes"}, {"label": "No"}]
            }),
            tool_use_id: "toolu_flat".to_string(),
            safety_check: None,
        };
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].question, "Flat?");
        assert_eq!(questions[0].options.len(), 2);
    }

    #[test]
    fn emit_ask_user_malformed_options_skipped() {
        let req = build_ask_user_request(vec![serde_json::json!({
            "question": "Pick",
            "header": "h",
            "multiSelect": false,
            "options": [
                {"label": "Good", "value": "good"},
                {"value": "no_label"},
                {"label": "Also good"}
            ]
        })]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions[0].options.len(), 2);
        assert_eq!(questions[0].options[0].label, "Good");
        assert_eq!(questions[0].options[1].label, "Also good");
        assert_eq!(questions[0].options[1].value, "Also good");
    }

    #[test]
    fn emit_ask_user_unicode_polish() {
        let req = build_ask_user_request(vec![serde_json::json!({
            "question": "Co wolisz?",
            "header": "Wybór 🌊",
            "multiSelect": true,
            "options": [{"label": "Gruszki"}, {"label": "Banany"}]
        })]);
        let chunk = StreamParser::emit_ask_user_from_control_request(&req).unwrap();
        let (_, questions, _) = unwrap_ask_chunk(chunk);
        assert_eq!(questions[0].question, "Co wolisz?");
        assert_eq!(questions[0].header, "Wybór 🌊");
        assert!(questions[0].multi_select);
        assert_eq!(questions[0].options[0].label, "Gruszki");
    }

    #[test]
    fn build_claude_args_includes_permission_prompt_tool() {
        let args = build_claude_args("inst", None, None, &[]);
        let pos = args
            .iter()
            .position(|a| a == "--permission-prompt-tool")
            .expect("--permission-prompt-tool should be in args");
        assert_eq!(args[pos + 1], "stdio");
    }

    #[test]
    fn prepare_args_fails_when_project_not_in_config() {
        let user_config = config::SpeedwaveUserConfig {
            projects: vec![],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let result = ChatSession::prepare_args(
            "nonexistent",
            &user_config,
            "inst",
            None,
            None,
            None,
            &LaunchSettings::default(),
        );
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("nonexistent"),
            "error should mention project name, got: {err_msg}"
        );
    }

    #[test]
    fn prepare_args_fails_with_invalid_resume_session_id() {
        let user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "test".to_string(),
                dir: "/tmp/test".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let result = ChatSession::prepare_args(
            "test",
            &user_config,
            "inst",
            Some("../../../etc/passwd"),
            None,
            None,
            &LaunchSettings::default(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn prepare_args_fails_with_malformed_retry_uuid() {
        let user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "test".to_string(),
                dir: "/tmp/test".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let result = ChatSession::prepare_args(
            "test",
            &user_config,
            "inst",
            Some("550e8400-e29b-41d4-a716-446655440000"),
            Some("$(rm -rf /)"),
            None,
            &LaunchSettings::default(),
        );
        assert!(result.is_err(), "shell-injection uuid must be rejected");
    }

    #[test]
    fn prepare_args_succeeds_with_valid_project() {
        let user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "myproject".to_string(),
                dir: "/home/user/myproject".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let result = ChatSession::prepare_args(
            "myproject",
            &user_config,
            "inst",
            None,
            None,
            None,
            &LaunchSettings::default(),
        );
        assert!(result.is_ok());
        let PreparedSpawn {
            args, container, ..
        } = result.unwrap();
        assert!(args.contains(&"-p".to_string()));
        assert!(container.contains("myproject"));
        assert!(!args.contains(&"--effort".to_string()));
        let pos = args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(args[pos + 1], "default");
        assert_eq!(args.iter().filter(|a| *a == "--model").count(), 1);
    }

    #[test]
    fn prepare_args_includes_effort_flag_when_a_pin_exists() {
        let mut user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "myproject".to_string(),
                dir: "/home/user/myproject".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: Some("xhigh".to_string()),
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let args = ChatSession::prepare_args(
            "myproject",
            &user_config,
            "inst",
            None,
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap()
        .args;
        let effort_count = args.iter().filter(|a| *a == "--effort").count();
        assert_eq!(effort_count, 1, "exactly one --effort flag, got: {args:?}");
        let pos = args.iter().position(|a| a == "--effort").unwrap();
        assert_eq!(args[pos + 1], "xhigh");

        user_config.projects[0].effort_pin = Some("max".to_string());
        let args = ChatSession::prepare_args(
            "myproject",
            &user_config,
            "inst",
            None,
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap()
        .args;
        let effort_count = args.iter().filter(|a| *a == "--effort").count();
        assert_eq!(effort_count, 1);
        let pos = args.iter().position(|a| a == "--effort").unwrap();
        assert_eq!(args[pos + 1], "max");
    }

    #[test]
    fn a_resumed_spawn_carries_the_pin_and_never_an_unknown_level() {
        let session_id = "11111111-2222-3333-4444-555555555555";
        let mut user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "myproject".to_string(),
                dir: "/home/user/myproject".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let spawn = ChatSession::prepare_args(
            "myproject",
            &user_config,
            "inst",
            Some(session_id),
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap();
        assert!(!spawn.args.contains(&"--effort".to_string()));

        user_config.projects[0].effort_pin = Some("low".to_string());
        let spawn = ChatSession::prepare_args(
            "myproject",
            &user_config,
            "inst",
            Some(session_id),
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap();
        let pos = spawn.args.iter().position(|a| a == "--effort").unwrap();
        assert_eq!(spawn.args[pos + 1], "low");
        assert!(spawn.args.contains(&"--resume".to_string()));

        user_config.projects[0].effort_pin = Some("turbo".to_string());
        let spawn = ChatSession::prepare_args(
            "myproject",
            &user_config,
            "inst",
            Some(session_id),
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap();
        assert!(
            !spawn.args.contains(&"--effort".to_string()),
            "an unknown pin is never launched"
        );
    }

    #[test]
    fn chat_session_exposes_tab_id_and_shares_the_transcript_slot() {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let session =
            ChatSession::new("acme", "550e8400-e29b-41d4-a716-446655440000", slot.clone());
        assert_eq!(session.tab_id, "550e8400-e29b-41d4-a716-446655440000");
        *slot.lock().unwrap() = Some("sid-1".to_string());
        assert_eq!(session.transcript.lock().unwrap().as_deref(), Some("sid-1"));
    }

    #[test]
    fn error_chunk_carries_turn_ended_only_when_set() {
        let mid_turn = serde_json::to_value(StreamChunk::Error {
            content: "rate limit".to_string(),
            turn_ended: false,
            kind: None,
            response_ids: Vec::new(),
        })
        .unwrap();
        assert!(mid_turn["data"].get("turn_ended").is_none(), "{mid_turn}");

        let ended = serde_json::to_value(StreamChunk::Error {
            content: "overloaded".to_string(),
            turn_ended: true,
            kind: None,
            response_ids: Vec::new(),
        })
        .unwrap();
        assert_eq!(ended["data"]["turn_ended"], serde_json::Value::Bool(true));

        let decoded: StreamChunk =
            serde_json::from_str(r#"{"chunk_type":"Error","data":{"content":"x"}}"#).unwrap();
        assert!(matches!(
            decoded,
            StreamChunk::Error {
                turn_ended: false,
                ..
            }
        ));
    }

    #[test]
    fn prepare_args_with_resume_includes_resume_flag() {
        let user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let session_id = "550e8400-e29b-41d4-a716-446655440000";
        let result = ChatSession::prepare_args(
            "proj",
            &user_config,
            "my-inst",
            Some(session_id),
            None,
            None,
            &LaunchSettings::default(),
        );
        assert!(result.is_ok());
        let args = result.unwrap().args;
        assert!(args.contains(&format!(
            "{}=my-inst",
            speedwave_runtime::api::session::SESSION_INSTANCE_ENV
        )));
        assert!(args.contains(&"--resume".to_string()));
        assert!(args.contains(&session_id.to_string()));
        assert!(!args.contains(&"--resume-session-at".to_string()));
    }

    #[test]
    fn prepare_args_with_retry_uuid_includes_resume_session_at_flag() {
        let user_config = config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        };
        let session_id = "550e8400-e29b-41d4-a716-446655440000";
        let uuid = "msg_retry_me";
        let result = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            Some(session_id),
            Some(uuid),
            None,
            &LaunchSettings::default(),
        );
        assert!(result.is_ok());
        let args = result.unwrap().args;
        assert!(args.contains(&"--resume-session-at".to_string()));
        assert!(args.contains(&uuid.to_string()));
    }

    fn pinned(model: &str) -> LaunchSettings {
        LaunchSettings {
            model_pin: Some(model.to_string()),
            ..Default::default()
        }
    }

    fn single_project_user_config() -> config::SpeedwaveUserConfig {
        config::SpeedwaveUserConfig {
            projects: vec![config::ProjectUserEntry {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only: false,
            }],
            active_project: None,
            selected_ide: None,
            ui: None,
            telemetry: None,
        }
    }

    #[test]
    fn prepare_args_launches_the_default_alias_without_a_pin_or_override() {
        let user_config = single_project_user_config();
        let args = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            None,
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap()
        .args;
        let count = args.iter().filter(|a| *a == "--model").count();
        assert_eq!(count, 1, "exactly one --model flag, got: {args:?}");
        let pos = args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(args[pos + 1], "default");
    }

    #[test]
    fn prepare_args_launches_the_settings_pin_when_no_tab_override_exists() {
        let user_config = single_project_user_config();
        let args = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            None,
            None,
            None,
            &pinned("claude-sonnet-4-6[1m]"),
        )
        .unwrap()
        .args;
        let count = args.iter().filter(|a| *a == "--model").count();
        assert_eq!(count, 1, "exactly one --model flag, got: {args:?}");
        let pos = args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(args[pos + 1], "claude-sonnet-4-6[1m]");
    }

    #[test]
    fn prepare_args_tab_override_outranks_the_settings_pin() {
        let user_config = single_project_user_config();
        let args = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            None,
            None,
            Some("claude-opus-4-8"),
            &pinned("claude-haiku-5-5"),
        )
        .unwrap()
        .args;
        let pos = args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(args[pos + 1], "claude-opus-4-8");
        assert_eq!(args.iter().filter(|a| *a == "--model").count(), 1);
    }

    #[test]
    fn prepare_args_tab_override_applies_on_a_resume_spawn() {
        let user_config = single_project_user_config();
        let args = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            Some("550e8400-e29b-41d4-a716-446655440000"),
            None,
            Some("claude-sonnet-5"),
            &LaunchSettings::default(),
        )
        .unwrap()
        .args;
        assert!(args.contains(&"--resume".to_string()));
        let pos = args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(args[pos + 1], "claude-sonnet-5");
    }

    #[test]
    fn prepare_args_rejects_a_malformed_tab_override() {
        let user_config = single_project_user_config();
        for bad in ["gpt-4o", "local/qwen3", "claude x", "claude-$(rm)", ""] {
            let result = ChatSession::prepare_args(
                "proj",
                &user_config,
                "inst",
                None,
                None,
                Some(bad),
                &LaunchSettings::default(),
            );
            assert!(result.is_err(), "override {bad:?} must be rejected");
        }
    }

    #[test]
    fn prepare_args_falls_back_to_the_default_alias_for_an_invalid_settings_pin() {
        let user_config = single_project_user_config();
        let args = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            None,
            None,
            None,
            &pinned("local/qwen3"),
        )
        .unwrap()
        .args;
        let pos = args.iter().position(|a| a == "--model").unwrap();
        assert_eq!(
            args[pos + 1],
            "default",
            "a foreign pin is never launched, default stands in"
        );
    }

    #[test]
    fn prepare_args_ignores_a_tab_override_and_pin_for_a_routed_provider() {
        let mut user_config = single_project_user_config();
        user_config.projects[0].claude = Some(config::ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(config::LlmConfig {
                schema_version: Some(config::LLM_SCHEMA_VERSION),
                providers: vec![config::LlmProviderEntry {
                    id: "local".to_string(),
                    kind: config::LlmProviderKind::Local,
                    base_url: Some("http://host.docker.internal:11434".to_string()),
                    model: Some("llama-3.1-70b".to_string()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                }],
                active: Some(config::LlmActive {
                    provider_id: "local".to_string(),
                    model: None,
                }),
                ..Default::default()
            }),
        });
        let args = ChatSession::prepare_args(
            "proj",
            &user_config,
            "inst",
            None,
            None,
            Some("claude-opus-4-8"),
            &pinned("claude-sonnet-5"),
        )
        .unwrap()
        .args;
        assert!(
            !args.contains(&"--model".to_string()),
            "routed spawns never take --model: {args:?}"
        );
        assert!(
            !args.contains(&"--settings".to_string()),
            "routed spawns never get the Anthropic picker rows: {args:?}"
        );
    }

    #[test]
    fn prepare_args_adds_the_picker_settings_to_an_anthropic_spawn_once() {
        let args = ChatSession::prepare_args(
            "proj",
            &single_project_user_config(),
            "inst",
            None,
            None,
            None,
            &LaunchSettings::default(),
        )
        .unwrap()
        .args;
        assert_eq!(
            args.iter().filter(|a| *a == "--settings").count(),
            1,
            "{args:?}"
        );
        let pos = args.iter().position(|a| a == "--settings").unwrap();
        assert_eq!(
            Some(&args[pos + 1]),
            crate::model_picker::picker_settings_arg(None).as_ref()
        );
    }

    #[test]
    fn prepare_args_extends_the_users_own_model_picker() {
        let own = serde_json::json!({"options": [{"model": "claude-opus-4-8"}]});
        let args = ChatSession::prepare_args(
            "proj",
            &single_project_user_config(),
            "inst",
            None,
            None,
            None,
            &LaunchSettings {
                model_picker: Some(own.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .args;
        let pos = args.iter().position(|a| a == "--settings").unwrap();
        assert_eq!(
            Some(&args[pos + 1]),
            crate::model_picker::picker_settings_arg(Some(&own)).as_ref()
        );
    }

    #[test]
    fn prepare_args_passes_no_settings_when_the_users_picker_replaces_the_built_in_rows() {
        let args = ChatSession::prepare_args(
            "proj",
            &single_project_user_config(),
            "inst",
            None,
            None,
            None,
            &LaunchSettings {
                model_picker: Some(serde_json::json!({
                    "options": [{"model": "claude-sonnet-5-5"}],
                    "replaceBuiltInOptions": true,
                })),
                ..Default::default()
            },
        )
        .unwrap()
        .args;
        assert!(!args.contains(&"--settings".to_string()), "{args:?}");
    }

    #[test]
    fn validate_launch_model_accepts_wire_ids_and_aliases() {
        for ok in [
            "claude-sonnet-5",
            "claude-sonnet-5[1m]",
            "claude-opus-4-8[1m]",
            "claude-mystery-9.5",
            "opus",
            "fable[1m]",
            "default",
        ] {
            assert!(validate_launch_model(ok).is_ok(), "{ok} must pass");
        }
    }

    #[test]
    fn validate_launch_model_rejects_foreign_and_unsafe_ids() {
        let too_long = format!("claude-{}", "a".repeat(130));
        for bad in [
            "",
            "gpt-4o",
            "local/qwen3",
            "claude x",
            "claude-$(rm -rf /)",
            "claude-sonnet-5[2m]",
            "claude-sonnet;5",
            too_long.as_str(),
        ] {
            assert!(validate_launch_model(bad).is_err(), "{bad:?} must fail");
        }
    }

    #[test]
    fn validate_retry_uuid_accepts_api_msg_ids() {
        assert!(validate_retry_uuid("msg_01ABCdef_123").is_ok());
    }

    #[test]
    fn validate_retry_uuid_accepts_uuid_v4() {
        assert!(validate_retry_uuid("550e8400-e29b-41d4-a716-446655440000").is_ok());
    }

    #[test]
    fn validate_retry_uuid_rejects_empty() {
        assert!(validate_retry_uuid("").is_err());
    }

    #[test]
    fn validate_retry_uuid_rejects_shell_metachars() {
        for bad in ["a;b", "a b", "a|b", "`id`", "a$b", "a&b", "a'b", "a\"b"] {
            assert!(
                validate_retry_uuid(bad).is_err(),
                "must reject shell-injection uuid: {bad:?}"
            );
        }
    }

    #[test]
    fn validate_retry_uuid_rejects_path_traversal() {
        for bad in ["../x", "a/b", "a\\b"] {
            assert!(
                validate_retry_uuid(bad).is_err(),
                "must reject path-traversal uuid: {bad:?}"
            );
        }
    }

    #[test]
    fn validate_retry_uuid_rejects_overlong() {
        let too_long = "a".repeat(129);
        assert!(validate_retry_uuid(&too_long).is_err());
    }

    #[test]
    fn tool_use_with_empty_id_returns_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"","name":"Read"}}}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "empty tool_use id should return None"
        );
    }

    #[test]
    fn tool_use_with_missing_id_returns_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","name":"Read"}}}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "missing tool_use id should return None"
        );
    }

    #[test]
    fn tool_use_with_empty_name_returns_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01","name":""}}}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "empty tool_use name should return None"
        );
    }

    #[test]
    fn tool_use_with_missing_name_returns_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01"}}}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "missing tool_use name should return None"
        );
    }

    #[test]
    fn tool_result_with_empty_tool_use_id_returns_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"","content":"file contents"}]}}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "empty tool_use_id in tool_result should return None"
        );
    }

    #[test]
    fn tool_result_with_missing_tool_use_id_returns_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"file contents"}]}}"#;
        assert!(
            parse_line_str(&mut parser, line).is_none(),
            "missing tool_use_id in tool_result should return None"
        );
    }

    #[test]
    fn result_with_missing_session_id_still_emits_result() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","is_error":false,"result":"","total_cost_usd":0.01}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { session_id, .. } => {
                assert_eq!(
                    session_id, "",
                    "missing session_id should default to empty string"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn control_request_stores_tool_name() {
        let ctrl = ControlRequest {
            request_id: "req_1".to_string(),
            tool_name: "AskUserQuestion".to_string(),
            input: serde_json::json!({"question": "test"}),
            tool_use_id: "toolu_test".to_string(),
            safety_check: None,
        };
        assert_eq!(ctrl.tool_name, "AskUserQuestion");
    }

    #[test]
    fn control_request_turn_fixture_produces_expected_chunks() {
        let fixture = include_str!("../tests/fixtures/control_request_turn.ndjson");
        let mut parser = StreamParser::new();
        let mut chunks: Vec<StreamChunk> = Vec::new();

        for line in fixture.lines() {
            if let Some(ctrl) = try_parse_control_request_str(line) {
                if ctrl.tool_name == ASK_USER_TOOL_NAME {
                    if let Some(chunk) = StreamParser::emit_ask_user_from_control_request(&ctrl) {
                        chunks.push(chunk);
                    }
                }
                continue;
            }
            if let Some(chunk) = parse_line_str(&mut parser, line) {
                chunks.push(chunk);
            }
        }

        assert_eq!(chunks.len(), 4, "expected 4 chunks, got {}", chunks.len());

        match &chunks[0] {
            StreamChunk::Text { content } => assert_eq!(content, "Let me check."),
            other => panic!("chunk 0: expected Text, got {other:?}"),
        }
        match &chunks[1] {
            StreamChunk::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            } => {
                assert_eq!(tool_id, "toolu_ask_ctrl1");
                assert_eq!(*current_index, 0);
                assert_eq!(questions.len(), 1);
                assert_eq!(questions[0].question, "Allow file read?");
            }
            other => panic!("chunk 1: expected AskUserQuestion, got {other:?}"),
        }
        match &chunks[2] {
            StreamChunk::Text { content } => assert_eq!(content, "Done."),
            other => panic!("chunk 2: expected Text, got {other:?}"),
        }
        match &chunks[3] {
            StreamChunk::Result { session_id, .. } => {
                assert_eq!(session_id, "ctrl-session-001");
            }
            other => panic!("chunk 3: expected Result, got {other:?}"),
        }
    }

    #[test]
    fn slash_command_result_includes_result_text() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"abc","total_cost_usd":0.0,"usage":{"input_tokens":0,"output_tokens":0},"is_error":false,"result":"Session cost: $0.003\nTotal cost: $0.015"}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { result_text, .. } => {
                assert_eq!(
                    result_text.as_deref(),
                    Some("Session cost: $0.003\nTotal cost: $0.015")
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn whitespace_only_result_is_none() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"abc","is_error":false,"result":"  \n  "}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { result_text, .. } => {
                assert!(
                    result_text.is_none(),
                    "whitespace-only result should be None"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn result_text_skipped_in_serialization_when_none() {
        let chunk = StreamChunk::Result {
            session_id: "abc".to_string(),
            total_cost: None,
            usage: None,
            result_text: None,
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert!(
            !json.contains("result_text"),
            "result_text should be absent when None, got: {json}"
        );
        assert!(
            !json.contains("context_window_size"),
            "context_window_size should be absent when None, got: {json}"
        );
        assert!(
            !json.contains("assistant_uuid"),
            "assistant_uuid should be absent when None, got: {json}"
        );
        assert!(!json.contains("turn_usage"));
        assert!(!json.contains("turn_cost"));
        assert!(!json.contains("\"model\""));
        assert!(!json.contains("context_usage"));
    }

    #[test]
    fn context_window_size_present_in_serialization_when_some() {
        let chunk = StreamChunk::Result {
            session_id: "abc".to_string(),
            total_cost: None,
            usage: None,
            result_text: None,
            context_window_size: Some(1_000_000),
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert!(
            json.contains("\"context_window_size\":1000000"),
            "context_window_size should be present when Some, got: {json}"
        );
    }

    fn assistant_line(input: u64, cr: u64, cw: u64, out: u64, parent: Option<&str>) -> String {
        let parent = parent.map_or("null".to_string(), |p| format!("\"{p}\""));
        format!(
            r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"id":"msg_1","role":"assistant","usage":{{"input_tokens":{input},"cache_read_input_tokens":{cr},"cache_creation_input_tokens":{cw},"output_tokens":{out}}}}}}}"#
        )
    }

    const RESULT_LINE: &str = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.01,"usage":{"input_tokens":10,"output_tokens":20}}"#;

    #[test]
    fn result_carries_last_assistant_call_usage_not_the_turn_sum() {
        let mut parser = StreamParser::new();
        for cr in [110_000, 120_000, 130_000] {
            parse_line_str(&mut parser, &assistant_line(5, cr, 100, 50, None));
        }
        let chunk = parse_line_str(&mut parser, RESULT_LINE).unwrap();
        match chunk {
            StreamChunk::Result { context_usage, .. } => {
                let cu = context_usage.expect("context_usage must be present");
                assert_eq!(cu.cache_read_tokens, 130_000);
                assert_eq!(cu.input_tokens, 5);
                assert_eq!(cu.cache_write_tokens, 100);
                assert_eq!(cu.output_tokens, 50);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn sidechain_assistant_usage_never_moves_the_context_meter() {
        let mut parser = StreamParser::new();
        parse_line_str(&mut parser, &assistant_line(5, 60_000, 100, 50, None));
        parse_line_str(
            &mut parser,
            &assistant_line(9, 180_000, 900, 90, Some("toolu_task_1")),
        );
        let chunk = parse_line_str(&mut parser, RESULT_LINE).unwrap();
        match chunk {
            StreamChunk::Result { context_usage, .. } => {
                assert_eq!(context_usage.unwrap().cache_read_tokens, 60_000);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn is_sidechain_event_true_via_parent_tool_use_id() {
        let v = serde_json::json!({"parent_tool_use_id": "toolu_1"});
        assert!(is_sidechain_event(&v));
    }

    #[test]
    fn is_sidechain_event_true_via_is_sidechain_flag() {
        let v = serde_json::json!({"isSidechain": true});
        assert!(is_sidechain_event(&v));
    }

    #[test]
    fn is_sidechain_event_true_when_both_signals_present() {
        let v = serde_json::json!({"parent_tool_use_id": "toolu_1", "isSidechain": true});
        assert!(is_sidechain_event(&v));
    }

    #[test]
    fn is_sidechain_event_false_when_neither_signal_present() {
        let v = serde_json::json!({"type": "assistant"});
        assert!(!is_sidechain_event(&v));
    }

    #[test]
    fn is_sidechain_event_false_for_null_parent_and_false_is_sidechain() {
        let v = serde_json::json!({"parent_tool_use_id": null, "isSidechain": false});
        assert!(!is_sidechain_event(&v));
    }

    #[test]
    fn is_sidechain_event_false_for_non_boolean_is_sidechain() {
        let v = serde_json::json!({"isSidechain": "true"});
        assert!(!is_sidechain_event(&v));
    }

    #[test]
    fn all_zero_assistant_usage_keeps_previous_context_usage() {
        let mut parser = StreamParser::new();
        parse_line_str(&mut parser, &assistant_line(5, 60_000, 100, 50, None));
        parse_line_str(&mut parser, &assistant_line(0, 0, 0, 0, None));
        let chunk = parse_line_str(&mut parser, RESULT_LINE).unwrap();
        match chunk {
            StreamChunk::Result { context_usage, .. } => {
                assert_eq!(context_usage.unwrap().cache_read_tokens, 60_000);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn context_usage_absent_before_any_assistant_call_then_persists_across_turns() {
        let mut parser = StreamParser::new();
        match parse_line_str(&mut parser, RESULT_LINE).unwrap() {
            StreamChunk::Result { context_usage, .. } => assert!(context_usage.is_none()),
            other => panic!("expected Result, got {other:?}"),
        }
        parse_line_str(&mut parser, &assistant_line(5, 70_000, 100, 50, None));
        parse_line_str(&mut parser, RESULT_LINE).unwrap();
        match parse_line_str(&mut parser, RESULT_LINE).unwrap() {
            StreamChunk::Result { context_usage, .. } => {
                assert_eq!(context_usage.unwrap().cache_read_tokens, 70_000);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn restore_session_snapshot_seeds_context_usage_for_first_result() {
        let mut parser = StreamParser::new();
        parser.restore_session_snapshot(
            TurnUsage::default(),
            None,
            None,
            Some(TurnUsage {
                input_tokens: 2,
                output_tokens: 1_660,
                cache_read_tokens: 66_844,
                cache_write_tokens: 4_920,
            }),
        );
        match parse_line_str(&mut parser, RESULT_LINE).unwrap() {
            StreamChunk::Result { context_usage, .. } => {
                assert_eq!(context_usage.unwrap().cache_read_tokens, 66_844);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn context_usage_serializes_with_full_turn_usage_shape() {
        let chunk = StreamChunk::Result {
            session_id: "abc".to_string(),
            total_cost: None,
            usage: None,
            result_text: None,
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: Some(TurnUsage {
                input_tokens: 2,
                output_tokens: 3,
                cache_read_tokens: 4,
                cache_write_tokens: 5,
            }),
            response_ids: Vec::new(),
        };
        let json = serde_json::to_string(&chunk).unwrap();
        assert!(
            json.contains(
                "\"context_usage\":{\"input_tokens\":2,\"output_tokens\":3,\"cache_read_tokens\":4,\"cache_write_tokens\":5}"
            ),
            "unexpected serialization: {json}"
        );
    }

    #[test]
    fn slash_command_fixture_produces_result_with_text() {
        let fixture = include_str!("../tests/fixtures/slash_command_turn.ndjson");
        let mut parser = StreamParser::new();
        let chunks: Vec<StreamChunk> = fixture
            .lines()
            .filter_map(|line| parse_line_str(&mut parser, line))
            .collect();

        assert_eq!(chunks.len(), 1, "expected 1 chunk, got {}", chunks.len());
        match &chunks[0] {
            StreamChunk::Result {
                result_text,
                session_id,
                ..
            } => {
                assert_eq!(session_id, "550e8400-e29b-41d4-a716-446655440000");
                assert!(
                    result_text.is_some(),
                    "slash command should have result_text"
                );
                assert!(result_text.as_ref().unwrap().contains("Session cost"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn tool_use_start_produces_log_entry() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"Read","input":{}}}}"#;
        let (chunk, log_entry) = parse_line_full(&mut parser, line);
        assert!(chunk.is_some(), "should produce ToolStart chunk");
        let entry = log_entry.unwrap();
        assert_eq!(entry.prefix, "TOOL");
        assert!(
            entry.message.contains("start: Read (toolu_01ABC)"),
            "message: {}",
            entry.message
        );
    }

    #[test]
    fn tool_use_stop_produces_log_entry() {
        let mut parser = StreamParser::new();
        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_01ABC","name":"Read","input":{}}}}"#;
        parse_line_full(&mut parser, start);
        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
        let (chunk, log_entry) = parse_line_full(&mut parser, stop);
        assert!(chunk.is_none(), "content_block_stop should not emit chunk");
        let entry = log_entry.unwrap();
        assert_eq!(entry.prefix, "TOOL");
        assert!(
            entry.message.contains("stop: Read (toolu_01ABC)"),
            "message: {}",
            entry.message
        );
    }

    #[test]
    fn content_block_stop_without_tool_produces_no_log_entry() {
        let mut parser = StreamParser::new();
        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":99}}"#;
        let (chunk, log_entry) = parse_line_full(&mut parser, stop);
        assert!(chunk.is_none());
        assert!(log_entry.is_none());
    }

    #[test]
    fn result_produces_log_entry() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"abc123","total_cost_usd":0.003,"is_error":false,"result":""}"#;
        let (chunk, log_entry) = parse_line_full(&mut parser, line);
        assert!(chunk.is_some(), "should produce Result chunk");
        let entry = log_entry.unwrap();
        assert_eq!(entry.prefix, "RESULT");
        assert_eq!(entry.message, "turn complete");
    }

    #[test]
    fn text_delta_produces_no_log_entry() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}}"#;
        let (_chunk, log_entry) = parse_line_full(&mut parser, line);
        assert!(
            log_entry.is_none(),
            "text_delta should not produce log entry"
        );
    }

    #[test]
    fn user_tool_result_produces_log_entry() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_01ABC","content":"output","is_error":true}]}}"#;
        let (chunk, log_entry) = parse_line_full(&mut parser, line);
        assert!(chunk.is_some(), "should produce ToolResult chunk");
        let entry = log_entry.unwrap();
        assert_eq!(entry.prefix, "TOOL");
        assert!(
            entry.message.contains("result: toolu_01ABC error=true"),
            "message: {}",
            entry.message
        );
    }

    #[test]
    fn user_tool_result_no_error_produces_log_entry() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t2","content":"ok"}]}}"#;
        let (_chunk, log_entry) = parse_line_full(&mut parser, line);
        let entry = log_entry.unwrap();
        assert!(
            entry.message.contains("result: t2 error=false"),
            "message: {}",
            entry.message
        );
    }

    #[test]
    fn chat_session_new_has_no_session_log_path() {
        let session = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(session.session_log_path.is_none());
        assert!(session.drain_handles.is_empty());
    }

    #[test]
    fn chat_session_stop_on_new_does_not_create_log_file() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp
            .path()
            .join(".speedwave/logs/default/claude-session.log");
        let mut session = ChatSession::new(
            "default",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.stop().unwrap();
        assert!(
            !log_path.exists(),
            "stop() on fresh session should not create log file"
        );
    }

    #[test]
    fn turn_usage_from_usage_info_defaults_missing_cache_fields_to_zero() {
        let info = UsageInfo {
            input_tokens: 5,
            output_tokens: 7,
            cache_read_tokens: None,
            cache_write_tokens: None,
        };
        let turn = TurnUsage::from_usage_info(&info);
        assert_eq!(turn.input_tokens, 5);
        assert_eq!(turn.output_tokens, 7);
        assert_eq!(turn.cache_read_tokens, 0);
        assert_eq!(turn.cache_write_tokens, 0);
    }

    #[test]
    fn turn_usage_from_usage_info_preserves_present_cache_fields() {
        let info = UsageInfo {
            input_tokens: 1,
            output_tokens: 2,
            cache_read_tokens: Some(10),
            cache_write_tokens: Some(20),
        };
        let turn = TurnUsage::from_usage_info(&info);
        assert_eq!(turn.cache_read_tokens, 10);
        assert_eq!(turn.cache_write_tokens, 20);
    }

    #[test]
    fn turn_usage_delta_subtracts_field_by_field() {
        let prev = TurnUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 200,
            cache_write_tokens: 10,
        };
        let curr = TurnUsage {
            input_tokens: 150,
            output_tokens: 75,
            cache_read_tokens: 500,
            cache_write_tokens: 12,
        };
        let delta = TurnUsage::delta(&curr, &prev);
        assert_eq!(delta.input_tokens, 50);
        assert_eq!(delta.output_tokens, 25);
        assert_eq!(delta.cache_read_tokens, 300);
        assert_eq!(delta.cache_write_tokens, 2);
    }

    #[test]
    fn turn_usage_delta_saturates_on_reset() {
        let prev = TurnUsage {
            input_tokens: 500,
            output_tokens: 500,
            cache_read_tokens: 500,
            cache_write_tokens: 500,
        };
        let curr = TurnUsage {
            input_tokens: 100,
            output_tokens: 100,
            cache_read_tokens: 100,
            cache_write_tokens: 100,
        };
        let delta = TurnUsage::delta(&curr, &prev);
        assert_eq!(delta.input_tokens, 0);
        assert_eq!(delta.output_tokens, 0);
        assert_eq!(delta.cache_read_tokens, 0);
        assert_eq!(delta.cache_write_tokens, 0);
    }

    #[test]
    fn turn_usage_from_jsonl_maps_all_fields() {
        let u = serde_json::json!({
            "input_tokens": 12,
            "output_tokens": 34,
            "cache_read_input_tokens": 56,
            "cache_creation_input_tokens": 78,
        });
        let turn = turn_usage_from_jsonl(&u).expect("object must parse");
        assert_eq!(turn.input_tokens, 12);
        assert_eq!(turn.output_tokens, 34);
        assert_eq!(turn.cache_read_tokens, 56);
        assert_eq!(turn.cache_write_tokens, 78);
    }

    #[test]
    fn turn_usage_from_jsonl_zero_fills_missing_fields() {
        let u = serde_json::json!({ "input_tokens": 5 });
        let turn = turn_usage_from_jsonl(&u).expect("partial object must parse");
        assert_eq!(turn.input_tokens, 5);
        assert_eq!(turn.output_tokens, 0);
        assert_eq!(turn.cache_read_tokens, 0);
        assert_eq!(turn.cache_write_tokens, 0);
    }

    #[test]
    fn turn_usage_from_jsonl_zero_fills_malformed_values() {
        let u = serde_json::json!({
            "input_tokens": "many",
            "output_tokens": -3,
            "cache_read_input_tokens": 1.5,
            "cache_creation_input_tokens": null,
        });
        let turn = turn_usage_from_jsonl(&u).expect("object must parse");
        assert_eq!(turn, TurnUsage::default());
    }

    #[test]
    fn turn_usage_from_jsonl_non_object_is_none() {
        for v in [
            serde_json::Value::Null,
            serde_json::json!("usage"),
            serde_json::json!(7),
            serde_json::json!([1, 2]),
        ] {
            assert!(turn_usage_from_jsonl(&v).is_none(), "expected None for {v}");
        }
    }

    #[test]
    fn parse_result_emits_turn_usage_from_flat_per_step_usage() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"s1","is_error":false,"result":"","total_cost_usd":0.003,"usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":30,"cache_creation_input_tokens":40}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                ..
            } => {
                let t = turn_usage.expect("turn_usage should be populated");
                assert_eq!(t.input_tokens, 10);
                assert_eq!(t.output_tokens, 20);
                assert_eq!(t.cache_read_tokens, 30);
                assert_eq!(t.cache_write_tokens, 40);
                assert_eq!(turn_cost, Some(0.003));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_three_turn_cumulative_modelusage_produces_correct_deltas() {
        let mut parser = StreamParser::new();
        let t1 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.01,"modelUsage":{"claude-opus-4-7":{"inputTokens":5,"outputTokens":3,"cacheReadInputTokens":0,"cacheCreationInputTokens":10}}}"#;
        let c1 = parse_line_str(&mut parser, t1).unwrap();
        match c1 {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                ..
            } => {
                let t = turn_usage.unwrap();
                assert_eq!(t.input_tokens, 5);
                assert_eq!(t.output_tokens, 3);
                assert_eq!(t.cache_read_tokens, 0);
                assert_eq!(t.cache_write_tokens, 10);
                assert_eq!(turn_cost, Some(0.01));
            }
            other => panic!("expected Result, got {other:?}"),
        }

        let t2 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.025,"modelUsage":{"claude-opus-4-7":{"inputTokens":12,"outputTokens":8,"cacheReadInputTokens":100,"cacheCreationInputTokens":10}}}"#;
        let c2 = parse_line_str(&mut parser, t2).unwrap();
        match c2 {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                ..
            } => {
                let t = turn_usage.unwrap();
                assert_eq!(t.input_tokens, 7);
                assert_eq!(t.output_tokens, 5);
                assert_eq!(t.cache_read_tokens, 100);
                assert_eq!(t.cache_write_tokens, 0);
                assert!((turn_cost.unwrap() - 0.015).abs() < 1e-9);
            }
            other => panic!("expected Result, got {other:?}"),
        }

        let t3 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.040,"modelUsage":{"claude-opus-4-7":{"inputTokens":20,"outputTokens":13,"cacheReadInputTokens":200,"cacheCreationInputTokens":10}}}"#;
        let c3 = parse_line_str(&mut parser, t3).unwrap();
        match c3 {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                ..
            } => {
                let t = turn_usage.unwrap();
                assert_eq!(t.input_tokens, 8);
                assert_eq!(t.output_tokens, 5);
                assert_eq!(t.cache_read_tokens, 100);
                assert_eq!(t.cache_write_tokens, 0);
                assert!((turn_cost.unwrap() - 0.015).abs() < 1e-9);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_resume_session_restores_snapshot_correctly() {
        let mut parser = StreamParser::new();
        parser.restore_session_snapshot(
            TurnUsage {
                input_tokens: 100,
                output_tokens: 50,
                cache_read_tokens: 200,
                cache_write_tokens: 30,
            },
            Some(0.25),
            Some("claude-sonnet-4-6".to_string()),
            None,
        );

        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.30,"modelUsage":{"claude-sonnet-4-6":{"inputTokens":110,"outputTokens":55,"cacheReadInputTokens":200,"cacheCreationInputTokens":30}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                model,
                ..
            } => {
                let t = turn_usage.unwrap();
                assert_eq!(t.input_tokens, 10);
                assert_eq!(t.output_tokens, 5);
                assert_eq!(t.cache_read_tokens, 0);
                assert_eq!(t.cache_write_tokens, 0);
                assert!((turn_cost.unwrap() - 0.05).abs() < 1e-9);
                assert_eq!(model.as_deref(), Some("claude-sonnet-4-6"));
            }
            other => panic!("expected Result, got {other:?}"),
        }

        let snap = parser.previous_session_usage();
        assert_eq!(snap.input_tokens, 110);
        assert_eq!(snap.output_tokens, 55);
    }

    #[test]
    fn parse_result_uses_systeminit_model_when_modelusage_absent() {
        let mut parser = StreamParser::new();
        let init = r#"{"type":"system","subtype":"init","model":"claude-haiku-4-5"}"#;
        parse_line_str(&mut parser, init);

        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.001,"usage":{"input_tokens":1,"output_tokens":1}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { model, .. } => {
                assert_eq!(model.as_deref(), Some("claude-haiku-4-5"));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_without_any_usage_emits_no_turn_usage() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":""}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                model,
                ..
            } => {
                assert!(turn_usage.is_none());
                assert!(turn_cost.is_none());
                assert!(model.is_none());
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_treats_missing_cache_fields_as_zero() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.001,"usage":{"input_tokens":3,"output_tokens":4}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { turn_usage, .. } => {
                let t = turn_usage.unwrap();
                assert_eq!(t.input_tokens, 3);
                assert_eq!(t.output_tokens, 4);
                assert_eq!(t.cache_read_tokens, 0);
                assert_eq!(t.cache_write_tokens, 0);
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_first_turn_cost_uses_total_cost_when_no_prior_snapshot() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.123,"usage":{"input_tokens":1,"output_tokens":1}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { turn_cost, .. } => {
                assert_eq!(turn_cost, Some(0.123));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_turn_cost_is_none_when_total_cost_absent() {
        let mut parser = StreamParser::new();
        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","usage":{"input_tokens":1,"output_tokens":1}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result { turn_cost, .. } => {
                assert!(turn_cost.is_none());
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn new_session_resets_cumulative_snapshot_and_model() {
        let mut parser = StreamParser::new();
        parser.restore_session_snapshot(
            TurnUsage {
                input_tokens: 10,
                output_tokens: 10,
                cache_read_tokens: 10,
                cache_write_tokens: 10,
            },
            Some(0.5),
            Some("claude-opus-4-7".to_string()),
            None,
        );
        parser.new_session();
        assert_eq!(parser.previous_session_usage(), TurnUsage::default());
        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.001,"usage":{"input_tokens":2,"output_tokens":3}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                ..
            } => {
                assert_eq!(turn_usage.unwrap().input_tokens, 2);
                assert_eq!(turn_cost, Some(0.001));
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn parse_result_with_negative_cost_delta_drops_turn_cost() {
        let mut parser = StreamParser::new();
        let t1 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.50}"#;
        parse_line_str(&mut parser, t1);
        let t2 = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.30}"#;
        let chunk = parse_line_str(&mut parser, t2).unwrap();
        match chunk {
            StreamChunk::Result { turn_cost, .. } => {
                assert!(
                    turn_cost.is_none(),
                    "negative delta should drop turn_cost, got {turn_cost:?}"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn extract_cumulative_usage_sums_multiple_models() {
        let parsed: serde_json::Value = serde_json::from_str(
            r#"{
                "modelUsage": {
                    "claude-opus-4-7": {"inputTokens":5,"outputTokens":3,"cacheReadInputTokens":0,"cacheCreationInputTokens":0},
                    "claude-sonnet-4-6": {"inputTokens":2,"outputTokens":1,"cacheReadInputTokens":10,"cacheCreationInputTokens":0}
                }
            }"#,
        )
        .unwrap();
        let cumulative = extract_cumulative_usage(&parsed).unwrap();
        assert_eq!(cumulative.input_tokens, 7);
        assert_eq!(cumulative.output_tokens, 4);
        assert_eq!(cumulative.cache_read_tokens, 10);
        assert_eq!(cumulative.cache_write_tokens, 0);
    }

    #[test]
    fn extract_cumulative_usage_counts_json_float_counts() {
        let parsed: serde_json::Value = serde_json::from_str(
            r#"{
                "modelUsage": {
                    "claude-opus-4-7": {"inputTokens":7.0,"outputTokens":20.0,"cacheReadInputTokens":5,"cacheCreationInputTokens":-1.0}
                }
            }"#,
        )
        .unwrap();

        let cumulative = extract_cumulative_usage(&parsed).unwrap();

        assert_eq!(
            (
                cumulative.input_tokens,
                cumulative.output_tokens,
                cumulative.cache_read_tokens,
                cumulative.cache_write_tokens
            ),
            (7, 20, 5, 0)
        );
    }

    #[test]
    fn the_dominant_model_counts_a_json_float_output_count() {
        let parsed: serde_json::Value = serde_json::from_str(
            r#"{"claude-haiku-4-5": {"outputTokens": 3}, "claude-fable-5": {"outputTokens": 9.0}}"#,
        )
        .unwrap();

        assert_eq!(
            dominant_model_by_output_tokens(parsed.as_object()).as_deref(),
            Some("claude-fable-5")
        );
    }

    #[test]
    fn extract_cumulative_usage_returns_none_for_absent_model_usage() {
        let parsed: serde_json::Value = serde_json::from_str(r#"{"modelUsage": {}}"#).unwrap();
        assert!(extract_cumulative_usage(&parsed).is_none());
        let parsed2: serde_json::Value = serde_json::from_str(r#"{}"#).unwrap();
        assert!(extract_cumulative_usage(&parsed2).is_none());
    }

    #[test]
    fn turn_usage_serializes_with_required_cache_fields() {
        let t = TurnUsage {
            input_tokens: 1,
            output_tokens: 2,
            cache_read_tokens: 3,
            cache_write_tokens: 4,
        };
        let json = serde_json::to_string(&t).unwrap();
        assert!(json.contains("\"input_tokens\":1"));
        assert!(json.contains("\"output_tokens\":2"));
        assert!(json.contains("\"cache_read_tokens\":3"));
        assert!(json.contains("\"cache_write_tokens\":4"));
    }

    #[test]
    fn first_turn_after_resume_seed_emits_delta_not_cumulative() {
        let mut parser = StreamParser::new();
        parser.restore_session_snapshot(
            TurnUsage {
                input_tokens: 90,
                output_tokens: 40,
                cache_read_tokens: 150,
                cache_write_tokens: 20,
            },
            Some(0.20),
            Some("claude-opus-4-7".to_string()),
            None,
        );

        let line = r#"{"type":"result","session_id":"s","is_error":false,"result":"","total_cost_usd":0.27,"modelUsage":{"claude-opus-4-7":{"inputTokens":95,"outputTokens":43,"cacheReadInputTokens":150,"cacheCreationInputTokens":20}}}"#;
        let chunk = parse_line_str(&mut parser, line).unwrap();
        match chunk {
            StreamChunk::Result {
                turn_usage,
                turn_cost,
                ..
            } => {
                let t = turn_usage.expect("turn_usage must be present");
                assert_eq!(
                    t.input_tokens, 5,
                    "input delta must be 95-90, not full cumulative"
                );
                assert_eq!(
                    t.output_tokens, 3,
                    "output delta must be 43-40, not full cumulative"
                );
                assert_eq!(t.cache_read_tokens, 0);
                assert_eq!(t.cache_write_tokens, 0);
                let cost = turn_cost.expect("turn_cost must be present");
                assert!(
                    (cost - 0.07).abs() < 1e-9,
                    "cost delta must be 0.27-0.20, got {cost}"
                );
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    fn extract_fn_body<'a>(source: &'a str, fn_signature: &str) -> &'a str {
        let after_sig = source
            .split(fn_signature)
            .nth(1)
            .unwrap_or_else(|| panic!("{fn_signature} not found in source"));
        let brace_start = after_sig.find('{').expect("opening brace not found");
        let rest = &after_sig[brace_start..];
        let mut depth = 0i32;
        let mut end = 0;
        for (i, ch) in rest.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(end > 0, "closing brace not found for {fn_signature}");
        &rest[..end]
    }

    #[test]
    fn log_tag_carries_the_stream_and_the_tab_prefix() {
        assert_eq!(
            log_tag("550e8400-e29b-41d4-a716-446655440000", "STDERR"),
            "STDERR:550e8400"
        );
        assert_eq!(log_tag("ab", "SESSION"), "SESSION:ab");
    }

    #[test]
    fn start_truncates_the_session_log_only_when_no_sibling_tab_exists() {
        let source = include_str!("chat.rs");
        let body = extract_fn_body(source, "pub fn start_with_retry(");
        assert!(
            body.contains("allow_log_truncate"),
            "truncation must be gated by the caller-computed sibling check"
        );
    }

    fn captured_lines(bytes: &[u8]) -> Vec<serde_json::Value> {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn title_session() -> ChatSession {
        ChatSession::new(
            "proj",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        )
    }

    #[test]
    fn send_message_asks_for_a_session_title_right_after_the_first_message() {
        let mut session = title_session();
        let capture = session.set_test_stdin_capture();
        session
            .send_message_with_emit(&text_only("  napraw logowanie w auth.rs  "), |_| {})
            .unwrap();
        session.control_channel_for_test().close();
        drop(session);
        let lines = captured_lines(&capture.join().unwrap());
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0]["type"], "user");
        assert_eq!(lines[1]["type"], "control_request");
        assert_eq!(
            lines[1]["request"],
            serde_json::json!({
                "subtype": "generate_session_title",
                "description": "napraw logowanie w auth.rs",
                "persist": true,
            })
        );
    }

    #[test]
    fn send_message_asks_for_one_title_at_a_time_and_none_for_a_command() {
        let mut session = title_session();
        let capture = session.set_test_stdin_capture();
        session
            .send_message_with_emit(&text_only("/model claude-sonnet-5"), |_| {})
            .unwrap();
        session
            .send_message_with_emit(&text_only("pierwsza"), |_| {})
            .unwrap();
        session
            .send_message_with_emit(&text_only("druga, gdy pierwsze żądanie trwa"), |_| {})
            .unwrap();
        session.control_channel_for_test().close();
        drop(session);
        let lines = captured_lines(&capture.join().unwrap());
        let requests: Vec<&serde_json::Value> = lines
            .iter()
            .filter(|line| line["type"] == "control_request")
            .collect();
        assert_eq!(requests.len(), 1, "{lines:?}");
        assert_eq!(requests[0]["request"]["description"], "pierwsza");
    }

    #[test]
    fn send_message_rename_with_a_multi_word_name_emits_a_chip_and_asks_for_no_title() {
        let mut session = title_session();
        let capture = session.set_test_stdin_capture();
        let mut emitted: Vec<StreamChunk> = Vec::new();
        session
            .send_message_with_emit(&text_only("/rename Auth fix"), |chunk| emitted.push(chunk))
            .unwrap();
        assert!(matches!(
            emitted.as_slice(),
            [StreamChunk::ControlChip { command, argument, uuid: None }]
                if command == "rename" && argument == "Auth fix"
        ));
        drop(session);
        let lines = captured_lines(&capture.join().unwrap());
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0]["message"]["content"][0]["text"],
            "/rename Auth fix"
        );
    }

    #[test]
    fn the_stdout_reader_refreshes_the_title_after_a_result_before_draining_the_queue() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        let result_pos = prod
            .find("let result_session_id = chunks.iter().find_map")
            .expect("the reader finds the result's session id");
        let after = &prod[result_pos..];
        let refresh_pos = after
            .find("title_for_reader.refresh(")
            .expect("the reader re-reads the title after a result");
        let drain_pos = after
            .find("if drain_queued_message(")
            .expect("the reader drains the queue after a result");
        assert!(
            refresh_pos < drain_pos,
            "a queued message is written after the title state is fresh, so it asks for a title only when the transcript has none"
        );
    }

    #[test]
    fn a_resumed_session_reads_its_title_at_start() {
        let src = include_str!("chat.rs");
        let prod = src.split("\nmod tests {").next().unwrap_or(src);
        let start = prod.find("    pub fn start_with_retry(").unwrap();
        let body = &prod[start..];
        let reset = body
            .find("self.title_state.restart(")
            .expect("a start resets the title state");
        let refresh = body
            .find("self.title_state.refresh(")
            .expect("a resume announces the transcript's title");
        assert!(reset < refresh);
        assert!(body[reset..refresh].contains("if let Some(id) = resume_session_id {"));
    }

    #[test]
    fn an_error_that_ends_the_turn_marks_the_batch() {
        let ended = StreamChunk::Error {
            content: "credit balance is too low".into(),
            turn_ended: true,
            kind: None,
            response_ids: Vec::new(),
        };
        let mid_turn = StreamChunk::Error {
            content: "transient".into(),
            turn_ended: false,
            kind: None,
            response_ids: Vec::new(),
        };
        let text = StreamChunk::Text {
            content: "hi".into(),
        };
        assert_eq!(
            turn_end_event(&[text, ended]),
            Some(SessionEvent::SessionError)
        );
        assert_eq!(
            turn_end_event(&[
                StreamChunk::Text {
                    content: "hi".into()
                },
                mid_turn
            ]),
            None
        );
        assert_eq!(turn_end_event(&[]), None);
    }

    #[test]
    fn the_title_is_re_read_after_a_result_and_after_a_turn_that_ended_in_error() {
        let known = Some("95c7b744-b1e4-40d0-a855-fb3b29a81631");
        assert_eq!(
            session_to_refresh_title_for(Some("result-session"), false, known).as_deref(),
            Some("result-session")
        );
        assert_eq!(
            session_to_refresh_title_for(None, true, known).as_deref(),
            known,
            "an is_error result reaches the reader as an Error chunk without a session id"
        );
        assert_eq!(session_to_refresh_title_for(None, true, None), None);
        assert_eq!(session_to_refresh_title_for(None, false, known), None);
    }

    #[test]
    fn stream_parser_session_log_entries_carry_no_user_content() {
        const SENTINEL: &str = "SENTINEL-997-stream";
        let lines = [
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_start","index":0,
                "content_block":{"type":"tool_use","id":"toolu_S1","name":"Write","input":{"content":SENTINEL}}}}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,
                "delta":{"type":"input_json_delta","partial_json":format!("{{\"file_path\":\"/tmp/{SENTINEL}\"}}")}}}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,
                "delta":{"type":"text_delta","text":SENTINEL}}}),
            serde_json::json!({"type":"assistant","message":{"id":"msg_S","role":"assistant","model":"claude-opus-4-6",
                "content":[{"type":"text","text":SENTINEL},
                           {"type":"tool_use","id":"toolu_S1","name":"Write","input":{"command":SENTINEL}}]}}),
            serde_json::json!({"type":"user","message":{"role":"user",
                "content":[{"type":"tool_result","tool_use_id":"toolu_S1","content":SENTINEL}]}}),
            serde_json::json!({"type":"user","message":{"role":"user",
                "content":[{"type":"tool_result","tool_use_id":"toolu_S2","is_error":true,
                            "content":[{"type":"text","text":SENTINEL}]}]}}),
            serde_json::json!({"type":"user","message":{"id":"msg_U","role":"user",
                "content":[{"type":"text","text":SENTINEL}]}}),
            serde_json::json!({"type":"system","subtype":"status","message":format!("Error: {SENTINEL}")}),
            serde_json::json!({"type":"system","subtype":"status","content":format!("Compacting {SENTINEL}")}),
            serde_json::json!({"type":"result","is_error":true,"result":SENTINEL}),
            serde_json::json!({"type":"result","is_error":false,"result":SENTINEL,"session_id":"sid"}),
        ];
        let mut parser = StreamParser::new();
        let mut logged = Vec::new();
        for line in &lines {
            let (_chunks, entry) = parser.parse_line(line);
            logged.extend(entry.map(|e| format!("{}: {}", e.prefix, e.message)));
        }
        assert!(
            logged.contains(&"TOOL: start: Write (toolu_S1)".to_string()),
            "tool metadata stays in the log: {logged:?}"
        );
        assert!(
            logged.contains(&"RESULT: error: 19 chars, kind=None".to_string()),
            "the error result is logged by size: {logged:?}"
        );
        for entry in &logged {
            assert!(
                !entry.contains("SENTINEL-997"),
                "a known value reached the session log: {entry}"
            );
        }
    }

    #[test]
    fn system_message_log_entry_names_size_and_pattern_only() {
        let mut parser = StreamParser::new();
        let parsed = serde_json::json!({"type":"system","message":"You hit your limit"});
        let (chunk, entry) = parser.parse_system_message(&parsed);
        assert!(
            chunk.is_some(),
            "an actionable message still reaches the UI"
        );
        assert_eq!(
            entry.expect("system text is logged").message,
            "message: 18 chars, actionable pattern: hit your limit"
        );
    }
}
