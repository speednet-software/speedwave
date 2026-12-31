use crate::types::check_project;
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

pub(crate) fn ensure_effort_pin_migrated(project_name: &str) -> Result<(), String> {
    let data_dir = speedwave_runtime::api::consts::data_dir();
    crate::settings_edit::edit_project(project_name, |stored| {
        migrate_legacy_effort_pin(stored, data_dir, project_name);
        Ok(())
    })
}

fn migrate_legacy_effort_pin(
    stored: &mut ProjectSettings,
    data_dir: &std::path::Path,
    project_name: &str,
) {
    match claude_settings::take_legacy_effort_pin(data_dir, project_name) {
        Err(e) => {
            log::warn!("legacy effort pin migration skipped for {project_name}: {e}");
        }
        Ok(legacy) => match (&stored.effort_pin, legacy) {
            (Some(pin), Some(stale)) => log::info!(
                "dropped the stale settings.json effortLevel {stale} for {project_name}; the effort pin {pin} stays authoritative"
            ),
            (None, Some(level))
                if speedwave_runtime::api::defaults::EFFORT_LEVELS.contains(&level.as_str()) =>
            {
                stored.effort_pin = Some(level);
            }
            _ => {}
        },
    }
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
    Ok(speedwave_runtime::api::llm_selection::saved_model(
        &project_name,
    ))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions use unwrap")]
mod tests {
    use super::*;
    use std::path::Path;

    fn pinned(pin: Option<&str>) -> ProjectSettings {
        ProjectSettings {
            effort_pin: pin.map(str::to_string),
            ..Default::default()
        }
    }

    fn migrated(data_dir: &Path, pin: Option<&str>) -> ProjectSettings {
        let mut stored = pinned(pin);
        migrate_legacy_effort_pin(&mut stored, data_dir, "proj");
        stored
    }

    fn settings_value(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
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
    fn migration_takes_over_the_legacy_effort_level_and_removes_the_key() {
        let tmp = tempfile::tempdir().unwrap();
        let settings_path = write_settings(tmp.path(), "proj", r#"{"effortLevel":"xhigh"}"#);

        let stored = migrated(tmp.path(), None);

        assert_eq!(stored.effort_pin.as_deref(), Some("xhigh"));
        assert!(settings_value(&settings_path).get("effortLevel").is_none());
    }

    #[test]
    fn migration_removes_the_legacy_key_and_keeps_an_existing_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let settings_path = write_settings(
            tmp.path(),
            "proj",
            r#"{"effortLevel":"high","model":"claude-sonnet-5","hooks":{"PreToolUse":[]}}"#,
        );

        let stored = migrated(tmp.path(), Some("low"));

        assert_eq!(
            stored.effort_pin.as_deref(),
            Some("low"),
            "an existing pin outranks the legacy file"
        );
        assert_eq!(
            settings_value(&settings_path),
            serde_json::json!({"model":"claude-sonnet-5","hooks":{"PreToolUse":[]}}),
            "the legacy key is removed and every other key survives"
        );
    }

    #[test]
    fn migration_with_a_pin_removes_every_legacy_value_shape() {
        for legacy in [r#""xhigh""#, r#""max""#, r#""bogus""#, r#""""#, "5", "null"] {
            let tmp = tempfile::tempdir().unwrap();
            let settings_path = write_settings(
                tmp.path(),
                "proj",
                &format!(r#"{{"effortLevel":{legacy}}}"#),
            );

            let stored = migrated(tmp.path(), Some("low"));

            assert_eq!(stored.effort_pin.as_deref(), Some("low"), "legacy {legacy}");
            assert!(
                settings_value(&settings_path).get("effortLevel").is_none(),
                "legacy value {legacy}"
            );
        }
    }

    #[test]
    fn migration_drops_an_unknown_legacy_level_without_pinning_it() {
        let tmp = tempfile::tempdir().unwrap();
        let settings_path = write_settings(tmp.path(), "proj", r#"{"effortLevel":"bogus"}"#);

        let stored = migrated(tmp.path(), None);

        assert_eq!(stored.effort_pin, None);
        assert!(settings_value(&settings_path).get("effortLevel").is_none());
    }

    #[test]
    fn migration_with_a_pin_leaves_a_file_without_the_key_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let settings_path = write_settings(tmp.path(), "proj", r#"{"model":"claude-sonnet-5"}"#);

        migrated(tmp.path(), Some("low"));

        assert_eq!(
            std::fs::read_to_string(&settings_path).unwrap(),
            r#"{"model":"claude-sonnet-5"}"#
        );
    }

    #[test]
    fn migration_skips_a_malformed_settings_file_without_failing() {
        for pin in [Some("low"), None] {
            let tmp = tempfile::tempdir().unwrap();
            let settings_path = write_settings(tmp.path(), "proj", "not json");

            let stored = migrated(tmp.path(), pin);

            assert_eq!(stored.effort_pin.as_deref(), pin);
            assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), "not json");
        }
    }

    #[test]
    fn migration_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        write_settings(tmp.path(), "proj", r#"{"effortLevel":"low"}"#);

        let mut stored = pinned(None);
        migrate_legacy_effort_pin(&mut stored, tmp.path(), "proj");
        migrate_legacy_effort_pin(&mut stored, tmp.path(), "proj");

        assert_eq!(stored.effort_pin.as_deref(), Some("low"));
    }

    #[test]
    fn migration_without_a_legacy_key_is_a_noop() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(migrated(tmp.path(), None).effort_pin, None);
        assert_eq!(
            migrated(tmp.path(), Some("high")).effort_pin.as_deref(),
            Some("high")
        );
    }

    fn write_settings(data_dir: &Path, project: &str, contents: &str) -> std::path::PathBuf {
        let path = speedwave_runtime::api::claude_home::claude_home_dir(data_dir, project)
            .join(".claude")
            .join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }
}
