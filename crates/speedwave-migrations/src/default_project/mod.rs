use std::path::Path;

use serde_json::{Map, Value};

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "default_project",
    run: migrate,
};

const MACHINE_FILE: &str = "settings.json";
const OLD_KEY: &str = "active_project";
const NEW_KEY: &str = "default_project";

fn migrate(data_dir: &Path, _messages: &mut Vec<String>) -> Result<(), String> {
    let path = data_dir.join(MACHINE_FILE);
    let mut result = Ok(());
    if path.exists() {
        let lock = path.with_extension("lock");
        result = speedwave_fs::with_file_lock_in(&lock, || Ok(rewrite(&path)))
            .map_err(|e| format!("cannot take the settings lock: {e:#}"))
            .and_then(|rewritten| rewritten);
    }
    result
}

fn rewrite(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {MACHINE_FILE}: {}", e.kind()))?;
    let mut value: Value = serde_json::from_str(&text).map_err(|e| {
        format!(
            "{MACHINE_FILE} is not valid JSON at line {} column {}",
            e.line(),
            e.column()
        )
    })?;
    let mut result = Ok(());
    if let Some(machine) = value.as_object_mut() {
        if machine.contains_key(OLD_KEY) {
            replace_key(machine);
            result = serde_json::to_string_pretty(&value)
                .map_err(|_| format!("cannot serialise {MACHINE_FILE}"))
                .and_then(|content| {
                    speedwave_fs::write_restricted_file_atomic(path, &content)
                        .map_err(|_| format!("cannot write {MACHINE_FILE}"))
                });
        }
    }
    result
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

fn is_registered(machine: &Map<String, Value>, name: &str) -> bool {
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

    fn write_machine(data_dir: &Path, machine: &Value) {
        std::fs::write(data_dir.join(MACHINE_FILE), machine.to_string()).unwrap();
    }

    fn read_machine(data_dir: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(data_dir.join(MACHINE_FILE)).unwrap())
            .unwrap()
    }

    fn run(data_dir: &Path) -> Result<(), String> {
        migrate(data_dir, &mut Vec::new())
    }

    fn projects() -> Value {
        json!([
            {"name": "speedwave", "dir": "/work/speedwave"},
            {"name": "resql", "dir": "/work/resql"},
        ])
    }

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

    #[test]
    fn a_file_without_an_active_project_is_not_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let text = "{\"projects\":[],   \"default_project\": null}";
        std::fs::write(tmp.path().join(MACHINE_FILE), text).unwrap();

        assert_eq!(run(tmp.path()), Ok(()));

        assert_eq!(
            std::fs::read_to_string(tmp.path().join(MACHINE_FILE)).unwrap(),
            text
        );
    }

    #[test]
    fn a_data_dir_without_a_machine_file_has_nothing_to_migrate() {
        let tmp = tempfile::tempdir().unwrap();

        assert_eq!(run(tmp.path()), Ok(()));

        assert!(!tmp.path().join(MACHINE_FILE).exists());
    }

    #[test]
    fn an_unreadable_machine_file_fails_with_the_position_and_no_content() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(MACHINE_FILE),
            "{\n  \"active_project\": SECRET-VALUE\n}",
        )
        .unwrap();

        let error = run(tmp.path()).unwrap_err();

        assert!(error.contains("line 2"), "{error}");
        assert!(!error.contains("SECRET-VALUE"), "{error}");
    }
}
