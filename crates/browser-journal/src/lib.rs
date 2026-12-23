//! Browser journal record format.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use speedwave_browser_protocol::{
    ActionArgs, ActionKind, BrowserInfo, ConsentId, Digest, ErrorCode, ExtensionId, Op, Origin,
    PairingId, SessionCloseReason, SessionId, TabRef,
};

/// An invalid journal value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidField(&'static str);

impl fmt::Display for InvalidField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}", self.0)
    }
}

impl std::error::Error for InvalidField {}

/// UTC timestamp.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(String);

impl Timestamp {
    /// Checks `text`.
    pub fn new(text: impl Into<String>) -> Result<Self, InvalidField> {
        let text = text.into();
        if is_timestamp(&text) {
            Ok(Self(text))
        } else {
            Err(InvalidField("timestamp"))
        }
    }

    /// The timestamp text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Project name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProjectName(String);

impl ProjectName {
    /// Checks `name`.
    pub fn new(name: impl Into<String>) -> Result<Self, InvalidField> {
        let name = name.into();
        if is_project_name(&name) {
            Ok(Self(name))
        } else {
            Err(InvalidField("project name"))
        }
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Bridge address family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindMode {
    /// `[::1]`.
    Ipv6,
    /// `127.0.0.1`.
    Ipv4Fallback,
}

/// Side that revoked a pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevokedBy {
    /// Desktop.
    Desktop,
    /// The extension.
    Extension,
}

/// The action of a decision record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionName {
    /// `click`.
    Click,
    /// `type`.
    Type,
    /// `select`.
    Select,
    /// `press_key`.
    PressKey,
    /// `hover`.
    Hover,
    /// `wait`.
    Wait,
    /// `dialog_respond`.
    DialogRespond,
    /// `upload`.
    Upload,
    /// `navigate`.
    Navigate,
    /// `close_tab`.
    CloseTab,
    /// `click_point`.
    ClickPoint,
    /// `type_focus`.
    TypeFocus,
    /// `press_chord`.
    PressChord,
}

/// Where the decision on an action came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSource {
    /// A consent for this action.
    Once,
    /// A consent for the site until the task ends.
    Task,
    /// A trusted site.
    Trusted,
    /// Relaxed consent mode.
    Relaxed,
    /// A step the person takes.
    UserStep,
    /// The person refused.
    Denied,
}

/// A decision record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRecord {
    /// The action.
    pub action: ActionName,
    /// The extension's classification.
    pub action_kind: ActionKind,
    /// Tab.
    pub tab: TabRef,
    /// The tab's page.
    pub origin: Origin,
    /// The consent request.
    #[serde(deserialize_with = "nullable")]
    pub consent: Option<ConsentId>,
    /// Decision source.
    #[serde(deserialize_with = "nullable")]
    pub decision: Option<DecisionSource>,
    /// The action digest.
    pub digest: Digest,
    /// Characters typed.
    #[serde(deserialize_with = "nullable")]
    pub text_length: Option<u32>,
    /// Files uploaded.
    #[serde(deserialize_with = "nullable")]
    pub files: Option<u32>,
    /// Bytes uploaded.
    #[serde(deserialize_with = "nullable")]
    pub bytes: Option<u64>,
}

