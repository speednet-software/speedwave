use crate::cap::{capped, safe_id};
use crate::tools::{plan_todos, tool_calls, tool_outcomes};
use crate::usage::TurnTokens;
use serde_json::Value;
use speedwave_harness_protocol::{AdapterMessage, NormalizedToolInput, ToolKind, TurnErrorKind};
use std::collections::HashSet;

const SEPARATOR: &str = "\n\n";
const FAILED_TURN: &str = "the turn failed";

#[derive(Default)]
pub(crate) struct Mapper {
    thread_id: Option<String>,
    model: Option<String>,
    turn: Option<OpenTurn>,
}

#[derive(Default)]
struct OpenTurn {
    id: Option<String>,
    interrupt_deferred: bool,
    tokens: TurnTokens,
    streamed: HashSet<String>,
    started: HashSet<String>,
    last_item: Option<String>,
    last_kind: Option<Prose>,
    last_agent: Option<(String, String)>,
    failure: Option<Failure>,
    plans: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prose {
    Text,
    Thinking,
}

struct Failure {
    message: String,
    auth: bool,
}

impl Mapper {
    pub(crate) fn bind(&mut self, thread_id: String, model: Option<String>) {
        self.thread_id = Some(thread_id);
        if model.is_some() {
            self.model = model;
        }
        self.turn = None;
    }

    pub(crate) fn unbind(&mut self) {
        self.thread_id = None;
        self.model = None;
        self.turn = None;
    }

    pub(crate) fn thread_id(&self) -> Option<&str> {
        self.thread_id.as_deref()
    }

    pub(crate) fn begin_turn(&mut self) {
        self.turn = Some(OpenTurn::default());
    }

    pub(crate) fn is_open(&self) -> bool {
        self.turn.is_some()
    }

    pub(crate) fn turn_id(&self) -> Option<&str> {
        self.turn.as_ref()?.id.as_deref()
    }

    pub(crate) fn defer_interrupt(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            turn.interrupt_deferred = true;
        }
    }

    pub(crate) fn learn_turn_id(&mut self, id: &str) -> bool {
        let Some(turn) = self.turn.as_mut() else {
            return false;
        };
        turn.id.get_or_insert_with(|| id.to_string());
        std::mem::take(&mut turn.interrupt_deferred)
    }

    pub(crate) fn abandon(&mut self) -> bool {
        self.turn.take().is_some()
    }

    pub(crate) fn on_notification(&mut self, method: &str, params: &Value) -> Vec<AdapterMessage> {
        if !self.is_ours(params) {
            return Vec::new();
        }
        match method {
            "turn/started" => self.turn_started(params),
            "turn/completed" => self.turn_completed(params),
            "model/rerouted" => {
                if let Some(model) = params["toModel"].as_str() {
                    self.model = Some(model.to_string());
                }
                Vec::new()
            }
            _ => self.in_turn(method, params),
        }
    }

    fn is_ours(&self, params: &Value) -> bool {
        let thread_ok = match (params["threadId"].as_str(), self.thread_id.as_deref()) {
            (Some(theirs), Some(ours)) => theirs == ours,
            (Some(_), None) => false,
            (None, _) => true,
        };
        let turn_id = params["turnId"]
            .as_str()
            .or_else(|| params["turn"]["id"].as_str());
        let turn_ok = match (turn_id, self.turn_id()) {
            (Some(theirs), Some(ours)) => theirs == ours,
            _ => true,
        };
        thread_ok && turn_ok
    }

    fn turn_started(&mut self, params: &Value) -> Vec<AdapterMessage> {
        if let (Some(turn), Some(id)) = (self.turn.as_mut(), params["turn"]["id"].as_str()) {
            turn.id.get_or_insert_with(|| id.to_string());
        }
        Vec::new()
    }

