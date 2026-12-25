use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::action::{ActionArgs, ScreenPoint};
use crate::codes::{
    ActionEffect, ActionKind, ByeReason, Channel, ConsentAnswer, ConsentMode, ControlState,
    DialogKind, ErrorCode, EventKind, FrameType, Level, Op, ScrollDirection, SessionCloseReason,
    SkipReason, UserStep,
};
use crate::consts::{
    MAX_FRAME_ORIGINS, MAX_OPTIONS, MAX_OPTION_CHARS, MAX_PAGE_TEXT_CHARS, MAX_PREPARE_TTL_MS,
    MAX_SESSION_SENSITIVE_PAGES, MAX_SITE_RULES, MAX_SKIPPED_FRAMES,
};
use crate::sites::SitesPolicy;
use crate::wire::{
    nullable, present, AxRole, BrowserBrand, Bytes, ConsentId, ExtensionId, InstallId, InstanceId,
    JpegImage, LinkRef, Origin, PagePattern, PageUrl, PrepareId, SessionId, TabRef,
};

/// Pairing id.
pub type PairingId = Bytes<16>;
/// Nonce.
pub type Nonce = Bytes<32>;
/// P-256 public key.
pub type PublicKey = Bytes<65>;
/// SHA-256 or HMAC value.
pub type Digest = Bytes<32>;
type ScreenRegion = [u16; 4];

const MAX_LABEL_CHARS: usize = 64;
const MAX_HOST_ORIGIN_CHARS: usize = 256;
const MAX_TITLE_CHARS: usize = 512;
const MAX_TARGET_NAME_CHARS: usize = 512;
const MAX_CONTROL_STATES: usize = 2;

/// Frame limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// To the extension, in bytes.
    pub max_frame_to_extension: u64,
    /// To Desktop, in bytes.
    pub max_frame_to_desktop: u64,
}

/// Browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowserInfo {
    /// Brand.
    pub brand: BrowserBrand,
    /// Major version.
    pub major: u32,
}

/// Enterprise policy state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtPolicy {
    /// Managed by an administrator.
    pub managed: bool,
}

/// Body of `host.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostHelloBody {
    /// Host version.
    pub host_version: String,
    /// Caller origin.
    #[schemars(length(max = MAX_HOST_ORIGIN_CHARS))]
    pub origin: String,
}

/// Body of `desktop.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesktopHelloBody {
    /// Lowest protocol version.
    pub protocol_min: u32,
    /// Highest protocol version.
    pub protocol_max: u32,
    /// Desktop version.
    pub desktop_version: String,
    /// Capabilities.
    pub capabilities: Vec<String>,
    /// Desktop nonce.
    pub desktop_nonce: Nonce,
    /// Instance id.
    pub instance: InstanceId,
    /// Frame limits.
    pub limits: Limits,
}

/// Body of `ext.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtHelloBody {
    /// Lowest protocol version.
    pub protocol_min: u32,
    /// Highest protocol version.
    pub protocol_max: u32,
    /// Extension version.
    pub ext_version: String,
    /// Release channel.
    pub channel: Channel,
    /// Capabilities.
    pub capabilities: Vec<String>,
    /// Install id.
    pub ext_install_id: InstallId,
    /// Pairing id.
    #[serde(deserialize_with = "nullable")]
    pub pairing_id: Option<PairingId>,
    /// Browser.
    pub browser: BrowserInfo,
    /// Frame limits.
    pub limits: Limits,
    /// Enterprise policy state.
    pub policy: ExtPolicy,
    /// Halted.
    pub halted: bool,
    /// Lost sessions.
    pub lost_sessions: Vec<SessionId>,
}

/// Body of `pair.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRequestBody {
    /// Commitment.
    pub commitment: Digest,
}

/// Body of `pair.offer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairOfferBody {
    /// Pairing id.
    pub pairing_id: PairingId,
    /// Desktop public key.
    pub desktop_pub: PublicKey,
    /// Pairing nonce.
    pub pair_nonce: Nonce,
}

/// Body of `pair.reveal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRevealBody {
    /// Extension public key.
    pub ext_pub: PublicKey,
    /// Extension pairing nonce.
    pub ext_nonce: Nonce,
    /// Profile label.
    #[schemars(length(max = MAX_LABEL_CHARS))]
    pub label: String,
}

/// Body of `pair.done`, `auth.challenge` and `auth.response`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProofBody {
    /// Proof.
    pub proof: Digest,
}

