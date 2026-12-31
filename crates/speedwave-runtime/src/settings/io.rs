use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::error::SettingsError;

const SETTINGS_FILE: &str = "settings.json";
const PROJECTS_DIR: &str = "projects";
const LOCK_EXTENSION: &str = "lock";

pub(super) fn machine_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILE)
}

pub(super) fn project_path(data_dir: &Path, project: &str) -> Result<PathBuf, SettingsError> {
    speedwave_fs::validate_project_name(project)
        .map_err(|e| SettingsError::invalid(Path::new(project), e))?;
    Ok(data_dir
        .join(PROJECTS_DIR)
        .join(project)
        .join(SETTINGS_FILE))
}

pub(super) fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T, SettingsError> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| SettingsError::corrupt(path, &e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(SettingsError::io(path, e)),
    }
}

pub(super) fn read_lifted<T: DeserializeOwned + Default>(
    path: &Path,
    lift: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<T, SettingsError> {
    match read_text(path)? {
        Some(text) => parse_lifted(path, &text, lift),
        None => Ok(T::default()),
    }
}

fn read_text(path: &Path) -> Result<Option<String>, SettingsError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SettingsError::io(path, e)),
    }
}

fn parse_lifted<T: DeserializeOwned>(
    path: &Path,
    text: &str,
    lift: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<T, SettingsError> {
    let parsed: Value = serde_json::from_str(text).map_err(|e| SettingsError::corrupt(path, &e))?;
    let mut lifted = parsed.clone();
    lift(&mut lifted).map_err(|reason| SettingsError::invalid(path, reason))?;
    if lifted == parsed {
        serde_json::from_str(text).map_err(|e| SettingsError::corrupt(path, &e))
    } else {
        serde_json::from_value(lifted).map_err(|e| SettingsError::invalid(path, e))
    }
}

pub(super) fn exists(path: &Path) -> bool {
    path.exists()
}

pub(super) fn write(path: &Path, value: &Value) -> Result<(), SettingsError> {
    let content = serde_json::to_string_pretty(value).map_err(|e| SettingsError::io(path, e))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| SettingsError::io(path, e))?;
    }
    speedwave_fs::write_restricted_file_atomic(path, &content)
        .map_err(|e| SettingsError::io(path, e))
}

pub(super) fn protect_project_dir(file: &Path) -> Result<(), SettingsError> {
    let project_dir = file.parent();
    let directories = [project_dir.and_then(Path::parent), project_dir];
    directories.into_iter().flatten().try_for_each(|dir| {
        speedwave_fs::ensure_owner_only_dir(dir).map_err(|e| SettingsError::io(dir, e))
    })
}

pub(super) fn locked<R>(
    file: &Path,
    run: impl FnOnce() -> Result<R, SettingsError>,
) -> Result<R, SettingsError> {
    let lock = file.with_extension(LOCK_EXTENSION);
    speedwave_fs::with_file_lock_in(&lock, || Ok(run()))
        .map_err(|e| SettingsError::io(&lock, format!("{e:#}")))?
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use crate::settings::types::MachineSettings;
    use serde_json::json;

    #[test]
    fn the_machine_file_is_settings_json_in_the_data_dir() {
        assert_eq!(
            machine_path(Path::new("/d")),
            Path::new("/d").join("settings.json")
        );
    }

    #[test]
    fn a_project_file_is_settings_json_under_projects_and_the_project_name() {
        assert_eq!(
            project_path(Path::new("/d"), "acme").unwrap(),
            Path::new("/d")
                .join("projects")
                .join("acme")
                .join("settings.json")
        );
    }

    #[test]
    fn a_project_name_that_is_not_a_safe_path_segment_is_refused() {
        for name in ["", "..", "a/b", "../x", "A", "a b"] {
            assert!(
                project_path(Path::new("/d"), name).is_err(),
                "{name:?} must be refused"
            );
        }
    }

    #[test]
    fn an_absent_file_reads_as_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let machine: MachineSettings = read(&tmp.path().join("settings.json")).unwrap();
        assert!(machine.projects.is_empty());
    }

    #[test]
    fn a_corrupt_file_is_an_error_with_the_file_and_the_position() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(&path, "{\n  \"projects\": [\n    oops\n  ]\n}").unwrap();
        match read::<MachineSettings>(&path).unwrap_err() {
            SettingsError::Corrupt {
                file, line, column, ..
            } => {
                assert_eq!(file, path.display().to_string());
                assert_eq!(line, 3);
                assert!(column > 0);
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn a_value_of_the_wrong_type_is_an_error_with_a_position() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(&path, "{\n  \"projects\": 5\n}").unwrap();
        assert!(matches!(
            read::<MachineSettings>(&path).unwrap_err(),
            SettingsError::Corrupt { line: 2, .. }
        ));
    }

    #[test]
    fn write_creates_the_directories_and_replaces_the_content() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp
            .path()
            .join("projects")
            .join("acme")
            .join("settings.json");
        write(&path, &json!({"read_only": true})).unwrap();
        write(&path, &json!({"effort_pin": "high"})).unwrap();
        let stored: crate::settings::types::ProjectSettings = read(&path).unwrap();
        assert!(!stored.read_only);
        assert_eq!(stored.effort_pin.as_deref(), Some("high"));
    }

    #[cfg(unix)]
    #[test]
    fn a_written_file_is_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        write(&path, &json!({})).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn the_lock_sits_next_to_the_file_it_guards() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp
            .path()
            .join("projects")
            .join("acme")
            .join("settings.json");
        let result = locked(&file, || Ok(7)).unwrap();
        assert_eq!(result, 7);
        assert!(tmp
            .path()
            .join("projects")
            .join("acme")
            .join("settings.lock")
            .exists());
    }

    #[test]
    fn an_error_of_the_guarded_work_passes_through_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        let error =
            locked::<()>(&file, || Err(SettingsError::UnknownProject("x".into()))).unwrap_err();
        assert_eq!(error, SettingsError::UnknownProject("x".into()));
    }
}
