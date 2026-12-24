use std::sync::LazyLock;

use serde_json::{json, Value};
use speedwave_browser_protocol::{
    ActionArgs, ActionEffect, ActionOutput, Chord, ClickArgs, ClickPointArgs, ControlState,
    DialogRespondArgs, EmptyBody, ErrorCode, HistoryStep, HoverArgs, Inconsistency, Key, Level,
    LinkRef, Modifier, MouseButton, NavigateArgs, Op, OpCallBody, OpOutput, PageUrl,
    PressChordArgs, PressKeyArgs, ReadPageOutput, ScrollDirection, SelectArgs, TabInfo, TabOutput,
    TabRef, TypeArgs, TypeFocusArgs, UserStep, WaitArgs, MAX_CHORD_REPEAT, MAX_UPLOAD_FILES,
};

use speedwave_browser_protocol::SitesMode;

use crate::catalogue::{Tool, CONSENT_PENDING_HINT};
use crate::policy::{is_start_address, ProjectPolicy, UrlTarget};
use crate::session::Session;
use crate::settings::BrowserLevel;
use crate::teaching::{build_teaching_message, TeachingMessage, ADD_TAB_HINT};
use crate::untrusted::{wrap, ContentNonce};
use crate::upload::ProjectFile;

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
const SCREENSHOT_OUTDATED_HINT: &str = "The region or coordinate is not inside the last screenshot of the tab, or the tab has no current screenshot: the page scrolled, resized, zoomed or loaded again, or an action or the agent's own scroll ran since it was taken. Take a new screenshot and use pixels of the new image. A page the user zoomed in with a pinch or a touchpad gesture takes no screenshot and acts at no point: ask the user to zoom it back out, then take a new screenshot.";
const SCREENSHOT_BROWSER_POLICY_HINT: &str = "A policy of this Chrome, set by the organization (screenshots turned off or a data loss prevention rule), blocks screenshots of this tab. Read the page with readPage; screenshots are not available in this browser.";
const TAB_NOT_VISIBLE_HINT: &str = "The tab is not visible. Ask the user to bring the tab to the front in a window that is not minimised, then call screenshot again.";
const LINK_HINT: &str =
    "Pass the part after # of a link in the readPage text of the tab, such as e12.";
const FRAME_LINK_HINT: &str = "Links inside embedded frames cannot be followed. Use a link of the page itself, or ask the user to open the frame's page in a tab.";
const NAVIGATE_TARGET_HINT: &str =
    "Call navigate with exactly one of linkRef (a link from readPage) or url.";
const URL_HINT: &str = "Pass a full http or https address without spaces.";
const DIRECTION_HINT: &str = "Call scroll with direction up or down.";
const URL_NOT_FROM_PAGE_HINT: &str = "Open pages by following a link: pass the linkRef of a link from readPage. A url is accepted only as the start address of a site on this project's allowlist, or on a site where the user allowed the agent to build addresses in Speedwave Desktop.";
const BUILT_URL_PII_HINT: &str = "This project has a PII policy, so an address the agent builds needs the user's consent, which only the Browse and act level asks for. Pass the linkRef of a link from readPage, or ask the user to choose Browse and act in the project's browser settings in Speedwave Desktop.";
const ORIGIN_NOT_ALLOWED_HINT: &str = "This site is not on the project's site list, and the user cannot approve it in Chrome: Speedwave asks only about a site that can be added to the list (not an IP address, for example), and not when the step is the user's. Do not open the site or act on it; ask the user to do this step themselves.";
const ORIGIN_NOT_LISTED_HINT: &str = "This site is not on the project's site list, and the project is in list mode, so the agent cannot open it. Ask the user to add the site in the project's browser settings in Speedwave Desktop, or to switch the project to \"Ask about new sites\" there, which lets you ask the user for new sites in Chrome; then call the tool again.";
const ORIGIN_DENIED_FIXED_HINT: &str = "Speedwave never opens this kind of site (browser settings, extension stores, password managers, account and sign-in pages, the Google Workspace admin console). Ask the user to open it themselves.";
const CONSENT_DENIED_HINT: &str = "The user declined this site in the Speedwave panel in Chrome. Do not open it or read a tab on it again in this session; close such a tab if you opened it, or move it with navigate and a url.";
const STALE_REF_HINT: &str = "The link is not on the page the tab shows now. Call readPage again and use a linkRef from the new text.";
const NAV_BLOCKED_HINT: &str = "The site answered with a file download, which Speedwave blocks. Ask the user to download the file themselves.";
const NAVIGATION_FAILED_HINT: &str =
    "The page did not load. Check the link, or ask the user to look at the tab.";
const BROWSE_DISABLED_HINT: &str = "This project lets the agent only read the tabs the user adds. Ask the user to choose Browse in the project's browser settings in Speedwave Desktop.";
const READ_ONLY_HINT: &str = "Read-only mode lets the agent only read the tabs the user adds. Ask the user to open the page and add the tab in the Speedwave panel in Chrome.";
const TAB_NOT_OPENED_BY_AGENT_HINT: &str =
    "closeTab closes only tabs the agent opened with openTab. Ask the user to close this tab.";
const ACTION_UNCONFIRMED_HINT: &str = "The action was sent to the page, but its result could not be confirmed, so it may have run. Call readPage to see the page before you repeat it.";
const ACTION_FAILED_HINT: &str = "The action failed on the page, and the tab is still open. Call readPage to see the page and try the action again, or ask the user.";
const ACT_DISABLED_HINT: &str = "This project does not let the agent act on pages. Ask the user to choose Browse and act in the project's browser settings in Speedwave Desktop.";
const UPDATE_EXTENSION_HINT: &str = "The Speedwave extension in Chrome is too old to let the agent act. Ask the user to update the Speedwave extension, then call the tool again.";
const SENSITIVE_PAGES_UPDATE_HINT: &str = "This project lists sensitive pages, and the Speedwave extension in Chrome is too old to keep the agent off them, so Speedwave reads no page in this browser. Ask the user to update the Speedwave extension.";
const USER_DENIED_HINT: &str = "The user refused this action in the Speedwave panel in Chrome. Do not repeat it; ask the user how to continue.";
const CONSENT_EXPIRED_HINT: &str =
    "The user did not answer in time. Ask the user whether to try again, then call the tool again.";
const CANCELLED_HINT: &str = "The action was dropped before it ran: another action on the tab, a change of the project's browser level or a Stop came first. Read the page again before you act.";
const NOT_PREPARED_HINT: &str = "The browser no longer holds this prepared action: another action on the tab, a Stop or a restart of the Speedwave extension dropped it, so nothing was done. Call readPage again and repeat the action with a ref from the new text.";
const PREPARE_EXPIRED_HINT: &str = "The prepared action expired before it ran, for example while it waited for the user's approval, so nothing was done. Call readPage again and repeat the action.";
const TARGET_CHANGED_HINT: &str = "The element changed after the preparation (it moved, was replaced or its label or form changed), so the action was stopped. Call readPage again and repeat the action with a ref from the new text. For a coordinate, typing without ref or a key chord, the element under the point or the focused element changed: take a new screenshot, click the cell again and repeat the action.";
const TARGET_OBSCURED_HINT: &str = "Another element, such as an overlay, a banner or a cookie notice, lies over the target at the click point, so nothing was clicked. Close it or scroll past it, call readPage, then try the action again.";
const NOT_ACTIONABLE_HINT: &str = "The element cannot take this action: it is hidden, disabled, covered or of another kind. For pressKey without ref it means no element has the focus, or a frame of the page changed while the focus was checked: call pressKey again with the ref of the field. For type without ref or a key chord it means not exactly one element has the focus, or the focus is outside a site that works from screenshots: click the cell or field first. For a coordinate it means the point lies on a part the screenshot paints black (a form field, an embedded frame or object) or outside a site that works from screenshots: call readPage and use the element's ref there, or take a new screenshot when the page changed since the last one and pick a point on the new image. Otherwise call readPage again and pick another element, or ask the user.";
const DIALOG_OPEN_HINT: &str = "The page shows a dialog. Answer it with dialogRespond first.";
const ACTION_BLOCKED_HINT: &str =
    "Speedwave does not let the agent take this action. Ask the user to do it.";
const FRAME_OUT_OF_SCOPE_HINT: &str = "The element is in a frame of a site this project does not allow. Ask the user to add that site in Speedwave Desktop, or to take the step.";
const ELEMENT_HINT: &str =
    "Pass the part after # of an element in the readPage text of the tab, such as e31.";
const HISTORY_HINT: &str = "Call navigate with history back, forward or reload.";
const BUTTON_HINT: &str = "Call click with button left or right.";
const CLICK_COUNT_HINT: &str = "Call click with clickCount 1 or 2.";
const TEXT_HINT: &str = "Pass the text to type, at most 65536 characters. An empty text is accepted only with replace: true, which clears the field.";
const REPLACE_HINT: &str = "Pass replace as true to replace the field's whole value, or leave it out to insert at the cursor.";
const VALUES_HINT: &str = "Pass values, a list of the option texts to choose.";
const KEY_HINT: &str = "Pass one of ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Escape, PageUp, PageDown, Home, End, Enter, Backspace, Delete, or, on a site that works from screenshots, one of the chords the pressKey description lists, such as Tab or Ctrl+B. Type letters and digits with the type tool; copy, cut, paste and other shortcuts are not available.";
const WAIT_HINT: &str = "Call wait with exactly one of text (the text to wait for), navigation: true, or ms from 1 to 60000.";
const DIALOG_HINT: &str =
    "Call dialogRespond with accept true or false; promptText, a string, only with accept: true.";
const FILES_HINT: &str = "Pass files, a list of 1 to 10 paths relative to the project directory.";
const CLICK_TARGET_HINT: &str = "Call click with exactly one of ref (the part after # of an element in readPage text) or coordinate (a point of the last screenshot of the tab).";
const COORDINATE_HINT: &str =
    "Pass coordinate as [x, y], whole pixels of the last screenshot of the tab.";
const POINT_BUTTON_HINT: &str =
    "A click at a coordinate takes only the left button: leave button out.";
