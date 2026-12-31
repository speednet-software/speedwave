use super::store::{clip, Change, Meta, Store, MAX_FILE_BYTES, MAX_LINE_BYTES, TRUNCATION_MARK};
use crate::harness_session::StreamEvent;
use chrono::{SecondsFormat, Utc};
use speedwave_harness_protocol::{
    HistoryBlock, HistoryMessage, HistoryRole, NormalizedToolInput, SubagentCall, ToolKind,
    TurnOrigin, TurnUsage,
};
use speedwave_llm_config::ConversationPair;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const MAX_PENDING_MESSAGES: usize = 1000;
const MAX_ACTIVITIES_PER_TOOL: usize = 500;
const MAX_RESPONSE_IDS_PER_TURN: usize = 256;
const BLOCK_OVERHEAD_BYTES: usize = 128;

/// Writes the conversation of one session to the chat history while the session runs.
#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    store: Store,
    pair: ConversationPair,
    session_id: Option<String>,
    continued_from: Option<String>,
    model: Option<String>,
    title: Option<String>,
    disabled: bool,
    ready: Vec<HistoryMessage>,
    ready_bytes: usize,
    turn: Turn,
}

struct TurnEnd {
    usage: Option<TurnUsage>,
    uuid: Option<String>,
    model: Option<String>,
}

#[derive(Default)]
struct Turn {
    blocks: Vec<HistoryBlock>,
    tools: HashMap<String, usize>,
    response_ids: Vec<String>,
    bytes: usize,
}

