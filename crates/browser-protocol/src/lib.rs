//! Protocol v1 between Speedwave Desktop and the browser extension.

mod action;
mod body;
mod codes;
mod consts;
mod crypto;
mod extension;
mod frame;
mod schema;
mod sites;
mod version;
mod wire;

pub use action::{
    ActionArgs, ClickArgs, ClickPointArgs, DialogRespondArgs, HoverArgs, Inconsistency,
    NavigateArgs, PressChordArgs, PressKeyArgs, SelectArgs, TypeArgs, TypeFocusArgs, UploadArgs,
    UploadFile, WaitArgs,
};
pub use body::{
    ActionOutput, AuthHelloBody, Body, BrowserInfo, ByeBody, ClosedTabOutput, ConsentAnswerBody,
    ConsentRequestBody, ControlChange, DesktopHelloBody, EmptyBody, ErrorBody, EventBody,
    ExtHelloBody, ExtPolicy, HostHelloBody, KeyTarget, Limits, ListTabsOutput, OpCallBody,
    OpCancelBody, OpCommitBody, OpOutput, OpPrepareBody, OpPreparedBody, OpResultBody,
    PairOfferBody, PairRequestBody, PairRevealBody, PairRevokeBody, PreparedReport,
    ProjectActiveBody, ProofBody, ReadPageOutput, ScreenshotOutput, SessionCloseBody,
    SessionOpenBody, SessionPagesBody, SessionPolicyBody, SessionRequestBody, SiteRequestBody,
    SkippedFrame, TabInfo, TabOutput, WaitOutput,
};
pub use codes::{
    ActionEffect, ActionKind, ByeReason, Channel, Chord, ConsentAnswer, ConsentMode, ControlState,
    DialogKind, Direction, ErrorCode, EventKind, FrameType, HistoryStep, Key, Level, Modifier,
    MouseButton, Op, ScrollDirection, SessionCloseReason, SitesMode, SkipReason, UserStep,
};
pub use consts::{
    ALLOWED_EXTENSION_IDS, BRIDGE_AUTH_HEADER, BRIDGE_LOCK_SUBDIR, BRIDGE_NAME, BROWSER_SUBDIR,
    CAPABILITY_ACT_SCREENSHOTS, CAPABILITY_LEVEL_ACT, CAPABILITY_LEVEL_BROWSE, HOST_BINARY,
    HOST_SUBDIR, MAX_CHORD_REPEAT, MAX_FRAME_TO_DESKTOP, MAX_FRAME_TO_EXTENSION,
    MAX_PAGE_PATTERN_CHARS, MAX_PAGE_TEXT_CHARS, MAX_PAGE_URL_CHARS, MAX_PREPARE_TTL_MS,
    MAX_SESSION_SENSITIVE_PAGES, MAX_SITE_RULES, MAX_SKIPPED_FRAMES, MAX_UPLOAD_BYTES,
    MAX_UPLOAD_FILES, NATIVE_HOST_NAME, PAIRING_WINDOW_SECS, PROTOCOL_CURRENT, PROTOCOL_PREVIOUS,
};
pub use crypto::{
    auth_transcript_hash, desktop_auth_proof, desktop_pairing, extension_auth_proof, instance_id,
    pair_done_proof, pair_transcript_hash, pairing_code, pairing_key, session_keys, PairTranscript,
    SessionKeys, INSTANCE_PURPOSE, PAIRING_ECDH_PURPOSE,
};
pub use extension::{extension_origin, is_unpacked_origin};
pub use frame::{Frame, FrameError, FrameReceiver, FrameSender};
pub use schema::protocol_schema;
pub use sites::{denied, SitesPolicy, FIXED_DENYLIST};
pub use speedwave_secure_channel::{
    commitment, proofs_match, verify_commitment, Bytes, Digest, DirectionKey, EcdhKeyPair,
    InvalidKey, InvalidValue, Nonce, PairingId, PairingKey, PairingKeyError, PublicKey,
    SharedSecret, VersionRange,
};
pub use version::{local_version_range, negotiate, UpdateSide};
pub use wire::{
    AxRole, BrowserBrand, ConsentId, ExtensionId, FrameId, InstallId, InstanceId, JpegImage,
    LinkRef, Origin, PagePattern, PageUrl, PrepareId, SessionId, Site, TabRef,
};
