use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::body::{Digest, EmptyBody, OpPrepareBody};
use crate::codes::{HistoryStep, Key, MouseButton};
use crate::consts::{
    MAX_ACTION_TEXT_CHARS, MAX_HOST_PATH_CHARS, MAX_OPTIONS, MAX_OPTION_CHARS, MAX_PREPARE_TTL_MS,
    MAX_UPLOAD_BYTES, MAX_UPLOAD_FILES, MAX_WAIT_MS, MAX_WAIT_TEXT_CHARS,
};
use crate::frame::push_lp;
use crate::wire::{nullable, LinkRef, PageUrl, SessionId};

const ACTION_DIGEST_LABEL: &[u8] = b"speedwave-browser-action-v1";

/// Action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionArgs {
    /// Click.
    Click(ClickArgs),
    /// Typing.
    Type(TypeArgs),
    /// Selection.
    Select(SelectArgs),
    /// Key press.
    PressKey(PressKeyArgs),
    /// Hover.
    Hover(HoverArgs),
    /// Wait.
    Wait(WaitArgs),
    /// Dialog answer.
    DialogRespond(DialogRespondArgs),
    /// Upload.
    Upload(UploadArgs),
    /// Navigation.
    Navigate(NavigateArgs),
    /// Tab close.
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
    #[schemars(length(max = MAX_ACTION_TEXT_CHARS))]
    pub text: String,
    /// Replace.
    pub replace: bool,
}

/// Arguments of `select`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectArgs {
    /// Element.
    pub element: LinkRef,
    /// Option values.
    #[schemars(length(min = 1, max = MAX_OPTIONS), inner(length(max = MAX_OPTION_CHARS)))]
    pub values: Vec<String>,
}

/// Arguments of `press_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PressKeyArgs {
    /// Key.
    pub key: Key,
    /// Element.
    #[serde(deserialize_with = "nullable")]
    pub element: Option<LinkRef>,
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
    /// Text.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(min = 1, max = MAX_WAIT_TEXT_CHARS))]
    pub text: Option<String>,
    /// Navigation.
    #[serde(deserialize_with = "nullable")]
    pub navigation: Option<bool>,
}

/// Arguments of `dialog_respond`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DialogRespondArgs {
    /// Accept.
    pub accept: bool,
    /// Prompt text.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(max = MAX_ACTION_TEXT_CHARS))]
    pub prompt_text: Option<String>,
}

/// Arguments of `upload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadArgs {
    /// Element.
    pub element: LinkRef,
    /// Files.
    #[schemars(length(min = 1, max = MAX_UPLOAD_FILES))]
    pub files: Vec<UploadFile>,
}

/// Upload file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadFile {
    /// Host path.
    #[schemars(length(min = 1, max = MAX_HOST_PATH_CHARS))]
    pub path: String,
    /// Size in bytes.
    #[schemars(range(max = MAX_UPLOAD_BYTES))]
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

/// Argument fault of an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inconsistency {
    /// One argument is outside its limits.
    Field(&'static str),
    /// The arguments do not go together.
    Combination,
}

impl OpPrepareBody {
    /// Action digest.
    pub fn action_digest(&self, session: &SessionId, basis: &Digest) -> Digest {
        let mut input = ACTION_DIGEST_LABEL.to_vec();
        push_lp(&mut input, session.as_str().as_bytes());
        push_lp(&mut input, self.tab.as_str().as_bytes());
        self.action.push_digest_fields(&mut input);
        push_lp(&mut input, basis.as_bytes());
        Digest::new(Sha256::digest(&input).into())
    }

    pub(crate) fn is_consistent(&self) -> bool {
        (1..=MAX_PREPARE_TTL_MS).contains(&self.ttl_ms) && self.action.inconsistency().is_none()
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
                push_field(out, Some(bool_text(a.replace)));
            }
            Self::Select(a) => {
                push_field(out, Some(a.element.as_str()));
                push_count(out, a.values.len());
                for value in &a.values {
                    push_lp(out, value.as_bytes());
                }
            }
            Self::PressKey(a) => {
                push_field(out, Some(a.key.as_str()));
                push_field(out, a.element.as_ref().map(LinkRef::as_str));
            }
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

