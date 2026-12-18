use serde_json::{json, Value};
use speedwave_browser_protocol::{
    ErrorCode, Level, LinkRef, OpCallBody, PageUrl, ReadPageOutput, ScrollDirection, TabInfo,
    TabOutput, TabRef,
};

use crate::catalogue::Tool;
use crate::policy::ProjectPolicy;
use crate::session::Session;
use crate::settings::BrowserLevel;
use crate::teaching::{build_teaching_message, TeachingMessage, ADD_TAB_HINT};

const NOT_CONNECTED_HINT: &str = "Chrome is not connected to Speedwave. Ask the user to open Chrome with the Speedwave extension and connect it in the Speedwave panel, then call the tool again.";
const TIMEOUT_HINT: &str = "The browser did not answer in time. Call the tool again; when it fails again, ask the user to check the Speedwave panel in Chrome.";
const RETRY_HINT: &str = "The browser could not complete the call. Call the tool again; when it fails again, ask the user to check the Speedwave panel in Chrome.";
const SESSION_BUSY_HINT: &str = "The browser is in a Speedwave session of another project. Ask the user to end that session in the Speedwave panel in Chrome and add the tab for this project.";
const BLOCKED_HINT: &str = "Another browser extension, such as a password manager, paused the agent on this tab. Ask the user to close that extension's menu on the page; the agent resumes on its own. Then call the tool again.";
const STOPPED_HINT: &str = "The user stopped the agent in Chrome. Ask the user to resume it in the Speedwave panel in Chrome before you call the tool again.";
const AUDIT_HINT: &str = "Speedwave could not write the browser audit log, so it refuses browser calls. Ask the user to free disk space and check the Speedwave Desktop log, then call the tool again.";
const PROJECT_NOT_ACTIVE_HINT: &str = "This project detects personal data with a model that runs only for the project open in Speedwave Desktop. Ask the user to open this project in Speedwave Desktop, then call the tool again.";

const CURSOR_HINT: &str = "Call readPage without cursor for the first part, then with the cursor the previous result returned.";
const SCREENSHOT_DISABLED_HINT: &str = "Screenshots are turned off for this project. Read the page with readPage, or ask the user to turn on screenshots in the project's browser settings in Speedwave.";
const SCREENSHOT_PII_HINT: &str = "Screenshots are off because this project has a PII policy: an image bypasses PII tokenization. Read the page with readPage.";
const TAB_NOT_VISIBLE_HINT: &str = "The tab is not visible. Ask the user to bring the tab to the front in a window that is not minimised, then call screenshot again.";
const LINK_HINT: &str =
    "Pass the part after # of a link in the readPage text of the tab, such as e12.";
const FRAME_LINK_HINT: &str = "Links inside embedded frames cannot be followed. Use a link of the page itself, or ask the user to open the frame's page in a tab.";
const NAVIGATE_TARGET_HINT: &str =
    "Call navigate with exactly one of linkRef (a link from readPage) or url.";
const URL_HINT: &str = "Pass a full http or https address without spaces.";
const DIRECTION_HINT: &str = "Call scroll with direction up or down.";
const URL_NOT_FROM_PAGE_HINT: &str = "Open pages by following a link: pass the linkRef of a link from readPage. A url is accepted only as the start address of a site on this project's allowlist, or on a site where the user allowed the agent to build addresses in Speedwave Desktop.";
const ORIGIN_NOT_ALLOWED_HINT: &str = "This site is not allowed for this project. Ask the user to add it to the project's browser sites in Speedwave Desktop, then call the tool again.";
const ORIGIN_DENIED_FIXED_HINT: &str = "Speedwave never opens this kind of site (browser settings, extension stores, password managers, account and sign-in pages, the Google Workspace admin console). Ask the user to open it themselves.";
const CONSENT_PENDING_HINT: &str = "The user has to approve this site in the Speedwave panel in Chrome first (the Speedwave icon shows ?). Ask the user to approve it, then call the tool again.";
const CONSENT_DENIED_HINT: &str = "The user declined this site in the Speedwave panel in Chrome. Do not open it or read a tab on it again in this session; close such a tab if you opened it, or move it with navigate and a url.";
const STALE_REF_HINT: &str = "The link is not on the page the tab shows now. Call readPage again and use a linkRef from the new text.";
const NAV_BLOCKED_HINT: &str = "The site answered with a file download, which Speedwave blocks. Ask the user to download the file themselves.";
const NAVIGATION_FAILED_HINT: &str =
    "The page did not load. Check the link, or ask the user to look at the tab.";
const BROWSE_DISABLED_HINT: &str = "This project lets the agent only read the tabs the user adds. Ask the user to choose Browse in the project's browser settings in Speedwave Desktop.";
const READ_ONLY_HINT: &str = "Read-only mode lets the agent only read the tabs the user adds. Ask the user to open the page and add the tab in the Speedwave panel in Chrome.";
const TAB_NOT_OPENED_BY_AGENT_HINT: &str =
    "closeTab closes only tabs the agent opened with openTab. Ask the user to close this tab.";
const CAPTURE_HINT: &str = "The screenshot could not be taken with form fields painted over, so none was returned. Read the page with readPage, or call screenshot again.";

/// What the calling project reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach<'a> {
    /// No usable browser is connected.
    NotConnected,
    /// Every connected browser serves another project.
    Busy,
    /// The project has no session.
    NoSession,
    /// A session on a connected browser.
    Session(&'a Session),
}