    fn in_turn(&mut self, method: &str, params: &Value) -> Vec<AdapterMessage> {
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        match method {
            "item/agentMessage/delta" => turn.delta(Prose::Text, params),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                turn.delta(Prose::Thinking, params)
            }
            "item/reasoning/summaryPartAdded" => turn.part_added(params),
            "item/started" => turn.item_started(&params["item"]),
            "item/completed" => turn.item_completed(&params["item"]),
            "thread/tokenUsage/updated" => {
                turn.tokens.record(&params["tokenUsage"]);
                Vec::new()
            }
            "turn/plan/updated" => turn.plan(params),
            "error" => {
                turn.error(params);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn turn_completed(&mut self, params: &Value) -> Vec<AdapterMessage> {
        let turn = &params["turn"];
        let status = turn["status"].as_str().unwrap_or_default();
        if !matches!(status, "completed" | "interrupted" | "failed") {
            return Vec::new();
        }
        let Some(open) = self.turn.take() else {
            return Vec::new();
        };
        if status == "failed" {
            return vec![open.failed(&turn["error"])];
        }
        vec![AdapterMessage::TurnEnd {
            session_id: self.thread_id.clone(),
            total_cost: None,
            usage: open.tokens.usage_info(),
            result_text: open
                .last_agent
                .as_ref()
                .map(|(_, text)| capped(text.clone())),
            context_window_size: open.tokens.window(),
            assistant_uuid: open.last_agent.as_ref().map(|(id, _)| safe_id(id)),
            turn_usage: open.tokens.turn_usage(),
            turn_cost: None,
            model: self.model.clone(),
            context_usage: open.tokens.context_usage(),
            response_ids: Vec::new(),
        }]
    }
}

impl OpenTurn {
    fn delta(&mut self, kind: Prose, params: &Value) -> Vec<AdapterMessage> {
        let (Some(item), Some(text)) = (params["itemId"].as_str(), params["delta"].as_str()) else {
            return Vec::new();
        };
        self.streamed.insert(item.to_string());
        self.prose(kind, item, text.to_string())
    }

    fn part_added(&mut self, params: &Value) -> Vec<AdapterMessage> {
        let Some(item) = params["itemId"].as_str() else {
            return Vec::new();
        };
        if params["summaryIndex"].as_u64().unwrap_or(0) == 0 {
            return Vec::new();
        }
        self.streamed.insert(item.to_string());
        vec![AdapterMessage::Thinking {
            content: SEPARATOR.to_string(),
        }]
    }

    fn prose(&mut self, kind: Prose, item: &str, text: String) -> Vec<AdapterMessage> {
        let separate = self.last_kind == Some(kind) && self.last_item.as_deref() != Some(item);
        self.last_kind = Some(kind);
        self.last_item = Some(item.to_string());
        let content = if separate {
            format!("{SEPARATOR}{text}")
        } else {
            text
        };
        vec![match kind {
            Prose::Text => AdapterMessage::Text { content },
            Prose::Thinking => AdapterMessage::Thinking { content },
        }]
    }

    fn item_started(&mut self, item: &Value) -> Vec<AdapterMessage> {
        if item["type"].as_str() == Some("fileChange") {
            return Vec::new();
        }
        self.start_tools(item)
    }

    fn item_completed(&mut self, item: &Value) -> Vec<AdapterMessage> {
        let id = item["id"].as_str().unwrap_or_default();
        match item["type"].as_str() {
            Some("agentMessage") => self.finish_agent_message(id, item),
            Some("reasoning") => self.finish_reasoning(id, item),
            Some("plan") => self.finish_plan(id, item),
            _ => self.finish_tools(item),
        }
    }

    fn finish_agent_message(&mut self, id: &str, item: &Value) -> Vec<AdapterMessage> {
        let text = item["text"].as_str().unwrap_or_default().to_string();
        let mut out = Vec::new();
        if !self.streamed.contains(id) && !text.is_empty() {
            out = self.prose(Prose::Text, id, text.clone());
        }
        if !text.is_empty() {
            self.last_agent = Some((id.to_string(), text));
        }
        out
    }

    fn finish_reasoning(&mut self, id: &str, item: &Value) -> Vec<AdapterMessage> {
        if self.streamed.contains(id) {
            return Vec::new();
        }
        match reasoning_text(item) {
            Some(text) => self.prose(Prose::Thinking, id, text),
            None => Vec::new(),
        }
    }

    fn finish_plan(&mut self, id: &str, item: &Value) -> Vec<AdapterMessage> {
        match item["text"].as_str() {
            Some(text) if !self.streamed.contains(id) && !text.is_empty() => {
                self.prose(Prose::Text, id, text.to_string())
            }
            _ => Vec::new(),
        }
    }

    fn start_tools(&mut self, item: &Value) -> Vec<AdapterMessage> {
        let mut out = Vec::new();
        for call in tool_calls(item) {
            if self.started.insert(call.id.clone()) {
                self.last_kind = None;
                out.push(AdapterMessage::ToolStart {
                    tool_id: call.id.clone(),
                    tool_name: call.name,
                    kind: call.kind,
                });
                out.push(AdapterMessage::ToolInputComplete {
                    tool_id: call.id,
                    input: call.input,
                });
            }
        }
        out
    }

    fn finish_tools(&mut self, item: &Value) -> Vec<AdapterMessage> {
        let mut out = self.start_tools(item);
        out.extend(
            tool_outcomes(item)
                .into_iter()
                .map(|outcome| AdapterMessage::ToolResult {
                    tool_id: outcome.id,
                    content: outcome.content,
                    is_error: outcome.is_error,
                }),
        );
        out
    }

    fn plan(&mut self, params: &Value) -> Vec<AdapterMessage> {
        self.plans += 1;
        self.last_kind = None;
        let turn = params["turnId"].as_str().unwrap_or("turn");
        let tool_id = format!("plan-{}-{}", safe_id(turn), self.plans);
        vec![
            AdapterMessage::ToolStart {
                tool_id: tool_id.clone(),
                tool_name: "update_plan".to_string(),
                kind: ToolKind::TodoWrite,
            },
            AdapterMessage::ToolInputComplete {
                tool_id: tool_id.clone(),
                input: NormalizedToolInput::TodoWrite {
                    todos: plan_todos(&params["plan"]),
                },
            },
            AdapterMessage::ToolResult {
                tool_id,
                content: String::new(),
                is_error: false,
            },
        ]
    }

    fn error(&mut self, params: &Value) {
        if params["willRetry"].as_bool() == Some(true) {
            return;
        }
        self.failure = Some(Failure::of(&params["error"]));
    }

    fn failed(self, error: &Value) -> AdapterMessage {
        let reported = Failure::of(error);
        let failure = if reported.message.is_empty() {
            self.failure.unwrap_or(reported)
        } else {
            reported
        };
        let content = if failure.message.is_empty() {
            FAILED_TURN.to_string()
        } else {
            capped(failure.message)
        };
        AdapterMessage::Error {
            content,
            turn_ended: true,
            kind: failure.auth.then_some(TurnErrorKind::AuthenticationFailed),
            response_ids: Vec::new(),
        }
    }
}

impl Failure {
    fn of(error: &Value) -> Self {
        Self {
            message: error["message"].as_str().unwrap_or_default().to_string(),
            auth: is_auth(&error["codexErrorInfo"]),
        }
    }
}

pub(crate) fn reasoning_text(item: &Value) -> Option<String> {
    let parts = |key: &str| -> Vec<String> {
        item[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut texts = parts("summary");
    if texts.is_empty() {
        texts = parts("content");
    }
    (!texts.is_empty()).then(|| texts.join(SEPARATOR))
}

fn is_auth(info: &Value) -> bool {
    match info {
        Value::String(name) => name.eq_ignore_ascii_case("unauthorized"),
        Value::Object(variants) => variants
            .values()
            .any(|variant| variant["httpStatusCode"].as_u64() == Some(401)),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
