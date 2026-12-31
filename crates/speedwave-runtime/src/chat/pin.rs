use crate::claude_settings;
use crate::settings::{self, ProjectSettings};

/// Moves a legacy effort pin of the project to its current place, once.
pub fn ensure_effort_pin_migrated(project_name: &str) -> Result<(), String> {
    let data_dir = crate::consts::data_dir();
    let mut ran = false;
    settings::update_in(data_dir, project_name, |stored| {
        migrate_legacy_effort_pin(stored, data_dir, project_name);
        ran = true;
    })
    .map_err(|e| e.to_string())?;
    ran.then_some(())
        .ok_or_else(|| "the settings edit did not run".to_string())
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
                if crate::defaults::EFFORT_LEVELS.contains(&level.as_str()) =>
            {
                stored.effort_pin = Some(level);
            }
            _ => {}
        },
    }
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

    fn write_settings(data_dir: &Path, project: &str, contents: &str) -> std::path::PathBuf {
        let path = crate::claude_home::claude_home_dir(data_dir, project)
            .join(".claude")
            .join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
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
}
