use schemars::generate::SchemaSettings;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde_json::Value;
use speedwave_access_policy::AccessMode;

use super::managed::ManagedFile;
use super::types::{MachineSettings, ProjectSettings};

/// Schema of the machine file.
pub fn machine_settings_schema() -> Value {
    schema_of::<MachineSettings>()
}

/// Schema of a project file.
pub fn project_settings_schema() -> Value {
    schema_of::<ProjectSettings>()
}

/// Schema of the managed config.
pub fn managed_config_schema() -> Value {
    let mut schema = schema_of::<ManagedFile>();
    schema["title"] = Value::String(format!(
        "Speedwave {}",
        crate::consts::managed_config_file_name(None)
    ));
    schema
}

pub(crate) fn access_mode_schema(_generator: &mut SchemaGenerator) -> Schema {
    let _every_variant_is_listed: fn(AccessMode) = |mode| match mode {
        AccessMode::Full | AccessMode::ReadOnly => {}
    };
    let names: Vec<Value> = [AccessMode::Full, AccessMode::ReadOnly]
        .iter()
        .filter_map(|mode| serde_json::to_value(mode).ok())
        .collect();
    json_schema!({ "type": "string", "enum": names })
}

fn schema_of<T: JsonSchema>() -> Value {
    SchemaSettings::draft2020_12()
        .into_generator()
        .root_schema_for::<T>()
        .to_value()
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use serde_json::json;

    fn property<'a>(schema: &'a Value, pointer: &str) -> Option<&'a Value> {
        schema.pointer(pointer)
    }

    #[test]
    fn the_machine_schema_describes_the_registry_the_telemetry_and_the_ui_fields() {
        let schema = machine_settings_schema();
        for field in [
            "projects",
            "default_project",
            "selected_ide",
            "ui",
            "telemetry",
        ] {
            assert!(
                property(&schema, &format!("/properties/{field}")).is_some(),
                "{field}"
            );
        }
    }

    #[test]
    fn the_project_schema_describes_the_fields_of_a_project_entry() {
        let schema = project_settings_schema();
        for field in [
            "claude",
            "integrations",
            "plugin_settings",
            "policy",
            "effort_pin",
            "read_only",
        ] {
            assert!(
                property(&schema, &format!("/properties/{field}")).is_some(),
                "{field}"
            );
        }
    }

    #[test]
    fn the_managed_schema_has_the_machine_projects_and_limits_sections() {
        let schema = managed_config_schema();
        for section in ["machine", "projects", "limits"] {
            assert!(
                property(&schema, &format!("/properties/{section}")).is_some(),
                "{section}"
            );
        }
        let limits = schema.pointer("/$defs/Limits/properties").unwrap();
        assert!(limits.get("browser").is_some() && limits.get("llm_egress").is_some());
    }

    #[test]
    fn the_description_of_a_field_is_the_doc_comment_of_the_field() {
        let schema = project_settings_schema();
        assert_eq!(
            schema.pointer("/properties/read_only/description"),
            Some(&json!("Project-wide read-only mode."))
        );
    }

    #[test]
    fn an_access_mode_is_one_of_the_names_serde_writes() {
        let schema = project_settings_schema();
        let access = schema
            .pointer("/$defs/IntegrationConfig/properties/access")
            .unwrap();
        assert_eq!(access.pointer("/enum"), Some(&json!(["full", "read_only"])));
    }
}
