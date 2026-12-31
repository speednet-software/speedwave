use std::path::Path;

use std::sync::Arc;

use crate::types::check_project;
use speedwave_runtime::api::chat::{ensure_effort_pin_migrated, ChatService};
use speedwave_runtime::api::claude_settings;
use speedwave_runtime::api::settings::{self, ProjectSettings};

fn resolve_project_name(project_id: &str) -> Result<String, String> {
    check_project(project_id)?;
    let machine = settings::load_machine().map_err(|e| e.to_string())?;
    let project = machine
        .settings
        .require_project(project_id)
        .map_err(|e| e.to_string())?;
    Ok(project.name.clone())
}

pub(crate) fn validate_effort_level(level: &str) -> Result<(), String> {
    if speedwave_runtime::api::defaults::EFFORT_LEVELS.contains(&level) {
        Ok(())
    } else {
        Err(format!("unknown effort level: {level}"))
    }
}

#[tauri::command]
pub(crate) fn get_effort_pin(project_id: String) -> Result<Option<String>, String> {
    let project_name = resolve_project_name(&project_id)?;
    ensure_effort_pin_migrated(&project_name)?;
    let loaded = settings::load(&project_name).map_err(|e| e.to_string())?;
    Ok(loaded.settings.effort_pin)
}

#[tauri::command]
pub(crate) fn set_effort_pin(project_id: String, level: String) -> Result<(), String> {
    let project_name = resolve_project_name(&project_id)?;
    store_effort_pin(&project_name, &level)
}

fn store_effort_pin(project_name: &str, level: &str) -> Result<(), String> {
    validate_effort_level(level)?;
    crate::settings_edit::edit_project(project_name, |stored| {
        stored.effort_pin = Some(level.to_string());
        Ok(())
    })
}

#[tauri::command]
pub(crate) fn get_model_hint(project_id: String) -> Result<Option<String>, String> {
    let project_name = resolve_project_name(&project_id)?;
    Ok(get_model_hint_in(
        speedwave_runtime::api::consts::data_dir(),
        &project_name,
    ))
}

fn get_model_hint_in(data_dir: &Path, project: &str) -> Option<String> {
    let pin = claude_settings::get_model_pin(data_dir, project)
        .map(|pin| speedwave_runtime::api::defaults::resolve_model_alias(&pin))
        .filter(|model| model.starts_with("claude-"));
    pin.or_else(|| {
        speedwave_runtime::api::chat::last_session_model_impl(data_dir, project, |m| {
            m.starts_with("claude-")
        })
    })
}

fn picker_wire_ids(chat: &ChatService, project_name: &str) -> Vec<String> {
    settings::load(project_name)
        .map_err(|e| e.to_string())
        .and_then(|loaded| {
            let mut project_settings = loaded.settings;
            crate::llm_cmd::restrict_to_llm_policy(&mut project_settings)?;
            crate::model_picker::picker_for(&project_settings, chat, project_name)
        })
        .ok()
        .flatten()
        .map(|picker| picker.rows.into_iter().map(|r| r.wire_id).collect())
        .unwrap_or_default()
}

fn set_model_pin_inner(project_id: &str, model: &str, chat: &ChatService) -> Result<(), String> {
    let project_name = resolve_project_name(project_id)?;
    claude_settings::set_model_pin(
        speedwave_runtime::api::consts::data_dir(),
        &project_name,
        model,
        &picker_wire_ids(chat, &project_name),
    )
}

#[tauri::command]
pub(crate) fn set_model_pin(
    project_id: String,
    model: String,
    state: tauri::State<'_, Arc<ChatService>>,
) -> Result<(), String> {
    set_model_pin_inner(&project_id, &model, state.inner())
}

#[tauri::command]
pub(crate) fn clear_model_pin(project_id: String) -> Result<(), String> {
    let project_name = resolve_project_name(&project_id)?;
    claude_settings::clear_model_pin(speedwave_runtime::api::consts::data_dir(), &project_name)
}