impl Recorder {
    pub(super) fn new(
        store: Store,
        pair: ConversationPair,
        continued_from: Option<String>,
        disabled: bool,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                store,
                pair,
                session_id: continued_from.clone(),
                continued_from,
                model: None,
                title: None,
                disabled,
                ready: Vec::new(),
                ready_bytes: 0,
                turn: Turn::default(),
            })),
        }
    }

    /// Records the pair the session runs on since a switch.
    pub fn record_pair(&self, pair: ConversationPair) {
        self.lock().set_pair(pair);
    }

    /// Records a message the person sent.
    pub fn record_user_message(&self, text: &str) {
        self.lock().user_message(text);
    }

    /// Records one event of the conversation.
    pub fn record(&self, event: &StreamEvent) {
        self.lock().event(event);
    }

    /// Writes what the turn in progress holds, for a turn that ended without an end event.
    pub fn finish_turn(&self) {
        let mut inner = self.lock();
        inner.close_turn(None);
        inner.flush();
    }

    /// Takes back the last message the person sent, when it did not reach the harness.
    pub fn forget_last_user_message(&self) {
        let mut inner = self.lock();
        let last_is_text = inner
            .ready
            .last()
            .is_some_and(|m| m.role == HistoryRole::User && !m.content.is_empty());
        if last_is_text {
            if let Some(message) = inner.ready.pop() {
                inner.ready_bytes = inner.ready_bytes.saturating_sub(message_bytes(&message));
            }
        }
    }

    /// Sets the title of the conversation.
    pub fn set_title(&self, title: &str) {
        self.lock().set_title(title);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Inner {
    fn event(&mut self, event: &StreamEvent) {
        match event {
            StreamEvent::SystemInit {
                model, session_id, ..
            } => {
                self.note_model(Some(model));
                self.note_session(session_id.as_deref());
            }
            StreamEvent::Text { content } => self.turn.push_text(content),
            StreamEvent::Thinking { content } => self.turn.push_thinking(content),
            StreamEvent::ToolStart {
                tool_id,
                tool_name,
                kind,
            } => self.turn.start_tool(tool_id, tool_name, *kind),
            StreamEvent::ToolInputComplete { tool_id, input } => {
                self.turn.complete_tool(tool_id, input.normalized());
            }
            StreamEvent::ToolResult {
                tool_id,
                content,
                is_error,
            } => self.turn.finish_tool(tool_id, content, *is_error),
            StreamEvent::SubagentActivity {
                parent_tool_id,
                tool_id,
                tool_name,
                kind,
                input,
            } => self.turn.add_activity(
                parent_tool_id,
                SubagentCall {
                    tool_id: tool_id.clone(),
                    tool_name: tool_name.clone(),
                    kind: *kind,
                    input: input.normalized().clone(),
                },
            ),
            StreamEvent::Error {
                content,
                turn_ended,
                response_ids,
                ..
            } => {
                self.turn.push_error(content);
                self.turn.add_response_ids(response_ids);
                if *turn_ended {
                    self.close_turn(None);
                    self.flush();
                }
            }
            StreamEvent::Result {
                session_id,
                turn_usage,
                model,
                assistant_uuid,
                response_ids,
                ..
            } => {
                self.note_session(Some(session_id));
                self.note_model(model.as_deref());
                self.turn.add_response_ids(response_ids);
                self.close_turn(Some(TurnEnd {
                    usage: *turn_usage,
                    uuid: assistant_uuid.clone(),
                    model: model.clone(),
                }));
                self.flush();
            }
            StreamEvent::UserMessageCommit { uuid } => self.commit_user_message(uuid),
            StreamEvent::ControlChip {
                command,
                argument,
                uuid,
            } => {
                self.close_turn(None);
                self.queue(user_message(
                    String::new(),
                    vec![HistoryBlock::ControlChip {
                        command: command.clone(),
                        argument: argument.clone(),
                    }],
                    uuid.clone(),
                ));
            }
            StreamEvent::QueueDrained { text, .. } => self.user_message(text),
            StreamEvent::TurnStarted { origin } if *origin != TurnOrigin::User => {
                self.close_turn(None);
                self.queue(user_message(
                    String::new(),
                    vec![HistoryBlock::TurnOrigin { origin: *origin }],
                    None,
                ));
            }
            StreamEvent::TurnStarted { .. }
            | StreamEvent::ToolInputDelta { .. }
            | StreamEvent::AskUserQuestion { .. }
            | StreamEvent::RateLimit { .. }
            | StreamEvent::TaskStatus { .. }
            | StreamEvent::WorkflowProgress { .. } => {}
        }
    }

    fn user_message(&mut self, text: &str) {
        self.close_turn(None);
        self.queue(user_message(
            text.to_string(),
            vec![HistoryBlock::Text {
                content: text.to_string(),
            }],
            None,
        ));
    }

    fn queue(&mut self, message: HistoryMessage) {
        if !self.disabled {
            self.ready_bytes = self.ready_bytes.saturating_add(message_bytes(&message));
            self.ready.push(message);
        }
    }

    fn commit_user_message(&mut self, uuid: &str) {
        let pending = self
            .ready
            .iter_mut()
            .rev()
            .find(|m| m.role == HistoryRole::User && m.uuid.is_none() && !m.content.is_empty());
        if let Some(message) = pending {
            message.uuid = Some(uuid.to_string());
        }
    }

    fn note_model(&mut self, model: Option<&str>) {
        if let Some(model) = model.filter(|m| !m.is_empty()) {
            self.model = Some(model.to_string());
        }
    }

    fn note_session(&mut self, session_id: Option<&str>) {
        if let Some(id) = session_id.filter(|id| !id.is_empty()) {
            self.session_id = Some(id.to_string());
        }
    }

    fn close_turn(&mut self, end: Option<TurnEnd>) {
        let model = end
            .as_ref()
            .and_then(|e| e.model.clone())
            .or_else(|| self.model.clone());
        if let Some(message) = self.turn.take_message(end, model) {
            self.queue(message);
        }
    }

    fn flush(&mut self) {
        if self.disabled || self.ready.is_empty() {
            return;
        }
        let Some(id) = self.session_id.clone() else {
            if self.ready.len() > MAX_PENDING_MESSAGES || self.ready_bytes > MAX_FILE_BYTES {
                log::warn!("chat history has no session id after many messages, recording stopped");
                self.disabled = true;
                self.ready.clear();
                self.ready_bytes = 0;
            }
            return;
        };
        let batch = std::mem::take(&mut self.ready);
        self.ready_bytes = 0;
        let count = batch.len();
        let written = self.store.update(&id, |stored| {
            if !stored.exists {
                if let Some(base) = self.continued_from.as_deref().filter(|from| *from != id) {
                    if let Ok(Some(earlier)) = self.store.read(base) {
                        stored.messages = earlier.messages;
                    }
                }
                stored.meta.harness = Some(self.pair.harness().to_string());
            }
            stored.meta.pair = Some(self.pair.clone());
            stored.messages.extend(batch);
            if self.model.is_some() {
                stored.meta.model.clone_from(&self.model);
            }
            if self.title.is_some() {
                stored.meta.title.clone_from(&self.title);
            }
            (Change::Save, ())
        });
        if let Err(e) = written {
            log::warn!("could not write {count} messages to the chat history: {e}");
        }
    }

    fn set_pair(&mut self, pair: ConversationPair) {
        self.pair = pair;
        if let Some(id) = self.session_id.as_deref().filter(|_| !self.disabled) {
            self.edit_header(id, "pair", |meta| meta.pair = Some(self.pair.clone()));
        }
    }

    fn set_title(&mut self, title: &str) {
        let title = clip(title.trim());
        if !title.is_empty() && !self.disabled {
            self.title = Some(title.clone());
            if let Some(id) = self.session_id.clone() {
                self.edit_header(&id, "title", |meta| meta.title = Some(title));
            }
        }
    }

    fn edit_header(&self, id: &str, what: &str, edit: impl FnOnce(&mut Meta)) {
        let stored = self.store.update(id, |stored| {
            let before = stored.meta.clone();
            edit(&mut stored.meta);
            if stored.exists && stored.meta != before {
                (Change::Save, ())
            } else {
                (Change::Keep, ())
            }
        });
        if let Err(e) = stored {
            log::warn!("could not write the {what} to the chat history: {e}");
        }
    }
}

impl Turn {
    fn push_text(&mut self, content: &str) {
        let kept = self.admit(content);
        if !kept.is_empty() {
            match self.blocks.last_mut() {
                Some(HistoryBlock::Text { content: open }) => open.push_str(&kept),
                _ => self.blocks.push(HistoryBlock::Text { content: kept }),
            }
        }
    }

    fn push_thinking(&mut self, content: &str) {
        let kept = self.admit(content);
        if !kept.is_empty() {
            match self.blocks.last_mut() {
                Some(HistoryBlock::Thinking { content: open }) => open.push_str(&kept),
                _ => self.blocks.push(HistoryBlock::Thinking { content: kept }),
            }
        }
    }

    fn push_error(&mut self, content: &str) {
        if self.reserve(BLOCK_OVERHEAD_BYTES) {
            let kept = self.admit(content);
            self.blocks.push(HistoryBlock::Error { content: kept });
        }
    }

    fn start_tool(&mut self, tool_id: &str, tool_name: &str, kind: ToolKind) {
        let size = BLOCK_OVERHEAD_BYTES + tool_id.len() + tool_name.len();
        if !self.tools.contains_key(tool_id) && self.reserve(size) {
            self.tools.insert(tool_id.to_string(), self.blocks.len());
            self.blocks.push(HistoryBlock::ToolUse {
                tool_id: tool_id.to_string(),
                tool_name: tool_name.to_string(),
                kind,
                input: NormalizedToolInput::Generic {
                    raw_json: "{}".to_string(),
                },
                result: None,
                is_error: false,
                activities: Vec::new(),
            });
        }
    }

    fn complete_tool(&mut self, tool_id: &str, complete: &NormalizedToolInput) {
        if self.tool_mut(tool_id).is_some() && self.admit_input(complete) {
            if let Some(HistoryBlock::ToolUse { input, .. }) = self.tool_mut(tool_id) {
                *input = complete.clone();
            }
        }
    }

    fn finish_tool(&mut self, tool_id: &str, content: &str, failed: bool) {
        let kept = self.admit(content);
        if let Some(HistoryBlock::ToolUse {
            result, is_error, ..
        }) = self.tool_mut(tool_id)
        {
            *result = Some(kept);
            *is_error = failed;
        }
    }

    fn add_activity(&mut self, parent_tool_id: &str, call: SubagentCall) {
        let listed = match self.tool_mut(parent_tool_id) {
            Some(HistoryBlock::ToolUse { activities, .. }) => {
                activities.len() < MAX_ACTIVITIES_PER_TOOL
            }
            _ => false,
        };
        if listed && self.admit_input(&call.input) {
            if let Some(HistoryBlock::ToolUse { activities, .. }) = self.tool_mut(parent_tool_id) {
                activities.push(call);
            }
        }
    }

    fn admit_input(&mut self, input: &NormalizedToolInput) -> bool {
        let size = serde_json::to_string(input).map_or(MAX_LINE_BYTES, |json| json.len());
        self.reserve(size)
    }

    fn reserve(&mut self, size: usize) -> bool {
        let fits = self.bytes.saturating_add(size) <= MAX_LINE_BYTES;
        if fits {
            self.bytes += size;
        }
        fits
    }

    fn admit(&mut self, text: &str) -> String {
        let room = MAX_LINE_BYTES.saturating_sub(self.bytes);
        if text.len() <= room {
            self.bytes += text.len();
            text.to_string()
        } else if room == 0 {
            String::new()
        } else {
            let mut end = room.saturating_sub(TRUNCATION_MARK.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            self.bytes = MAX_LINE_BYTES;
            format!("{}{TRUNCATION_MARK}", &text[..end])
        }
    }

    fn add_response_ids(&mut self, ids: &[String]) {
        for id in ids {
            let listed = self.response_ids.len() < MAX_RESPONSE_IDS_PER_TURN
                && !self.response_ids.contains(id);
            if listed && self.reserve(id.len()) {
                self.response_ids.push(id.clone());
            }
        }
    }

    fn tool_mut(&mut self, tool_id: &str) -> Option<&mut HistoryBlock> {
        let index = *self.tools.get(tool_id)?;
        self.blocks.get_mut(index)
    }

    fn take_message(
        &mut self,
        end: Option<TurnEnd>,
        model: Option<String>,
    ) -> Option<HistoryMessage> {
        let blocks = std::mem::take(&mut self.blocks);
        let response_ids = std::mem::take(&mut self.response_ids);
        self.tools.clear();
        self.bytes = 0;
        if blocks.is_empty() {
            None
        } else {
            let (usage, uuid) = end.map_or((None, None), |e| (e.usage, e.uuid));
            Some(HistoryMessage {
                role: HistoryRole::Assistant,
                content: flat_content(&blocks),
                blocks: Some(blocks),
                timestamp: Some(now()),
                uuid,
                model,
                usage,
                response_ids: (!response_ids.is_empty()).then_some(response_ids),
            })
        }
    }
}

fn user_message(
    content: String,
    blocks: Vec<HistoryBlock>,
    uuid: Option<String>,
) -> HistoryMessage {
    HistoryMessage {
        role: HistoryRole::User,
        content,
        blocks: Some(blocks),
        timestamp: Some(now()),
        uuid,
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn message_bytes(message: &HistoryMessage) -> usize {
    serde_json::to_string(message).map_or(0, |json| json.len())
}

fn flat_content(blocks: &[HistoryBlock]) -> String {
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

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests;
