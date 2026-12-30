use std::path::{Path, PathBuf};

use serde_json::Value;
use speedwave_runtime::api::config::SelectedIde;
use speedwave_runtime::api::settings::{migrate_machine_file, migrate_project_file, SettingsError};

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "ide_selection_per_project",
    run: migrate,
};

const KEY: &str = "selected_ide";
const LOCK_DIR: &str = "ide-bridge";
const LOCK_EXTENSION: &str = "lock";

struct Selection {
    project: String,
    value: Value,
}

fn migrate(data_dir: &Path, messages: &mut Vec<String>) -> Result<(), String> {
    move_selection(data_dir)?;
    let removed = remove_shared_locks(data_dir)?;
    if removed > 0 {
        messages.push(format!(
            "ide selection: removed {removed} lock file(s) from the shared ide-bridge directory"
        ));
    }
    Ok(())
}

fn move_selection(data_dir: &Path) -> Result<(), String> {
    let mut selection = None;
    migrate_machine_file(data_dir, |machine| {
        selection = selection_of(machine);
        false
    })
    .map_err(|e| failure_text(&e))?;
    if let Some(selection) = selection {
        migrate_project_file(data_dir, &selection.project, |project| {
            set_unless_present(project, selection.value)
        })
        .map_err(|e| failure_text(&e))?;
    }
    migrate_machine_file(data_dir, |machine| {
        machine
            .as_object_mut()
            .filter(|fields| !fields.contains_key(crate::default_project::OLD_KEY))
            .is_some_and(|fields| fields.remove(KEY).is_some())
    })
    .map_err(|e| failure_text(&e))
}

fn selection_of(machine: &Value) -> Option<Selection> {
    let fields = machine.as_object()?;
    let project = fields
        .get("default_project")
        .and_then(Value::as_str)
        .filter(|name| crate::machine::is_registered(fields, name))?;
    let value = fields
        .get(KEY)
        .filter(|value| serde_json::from_value::<SelectedIde>((*value).clone()).is_ok())?;
    Some(Selection {
        project: project.to_string(),
        value: value.clone(),
    })
}

fn set_unless_present(project: &mut Value, value: Value) -> bool {
    project.as_object_mut().is_some_and(|fields| {
        let absent = fields.get(KEY).is_none_or(Value::is_null);
        if absent {
            fields.insert(KEY.to_string(), value);
        }
        absent
    })
}

fn remove_shared_locks(data_dir: &Path) -> Result<usize, String> {
    let files = shared_lock_files(&data_dir.join(LOCK_DIR))
        .map_err(|_| "cannot read the ide-bridge directory".to_string())?;
    let failed = files
        .iter()
        .filter(|file| std::fs::remove_file(file).is_err())
        .count();
    if failed == 0 {
        Ok(files.len())
    } else {
        Err(format!("{failed} lock file(s) could not be removed"))
    }
}