const MODIFIERS_HINT: &str = "Pass modifiers [\"shift\"] with a coordinate to hold Shift, or leave modifiers out. No other key can be held, and a click on a ref takes no modifiers.";
const FOCUS_REPLACE_HINT: &str = "Without ref the text goes to the focused element and cannot replace its value: leave replace out, or pass the ref of the field.";
const CHORD_REF_HINT: &str = "A chord goes to the focused element: leave ref out.";
static REPEAT_HINT: LazyLock<String> = LazyLock::new(|| {
    format!("Pass repeat from 1 to {MAX_CHORD_REPEAT}, only with a chord such as Tab or Ctrl+B.")
});
const COMMANDS_HINT: &str = "Editing commands are not available: leave commands out.";
const REGION_HINT: &str = "Pass region as [x0, y0, x1, y1], whole pixels of the last screenshot of the tab, with x1 greater than x0 and y1 greater than y0.";
const SCREENSHOTS_OFF_HINT: &str = "A coordinate, typing without ref and key chords work only on a site where the user turned on Work from screenshots in Speedwave Desktop, at the Browse and act level with screenshots on. Use a ref from readPage, or ask the user to turn on Work from screenshots for the site in the project's browser settings in Speedwave Desktop.";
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
    /// Prepare the action in the extension.
    Act(ActCall),
    /// Refuse the call.
    Deny(Denial),
}

/// An action the call asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActCall {
    /// Tool.
    pub tool: Tool,
    /// Tab.
    pub tab: TabRef,
    /// The action.
    pub action: PlannedAction,
}

/// A planned action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedAction {
    /// The action as it is prepared.
    Ready(ActionArgs),
    /// An upload of project files.
    Upload {
        /// The file field.
        element: LinkRef,
        /// The files the agent named.
        files: Vec<ProjectFile>,
    },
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
    /// The extension announced `level.act`.
    pub act_capable: bool,
    /// The extension announced that it works from screenshots.
    pub screenshots_capable: bool,
}

enum Call {
    Op(OpCallBody),
    Act(TabRef, PlannedAction),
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
    let mut call = match arguments(tool, args) {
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
    if let Err(denial) = level_check(tool, &call, access) {
        return Decision::Deny(denial);
    }
    if let Err(denial) = screenshot_check(&call, access) {
        return Decision::Deny(denial);
    }
    let reads = matches!(tool, Tool::ReadPage | Tool::Screenshot);
    if reads && !access.act_capable && !access.policy.sensitive_pages().is_empty() {
        return Decision::Deny(sensitive_pages_unchecked());
    }
    let acts = access.policy.level() == BrowserLevel::Act && access.act_capable;
    let mut asks_in_chrome = false;
    if let Some(url) = call_url(&call) {
        let shown = matches!(reach, Reach::Session(session) if session.shows_address(url));
        match access.policy.url_target(url) {
            Ok(UrlTarget::Listed) => {
                let pii_policy_active = access.screenshot == ScreenshotAccess::BlockedByPiiPolicy;
                if pii_policy_active && !acts && !is_start_address(url) {
                    return deny(
                        ErrorCode::UrlNotFromPage,
                        &TeachingMessage {
                            param_name: None,
                            received: None,
                            correct_value_tool: None,
                            next_step: BUILT_URL_PII_HINT,
                        },
                    );
                }
            }
            Ok(UrlTarget::NewSite) if !access.act_capable => {
                return Decision::Deny(failure(ErrorCode::UpdateExtension))
            }
            Ok(UrlTarget::NewSite) => asks_in_chrome = true,
            Err(ErrorCode::UrlNotFromPage) if shown => asks_in_chrome = true,
            Err(code) => return Decision::Deny(refusal_in(code, access.policy)),
        }
    }
    if let Call::Op(body) = &mut call {
        body.new_site = asks_in_chrome;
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
    let tab = match &call {
        Call::Op(body) => body.tab.as_ref(),
        Call::Act(tab, _) => Some(tab),
    };
    let held = match (tool, tab) {
        (Tool::ListTabs, _) => None,
        (_, Some(tab)) if session.tab(tab).is_some() => session.tab(tab),
        _ => return add_tab_denial(ErrorCode::TabNotInSession),
    };
    if tool == Tool::CloseTab && !acts && !held.is_some_and(|t| t.opened_by_agent) {
        return Decision::Deny(failure(ErrorCode::TabNotOpenedByAgent));
    }
    match call {
        Call::Act(tab, action) => Decision::Act(ActCall { tool, tab, action }),
        Call::Op(body) if acts && !asks_in_chrome => match (tool, body.tab.clone()) {
            (Tool::Navigate, Some(tab)) => Decision::Act(ActCall {
                tool,
                tab,
                action: PlannedAction::Ready(ActionArgs::Navigate(NavigateArgs {
                    url: body.url,
                    link: body.link,
                    history: None,
                })),
            }),
            (Tool::CloseTab, Some(tab)) => Decision::Act(ActCall {
                tool,
                tab,
                action: PlannedAction::Ready(ActionArgs::CloseTab(EmptyBody {})),
            }),
            _ => Decision::Allow(body),
        },
        Call::Op(body) => Decision::Allow(body),
    }
}

/// The denial of an action that waits for the person's answer.
pub fn action_pending() -> Denial {
    failure(ErrorCode::ConsentPending)
}

/// The denial of a committed action whose result did not arrive.
pub fn action_unconfirmed() -> Denial {
    Denial {
        code: ErrorCode::Timeout,
        message: build_teaching_message(&TeachingMessage {
            param_name: None,
            received: None,
            correct_value_tool: None,
            next_step: ACTION_UNCONFIRMED_HINT,
        }),
    }
}

/// The denial of a step the person takes.
pub fn user_step_denial(step: UserStep) -> Denial {
    step_denial(&step_reason(step))
}

/// The denial of a step the person takes because of a field on the page.
pub fn field_step_denial(step: UserStep, field: &str, nonce: &ContentNonce) -> Denial {
    let looks_like = match step {
        UserStep::Password => Some("a password"),
        UserStep::OneTimeCode => Some("a one-time code"),
        UserStep::Payment => Some("a payment card field"),
        _ => None,
    };
    match looks_like {
        Some(what) => step_denial(&format!(
            "the page has a field that looks like {what}, named {}",
            wrap(field, nonce)
        )),
        None => user_step_denial(step),
    }
}

fn step_reason(step: UserStep) -> String {
    let what = match step {
        UserStep::Password | UserStep::OneTimeCode => "signing in",
        UserStep::Payment => "a payment",
        UserStep::Captcha => "a CAPTCHA",
        UserStep::Grant => "granting access or creating a token, key or invitation",
        UserStep::ShowPassword => "showing a password",
        UserStep::CredentialPage => "an action on a page with credentials",
        UserStep::SensitivePage => "an action on a page the project marks as sensitive",
    };
    what.to_owned()
}

fn step_denial(what: &str) -> Denial {
    let next_step = format!(
        "This step is the user's: {what}. Ask the user to do it in the tab, then read the page again and continue."
    );
    Denial {
        code: ErrorCode::UserStep,
        message: build_teaching_message(&TeachingMessage {
            param_name: None,
            received: None,
            correct_value_tool: None,
            next_step: &next_step,
        }),
    }
}

fn level_check(tool: Tool, call: &Call, access: Access<'_>) -> Result<(), Denial> {
    let level = access.policy.level();
    let off = |code| {
        failure(if access.policy.read_only() {
            ErrorCode::ReadOnly
        } else {
            code
        })
    };
    let history = matches!(
        call,
        Call::Act(_, PlannedAction::Ready(ActionArgs::Navigate(_)))
    );
    if tool.level() == Level::Browse && level < BrowserLevel::Browse {
        return Err(off(ErrorCode::BrowseDisabled));
    }
    if tool.level() == Level::Act || history {
        if level < BrowserLevel::Act {
            return Err(off(ErrorCode::ActDisabled));
        }
        if !access.act_capable {
            return Err(failure(ErrorCode::UpdateExtension));
        }
    }
    Ok(())
}

fn screenshot_check(call: &Call, access: Access<'_>) -> Result<(), Denial> {
    let (screen, needs_site) = match call {
        Call::Act(_, PlannedAction::Ready(action)) => (action.works_from_screenshot(), true),
        Call::Act(..) => (false, false),
        Call::Op(body) => (
            body.coordinate.is_some() || body.region.is_some(),
            body.coordinate.is_some(),
        ),
    };
    let mut verdict = Ok(());
    if screen && needs_site && !access.policy.works_from_screenshots() {
        verdict = Err(teaching(
            ErrorCode::ActionBlockedByPolicy,
            SCREENSHOTS_OFF_HINT,
        ));
    } else if screen && !access.screenshots_capable {
        verdict = Err(failure(ErrorCode::UpdateExtension));
    }
    verdict
}

fn sensitive_pages_unchecked() -> Denial {
    Denial {
        code: ErrorCode::UpdateExtension,
        message: build_teaching_message(&TeachingMessage {
            param_name: None,
            received: None,
            correct_value_tool: None,
            next_step: SENSITIVE_PAGES_UPDATE_HINT,
        }),
    }
}

fn call_url(call: &Call) -> Option<&PageUrl> {
    match call {
        Call::Op(body) => body.url.as_ref(),
        Call::Act(_, PlannedAction::Ready(ActionArgs::Navigate(args))) => args.url.as_ref(),
        Call::Act(..) => None,
    }
}

fn arguments(tool: Tool, args: &Value) -> Result<Call, Decision> {
    let mut call = OpCallBody {
        op: Op::ListTabs,
        tab: None,
        cursor: None,
        link: None,
        url: None,
        direction: None,
        new_site: false,
        coordinate: None,
        region: None,
    };
    if tool == Tool::ListTabs {
        return Ok(Call::Op(call));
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
    let tab = TabRef::new(text).ok();
    let Some(op) = tool.op() else {
        let Some(tab) = tab else {
            return Err(add_tab_denial(ErrorCode::TabNotInSession));
        };
        return act_arguments(tool, args).map(|action| Call::Act(tab, action));
    };
    call.op = op;
    call.tab = tab;
    match tool {
        Tool::ReadPage => {
            if let Some(received) = given(args, "cursor") {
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
        Tool::Navigate => match (
            given(args, "linkRef"),
            given(args, "url"),
            given(args, "history"),
        ) {
            (Some(link), None, None) => call.link = Some(link_ref("linkRef", link)?),
            (None, Some(url), None) => call.url = Some(page_url(url)?),
            (None, None, Some(step)) => {
                let history = step
                    .as_str()
                    .and_then(HistoryStep::from_wire)
                    .ok_or_else(|| invalid("history", step, None, HISTORY_HINT))?;
                let Some(tab) = call.tab else {
                    return Err(add_tab_denial(ErrorCode::TabNotInSession));
                };
                return Ok(Call::Act(
                    tab,
                    PlannedAction::Ready(ActionArgs::Navigate(NavigateArgs {
                        url: None,
                        link: None,
                        history: Some(history),
                    })),
                ));
            }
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
            let link = given(args, "linkRef").ok_or_else(|| missing("linkRef", LINK_HINT))?;
            call.link = Some(link_ref("linkRef", link)?);
        }
        Tool::Scroll => {
            let direction =
                given(args, "direction").ok_or_else(|| missing("direction", DIRECTION_HINT))?;
            call.direction = Some(
                direction
                    .as_str()
                    .and_then(ScrollDirection::from_wire)
                    .ok_or_else(|| invalid("direction", direction, None, DIRECTION_HINT))?,
            );
            call.coordinate = given(args, "coordinate").map(screen_point).transpose()?;
        }
        Tool::Screenshot => {
            call.region = given(args, "region").map(screen_region).transpose()?;
        }
        _ => {}
    }
    Ok(Call::Op(call))
}

fn act_arguments(tool: Tool, args: &Value) -> Result<PlannedAction, Decision> {
    if let Some(received) = given(args, "commands") {
        return Err(invalid("commands", received, None, COMMANDS_HINT));
    }
    let point = tool == Tool::Click && given(args, "coordinate").is_some();
    if let Some(received) = given(args, "modifiers").filter(|_| !point) {
        return Err(invalid("modifiers", received, None, MODIFIERS_HINT));
    }
    let element = || -> Result<LinkRef, Decision> {
        let received = given(args, "ref").ok_or_else(|| missing("ref", ELEMENT_HINT))?;
        link_ref("ref", received)
    };
    let action = match tool {
        Tool::Click if given(args, "coordinate").is_some() || given(args, "ref").is_none() => {
            click_point(args)?
        }
        Tool::Click => {
            let button = match given(args, "button") {
                None => MouseButton::Left,
                Some(received) => received
                    .as_str()
                    .and_then(MouseButton::from_wire)
                    .ok_or_else(|| invalid("button", received, None, BUTTON_HINT))?,
            };
            let click_count = match given(args, "clickCount") {
                None => 1,
                Some(received) => received
                    .as_u64()
                    .filter(|n| (1..=2).contains(n))
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| invalid("clickCount", received, None, CLICK_COUNT_HINT))?,
            };
            ActionArgs::Click(ClickArgs {
                element: element()?,
                button,
                click_count,
            })
        }
        Tool::Type if given(args, "ref").is_none() => type_focus(args)?,
        Tool::Type => {
            let replace = match given(args, "replace") {
                None => false,
                Some(received) => received
                    .as_bool()
                    .ok_or_else(|| invalid("replace", received, None, REPLACE_HINT))?,
            };
            let element = element()?;
            let received = given(args, "text").ok_or_else(|| missing("text", TEXT_HINT))?;
            let text = received
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| invalid("text", received, None, TEXT_HINT))?;
            ActionArgs::Type(TypeArgs {
                element,
                text,
                replace,
            })
        }
        Tool::Select => {
            let received = given(args, "values").ok_or_else(|| missing("values", VALUES_HINT))?;
            let values: Option<Vec<String>> = received
                .as_array()
                .filter(|values| !values.is_empty())
                .map(|values| {
                    values
                        .iter()
                        .map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .and_then(|values: Option<Vec<String>>| values);
            ActionArgs::Select(SelectArgs {
                element: element()?,
                values: values.ok_or_else(|| invalid("values", received, None, VALUES_HINT))?,
            })
        }
        Tool::PressKey => {
            let received = given(args, "key").ok_or_else(|| missing("key", KEY_HINT))?;
            match received.as_str().and_then(Chord::from_wire) {
                Some(chord) => press_chord(args, chord)?,
                None => press_key(args, received)?,
            }
        }
        Tool::Hover => ActionArgs::Hover(HoverArgs {
            element: element()?,
        }),
        Tool::Wait => {
            let ms = match given(args, "ms") {
                None => None,
                Some(received) => Some(
                    received
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| invalid("ms", received, None, WAIT_HINT))?,
                ),
            };
            let text = match given(args, "text") {
                None => None,
                Some(received) => Some(
                    received
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| invalid("text", received, None, WAIT_HINT))?,
                ),
            };
            let navigation = match given(args, "navigation") {
                None => None,
                Some(received) => Some(
                    received
                        .as_bool()
                        .filter(|on| *on)
                        .ok_or_else(|| invalid("navigation", received, None, WAIT_HINT))?,
                ),
            };
            ActionArgs::Wait(WaitArgs {
                ms,
                text,
                navigation,
            })
        }
        Tool::DialogRespond => {
            let received = given(args, "accept").ok_or_else(|| missing("accept", DIALOG_HINT))?;
            let accept = received
                .as_bool()
                .ok_or_else(|| invalid("accept", received, None, DIALOG_HINT))?;
            let prompt_text = match given(args, "promptText") {
                None => None,
                Some(received) => Some(
                    received
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| invalid("promptText", received, None, DIALOG_HINT))?,
                ),
            };
            ActionArgs::DialogRespond(DialogRespondArgs {
                accept,
                prompt_text,
            })
        }
        Tool::Upload => {
            let element = element()?;
            let received = given(args, "files").ok_or_else(|| missing("files", FILES_HINT))?;
            let texts = received
                .as_array()
                .filter(|files| (1..=MAX_UPLOAD_FILES).contains(&files.len()))
                .ok_or_else(|| invalid("files", received, None, FILES_HINT))?;
            let mut files = Vec::new();
            for text in texts {
                let path = text
                    .as_str()
                    .ok_or_else(|| invalid("files", text, None, FILES_HINT))?;
                files.push(
                    ProjectFile::new(path)
                        .map_err(|refusal| Decision::Deny(refusal.denial(path)))?,
                );
            }
            return Ok(PlannedAction::Upload { element, files });
        }
        _ => return Err(Decision::Deny(failure(ErrorCode::Internal))),
    };
    let hint = match tool {
        Tool::Wait => WAIT_HINT,
        Tool::DialogRespond => DIALOG_HINT,
        Tool::Select => VALUES_HINT,
        Tool::PressKey => REPEAT_HINT.as_str(),
        Tool::Click => CLICK_COUNT_HINT,
        _ => TEXT_HINT,
    };
    match action.inconsistency() {
        None => Ok(PlannedAction::Ready(action)),
        Some(Inconsistency::Field(field)) => {
            let param = match field {
                "click_count" => "clickCount",
                "prompt_text" => "promptText",
                other => other,
            };
            Err(invalid(
                param,
                given(args, param).unwrap_or(args),
                None,
                hint,
            ))
        }
        Some(Inconsistency::Combination) => Err(invalid("arguments", args, None, hint)),
    }
}

fn click_point(args: &Value) -> Result<ActionArgs, Decision> {
    let Some(received) = given(args, "coordinate") else {
        return Err(missing("ref", CLICK_TARGET_HINT));
    };
    if given(args, "ref").is_some() {
        return Err(invalid("coordinate", received, None, CLICK_TARGET_HINT));
    }
    if let Some(button) = given(args, "button").filter(|b| b.as_str() != Some("left")) {
        return Err(invalid("button", button, None, POINT_BUTTON_HINT));
    }
    let coordinate = screen_point(received)?;
    let click_count = match given(args, "clickCount") {
        None => 1,
        Some(received) => received
            .as_u64()
            .filter(|n| (1..=2).contains(n))
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| invalid("clickCount", received, None, CLICK_COUNT_HINT))?,
    };
    let modifiers = match given(args, "modifiers") {
        None => Vec::new(),
        Some(received) => modifiers(received)?,
    };
    Ok(ActionArgs::ClickPoint(ClickPointArgs {
        coordinate,
        click_count,
        modifiers,
    }))
}

fn modifiers(received: &Value) -> Result<Vec<Modifier>, Decision> {
    let list: Option<Vec<Modifier>> = received.as_array().and_then(|items| {
        items
            .iter()
            .map(|item| item.as_str().and_then(Modifier::from_wire))
            .collect()
    });
    list.filter(|list| list.len() <= 1)
        .ok_or_else(|| invalid("modifiers", received, None, MODIFIERS_HINT))
}

fn type_focus(args: &Value) -> Result<ActionArgs, Decision> {
    if let Some(received) = given(args, "replace").filter(|r| r.as_bool() != Some(false)) {
        return Err(invalid("replace", received, None, FOCUS_REPLACE_HINT));
    }
    let received = given(args, "text").ok_or_else(|| missing("text", TEXT_HINT))?;
    let text = received
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| invalid("text", received, None, TEXT_HINT))?;
    Ok(ActionArgs::TypeFocus(TypeFocusArgs { text }))
}

