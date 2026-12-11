//! Hub contract files.

use std::path::Path;

use serde_json::{json, Value};
use speedwave_browser_policy::{
    decide, error_result, failure, tools_list, Decision, ScreenshotAccess, Session,
};
use speedwave_browser_protocol::{ErrorCode, Origin, SessionId, TabRef};

const REGENERATE_ENV: &str = "SPEEDWAVE_REGENERATE";
const TOOLS_CONTRACT: &str = "../../mcp-servers/hub/src/contracts/browser-tools.json";
const ERRORS_CONTRACT: &str = "../../mcp-servers/hub/src/contracts/browser-error-results.json";

#[test]
fn the_hub_contract_file_is_current() {
    check_contract(TOOLS_CONTRACT, &tools_list());
}

#[test]
fn the_hub_error_samples_are_current() {
    let denied_with = |tool: &str,
                       args: Value,
                       session: Option<&Session>,
                       access: ScreenshotAccess| match decide(
        tool, &args, true, session, access,
    ) {
        Decision::Deny(denial) => error_result(&denial),
        Decision::Allow { .. } => panic!("{tool} is denied"),
    };
    let denied = |tool: &str, args: Value, session: Option<&Session>| {
        denied_with(tool, args, session, ScreenshotAccess::Disabled)
    };
    let mut session = Session::new(
        SessionId::new("s1").unwrap_or_else(|e| panic!("{e}")),
        "demo",
    );
    session.add_tab(
        TabRef::new("t1").unwrap_or_else(|e| panic!("{e}")),
        Origin::new("https://example.com").unwrap_or_else(|e| panic!("{e}")),
        "Example",
    );
    let samples = json!({
        "noSession": denied("listTabs", json!({}), None),
        "missingTabRef": denied("readPage", json!({}), None),
        "tabOutsideSession": denied("readPage", json!({"tabRef": "t9"}), Some(&session)),
        "notConnected": error_result(&failure(ErrorCode::BrowserNotConnected)),
        "screenshotDisabled": denied("screenshot", json!({"tabRef": "t1"}), Some(&session)),
        "screenshotBlockedByPii": denied_with(
            "screenshot",
            json!({"tabRef": "t1"}),
            Some(&session),
            ScreenshotAccess::BlockedByPiiPolicy,
        ),
        "tabNotVisible": error_result(&failure(ErrorCode::TabNotVisible)),
        "invalidCursor": denied("readPage", json!({"tabRef": "t1", "cursor": -1}), Some(&session)),
    });
    check_contract(ERRORS_CONTRACT, &samples);
}

fn check_contract(relative: &str, value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let content = format!(
        "{}\n",
        serde_json::to_string_pretty(value).unwrap_or_default()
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
        "{relative} differs from the policy crate; regenerate it with \
         `{REGENERATE_ENV}=1 cargo test -p speedwave-browser-policy --test contract` and commit it"
    );
}
