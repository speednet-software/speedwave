use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::body::{Digest, EmptyBody};
use crate::codes::{HistoryStep, Key, MouseButton};
use crate::consts::MAX_PREPARE_TTL_MS;
use crate::frame::push_lp;
use crate::wire::{nullable, LinkRef, PageUrl, PrepareId, SessionId, TabRef};

const ACTION_DIGEST_LABEL: &[u8] = b"speedwave-browser-action-v1";
const MAX_ACTION_TEXT_CHARS: usize = 65_536;
const MAX_SHORT_TEXT_CHARS: usize = 512;
const MAX_SELECT_VALUES: usize = 100;
const MAX_WAIT_MS: u32 = 60_000;
const MAX_UPLOAD_FILES: usize = 10;
const MAX_HOST_PATH_CHARS: usize = 4096;

/// Body of `op.prepare`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpPrepareBody {
    /// Prepared action id.
    pub prepare_id: PrepareId,
    /// Target tab.
    pub tab: TabRef,
    /// Action and its arguments.
    pub action: ActionArgs,
    /// Validity in milliseconds.
    #[schemars(range(min = 1, max = MAX_PREPARE_TTL_MS))]
    pub ttl_ms: u32,
}

/// Action and its arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionArgs {
    /// Click an element.
    Click(ClickArgs),
    /// Type text into an element.
    Type(TypeArgs),
    /// Select options of an element.
    Select(SelectArgs),
    /// Press one key.
    PressKey(PressKeyArgs),
    /// Move the pointer over an element.
    Hover(HoverArgs),
    /// Wait for a condition.
    Wait(WaitArgs),
    /// Answer the open page dialog.
    DialogRespond(DialogRespondArgs),
    /// Attach files to a file input.
    Upload(UploadArgs),
    /// Navigate the tab.
    Navigate(NavigateArgs),
    /// Close the tab.
    CloseTab(EmptyBody),
}

/// Arguments of `click`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClickArgs {
    /// Element.
    pub element: LinkRef,
    /// Button.
    pub button: MouseButton,
    /// Number of clicks.
    #[schemars(range(min = 1, max = 2))]
    pub click_count: u8,
}

/// Arguments of `type`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeArgs {
    /// Element.
    pub element: LinkRef,
    /// Text.
    #[schemars(length(min = 1, max = MAX_ACTION_TEXT_CHARS))]
    pub text: String,
}

/// Arguments of `select`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectArgs {
    /// Element.
    pub element: LinkRef,
    /// Option values.
    #[schemars(length(min = 1, max = MAX_SELECT_VALUES), inner(length(max = MAX_SHORT_TEXT_CHARS)))]
    pub values: Vec<String>,
}

/// Arguments of `press_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PressKeyArgs {
    /// Key.
    pub key: Key,
}

/// Arguments of `hover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HoverArgs {
    /// Element.
    pub element: LinkRef,
}

/// Arguments of `wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitArgs {
    /// Time in milliseconds.
    #[serde(deserialize_with = "nullable")]
    #[schemars(range(min = 1, max = MAX_WAIT_MS))]
    pub ms: Option<u32>,
    /// Text to appear.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(min = 1, max = MAX_SHORT_TEXT_CHARS))]
    pub text: Option<String>,
    /// Wait for a navigation.
    #[serde(deserialize_with = "nullable")]
    pub navigation: Option<bool>,
}

/// Arguments of `dialog_respond`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DialogRespondArgs {
    /// Accept the dialog.
    pub accept: bool,
    /// Text for a prompt.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(max = MAX_ACTION_TEXT_CHARS))]
    pub prompt_text: Option<String>,
}

/// Arguments of `upload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadArgs {
    /// File input.
    pub element: LinkRef,
    /// Files.
    #[schemars(length(min = 1, max = MAX_UPLOAD_FILES))]
    pub files: Vec<UploadFile>,
}

/// A file to upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadFile {
    /// Path on the host.
    #[schemars(length(min = 1, max = MAX_HOST_PATH_CHARS))]
    pub path: String,
    /// Size in bytes.
    pub bytes: u64,
}

/// Arguments of `navigate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NavigateArgs {
    /// Address to open.
    #[serde(deserialize_with = "nullable")]
    pub url: Option<PageUrl>,
    /// Link to follow.
    #[serde(deserialize_with = "nullable")]
    pub link: Option<LinkRef>,
    /// History step.
    #[serde(deserialize_with = "nullable")]
    pub history: Option<HistoryStep>,
}

