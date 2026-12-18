//! Hub contract files.

use std::path::Path;

use serde_json::{json, Value};
use speedwave_browser_policy::{
    decide, error_result, failure, tools_list, Access, BrowserLevel, BrowserSettings, Decision,
    ProjectPolicy, Reach, ScreenshotAccess, Session, SiteRule,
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
    let view = ProjectPolicy::default();
    let browse = ProjectPolicy::new(
        &BrowserSettings {
            level: BrowserLevel::Browse,
            allowlist: vec![SiteRule {
                site: "https://example.com".into(),
                build_urls: false,
                trusted: false,
            }],
            ..BrowserSettings::default()
        },
        false,
    );
    let read_only = ProjectPolicy::new(
        &BrowserSettings {
            level: BrowserLevel::Browse,
            ..BrowserSettings::default()
        },
        true,
    );
    let decided = |tool: &str, args: Value, reach: Reach<'_>, access: Access<'_>| match decide(
        tool, &args, reach, access,
    ) {
        Decision::Deny(denial) => error_result(&denial),
        Decision::Allow(_) => panic!("{tool} is denied"),
    };
    let denied_with = |tool: &str, args: Value, reach: Reach<'_>, screenshot: ScreenshotAccess| {
        decided(
            tool,
            args,
            reach,
            Access {
                screenshot,
                policy: &view,
            },
        )
    };
    let denied = |tool: &str, args: Value, reach: Reach<'_>| {
        denied_with(tool, args, reach, ScreenshotAccess::Disabled)
    };
    let browsing = |tool: &str, args: Value, reach: Reach<'_>, policy: &ProjectPolicy| {
        decided(
            tool,
            args,
            reach,
            Access {
                screenshot: ScreenshotAccess::Disabled,
                policy,
            },
        )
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
        "screenshotDisabled": denied("screenshot", json!({"tabRef": "t1"}), Reach::Session(&session)),
        "screenshotBlockedByPii": denied_with(
            "screenshot",
            json!({"tabRef": "t1"}),
            Reach::Session(&session),
            ScreenshotAccess::BlockedByPiiPolicy,
        ),
        "tabNotVisible": error_result(&failure(ErrorCode::TabNotVisible)),
        "invalidCursor": denied("readPage", json!({"tabRef": "t1", "cursor": -1}), Reach::Session(&session)),
        "urlNotFromPage": browsing("navigate", json!({"tabRef": "t1", "url": "https://example.com/search?q=x"}), Reach::Session(&session), &browse),
        "browseDisabled": browsing("navigate", json!({"tabRef": "t1", "linkRef": "e1"}), Reach::Session(&session), &view),
        "readOnly": browsing("scroll", json!({"tabRef": "t1", "direction": "down"}), Reach::Session(&session), &read_only),
        "tabNotOpenedByAgent": browsing("closeTab", json!({"tabRef": "t1"}), Reach::Session(&session), &browse),
        "frameLinkRef": browsing("openTab", json!({"tabRef": "t1", "linkRef": "f1e2"}), Reach::Session(&session), &browse),
        "originNotAllowed": error_result(&failure(ErrorCode::OriginNotAllowed)),
        "originDeniedFixed": error_result(&failure(ErrorCode::OriginDeniedFixed)),
        "consentPending": error_result(&failure(ErrorCode::ConsentPending)),
        "consentDenied": error_result(&failure(ErrorCode::ConsentDenied)),
        "staleRef": error_result(&failure(ErrorCode::StaleRef)),
        "navBlocked": error_result(&failure(ErrorCode::NavBlocked)),
        "navigationFailed": error_result(&failure(ErrorCode::NavigationFailed)),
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
