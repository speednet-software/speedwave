use std::sync::Arc;

use speedwave_runtime::api::chat::{
    validate_session_id, validate_tab_id, ChatService, ChatSnapshot, ContextUsage,
    ModelSwitchOutcome, PlanUsage, SessionInfoState, WireContentBlock,
};

use crate::types::check_project;

#[tauri::command]
pub(crate) async fn start_chat(
    project: String,
    tab_id: String,
    model: Option<String>,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    check_project(&project)?;
    validate_tab_id(&tab_id)?;
    log::info!("starting chat for project={project}");
    let chat = state.inner().clone();
    let owner = project.clone();
    crate::project_cmd::run_in_registered_project(&owner, move || {
        chat.start(&project, &tab_id, None, model.as_deref())
    })
    .await?
}

#[tauri::command]
pub(crate) async fn resume_conversation(
    project: String,
    session_id: String,
    tab_id: String,
    model: Option<String>,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    check_project(&project)?;
    validate_session_id(&session_id).map_err(|e| e.to_string())?;
    validate_tab_id(&tab_id)?;
    log::info!("resuming conversation for project={project}");
    let chat = state.inner().clone();
    let owner = project.clone();
    crate::project_cmd::run_in_registered_project(&owner, move || {
        chat.start(&project, &tab_id, Some(&session_id), model.as_deref())
    })
    .await?
}

