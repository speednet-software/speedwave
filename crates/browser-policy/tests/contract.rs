//! Hub contract files.

use std::path::Path;

use serde_json::{json, Value};
use speedwave_browser_policy::{
    decide, error_result, failure, tools_list, Decision, Reach, Session,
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
    let denied = |tool: &str, args: Value, reach: Reach<'_>| match decide(tool, &args, reach) {
        Decision::Deny(denial) => error_result(&denial),
        Decision::Allow { .. } => panic!("{tool} is denied"),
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
        "noSession": denied("listTabs", json!({}), Reach::NoSession),
        "missingTabRef": denied("readPage", json!({}), Reach::NoSession),
        "tabOutsideSession": denied("readPage", json!({"tabRef": "t9"}), Reach::Session(&session)),
        "notConnected": error_result(&failure(ErrorCode::BrowserNotConnected)),
        "sessionBusy": denied("listTabs", json!({}), Reach::Busy),
        "blockedByOtherExtension": error_result(&failure(ErrorCode::BlockedByOtherExtension)),
        "stoppedByUser": error_result(&failure(ErrorCode::StoppedByUser)),
        "auditUnavailable": error_result(&failure(ErrorCode::AuditUnavailable)),
        "projectNotActive": error_result(&failure(ErrorCode::ProjectNotActive)),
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
