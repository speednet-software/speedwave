use serde_json::Value;
use speedwave_harness_protocol::TurnUsage;

use crate::lines::is_sidechain_event;
use crate::model_tracker::SessionModelTracker;
use crate::usage::turn_usage_from_jsonl;

/// What the lines of a Claude Code transcript, in the order the caller scans them, say about the session: the model it runs and the context its last main-thread response used.
#[derive(Default)]
pub struct TranscriptTail {
    model: SessionModelTracker,
    context_usage: Option<TurnUsage>,
}

impl TranscriptTail {
    /// Takes one parsed transcript line, in the order the caller scans. The first line that carries a value fixes it.
    pub fn observe(&mut self, line: &Value) {
        match line["type"].as_str().unwrap_or("") {
            "system" if line["subtype"].as_str() == Some("init") => {
                if self.model().is_none() {
                    if let Some(model) = line["model"].as_str() {
                        self.model.observe_init(model);
                    }
                }
            }
            "assistant" if !is_sidechain_event(line) => {
                if self.model().is_none() {
                    if let Some(model) = line["message"]["model"].as_str() {
                        self.model.observe_assistant(model);
                    }
                }
                if self.context_usage.is_none() {
                    self.context_usage = turn_usage_from_jsonl(&line["message"]["usage"])
                        .filter(|usage| *usage != TurnUsage::default());
                }
            }
            _ => {}
        }
    }

    /// Model of the session, if a line named one.
    pub fn model(&self) -> Option<&str> {
        self.model.resolve()
    }

    /// Usage of the newest main-thread response that used tokens.
    pub fn context_usage(&self) -> Option<&TurnUsage> {
        self.context_usage.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assistant(model: &str, output_tokens: u64) -> Value {
        json!({"type":"assistant","message":{"model":model,"usage":{"input_tokens":3,"output_tokens":output_tokens}}})
    }

    fn init(model: &str) -> Value {
        json!({"type":"system","subtype":"init","model":model})
    }

    #[test]
    fn the_first_line_seen_fixes_the_model_and_the_usage() {
        let mut tail = TranscriptTail::default();
        tail.observe(&assistant("claude-sonnet-5", 7));
        tail.observe(&assistant("claude-fable-5", 9));
        tail.observe(&init("claude-haiku-4-5"));

        assert_eq!(tail.model(), Some("claude-sonnet-5"));
        assert_eq!(tail.context_usage().map(|u| u.output_tokens), Some(7));
    }

    #[test]
    fn a_session_start_line_gives_the_model_when_no_response_does() {
        let mut tail = TranscriptTail::default();
        tail.observe(&init("claude-fable-5"));

        assert_eq!(tail.model(), Some("claude-fable-5"));
        assert_eq!(tail.context_usage(), None);
    }

    #[test]
    fn synthetic_and_empty_response_models_are_ignored() {
        let mut tail = TranscriptTail::default();
        tail.observe(&assistant(crate::model_tracker::SYNTHETIC_MODEL, 5));
        tail.observe(&assistant("", 5));
        tail.observe(&init("claude-fable-5"));

        assert_eq!(tail.model(), Some("claude-fable-5"));
    }

    #[test]
    fn a_subagent_response_counts_for_neither_model_nor_usage() {
        let mut tail = TranscriptTail::default();
        let mut side = assistant("claude-haiku-4-5", 4);
        side["isSidechain"] = json!(true);
        tail.observe(&side);

        assert_eq!(tail.model(), None);
        assert_eq!(tail.context_usage(), None);
    }

    #[test]
    fn a_response_with_no_tokens_is_not_the_context_usage() {
        let mut tail = TranscriptTail::default();
        tail.observe(&json!({"type":"assistant","message":{"model":"m","usage":{}}}));
        tail.observe(&assistant("m", 6));

        assert_eq!(tail.context_usage().map(|u| u.output_tokens), Some(6));
    }

    #[test]
    fn nothing_observed_resolves_nothing() {
        let tail = TranscriptTail::default();

        assert_eq!(tail.model(), None);
        assert_eq!(tail.context_usage(), None);
    }
}
