use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::codes::{
    ByeReason, Channel, ErrorCode, EventKind, FrameType, Level, Op, SessionCloseReason,
};
use crate::wire::{
    nullable, BrowserBrand, Bytes, InstallId, InstanceId, Origin, SessionId, TabRef,
};

/// Random pairing id, 16 bytes.
pub type PairingId = Bytes<16>;
/// A 32-byte nonce.
pub type Nonce = Bytes<32>;
/// An uncompressed SEC1 P-256 public key, 65 bytes.
pub type PublicKey = Bytes<65>;
/// An HMAC-SHA-256 or SHA-256 value, 32 bytes.
pub type Digest = Bytes<32>;

const MAX_LABEL_CHARS: usize = 64;
const MAX_HOST_ORIGIN_CHARS: usize = 256;

/// Frame size limits a side announces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Largest frame to the extension, in bytes.
    pub max_frame_to_extension: u64,
    /// Largest frame to Desktop, in bytes.
    pub max_frame_to_desktop: u64,
}

/// Browser the extension runs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowserInfo {
    /// Brand name.
    pub brand: BrowserBrand,
    /// Major version.
    pub major: u32,
}

/// Enterprise policy state the extension reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtPolicy {
    /// Whether an administrator manages the extension's policy.
    pub managed: bool,
}

/// Body of `host.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostHelloBody {
    /// Version of the native host binary.
    pub host_version: String,
    /// Caller origin Chrome passed to the host, for display only.
    #[schemars(length(max = MAX_HOST_ORIGIN_CHARS))]
    pub origin: String,
}

/// Body of `desktop.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesktopHelloBody {
    /// Lowest protocol version Desktop speaks.
    pub protocol_min: u32,
    /// Highest protocol version Desktop speaks.
    pub protocol_max: u32,
    /// Desktop version.
    pub desktop_version: String,
    /// Capabilities; an unknown one is ignored.
    pub capabilities: Vec<String>,
    /// Fresh Desktop nonce.
    pub desktop_nonce: Nonce,
    /// Install-scoped Desktop instance id.
    pub instance: InstanceId,
    /// Frame limits.
    pub limits: Limits,
}

/// Body of `ext.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtHelloBody {
    /// Lowest protocol version the extension speaks.
    pub protocol_min: u32,
    /// Highest protocol version the extension speaks.
    pub protocol_max: u32,
    /// Extension version.
    pub ext_version: String,
    /// Release channel.
    pub channel: Channel,
    /// Capabilities; an unknown one is ignored.
    pub capabilities: Vec<String>,
    /// Installation id of the extension.
    pub ext_install_id: InstallId,
    /// Pairing the extension holds, or null.
    #[serde(deserialize_with = "nullable")]
    pub pairing_id: Option<PairingId>,
    /// Browser.
    pub browser: BrowserInfo,
    /// Frame limits.
    pub limits: Limits,
    /// Enterprise policy state.
    pub policy: ExtPolicy,
    /// Whether the person halted the extension.
    pub halted: bool,
    /// Sessions the extension lost since the last connection.
    pub lost_sessions: Vec<SessionId>,
}

/// Body of `pair.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRequestBody {
    /// SHA-256 over `ext_pub` and `ext_nonce`.
    pub commitment: Digest,
}

/// Body of `pair.offer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairOfferBody {
    /// New pairing id.
    pub pairing_id: PairingId,
    /// Desktop public key.
    pub desktop_pub: PublicKey,
    /// Fresh pairing nonce.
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
    /// HMAC proof.
    pub proof: Digest,
}

/// Body of `pair.revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRevokeBody {
    /// Pairing to revoke.
    pub pairing_id: PairingId,
}

/// Body of `auth.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthHelloBody {
    /// Pairing the extension authenticates with.
    pub pairing_id: PairingId,
    /// Fresh extension nonce.
    pub ext_nonce: Nonce,
}

/// Body of `auth.ok` and `session.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyBody {}

/// Body of `session.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionOpenBody {
    /// Project name shown in the tab group.
    pub project_label: String,
    /// Access level.
    pub level: Level,
}

/// Body of `session.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionCloseBody {
    /// Why the session closed.
    pub reason: SessionCloseReason,
}

/// Body of `op.call`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpCallBody {
    /// Operation.
    pub op: Op,
    /// Target tab; null for `list_tabs`, set for `read_page`.
    #[serde(deserialize_with = "nullable")]
    pub tab: Option<TabRef>,
}

/// One tab of a `list_tabs` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabInfo {
    /// Tab reference.
    pub tab: TabRef,
    /// Page title.
    pub title: String,
    /// Page origin.
    pub origin: Origin,
}

/// Result of `list_tabs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListTabsOutput {
    /// Tabs of the session.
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
    pub text: String,
}

/// Result of an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OpOutput {
    /// Result of `list_tabs`.
    ListTabs(ListTabsOutput),
    /// Result of `read_page`.
    ReadPage(ReadPageOutput),
}

/// Body of `op.result`: exactly one of `result` and `error` is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpResultBody {
    /// Output, or null on error.
    #[serde(deserialize_with = "nullable")]
    pub result: Option<OpOutput>,
    /// Error code, or null on success.
    #[serde(deserialize_with = "nullable")]
    pub error: Option<ErrorCode>,
}

/// Body of `event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventBody {
    /// Event kind.
    pub kind: EventKind,
    /// Tab concerned, or null.
    #[serde(deserialize_with = "nullable")]
    pub tab: Option<TabRef>,
    /// Origin concerned, or null.
    #[serde(deserialize_with = "nullable")]
    pub origin: Option<Origin>,
    /// Page title, only with `tab.added`.
    #[serde(deserialize_with = "nullable")]
    pub title: Option<String>,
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
    /// Why the connection ends.
    pub reason: ByeReason,
}

macro_rules! bodies {
    ($($variant:ident($ty:ty),)+) => {
        /// A frame body, one variant per frame type.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Body {
            $(#[doc = stringify!($variant)] $variant($ty),)+
        }

        impl Body {
            /// The frame type this body belongs to.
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
    SessionRequest(EmptyBody),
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
                Op::ListTabs => b.tab.is_none(),
                Op::ReadPage => b.tab.is_some(),
            },
            Self::OpResult(b) => b.result.is_some() != b.error.is_some(),
            Self::Event(b) => b.title.is_none() || b.kind == EventKind::TabAdded,
            _ => true,
        }
    }
}