    /// First argument fault against the protocol's limits.
    pub fn inconsistency(&self) -> Option<Inconsistency> {
        let field = |name, within: bool| (!within).then_some(Inconsistency::Field(name));
        match self {
            Self::Click(a) => field("click_count", (1..=2).contains(&a.click_count)),
            Self::Type(a) => field(
                "text",
                (a.replace || !a.text.is_empty()) && fits(&a.text, MAX_ACTION_TEXT_CHARS),
            ),
            Self::Select(a) => field(
                "values",
                (1..=MAX_OPTIONS).contains(&a.values.len())
                    && a.values.iter().all(|v| fits(v, MAX_OPTION_CHARS)),
            ),
            Self::PressKey(_) | Self::Hover(_) | Self::CloseTab(_) => None,
            Self::Wait(a) => match (a.ms, &a.text, a.navigation) {
                (Some(ms), None, None) => field("ms", (1..=MAX_WAIT_MS).contains(&ms)),
                (None, Some(text), None) => {
                    field("text", !text.is_empty() && fits(text, MAX_WAIT_TEXT_CHARS))
                }
                (None, None, Some(navigation)) => field("navigation", navigation),
                _ => Some(Inconsistency::Combination),
            },
            Self::DialogRespond(a) => match &a.prompt_text {
                None => None,
                Some(_) if !a.accept => Some(Inconsistency::Combination),
                Some(text) => field("prompt_text", fits(text, MAX_ACTION_TEXT_CHARS)),
            },
            Self::Upload(a) => field(
                "files",
                (1..=MAX_UPLOAD_FILES).contains(&a.files.len())
                    && a.files.iter().all(|f| is_host_path(&f.path))
                    && a.files
                        .iter()
                        .try_fold(0_u64, |total, f| total.checked_add(f.bytes))
                        .is_some_and(|total| total <= MAX_UPLOAD_BYTES),
            ),
            Self::Navigate(a) => (usize::from(a.url.is_some())
                + usize::from(a.link.is_some())
                + usize::from(a.history.is_some())
                != 1)
                .then_some(Inconsistency::Combination),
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
    is_absolute(path)
        && fits(path, MAX_HOST_PATH_CHARS)
        && !path.chars().any(char::is_control)
        && !path.split(['/', '\\']).any(|segment| segment == "..")
}

fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    let rooted = bytes.first() == Some(&b'/') && !matches!(bytes.get(1), Some(b'/' | b'\\'));
    rooted || drive
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{PrepareId, TabRef};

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
            replace: false,
        }));
        assert_eq!(
            digest_text(&typing),
            "AIyvbS9pKqEcUtBqGOq9L-ouluw0-iK2vbV07acxBjk"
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
                replace: false,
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
        assert!(!select(vec!["x".into(); MAX_OPTIONS + 1]).is_consistent());
        assert!(!select(vec!["x".repeat(MAX_OPTION_CHARS + 1)]).is_consistent());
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
    fn an_inconsistency_names_the_argument_outside_its_limits() {
        let typing = |text: &str, replace: bool| {
            ActionArgs::Type(TypeArgs {
                element: element(),
                text: text.into(),
                replace,
            })
        };
        assert_eq!(typing("", true).inconsistency(), None);
        assert_eq!(
            typing("", false).inconsistency(),
            Some(Inconsistency::Field("text"))
        );
        assert_eq!(
            wait(None, Some(""), None).inconsistency(),
            Some(Inconsistency::Field("text"))
        );
        assert_eq!(
            wait(Some(0), None, None).inconsistency(),
            Some(Inconsistency::Field("ms"))
        );
        assert_eq!(
            wait(Some(1), Some("x"), None).inconsistency(),
            Some(Inconsistency::Combination)
        );
        assert_eq!(
            ActionArgs::DialogRespond(DialogRespondArgs {
                accept: false,
                prompt_text: Some("x".into()),
            })
            .inconsistency(),
            Some(Inconsistency::Combination)
        );
    }

    #[test]
    fn an_upload_takes_absolute_paths_without_parent_segments_up_to_the_byte_limit() {
        let upload = |files: &[(&str, u64)]| {
            prepare(ActionArgs::Upload(UploadArgs {
                element: element(),
                files: files
                    .iter()
                    .map(|(path, bytes)| UploadFile {
                        path: (*path).into(),
                        bytes: *bytes,
                    })
                    .collect(),
            }))
            .is_consistent()
        };
        for path in [
            "/Users/a/p/raport.pdf",
            "C:\\Users\\a\\p\\raport.pdf",
            "d:/a/p/raport.pdf",
            "/a/..b/c..",
        ] {
            assert!(upload(&[(path, 1)]), "{path}");
        }
        for path in [
            "raport.pdf",
            "docs/raport.pdf",
            "../poza.txt",
            "/Users/a/p/../../b/.ssh/id_rsa",
            "C:\\a\\..\\b",
            "C:raport.pdf",
            "/a/b/..",
            "\\\\wsl.localhost\\Ubuntu\\home\\a\\p\\x.txt",
            "\\\\?\\C:\\a\\x.txt",
        ] {
            assert!(!upload(&[(path, 1)]), "{path}");
        }
        let half = MAX_UPLOAD_BYTES / 2;
        assert!(upload(&[("/a", half), ("/b", MAX_UPLOAD_BYTES - half)]));
        assert!(!upload(&[
            ("/a", half),
            ("/b", MAX_UPLOAD_BYTES - half + 1)
        ]));
        assert!(!upload(&[("/a", u64::MAX), ("/b", 2)]));
    }

    #[test]
    fn the_digest_binds_the_key_target_and_the_replace_switch() {
        let key = |element: Option<LinkRef>| {
            digest_text(&prepare(ActionArgs::PressKey(PressKeyArgs {
                key: Key::Backspace,
                element,
            })))
        };
        let typing = |replace: bool| {
            digest_text(&prepare(ActionArgs::Type(TypeArgs {
                element: element(),
                text: "test".into(),
                replace,
            })))
        };
        let all = [key(None), key(Some(element())), typing(false), typing(true)];
        let unique: std::collections::BTreeSet<&String> = all.iter().collect();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn an_empty_text_types_only_as_a_replacement() {
        let typing = |text: &str, replace: bool| {
            prepare(ActionArgs::Type(TypeArgs {
                element: element(),
                text: text.into(),
                replace,
            }))
            .is_consistent()
        };
        assert!(typing("", true));
        assert!(!typing("", false));
        assert!(typing("x", false));
        assert!(typing(&"ż".repeat(MAX_ACTION_TEXT_CHARS), true));
        assert!(!typing(&"ż".repeat(MAX_ACTION_TEXT_CHARS + 1), true));
    }

    #[test]
    fn the_action_is_one_key_named_after_it_and_nothing_else_parses() {
        let text = serde_json::to_string(&ActionArgs::PressKey(PressKeyArgs {
            key: Key::Enter,
            element: None,
        }))
        .unwrap_or_default();
        assert_eq!(text, r#"{"press_key":{"key":"Enter","element":null}}"#);
        let close = serde_json::to_string(&ActionArgs::CloseTab(EmptyBody {})).unwrap_or_default();
        assert_eq!(close, r#"{"close_tab":{}}"#);
        for bad in [
            r#"{"press_key":{"key":"Enter","element":null},"hover":{"element":"e1"}}"#,
            r#"{"press_key":{"key":"Tab","element":null}}"#,
            r#"{"press_key":{"key":"Enter","element":null,"modifiers":[]}}"#,
            r#"{"press_key":{"key":"Enter","element":null,"key":"Escape"}}"#,
            r##"{"press_key":{"key":"Enter","element":"#e1"}}"##,
            r#"{"evaluate":{}}"#,
            r#""close_tab""#,
            r#"{"wait":{"ms":1,"text":null}}"#,
        ] {
            assert!(serde_json::from_str::<ActionArgs>(bad).is_err(), "{bad}");
        }
    }
}
