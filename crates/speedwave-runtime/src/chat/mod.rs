mod cards;
mod chat_registry;
mod control_channel;
mod events;
mod history;
mod model_picker;
mod operations;
mod pii_display;
mod pin;
mod retry;
mod service;
mod session;
mod session_model;
mod session_title;
mod workflow_progress;

pub use cards::{restorable, restorable_among};
pub use chat_registry::validate_tab_id;
pub use control_channel::{
    AccountInfo, ContextCategory, ContextKind, ContextUsage, ExtraUsage, ModelRow,
    ModelScopedWindow, ModelSwitchFailedEvent, ModelSwitchOutcome, PlanUsage, RateLimits,
    RateWindow, SessionInfo, SessionInfoEvent, SessionInfoState,
};
pub use events::{
    ChatEvent, ChatHost, ChatSnapshot, ChatSubscription, SessionEvent, TabSnapshot, TurnBuffer,
    CHAT_EVENT_CAPACITY,
};
pub use history::{
    last_session_model_impl, validate_session_id, ConversationMessage, ConversationSummary,
    ConversationTranscript, MessageBlock,
};
pub use model_picker::{build_picker, plan_for, ModelPicker, PickerRow};
pub use pin::ensure_effort_pin_migrated;
pub use retry::RetryError;
pub use service::{ChatService, TabSessionInfo};
pub use session::{
    claude_container_name, StreamChunk, SubagentCall, TabStreamChunk, TaskState, TurnOrigin,
    TurnUsage, UsageInfo, WireContentBlock,
};
pub use session_title::TitleChangedEvent;
pub use workflow_progress::{WorkflowAgent, WorkflowPhase};

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    #[test]
    fn exactly_one_function_creates_chunk_events_and_it_detokenizes_then_sanitizes() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("chat");
        let mut creators = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            let prod = src.split("\n#[cfg(test)]").next().unwrap_or(&src);
            for (at, _) in prod.match_indices("ChatEvent::Chunk {") {
                let after_fields = prod[at..]
                    .find('}')
                    .map_or("", |close| &prod[at + close + 1..]);
                if after_fields.trim_start().starts_with('=') {
                    continue;
                }
                let start = prod[..at].rfind("fn ").unwrap();
                let end = prod[at..].find("\n}\n").map_or(prod.len(), |end| at + end);
                creators.push(prod[start..end].to_string());
            }
        }
        assert_eq!(
            creators.len(),
            1,
            "exactly one place may create ChatEvent::Chunk; found {}: a new one bypasses \
             detokenization and sanitization",
            creators.len()
        );
        let detokenized = creators[0].find("detokenize_chunk(").unwrap();
        let sanitized = creators[0].find("sanitize_chunk(").unwrap();
        assert!(
            detokenized < sanitized,
            "the chunk is detokenized before it is sanitized"
        );
    }
}
