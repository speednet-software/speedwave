//! The generated JSON Schemas in `docs/schema/` match the Rust types.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::path::Path;

use serde_json::Value;
use speedwave_runtime::api::settings::{
    machine_settings_schema, managed_config_schema, project_settings_schema,
};

const REGENERATE_ENV: &str = "SPEEDWAVE_REGENERATE";

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap())
}

fn check_generated(relative: &str, content: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    if std::env::var_os(REGENERATE_ENV).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
    } else {
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed == content,
            "{relative} differs from what the types produce; regenerate it with \
             `{REGENERATE_ENV}=1 cargo test -p speedwave-runtime --test generated` and commit it"
        );
    }
}

#[test]
fn the_machine_settings_schema_file_is_current() {
    check_generated(
        "docs/schema/machine-settings.schema.json",
        &pretty(&machine_settings_schema()),
    );
}

#[test]
fn the_project_settings_schema_file_is_current() {
    check_generated(
        "docs/schema/project-settings.schema.json",
        &pretty(&project_settings_schema()),
    );
}

#[test]
fn the_managed_config_schema_file_is_current() {
    check_generated(
        "docs/schema/managed-config.schema.json",
        &pretty(&managed_config_schema()),
    );
}
