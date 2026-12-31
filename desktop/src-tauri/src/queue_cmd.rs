use std::sync::Arc;

use serde::{Deserialize, Serialize};
use speedwave_runtime::api::chat::ChatService;
use speedwave_runtime::api::stream::QueuedMessage;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct QueuedMessagePayload {
    pub text: String,
    pub queued_at: u64,
}

impl From<QueuedMessage> for QueuedMessagePayload {
    fn from(m: QueuedMessage) -> Self {
        Self {
            text: m.text,
            queued_at: m.queued_at,
        }
    }
}

impl From<QueuedMessagePayload> for QueuedMessage {
    fn from(p: QueuedMessagePayload) -> Self {
        Self {
            text: p.text,
            queued_at: p.queued_at,
        }
    }
}

#[tauri::command]
pub async fn queue_message(
    session_id: String,
    text: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<Option<QueuedMessagePayload>, String> {
    let prior = state
        .queue_message(&session_id, text)?
        .map(QueuedMessagePayload::from);
    Ok(prior)
}

#[tauri::command]
pub async fn cancel_queued_message(
    session_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<bool, String> {
    state.cancel_queued_message(&session_id)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "unwrap is fine in test assertions")]
mod tests {
    use super::*;
    use speedwave_runtime::api::session::QueuedMessageService;

    #[test]
    fn queued_message_payload_roundtrips_runtime_type() {
        let runtime = QueuedMessage {
            text: "ping".into(),
            queued_at: 7,
        };
        let payload: QueuedMessagePayload = runtime.clone().into();
        assert_eq!(payload.text, "ping");
        assert_eq!(payload.queued_at, 7);
        let back: QueuedMessage = payload.into();
        assert_eq!(back, runtime);
    }

    #[tokio::test]
    async fn queue_then_peek_returns_message() {
        let svc = QueuedMessageService::new();
        let prior = svc.queue(
            "s1",
            QueuedMessage {
                text: "x".into(),
                queued_at: 1,
            },
        );
        assert!(prior.is_none());
        let peeked = svc.peek("s1").unwrap();
        assert_eq!(peeked.text, "x");
    }

    #[tokio::test]
    async fn cancel_clears_slot() {
        let svc = QueuedMessageService::new();
        svc.queue(
            "s1",
            QueuedMessage {
                text: "x".into(),
                queued_at: 1,
            },
        );
        assert!(svc.cancel("s1"));
        assert!(svc.peek("s1").is_none());
        assert!(!svc.cancel("s1"));
    }
}