/// Outcome of a tool call decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Send the operation to the extension.
    Allow(OpCallBody),
    /// Refuse the call.
    Deny(Denial),
}

/// A refused call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    /// Error code.
    pub code: ErrorCode,
    /// Teaching text.
    pub message: String,
}

/// Whether a project may take screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotAccess {
    /// Allowed.
    Enabled,
    /// The project switch is off.
    Disabled,
    /// The project has a PII policy.
    BlockedByPiiPolicy,
}

/// The screenshot access of a project.
pub fn screenshot_access(switch_on: bool, pii_policy_active: bool) -> ScreenshotAccess {
    match (switch_on, pii_policy_active) {
        (_, true) => ScreenshotAccess::BlockedByPiiPolicy,
        (true, false) => ScreenshotAccess::Enabled,
        (false, false) => ScreenshotAccess::Disabled,
    }
}

/// What the calling project may do.
#[derive(Debug, Clone, Copy)]
pub struct Access<'a> {
    /// Screenshot access.
    pub screenshot: ScreenshotAccess,
    /// Browser policy.
    pub policy: &'a ProjectPolicy,
}

/// Decides one tool call.
pub fn decide(tool: &str, args: &Value, reach: Reach<'_>, access: Access<'_>) -> Decision {
    let Some(tool) = Tool::from_name(tool) else {
        let names: Vec<&str> = Tool::ALL.iter().map(|t| t.name()).collect();
        let next_step = match names.split_last() {
            Some((last, rest)) => format!(
                "The browser service has the tools {} and {last}.",
                rest.join(", ")
            ),
            None => String::new(),
        };
        return deny(
            ErrorCode::UnknownOp,
            &TeachingMessage {
                param_name: None,
                received: None,
                correct_value_tool: None,
                next_step: &next_step,
            },
        );
    };
    let call = match arguments(tool, args) {
        Ok(call) => call,
        Err(denial) => return denial,
    };
    if tool == Tool::Screenshot {
        match access.screenshot {
            ScreenshotAccess::Enabled => {}
            ScreenshotAccess::Disabled => {
                return Decision::Deny(failure(ErrorCode::ScreenshotDisabled))
            }
            ScreenshotAccess::BlockedByPiiPolicy => {
                return Decision::Deny(failure(ErrorCode::ScreenshotBlockedByPiiPolicy))
            }
        }
    }
    if tool.level() == Level::Browse && access.policy.level() < BrowserLevel::Browse {
        return Decision::Deny(failure(if access.policy.read_only() {
            ErrorCode::ReadOnly
        } else {
            ErrorCode::BrowseDisabled
        }));
    }
    if let Some(url) = &call.url {
        if let Err(code) = access.policy.url_target(url) {
            return Decision::Deny(failure(code));
        }
    }
    let session = match reach {
        Reach::NotConnected => return Decision::Deny(failure(ErrorCode::BrowserNotConnected)),
        Reach::Busy => return Decision::Deny(failure(ErrorCode::SessionBusy)),
        Reach::NoSession => None,
        Reach::Session(session) => Some(session),
    };
    let Some(session) = session else {
        return add_tab_denial(match tool {
            Tool::ListTabs => ErrorCode::NoSession,
            _ => ErrorCode::TabNotInSession,
        });
    };
    let held = match (tool, &call.tab) {
        (Tool::ListTabs, _) => None,
        (_, Some(tab)) if session.tab(tab).is_some() => session.tab(tab),
        _ => return add_tab_denial(ErrorCode::TabNotInSession),
    };
    if tool == Tool::CloseTab && !held.is_some_and(|t| t.opened_by_agent) {
        return Decision::Deny(failure(ErrorCode::TabNotOpenedByAgent));
    }
    Decision::Allow(call)
}

fn arguments(tool: Tool, args: &Value) -> Result<OpCallBody, Decision> {
    let mut call = OpCallBody {
        op: tool.op(),
        tab: None,
        cursor: None,
        link: None,
        url: None,
        direction: None,
    };
    if tool == Tool::ListTabs {
        return Ok(call);
    }
    let received = args.get("tabRef");
    let Some(text) = received.and_then(Value::as_str) else {
        let next_step = format!(
            "Call {} with the tabRef of a tab listTabs returns.",
            tool.name()
        );
        return Err(deny(
            ErrorCode::TabNotInSession,
            &TeachingMessage {
                param_name: Some("tabRef"),
                received,
                correct_value_tool: Some("listTabs"),
                next_step: &next_step,
            },
        ));
    };
    call.tab = TabRef::new(text).ok();
    let given = |name: &str| args.get(name).filter(|v| !v.is_null());
    match tool {
        Tool::ReadPage => {
            if let Some(received) = given("cursor") {
                call.cursor = Some(
                    received
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            invalid("cursor", received, Some("readPage"), CURSOR_HINT)
                        })?,
                );
            }
        }
        Tool::Navigate => match (given("linkRef"), given("url")) {
            (Some(link), None) => call.link = Some(link_ref(link)?),
            (None, Some(url)) => call.url = Some(page_url(url)?),
            _ => {
                return Err(deny(
                    ErrorCode::InvalidArgument,
                    &TeachingMessage {
                        param_name: None,
                        received: None,
                        correct_value_tool: None,
                        next_step: NAVIGATE_TARGET_HINT,
                    },
                ))
            }
        },
        Tool::OpenTab => {
            let link = given("linkRef").ok_or_else(|| missing("linkRef", LINK_HINT))?;
            call.link = Some(link_ref(link)?);
        }
        Tool::Scroll => {
            let direction =
                given("direction").ok_or_else(|| missing("direction", DIRECTION_HINT))?;
            call.direction = Some(
                direction
                    .as_str()
                    .and_then(ScrollDirection::from_wire)
                    .ok_or_else(|| invalid("direction", direction, None, DIRECTION_HINT))?,
            );
        }
        Tool::ListTabs | Tool::Screenshot | Tool::CloseTab => {}
    }
    Ok(call)
}