/// Body of `pair.revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRevokeBody {
    /// Pairing id.
    pub pairing_id: PairingId,
}

/// Body of `auth.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthHelloBody {
    /// Pairing id.
    pub pairing_id: PairingId,
    /// Extension nonce.
    pub ext_nonce: Nonce,
}

/// Body of `auth.ok`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyBody {}

/// Body of `project.active`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectActiveBody {
    /// Project label.
    #[serde(deserialize_with = "nullable")]
    pub project_label: Option<String>,
}

/// Body of `session.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionRequestBody {
    /// Project label.
    pub project_label: String,
}

/// Body of `session.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionOpenBody {
    /// Project label.
    pub project_label: String,
    /// Access level.
    pub level: Level,
    /// Sites policy.
    pub sites: SitesPolicy,
    /// Consent mode, for display only.
    pub consent: ConsentMode,
}

/// Body of `session.policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionPolicyBody {
    /// Access level.
    pub level: Level,
    /// Sites policy.
    pub sites: SitesPolicy,
    /// Consent mode, for display only.
    pub consent: ConsentMode,
}

/// Body of `session.pages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionPagesBody {
    /// Sensitive pages.
    #[schemars(length(max = MAX_SESSION_SENSITIVE_PAGES))]
    pub sensitive_pages: Vec<PagePattern>,
    /// Show-actions switch.
    pub show_actions: bool,
    /// Sites where the agent works from screenshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = MAX_SITE_RULES), extend("x-optional" = true))]
    pub work_from_screenshots: Vec<Origin>,
}

/// Body of `site.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteRequestBody {
    /// The site to ask the person about.
    pub origin: Origin,
}

/// Body of `session.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionCloseBody {
    /// Reason.
    pub reason: SessionCloseReason,
}

/// Body of `op.call`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpCallBody {
    /// Operation.
    pub op: Op,
    /// Target tab.
    #[serde(deserialize_with = "nullable")]
    pub tab: Option<TabRef>,
    /// Text offset of the page to read.
    #[serde(deserialize_with = "nullable")]
    pub cursor: Option<u32>,
    /// Link to follow.
    #[serde(deserialize_with = "nullable")]
    pub link: Option<LinkRef>,
    /// Address to open.
    #[serde(deserialize_with = "nullable")]
    pub url: Option<PageUrl>,
    /// Scroll direction.
    #[serde(deserialize_with = "nullable")]
    pub direction: Option<ScrollDirection>,
    /// `url` is on a site the person approves first.
    #[serde(default, skip_serializing_if = "is_false")]
    #[schemars(extend("x-optional" = true))]
    pub new_site: bool,
    /// Point of the last screenshot to scroll at.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ScreenPoint", extend("x-optional" = true))]
    pub coordinate: Option<ScreenPoint>,
    /// Part of the last screenshot to enlarge.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ScreenRegion", extend("x-optional" = true))]
    pub region: Option<ScreenRegion>,
}

/// A listed tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabInfo {
    /// Tab reference.
    pub tab: TabRef,
    /// Page title.
    #[schemars(length(max = MAX_TITLE_CHARS))]
    pub title: String,
    /// Page origin.
    pub origin: Origin,
}

/// Result of `list_tabs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListTabsOutput {
    /// Tabs.
    pub tabs: Vec<TabInfo>,
}

/// Result of `read_page`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadPageOutput {
    /// Tab read.
    pub tab: TabRef,
    /// Page origin.
    pub origin: Origin,
    /// Page text.
    #[schemars(length(max = MAX_PAGE_TEXT_CHARS))]
    pub text: String,
    /// Text offset of the next page.
    #[serde(deserialize_with = "nullable")]
    pub cursor: Option<u32>,
    /// Frames left out.
    #[schemars(length(max = MAX_SKIPPED_FRAMES))]
    pub skipped_frames: Vec<SkippedFrame>,
    /// Frame origins read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = MAX_FRAME_ORIGINS), extend("x-optional" = true))]
    pub frame_origins: Vec<Origin>,
}

/// A frame `read_page` left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkippedFrame {
    /// Frame origin.
    #[serde(deserialize_with = "nullable")]
    pub origin: Option<Origin>,
    /// Reason.
    pub reason: SkipReason,
}

/// Result of `screenshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotOutput {
    /// Tab captured.
    pub tab: TabRef,
    /// Page origin.
    pub origin: Origin,
    /// Image.
    pub image: JpegImage,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Painted-over rectangles.
    pub masked: u32,
    /// Origins of the frames on the image.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = MAX_FRAME_ORIGINS), extend("x-optional" = true))]
    pub frame_origins: Vec<Origin>,
}