/// Result of a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Success.
    Ok,
    /// Failure.
    Error(ErrorCode),
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Event {
    /// The bridge started listening.
    #[serde(rename = "bridge.listening")]
    BridgeListening {
        /// Address family.
        mode: BindMode,
    },
    /// A pairing was confirmed.
    #[serde(rename = "pairing.created")]
    PairingCreated {
        /// Pairing id.
        pairing_id: PairingId,
        /// Browser of the extension.
        browser: BrowserInfo,
    },
    /// A pairing was revoked.
    #[serde(rename = "pairing.revoked")]
    PairingRevoked {
        /// Pairing id.
        pairing_id: PairingId,
        /// Side that revoked it.
        by: RevokedBy,
    },
    /// A session opened.
    #[serde(rename = "session.opened")]
    SessionOpened {
        /// Session id.
        session: SessionId,
    },
    /// A session closed.
    #[serde(rename = "session.closed")]
    SessionClosed {
        /// Session id.
        session: SessionId,
        /// Why it closed.
        reason: SessionCloseReason,
    },
    /// The person added a tab.
    #[serde(rename = "tab.added")]
    TabAdded {
        /// Tab reference.
        tab: TabRef,
        /// Tab origin.
        origin: Origin,
    },
    /// A tab left the session.
    #[serde(rename = "tab.removed")]
    TabRemoved {
        /// Tab reference.
        tab: TabRef,
    },
    /// Another extension took a tab's debugger.
    #[serde(rename = "tab.paused")]
    TabPaused {
        /// Tab reference.
        tab: TabRef,
        /// Error code calls on the tab get.
        reason: ErrorCode,
        /// Extension that took the debugger.
        blocker: Option<ExtensionId>,
    },
    /// A paused tab is attached again.
    #[serde(rename = "tab.resumed")]
    TabResumed {
        /// Tab reference.
        tab: TabRef,
    },
    /// The person stopped the session.
    #[serde(rename = "session.stopped")]
    SessionStopped {
        /// Session id.
        session: SessionId,
    },
    /// The person resumed the session.
    #[serde(rename = "session.resumed")]
    SessionResumed {
        /// Session id.
        session: SessionId,
    },
    /// The person approved a site.
    #[serde(rename = "site.approved")]
    SiteApproved {
        /// Site origin.
        origin: Origin,
    },
    /// The extension cancelled a download.
    #[serde(rename = "download.blocked")]
    DownloadBlocked {
        /// Tab that started it.
        tab: Option<TabRef>,
    },
    /// Desktop decided an action.
    #[serde(rename = "action.decided")]
    ActionDecided(ActionRecord),
    /// Desktop asked the person for a consent.
    #[serde(rename = "consent.pending")]
    ConsentPending {
        /// Tab.
        tab: TabRef,
        /// The request.
        consent: ConsentId,
    },
    /// The model called a tool.
    #[serde(rename = "tool.call")]
    ToolCall {
        /// Operation.
        tool: Option<Op>,
        /// Target tab.
        tab: Option<TabRef>,
        /// Origin of an accepted result, else the tab origin at the call.
        origin: Option<Origin>,
        /// Result.
        outcome: Outcome,
    },
}

impl ActionName {
    /// The name of `action`.
    pub fn of(action: &ActionArgs) -> Self {
        match action {
            ActionArgs::Click(_) => Self::Click,
            ActionArgs::Type(_) => Self::Type,
            ActionArgs::Select(_) => Self::Select,
            ActionArgs::PressKey(_) => Self::PressKey,
            ActionArgs::Hover(_) => Self::Hover,
            ActionArgs::Wait(_) => Self::Wait,
            ActionArgs::DialogRespond(_) => Self::DialogRespond,
            ActionArgs::Upload(_) => Self::Upload,
            ActionArgs::Navigate(_) => Self::Navigate,
            ActionArgs::CloseTab(_) => Self::CloseTab,
            ActionArgs::ClickPoint(_) => Self::ClickPoint,
            ActionArgs::TypeFocus(_) => Self::TypeFocus,
            ActionArgs::PressChord(_) => Self::PressChord,
        }
    }
}

impl ActionRecord {
    /// Sizes of `action`.
    pub fn sizes(action: &ActionArgs) -> (Option<u32>, Option<u32>, Option<u64>) {
        let count = |n: usize| Some(u32::try_from(n).unwrap_or(u32::MAX));
        match action {
            ActionArgs::Type(args) => (count(args.text.chars().count()), None, None),
            ActionArgs::TypeFocus(args) => (count(args.text.chars().count()), None, None),
            ActionArgs::Upload(args) => (
                None,
                count(args.files.len()),
                Some(args.files.iter().map(|f| f.bytes).sum()),
            ),
            _ => (None, None, None),
        }
    }
}

