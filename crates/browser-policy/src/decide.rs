use serde_json::{json, Value};
use speedwave_browser_protocol::{ErrorCode, Op, ReadPageOutput, TabInfo, TabRef};

use crate::catalogue::Tool;
use crate::session::Session;
use crate::teaching::{build_teaching_message, TeachingMessage, ADD_TAB_HINT};

/// Most characters of page text one `readPage` returns.
pub const READ_PAGE_MAX_CHARS: usize = 48_000;

const NOT_CONNECTED_HINT: &str = "Chrome is not connected to Speedwave. Ask the user to open Chrome with the Speedwave extension and connect it in the Speedwave panel, then call the tool again.";
const TIMEOUT_HINT: &str = "The browser did not answer in time. Call the tool again; when it fails again, ask the user to check the Speedwave panel in Chrome.";
const RETRY_HINT: &str = "The browser could not complete the call. Call the tool again; when it fails again, ask the user to check the Speedwave panel in Chrome.";

/// Outcome of the access decision for one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Send `op` to the extension.
    Allow {
        /// Tool called.
        tool: Tool,
        /// Operation to send.
        op: Op,
        /// Target tab of the operation.
        tab: Option<TabRef>,
    },
    /// Refuse the call.
    Deny(Denial),
}

/// A refused call: the code for logs and the teaching text for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    /// Error code.
    pub code: ErrorCode,
    /// Teaching text.
    pub message: String,
}

/// Decides one `tools/call` of `tool` with `args` against the browser link and the session of the project.
pub fn decide(tool: &str, args: &Value, connected: bool, session: Option<&Session>) -> Decision {
    let Some(tool) = Tool::from_name(tool) else {
        return deny(
            ErrorCode::UnknownOp,
            &TeachingMessage {
                param_name: None,
                received: None,
                correct_value_tool: None,
                next_step: "The browser service has the tools listTabs and readPage.",
            },
        );
    };
    let tab_text = match tool {
        Tool::ListTabs => None,
        Tool::ReadPage => {
            let received = args.get("tabRef");
            let Some(text) = received.and_then(Value::as_str) else {
                return deny(
                    ErrorCode::TabNotInSession,
                    &TeachingMessage {
                        param_name: Some("tabRef"),
                        received,
                        correct_value_tool: Some("listTabs"),
                        next_step: "Call readPage with the tabRef of a tab listTabs returns.",
                    },
                );
            };
            Some(text)
        }
    };
    if !connected {
        return Decision::Deny(failure(ErrorCode::BrowserNotConnected));
    }
    match tool {
        Tool::ListTabs => match session {
            Some(_) => Decision::Allow {
                tool,
                op: tool.op(),
                tab: None,
            },
            None => add_tab_denial(ErrorCode::NoSession),
        },
        Tool::ReadPage => {
            let held = tab_text
                .and_then(|text| TabRef::new(text).ok())
                .filter(|tab| session.is_some_and(|s| s.tab(tab).is_some()));
            match held {
                Some(tab) => Decision::Allow {
                    tool,
                    op: tool.op(),
                    tab: Some(tab),
                },
                None => add_tab_denial(ErrorCode::TabNotInSession),
            }
        }
    }
}

/// `structuredContent` of `listTabs`: the reported tabs the session holds.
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

/// `structuredContent` of `readPage`, with the text cut at [`READ_PAGE_MAX_CHARS`].
pub fn read_page_output(page: &ReadPageOutput) -> Value {
    let text: String = page.text.chars().take(READ_PAGE_MAX_CHARS).collect();
    json!({
        "tabRef": page.tab.as_str(),
        "origin": page.origin.as_str(),
        "text": text,
        "cursor": null,
    })
}

