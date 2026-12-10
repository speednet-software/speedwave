//! The `tools/list` result the hub reads from `mcp-servers/hub/src/contracts/browser-tools.json`.

use std::path::Path;

use speedwave_browser_policy::tools_list;

const REGENERATE_ENV: &str = "SPEEDWAVE_REGENERATE";
const CONTRACT: &str = "../../mcp-servers/hub/src/contracts/browser-tools.json";

#[test]
fn the_hub_contract_file_is_current() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(CONTRACT);
    let content = format!(
        "{}\n",
        serde_json::to_string_pretty(&tools_list()).unwrap_or_default()
    );
    if std::env::var_os(REGENERATE_ENV).is_some() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{e}"));
        }
        std::fs::write(&path, &content).unwrap_or_else(|e| panic!("{e}"));
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == content,
        "mcp-servers/hub/src/contracts/browser-tools.json differs from the catalogue; regenerate it with \
         `{REGENERATE_ENV}=1 cargo test -p speedwave-browser-policy --test contract` and commit it"
    );
}
