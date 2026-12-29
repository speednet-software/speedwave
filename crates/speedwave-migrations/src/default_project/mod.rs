use std::path::Path;

use serde_json::{Map, Value};
use speedwave_runtime::api::settings::{migrate_machine_file, SettingsError};

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "default_project",
    run: migrate,
};

const OLD_KEY: &str = "active_project";
const NEW_KEY: &str = "default_project";

fn migrate(data_dir: &Path, _messages: &mut Vec<String>) -> Result<(), String> {
    migrate_machine_file(data_dir, |value| {
        let machine = value.as_object_mut().filter(|m| m.contains_key(OLD_KEY));
        machine.map(replace_key).is_some()
    })
    .map_err(|e| failure_text(&e))
}

fn failure_text(error: &SettingsError) -> String {
    match error {
        SettingsError::Corrupt { line, column, .. } => {
            format!("settings.json is not valid JSON at line {line} column {column}")
        }
        _ => "cannot rewrite settings.json".to_string(),
    }
}

fn replace_key(machine: &mut Map<String, Value>) {
    let old = machine.remove(OLD_KEY);
    let has_default = machine.get(NEW_KEY).is_some_and(|v| !v.is_null());
    let registered = old
        .as_ref()
        .and_then(Value::as_str)
        .filter(|name| is_registered(machine, name));
    if let (false, Some(name)) = (has_default, registered) {
        machine.insert(NEW_KEY.to_string(), Value::String(name.to_string()));
    }
}

pub(super) fn is_registered(machine: &Map<String, Value>, name: &str) -> bool {
    machine
        .get("projects")
        .and_then(Value::as_array)
        .is_some_and(|projects| {
            projects
                .iter()
                .any(|project| project.get("name").and_then(Value::as_str) == Some(name))
        })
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

    #[test]
    fn an_active_project_that_is_registered_becomes_the_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        write_machine(
            tmp.path(),
            &json!({"projects": projects(), "active_project": "resql"}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_machine(tmp.path()),
            json!({"projects": projects(), "default_project": "resql"})
        );
    }

    #[test]
    fn an_active_project_that_is_not_registered_leaves_no_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        write_machine(
            tmp.path(),
            &json!({"projects": projects(), "active_project": "nope"}),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(read_machine(tmp.path()), json!({"projects": projects()}));
    }

    #[test]
    fn an_existing_default_project_wins_and_the_active_project_goes() {
        let tmp = tempfile::tempdir().unwrap();
        write_machine(
            tmp.path(),
            &json!({
                "projects": projects(),
                "active_project": "resql",
                "default_project": "speedwave",
            }),
        );

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            read_machine(tmp.path()),
            json!({"projects": projects(), "default_project": "speedwave"})
        );
    }

    fn read_machine(data_dir: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(data_dir.join(MACHINE_FILE)).unwrap())
            .unwrap()
    }

    #[test]
    fn a_second_run_leaves_the_file_as_the_first_run_wrote_it() {
        let tmp = tempfile::tempdir().unwrap();
        write_machine(
            tmp.path(),
            &json!({"projects": projects(), "active_project": "resql"}),
        );
        assert_eq!(run(tmp.path()), Ok(()));
        let first = std::fs::read(tmp.path().join(MACHINE_FILE)).unwrap();

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(std::fs::read(tmp.path().join(MACHINE_FILE)).unwrap(), first);
    }

    fn write_machine(data_dir: &Path, machine: &Value) {
        std::fs::write(data_dir.join(MACHINE_FILE), machine.to_string()).unwrap();
    }

    fn projects() -> Value {
        json!([
            {"name": "speedwave", "dir": "/work/speedwave"},
            {"name": "resql", "dir": "/work/resql"},
        ])
    }

    #[test]
    fn a_corrupt_machine_file_fails_with_the_position_and_neither_path_nor_content() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(MACHINE_FILE),
            "{\n  \"active_project\": SECRET-VALUE\n}",
        )
        .unwrap();

        let error = run(tmp.path()).unwrap_err();

        assert_eq!(error, "settings.json is not valid JSON at line 2 column 21");
        assert!(!error.contains(tmp.path().to_str().unwrap()), "{error}");
    }

    #[test]
    fn an_unreadable_machine_file_fails_without_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(MACHINE_FILE)).unwrap();

        let error = run(tmp.path()).unwrap_err();

        assert_eq!(error, "cannot rewrite settings.json");
    }

    fn run(data_dir: &Path) -> Result<(), String> {
        migrate(data_dir, &mut Vec::new())
    }
}
