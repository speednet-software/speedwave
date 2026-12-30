#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use serde_json::Value;

const CLAUDE_CODE_MANIFEST: &str =
    include_str!("../../../speedwave-runtime/harnesses/claude-code/plugin.json");

fn program_of(manifest: &Value, section: &str) -> String {
    manifest[section]["command"][0].as_str().unwrap().to_owned()
}

#[test]
fn the_manifest_runs_the_claude_binary_of_the_adapter() {
    let manifest: Value = serde_json::from_str(CLAUDE_CODE_MANIFEST).unwrap();

    for section in ["interactive", "login", "auth_probe"] {
        assert_eq!(program_of(&manifest, section), CLAUDE_BINARY, "{section}");
    }
}