/// Result of `navigate`, `open_tab` and `scroll`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabOutput {
    /// Tab.
    pub tab: TabRef,
    /// Page origin.
    pub origin: Origin,
}

/// Result of `close_tab`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClosedTabOutput {
    /// Tab closed.
    pub tab: TabRef,
}

/// Action result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionOutput {
    /// Tab.
    pub tab: TabRef,
    /// Page origin.
    pub origin: Origin,
    /// Effect.
    pub effect: ActionEffect,
    /// Selected options.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(max = MAX_OPTIONS), inner(length(max = MAX_OPTION_CHARS)))]
    pub selected: Option<Vec<String>>,
    /// Dialog kind.
    #[serde(deserialize_with = "nullable")]
    pub dialog: Option<DialogKind>,
    /// Key target.
    #[serde(deserialize_with = "nullable")]
    pub target: Option<KeyTarget>,
    /// Length before.
    #[serde(deserialize_with = "nullable")]
    pub length_before: Option<u32>,
    /// Length after.
    #[serde(deserialize_with = "nullable")]
    pub length_after: Option<u32>,
    /// Origin of the document at the point.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Origin", extend("x-optional" = true))]
    pub frame_origin: Option<Origin>,
    /// Control state around a click.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ControlChange", extend("x-optional" = true))]
    pub control: Option<ControlChange>,
}

/// Control state around a click.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ControlChange {
    /// States before.
    #[schemars(length(max = MAX_CONTROL_STATES))]
    pub before: Vec<ControlState>,
    /// States after.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(max = MAX_CONTROL_STATES))]
    pub after: Option<Vec<ControlState>>,
}

/// Key target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyTarget {
    /// Role.
    pub role: AxRole,
    /// Name.
    #[schemars(length(max = MAX_TARGET_NAME_CHARS))]
    pub name: String,
}

/// Wait result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitOutput {
    /// Tab.
    pub tab: TabRef,
    /// Condition met.
    pub met: bool,
}

/// Operation output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OpOutput {
    /// Result of `list_tabs`.
    ListTabs(ListTabsOutput),
    /// Result of `read_page`.
    ReadPage(ReadPageOutput),
    /// Result of `screenshot`.
    Screenshot(ScreenshotOutput),
    /// Result of `navigate`, `open_tab` and `scroll`.
    Tab(TabOutput),
    /// Result of `close_tab`.
    ClosedTab(ClosedTabOutput),
    /// Action result.
    Action(ActionOutput),
    /// Wait result.
    Wait(WaitOutput),
}

/// Body of `op.result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpResultBody {
    /// Output.
    #[serde(deserialize_with = "nullable")]
    pub result: Option<OpOutput>,
    /// Error code.
    #[serde(deserialize_with = "nullable")]
    pub error: Option<ErrorCode>,
}

/// Body of `op.prepare`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpPrepareBody {
    /// Prepared action id.
    pub prepare_id: PrepareId,
    /// Target tab.
    pub tab: TabRef,
    /// Action.
    pub action: ActionArgs,
    /// Validity in milliseconds.
    #[schemars(range(min = 1, max = MAX_PREPARE_TTL_MS))]
    pub ttl_ms: u32,
}

/// Body of `op.prepared`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpPreparedBody {
    /// Prepared action id.
    pub prepare_id: PrepareId,
    /// Classification report.
    #[serde(deserialize_with = "nullable")]
    pub report: Option<PreparedReport>,
    /// Error code.
    #[serde(deserialize_with = "nullable")]
    pub error: Option<ErrorCode>,
}

/// Classification report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreparedReport {
    /// Action kind.
    pub kind: ActionKind,
    /// User step.
    #[serde(deserialize_with = "nullable")]
    pub user_step: Option<UserStep>,
    /// Page origin.
    pub top_origin: Origin,
    /// Frame origin.
    pub frame_origin: Origin,
    /// Destination origin.
    #[serde(deserialize_with = "nullable")]
    pub destination_origin: Option<Origin>,
    /// Basis digest.
    pub basis_digest: Digest,
    /// Action digest.
    pub action_digest: Digest,
    /// Label of the field that decided the user step.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(
        with = "String",
        length(max = MAX_TARGET_NAME_CHARS),
        extend("x-optional" = true)
    )]
    pub step_field: Option<String>,
}