fn shared_lock_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => Ok(entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == LOCK_EXTENSION))
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn failure_text(error: &SettingsError) -> String {
    match error {
        SettingsError::Corrupt { line, column, .. } => {
            format!("a settings file is not valid JSON at line {line} column {column}")
        }
        _ => "cannot rewrite a settings file".to_string(),
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use serde_json::json;

    const MACHINE_FILE: &str = "settings.json";

    fn ide() -> Value {
        json!({"ide_name": "Visual Studio Code", "port": 53218})
    }

    fn projects() -> Value {
        json!([
            {"name": "speedwave", "dir": "/work/speedwave"},
            {"name": "resql", "dir": "/work/resql"},
        ])
    }

    fn machine_path(data_dir: &Path) -> PathBuf {
        data_dir.join(MACHINE_FILE)
    }

    fn project_path(data_dir: &Path, project: &str) -> PathBuf {
        data_dir.join("projects").join(project).join(MACHINE_FILE)
    }

    fn write_json(path: &Path, value: &Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value.to_string()).unwrap();
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn run(data_dir: &Path) -> Result<(), String> {
        migrate(data_dir, &mut Vec::new())
    }

    fn write_lock(data_dir: &Path, relative: &str) {
        let path = data_dir.join(LOCK_DIR).join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "{}").unwrap();
    }

    #[test]
    fn the_selection_of_the_machine_moves_to_the_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({
                "projects": projects(),
                "default_project": "resql",
                "selected_ide": ide(),
                "ui": {"keep_awake": false},
            }),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_json(&machine_path(tmp.path())),
            json!({"projects": projects(), "default_project": "resql", "ui": {"keep_awake": false}})
        );
        assert_eq!(
            read_json(&project_path(tmp.path(), "resql")),
            json!({"selected_ide": ide()})
        );
    }

    #[test]
    fn the_selection_joins_the_other_settings_of_the_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "default_project": "resql", "selected_ide": ide()}),
        );
        write_json(
            &project_path(tmp.path(), "resql"),
            &json!({"effort_pin": "high"}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_json(&project_path(tmp.path(), "resql")),
            json!({"effort_pin": "high", "selected_ide": ide()})
        );
    }

    #[test]
    fn a_selection_the_project_already_has_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let chosen = json!({"ide_name": "IntelliJ IDEA", "port": 63342});
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "default_project": "resql", "selected_ide": ide()}),
        );
        write_json(
            &project_path(tmp.path(), "resql"),
            &json!({"selected_ide": chosen}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_json(&project_path(tmp.path(), "resql")),
            json!({"selected_ide": chosen})
        );
        assert!(read_json(&machine_path(tmp.path())).get(KEY).is_none());
    }

    #[test]
    fn the_selection_stays_while_the_active_project_is_not_yet_the_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        let machine = json!({
            "projects": projects(),
            "active_project": "resql",
            "selected_ide": ide(),
        });
        write_json(&machine_path(tmp.path()), &machine);

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(read_json(&machine_path(tmp.path())), machine);
        assert!(!tmp.path().join("projects").exists());
    }

    #[test]
    fn the_selection_that_stayed_moves_once_the_default_project_is_set() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "active_project": "resql", "selected_ide": ide()}),
        );
        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            (crate::default_project::MIGRATION.run)(tmp.path(), &mut Vec::new()),
            Ok(())
        );
        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_json(&machine_path(tmp.path())),
            json!({"projects": projects(), "default_project": "resql"})
        );
        assert_eq!(
            read_json(&project_path(tmp.path(), "resql")),
            json!({"selected_ide": ide()})
        );
    }

    #[test]
    fn without_a_default_project_the_selection_disappears() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "selected_ide": ide()}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_json(&machine_path(tmp.path())),
            json!({"projects": projects()})
        );
        assert!(!tmp.path().join("projects").exists());
    }

    #[test]
    fn a_default_project_that_is_not_registered_gets_no_file_and_the_selection_disappears() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "default_project": "gone", "selected_ide": ide()}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert!(read_json(&machine_path(tmp.path())).get(KEY).is_none());
        assert!(!tmp.path().join("projects").exists());
    }

    #[test]
    fn a_selection_that_is_not_an_ide_is_dropped_instead_of_breaking_the_project_file() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "default_project": "resql", "selected_ide": "vscode"}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert!(read_json(&machine_path(tmp.path())).get(KEY).is_none());
        assert!(!project_path(tmp.path(), "resql").exists());
    }

    #[test]
    fn a_null_selection_is_removed_from_the_machine_file() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "default_project": "resql", "selected_ide": null}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_json(&machine_path(tmp.path())),
            json!({"projects": projects(), "default_project": "resql"})
        );
        assert!(!project_path(tmp.path(), "resql").exists());
    }

    #[test]
    fn lock_files_directly_in_the_shared_directory_are_removed_and_project_directories_stay() {
        let tmp = tempfile::tempdir().unwrap();
        write_lock(tmp.path(), "53218.lock");
        write_lock(tmp.path(), "63342.lock");
        write_lock(tmp.path(), "notes.txt");
        write_lock(tmp.path(), "resql/52811.lock");
        write_lock(tmp.path(), "old.lock/inner.lock");
        let mut messages = Vec::new();

        assert_eq!(migrate(tmp.path(), &mut messages), Ok(()));

        let dir = tmp.path().join(LOCK_DIR);
        assert!(!dir.join("53218.lock").exists());
        assert!(!dir.join("63342.lock").exists());
        assert!(dir.join("notes.txt").is_file());
        assert!(dir.join("resql/52811.lock").is_file());
        assert!(dir.join("old.lock/inner.lock").is_file());
        assert_eq!(
            messages,
            vec!["ide selection: removed 2 lock file(s) from the shared ide-bridge directory"]
        );
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        write_json(
            &machine_path(tmp.path()),
            &json!({"projects": projects(), "default_project": "resql", "selected_ide": ide()}),
        );
        write_lock(tmp.path(), "53218.lock");
        write_lock(tmp.path(), "resql/52811.lock");
        assert_eq!(run(tmp.path()), Ok(()));
        let machine = std::fs::read(machine_path(tmp.path())).unwrap();
        let project = std::fs::read(project_path(tmp.path(), "resql")).unwrap();
        let mut messages = Vec::new();

        assert_eq!(migrate(tmp.path(), &mut messages), Ok(()));

        assert_eq!(std::fs::read(machine_path(tmp.path())).unwrap(), machine);
        assert_eq!(
            std::fs::read(project_path(tmp.path(), "resql")).unwrap(),
            project
        );
        assert!(tmp.path().join(LOCK_DIR).join("resql/52811.lock").is_file());
        assert!(messages.is_empty());
    }

    #[test]
    fn a_data_dir_without_settings_or_a_lock_directory_has_nothing_to_migrate() {
        let tmp = tempfile::tempdir().unwrap();

        assert_eq!(run(tmp.path()), Ok(()));

        assert!(!machine_path(tmp.path()).exists());
        assert!(!tmp.path().join("projects").exists());
        assert!(!tmp.path().join(LOCK_DIR).exists());
    }

    #[test]
    fn a_corrupt_machine_file_fails_with_the_position_and_neither_path_nor_content() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            machine_path(tmp.path()),
            "{\n  \"selected_ide\": SECRET-VALUE\n}",
        )
        .unwrap();

        let error = run(tmp.path()).unwrap_err();

        assert_eq!(
            error,
            "a settings file is not valid JSON at line 2 column 19"
        );
        assert!(!error.contains(tmp.path().to_str().unwrap()), "{error}");
    }
}