impl OpPrepareBody {
    /// Digest that binds a consent and a commit to this request and its classification basis.
    pub fn action_digest(&self, session: &SessionId, basis: &Digest) -> Digest {
        let mut input = ACTION_DIGEST_LABEL.to_vec();
        push_lp(&mut input, session.as_str().as_bytes());
        push_lp(&mut input, self.tab.as_str().as_bytes());
        self.action.push_digest_fields(&mut input);
        push_lp(&mut input, basis.as_bytes());
        Digest::new(Sha256::digest(&input).into())
    }

    pub(crate) fn is_consistent(&self) -> bool {
        (1..=MAX_PREPARE_TTL_MS).contains(&self.ttl_ms) && self.action.is_consistent()
    }
}

impl ActionArgs {
    fn push_digest_fields(&self, out: &mut Vec<u8>) {
        push_lp(out, self.name().as_bytes());
        match self {
            Self::Click(a) => {
                push_field(out, Some(a.element.as_str()));
                push_field(out, Some(a.button.as_str()));
                push_field(out, Some(&a.click_count.to_string()));
            }
            Self::Type(a) => {
                push_field(out, Some(a.element.as_str()));
                push_field(out, Some(&a.text));
            }
            Self::Select(a) => {
                push_field(out, Some(a.element.as_str()));
                push_count(out, a.values.len());
                for value in &a.values {
                    push_lp(out, value.as_bytes());
                }
            }
            Self::PressKey(a) => push_field(out, Some(a.key.as_str())),
            Self::Hover(a) => push_field(out, Some(a.element.as_str())),
            Self::Wait(a) => {
                push_field(out, a.ms.map(|ms| ms.to_string()).as_deref());
                push_field(out, a.text.as_deref());
                push_field(out, a.navigation.map(bool_text));
            }
            Self::DialogRespond(a) => {
                push_field(out, Some(bool_text(a.accept)));
                push_field(out, a.prompt_text.as_deref());
            }
            Self::Upload(a) => {
                push_field(out, Some(a.element.as_str()));
                push_count(out, a.files.len());
                for file in &a.files {
                    push_lp(out, file.path.as_bytes());
                    push_lp(out, file.bytes.to_string().as_bytes());
                }
            }
            Self::Navigate(a) => {
                push_field(out, a.url.as_ref().map(PageUrl::as_str));
                push_field(out, a.link.as_ref().map(LinkRef::as_str));
                push_field(out, a.history.map(HistoryStep::as_str));
            }
            Self::CloseTab(_) => {}
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Click(_) => "click",
            Self::Type(_) => "type",
            Self::Select(_) => "select",
            Self::PressKey(_) => "press_key",
            Self::Hover(_) => "hover",
            Self::Wait(_) => "wait",
            Self::DialogRespond(_) => "dialog_respond",
            Self::Upload(_) => "upload",
            Self::Navigate(_) => "navigate",
            Self::CloseTab(_) => "close_tab",
        }
    }

    fn is_consistent(&self) -> bool {
        match self {
            Self::Click(a) => (1..=2).contains(&a.click_count),
            Self::Type(a) => !a.text.is_empty() && fits(&a.text, MAX_ACTION_TEXT_CHARS),
            Self::Select(a) => {
                (1..=MAX_SELECT_VALUES).contains(&a.values.len())
                    && a.values.iter().all(|v| fits(v, MAX_SHORT_TEXT_CHARS))
            }
            Self::PressKey(_) | Self::Hover(_) | Self::CloseTab(_) => true,
            Self::Wait(a) => match (a.ms, &a.text, a.navigation) {
                (Some(ms), None, None) => (1..=MAX_WAIT_MS).contains(&ms),
                (None, Some(text), None) => !text.is_empty() && fits(text, MAX_SHORT_TEXT_CHARS),
                (None, None, Some(navigation)) => navigation,
                _ => false,
            },
            Self::DialogRespond(a) => a
                .prompt_text
                .as_ref()
                .is_none_or(|text| a.accept && fits(text, MAX_ACTION_TEXT_CHARS)),
            Self::Upload(a) => {
                (1..=MAX_UPLOAD_FILES).contains(&a.files.len())
                    && a.files.iter().all(|f| is_host_path(&f.path))
            }
            Self::Navigate(a) => {
                usize::from(a.url.is_some())
                    + usize::from(a.link.is_some())
                    + usize::from(a.history.is_some())
                    == 1
            }
        }
    }
}