/// Body of `op.commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpCommitBody {
    /// Prepared action id.
    pub prepare_id: PrepareId,
    /// Action digest.
    pub action_digest: Digest,
}

/// Body of `op.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpCancelBody {
    /// Prepared action id.
    pub prepare_id: PrepareId,
}

/// Body of `consent.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsentRequestBody {
    /// Consent id.
    pub consent_id: ConsentId,
    /// Prepared action id.
    pub prepare_id: PrepareId,
    /// Action digest.
    pub action_digest: Digest,
    /// Task answer offered.
    pub task_allowed: bool,
}

/// Body of `consent.answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsentAnswerBody {
    /// Consent id.
    pub consent_id: ConsentId,
    /// Action digest.
    pub action_digest: Digest,
    /// Answer.
    pub answer: ConsentAnswer,
}

/// Body of `event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventBody {
    /// Event kind.
    pub kind: EventKind,
    /// Tab.
    #[serde(deserialize_with = "nullable")]
    pub tab: Option<TabRef>,
    /// Origin.
    #[serde(deserialize_with = "nullable")]
    pub origin: Option<Origin>,
    /// Page title.
    #[serde(deserialize_with = "nullable")]
    #[schemars(length(max = MAX_TITLE_CHARS))]
    pub title: Option<String>,
    /// Extension that took the debugger.
    #[serde(deserialize_with = "nullable")]
    pub blocker: Option<ExtensionId>,
}

/// Body of `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErrorBody {
    /// Error code.
    pub code: ErrorCode,
}

/// Body of `bye`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ByeBody {
    /// Reason.
    pub reason: ByeReason,
}

macro_rules! bodies {
    ($($variant:ident($ty:ty),)+) => {
        /// A frame body.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Body {
            $(#[doc = stringify!($variant)] $variant($ty),)+
        }

        impl Body {
            /// The frame type.
            pub fn frame_type(&self) -> FrameType {
                match self {
                    $(Self::$variant(_) => FrameType::$variant,)+
                }
            }

            pub(crate) fn parse(frame_type: FrameType, text: &str) -> Result<Self, serde_json::Error> {
                match frame_type {
                    $(FrameType::$variant => serde_json::from_str::<$ty>(text).map(Self::$variant),)+
                }
            }

            pub(crate) fn to_text(&self) -> Result<String, serde_json::Error> {
                match self {
                    $(Self::$variant(body) => serde_json::to_string(body),)+
                }
            }

            pub(crate) fn schemas(generator: &mut SchemaGenerator) -> Vec<(FrameType, Schema)> {
                vec![$((FrameType::$variant, generator.subschema_for::<$ty>()),)+]
            }
        }
    };
}

bodies! {
    HostHello(HostHelloBody),
    DesktopHello(DesktopHelloBody),
    ExtHello(ExtHelloBody),
    PairRequest(PairRequestBody),
    PairOffer(PairOfferBody),
    PairReveal(PairRevealBody),
    PairDone(ProofBody),
    PairRevoke(PairRevokeBody),
    AuthHello(AuthHelloBody),
    AuthChallenge(ProofBody),
    AuthResponse(ProofBody),
    AuthOk(EmptyBody),
    ProjectActive(ProjectActiveBody),
    SessionRequest(SessionRequestBody),
    SessionOpen(SessionOpenBody),
    SessionPolicy(SessionPolicyBody),
    SessionPages(SessionPagesBody),
    SessionStop(EmptyBody),
    SessionClose(SessionCloseBody),
    OpCall(OpCallBody),
    OpResult(OpResultBody),
    OpPrepare(OpPrepareBody),
    OpPrepared(OpPreparedBody),
    OpCommit(OpCommitBody),
    OpCancel(OpCancelBody),
    ConsentRequest(ConsentRequestBody),
    ConsentAnswer(ConsentAnswerBody),
    SiteRequest(SiteRequestBody),
    Event(EventBody),
    Error(ErrorBody),
    Bye(ByeBody),
}

impl Body {
    pub(crate) fn hello_range(&self) -> Option<(u32, u32)> {
        match self {
            Self::DesktopHello(b) => Some((b.protocol_min, b.protocol_max)),
            Self::ExtHello(b) => Some((b.protocol_min, b.protocol_max)),
            _ => None,
        }
    }

