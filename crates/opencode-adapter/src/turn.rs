use std::collections::{HashMap, HashSet};

use speedwave_harness_protocol::{AdapterMessage, TurnErrorKind, TurnUsage, UsageInfo};

use crate::events::{ServerError, ServerEvent, Tokens};
use crate::messages::{Assistant, Part, ToolPart, ToolState};
use crate::tools::{kind_of_name, normalize};

const MAX_TEXT_BYTES: usize = 1024 * 1024;
const TRUNCATED: &str = "\n[truncated]";

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Ending {
    Succeeded,
    Interrupted,
    Failed(Option<ServerError>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Started,
    Input,
    Done,
}

#[derive(Debug)]
struct Tool {
    name: String,
    stage: Stage,
    live: bool,
}

#[derive(Debug, Default)]
struct Progress {
    text: usize,
    reasoning: usize,
}

#[derive(Debug)]
pub(crate) struct Turn {
    open: bool,
    messages: HashMap<String, Progress>,
    tools: HashMap<String, Tool>,
    owned: HashSet<String>,
    counted: HashSet<String>,
    usage: TurnUsage,
    last_step: Option<TurnUsage>,
    last_message: Option<String>,
    last_text: (String, String),
    last_error: Option<ServerError>,
    model: String,
    context_window: Option<u64>,
}

impl Turn {
    pub(crate) fn new(model: String, context_window: Option<u64>) -> Self {
        Self {
            open: false,
            messages: HashMap::new(),
            tools: HashMap::new(),
            owned: HashSet::new(),
            counted: HashSet::new(),
            usage: TurnUsage::default(),
            last_step: None,
            last_message: None,
            last_text: (String::new(), String::new()),
            last_error: None,
            model,
            context_window,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn is_active(&self) -> bool {
        !self.messages.is_empty() || !self.tools.is_empty() || !self.counted.is_empty()
    }

    pub(crate) fn set_model(&mut self, model: String, context_window: Option<u64>) {
        self.model = model;
        self.context_window = context_window;
    }

    pub(crate) fn start(&mut self) {
        let model = std::mem::take(&mut self.model);
        *self = Self::new(model, self.context_window);
        self.open = true;
    }

    pub(crate) fn event(&mut self, event: &ServerEvent) -> Vec<AdapterMessage> {
        match event {
            ServerEvent::TextDelta { message, delta, .. } => self.text_delta(message, delta, false),
            ServerEvent::ReasoningDelta { message, delta, .. } => {
                self.text_delta(message, delta, true)
            }
            ServerEvent::ToolInputStarted { id, name, .. } => self.tool_started(id, name, true),
            ServerEvent::ToolInputDelta { id, delta, .. } => self.tool_delta(id, delta),
            ServerEvent::ToolCalled { id, input, .. } => self.tool_input(id, input),
            ServerEvent::ToolSucceeded { id, text, .. } => self.tool_result(id, text, false),
            ServerEvent::ToolFailed { id, message, .. } => self.tool_result(id, message, true),
            ServerEvent::StepEnded {
                message, tokens, ..
            } => {
                if !self.owned.contains(message) {
                    self.count(message, *tokens);
                }
                Vec::new()
            }
            ServerEvent::StepFailed { error, .. } => {
                self.last_error = Some(error.clone());
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub(crate) fn reconcile(&mut self, snapshot: &[&Assistant]) -> Vec<AdapterMessage> {
        let mut out = Vec::new();
        for assistant in snapshot {
            self.owned.insert(assistant.id.clone());
            out.extend(self.reconcile_message(assistant));
        }
        out
    }

    pub(crate) fn end(&mut self, session_id: &str, ending: Ending) -> Vec<AdapterMessage> {
        let message = match ending {
            Ending::Failed(error) => {
                let last = self.last_error.take();
                self.failure(error.or(last))
            }
            Ending::Succeeded | Ending::Interrupted => self.turn_end(session_id),
        };
        let model = std::mem::take(&mut self.model);
        *self = Self::new(model, self.context_window);
        vec![message]
    }

    fn text_delta(&mut self, message: &str, delta: &str, reasoning: bool) -> Vec<AdapterMessage> {
        if self.owned.contains(message) {
            return Vec::new();
        }
        let progress = self.messages.entry(message.to_string()).or_default();
        let counter = if reasoning {
            &mut progress.reasoning
        } else {
            &mut progress.text
        };
        *counter += delta.len();
        self.last_message = Some(message.to_string());
        let content = delta.to_string();
        if reasoning {
            vec![AdapterMessage::Thinking { content }]
        } else {
            self.remember_text(message, delta);
            vec![AdapterMessage::Text { content }]
        }
    }

    fn remember_text(&mut self, message: &str, delta: &str) {
        if self.last_text.0 != message {
            self.last_text = (message.to_string(), String::new());
        }
        if self.last_text.1.len() < MAX_TEXT_BYTES {
            self.last_text.1.push_str(delta);
        }
    }

    fn tool_started(&mut self, id: &str, name: &str, live: bool) -> Vec<AdapterMessage> {
        if self.tools.contains_key(id) {
            return Vec::new();
        }
        self.tools.insert(
            id.to_string(),
            Tool {
                name: name.to_string(),
                stage: Stage::Started,
                live,
            },
        );
        vec![AdapterMessage::ToolStart {
            tool_id: id.to_string(),
            tool_name: name.to_string(),
            kind: kind_of_name(name),
        }]
    }

    fn tool_delta(&mut self, id: &str, delta: &str) -> Vec<AdapterMessage> {
        match self.tools.get(id) {
            Some(tool) if tool.live && tool.stage == Stage::Started => {
                vec![AdapterMessage::ToolInputDelta {
                    tool_id: id.to_string(),
                    partial_json: delta.to_string(),
                }]
            }
            _ => Vec::new(),
        }
    }

    fn tool_input(&mut self, id: &str, input: &serde_json::Value) -> Vec<AdapterMessage> {
        let mut out = self.tool_started(id, "tool", true);
        let Some(tool) = self.tools.get_mut(id) else {
            return out;
        };
        if tool.stage < Stage::Input {
            tool.stage = Stage::Input;
            out.push(AdapterMessage::ToolInputComplete {
                tool_id: id.to_string(),
                input: normalize(&tool.name, input),
            });
        }
        out
    }

    fn tool_result(&mut self, id: &str, text: &str, is_error: bool) -> Vec<AdapterMessage> {
        let mut out = self.tool_started(id, "tool", true);
        let Some(tool) = self.tools.get_mut(id) else {
            return out;
        };
        if tool.stage < Stage::Done {
            tool.stage = Stage::Done;
            out.push(AdapterMessage::ToolResult {
                tool_id: id.to_string(),
                content: clip(text),
                is_error,
            });
        }
        out
    }

    fn count(&mut self, message: &str, tokens: Tokens) {
        if !self.counted.insert(message.to_string()) {
            return;
        }
        let step = TurnUsage {
            input_tokens: tokens.input,
            output_tokens: tokens.output,
            cache_read_tokens: tokens.cache_read,
            cache_write_tokens: tokens.cache_write,
        };
        self.usage.input_tokens += step.input_tokens;
        self.usage.output_tokens += step.output_tokens;
        self.usage.cache_read_tokens += step.cache_read_tokens;
        self.usage.cache_write_tokens += step.cache_write_tokens;
        self.last_step = Some(step);
    }

    fn reconcile_message(&mut self, assistant: &Assistant) -> Vec<AdapterMessage> {
        let mut out = Vec::new();
        let mut text_seen = 0usize;
        let mut reasoning_seen = 0usize;
        let mut full_text = String::new();
        self.last_message = Some(assistant.id.clone());
        let emitted = self.messages.entry(assistant.id.clone()).or_default();
        let (mut text_done, mut reasoning_done) = (emitted.text, emitted.reasoning);
        for part in &assistant.parts {
            match part {
                Part::Text(text) => {
                    full_text.push_str(text);
                    let new = unseen(text, text_seen, text_done);
                    text_seen += text.len();
                    text_done = text_done.max(text_seen);
                    if !new.is_empty() {
                        out.push(AdapterMessage::Text { content: new });
                    }
                }
                Part::Reasoning(text) => {
                    let new = unseen(text, reasoning_seen, reasoning_done);
                    reasoning_seen += text.len();
                    reasoning_done = reasoning_done.max(reasoning_seen);
                    if !new.is_empty() {
                        out.push(AdapterMessage::Thinking { content: new });
                    }
                }
                Part::Tool(tool) => out.extend(self.reconcile_tool(tool)),
            }
        }
        if let Some(emitted) = self.messages.get_mut(&assistant.id) {
            emitted.text = text_done;
            emitted.reasoning = reasoning_done;
        }
        if !full_text.is_empty() {
            self.last_text = (assistant.id.clone(), full_text);
        }
        if assistant.completed {
            if let Some(tokens) = assistant.tokens {
                self.count(&assistant.id, tokens);
            }
        }
        if let Some(error) = &assistant.error {
            self.last_error = Some(error.clone());
        }
        out
    }

    fn reconcile_tool(&mut self, tool: &ToolPart) -> Vec<AdapterMessage> {
        let mut out = self.tool_started(&tool.id, &tool.name, false);
        match &tool.state {
            ToolState::Streaming => {}
            ToolState::Running(input) => out.extend(self.tool_input(&tool.id, input)),
            ToolState::Done { input, text } => {
                out.extend(self.tool_input(&tool.id, input));
                out.extend(self.tool_result(&tool.id, text, false));
            }
            ToolState::Failed { input, message } => {
                out.extend(self.tool_input(&tool.id, input));
                out.extend(self.tool_result(&tool.id, message, true));
            }
        }
        out
    }

    fn turn_end(&self, session_id: &str) -> AdapterMessage {
        let result_text = Some(clip(&self.last_text.1)).filter(|t| !t.is_empty());
        AdapterMessage::TurnEnd {
            session_id: Some(session_id.to_string()),
            total_cost: None,
            usage: self.last_step.map(|step| UsageInfo {
                input_tokens: step.input_tokens,
                output_tokens: step.output_tokens,
                cache_read_tokens: Some(step.cache_read_tokens),
                cache_write_tokens: Some(step.cache_write_tokens),
            }),
            result_text,
            context_window_size: self.context_window,
            assistant_uuid: self.last_message.clone(),
            turn_usage: Some(self.usage),
            turn_cost: None,
            model: Some(self.model.clone()),
            context_usage: self.last_step,
            response_ids: Vec::new(),
        }
    }

    fn failure(&self, error: Option<ServerError>) -> AdapterMessage {
        let authentication = error
            .as_ref()
            .is_some_and(|e| matches!(e.status, Some(401 | 403)));
        let content = error.map_or_else(
            || "OpenCode ended the turn with an error".to_string(),
            |e| clip(&e.message),
        );
        AdapterMessage::Error {
            content,
            turn_ended: true,
            kind: authentication.then_some(TurnErrorKind::AuthenticationFailed),
            response_ids: Vec::new(),
        }
    }
}

fn unseen(part: &str, part_start: usize, emitted: usize) -> String {
    let skip = emitted.saturating_sub(part_start).min(part.len());
    let mut at = skip;
    while !part.is_char_boundary(at) {
        at += 1;
    }
    part[at..].to_string()
}

fn clip(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_string();
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{TRUNCATED}", &text[..end])
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use speedwave_harness_protocol::{NormalizedToolInput, ToolKind};

    use super::*;

    fn turn() -> Turn {
        let mut turn = Turn::new("m".into(), Some(1000));
        turn.start();
        turn
    }

    fn text_delta(message: &str, delta: &str) -> ServerEvent {
        ServerEvent::TextDelta {
            session: "s".into(),
            message: message.into(),
            delta: delta.into(),
        }
    }

    fn assistant(id: &str, completed: bool, parts: Vec<Part>) -> Assistant {
        Assistant {
            id: id.into(),
            parts,
            completed,
            tokens: Some(Tokens {
                input: 5,
                output: 7,
                reasoning: 0,
                cache_read: 1,
                cache_write: 2,
            }),
            error: None,
            model: None,
            created: None,
        }
    }

    fn tool_part(id: &str, state: ToolState) -> Part {
        Part::Tool(ToolPart {
            id: id.into(),
            name: "bash".into(),
            state,
        })
    }

    #[test]
    fn text_and_reasoning_deltas_become_text_and_thinking() {
        let mut turn = turn();

        let out = [
            turn.event(&ServerEvent::ReasoningDelta {
                session: "s".into(),
                message: "a".into(),
                delta: "hm".into(),
            }),
            turn.event(&text_delta("a", "Hel")),
            turn.event(&text_delta("a", "lo")),
        ]
        .concat();

        assert_eq!(
            out,
            vec![
                AdapterMessage::Thinking {
                    content: "hm".into()
                },
                AdapterMessage::Text {
                    content: "Hel".into()
                },
                AdapterMessage::Text {
                    content: "lo".into()
                },
            ]
        );
    }

    #[test]
    fn a_tool_goes_from_start_through_input_to_its_result_once() {
        let mut turn = turn();
        let started = ServerEvent::ToolInputStarted {
            session: "s".into(),
            id: "t1".into(),
            name: "bash".into(),
        };
        let called = ServerEvent::ToolCalled {
            session: "s".into(),
            id: "t1".into(),
            input: json!({"command": "ls"}),
        };
        let done = ServerEvent::ToolSucceeded {
            session: "s".into(),
            id: "t1".into(),
            text: "a\nb".into(),
        };

        let out = [
            turn.event(&started),
            turn.event(&ServerEvent::ToolInputDelta {
                session: "s".into(),
                id: "t1".into(),
                delta: "{\"co".into(),
            }),
            turn.event(&called),
            turn.event(&called),
            turn.event(&done),
            turn.event(&done),
        ]
        .concat();

        assert_eq!(
            out,
            vec![
                AdapterMessage::ToolStart {
                    tool_id: "t1".into(),
                    tool_name: "bash".into(),
                    kind: ToolKind::Bash
                },
                AdapterMessage::ToolInputDelta {
                    tool_id: "t1".into(),
                    partial_json: "{\"co".into()
                },
                AdapterMessage::ToolInputComplete {
                    tool_id: "t1".into(),
                    input: NormalizedToolInput::Bash {
                        command: "ls".into()
                    }
                },
                AdapterMessage::ToolResult {
                    tool_id: "t1".into(),
                    content: "a\nb".into(),
                    is_error: false
                },
            ]
        );
    }

    #[test]
    fn a_failed_tool_reports_an_error_result() {
        let mut turn = turn();

        let out = turn.event(&ServerEvent::ToolFailed {
            session: "s".into(),
            id: "t9".into(),
            message: "boom".into(),
        });

        assert!(matches!(
            out.last(),
            Some(AdapterMessage::ToolResult { is_error: true, content, .. }) if content == "boom"
        ));
    }

    #[test]
    fn the_end_of_a_turn_sums_the_steps_and_reports_the_last_one() {
        let mut turn = turn();
        turn.event(&text_delta("m1", "done"));
        turn.event(&ServerEvent::StepEnded {
            session: "s".into(),
            message: "m1".into(),
            tokens: Tokens {
                input: 10,
                output: 2,
                reasoning: 0,
                cache_read: 3,
                cache_write: 4,
            },
        });
        turn.event(&ServerEvent::StepEnded {
            session: "s".into(),
            message: "m2".into(),
            tokens: Tokens {
                input: 20,
                output: 5,
                reasoning: 0,
                cache_read: 0,
                cache_write: 0,
            },
        });
        turn.event(&ServerEvent::StepEnded {
            session: "s".into(),
            message: "m2".into(),
            tokens: Tokens {
                input: 99,
                output: 99,
                reasoning: 0,
                cache_read: 0,
                cache_write: 0,
            },
        });

        let end = turn.end("ses_1", Ending::Succeeded);

        let AdapterMessage::TurnEnd {
            session_id,
            total_cost,
            usage,
            result_text,
            turn_usage,
            turn_cost,
            model,
            context_window_size,
            context_usage,
            ..
        } = &end[0]
        else {
            panic!("turn end")
        };
        assert_eq!(session_id.as_deref(), Some("ses_1"));
        assert_eq!((*total_cost, *turn_cost), (None, None));
        assert_eq!(
            usage.as_ref().map(|u| (u.input_tokens, u.output_tokens)),
            Some((20, 5))
        );
        assert_eq!(
            *turn_usage,
            Some(TurnUsage {
                input_tokens: 30,
                output_tokens: 7,
                cache_read_tokens: 3,
                cache_write_tokens: 4
            })
        );
        assert_eq!(context_usage.map(|c| c.input_tokens), Some(20));
        assert_eq!(result_text.as_deref(), Some("done"));
        assert_eq!(model.as_deref(), Some("m"));
        assert_eq!(*context_window_size, Some(1000));
        assert!(!turn.is_open());
    }

    #[test]
    fn a_failed_turn_is_an_error_that_ends_it_and_marks_a_rejected_credential() {
        let mut turn = turn();

        let out = turn.end(
            "s",
            Ending::Failed(Some(ServerError {
                message: "no key".into(),
                status: Some(401),
            })),
        );

        assert_eq!(
            out,
            vec![AdapterMessage::Error {
                content: "no key".into(),
                turn_ended: true,
                kind: Some(TurnErrorKind::AuthenticationFailed),
                response_ids: Vec::new()
            }]
        );
    }

    #[test]
    fn a_failure_without_details_uses_the_last_step_error() {
        let mut turn = turn();
        turn.event(&ServerEvent::StepFailed {
            session: "s".into(),
            error: ServerError {
                message: "overloaded".into(),
                status: Some(529),
            },
        });

        let out = turn.end("s", Ending::Failed(None));

        assert!(
            matches!(&out[0], AdapterMessage::Error { content, kind: None, .. } if content == "overloaded")
        );
    }

    #[test]
    fn a_snapshot_after_a_gap_emits_only_what_was_not_emitted() {
        let mut turn = turn();
        turn.event(&text_delta("a", "Hel"));
        let snapshot = assistant("a", false, vec![Part::Text("Hello wor".into())]);

        let out = turn.reconcile(&[&snapshot]);
        let later = assistant("a", true, vec![Part::Text("Hello world".into())]);
        let out2 = turn.reconcile(&[&later]);

        assert_eq!(
            out,
            vec![AdapterMessage::Text {
                content: "lo wor".into()
            }]
        );
        assert_eq!(
            out2,
            vec![AdapterMessage::Text {
                content: "ld".into()
            }]
        );
    }

    #[test]
    fn stream_text_of_a_message_the_snapshot_owns_is_not_repeated() {
        let mut turn = turn();
        let snapshot = assistant("a", false, vec![Part::Text("Hello".into())]);
        turn.reconcile(&[&snapshot]);

        let replay = turn.event(&text_delta("a", "llo"));
        let other = turn.event(&text_delta("b", "new"));

        assert_eq!(replay, Vec::new());
        assert_eq!(
            other,
            vec![AdapterMessage::Text {
                content: "new".into()
            }]
        );
    }

    #[test]
    fn a_snapshot_continues_each_text_part_where_the_stream_stopped() {
        let mut turn = turn();
        turn.event(&text_delta("a", "one"));
        turn.event(&ServerEvent::ToolInputStarted {
            session: "s".into(),
            id: "t1".into(),
            name: "bash".into(),
        });
        let snapshot = assistant(
            "a",
            false,
            vec![
                Part::Text("one".into()),
                tool_part(
                    "t1",
                    ToolState::Done {
                        input: json!({"command": "ls"}),
                        text: "x".into(),
                    },
                ),
                Part::Text("two".into()),
            ],
        );

        let out = turn.reconcile(&[&snapshot]);

        assert_eq!(out.len(), 3);
        assert!(matches!(&out[0], AdapterMessage::ToolInputComplete { .. }));
        assert!(matches!(&out[1], AdapterMessage::ToolResult { .. }));
        assert_eq!(
            out[2],
            AdapterMessage::Text {
                content: "two".into()
            }
        );
    }

    #[test]
    fn usage_of_a_completed_snapshot_message_is_counted_once_with_the_stream_step() {
        let mut turn = turn();
        let done = assistant("a", true, vec![]);
        turn.reconcile(&[&done]);
        turn.event(&ServerEvent::StepEnded {
            session: "s".into(),
            message: "a".into(),
            tokens: Tokens {
                input: 5,
                output: 7,
                reasoning: 0,
                cache_read: 1,
                cache_write: 2,
            },
        });

        let end = turn.end("s", Ending::Succeeded);

        let AdapterMessage::TurnEnd { turn_usage, .. } = &end[0] else {
            panic!("turn end")
        };
        assert_eq!(turn_usage.map(|u| u.input_tokens), Some(5));
    }

    #[test]
    fn a_multibyte_text_is_cut_on_a_character_boundary() {
        assert_eq!(unseen("zażółć", 0, 2), "żółć");
        assert_eq!(unseen("zażółć", 0, 3), "ółć");
        assert_eq!(unseen("abc", 10, 10), "abc");
        assert_eq!(unseen("abc", 10, 12), "c");
        assert_eq!(unseen("abc", 0, 99), "");
    }

    #[test]
    fn a_huge_tool_result_is_clipped_with_a_marker() {
        let mut turn = turn();

        let out = turn.event(&ServerEvent::ToolSucceeded {
            session: "s".into(),
            id: "t".into(),
            text: "x".repeat(MAX_TEXT_BYTES + 10),
        });

        let Some(AdapterMessage::ToolResult { content, .. }) = out.last() else {
            panic!("result")
        };
        assert!(content.ends_with(TRUNCATED));
        assert!(content.len() < MAX_TEXT_BYTES + 20);
    }
}
