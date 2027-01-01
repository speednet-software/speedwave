use std::sync::Arc;

use speedwave_runtime::api::chat::history::{ConversationSummary, ConversationTranscript};
use speedwave_runtime::api::chat::ChatService;

use crate::types::check_project;

#[tauri::command]
pub(crate) async fn list_conversations(
    project: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<Vec<ConversationSummary>, String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        chat.list_conversations(&project)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn get_conversation(
    project: String,
    session_id: String,
    until_offset: Option<u64>,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<ConversationTranscript, String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        chat.conversation(&project, &session_id, until_offset)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn delete_conversation(
    project: String,
    session_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        chat.delete_conversation(&project, &session_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn get_project_memory(
    project: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<String, String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        chat.project_memory(&project)
    })
    .await
    .map_err(|e| e.to_string())?
}
