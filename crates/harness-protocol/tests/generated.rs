//! The committed schema file.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::path::Path;

use speedwave_harness_protocol::protocol_schema;

const REGENERATE_ENV: &str = "SPEEDWAVE_REGENERATE";
const SCHEMA_FILE: &str = "schema/harness-protocol-v1.schema.json";

#[test]
fn the_schema_file_is_current() {
    let generated = format!(
        "{}\n",
        serde_json::to_string_pretty(&protocol_schema()).unwrap()
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_FILE);
    if std::env::var_os(REGENERATE_ENV).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, generated).unwrap();
    } else {
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed == generated,
            "{SCHEMA_FILE} differs from what the types produce; regenerate it with \
             `{REGENERATE_ENV}=1 cargo test -p speedwave-harness-protocol --test generated` and commit it"
        );
    }
}