fn link_ref(received: &Value) -> Result<LinkRef, Decision> {
    let text = received.as_str().unwrap_or_default();
    let bare = text.strip_prefix('#').unwrap_or(text);
    if is_frame_link(bare) {
        return Err(invalid("linkRef", received, None, FRAME_LINK_HINT));
    }
    LinkRef::new(bare).map_err(|_| invalid("linkRef", received, Some("readPage"), LINK_HINT))
}

fn is_frame_link(text: &str) -> bool {
    text.strip_prefix('f')
        .and_then(|rest| rest.split_once('e'))
        .is_some_and(|(frame, element)| {
            [frame, element]
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn page_url(received: &Value) -> Result<PageUrl, Decision> {
    received
        .as_str()
        .and_then(|text| PageUrl::new(text).ok())
        .ok_or_else(|| invalid("url", received, None, URL_HINT))
}

fn invalid(param: &str, received: &Value, tool: Option<&str>, next_step: &str) -> Decision {
    deny(
        ErrorCode::InvalidArgument,
        &TeachingMessage {
            param_name: Some(param),
            received: Some(received),
            correct_value_tool: tool,
            next_step,
        },
    )
}

fn missing(param: &str, next_step: &str) -> Decision {
    deny(
        ErrorCode::InvalidArgument,
        &TeachingMessage {
            param_name: Some(param),
            received: None,
            correct_value_tool: None,
            next_step,
        },
    )
}

/// `structuredContent` of `listTabs`.
pub fn list_tabs_output(tabs: &[TabInfo], session: &Session) -> Value {
    let tabs: Vec<Value> = tabs
        .iter()
        .filter(|info| session.tab(&info.tab).is_some())
        .map(|info| {
            json!({
                "tabRef": info.tab.as_str(),
                "title": info.title,
                "origin": info.origin.as_str(),
            })
        })
        .collect();
    json!({ "count": tabs.len(), "tabs": tabs })
}

/// `structuredContent` of `readPage`.
pub fn read_page_output(page: &ReadPageOutput) -> Value {
    let skipped: Vec<Value> = page
        .skipped_frames
        .iter()
        .map(|frame| {
            json!({
                "origin": frame.origin.as_ref().map(|o| o.as_str()),
                "reason": frame.reason.as_str(),
            })
        })
        .collect();
    json!({
        "tabRef": page.tab.as_str(),
        "origin": page.origin.as_str(),
        "text": page.text,
        "cursor": page.cursor,
        "skippedFrames": skipped,
    })
}

/// `structuredContent` of `navigate`, `openTab` and `scroll`.
pub fn tab_output(output: &TabOutput) -> Value {
    json!({ "tabRef": output.tab.as_str(), "origin": output.origin.as_str() })
}

/// `structuredContent` of `closeTab`.
pub fn closed_tab_output(tab: &TabRef) -> Value {
    json!({ "tabRef": tab.as_str() })
}

/// The denial of a failed call.
pub fn failure(code: ErrorCode) -> Denial {
    let next_step = match code {
        ErrorCode::BrowserNotConnected | ErrorCode::BrowserNotPaired => NOT_CONNECTED_HINT,
        ErrorCode::NoSession
        | ErrorCode::TabNotInSession
        | ErrorCode::TabUnavailable
        | ErrorCode::DebuggerDetached => ADD_TAB_HINT,
        ErrorCode::Timeout => TIMEOUT_HINT,
        ErrorCode::SessionBusy => SESSION_BUSY_HINT,
        ErrorCode::BlockedByOtherExtension => BLOCKED_HINT,
        ErrorCode::StoppedByUser => STOPPED_HINT,
        ErrorCode::AuditUnavailable => AUDIT_HINT,
        ErrorCode::ProjectNotActive => PROJECT_NOT_ACTIVE_HINT,
        ErrorCode::ScreenshotDisabled => SCREENSHOT_DISABLED_HINT,
        ErrorCode::ScreenshotBlockedByPiiPolicy => SCREENSHOT_PII_HINT,
        ErrorCode::TabNotVisible => TAB_NOT_VISIBLE_HINT,
        ErrorCode::CaptureFailed | ErrorCode::RedactionFailed => CAPTURE_HINT,
        ErrorCode::UrlNotFromPage => URL_NOT_FROM_PAGE_HINT,
        ErrorCode::OriginNotAllowed => ORIGIN_NOT_ALLOWED_HINT,
        ErrorCode::OriginDeniedFixed => ORIGIN_DENIED_FIXED_HINT,
        ErrorCode::ConsentPending => CONSENT_PENDING_HINT,
        ErrorCode::ConsentDenied => CONSENT_DENIED_HINT,
        ErrorCode::StaleRef => STALE_REF_HINT,
        ErrorCode::NavBlocked => NAV_BLOCKED_HINT,
        ErrorCode::NavigationFailed => NAVIGATION_FAILED_HINT,
        ErrorCode::BrowseDisabled => BROWSE_DISABLED_HINT,
        ErrorCode::ReadOnly => READ_ONLY_HINT,
        ErrorCode::TabNotOpenedByAgent => TAB_NOT_OPENED_BY_AGENT_HINT,
        _ => RETRY_HINT,
    };
    Denial {
        code,
        message: build_teaching_message(&TeachingMessage {
            param_name: None,
            received: None,
            correct_value_tool: None,
            next_step,
        }),
    }
}

fn add_tab_denial(code: ErrorCode) -> Decision {
    deny(
        code,
        &TeachingMessage {
            param_name: None,
            received: None,
            correct_value_tool: None,
            next_step: ADD_TAB_HINT,
        },
    )
}

fn deny(code: ErrorCode, message: &TeachingMessage<'_>) -> Decision {
    Decision::Deny(Denial {
        code,
        message: build_teaching_message(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::LazyLock;

    use speedwave_browser_protocol::{
        Op, Origin, SessionId, SkipReason, SkippedFrame, MAX_PAGE_TEXT_CHARS,
    };

    static VIEW: LazyLock<ProjectPolicy> = LazyLock::new(ProjectPolicy::default);

    fn with(screenshot: ScreenshotAccess) -> Access<'static> {
        Access {
            screenshot,
            policy: &VIEW,
        }
    }

    fn off() -> Access<'static> {
        with(ScreenshotAccess::Disabled)
    }

    fn allow(op: Op, tab: Option<&str>, cursor: Option<u32>) -> Decision {
        Decision::Allow(OpCallBody {
            op,
            tab: tab.map(self::tab),
            cursor,
            link: None,
            url: None,
            direction: None,
        })
    }

    fn tab(text: &str) -> TabRef {
        TabRef::new(text).unwrap_or_else(|_| panic!("tab"))
    }

    fn origin() -> Origin {
        Origin::new("https://example.com").unwrap_or_else(|_| panic!("origin"))
    }

    fn session_with(tabs: &[&str]) -> Session {
        let mut session = Session::new(
            SessionId::new("s1").unwrap_or_else(|_| panic!("id")),
            "demo",
        );
        for t in tabs {
            session.add_tab(tab(t), origin(), "Example");
        }
        session
    }

    fn denial(decision: Decision) -> Denial {
        match decision {
            Decision::Deny(denial) => denial,
            Decision::Allow(_) => panic!("expected a denial"),
        }
    }

    #[test]
    fn list_tabs_needs_a_session() {
        let d = denial(decide("listTabs", &json!({}), Reach::NoSession, off()));
        assert_eq!(d.code, ErrorCode::NoSession);
        assert_eq!(d.message, ADD_TAB_HINT);
        assert_eq!(
            decide(
                "listTabs",
                &json!({}),
                Reach::Session(&session_with(&[])),
                off()
            ),
            allow(Op::ListTabs, None, None)
        );
    }

    #[test]
    fn read_page_allows_only_a_tab_the_session_holds() {
        let session = session_with(&["t1"]);
        assert_eq!(
            decide(
                "readPage",
                &json!({"tabRef": "t1"}),
                Reach::Session(&session),
                off()
            ),
            allow(Op::ReadPage, Some("t1"), None)
        );
    }

    #[test]
    fn read_page_passes_the_cursor_on() {
        let session = session_with(&["t1"]);
        for (cursor, expected) in [
            (json!(null), None),
            (json!(0), Some(0)),
            (json!(48_000), Some(48_000)),
            (json!(u32::MAX), Some(u32::MAX)),
        ] {
            assert_eq!(
                decide(
                    "readPage",
                    &json!({"tabRef": "t1", "cursor": cursor}),
                    Reach::Session(&session),
                    off()
                ),
                allow(Op::ReadPage, Some("t1"), expected),
                "{cursor}"
            );
        }
    }

    #[test]
    fn a_cursor_that_is_not_a_u32_is_an_invalid_argument_before_the_browser() {
        for cursor in [
            json!(-1),
            json!(1.5),
            json!("12"),
            json!(u64::from(u32::MAX) + 1),
            json!([1]),
        ] {
            let d = denial(decide(
                "readPage",
                &json!({"tabRef": "t1", "cursor": cursor}),
                Reach::NotConnected,
                off(),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{cursor}");
            assert_eq!(
                d.message,
                format!(
                    "Invalid cursor (received: {}). Get a valid value from readPage. {CURSOR_HINT}",
                    match &cursor {
                        Value::String(text) => format!("\"{text}\""),
                        other => other.to_string(),
                    }
                )
            );
        }
    }

    #[test]
    fn an_unknown_tab_an_outside_tab_and_no_session_look_the_same() {
        let session = session_with(&["t1"]);
        for tool in ["readPage", "screenshot"] {
            let access = ScreenshotAccess::Enabled;
            let outside = denial(decide(
                tool,
                &json!({"tabRef": "t2"}),
                Reach::Session(&session),
                with(access),
            ));
            let malformed = denial(decide(
                tool,
                &json!({"tabRef": "t.2"}),
                Reach::Session(&session),
                with(access),
            ));
            let no_session = denial(decide(
                tool,
                &json!({"tabRef": "t1"}),
                Reach::NoSession,
                with(access),
            ));
            for d in [&outside, &malformed, &no_session] {
                assert_eq!(d.code, ErrorCode::TabNotInSession, "{tool}");
                assert_eq!(d.message, ADD_TAB_HINT, "{tool}");
            }
        }
    }

    #[test]
    fn a_missing_tab_ref_teaches_where_one_comes_from() {
        let d = denial(decide(
            "readPage",
            &json!({}),
            Reach::Session(&session_with(&["t1"])),
            off(),
        ));
        assert_eq!(d.code, ErrorCode::TabNotInSession);
        assert_eq!(
            d.message,
            "Invalid tabRef. Get a valid value from listTabs. Call readPage with the tabRef of a tab listTabs returns."
        );
        let d = denial(decide(
            "readPage",
            &json!({"tabRef": 7}),
            Reach::NotConnected,
            off(),
        ));
        assert!(d.message.starts_with("Invalid tabRef (received: 7)."));
        let d = denial(decide("readPage", &Value::Null, Reach::NotConnected, off()));
        assert!(d.message.starts_with("Invalid tabRef."));
        let d = denial(decide("screenshot", &json!({}), Reach::NotConnected, off()));
        assert_eq!(
            d.message,
            "Invalid tabRef. Get a valid value from listTabs. Call screenshot with the tabRef of a tab listTabs returns."
        );
    }

    #[test]
    fn an_unknown_tool_is_unknown_op() {
        let d = denial(decide(
            "clickElement",
            &json!({}),
            Reach::NotConnected,
            off(),
        ));
        assert_eq!(d.code, ErrorCode::UnknownOp);
        assert_eq!(
            d.message,
            "The browser service has the tools listTabs, readPage, screenshot, navigate, openTab, closeTab and scroll."
        );
    }

    #[test]
    fn a_valid_call_without_a_browser_is_not_connected() {
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            ("readPage", json!({"tabRef": "t9", "cursor": 5})),
            ("screenshot", json!({"tabRef": "t1"})),
        ] {
            let d = denial(decide(
                tool,
                &args,
                Reach::NotConnected,
                with(ScreenshotAccess::Enabled),
            ));
            assert_eq!(d, failure(ErrorCode::BrowserNotConnected), "{tool} {args}");
        }
    }

    #[test]
    fn a_valid_call_while_every_browser_serves_another_project_is_session_busy() {
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
        ] {
            let d = denial(decide(tool, &args, Reach::Busy, off()));
            assert_eq!(d.code, ErrorCode::SessionBusy, "{tool}");
            assert_eq!(d.message, SESSION_BUSY_HINT);
        }
        let d = denial(decide("readPage", &json!({}), Reach::Busy, off()));
        assert_eq!(d.code, ErrorCode::TabNotInSession);
    }

    #[test]
    fn the_session_detach_and_audit_codes_teach_their_own_next_step() {
        for (code, text) in [
            (
                ErrorCode::SessionBusy,
                "The browser is in a Speedwave session of another project. Ask the user to end that session in the Speedwave panel in Chrome and add the tab for this project.",
            ),
            (
                ErrorCode::BlockedByOtherExtension,
                "Another browser extension, such as a password manager, paused the agent on this tab. Ask the user to close that extension's menu on the page; the agent resumes on its own. Then call the tool again.",
            ),
            (
                ErrorCode::StoppedByUser,
                "The user stopped the agent in Chrome. Ask the user to resume it in the Speedwave panel in Chrome before you call the tool again.",
            ),
            (
                ErrorCode::AuditUnavailable,
                "Speedwave could not write the browser audit log, so it refuses browser calls. Ask the user to free disk space and check the Speedwave Desktop log, then call the tool again.",
            ),
            (
                ErrorCode::ProjectNotActive,
                "This project detects personal data with a model that runs only for the project open in Speedwave Desktop. Ask the user to open this project in Speedwave Desktop, then call the tool again.",
            ),
        ] {
            let d = failure(code);
            assert_eq!(d.code, code);
            assert_eq!(d.message, text, "{code:?}");
        }
        for code in [ErrorCode::NoSession, ErrorCode::TabNotInSession] {
            assert_eq!(failure(code).message, ADD_TAB_HINT, "{code:?}");
        }
    }

    #[test]
    fn the_pii_policy_wins_over_the_screenshot_switch() {
        assert_eq!(screenshot_access(false, false), ScreenshotAccess::Disabled);
        assert_eq!(screenshot_access(true, false), ScreenshotAccess::Enabled);
        assert_eq!(
            screenshot_access(false, true),
            ScreenshotAccess::BlockedByPiiPolicy
        );
        assert_eq!(
            screenshot_access(true, true),
            ScreenshotAccess::BlockedByPiiPolicy
        );
    }

    #[test]
    fn a_screenshot_needs_the_access_before_the_browser_and_the_session() {
        let session = session_with(&["t1"]);
        let args = json!({"tabRef": "t1"});
        for (access, code, hint) in [
            (
                ScreenshotAccess::Disabled,
                ErrorCode::ScreenshotDisabled,
                SCREENSHOT_DISABLED_HINT,
            ),
            (
                ScreenshotAccess::BlockedByPiiPolicy,
                ErrorCode::ScreenshotBlockedByPiiPolicy,
                SCREENSHOT_PII_HINT,
            ),
        ] {
            for reach in [
                Reach::NotConnected,
                Reach::Busy,
                Reach::NoSession,
                Reach::Session(&session),
            ] {
                let d = denial(decide("screenshot", &args, reach, with(access)));
                assert_eq!(d.code, code);
                assert_eq!(d.message, hint);
                assert_eq!(d, failure(code));
            }
        }
        let d = denial(decide(
            "screenshot",
            &json!({}),
            Reach::Session(&session),
            off(),
        ));
        assert_eq!(d.code, ErrorCode::TabNotInSession);
        assert_eq!(
            decide(
                "screenshot",
                &args,
                Reach::Session(&session),
                with(ScreenshotAccess::Enabled)
            ),
            allow(Op::Screenshot, Some("t1"), None)
        );
    }

    #[test]
    fn the_screenshot_access_does_not_touch_the_other_tools() {
        let session = session_with(&["t1"]);
        for access in [
            ScreenshotAccess::Disabled,
            ScreenshotAccess::BlockedByPiiPolicy,
        ] {
            assert!(matches!(
                decide(
                    "listTabs",
                    &json!({}),
                    Reach::Session(&session),
                    with(access)
                ),
                Decision::Allow(_)
            ));
            assert!(matches!(
                decide(
                    "readPage",
                    &json!({"tabRef": "t1"}),
                    Reach::Session(&session),
                    with(access)
                ),
                Decision::Allow(_)
            ));
        }
    }

    #[test]
    fn failures_teach_the_step_that_fits_the_code() {
        let not_connected = failure(ErrorCode::BrowserNotConnected);
        assert_eq!(not_connected.code, ErrorCode::BrowserNotConnected);
        assert_eq!(not_connected.message, NOT_CONNECTED_HINT);
        for code in [
            ErrorCode::TabUnavailable,
            ErrorCode::DebuggerDetached,
            ErrorCode::TabNotInSession,
        ] {
            assert_eq!(failure(code).message, ADD_TAB_HINT, "{code:?}");
        }
        assert_eq!(failure(ErrorCode::Timeout).message, TIMEOUT_HINT);
        assert_eq!(
            failure(ErrorCode::TabNotVisible).message,
            "The tab is not visible. Ask the user to bring the tab to the front in a window that is not minimised, then call screenshot again."
        );
        for code in [ErrorCode::CaptureFailed, ErrorCode::RedactionFailed] {
            assert_eq!(
                failure(code).message,
                "The screenshot could not be taken with form fields painted over, so none was returned. Read the page with readPage, or call screenshot again.",
                "{code:?}"
            );
        }
        assert_eq!(
            failure(ErrorCode::ScreenshotDisabled).message,
            "Screenshots are turned off for this project. Read the page with readPage, or ask the user to turn on screenshots in the project's browser settings in Speedwave."
        );
        assert_eq!(
            failure(ErrorCode::ScreenshotBlockedByPiiPolicy).message,
            "Screenshots are off because this project has a PII policy: an image bypasses PII tokenization. Read the page with readPage."
        );
        assert_eq!(failure(ErrorCode::DialogOpen).message, RETRY_HINT);
        assert_eq!(failure(ErrorCode::Internal).code, ErrorCode::Internal);
    }

    #[test]
    fn list_output_keeps_only_session_tabs_and_counts_them() {
        let session = session_with(&["t1"]);
        let reported = vec![
            TabInfo {
                tab: tab("t1"),
                title: "One".into(),
                origin: origin(),
            },
            TabInfo {
                tab: tab("t9"),
                title: "Other".into(),
                origin: origin(),
            },
        ];
        assert_eq!(
            list_tabs_output(&reported, &session),
            json!({"count": 1, "tabs": [{"tabRef": "t1", "title": "One", "origin": "https://example.com"}]})
        );
        assert_eq!(
            list_tabs_output(&[], &session),
            json!({"count": 0, "tabs": []})
        );
    }

    #[test]
    fn read_output_keeps_the_text_cursor_and_skipped_frames() {
        let page = ReadPageOutput {
            tab: tab("t1"),
            origin: origin(),
            text: "ż".repeat(MAX_PAGE_TEXT_CHARS),
            cursor: Some(48_000),
            skipped_frames: vec![
                SkippedFrame {
                    origin: Some(Origin::new("https://ads.example").unwrap_or_else(|_| panic!())),
                    reason: SkipReason::Ad,
                },
                SkippedFrame {
                    origin: None,
                    reason: SkipReason::OriginNotAllowed,
                },
            ],
            frame_origins: vec![],
        };
        assert_eq!(
            read_page_output(&page),
            json!({
                "tabRef": "t1",
                "origin": "https://example.com",
                "text": "ż".repeat(MAX_PAGE_TEXT_CHARS),
                "cursor": 48_000,
                "skippedFrames": [
                    {"origin": "https://ads.example", "reason": "ad"},
                    {"origin": null, "reason": "origin_not_allowed"},
                ],
            })
        );
        let last = ReadPageOutput {
            text: String::new(),
            cursor: None,
            skipped_frames: vec![],
            ..page
        };
        assert_eq!(
            read_page_output(&last),
            json!({"tabRef": "t1", "origin": "https://example.com", "text": "", "cursor": null, "skippedFrames": []})
        );
    }

    fn browse_policy(read_only: bool, level: BrowserLevel) -> ProjectPolicy {
        ProjectPolicy::new(
            &crate::settings::BrowserSettings {
                level,
                allowlist: vec![
                    crate::settings::SiteRule {
                        site: "https://wiki.example.com".into(),
                        build_urls: false,
                        trusted: false,
                    },
                    crate::settings::SiteRule {
                        site: "https://jira.example.com".into(),
                        build_urls: true,
                        trusted: false,
                    },
                ],
                ..crate::settings::BrowserSettings::default()
            },
            read_only,
        )
    }

    fn browsing(policy: &ProjectPolicy) -> Access<'_> {
        Access {
            screenshot: ScreenshotAccess::Disabled,
            policy,
        }
    }

    fn body(decision: Decision) -> OpCallBody {
        match decision {
            Decision::Allow(body) => body,
            Decision::Deny(denial) => panic!("expected an allow: {denial:?}"),
        }
    }

    fn agent_session() -> Session {
        let mut session = session_with(&["t1"]);
        session.mark_opened_by_agent(tab("t2"), origin());
        session
    }

    #[test]
    fn navigate_sends_a_bare_link_ref_and_accepts_the_hash_form() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        for given in ["e12", "#e12"] {
            let call = body(decide(
                "navigate",
                &json!({"tabRef": "t1", "linkRef": given}),
                Reach::Session(&session),
                browsing(&policy),
            ));
            assert_eq!(call.op, Op::Navigate);
            assert_eq!(call.tab, Some(tab("t1")));
            assert_eq!(call.link.as_ref().map(LinkRef::as_str), Some("e12"));
            assert_eq!(call.url, None);
        }
    }

    #[test]
    fn navigate_takes_exactly_one_of_link_and_url() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        for args in [
            json!({"tabRef": "t1"}),
            json!({"tabRef": "t1", "linkRef": "e1", "url": "https://wiki.example.com/"}),
            json!({"tabRef": "t1", "linkRef": null, "url": null}),
        ] {
            let d = denial(decide(
                "navigate",
                &args,
                Reach::Session(&session),
                browsing(&policy),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{args}");
            assert_eq!(d.message, NAVIGATE_TARGET_HINT);
        }
    }

    #[test]
    fn a_link_ref_of_a_frame_or_of_a_wrong_shape_is_an_invalid_argument() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        let frame = denial(decide(
            "openTab",
            &json!({"tabRef": "t1", "linkRef": "#f2e7"}),
            Reach::NotConnected,
            browsing(&policy),
        ));
        assert_eq!(frame.code, ErrorCode::InvalidArgument);
        assert!(
            frame.message.contains("embedded frames cannot be followed"),
            "{}",
            frame.message
        );
        for bad in [
            json!("e0"),
            json!("x12"),
            json!(12),
            json!("https://a.example"),
        ] {
            let d = denial(decide(
                "navigate",
                &json!({"tabRef": "t1", "linkRef": bad}),
                Reach::Session(&session),
                browsing(&policy),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{bad}");
            assert!(
                d.message.starts_with("Invalid linkRef (received: "),
                "{}",
                d.message
            );
            assert!(d.message.ends_with(LINK_HINT));
        }
        let missing = denial(decide(
            "openTab",
            &json!({"tabRef": "t1"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(missing.message, format!("Invalid linkRef. {LINK_HINT}"));
    }

    #[test]
    fn a_built_address_without_the_flag_is_url_not_from_page() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        let refused = denial(decide(
            "navigate",
            &json!({"tabRef": "t1", "url": "https://wiki.example.com/search?q=secret"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(refused, failure(ErrorCode::UrlNotFromPage));
        assert_eq!(refused.message, URL_NOT_FROM_PAGE_HINT);
        for allowed in [
            "https://wiki.example.com/",
            "https://jira.example.com/issues/?jql=text~%22x%22",
        ] {
            let call = body(decide(
                "navigate",
                &json!({"tabRef": "t1", "url": allowed}),
                Reach::Session(&session),
                browsing(&policy),
            ));
            assert_eq!(call.url.as_ref().map(PageUrl::as_str), Some(allowed));
            assert_eq!(call.link, None);
        }
        let denied = denial(decide(
            "navigate",
            &json!({"tabRef": "t1", "url": "https://accounts.google.com/"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(denied, failure(ErrorCode::OriginDeniedFixed));
        let shape = denial(decide(
            "navigate",
            &json!({"tabRef": "t1", "url": "javascript:alert(1)"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(shape.code, ErrorCode::InvalidArgument);
        assert!(shape.message.ends_with(URL_HINT));
    }

    #[test]
    fn the_browse_tools_need_the_browse_level_and_say_why_they_are_off() {
        let view = browse_policy(false, BrowserLevel::View);
        let read_only = browse_policy(true, BrowserLevel::Browse);
        let session = agent_session();
        for (tool, args) in [
            ("navigate", json!({"tabRef": "t1", "linkRef": "e1"})),
            ("openTab", json!({"tabRef": "t1", "linkRef": "e1"})),
            ("closeTab", json!({"tabRef": "t2"})),
            ("scroll", json!({"tabRef": "t1", "direction": "down"})),
        ] {
            for reach in [Reach::NotConnected, Reach::Session(&session)] {
                assert_eq!(
                    denial(decide(tool, &args, reach, browsing(&view))),
                    failure(ErrorCode::BrowseDisabled),
                    "{tool}"
                );
                assert_eq!(
                    denial(decide(tool, &args, reach, browsing(&read_only))),
                    failure(ErrorCode::ReadOnly),
                    "{tool}"
                );
            }
        }
        assert!(matches!(
            decide(
                "readPage",
                &json!({"tabRef": "t1"}),
                Reach::Session(&session),
                browsing(&read_only)
            ),
            Decision::Allow(_)
        ));
    }

    #[test]
    fn the_act_level_includes_the_browse_tools() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        for (tool, args) in [
            ("navigate", json!({"tabRef": "t1", "linkRef": "e1"})),
            ("scroll", json!({"tabRef": "t1", "direction": "down"})),
        ] {
            assert!(
                matches!(
                    decide(tool, &args, Reach::Session(&session), browsing(&act)),
                    Decision::Allow(_)
                ),
                "{tool}"
            );
        }
    }

    #[test]
    fn scroll_takes_up_or_down() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        let call = body(decide(
            "scroll",
            &json!({"tabRef": "t1", "direction": "up"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(call.direction, Some(ScrollDirection::Up));
        for bad in [json!("left"), json!(1), json!(null)] {
            let d = denial(decide(
                "scroll",
                &json!({"tabRef": "t1", "direction": bad}),
                Reach::Session(&session),
                browsing(&policy),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{bad}");
            assert!(d.message.ends_with(DIRECTION_HINT));
        }
    }

    #[test]
    fn close_tab_works_only_on_a_tab_the_agent_opened() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        let call = body(decide(
            "closeTab",
            &json!({"tabRef": "t2"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!((call.op, call.tab), (Op::CloseTab, Some(tab("t2"))));
        let mine = denial(decide(
            "closeTab",
            &json!({"tabRef": "t1"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(mine, failure(ErrorCode::TabNotOpenedByAgent));
        let outside = denial(decide(
            "closeTab",
            &json!({"tabRef": "t9"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(outside.code, ErrorCode::TabNotInSession);
    }

    #[test]
    fn a_browse_call_on_a_tab_outside_the_session_teaches_to_add_it() {
        let policy = browse_policy(false, BrowserLevel::Browse);
        let session = agent_session();
        for (tool, args) in [
            ("navigate", json!({"tabRef": "t9", "linkRef": "e1"})),
            ("openTab", json!({"tabRef": "t9", "linkRef": "e1"})),
            ("scroll", json!({"tabRef": "t9", "direction": "down"})),
        ] {
            assert_eq!(
                denial(decide(
                    tool,
                    &args,
                    Reach::Session(&session),
                    browsing(&policy)
                ))
                .message,
                ADD_TAB_HINT,
                "{tool}"
            );
            assert_eq!(
                denial(decide(tool, &args, Reach::NotConnected, browsing(&policy))),
                failure(ErrorCode::BrowserNotConnected),
                "{tool}"
            );
        }
    }

    #[test]
    fn the_browse_codes_teach_their_next_step() {
        for (code, text) in [
            (ErrorCode::UrlNotFromPage, "Open pages by following a link: pass the linkRef of a link from readPage. A url is accepted only as the start address of a site on this project's allowlist, or on a site where the user allowed the agent to build addresses in Speedwave Desktop."),
            (ErrorCode::OriginNotAllowed, "This site is not allowed for this project. Ask the user to add it to the project's browser sites in Speedwave Desktop, then call the tool again."),
            (ErrorCode::OriginDeniedFixed, "Speedwave never opens this kind of site (browser settings, extension stores, password managers, account and sign-in pages, the Google Workspace admin console). Ask the user to open it themselves."),
            (ErrorCode::ConsentPending, "The user has to approve this site in the Speedwave panel in Chrome first (the Speedwave icon shows ?). Ask the user to approve it, then call the tool again."),
            (ErrorCode::ConsentDenied, "The user declined this site in the Speedwave panel in Chrome. Do not open it or read a tab on it again in this session; close such a tab if you opened it, or move it with navigate and a url."),
            (ErrorCode::StaleRef, "The link is not on the page the tab shows now. Call readPage again and use a linkRef from the new text."),
            (ErrorCode::NavBlocked, "The site answered with a file download, which Speedwave blocks. Ask the user to download the file themselves."),
            (ErrorCode::NavigationFailed, "The page did not load. Check the link, or ask the user to look at the tab."),
            (ErrorCode::BrowseDisabled, "This project lets the agent only read the tabs the user adds. Ask the user to choose Browse in the project's browser settings in Speedwave Desktop."),
            (ErrorCode::ReadOnly, "Read-only mode lets the agent only read the tabs the user adds. Ask the user to open the page and add the tab in the Speedwave panel in Chrome."),
            (ErrorCode::TabNotOpenedByAgent, "closeTab closes only tabs the agent opened with openTab. Ask the user to close this tab."),
        ] {
            assert_eq!(failure(code).message, text, "{code:?}");
        }
    }

    #[test]
    fn the_tab_outputs_carry_the_tab_and_origin() {
        let output = TabOutput {
            tab: tab("t2"),
            origin: origin(),
        };
        assert_eq!(
            tab_output(&output),
            json!({"tabRef": "t2", "origin": "https://example.com"})
        );
        assert_eq!(closed_tab_output(&tab("t2")), json!({"tabRef": "t2"}));
    }
}