fn push_field(out: &mut Vec<u8>, value: Option<&str>) {
    match value {
        None => out.push(0),
        Some(value) => {
            out.push(1);
            push_lp(out, value.as_bytes());
        }
    }
}

fn push_count(out: &mut Vec<u8>, count: usize) {
    out.push(1);
    out.extend_from_slice(&u32::try_from(count).unwrap_or(u32::MAX).to_be_bytes());
}

fn bool_text(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

fn fits(text: &str, max: usize) -> bool {
    text.chars().count() <= max
}

fn is_host_path(path: &str) -> bool {
    !path.is_empty() && fits(path, MAX_HOST_PATH_CHARS) && !path.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element() -> LinkRef {
        LinkRef::new("e40").unwrap_or_else(|_| unreachable!())
    }

    fn prepare(action: ActionArgs) -> OpPrepareBody {
        OpPrepareBody {
            prepare_id: PrepareId::new("p1").unwrap_or_else(|_| unreachable!()),
            tab: TabRef::new("t1").unwrap_or_else(|_| unreachable!()),
            action,
            ttl_ms: MAX_PREPARE_TTL_MS,
        }
    }

    fn digest_text(body: &OpPrepareBody) -> String {
        let session = SessionId::new("s1").unwrap_or_else(|_| unreachable!());
        body.action_digest(&session, &Digest::new([7; 32]))
            .to_text()
    }

    fn dialog(prompt_text: Option<&str>) -> OpPrepareBody {
        prepare(ActionArgs::DialogRespond(DialogRespondArgs {
            accept: true,
            prompt_text: prompt_text.map(str::to_string),
        }))
    }

    fn wait(ms: Option<u32>, text: Option<&str>, navigation: Option<bool>) -> ActionArgs {
        ActionArgs::Wait(WaitArgs {
            ms,
            text: text.map(str::to_string),
            navigation,
        })
    }

    #[test]
    fn the_action_digest_is_sha256_of_the_label_and_length_prefixed_fields() {
        let typing = prepare(ActionArgs::Type(TypeArgs {
            element: element(),
            text: "Gotowe, PR #12".into(),
        }));
        assert_eq!(
            digest_text(&typing),
            "YxyKQS7WDw9OYZIHKMWGrA7UdYLVy6xRMrBv0-uzKHQ"
        );
        assert_eq!(
            digest_text(&dialog(None)),
            "nuc_amWd9C3XRLab6HAuG6_zmU_mKDsdzO3TgU5elE4"
        );
        assert_eq!(
            digest_text(&dialog(Some(""))),
            "L1TGjhK2XzA6bB_iiSZNDb2_xmNe8ijoD4bnbbvGAIY"
        );
    }

    #[test]
    fn the_digest_ignores_the_prepare_id_and_ttl_and_binds_everything_else() {
        let base = prepare(ActionArgs::Click(ClickArgs {
            element: element(),
            button: MouseButton::Left,
            click_count: 1,
        }));
        let retried = OpPrepareBody {
            prepare_id: PrepareId::new("p2").unwrap_or_else(|_| unreachable!()),
            ttl_ms: 1,
            ..base.clone()
        };
        assert_eq!(digest_text(&base), digest_text(&retried));
        let other_tab = OpPrepareBody {
            tab: TabRef::new("t2").unwrap_or_else(|_| unreachable!()),
            ..base.clone()
        };
        let double = prepare(ActionArgs::Click(ClickArgs {
            element: element(),
            button: MouseButton::Left,
            click_count: 2,
        }));
        let session = SessionId::new("s1").unwrap_or_else(|_| unreachable!());
        let other_basis = base
            .action_digest(&session, &Digest::new([8; 32]))
            .to_text();
        let other_session = base
            .action_digest(
                &SessionId::new("s2").unwrap_or_else(|_| unreachable!()),
                &Digest::new([7; 32]),
            )
            .to_text();
        let all = [
            digest_text(&base),
            digest_text(&other_tab),
            digest_text(&double),
            other_basis,
            other_session,
        ];
        let unique: std::collections::BTreeSet<&String> = all.iter().collect();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn each_action_takes_only_its_arguments_within_their_limits() {
        assert!(prepare(wait(Some(MAX_WAIT_MS), None, None)).is_consistent());
        assert!(prepare(wait(None, Some("Saved"), None)).is_consistent());
        assert!(prepare(wait(None, None, Some(true))).is_consistent());
        for bad in [
            wait(None, None, None),
            wait(Some(0), None, None),
            wait(Some(MAX_WAIT_MS + 1), None, None),
            wait(Some(1), Some("x"), None),
            wait(None, Some(""), None),
            wait(None, None, Some(false)),
        ] {
            assert!(!prepare(bad.clone()).is_consistent(), "{bad:?}");
        }
        let refusing = prepare(ActionArgs::DialogRespond(DialogRespondArgs {
            accept: false,
            prompt_text: Some("x".into()),
        }));
        assert!(!refusing.is_consistent());
        let click = |click_count| {
            prepare(ActionArgs::Click(ClickArgs {
                element: element(),
                button: MouseButton::Right,
                click_count,
            }))
        };
        assert!(click(2).is_consistent());
        assert!(!click(0).is_consistent());
        assert!(!click(3).is_consistent());
        let typing = |text: String| {
            prepare(ActionArgs::Type(TypeArgs {
                element: element(),
                text,
            }))
        };
        assert!(typing("ż".repeat(MAX_ACTION_TEXT_CHARS)).is_consistent());
        assert!(!typing("ż".repeat(MAX_ACTION_TEXT_CHARS + 1)).is_consistent());
        assert!(!typing(String::new()).is_consistent());
        let select = |values: Vec<String>| {
            prepare(ActionArgs::Select(SelectArgs {
                element: element(),
                values,
            }))
        };
        assert!(select(vec![String::new()]).is_consistent());
        assert!(!select(vec![]).is_consistent());
        assert!(!select(vec!["x".into(); MAX_SELECT_VALUES + 1]).is_consistent());
        assert!(!select(vec!["x".repeat(MAX_SHORT_TEXT_CHARS + 1)]).is_consistent());
        let upload = |paths: &[&str]| {
            prepare(ActionArgs::Upload(UploadArgs {
                element: element(),
                files: paths
                    .iter()
                    .map(|p| UploadFile {
                        path: (*p).into(),
                        bytes: 1,
                    })
                    .collect(),
            }))
        };
        assert!(upload(&["/Users/a/project/docs/raport.pdf"]).is_consistent());
        assert!(upload(&["C:\\Users\\a\\project\\raport.pdf"]).is_consistent());
        assert!(!upload(&[]).is_consistent());
        assert!(!upload(&[""]).is_consistent());
        assert!(!upload(&["/a\nb"]).is_consistent());
        assert!(!upload(&["/a"; MAX_UPLOAD_FILES + 1]).is_consistent());
        let navigate = |url: bool, link: bool, history: bool| {
            prepare(ActionArgs::Navigate(NavigateArgs {
                url: url.then(|| {
                    PageUrl::new("https://example.com/").unwrap_or_else(|_| unreachable!())
                }),
                link: link.then(element),
                history: history.then_some(HistoryStep::Back),
            }))
        };
        assert!(navigate(true, false, false).is_consistent());
        assert!(navigate(false, true, false).is_consistent());
        assert!(navigate(false, false, true).is_consistent());
        assert!(!navigate(false, false, false).is_consistent());
        assert!(!navigate(true, false, true).is_consistent());
        let close = prepare(ActionArgs::CloseTab(EmptyBody {}));
        assert!(close.is_consistent());
        assert!(!OpPrepareBody {
            ttl_ms: 0,
            ..close.clone()
        }
        .is_consistent());
        assert!(!OpPrepareBody {
            ttl_ms: MAX_PREPARE_TTL_MS + 1,
            ..close
        }
        .is_consistent());
    }

    #[test]
    fn the_action_is_one_key_named_after_it_and_nothing_else_parses() {
        let text = serde_json::to_string(&ActionArgs::PressKey(PressKeyArgs { key: Key::Enter }))
            .unwrap_or_default();
        assert_eq!(text, r#"{"press_key":{"key":"Enter"}}"#);
        let close = serde_json::to_string(&ActionArgs::CloseTab(EmptyBody {})).unwrap_or_default();
        assert_eq!(close, r#"{"close_tab":{}}"#);
        for bad in [
            r#"{"press_key":{"key":"Enter"},"hover":{"element":"e1"}}"#,
            r#"{"press_key":{"key":"Tab"}}"#,
            r#"{"press_key":{"key":"Enter","modifiers":[]}}"#,
            r#"{"press_key":{"key":"Enter","key":"Escape"}}"#,
            r#"{"evaluate":{}}"#,
            r#""close_tab""#,
            r#"{"wait":{"ms":1,"text":null}}"#,
        ] {
            assert!(serde_json::from_str::<ActionArgs>(bad).is_err(), "{bad}");
        }
    }
}
