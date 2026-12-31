//! Tauri command — retry the last assistant turn via Claude Code's native
//! `--resume-session-at` flag (ADR-046).

use std::sync::Arc;

use speedwave_runtime::api::chat::{ChatService, RetryError};

/// Tauri command — retry the last assistant turn in the given tab's session, rewinding
/// to the frontend-supplied `session_id`/`user_uuid` (ADR-046).
#[tauri::command]
pub async fn retry_last_turn(
    tab_id: String,
    session_id: String,
    user_uuid: String,
    model: Option<String>,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), RetryError> {
    log::info!(
        "retry_last_turn: session_id_len={} user_uuid_len={}",
        session_id.len(),
        user_uuid.len()
    );
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        chat.retry_last_turn(&tab_id, &session_id, &user_uuid, model.as_deref())
    })
    .await
    .map_err(|e| RetryError::ResumeFailed(format!("join error: {e}")))?
}