/// The denial of an allowed call that failed in the browser or on the way to it.
pub fn failure(code: ErrorCode) -> Denial {
    let next_step = match code {
        ErrorCode::BrowserNotConnected | ErrorCode::BrowserNotPaired => NOT_CONNECTED_HINT,
        ErrorCode::NoSession
        | ErrorCode::TabNotInSession
        | ErrorCode::TabUnavailable
        | ErrorCode::DebuggerDetached => ADD_TAB_HINT,
        ErrorCode::Timeout => TIMEOUT_HINT,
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
    use speedwave_browser_protocol::{Origin, SessionId};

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
        let d = denial(decide("listTabs", &json!({}), true, None));
        assert_eq!(d.code, ErrorCode::NoSession);
        assert_eq!(d.message, ADD_TAB_HINT);
        assert_eq!(
            decide("listTabs", &json!({}), true, Some(&session_with(&[]))),
            Decision::Allow {
                tool: Tool::ListTabs,
                op: Op::ListTabs,
                tab: None
            }
        );
    }

    #[test]
    fn read_page_allows_only_a_tab_the_session_holds() {
        let session = session_with(&["t1"]);
        assert_eq!(
            decide("readPage", &json!({"tabRef": "t1"}), true, Some(&session)),
            Decision::Allow {
                tool: Tool::ReadPage,
                op: Op::ReadPage,
                tab: Some(tab("t1"))
            }
        );
    }

    #[test]
    fn an_unknown_tab_an_outside_tab_and_no_session_look_the_same() {
        let session = session_with(&["t1"]);
        let outside = denial(decide(
            "readPage",
            &json!({"tabRef": "t2"}),
            true,
            Some(&session),
        ));
        let malformed = denial(decide(
            "readPage",
            &json!({"tabRef": "t.2"}),
            true,
            Some(&session),
        ));
        let no_session = denial(decide("readPage", &json!({"tabRef": "t1"}), true, None));
        for d in [&outside, &malformed, &no_session] {
            assert_eq!(d.code, ErrorCode::TabNotInSession);
            assert_eq!(d.message, ADD_TAB_HINT);
        }
    }

    #[test]
    fn a_missing_tab_ref_teaches_where_one_comes_from() {
        let d = denial(decide(
            "readPage",
            &json!({}),
            true,
            Some(&session_with(&["t1"])),
        ));
        assert_eq!(d.code, ErrorCode::TabNotInSession);
        assert_eq!(
            d.message,
            "Invalid tabRef. Get a valid value from listTabs. Call readPage with the tabRef of a tab listTabs returns."
        );
        let d = denial(decide("readPage", &json!({"tabRef": 7}), false, None));
        assert!(d.message.starts_with("Invalid tabRef (received: 7)."));
        let d = denial(decide("readPage", &Value::Null, false, None));
        assert!(d.message.starts_with("Invalid tabRef."));
    }

    #[test]
    fn an_unknown_tool_is_unknown_op() {
        let d = denial(decide(
            "clickElement",
            &json!({}),
            false,
            Some(&session_with(&["t1"])),
        ));
        assert_eq!(d.code, ErrorCode::UnknownOp);
    }

    #[test]
    fn a_valid_call_without_a_browser_is_not_connected() {
        let session = session_with(&["t1"]);
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            ("readPage", json!({"tabRef": "t9"})),
        ] {
            let d = denial(decide(tool, &args, false, Some(&session)));
            assert_eq!(d, failure(ErrorCode::BrowserNotConnected), "{tool} {args}");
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
        assert_eq!(failure(ErrorCode::CaptureFailed).message, RETRY_HINT);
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
    fn read_output_cuts_the_text_on_characters() {
        let page = ReadPageOutput {
            tab: tab("t1"),
            origin: origin(),
            text: "ż".repeat(READ_PAGE_MAX_CHARS + 10),
        };
        let out = read_page_output(&page);
        assert_eq!(
            out["text"].as_str().map(|t| t.chars().count()),
            Some(READ_PAGE_MAX_CHARS)
        );
        assert_eq!(out["cursor"], Value::Null);
        assert_eq!(out["tabRef"], "t1");
        let short = ReadPageOutput {
            text: String::new(),
            ..page
        };
        assert_eq!(read_page_output(&short)["text"], "");
    }
}