/// One journal record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// When it happened.
    pub ts: Timestamp,
    /// Project.
    #[serde(deserialize_with = "nullable")]
    pub project: Option<ProjectName>,
    /// What happened.
    pub event: Event,
}

/// A line that is not a valid record.
#[derive(Debug)]
pub struct DecodeError(serde_json::Error);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid journal record at column {}", self.0.column())
    }
}

impl std::error::Error for DecodeError {}

/// Encodes a record.
pub fn encode(record: &Record) -> String {
    serde_json::to_string(record)
        .unwrap_or_else(|_| unreachable!("records hold only strings, numbers and booleans"))
}

/// Decodes a record.
pub fn decode(line: &str) -> Result<Record, DecodeError> {
    serde_json::from_str(line).map_err(DecodeError)
}

macro_rules! string_serde {
    ($name:ident) => {
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::new(text).map_err(serde::de::Error::custom)
            }
        }
    };
}

string_serde!(Timestamp);
string_serde!(ProjectName);

impl Serialize for Outcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Ok => serializer.serialize_str("ok"),
            Self::Error(code) => code.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Outcome {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        match text.as_str() {
            "ok" => Ok(Self::Ok),
            other => ErrorCode::from_wire(other)
                .map(Self::Error)
                .ok_or_else(|| serde::de::Error::custom("unknown outcome")),
        }
    }
}

fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

fn is_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(body) = text.strip_suffix('Z') else {
        return false;
    };
    let (main, fraction) = match body.split_once('.') {
        Some((main, fraction)) => (main, Some(fraction)),
        None => (body, None),
    };
    let shape_ok = main.len() == 19
        && main.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        });
    let fraction_ok = fraction
        .is_none_or(|f| (1..=9).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_digit()));
    shape_ok && fraction_ok && bytes.len() <= 30
}

