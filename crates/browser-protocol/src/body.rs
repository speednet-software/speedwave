use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::codes::{
    ByeReason, Channel, ErrorCode, EventKind, FrameType, Level, Op, SessionCloseReason, SkipReason,
};
use crate::consts::{MAX_PAGE_TEXT_CHARS, MAX_SKIPPED_FRAMES};
use crate::wire::{
    nullable, BrowserBrand, Bytes, ExtensionId, InstallId, InstanceId, JpegImage, Origin,
    SessionId, TabRef,
};

/// Pairing id.
pub type PairingId = Bytes<16>;
/// Nonce.
pub type Nonce = Bytes<32>;
/// P-256 public key.
pub type PublicKey = Bytes<65>;
/// SHA-256 or HMAC value.
pub type Digest = Bytes<32>;

const MAX_LABEL_CHARS: usize = 64;
const MAX_HOST_ORIGIN_CHARS: usize = 256;
const MAX_TITLE_CHARS: usize = 512;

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
    SessionClose(SessionCloseBody),
    OpCall(OpCallBody),
    OpResult(OpResultBody),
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
            Self::OpCall(b) => match b.op {
                Op::ListTabs => b.tab.is_none() && b.cursor.is_none(),
                Op::ReadPage => b.tab.is_some(),
                Op::Screenshot => b.tab.is_some() && b.cursor.is_none(),
            },
            Self::OpResult(b) => {
                b.result.is_some() != b.error.is_some()
                    && match &b.result {
                        Some(OpOutput::ListTabs(list)) => {
                            list.tabs.iter().all(|t| title_fits(&t.title))
                        }
                        Some(OpOutput::ReadPage(page)) => {
                            page.text.chars().count() <= MAX_PAGE_TEXT_CHARS
                                && page.skipped_frames.len() <= MAX_SKIPPED_FRAMES
                        }
                        _ => true,
                    }
            }
            Self::Event(b) => match &b.title {
                None => true,
                Some(title) => b.kind == EventKind::TabAdded && title_fits(title),
            },
            _ => true,
        }
    }
}

fn title_fits(title: &str) -> bool {
    title.chars().count() <= MAX_TITLE_CHARS
}
