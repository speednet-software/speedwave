use serde::Serialize;
use speedwave_runtime::api::chat::{ChatEvent, ChatService, SequencedEvent, TabStreamChunk};
use std::sync::Arc;
use tauri::Emitter;
use tokio::sync::broadcast::{self, error::RecvError};

pub(crate) const SESSION_INFO_EVENT: &str = "chat_session_info";
pub(crate) const MODEL_SWITCH_FAILED_EVENT: &str = "chat_model_switch_failed";
pub(crate) const TITLE_CHANGED_EVENT: &str = "chat_title_changed";
pub(crate) const RESYNC_REQUIRED_EVENT: &str = "chat_resync_required";

pub(crate) fn start(app: tauri::AppHandle, chat: &Arc<ChatService>) {
    let events = chat.subscribe().events;
    let chat = Arc::downgrade(chat);
    let spawned = std::thread::Builder::new()
        .name("chat-events".to_string())
        .spawn(move || {
            relay(
                events,
                || chat.upgrade().map(|chat| chat.subscribe().events),
                |event| forward(&app, event),
                || emit(&app, RESYNC_REQUIRED_EVENT, &()),
            )
        });
    if let Err(e) = spawned {
        log::error!("failed to start the chat event translator: {e}");
    }
}

fn relay<T: Clone>(
    mut events: broadcast::Receiver<T>,
    mut resubscribe: impl FnMut() -> Option<broadcast::Receiver<T>>,
    mut forward: impl FnMut(T),
    mut resync: impl FnMut(),
) {
    loop {
        match events.blocking_recv() {
            Ok(event) => forward(event),
            Err(RecvError::Lagged(missed)) => {
                log::warn!("chat events lagged, {missed} events were dropped");
                let Some(fresh) = resubscribe() else { break };
                events = fresh;
                resync();
            }
            Err(RecvError::Closed) => break,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Numbered<'a, T> {
    #[serde(flatten)]
    pub(crate) payload: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) seq: Option<u64>,
}

fn emit_numbered<T: Serialize>(app: &tauri::AppHandle, name: &str, payload: &T, seq: Option<u64>) {
    emit(app, name, &Numbered { payload, seq });
}

fn forward(app: &tauri::AppHandle, published: SequencedEvent) {
    let SequencedEvent { seq, event } = published;
    match event {
        ChatEvent::Chunk { tab_id, chunk } => {
            let wrapped = TabStreamChunk {
                tab_id: &tab_id,
                chunk,
            };
            emit_numbered(app, "chat_stream", &wrapped, seq);
        }
        ChatEvent::SessionInfo(payload) => emit_numbered(app, SESSION_INFO_EVENT, &payload, seq),
        ChatEvent::ModelSwitchFailed(payload) => {
            emit_numbered(app, MODEL_SWITCH_FAILED_EVENT, &payload, seq)
        }
        ChatEvent::TitleChanged(payload) => emit_numbered(app, TITLE_CHANGED_EVENT, &payload, seq),
        ChatEvent::SessionEvent {
            project,
            tab_id,
            kind,
        } => crate::notifications::notify_session_event(app, &project, &tab_id, kind),
        ChatEvent::CardsChanged(_) => {}
    }
}

fn emit<S: Serialize>(app: &tauri::AppHandle, name: &str, payload: &S) {
    if let Err(e) = app.emit(name, payload) {
        log::warn!("failed to emit {name}: {e}");
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use speedwave_runtime::api::chat::StreamChunk;

    #[test]
    fn a_numbered_payload_adds_the_number_and_keeps_every_other_field() {
        let chunk = TabStreamChunk {
            tab_id: "tab",
            chunk: StreamChunk::Text {
                content: "hello".to_string(),
            },
        };
        let plain = serde_json::to_value(&chunk).unwrap();
        let mut expected = plain.clone();
        expected["seq"] = 7.into();

        let numbered = Numbered {
            payload: &chunk,
            seq: Some(7),
        };
        let unnumbered = Numbered {
            payload: &chunk,
            seq: None,
        };

        assert_eq!(serde_json::to_value(numbered).unwrap(), expected);
        assert_eq!(serde_json::to_value(unnumbered).unwrap(), plain);
    }

    #[test]
    fn a_lagged_receiver_is_replaced_and_the_stale_events_are_not_forwarded() {
        let (sender, lagging) = broadcast::channel::<u32>(2);
        for stale in 0..4 {
            sender.send(stale).unwrap();
        }
        let mut fresh = Some(sender.subscribe());
        sender.send(10).unwrap();
        drop(sender);
        let mut forwarded = Vec::new();
        let mut resyncs = 0;

        relay(
            lagging,
            || fresh.take(),
            |event| forwarded.push(event),
            || resyncs += 1,
        );

        assert_eq!(forwarded, [10]);
        assert_eq!(resyncs, 1);
    }

    #[test]
    fn the_relay_ends_when_the_service_is_gone_after_a_lag() {
        let (sender, lagging) = broadcast::channel::<u32>(1);
        sender.send(1).unwrap();
        sender.send(2).unwrap();
        let mut resyncs = 0;

        relay(lagging, || None, |_| {}, || resyncs += 1);

        assert_eq!(resyncs, 0);
    }
}