#[tauri::command]
pub(crate) fn get_model_pin(project_id: String) -> Result<Option<String>, String> {
    let project_name = resolve_project_name(&project_id)?;
    Ok(claude_settings::get_model_pin(
        speedwave_runtime::api::consts::data_dir(),
        &project_name,
    ))
}

#[tauri::command]
pub(crate) fn restore_model_pin(project_id: String, model: Option<String>) -> Result<(), String> {
    let project_name = resolve_project_name(&project_id)?;
    claude_settings::restore_model_pin(
        speedwave_runtime::api::consts::data_dir(),
        &project_name,
        model.as_deref(),
    )
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions use unwrap")]
mod tests {
    use super::*;

    fn write_model_pin(data_dir: &Path, project: &str, model: &str) {
        let dir =
            speedwave_runtime::api::claude_home::claude_home_dir(data_dir, project).join(".claude");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            format!(r#"{{"model":"{model}"}}"#),
        )
        .unwrap();
    }

    fn write_transcript_session(data_dir: &Path, project: &str, model: &str) {
        let dir = speedwave_runtime::api::claude_home::claude_home_dir(data_dir, project)
            .join(".claude")
            .join("projects")
            .join("-workspace");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("s1.jsonl"),
            format!(r#"{{"type":"system","subtype":"init","model":"{model}"}}"#),
        )
        .unwrap();
    }

    #[test]
    fn get_effort_pin_rejects_invalid_project() {
        let res = get_effort_pin(String::new());
        assert!(res.is_err());
    }

    #[test]
    fn set_effort_pin_rejects_invalid_project() {
        let res = set_effort_pin(String::new(), "low".to_string());
        assert!(res.is_err());
    }

    #[test]
    fn get_model_hint_rejects_invalid_project() {
        let res = get_model_hint(String::new());
        assert!(res.is_err());
    }

    #[test]
    fn model_hint_claude_filter_covers_every_catalog_id() {
        for m in speedwave_runtime::api::defaults::ANTHROPIC_MODELS {
            assert!(
                m.id.starts_with("claude-"),
                "get_model_hint's claude- filter would drop catalog id {}",
                m.id
            );
        }
    }

    #[test]
    fn resolve_project_name_rejects_invalid_project() {
        let res = resolve_project_name("../escape");
        assert!(res.is_err());
    }

    #[test]
    fn get_and_set_effort_pin_share_the_same_resolution_error_for_an_invalid_project() {
        let get_err = get_effort_pin(String::new()).unwrap_err();
        let set_err = set_effort_pin(String::new(), "low".to_string()).unwrap_err();
        assert_eq!(get_err, set_err);
        assert_eq!(get_err, resolve_project_name("").unwrap_err());
    }

    fn no_session() -> Arc<ChatService> {
        crate::chat_host::test_service()
    }

    #[test]
    fn set_model_pin_rejects_invalid_project() {
        let res = set_model_pin_inner("", "claude-sonnet-5", &no_session());
        assert!(res.is_err());
    }

    #[test]
    fn clear_model_pin_rejects_invalid_project() {
        assert_eq!(
            clear_model_pin(String::new()).unwrap_err(),
            resolve_project_name("").unwrap_err()
        );
        assert!(clear_model_pin("../escape".to_string()).is_err());
    }

    #[test]
    fn get_and_restore_model_pin_reject_an_invalid_project() {
        let err = resolve_project_name("").unwrap_err();
        assert_eq!(get_model_pin(String::new()).unwrap_err(), err);
        assert_eq!(restore_model_pin(String::new(), None).unwrap_err(), err);
        assert!(get_model_pin("../escape".to_string()).is_err());
        assert!(restore_model_pin("../escape".to_string(), Some("opus".to_string())).is_err());
    }

    #[test]
    fn set_model_pin_shares_the_same_resolution_error_as_the_effort_commands() {
        let model_err = set_model_pin_inner("", "claude-sonnet-5", &no_session()).unwrap_err();
        let effort_err = set_effort_pin(String::new(), "low".to_string()).unwrap_err();
        assert_eq!(model_err, effort_err);
        assert_eq!(model_err, resolve_project_name("").unwrap_err());
    }

    #[test]
    fn get_model_hint_in_prefers_the_pin_over_transcript_history() {
        let tmp = tempfile::tempdir().unwrap();
        write_model_pin(tmp.path(), "proj", "claude-sonnet-5");
        write_transcript_session(tmp.path(), "proj", "claude-opus-4-8");
        assert_eq!(
            get_model_hint_in(tmp.path(), "proj"),
            Some("claude-sonnet-5".to_string())
        );
    }

    #[test]
    fn get_model_hint_in_resolves_an_alias_pin_to_its_latest_catalog_id() {
        let tmp = tempfile::tempdir().unwrap();
        write_model_pin(tmp.path(), "proj", "fable[1m]");
        assert_eq!(
            get_model_hint_in(tmp.path(), "proj"),
            Some("claude-fable-5-2[1m]".to_string())
        );
    }

    #[test]
    fn store_effort_pin_rejects_unknown_level() {
        let err = store_effort_pin("proj", "ultra").unwrap_err();
        assert!(err.contains("unknown effort level"));
    }

    #[test]
    fn effort_levels_are_exactly_the_ssot_list() {
        for level in speedwave_runtime::api::defaults::EFFORT_LEVELS {
            assert_eq!(validate_effort_level(level), Ok(()), "{level}");
        }
        for bad in ["", "turbo", "High", " low", "low\n", "auto", "ultracode"] {
            assert_eq!(
                validate_effort_level(bad),
                Err(format!("unknown effort level: {bad}")),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn get_model_hint_in_shows_an_unrecognized_claude_pin_verbatim_never_default() {
        let tmp = tempfile::tempdir().unwrap();
        write_model_pin(tmp.path(), "proj", "claude-mystery-9");
        assert_eq!(
            get_model_hint_in(tmp.path(), "proj"),
            Some("claude-mystery-9".to_string())
        );
    }

    #[test]
    fn get_model_hint_in_skips_a_foreign_pin_and_falls_back_to_transcript_history() {
        let tmp = tempfile::tempdir().unwrap();
        write_model_pin(tmp.path(), "proj", "llama3.3");
        write_transcript_session(tmp.path(), "proj", "claude-opus-4-8");
        assert_eq!(
            get_model_hint_in(tmp.path(), "proj"),
            Some("claude-opus-4-8".to_string())
        );
    }

    #[test]
    fn get_model_hint_in_returns_none_for_a_foreign_pin_without_history() {
        let tmp = tempfile::tempdir().unwrap();
        write_model_pin(tmp.path(), "proj", "llama3.3");
        assert_eq!(get_model_hint_in(tmp.path(), "proj"), None);
    }

    #[test]
    fn get_model_hint_in_falls_back_to_transcript_history_without_a_pin() {
        let tmp = tempfile::tempdir().unwrap();
        write_transcript_session(tmp.path(), "proj", "claude-opus-4-8");
        assert_eq!(
            get_model_hint_in(tmp.path(), "proj"),
            Some("claude-opus-4-8".to_string())
        );
    }

    #[test]
    fn get_model_hint_in_ignores_a_foreign_provider_transcript_without_a_pin() {
        let tmp = tempfile::tempdir().unwrap();
        write_transcript_session(tmp.path(), "proj", "gpt-4o-mini");
        assert_eq!(get_model_hint_in(tmp.path(), "proj"), None);
    }

    #[test]
    fn get_model_hint_in_returns_none_without_a_pin_or_history() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(get_model_hint_in(tmp.path(), "proj"), None);
    }
}
