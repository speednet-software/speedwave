//! Hub contract files.

use std::path::Path;

use serde_json::{json, Value};
use speedwave_browser_policy::{
    action_pending, action_unconfirmed, decide, error_result, failure, tools_list,
    user_step_denial, Access, BrowserLevel, BrowserSettings, Decision, ProjectPolicy, Reach,
    ScreenshotAccess, SensitivePage, Session, SiteRule, UploadRefusal,
};
use speedwave_browser_protocol::{ErrorCode, Origin, SessionId, TabRef, UserStep};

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
                work_from_screenshots: false,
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
        _ => panic!("{tool} is denied"),
    };
    let denied_with = |tool: &str, args: Value, reach: Reach<'_>, screenshot: ScreenshotAccess| {
        decided(
            tool,
            args,
            reach,
            Access {
                screenshot,
                policy: &view,
                act_capable: false,
                screenshots_capable: false,
            },
        )
    };
    let denied = |tool: &str, args: Value, reach: Reach<'_>| {
        denied_with(tool, args, reach, ScreenshotAccess::Disabled)
    };
    let acting_with =
        |tool: &str, args: Value, reach: Reach<'_>, policy: &ProjectPolicy, act_capable: bool| {
            decided(
                tool,
                args,
                reach,
                Access {
                    screenshot: ScreenshotAccess::Disabled,
                    policy,
                    act_capable,
                    screenshots_capable: false,
                },
            )
        };
    let browsing = |tool: &str, args: Value, reach: Reach<'_>, policy: &ProjectPolicy| {
        acting_with(tool, args, reach, policy, false)
    };
    let act = ProjectPolicy::new(
        &BrowserSettings {
            level: BrowserLevel::Act,
            allowlist: vec![SiteRule {
                site: "https://example.com".into(),
                build_urls: false,
                trusted: false,
                work_from_screenshots: false,
            }],
            ..BrowserSettings::default()
        },
        false,
    );
    let pages = ProjectPolicy::new(
        &BrowserSettings {
            sensitive_pages: vec![SensitivePage::new("gitlab.example.com/-/user_settings/*")
                .unwrap_or_else(|e| panic!("{e}"))],
            ..BrowserSettings::default()
        },
        false,
    );
    let mut session = Session::new(
        SessionId::new("s1").unwrap_or_else(|e| panic!("{e}")),
        "demo",
    );
    session.add_tab(
        TabRef::new("t1").unwrap_or_else(|e| panic!("{e}")),
        Origin::new("https://example.com").unwrap_or_else(|e| panic!("{e}")),
        "Example",
    );
    let mut samples = json!({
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
        "actDisabled": browsing("click", json!({"tabRef": "t1", "ref": "e31"}), Reach::Session(&session), &browse),
        "updateExtension": browsing("click", json!({"tabRef": "t1", "ref": "e31"}), Reach::Session(&session), &act),
        "sensitivePagesUnchecked": browsing("readPage", json!({"tabRef": "t1"}), Reach::Session(&session), &pages),
        "pressKeyShortcut": acting_with("pressKey", json!({"tabRef": "t1", "key": "Ctrl+V"}), Reach::Session(&session), &act, true),
        "screenshotsOff": acting_with("click", json!({"tabRef": "t1", "coordinate": [812, 433]}), Reach::Session(&session), &act, true),
        "uploadOutsideProject": acting_with("upload", json!({"tabRef": "t1", "ref": "e50", "files": ["../poza.txt"]}), Reach::Session(&session), &act, true),
        "uploadSecret": error_result(&UploadRefusal::Secret.denial(".ssh/id_rsa")),
        "uploadTooLarge": error_result(&UploadRefusal::TooLarge.denial("big.bin")),
        "actionPending": error_result(&action_pending()),
        "actionUnconfirmed": error_result(&action_unconfirmed()),
        "userStep": error_result(&user_step_denial(UserStep::Password)),
        "userDenied": error_result(&failure(ErrorCode::UserDenied)),
        "consentExpired": error_result(&failure(ErrorCode::ConsentExpired)),
        "targetChanged": error_result(&failure(ErrorCode::TargetChanged)),
        "cancelled": error_result(&failure(ErrorCode::Cancelled)),
    });
    for (name, code) in [
        ("notPrepared", ErrorCode::NotPrepared),
        ("prepareExpired", ErrorCode::PrepareExpired),
        ("targetObscured", ErrorCode::TargetObscured),
    ] {
        samples[name] = error_result(&failure(code));
    }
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