fn press_chord(args: &Value, chord: Chord) -> Result<ActionArgs, Decision> {
    if let Some(received) = given(args, "ref") {
        return Err(invalid("ref", received, None, CHORD_REF_HINT));
    }
    let repeat = match given(args, "repeat") {
        None => 1,
        Some(received) => received
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| invalid("repeat", received, None, &REPEAT_HINT))?,
    };
    Ok(ActionArgs::PressChord(PressChordArgs {
        key: chord,
        repeat,
    }))
}

fn press_key(args: &Value, received: &Value) -> Result<ActionArgs, Decision> {
    if let Some(repeat) = given(args, "repeat") {
        return Err(invalid("repeat", repeat, None, &REPEAT_HINT));
    }
    let key = received
        .as_str()
        .and_then(Key::from_wire)
        .ok_or_else(|| invalid("key", received, None, KEY_HINT))?;
    let element = given(args, "ref")
        .map(|received| link_ref("ref", received))
        .transpose()?;
    Ok(ActionArgs::PressKey(PressKeyArgs { key, element }))
}

fn given<'a>(args: &'a Value, name: &str) -> Option<&'a Value> {
    args.get(name).filter(|v| !v.is_null())
}

fn screen_point(received: &Value) -> Result<[u16; 2], Decision> {
    screen_numbers(received).ok_or_else(|| invalid("coordinate", received, None, COORDINATE_HINT))
}

fn screen_region(received: &Value) -> Result<[u16; 4], Decision> {
    screen_numbers(received)
        .filter(|[x0, y0, x1, y1]: &[u16; 4]| x1 > x0 && y1 > y0)
        .ok_or_else(|| invalid("region", received, None, REGION_HINT))
}

fn screen_numbers<const N: usize>(received: &Value) -> Option<[u16; N]> {
    let numbers: Option<Vec<u16>> = received
        .as_array()?
        .iter()
        .map(|n| n.as_u64().and_then(|n| u16::try_from(n).ok()))
        .collect();
    numbers?.try_into().ok()
}

