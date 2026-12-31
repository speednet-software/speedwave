use serde::Serialize;
use speedwave_runtime::api::chat::{ChatEvent, ChatService, TabStreamChunk};
use tauri::Emitter;
use tokio::sync::broadcast::error::RecvError;

pub(crate) const SESSION_INFO_EVENT: &str = "chat_session_info";
pub(crate) const MODEL_SWITCH_FAILED_EVENT: &str = "chat_model_switch_failed";
pub(crate) const TITLE_CHANGED_EVENT: &str = "chat_title_changed";
pub(crate) const RESYNC_REQUIRED_EVENT: &str = "chat_resync_required";

pub(crate) fn start(app: tauri::AppHandle, chat: &ChatService) {
    let mut events = chat.subscribe().events;
    let spawned = std::thread::Builder::new()
        .name("chat-events".to_string())
        .spawn(move || loop {
            match events.blocking_recv() {
                Ok(event) => forward(&app, event),
                Err(RecvError::Lagged(missed)) => {
                    log::warn!("chat events lagged, {missed} events were dropped");
                    emit(&app, RESYNC_REQUIRED_EVENT, &());
                }
                Err(RecvError::Closed) => break,
            }
        });
    if let Err(e) = spawned {
        log::error!("failed to start the chat event translator: {e}");
    }
}

fn forward(app: &tauri::AppHandle, event: ChatEvent) {
    match event {
        ChatEvent::Chunk { tab_id, chunk } => {
            let wrapped = TabStreamChunk {
                tab_id: &tab_id,
                chunk,
            };
            if let Err(e) = app.emit("chat_stream", wrapped) {
                log::warn!("failed to emit chat_stream event: {e}");
            }
        }
        ChatEvent::SessionInfo(payload) => emit(app, SESSION_INFO_EVENT, &payload),
        ChatEvent::ModelSwitchFailed(payload) => emit(app, MODEL_SWITCH_FAILED_EVENT, &payload),
        ChatEvent::TitleChanged(payload) => emit(app, TITLE_CHANGED_EVENT, &payload),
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
