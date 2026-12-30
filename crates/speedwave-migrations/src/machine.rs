use serde_json::{Map, Value};

pub(crate) fn is_registered(machine: &Map<String, Value>, name: &str) -> bool {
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
mod tests {
    use super::*;

    fn machine(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn a_name_in_the_project_list_is_registered() {
        let machine = machine(serde_json::json!({ "projects": [{ "name": "resql" }] }));

        assert!(is_registered(&machine, "resql"));
        assert!(!is_registered(&machine, "beta"));
    }

    #[test]
    fn a_machine_without_a_project_list_has_no_registered_project() {
        assert!(!is_registered(&machine(serde_json::json!({})), "resql"));
        assert!(!is_registered(
            &machine(serde_json::json!({ "projects": "resql" })),
            "resql"
        ));
    }
}
