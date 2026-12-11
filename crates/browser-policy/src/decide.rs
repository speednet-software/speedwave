use serde_json::{json, Value};
use speedwave_browser_protocol::{ErrorCode, Op, ReadPageOutput, TabInfo, TabRef};

use crate::catalogue::Tool;
use crate::session::Session;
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
    /// Send `op` to the extension.
    Allow {
        /// Operation to send.
        op: Op,
        /// Target tab of the operation.
        tab: Option<TabRef>,
        /// Text offset of `read_page`.
        cursor: Option<u32>,
    },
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

/// Decides one tool call.
pub fn decide(
    tool: &str,
    args: &Value,
    reach: Reach<'_>,
    screenshot: ScreenshotAccess,
) -> Decision {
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
    let tab_text = match tool {
        Tool::ListTabs => None,
        Tool::ReadPage | Tool::Screenshot => {
            let received = args.get("tabRef");
            let Some(text) = received.and_then(Value::as_str) else {
                let next_step = format!(
                    "Call {} with the tabRef of a tab listTabs returns.",
                    tool.name()
                );
                return deny(
                    ErrorCode::TabNotInSession,
                    &TeachingMessage {
                        param_name: Some("tabRef"),
                        received,
                        correct_value_tool: Some("listTabs"),
                        next_step: &next_step,
                    },
                );
            };
            Some(text)
        }
    };
    let cursor = match (tool, args.get("cursor")) {
        (Tool::ReadPage, Some(received)) if !received.is_null() => {
            match received.as_u64().and_then(|n| u32::try_from(n).ok()) {
                Some(cursor) => Some(cursor),
                None => {
                    return deny(
                        ErrorCode::InvalidArgument,
                        &TeachingMessage {
                            param_name: Some("cursor"),
                            received: Some(received),
                            correct_value_tool: Some("readPage"),
                            next_step: CURSOR_HINT,
                        },
                    )
                }
            }
        }
        _ => None,
    };
    if tool == Tool::Screenshot {
        match screenshot {
            ScreenshotAccess::Enabled => {}
            ScreenshotAccess::Disabled => {
                return Decision::Deny(failure(ErrorCode::ScreenshotDisabled))
            }
            ScreenshotAccess::BlockedByPiiPolicy => {
                return Decision::Deny(failure(ErrorCode::ScreenshotBlockedByPiiPolicy))
            }
        }
    }
    let session = match reach {
        Reach::NotConnected => return Decision::Deny(failure(ErrorCode::BrowserNotConnected)),
        Reach::Busy => return Decision::Deny(failure(ErrorCode::SessionBusy)),
        Reach::NoSession => None,
        Reach::Session(session) => Some(session),
    };
    match tool {
        Tool::ListTabs => match session {
            Some(_) => Decision::Allow {
                op: tool.op(),
                tab: None,
                cursor: None,
            },
            None => add_tab_denial(ErrorCode::NoSession),
        },
        Tool::ReadPage | Tool::Screenshot => {
            let held = tab_text
                .and_then(|text| TabRef::new(text).ok())
                .filter(|tab| session.is_some_and(|s| s.tab(tab).is_some()));
            match held {
                Some(tab) => Decision::Allow {
                    op: tool.op(),
                    tab: Some(tab),
                    cursor,
                },
                None => add_tab_denial(ErrorCode::TabNotInSession),
            }
        }
    }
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
    use speedwave_browser_protocol::{
        Origin, SessionId, SkipReason, SkippedFrame, MAX_PAGE_TEXT_CHARS,
    };

    const OFF: ScreenshotAccess = ScreenshotAccess::Disabled;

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
            Decision::Allow { .. } => panic!("expected a denial"),
        }
    }

    #[test]
    fn list_tabs_needs_a_session() {
        let d = denial(decide("listTabs", &json!({}), Reach::NoSession, OFF));
        assert_eq!(d.code, ErrorCode::NoSession);
        assert_eq!(d.message, ADD_TAB_HINT);
        assert_eq!(
            decide(
                "listTabs",
                &json!({}),
                Reach::Session(&session_with(&[])),
                OFF
            ),
            Decision::Allow {
                op: Op::ListTabs,
                tab: None,
                cursor: None,
            }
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
                OFF
            ),
            Decision::Allow {
                op: Op::ReadPage,
                tab: Some(tab("t1")),
                cursor: None,
            }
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
                    OFF
                ),
                Decision::Allow {
                    op: Op::ReadPage,
                    tab: Some(tab("t1")),
                    cursor: expected,
                },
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
                OFF,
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
                access,
            ));
            let malformed = denial(decide(
                tool,
                &json!({"tabRef": "t.2"}),
                Reach::Session(&session),
                access,
            ));
            let no_session = denial(decide(
                tool,
                &json!({"tabRef": "t1"}),
                Reach::NoSession,
                access,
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
            OFF,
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
            OFF,
        ));
        assert!(d.message.starts_with("Invalid tabRef (received: 7)."));
        let d = denial(decide("readPage", &Value::Null, Reach::NotConnected, OFF));
        assert!(d.message.starts_with("Invalid tabRef."));
        let d = denial(decide("screenshot", &json!({}), Reach::NotConnected, OFF));
        assert_eq!(
            d.message,
            "Invalid tabRef. Get a valid value from listTabs. Call screenshot with the tabRef of a tab listTabs returns."
        );
    }

    #[test]
    fn an_unknown_tool_is_unknown_op() {
        let d = denial(decide("clickElement", &json!({}), Reach::NotConnected, OFF));
        assert_eq!(d.code, ErrorCode::UnknownOp);
        assert_eq!(
            d.message,
            "The browser service has the tools listTabs, readPage and screenshot."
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
                ScreenshotAccess::Enabled,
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
            let d = denial(decide(tool, &args, Reach::Busy, OFF));
            assert_eq!(d.code, ErrorCode::SessionBusy, "{tool}");
            assert_eq!(d.message, SESSION_BUSY_HINT);
        }
        let d = denial(decide("readPage", &json!({}), Reach::Busy, OFF));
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
                let d = denial(decide("screenshot", &args, reach, access));
                assert_eq!(d.code, code);
                assert_eq!(d.message, hint);
                assert_eq!(d, failure(code));
            }
        }
        let d = denial(decide(
            "screenshot",
            &json!({}),
            Reach::Session(&session),
            OFF,
        ));
        assert_eq!(d.code, ErrorCode::TabNotInSession);
        assert_eq!(
            decide(
                "screenshot",
                &args,
                Reach::Session(&session),
                ScreenshotAccess::Enabled
            ),
            Decision::Allow {
                op: Op::Screenshot,
                tab: Some(tab("t1")),
                cursor: None,
            }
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
                decide("listTabs", &json!({}), Reach::Session(&session), access),
                Decision::Allow { .. }
            ));
            assert!(matches!(
                decide(
                    "readPage",
                    &json!({"tabRef": "t1"}),
                    Reach::Session(&session),
                    access
                ),
                Decision::Allow { .. }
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
}