fn link_ref(param: &str, received: &Value) -> Result<LinkRef, Decision> {
    let text = received.as_str().unwrap_or_default();
    let bare = text.strip_prefix('#').unwrap_or(text);
    if is_frame_link(bare) {
        return Err(invalid(param, received, None, FRAME_LINK_HINT));
    }
    let hint = if param == "ref" {
        ELEMENT_HINT
    } else {
        LINK_HINT
    };
    LinkRef::new(bare).map_err(|_| invalid(param, received, Some("readPage"), hint))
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
pub fn list_tabs_output(tabs: &[TabInfo], session: &Session, nonce: &ContentNonce) -> Value {
    let tabs: Vec<Value> = tabs
        .iter()
        .filter(|info| session.tab(&info.tab).is_some())
        .map(|info| {
            json!({
                "tabRef": info.tab.as_str(),
                "title": wrap(&info.title, nonce),
                "origin": info.origin.as_str(),
            })
        })
        .collect();
    json!({ "count": tabs.len(), "tabs": tabs })
}

/// `structuredContent` of `readPage`.
pub fn read_page_output(page: &ReadPageOutput, nonce: &ContentNonce) -> Value {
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
        "text": wrap(&page.text, nonce),
        "cursor": page.cursor,
        "skippedFrames": skipped,
    })
}

/// `structuredContent` of `navigate`, `openTab` and `scroll`.
pub fn tab_output(output: &TabOutput) -> Value {
    json!({ "tabRef": output.tab.as_str(), "origin": output.origin.as_str() })
}

/// `structuredContent` of a committed action.
pub fn act_output(
    call: &ActCall,
    action: &ActionArgs,
    output: &OpOutput,
    nonce: &ContentNonce,
) -> Option<Value> {
    let tab = call.tab.as_str();
    let effect = |out: &ActionOutput| {
        let mut value = json!({
            "tabRef": tab,
            "origin": out.origin.as_str(),
            "effect": out.effect.as_str(),
        });
        if let Some(dialog) = out.dialog {
            value["dialog"] = json!(dialog.as_str());
        }
        if let Some(control) = &out.control {
            value["control"] = json!({
                "before": states(&control.before),
                "after": control.after.as_deref().map(states),
            });
        }
        value
    };
    let point = |out: &ActionOutput| {
        json!({
            "tabRef": tab,
            "origin": out.frame_origin.as_ref().unwrap_or(&out.origin).as_str(),
            "target": out.target.as_ref().map(|target| json!({
                "role": target.role.as_str(),
                "name": wrap(&target.name, nonce),
            })),
        })
    };
    match (call.tool, action, output) {
        (_, _, OpOutput::Action(out)) if out.tab != call.tab => None,
        (Tool::Click, ActionArgs::ClickPoint(_), OpOutput::Action(out)) => {
            let mut value = point(out);
            value["effect"] = json!(out.effect.as_str());
            if let Some(dialog) = out.dialog {
                value["dialog"] = json!(dialog.as_str());
            }
            Some(value)
        }
        (Tool::Type, ActionArgs::TypeFocus(args), OpOutput::Action(out)) => {
            let mut value = point(out);
            value["length"] = json!(args.text.chars().count());
            Some(value)
        }
        (Tool::PressKey, ActionArgs::PressChord(_), OpOutput::Action(out)) => Some(point(out)),
        (Tool::Click | Tool::Navigate, _, OpOutput::Action(out)) => Some(effect(out)),
        (_, _, OpOutput::Action(out)) if out.effect == ActionEffect::Dialog => Some(effect(out)),
        (Tool::Type, ActionArgs::Type(args), OpOutput::Action(out)) => Some(json!({
            "tabRef": tab,
            "origin": out.origin.as_str(),
            "length": args.text.chars().count(),
            "lengthBefore": out.length_before,
            "lengthAfter": out.length_after,
        })),
        (Tool::Select, _, OpOutput::Action(out)) => Some(json!({
            "tabRef": tab,
            "origin": out.origin.as_str(),
            "selected": out
                .selected
                .iter()
                .flatten()
                .map(|label| wrap(label, nonce))
                .collect::<Vec<_>>(),
        })),
        (Tool::PressKey, _, OpOutput::Action(out)) => Some(json!({
            "tabRef": tab,
            "origin": out.origin.as_str(),
            "target": out.target.as_ref().map(|target| json!({
                "role": target.role.as_str(),
                "name": wrap(&target.name, nonce),
            })),
        })),
        (Tool::Hover, _, OpOutput::Action(out)) => Some(json!({
            "tabRef": tab,
            "origin": out.origin.as_str(),
        })),
        (Tool::DialogRespond, _, OpOutput::Action(out)) => out
            .dialog
            .map(|dialog| json!({ "tabRef": tab, "type": dialog.as_str() })),
        (Tool::Upload, ActionArgs::Upload(args), OpOutput::Action(_)) => Some(json!({
            "tabRef": tab,
            "count": args.files.len(),
            "bytes": args.files.iter().map(|f| f.bytes).sum::<u64>(),
        })),
        (Tool::Wait, _, OpOutput::Wait(out)) if out.tab == call.tab => {
            Some(json!({ "tabRef": tab, "met": out.met }))
        }
        (Tool::Navigate, _, OpOutput::Tab(out)) if out.tab == call.tab => Some(tab_output(out)),
        (Tool::CloseTab, _, OpOutput::ClosedTab(out)) if out.tab == call.tab => {
            Some(closed_tab_output(&out.tab))
        }
        _ => None,
    }
}

fn states(states: &[ControlState]) -> Vec<&'static str> {
    states.iter().map(|state| state.as_str()).collect()
}

/// `structuredContent` of `closeTab`.
pub fn closed_tab_output(tab: &TabRef) -> Value {
    json!({ "tabRef": tab.as_str() })
}

/// The denial of a failed call under `policy`.
pub fn refusal_in(code: ErrorCode, policy: &ProjectPolicy) -> Denial {
    if code == ErrorCode::OriginNotAllowed && policy.sites_mode() == SitesMode::List {
        return teaching(code, ORIGIN_NOT_LISTED_HINT);
    }
    failure(code)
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
        ErrorCode::ScreenshotOutdated => SCREENSHOT_OUTDATED_HINT,
        ErrorCode::ScreenshotBlockedByBrowserPolicy => SCREENSHOT_BROWSER_POLICY_HINT,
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
        ErrorCode::ActDisabled => ACT_DISABLED_HINT,
        ErrorCode::UpdateExtension => UPDATE_EXTENSION_HINT,
        ErrorCode::UserDenied => USER_DENIED_HINT,
        ErrorCode::ConsentExpired => CONSENT_EXPIRED_HINT,
        ErrorCode::Cancelled => CANCELLED_HINT,
        ErrorCode::NotPrepared => NOT_PREPARED_HINT,
        ErrorCode::PrepareExpired => PREPARE_EXPIRED_HINT,
        ErrorCode::TargetChanged => TARGET_CHANGED_HINT,
        ErrorCode::TargetObscured => TARGET_OBSCURED_HINT,
        ErrorCode::NotActionable => NOT_ACTIONABLE_HINT,
        ErrorCode::InputUnconfirmed => ACTION_UNCONFIRMED_HINT,
        ErrorCode::ActionFailed => ACTION_FAILED_HINT,
        ErrorCode::DialogOpen => DIALOG_OPEN_HINT,
        ErrorCode::ActionBlockedByPolicy => ACTION_BLOCKED_HINT,
        ErrorCode::FrameOutOfScope => FRAME_OUT_OF_SCOPE_HINT,
        _ => RETRY_HINT,
    };
    teaching(code, next_step)
}