fn is_project_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=63).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use speedwave_browser_protocol::BrowserBrand;

    fn ok<T, E: fmt::Debug>(result: Result<T, E>) -> T {
        result.unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn samples() -> Vec<Record> {
        let ts = ok(Timestamp::new("2026-12-10T08:15:30.123Z"));
        let project = Some(ok(ProjectName::new("demo")));
        let tab = ok(TabRef::new("t1"));
        let origin = ok(Origin::new("https://example.com"));
        let session = ok(SessionId::new("s1"));
        let pairing_id = PairingId::new([7u8; 16]);
        let events = vec![
            (
                None,
                Event::BridgeListening {
                    mode: BindMode::Ipv6,
                },
            ),
            (
                None,
                Event::BridgeListening {
                    mode: BindMode::Ipv4Fallback,
                },
            ),
            (
                None,
                Event::PairingCreated {
                    pairing_id,
                    browser: BrowserInfo {
                        brand: ok(BrowserBrand::new("Google Chrome")),
                        major: 140,
                    },
                },
            ),
            (
                None,
                Event::PairingRevoked {
                    pairing_id,
                    by: RevokedBy::Extension,
                },
            ),
            (
                project.clone(),
                Event::SessionOpened {
                    session: session.clone(),
                },
            ),
            (
                project.clone(),
                Event::SessionClosed {
                    session,
                    reason: SessionCloseReason::ProjectChanged,
                },
            ),
            (
                project.clone(),
                Event::TabAdded {
                    tab: tab.clone(),
                    origin: origin.clone(),
                },
            ),
            (project.clone(), Event::TabRemoved { tab: tab.clone() }),
            (
                project.clone(),
                Event::TabPaused {
                    tab: tab.clone(),
                    reason: ErrorCode::BlockedByOtherExtension,
                    blocker: Some(ok(ExtensionId::new("idfhaokoogcmdgjaippibfcflfaoafda"))),
                },
            ),
            (
                project.clone(),
                Event::TabPaused {
                    tab: tab.clone(),
                    reason: ErrorCode::BlockedByOtherExtension,
                    blocker: None,
                },
            ),
            (project.clone(), Event::TabResumed { tab: tab.clone() }),
            (
                project.clone(),
                Event::SessionStopped {
                    session: ok(SessionId::new("s1")),
                },
            ),
            (
                project.clone(),
                Event::SessionResumed {
                    session: ok(SessionId::new("s1")),
                },
            ),
            (
                project.clone(),
                Event::ToolCall {
                    tool: Some(Op::ReadPage),
                    tab: Some(tab),
                    origin: Some(origin),
                    outcome: Outcome::Ok,
                },
            ),
            (
                project.clone(),
                Event::SiteApproved {
                    origin: ok(Origin::new("https://docs.example.com")),
                },
            ),
            (
                project.clone(),
                Event::DownloadBlocked {
                    tab: Some(ok(TabRef::new("t2"))),
                },
            ),
            (project.clone(), Event::DownloadBlocked { tab: None }),
            (
                project.clone(),
                Event::ToolCall {
                    tool: Some(Op::Navigate),
                    tab: Some(ok(TabRef::new("t2"))),
                    origin: Some(ok(Origin::new("https://docs.example.com"))),
                    outcome: Outcome::Error(ErrorCode::UrlNotFromPage),
                },
            ),
            (
                project.clone(),
                Event::ToolCall {
                    tool: None,
                    tab: None,
                    origin: None,
                    outcome: Outcome::Error(ErrorCode::UnknownOp),
                },
            ),
            (project.clone(), Event::ActionDecided(typed_record())),
            (
                project.clone(),
                Event::ActionDecided(ActionRecord {
                    action: ActionName::Upload,
                    action_kind: ActionKind::Upload,
                    consent: None,
                    decision: Some(DecisionSource::Trusted),
                    text_length: None,
                    files: Some(2),
                    bytes: Some(52_311),
                    ..typed_record()
                }),
            ),
            (
                project,
                Event::ConsentPending {
                    tab: ok(TabRef::new("t1")),
                    consent: ok(ConsentId::new("k1")),
                },
            ),
        ];
        events
            .into_iter()
            .map(|(project, event)| Record {
                ts: ts.clone(),
                project,
                event,
            })
            .collect()
    }

    fn typed_record() -> ActionRecord {
        ActionRecord {
            action: ActionName::Type,
            action_kind: ActionKind::Input,
            tab: ok(TabRef::new("t1")),
            origin: ok(Origin::new("https://jira.example.com")),
            consent: Some(ok(ConsentId::new("k1"))),
            decision: Some(DecisionSource::Once),
            digest: Digest::new([7; 32]),
            text_length: Some(14),
            files: None,
            bytes: None,
        }
    }

    #[test]
    fn a_decision_record_carries_sizes_and_the_digest_and_no_value() {
        assert_eq!(
            encode(&samples()[19]),
            "{\"ts\":\"2026-12-10T08:15:30.123Z\",\"project\":\"demo\",\"event\":{\"kind\":\"action.decided\",\"action\":\"type\",\"action_kind\":\"input\",\"tab\":\"t1\",\"origin\":\"https://jira.example.com\",\"consent\":\"k1\",\"decision\":\"once\",\"digest\":\"BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc\",\"text_length\":14,\"files\":null,\"bytes\":null}}"
        );
        assert_eq!(
            encode(&samples()[21]),
            "{\"ts\":\"2026-12-10T08:15:30.123Z\",\"project\":\"demo\",\"event\":{\"kind\":\"consent.pending\",\"tab\":\"t1\",\"consent\":\"k1\"}}"
        );
        for source in ["once", "task", "trusted", "relaxed", "user_step", "denied"] {
            assert!(serde_json::from_str::<DecisionSource>(&format!("\"{source}\"")).is_ok());
        }
    }

    #[test]
    fn the_sizes_of_an_action_are_counts_only() {
        use speedwave_browser_protocol::{LinkRef, TypeArgs, UploadArgs, UploadFile};
        let element = ok(LinkRef::new("e40"));
        let typed = ActionArgs::Type(TypeArgs {
            element: element.clone(),
            text: "Zażółć".into(),
            replace: false,
        });
        assert_eq!(ActionName::of(&typed), ActionName::Type);
        assert_eq!(ActionRecord::sizes(&typed), (Some(6), None, None));
        let upload = ActionArgs::Upload(UploadArgs {
            element,
            files: vec![
                UploadFile {
                    path: "/p/a".into(),
                    bytes: 10,
                },
                UploadFile {
                    path: "/p/b".into(),
                    bytes: 5,
                },
            ],
        });
        assert_eq!(ActionRecord::sizes(&upload), (None, Some(2), Some(15)));
    }

    #[test]
    fn a_screen_action_is_journalled_under_its_own_name_and_typing_into_the_focus_by_its_length() {
        use speedwave_browser_protocol::{Chord, ClickPointArgs, PressChordArgs, TypeFocusArgs};
        let typed = ActionArgs::TypeFocus(TypeFocusArgs {
            text: "Łódź\t12".into(),
        });
        assert_eq!(ActionRecord::sizes(&typed), (Some(7), None, None));
        let named = [
            ActionArgs::ClickPoint(ClickPointArgs {
                coordinate: [812, 433],
                click_count: 1,
                modifiers: vec![],
            }),
            typed,
            ActionArgs::PressChord(PressChordArgs {
                key: Chord::CtrlB,
                repeat: 1,
            }),
        ]
        .iter()
        .map(|action| serde_json::to_string(&ActionName::of(action)).unwrap_or_default())
        .collect::<Vec<_>>();
        assert_eq!(
            named,
            ["\"click_point\"", "\"type_focus\"", "\"press_chord\""]
        );
    }

    #[test]
    fn every_record_round_trips_through_one_line() {
        for record in samples() {
            let line = encode(&record);
            assert!(!line.contains('\n'));
            assert_eq!(ok(decode(&line)), record);
        }
    }

    #[test]
    fn the_wire_shape_is_tagged_by_kind() {
        let line = encode(&samples()[13]);
        assert_eq!(
            line,
            "{\"ts\":\"2026-12-10T08:15:30.123Z\",\"project\":\"demo\",\"event\":{\"kind\":\"tool.call\",\"tool\":\"read_page\",\"tab\":\"t1\",\"origin\":\"https://example.com\",\"outcome\":\"ok\"}}"
        );
        assert!(encode(&samples()[18]).contains("\"outcome\":\"UNKNOWN_OP\""));
    }

    #[test]
    fn an_approval_names_the_origin_and_a_blocked_download_only_the_tab() {
        assert_eq!(
            encode(&samples()[14]),
            "{\"ts\":\"2026-12-10T08:15:30.123Z\",\"project\":\"demo\",\"event\":{\"kind\":\"site.approved\",\"origin\":\"https://docs.example.com\"}}"
        );
        assert_eq!(
            encode(&samples()[15]),
            "{\"ts\":\"2026-12-10T08:15:30.123Z\",\"project\":\"demo\",\"event\":{\"kind\":\"download.blocked\",\"tab\":\"t2\"}}"
        );
        assert!(encode(&samples()[16]).contains("\"tab\":null"));
        assert!(encode(&samples()[17]).contains("\"tool\":\"navigate\""));
        for line in [
            "{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":\"demo\",\"event\":{\"kind\":\"download.blocked\",\"tab\":\"t1\",\"url\":\"https://example.com/a.pdf\"}}",
            "{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":\"demo\",\"event\":{\"kind\":\"site.approved\",\"origin\":\"https://example.com/a\"}}",
        ] {
            assert!(decode(line).is_err(), "{line}");
        }
    }

    #[test]
    fn a_pause_record_names_the_blocker_and_no_page() {
        let line = encode(&samples()[8]);
        assert_eq!(
            line,
            "{\"ts\":\"2026-12-10T08:15:30.123Z\",\"project\":\"demo\",\"event\":{\"kind\":\"tab.paused\",\"tab\":\"t1\",\"reason\":\"BLOCKED_BY_OTHER_EXTENSION\",\"blocker\":\"idfhaokoogcmdgjaippibfcflfaoafda\"}}"
        );
        assert!(encode(&samples()[9]).contains("\"blocker\":null"));
        assert!(decode("{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":\"demo\",\"event\":{\"kind\":\"tab.paused\",\"tab\":\"t1\",\"reason\":\"BLOCKED_BY_OTHER_EXTENSION\",\"blocker\":null,\"origin\":\"https://example.com\"}}").is_err());
    }

    #[test]
    fn a_content_string_fits_no_field() {
        let sentinel = "SENTINEL-997-journal page text: https://example.com/path?q=secret#frag";
        for record in samples() {
            let line = encode(&record);
            let parsed: Value = ok(serde_json::from_str(&line));
            for pointer in string_leaves(&parsed, String::new()) {
                let mut injected = parsed.clone();
                if let Some(slot) = injected.pointer_mut(&pointer) {
                    *slot = Value::String(sentinel.into());
                }
                assert!(
                    decode(&injected.to_string()).is_err(),
                    "{pointer} of {line} accepts free text"
                );
            }
        }
    }

    #[test]
    fn an_extra_field_is_refused() {
        for line in [
            "{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":null,\"event\":{\"kind\":\"tab.removed\",\"tab\":\"t1\",\"title\":\"x\"}}",
            "{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":null,\"text\":\"x\",\"event\":{\"kind\":\"tab.removed\",\"tab\":\"t1\"}}",
            "{\"ts\":\"2026-12-10T08:15:30Z\",\"event\":{\"kind\":\"tab.removed\",\"tab\":\"t1\"}}",
            "{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":null,\"event\":{\"kind\":\"tab.added\",\"tab\":\"t1\",\"origin\":\"https://example.com/a\"}}",
        ] {
            assert!(decode(line).is_err(), "{line}");
        }
        assert!(decode("{\"ts\":\"2026-12-10T08:15:30Z\",\"project\":null,\"event\":{\"kind\":\"tab.removed\",\"tab\":\"t1\"}}").is_ok());
    }

    #[test]
    fn timestamps_and_project_names_follow_their_rules() {
        for good in [
            "2026-12-10T08:15:30Z",
            "2026-12-10T08:15:30.1Z",
            "2026-12-10T08:15:30.123456789Z",
        ] {
            assert!(Timestamp::new(good).is_ok(), "{good}");
        }
        for bad in [
            "2026-12-10T08:15:30+01:00",
            "2026-12-10 08:15:30Z",
            "2026-12-10T08:15:30.Z",
            "x",
        ] {
            assert!(Timestamp::new(bad).is_err(), "{bad}");
        }
        for good in ["demo", "0a", "a.b_c-d"] {
            assert!(ProjectName::new(good).is_ok(), "{good}");
        }
        for bad in ["", "Demo", "-a", "a b", &"a".repeat(64)] {
            assert!(ProjectName::new(bad).is_err(), "{bad}");
        }
    }

    fn string_leaves(value: &Value, at: String) -> Vec<String> {
        match value {
            Value::String(_) => vec![at],
            Value::Object(map) => map
                .iter()
                .flat_map(|(key, child)| string_leaves(child, format!("{at}/{key}")))
                .collect(),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .flat_map(|(i, child)| string_leaves(child, format!("{at}/{i}")))
                .collect(),
            _ => Vec::new(),
        }
    }
}