    pub(crate) fn is_consistent(&self) -> bool {
        match self {
            Self::HostHello(b) => b.origin.chars().count() <= MAX_HOST_ORIGIN_CHARS,
            Self::DesktopHello(b) => b.protocol_min <= b.protocol_max,
            Self::ExtHello(b) => b.protocol_min <= b.protocol_max,
            Self::PairReveal(b) => b.label.chars().count() <= MAX_LABEL_CHARS,
            Self::SessionOpen(b) => b.sites.is_consistent(),
            Self::SessionPolicy(b) => b.sites.is_consistent(),
            Self::SessionPages(b) => {
                b.sensitive_pages.len() <= MAX_SESSION_SENSITIVE_PAGES
                    && b.work_from_screenshots.len() <= MAX_SITE_RULES
            }
            Self::OpCall(b) => b.is_consistent(),
            Self::OpResult(b) => {
                b.result.is_some() != b.error.is_some()
                    && match &b.result {
                        Some(OpOutput::ListTabs(list)) => {
                            list.tabs.iter().all(|t| title_fits(&t.title))
                        }
                        Some(OpOutput::ReadPage(page)) => {
                            page.text.chars().count() <= MAX_PAGE_TEXT_CHARS
                                && page.skipped_frames.len() <= MAX_SKIPPED_FRAMES
                                && page.frame_origins.len() <= MAX_FRAME_ORIGINS
                        }
                        Some(OpOutput::Screenshot(shot)) => {
                            shot.frame_origins.len() <= MAX_FRAME_ORIGINS
                        }
                        Some(OpOutput::Action(action)) => {
                            action.selected.as_ref().is_none_or(|s| {
                                s.len() <= MAX_OPTIONS
                                    && s.iter().all(|o| o.chars().count() <= MAX_OPTION_CHARS)
                            }) && action.control.as_ref().is_none_or(ControlChange::fits)
                        }
                        _ => true,
                    }
            }
            Self::OpPrepare(b) => b.is_consistent(),
            Self::OpPrepared(b) => {
                b.report.is_some() != b.error.is_some()
                    && b.report.as_ref().is_none_or(|r| {
                        r.step_field
                            .as_ref()
                            .is_none_or(|f| f.chars().count() <= MAX_TARGET_NAME_CHARS)
                    })
            }
            Self::Event(b) => b.is_consistent(),
            _ => true,
        }
    }
}

impl ControlChange {
    fn fits(&self) -> bool {
        self.before.len() <= MAX_CONTROL_STATES
            && self
                .after
                .as_ref()
                .is_none_or(|after| after.len() <= MAX_CONTROL_STATES)
    }
}

impl OpCallBody {
    fn is_consistent(&self) -> bool {
        let given = (
            self.tab.is_some(),
            self.cursor.is_some(),
            self.link.is_some(),
            self.url.is_some(),
            self.direction.is_some(),
        );
        if self.new_site && self.url.is_none() {
            return false;
        }
        if self.coordinate.is_some() && self.op != Op::Scroll {
            return false;
        }
        if let Some([x0, y0, x1, y1]) = self.region {
            if self.op != Op::Screenshot || x1 <= x0 || y1 <= y0 {
                return false;
            }
        }
        match self.op {
            Op::ListTabs => given == (false, false, false, false, false),
            Op::ReadPage => matches!(given, (true, _, false, false, false)),
            Op::Screenshot | Op::CloseTab => given == (true, false, false, false, false),
            Op::Navigate => matches!(
                given,
                (true, false, true, false, false) | (true, false, false, true, false)
            ),
            Op::OpenTab => given == (true, false, true, false, false),
            Op::Scroll => given == (true, false, false, false, true),
        }
    }
}

impl EventBody {
    fn is_consistent(&self) -> bool {
        let title_ok = match &self.title {
            None => true,
            Some(title) => self.kind == EventKind::TabAdded && title_fits(title),
        };
        let shape_ok = match self.kind {
            EventKind::SiteApproved | EventKind::SiteDenied => {
                self.tab.is_none() && self.origin.is_some()
            }
            EventKind::ScreenshotsRequest => {
                self.tab.is_none() && self.origin.is_some() && self.blocker.is_none()
            }
            EventKind::NavNavigated => self.tab.is_some() && self.origin.is_some(),
            EventKind::ConsentPending | EventKind::ActionStarted => {
                self.tab.is_some() && self.origin.is_none() && self.blocker.is_none()
            }
            _ => true,
        };
        title_ok && shape_ok
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

fn title_fits(title: &str) -> bool {
    title.chars().count() <= MAX_TITLE_CHARS
}