fn teaching(code: ErrorCode, next_step: &str) -> Denial {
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
        AxRole, ControlChange, DialogKind, KeyTarget, Origin, SessionId, SkipReason, SkippedFrame,
        MAX_PAGE_TEXT_CHARS,
    };

    static VIEW: LazyLock<ProjectPolicy> = LazyLock::new(ProjectPolicy::default);
    const NONCE: ContentNonce = ContentNonce::new([0x01; 16]);

    fn untrusted(text: &str) -> String {
        wrap(text, &NONCE)
    }

    fn with(screenshot: ScreenshotAccess) -> Access<'static> {
        Access {
            screenshot,
            policy: &VIEW,
            act_capable: false,
            screenshots_capable: false,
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
            new_site: false,
            coordinate: None,
            region: None,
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
            other => panic!("expected a denial: {other:?}"),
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
            "The browser service has the tools listTabs, readPage, screenshot, navigate, openTab, closeTab, scroll, click, type, select, pressKey, hover, wait, dialogRespond and upload."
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
        assert_eq!(failure(ErrorCode::DialogOpen).message, DIALOG_OPEN_HINT);
        assert_eq!(
            failure(ErrorCode::HumanTakeoverRequired).message,
            RETRY_HINT
        );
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
            list_tabs_output(&reported, &session, &NONCE),
            json!({"count": 1, "tabs": [{"tabRef": "t1", "title": untrusted("One"), "origin": "https://example.com"}]})
        );
        assert_eq!(
            list_tabs_output(&[], &session, &NONCE),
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
            read_page_output(&page, &NONCE),
            json!({
                "tabRef": "t1",
                "origin": "https://example.com",
                "text": untrusted(&"ż".repeat(MAX_PAGE_TEXT_CHARS)),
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
            read_page_output(&last, &NONCE),
            json!({"tabRef": "t1", "origin": "https://example.com", "text": untrusted(""), "cursor": null, "skippedFrames": []})
        );
    }

    #[test]
    fn each_part_of_a_paged_read_has_its_own_markers_and_keeps_the_cursor() {
        let page = |text: &str, cursor: Option<u32>| ReadPageOutput {
            tab: tab("t1"),
            origin: origin(),
            text: text.into(),
            cursor,
            skipped_frames: vec![],
            frame_origins: vec![],
        };
        let other = ContentNonce::new([0xFE; 16]);
        let first = read_page_output(&page("part one", Some(8)), &NONCE);
        let second = read_page_output(&page("part two", None), &other);
        assert_eq!(first["text"], untrusted("part one"));
        assert_eq!(first["cursor"], 8);
        assert_eq!(second["text"], wrap("part two", &other));
        assert_ne!(second["text"], untrusted("part two"));
        assert_eq!(second["cursor"], Value::Null);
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
                        work_from_screenshots: false,
                    },
                    crate::settings::SiteRule {
                        site: "https://jira.example.com".into(),
                        build_urls: true,
                        trusted: false,
                        work_from_screenshots: false,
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
            act_capable: false,
            screenshots_capable: false,
        }
    }

    fn acting(policy: &ProjectPolicy) -> Access<'_> {
        Access {
            act_capable: true,
            ..browsing(policy)
        }
    }

    fn body(decision: Decision) -> OpCallBody {
        match decision {
            Decision::Allow(body) => body,
            other => panic!("expected an allow: {other:?}"),
        }
    }

    fn acted(decision: Decision) -> ActCall {
        match decision {
            Decision::Act(call) => call,
            other => panic!("expected an action: {other:?}"),
        }
    }

    fn ready(decision: Decision) -> ActionArgs {
        match acted(decision).action {
            PlannedAction::Ready(action) => action,
            other => panic!("expected a ready action: {other:?}"),
        }
    }

    #[test]
    fn the_act_tools_need_the_act_level_and_an_extension_that_announced_it() {
        let session = agent_session();
        let args = json!({"tabRef": "t1", "ref": "e31"});
        let browse = browse_policy(false, BrowserLevel::Browse);
        let act = browse_policy(false, BrowserLevel::Act);
        let read_only = browse_policy(true, BrowserLevel::Act);
        for (policy, capable, code) in [
            (&browse, true, ErrorCode::ActDisabled),
            (&read_only, true, ErrorCode::ReadOnly),
            (&act, false, ErrorCode::UpdateExtension),
        ] {
            let access = Access {
                act_capable: capable,
                ..browsing(policy)
            };
            let d = denial(decide("click", &args, Reach::Session(&session), access));
            assert_eq!(d, failure(code), "{code:?}");
        }
        assert!(failure(ErrorCode::ActDisabled)
            .message
            .contains("choose Browse and act"));
        assert!(failure(ErrorCode::UpdateExtension)
            .message
            .contains("update the Speedwave extension"));
        let history = json!({"tabRef": "t1", "history": "back"});
        let d = denial(decide(
            "navigate",
            &history,
            Reach::Session(&session),
            acting(&browse),
        ));
        assert_eq!(d.code, ErrorCode::ActDisabled);
    }

    #[test]
    fn a_click_takes_the_left_button_once_unless_told_otherwise() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        let call = acted(decide(
            "click",
            &json!({"tabRef": "t1", "ref": "#e31"}),
            Reach::Session(&session),
            acting(&act),
        ));
        assert_eq!((call.tool, call.tab.as_str()), (Tool::Click, "t1"));
        assert_eq!(
            call.action,
            PlannedAction::Ready(ActionArgs::Click(ClickArgs {
                element: LinkRef::new("e31").unwrap_or_else(|_| panic!("ref")),
                button: MouseButton::Left,
                click_count: 1,
            }))
        );
        let right = ready(decide(
            "click",
            &json!({"tabRef": "t1", "ref": "e31", "button": "right", "clickCount": 2}),
            Reach::Session(&session),
            acting(&act),
        ));
        assert!(matches!(
            right,
            ActionArgs::Click(ClickArgs {
                button: MouseButton::Right,
                click_count: 2,
                ..
            })
        ));
        for args in [
            json!({"tabRef": "t1"}),
            json!({"tabRef": "t1", "ref": "e31", "button": "middle"}),
            json!({"tabRef": "t1", "ref": "e31", "clickCount": 3}),
            json!({"tabRef": "t1", "ref": "f1e2"}),
        ] {
            let d = denial(decide(
                "click",
                &args,
                Reach::Session(&session),
                acting(&act),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{args}");
        }
    }

    #[test]
    fn press_key_refuses_letters_and_shortcuts_and_tab_off_screenshots() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        let d = denial(decide(
            "pressKey",
            &json!({"tabRef": "t1", "key": "Tab"}),
            Reach::Session(&session),
            acting(&act),
        ));
        assert_eq!(d.code, ErrorCode::ActionBlockedByPolicy);
        assert!(d.message.ends_with(SCREENSHOTS_OFF_HINT));
        for key in ["a", "Control+a", "Meta+c", "Ctrl+V"] {
            let d = denial(decide(
                "pressKey",
                &json!({"tabRef": "t1", "key": key}),
                Reach::Session(&session),
                acting(&act),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{key}");
            assert!(d.message.ends_with(KEY_HINT), "{key}");
        }
        assert_eq!(
            ready(decide(
                "pressKey",
                &json!({"tabRef": "t1", "key": "Enter"}),
                Reach::Session(&session),
                acting(&act),
            )),
            ActionArgs::PressKey(PressKeyArgs {
                key: Key::Enter,
                element: None
            })
        );
        assert_eq!(
            ready(decide(
                "pressKey",
                &json!({"tabRef": "t1", "key": "Backspace", "ref": "#e42"}),
                Reach::Session(&session),
                acting(&act),
            )),
            ActionArgs::PressKey(PressKeyArgs {
                key: Key::Backspace,
                element: Some(LinkRef::new("e42").unwrap_or_else(|_| panic!("ref")))
            })
        );
        let d = denial(decide(
            "pressKey",
            &json!({"tabRef": "t1", "key": "Backspace", "ref": "f1e2"}),
            Reach::Session(&session),
            acting(&act),
        ));
        assert_eq!(d.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn type_replaces_the_field_only_when_asked_and_clears_it_with_an_empty_text() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        let call = |args: Value| decide("type", &args, Reach::Session(&session), acting(&act));
        let typing = |text: &str, replace: bool| {
            ActionArgs::Type(TypeArgs {
                element: LinkRef::new("e40").unwrap_or_else(|_| panic!("ref")),
                text: text.into(),
                replace,
            })
        };
        assert_eq!(
            ready(call(
                json!({"tabRef": "t1", "ref": "e40", "text": "test", "replace": true})
            )),
            typing("test", true)
        );
        assert_eq!(
            ready(call(
                json!({"tabRef": "t1", "ref": "e40", "text": "", "replace": true})
            )),
            typing("", true)
        );
        assert_eq!(
            ready(call(
                json!({"tabRef": "t1", "ref": "e40", "text": "test", "replace": null})
            )),
            typing("test", false)
        );
        for args in [
            json!({"tabRef": "t1", "ref": "e40", "text": "", "replace": false}),
            json!({"tabRef": "t1", "ref": "e40", "text": ""}),
            json!({"tabRef": "t1", "ref": "e40", "text": "x", "replace": "yes"}),
        ] {
            assert_eq!(
                denial(call(args.clone())).code,
                ErrorCode::InvalidArgument,
                "{args}"
            );
        }
    }

    #[test]
    fn an_empty_text_without_replace_is_refused_as_the_text() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        for (tool, args, hint) in [
            (
                "type",
                json!({"tabRef": "t1", "ref": "e40", "text": ""}),
                TEXT_HINT,
            ),
            ("wait", json!({"tabRef": "t1", "text": ""}), WAIT_HINT),
        ] {
            let d = denial(decide(tool, &args, Reach::Session(&session), acting(&act)));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{tool}");
            assert!(d.message.starts_with("Invalid text "), "{}", d.message);
            assert!(d.message.ends_with(hint), "{}", d.message);
        }
    }

    #[test]
    fn type_select_wait_and_dialog_respond_check_their_arguments() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        let call =
            |tool: &str, args: Value| decide(tool, &args, Reach::Session(&session), acting(&act));
        assert_eq!(
            ready(call(
                "type",
                json!({"tabRef": "t1", "ref": "e40", "text": "Gotowe, PR #12"})
            )),
            ActionArgs::Type(TypeArgs {
                element: LinkRef::new("e40").unwrap_or_else(|_| panic!("ref")),
                text: "Gotowe, PR #12".into(),
                replace: false,
            })
        );
        assert!(matches!(
            ready(call(
                "select",
                json!({"tabRef": "t1", "ref": "e22", "values": ["Code Review"]})
            )),
            ActionArgs::Select(_)
        ));
        assert!(matches!(
            ready(call("wait", json!({"tabRef": "t1", "text": "Saved"}))),
            ActionArgs::Wait(WaitArgs {
                text: Some(_),
                ms: None,
                navigation: None
            })
        ));
        assert!(matches!(
            ready(call(
                "dialogRespond",
                json!({"tabRef": "t1", "accept": true, "promptText": "tak"})
            )),
            ActionArgs::DialogRespond(DialogRespondArgs { accept: true, .. })
        ));
        for (tool, args) in [
            ("type", json!({"tabRef": "t1", "ref": "e40", "text": ""})),
            ("type", json!({"tabRef": "t1", "ref": "e40"})),
            (
                "select",
                json!({"tabRef": "t1", "ref": "e22", "values": []}),
            ),
            (
                "select",
                json!({"tabRef": "t1", "ref": "e22", "values": [1]}),
            ),
            ("wait", json!({"tabRef": "t1"})),
            ("wait", json!({"tabRef": "t1", "ms": 10, "text": "Saved"})),
            ("wait", json!({"tabRef": "t1", "ms": 60001})),
            ("wait", json!({"tabRef": "t1", "navigation": false})),
            ("dialogRespond", json!({"tabRef": "t1"})),
            (
                "dialogRespond",
                json!({"tabRef": "t1", "accept": false, "promptText": "x"}),
            ),
        ] {
            assert_eq!(
                denial(call(tool, args.clone())).code,
                ErrorCode::InvalidArgument,
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn an_upload_names_project_files_and_refuses_the_acceptance_paths_before_the_disk() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        let call = |files: Value| {
            decide(
                "upload",
                &json!({"tabRef": "t1", "ref": "e50", "files": files}),
                Reach::Session(&session),
                acting(&act),
            )
        };
        match acted(call(json!(["docs/raport.pdf"]))).action {
            PlannedAction::Upload { element, files } => {
                assert_eq!(element.as_str(), "e50");
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].as_str(), "docs/raport.pdf");
            }
            other => panic!("expected an upload: {other:?}"),
        }
        for path in ["../poza.txt", ".env", ".ssh/id_rsa"] {
            assert_eq!(
                denial(call(json!([path]))).code,
                ErrorCode::ActionBlockedByPolicy,
                "{path}"
            );
        }
        assert_eq!(denial(call(json!([]))).code, ErrorCode::InvalidArgument);
        assert_eq!(
            denial(call(json!(vec!["a.txt"; MAX_UPLOAD_FILES + 1]))).code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn at_the_act_level_navigate_and_close_tab_are_prepared_and_close_any_session_tab() {
        let act = browse_policy(false, BrowserLevel::Act);
        let session = agent_session();
        let call =
            |tool: &str, args: Value| decide(tool, &args, Reach::Session(&session), acting(&act));
        assert_eq!(
            ready(call("navigate", json!({"tabRef": "t1", "linkRef": "e12"}))),
            ActionArgs::Navigate(NavigateArgs {
                url: None,
                link: Some(LinkRef::new("e12").unwrap_or_else(|_| panic!("ref"))),
                history: None,
            })
        );
        assert_eq!(
            ready(call(
                "navigate",
                json!({"tabRef": "t1", "history": "reload"})
            )),
            ActionArgs::Navigate(NavigateArgs {
                url: None,
                link: None,
                history: Some(HistoryStep::Reload),
            })
        );
        assert_eq!(
            denial(call("navigate", json!({"tabRef": "t1", "history": "up"}))).code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            denial(call(
                "navigate",
                json!({"tabRef": "t1", "url": "https://jira.example.com/x", "history": "back"})
            ))
            .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            ready(call("closeTab", json!({"tabRef": "t1"}))),
            ActionArgs::CloseTab(EmptyBody {})
        );
        assert!(matches!(
            call("scroll", json!({"tabRef": "t1", "direction": "down"})),
            Decision::Allow(_)
        ));
        assert_eq!(
            denial(call(
                "navigate",
                json!({"tabRef": "t1", "url": "https://wiki.example.com/x"})
            ))
            .code,
            ErrorCode::UrlNotFromPage
        );
        assert!(matches!(
            call(
                "navigate",
                json!({"tabRef": "t1", "url": "https://elsewhere.example.com/"})
            ),
            Decision::Allow(_)
        ));
    }

    #[test]
    fn an_old_extension_reads_no_page_while_the_project_lists_sensitive_pages() {
        let session = agent_session();
        let policy = ProjectPolicy::new(
            &crate::settings::BrowserSettings {
                level: BrowserLevel::Browse,
                sensitive_pages: vec![crate::settings::SensitivePage::new(
                    "gitlab.example.com/-/user_settings/*",
                )
                .unwrap_or_else(|e| panic!("{e}"))],
                ..crate::settings::BrowserSettings::default()
            },
            false,
        );
        let access = Access {
            screenshot: ScreenshotAccess::Enabled,
            ..browsing(&policy)
        };
        for tool in ["readPage", "screenshot"] {
            let d = denial(decide(
                tool,
                &json!({"tabRef": "t1"}),
                Reach::Session(&session),
                access,
            ));
            assert_eq!(d.code, ErrorCode::UpdateExtension, "{tool}");
            assert!(d.message.contains("sensitive pages"), "{tool}");
        }
        assert!(matches!(
            decide(
                "readPage",
                &json!({"tabRef": "t1"}),
                Reach::Session(&session),
                Access {
                    act_capable: true,
                    ..access
                }
            ),
            Decision::Allow(_)
        ));
        assert!(matches!(
            decide(
                "readPage",
                &json!({"tabRef": "t1"}),
                Reach::Session(&session),
                browsing(&browse_policy(false, BrowserLevel::Browse))
            ),
            Decision::Allow(_)
        ));
    }

    #[test]
    fn a_pending_action_and_a_user_step_teach_what_to_do() {
        let pending = action_pending();
        assert_eq!(pending.code, ErrorCode::ConsentPending);
        assert_eq!(pending.message, CONSENT_PENDING_HINT);
        let unconfirmed = action_unconfirmed();
        assert_eq!(unconfirmed.code, ErrorCode::Timeout);
        assert!(unconfirmed.message.contains("it may have run"));
        assert_ne!(unconfirmed, failure(ErrorCode::Timeout));
        let step = user_step_denial(UserStep::Payment);
        assert_eq!(step.code, ErrorCode::UserStep);
        assert!(step
            .message
            .starts_with("This step is the user's: a payment."));
    }

    #[test]
    fn a_user_step_caused_by_a_field_names_the_field_as_page_text() {
        let password =
            field_step_denial(UserStep::Password, "Merge request title template", &NONCE);
        assert_eq!(password.code, ErrorCode::UserStep);
        assert!(password.message.starts_with(
            "This step is the user's: the page has a field that looks like a password, named <untrusted-page-text-"
        ));
        assert!(password
            .message
            .contains("\nMerge request title template\n</untrusted-page-text-"));
        assert!(!password.message.contains("signing in"));
        let code = field_step_denial(UserStep::OneTimeCode, "Code", &NONCE);
        assert!(code.message.contains("looks like a one-time code, named"));
        let card = field_step_denial(UserStep::Payment, "Card number", &NONCE);
        assert!(card
            .message
            .contains("looks like a payment card field, named"));
        assert_eq!(
            field_step_denial(UserStep::Captcha, "x", &NONCE),
            user_step_denial(UserStep::Captcha)
        );
    }

    #[test]
    fn a_refused_commit_says_what_happened_to_the_prepared_action() {
        let texts = [
            (
                ErrorCode::NotPrepared,
                "The browser no longer holds this prepared action: another action on the tab, a Stop or a restart of the Speedwave extension dropped it, so nothing was done. Call readPage again and repeat the action with a ref from the new text.",
            ),
            (
                ErrorCode::PrepareExpired,
                "The prepared action expired before it ran, for example while it waited for the user's approval, so nothing was done. Call readPage again and repeat the action.",
            ),
            (
                ErrorCode::TargetChanged,
                "The element changed after the preparation (it moved, was replaced or its label or form changed), so the action was stopped. Call readPage again and repeat the action with a ref from the new text. For a coordinate, typing without ref or a key chord, the element under the point or the focused element changed: take a new screenshot, click the cell again and repeat the action.",
            ),
            (
                ErrorCode::TargetObscured,
                "Another element, such as an overlay, a banner or a cookie notice, lies over the target at the click point, so nothing was clicked. Close it or scroll past it, call readPage, then try the action again.",
            ),
        ];
        for (code, text) in texts {
            let denial = failure(code);
            assert_eq!(denial.code, code);
            assert_eq!(denial.message, text, "{code:?}");
        }
    }

    #[test]
    fn an_action_that_failed_on_a_live_tab_teaches_to_read_the_page_and_try_again() {
        let failed = failure(ErrorCode::ActionFailed);
        assert_eq!(failed.code, ErrorCode::ActionFailed);
        assert_eq!(
            failed.message,
            "The action failed on the page, and the tab is still open. Call readPage to see the page and try the action again, or ask the user."
        );
    }

    #[test]
    fn an_unconfirmed_input_teaches_to_read_the_page_before_repeating() {
        let input = failure(ErrorCode::InputUnconfirmed);
        assert_eq!(input.code, ErrorCode::InputUnconfirmed);
        assert_eq!(input.message, action_unconfirmed().message);
        assert_eq!(
            input.message,
            "The action was sent to the page, but its result could not be confirmed, so it may have run. Call readPage to see the page before you repeat it."
        );
    }

    #[test]
    fn the_output_of_an_action_follows_the_tool() {
        let tab = TabRef::new("t1").unwrap_or_else(|_| panic!("tab"));
        let call = |tool: Tool| ActCall {
            tool,
            tab: tab.clone(),
            action: PlannedAction::Ready(ActionArgs::CloseTab(EmptyBody {})),
        };
        let out = |effect: ActionEffect, dialog: Option<DialogKind>| {
            OpOutput::Action(ActionOutput {
                tab: tab.clone(),
                origin: origin(),
                effect,
                selected: Some(vec!["Code Review".into()]),
                dialog,
                target: None,
                length_before: Some(8),
                length_after: Some(22),
                frame_origin: None,
                control: None,
            })
        };
        let typing = ActionArgs::Type(TypeArgs {
            element: LinkRef::new("e40").unwrap_or_else(|_| panic!("ref")),
            text: "Gotowe, PR #12".into(),
            replace: false,
        });
        let none = out(ActionEffect::None, None);
        assert_eq!(
            act_output(
                &call(Tool::Click),
                &typing,
                &out(ActionEffect::Navigated, None),
                &NONCE
            ),
            Some(json!({"tabRef": "t1", "origin": "https://example.com", "effect": "navigated"}))
        );
        let toggled = |after: Option<Vec<ControlState>>| {
            OpOutput::Action(ActionOutput {
                tab: tab.clone(),
                origin: origin(),
                effect: ActionEffect::None,
                selected: None,
                dialog: None,
                target: None,
                length_before: None,
                length_after: None,
                frame_origin: None,
                control: Some(ControlChange {
                    before: vec![ControlState::Unchecked],
                    after,
                }),
            })
        };
        assert_eq!(
            act_output(
                &call(Tool::Click),
                &typing,
                &toggled(Some(vec![ControlState::Checked])),
                &NONCE
            ),
            Some(json!({
                "tabRef": "t1",
                "origin": "https://example.com",
                "effect": "none",
                "control": {"before": ["unchecked"], "after": ["checked"]}
            }))
        );
        assert_eq!(
            act_output(&call(Tool::Click), &typing, &toggled(None), &NONCE),
            Some(json!({
                "tabRef": "t1",
                "origin": "https://example.com",
                "effect": "none",
                "control": {"before": ["unchecked"], "after": null}
            }))
        );
        assert_eq!(
            act_output(&call(Tool::Type), &typing, &none, &NONCE),
            Some(
                json!({"tabRef": "t1", "origin": "https://example.com", "length": 14, "lengthBefore": 8, "lengthAfter": 22})
            )
        );
        let key = ActionArgs::PressKey(PressKeyArgs {
            key: Key::Backspace,
            element: None,
        });
        let pressed = |target: Option<KeyTarget>| {
            OpOutput::Action(ActionOutput {
                tab: tab.clone(),
                origin: origin(),
                effect: ActionEffect::None,
                selected: None,
                dialog: None,
                target,
                length_before: None,
                length_after: None,
                frame_origin: None,
                control: None,
            })
        };
        let notes = KeyTarget {
            role: AxRole::new("textbox").unwrap_or_else(|_| panic!("role")),
            name: "Notatki".into(),
        };
        assert_eq!(
            act_output(&call(Tool::PressKey), &key, &pressed(Some(notes)), &NONCE),
            Some(
                json!({"tabRef": "t1", "origin": "https://example.com", "target": {"role": "textbox", "name": untrusted("Notatki")}})
            )
        );
        assert_eq!(
            act_output(&call(Tool::PressKey), &key, &pressed(None), &NONCE),
            Some(json!({"tabRef": "t1", "origin": "https://example.com", "target": null}))
        );
        assert_eq!(
            act_output(&call(Tool::Select), &typing, &none, &NONCE),
            Some(
                json!({"tabRef": "t1", "origin": "https://example.com", "selected": [untrusted("Code Review")]})
            )
        );
        assert_eq!(
            act_output(
                &call(Tool::DialogRespond),
                &typing,
                &out(ActionEffect::None, Some(DialogKind::Confirm)),
                &NONCE
            ),
            Some(json!({"tabRef": "t1", "type": "confirm"}))
        );
        assert_eq!(
            act_output(
                &call(Tool::Navigate),
                &typing,
                &out(ActionEffect::Dialog, Some(DialogKind::BeforeUnload)),
                &NONCE
            ),
            Some(
                json!({"tabRef": "t1", "origin": "https://example.com", "effect": "dialog", "dialog": "beforeunload"})
            )
        );
        let upload = ActionArgs::Upload(speedwave_browser_protocol::UploadArgs {
            element: LinkRef::new("e50").unwrap_or_else(|_| panic!("ref")),
            files: vec![speedwave_browser_protocol::UploadFile {
                path: "/p/docs/raport.pdf".into(),
                bytes: 52311,
            }],
        });
        assert_eq!(
            act_output(&call(Tool::Upload), &upload, &none, &NONCE),
            Some(json!({"tabRef": "t1", "count": 1, "bytes": 52311}))
        );
        assert_eq!(
            act_output(
                &call(Tool::Wait),
                &typing,
                &OpOutput::Wait(speedwave_browser_protocol::WaitOutput {
                    tab: tab.clone(),
                    met: true
                }),
                &NONCE
            ),
            Some(json!({"tabRef": "t1", "met": true}))
        );
        let other_tab = OpOutput::Action(ActionOutput {
            tab: TabRef::new("t2").unwrap_or_else(|_| panic!("tab")),
            origin: origin(),
            effect: ActionEffect::None,
            selected: None,
            dialog: None,
            target: None,
            length_before: None,
            length_after: None,
            frame_origin: None,
            control: None,
        });
        assert_eq!(
            act_output(&call(Tool::Hover), &typing, &other_tab, &NONCE),
            None
        );
        assert_eq!(act_output(&call(Tool::Wait), &typing, &none, &NONCE), None);
    }

    fn screen_policy(level: BrowserLevel, read_only: bool) -> ProjectPolicy {
        ProjectPolicy::new(
            &crate::settings::BrowserSettings {
                level,
                screenshot: true,
                allowlist: vec![crate::settings::SiteRule {
                    site: "https://euc-excel.officeapps.live.com".into(),
                    build_urls: false,
                    trusted: false,
                    work_from_screenshots: true,
                }],
                ..crate::settings::BrowserSettings::default()
            },
            read_only,
        )
    }

    fn on_screen(policy: &ProjectPolicy) -> Access<'_> {
        Access {
            screenshot: ScreenshotAccess::Enabled,
            screenshots_capable: true,
            ..acting(policy)
        }
    }

    fn screen_call(tool: &str, args: Value) -> Decision {
        let policy = screen_policy(BrowserLevel::Act, false);
        decide(
            tool,
            &args,
            Reach::Session(&agent_session()),
            on_screen(&policy),
        )
    }

    #[test]
    fn a_click_takes_a_point_of_the_screenshot_instead_of_a_ref() {
        assert_eq!(
            ready(screen_call(
                "click",
                json!({"tabRef": "t1", "coordinate": [812, 433], "clickCount": 2, "modifiers": ["shift"]})
            )),
            ActionArgs::ClickPoint(ClickPointArgs {
                coordinate: [812, 433],
                click_count: 2,
                modifiers: vec![Modifier::Shift],
            })
        );
        assert_eq!(
            ready(screen_call(
                "click",
                json!({"tabRef": "t1", "coordinate": [0, 0], "button": "left"})
            )),
            ActionArgs::ClickPoint(ClickPointArgs {
                coordinate: [0, 0],
                click_count: 1,
                modifiers: vec![],
            })
        );
        for (args, param) in [
            (
                json!({"tabRef": "t1", "ref": "e31", "coordinate": [1, 2]}),
                "coordinate",
            ),
            (json!({"tabRef": "t1"}), "ref"),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2], "button": "right"}),
                "button",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2], "clickCount": 3}),
                "clickCount",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2], "modifiers": ["ctrl"]}),
                "modifiers",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2], "modifiers": ["alt"]}),
                "modifiers",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2], "modifiers": ["shift", "shift"]}),
                "modifiers",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2], "modifiers": "shift"}),
                "modifiers",
            ),
            (
                json!({"tabRef": "t1", "ref": "e31", "modifiers": ["shift"]}),
                "modifiers",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [1.5, 2]}),
                "coordinate",
            ),
            (json!({"tabRef": "t1", "coordinate": [-1, 2]}), "coordinate"),
            (
                json!({"tabRef": "t1", "coordinate": [1, 2, 3]}),
                "coordinate",
            ),
            (
                json!({"tabRef": "t1", "coordinate": [70000, 2]}),
                "coordinate",
            ),
            (
                json!({"tabRef": "t1", "coordinate": "812,433"}),
                "coordinate",
            ),
        ] {
            let d = denial(screen_call("click", args.clone()));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{args}");
            assert!(d.message.contains(param), "{args}: {}", d.message);
        }
    }

    #[test]
    fn type_without_a_ref_goes_to_the_focused_element_and_never_replaces() {
        assert_eq!(
            ready(screen_call(
                "type",
                json!({"tabRef": "t1", "text": "Jan\tKowalski\t1200\n"})
            )),
            ActionArgs::TypeFocus(TypeFocusArgs {
                text: "Jan\tKowalski\t1200\n".into(),
            })
        );
        assert!(matches!(
            ready(screen_call(
                "type",
                json!({"tabRef": "t1", "text": "x", "replace": false})
            )),
            ActionArgs::TypeFocus(_)
        ));
        for args in [
            json!({"tabRef": "t1", "text": "x", "replace": true}),
            json!({"tabRef": "t1", "text": ""}),
            json!({"tabRef": "t1"}),
        ] {
            let d = denial(screen_call("type", args.clone()));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{args}");
        }
    }

    #[test]
    fn press_key_takes_a_chord_of_the_list_repeated_up_to_a_hundred_times() {
        assert_eq!(
            ready(screen_call(
                "pressKey",
                json!({"tabRef": "t1", "key": "Ctrl+B"})
            )),
            ActionArgs::PressChord(PressChordArgs {
                key: Chord::CtrlB,
                repeat: 1,
            })
        );
        assert_eq!(
            ready(screen_call(
                "pressKey",
                json!({"tabRef": "t1", "key": "Tab", "repeat": 100})
            )),
            ActionArgs::PressChord(PressChordArgs {
                key: Chord::Tab,
                repeat: 100,
            })
        );
        for (args, param) in [
            (json!({"tabRef": "t1", "key": "Ctrl+V"}), "key"),
            (json!({"tabRef": "t1", "key": "Ctrl+C"}), "key"),
            (json!({"tabRef": "t1", "key": "Alt+F4"}), "key"),
            (json!({"tabRef": "t1", "key": "Ctrl+S"}), "key"),
            (
                json!({"tabRef": "t1", "key": "Ctrl+B", "repeat": 0}),
                "repeat",
            ),
            (
                json!({"tabRef": "t1", "key": "Ctrl+B", "repeat": 101}),
                "repeat",
            ),
            (
                json!({"tabRef": "t1", "key": "Ctrl+B", "repeat": "2"}),
                "repeat",
            ),
            (
                json!({"tabRef": "t1", "key": "Ctrl+B", "commands": ["bold"]}),
                "commands",
            ),
            (
                json!({"tabRef": "t1", "key": "Enter", "commands": ["insertNewline"]}),
                "commands",
            ),
            (
                json!({"tabRef": "t1", "key": "Ctrl+B", "ref": "e40"}),
                "ref",
            ),
            (
                json!({"tabRef": "t1", "key": "Enter", "repeat": 2}),
                "repeat",
            ),
        ] {
            let d = denial(screen_call("pressKey", args.clone()));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{args}");
            assert!(d.message.contains(param), "{args}: {}", d.message);
        }
    }

    #[test]
    fn scroll_takes_a_point_and_screenshot_a_region_of_the_last_screenshot() {
        let scroll = body(screen_call(
            "scroll",
            json!({"tabRef": "t1", "direction": "down", "coordinate": [812, 433]}),
        ));
        assert_eq!(scroll.coordinate, Some([812, 433]));
        let shot = body(screen_call(
            "screenshot",
            json!({"tabRef": "t1", "region": [700, 380, 920, 480]}),
        ));
        assert_eq!(shot.region, Some([700, 380, 920, 480]));
        assert_eq!(
            body(screen_call("screenshot", json!({"tabRef": "t1"}))).region,
            None
        );
        for region in [
            json!([920, 380, 700, 480]),
            json!([700, 380, 700, 480]),
            json!([700, 480, 920, 380]),
            json!([700, 380, 920]),
            json!([0, 0, 1.5, 1]),
        ] {
            let d = denial(screen_call(
                "screenshot",
                json!({"tabRef": "t1", "region": region}),
            ));
            assert_eq!(d.code, ErrorCode::InvalidArgument, "{region}");
            assert!(d.message.contains("region"), "{region}");
        }
        let d = denial(screen_call(
            "scroll",
            json!({"tabRef": "t1", "direction": "down", "coordinate": [1]}),
        ));
        assert_eq!(d.code, ErrorCode::InvalidArgument);
    }

    fn screen_calls() -> [(&'static str, Value); 4] {
        [
            ("click", json!({"tabRef": "t1", "coordinate": [812, 433]})),
            ("type", json!({"tabRef": "t1", "text": "Jan"})),
            ("pressKey", json!({"tabRef": "t1", "key": "Ctrl+B"})),
            (
                "scroll",
                json!({"tabRef": "t1", "direction": "down", "coordinate": [812, 433]}),
            ),
        ]
    }

    #[test]
    fn a_screen_call_needs_a_site_that_works_from_screenshots_and_an_extension_that_announced_it() {
        let session = agent_session();
        let flagged = screen_policy(BrowserLevel::Act, false);
        let unflagged = browse_policy(false, BrowserLevel::Act);
        for (tool, args) in screen_calls() {
            let d = denial(decide(
                tool,
                &args,
                Reach::Session(&session),
                Access {
                    screenshots_capable: false,
                    ..on_screen(&flagged)
                },
            ));
            assert_eq!(d, failure(ErrorCode::UpdateExtension), "{tool}");
            let d = denial(decide(
                tool,
                &args,
                Reach::Session(&session),
                on_screen(&unflagged),
            ));
            assert_eq!(d.code, ErrorCode::ActionBlockedByPolicy, "{tool}");
            assert!(d.message.contains("Work from screenshots"), "{tool}");
        }
        let region = json!({"tabRef": "t1", "region": [0, 0, 10, 10]});
        let d = denial(decide(
            "screenshot",
            &region,
            Reach::Session(&session),
            Access {
                screenshots_capable: false,
                ..on_screen(&unflagged)
            },
        ));
        assert_eq!(d, failure(ErrorCode::UpdateExtension));
        assert!(matches!(
            decide(
                "screenshot",
                &region,
                Reach::Session(&session),
                on_screen(&unflagged)
            ),
            Decision::Allow(_)
        ));
    }

    #[test]
    fn read_only_blocks_the_screen_calls_like_every_other_action() {
        let session = agent_session();
        let read_only = screen_policy(BrowserLevel::Act, true);
        for (tool, args) in screen_calls() {
            let d = denial(decide(
                tool,
                &args,
                Reach::Session(&session),
                on_screen(&read_only),
            ));
            assert_eq!(d, failure(ErrorCode::ReadOnly), "{tool}");
        }
        let browse = screen_policy(BrowserLevel::Browse, false);
        let (tool, args) = &screen_calls()[3];
        let d = denial(decide(
            tool,
            args,
            Reach::Session(&session),
            on_screen(&browse),
        ));
        assert_eq!(d.code, ErrorCode::ActionBlockedByPolicy);
    }

    #[test]
    fn the_output_of_a_screen_action_names_the_document_at_its_point() {
        let tab = TabRef::new("t1").unwrap_or_else(|_| panic!("tab"));
        let excel = Origin::new("https://euc-excel.officeapps.live.com")
            .unwrap_or_else(|_| panic!("origin"));
        let out = OpOutput::Action(ActionOutput {
            tab: tab.clone(),
            origin: origin(),
            effect: ActionEffect::None,
            selected: None,
            dialog: None,
            target: Some(KeyTarget {
                role: AxRole::new("canvas").unwrap_or_else(|_| panic!("role")),
                name: String::new(),
            }),
            length_before: None,
            length_after: None,
            frame_origin: Some(excel),
            control: None,
        });
        let call = |tool| ActCall {
            tool,
            tab: tab.clone(),
            action: PlannedAction::Ready(ActionArgs::CloseTab(EmptyBody {})),
        };
        let target = json!({"role": "canvas", "name": untrusted("")});
        let point = ActionArgs::ClickPoint(ClickPointArgs {
            coordinate: [812, 433],
            click_count: 1,
            modifiers: vec![],
        });
        assert_eq!(
            act_output(&call(Tool::Click), &point, &out, &NONCE),
            Some(json!({
                "tabRef": "t1",
                "origin": "https://euc-excel.officeapps.live.com",
                "effect": "none",
                "target": target,
            }))
        );
        let typing = ActionArgs::TypeFocus(TypeFocusArgs {
            text: "Łódź\t12".into(),
        });
        assert_eq!(
            act_output(&call(Tool::Type), &typing, &out, &NONCE),
            Some(json!({
                "tabRef": "t1",
                "origin": "https://euc-excel.officeapps.live.com",
                "length": 7,
                "target": target,
            }))
        );
        let chord = ActionArgs::PressChord(PressChordArgs {
            key: Chord::CtrlB,
            repeat: 1,
        });
        assert_eq!(
            act_output(&call(Tool::PressKey), &chord, &out, &NONCE),
            Some(json!({
                "tabRef": "t1",
                "origin": "https://euc-excel.officeapps.live.com",
                "target": target,
            }))
        );
    }

    fn agent_session() -> Session {
        let mut session = session_with(&["t1"]);
        session.mark_opened_by_agent(tab("t2"), origin());
        session
    }

    #[test]
    fn without_act_a_built_address_under_a_pii_policy_is_refused() {
        let session = agent_session();
        let built = json!({"tabRef": "t1", "url": "https://jira.example.com/issues/?jql=x"});
        let start = json!({"tabRef": "t1", "url": "https://jira.example.com/"});
        for (level, act_capable) in [
            (BrowserLevel::Browse, false),
            (BrowserLevel::Browse, true),
            (BrowserLevel::Act, false),
        ] {
            let policy = browse_policy(false, level);
            let pii = Access {
                screenshot: ScreenshotAccess::BlockedByPiiPolicy,
                act_capable,
                ..browsing(&policy)
            };
            let d = denial(decide("navigate", &built, Reach::Session(&session), pii));
            assert_eq!(d.code, ErrorCode::UrlNotFromPage, "{level:?}");
            assert!(d.message.contains("Browse and act"), "{}", d.message);
            assert!(d.message.contains("linkRef"), "{}", d.message);
            assert!(matches!(
                decide("navigate", &start, Reach::Session(&session), pii),
                Decision::Allow(_)
            ));
            assert!(matches!(
                decide(
                    "navigate",
                    &built,
                    Reach::Session(&session),
                    Access {
                        act_capable,
                        ..browsing(&policy)
                    }
                ),
                Decision::Allow(_)
            ));
        }
        let policy = browse_policy(false, BrowserLevel::Act);
        let acting_under_pii = Access {
            screenshot: ScreenshotAccess::BlockedByPiiPolicy,
            ..acting(&policy)
        };
        assert!(matches!(
            decide(
                "navigate",
                &built,
                Reach::Session(&session),
                acting_under_pii
            ),
            Decision::Act(_)
        ));
    }

    fn listed(mode: SitesMode, level: BrowserLevel) -> ProjectPolicy {
        ProjectPolicy::new(
            &crate::settings::BrowserSettings {
                level,
                sites: mode,
                ..browse_settings()
            },
            false,
        )
    }

    fn browse_settings() -> crate::settings::BrowserSettings {
        crate::settings::BrowserSettings {
            allowlist: vec![crate::settings::SiteRule {
                site: "https://wiki.example.com".into(),
                build_urls: false,
                trusted: false,
                work_from_screenshots: false,
            }],
            ..crate::settings::BrowserSettings::default()
        }
    }

    #[test]
    fn in_ask_mode_an_address_on_a_new_site_goes_to_the_extension_s_prompt_at_every_level_and_under_a_pii_policy(
    ) {
        let session = agent_session();
        let built = json!({"tabRef": "t1", "url": "https://new.example/search?q=secret"});
        for level in [BrowserLevel::Browse, BrowserLevel::Act] {
            let policy = listed(SitesMode::Ask, level);
            for screenshot in [
                ScreenshotAccess::Disabled,
                ScreenshotAccess::BlockedByPiiPolicy,
            ] {
                let access = Access {
                    screenshot,
                    ..acting(&policy)
                };
                let call = body(decide("navigate", &built, Reach::Session(&session), access));
                assert_eq!(
                    call.url.as_ref().map(PageUrl::as_str),
                    Some("https://new.example/search?q=secret"),
                    "{level:?} {screenshot:?}"
                );
                assert!(call.new_site, "{level:?} {screenshot:?}");
            }
        }
        let listed_start = json!({"tabRef": "t1", "url": "https://wiki.example.com/"});
        let policy = listed(SitesMode::Ask, BrowserLevel::Browse);
        let call = body(decide(
            "navigate",
            &listed_start,
            Reach::Session(&session),
            acting(&policy),
        ));
        assert!(!call.new_site);
    }

    #[test]
    fn an_extension_without_the_act_level_gets_no_address_on_a_new_site() {
        let session = agent_session();
        let built = json!({"tabRef": "t1", "url": "https://new.example/search?q=1"});
        let policy = listed(SitesMode::Ask, BrowserLevel::Browse);
        assert_eq!(
            denial(decide(
                "navigate",
                &built,
                Reach::Session(&session),
                browsing(&policy)
            )),
            failure(ErrorCode::UpdateExtension)
        );
    }

    #[test]
    fn in_list_mode_an_address_on_a_new_site_teaches_the_ask_mode() {
        let session = agent_session();
        let policy = listed(SitesMode::List, BrowserLevel::Browse);
        let refused = denial(decide(
            "navigate",
            &json!({"tabRef": "t1", "url": "https://new.example/"}),
            Reach::Session(&session),
            browsing(&policy),
        ));
        assert_eq!(refused.code, ErrorCode::OriginNotAllowed);
        assert_eq!(refused.message, ORIGIN_NOT_LISTED_HINT);
        assert!(refused.message.contains("list mode"), "{}", refused.message);
        assert!(
            refused.message.contains("\"Ask about new sites\""),
            "{}",
            refused.message
        );
        assert_eq!(refusal_in(ErrorCode::OriginNotAllowed, &policy), refused);
        let ask = listed(SitesMode::Ask, BrowserLevel::Browse);
        assert_eq!(
            refusal_in(ErrorCode::OriginNotAllowed, &ask),
            failure(ErrorCode::OriginNotAllowed)
        );
        assert_eq!(
            refusal_in(ErrorCode::StaleRef, &policy),
            failure(ErrorCode::StaleRef)
        );
    }

    #[test]
    fn an_address_a_prompt_showed_stays_marked_after_its_site_is_listed() {
        let mut session = agent_session();
        let url = PageUrl::new("https://new.example/search?q=1").unwrap_or_else(|_| panic!("url"));
        let now = std::time::Instant::now();
        session.send_address(&url, &listed(SitesMode::Ask, BrowserLevel::Act), now);
        let mut approved = browse_settings();
        approved.sites = SitesMode::Ask;
        approved.allowlist.push(crate::settings::SiteRule {
            site: "https://new.example".into(),
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
        });
        for level in [BrowserLevel::Browse, BrowserLevel::Act] {
            let policy = ProjectPolicy::new(
                &crate::settings::BrowserSettings {
                    level,
                    ..approved.clone()
                },
                false,
            );
            let pii = Access {
                screenshot: ScreenshotAccess::BlockedByPiiPolicy,
                ..acting(&policy)
            };
            let shown = json!({"tabRef": "t1", "url": url.as_str()});
            let call = body(decide("navigate", &shown, Reach::Session(&session), pii));
            assert_eq!(call.url, Some(url.clone()), "{level:?}");
            assert!(call.new_site, "{level:?}");
            let never_shown = json!({"tabRef": "t1", "url": "https://new.example/export?q=2"});
            assert_eq!(
                denial(decide(
                    "navigate",
                    &never_shown,
                    Reach::Session(&session),
                    acting(&policy)
                )),
                failure(ErrorCode::UrlNotFromPage),
                "{level:?}"
            );
        }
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
            (ErrorCode::OriginNotAllowed, "This site is not on the project's site list, and the user cannot approve it in Chrome: Speedwave asks only about a site that can be added to the list (not an IP address, for example), and not when the step is the user's. Do not open the site or act on it; ask the user to do this step themselves."),
            (ErrorCode::OriginDeniedFixed, "Speedwave never opens this kind of site (browser settings, extension stores, password managers, account and sign-in pages, the Google Workspace admin console). Ask the user to open it themselves."),
            (ErrorCode::ConsentPending, "The user has to approve this in the Speedwave panel in Chrome. Call the same tool again with the same arguments right away, without ending your reply: the repeated call waits for the same request. When the request expires after 10 minutes, the call returns CONSENT_EXPIRED: tell the user the approval did not come."),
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
    fn the_screenshot_codes_from_the_extension_teach_their_next_step() {
        for (code, text) in [
            (ErrorCode::ScreenshotOutdated, SCREENSHOT_OUTDATED_HINT),
            (
                ErrorCode::ScreenshotBlockedByBrowserPolicy,
                SCREENSHOT_BROWSER_POLICY_HINT,
            ),
        ] {
            assert_eq!(failure(code).message, text, "{code:?}");
        }
    }

    #[test]
    fn a_refused_point_teaches_a_new_screenshot_and_a_pinch_zoom_teaches_zooming_out() {
        let outdated = failure(ErrorCode::ScreenshotOutdated).message;
        assert!(outdated.contains("ask the user to zoom it back out, then take a new screenshot"));
        let not_actionable = failure(ErrorCode::NotActionable).message;
        assert!(not_actionable
            .contains("call readPage and use the element's ref there, or take a new screenshot"));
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