#[tauri::command]
pub(crate) async fn close_chat_tab(
    tab_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    validate_tab_id(&tab_id)?;
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.close_tab(&tab_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn open_chat_card(
    tab_id: String,
    project: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.open_card(&tab_id, &project))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn set_active_chat_card(
    tab_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.set_active_card(&tab_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn attach_chat(
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<ChatSnapshot, String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.subscribe().snapshot)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn reset_chat_tabs(
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    log::info!("resetting chat tab registry for a freshly booted webview");
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.reset_tabs())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn send_message(
    tab_id: String,
    blocks: Vec<WireContentBlock>,
    display_text: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.send_message(&tab_id, &blocks, &display_text))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn submit_question_answer(
    tab_id: String,
    tool_use_id: String,
    question_idx: usize,
    answer: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        chat.submit_question_answer(&tab_id, &tool_use_id, question_idx, &answer)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn stop_chat(
    tab_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.stop(&tab_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn tab_owning_transcript(
    session_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<Option<String>, String> {
    state.inner().tab_owning_transcript(&session_id)
}

#[tauri::command]
pub(crate) async fn get_chat_session_info(
    project: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<SessionInfoState, String> {
    check_project(&project)?;
    Ok(state.inner().session_info(&project))
}

#[tauri::command]
pub(crate) async fn switch_chat_model(
    project: String,
    tab_id: String,
    model: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<ModelSwitchOutcome, String> {
    check_project(&project)?;
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.switch_model(&project, &tab_id, &model))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn apply_chat_effort(
    project: String,
    tab_id: String,
    level: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    check_project(&project)?;
    crate::pin_cmd::validate_effort_level(&level)?;
    let chat = state.inner().clone();
    #[cfg(feature = "e2e")]
    let applied = level.clone();
    tokio::task::spawn_blocking(move || chat.apply_effort(&project, &tab_id, &level))
        .await
        .map_err(|e| e.to_string())??;
    #[cfg(feature = "e2e")]
    crate::e2e_support::record_applied_effort(&applied);
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_plan_usage(
    project: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<PlanUsage, String> {
    check_project(&project)?;
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.plan_usage(&project))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn get_context_usage(
    project: String,
    tab_id: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<ContextUsage, String> {
    check_project(&project)?;
    let chat = state.inner().clone();
    tokio::task::spawn_blocking(move || chat.context_usage(&project, &tab_id))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    fn extract_fn_body<'a>(source: &'a str, fn_signature: &str) -> &'a str {
        let after_sig = source
            .split(fn_signature)
            .nth(1)
            .unwrap_or_else(|| panic!("{fn_signature} not found in source"));
        let brace_start = after_sig.find('{').expect("opening brace not found");
        let rest = &after_sig[brace_start..];
        let mut depth = 0i32;
        let mut end = 0;
        for (i, ch) in rest.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(end > 0, "closing brace not found for {fn_signature}");
        &rest[..end]
    }

    #[test]
    fn start_chat_delegates_to_the_service_start() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn start_chat(");
        assert!(
            body.contains("chat.start("),
            "start_chat must delegate to ChatService::start"
        );
    }

    #[test]
    fn resume_conversation_delegates_to_the_service_start() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn resume_conversation(");
        assert!(
            body.contains("chat.start("),
            "resume_conversation must delegate to ChatService::start"
        );
    }

    #[test]
    fn send_message_uses_spawn_blocking() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn send_message(");
        assert!(
            body.contains("spawn_blocking"),
            "send_message must use spawn_blocking to avoid blocking the main thread"
        );
    }

    #[test]
    fn submit_question_answer_uses_spawn_blocking() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn submit_question_answer(");
        assert!(
            body.contains("spawn_blocking"),
            "submit_question_answer must use spawn_blocking to avoid blocking the main thread"
        );
    }

    #[test]
    fn stop_chat_uses_spawn_blocking() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn stop_chat(");
        assert!(
            body.contains("spawn_blocking"),
            "stop_chat must use spawn_blocking to avoid blocking the main thread"
        );
    }

    #[test]
    fn send_message_handles_join_error() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn send_message(");
        assert!(
            body.contains(".await") && body.contains("map_err(|e| e.to_string())"),
            "send_message must handle JoinError from spawn_blocking via .await.map_err"
        );
    }

    #[test]
    fn submit_question_answer_handles_join_error() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn submit_question_answer(");
        assert!(
            body.contains(".await") && body.contains("map_err(|e| e.to_string())"),
            "submit_question_answer must handle JoinError from spawn_blocking via .await.map_err"
        );
    }

    #[test]
    fn reset_chat_tabs_clears_the_registry_inside_spawn_blocking() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn reset_chat_tabs(");
        let spawn_pos = body
            .find("spawn_blocking")
            .expect("reset_chat_tabs must use spawn_blocking to avoid blocking the main thread");
        let clear_pos = body
            .find("reset_tabs")
            .expect("reset_chat_tabs must delegate to ChatService::reset_tabs");
        assert!(
            clear_pos > spawn_pos,
            "reset_tabs must run INSIDE spawn_blocking, not before it"
        );
    }

    #[test]
    fn the_session_commands_run_the_service_inside_spawn_blocking() {
        let source = include_str!("chat_session_cmd.rs");
        for (signature, call) in [
            ("async fn close_chat_tab(", "chat.close_tab("),
            ("async fn open_chat_card(", "chat.open_card("),
            ("async fn set_active_chat_card(", "chat.set_active_card("),
            ("async fn attach_chat(", "chat.subscribe("),
            ("async fn switch_chat_model(", "chat.switch_model("),
            ("async fn apply_chat_effort(", "chat.apply_effort("),
            ("async fn get_plan_usage(", "chat.plan_usage("),
            ("async fn get_context_usage(", "chat.context_usage("),
        ] {
            let body = extract_fn_body(source, signature);
            let spawned = body
                .find("spawn_blocking")
                .unwrap_or_else(|| panic!("{signature} must use spawn_blocking"));
            let called = body
                .find(call)
                .unwrap_or_else(|| panic!("{signature} must call {call}"));
            assert!(
                spawned < called,
                "{signature} must call the service inside spawn_blocking"
            );
        }
    }

    #[test]
    fn apply_chat_effort_validates_before_spawn_blocking() {
        let source = include_str!("chat_session_cmd.rs");
        let body = extract_fn_body(source, "async fn apply_chat_effort(");
        let checked = body
            .find("validate_effort_level")
            .expect("apply_chat_effort must validate the level");
        let spawned = body
            .find("spawn_blocking")
            .expect("the session lock must not run on the async runtime");
        assert!(checked < spawned);
    }
}
