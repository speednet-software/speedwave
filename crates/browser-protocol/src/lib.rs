//! Protocol v1 of the channel between Speedwave Desktop and the browser extension: frames, versions, pairing and authentication.

mod body;
mod codes;
mod consts;
mod crypto;
mod frame;
mod schema;
mod version;
mod wire;

pub use body::{
    AuthHelloBody, Body, BrowserInfo, ByeBody, DesktopHelloBody, Digest, EmptyBody, ErrorBody,
    EventBody, ExtHelloBody, ExtPolicy, HostHelloBody, Limits, ListTabsOutput, Nonce, OpCallBody,
    OpOutput, OpResultBody, PairOfferBody, PairRequestBody, PairRevealBody, PairRevokeBody,
    PairingId, ProofBody, PublicKey, ReadPageOutput, SessionCloseBody, SessionOpenBody, TabInfo,
};
pub use codes::{
    ByeReason, Channel, Direction, ErrorCode, EventKind, FrameType, Level, Op, SessionCloseReason,
};
pub use consts::{
    ALLOWED_EXTENSION_IDS, BRIDGE_AUTH_HEADER, BRIDGE_LOCK_SUBDIR, BRIDGE_NAME, BROWSER_SUBDIR,
    HOST_BINARY, HOST_SUBDIR, MAX_FRAME_TO_DESKTOP, MAX_FRAME_TO_EXTENSION, NATIVE_HOST_NAME,
    PROTOCOL_CURRENT, PROTOCOL_PREVIOUS,
};
pub use crypto::{
    auth_transcript_hash, commitment, desktop_auth_proof, extension_auth_proof, instance_id,
    pair_done_proof, pair_transcript_hash, pairing_code, pairing_key, proofs_match, session_keys,
    verify_commitment, DirectionKey, EcdhKeyPair, InvalidKey, PairTranscript, PairingKey,
    PairingKeyError, SessionKeys, SharedSecret, INSTANCE_PURPOSE, PAIRING_ECDH_PURPOSE,
};
pub use frame::{Frame, FrameError, FrameReceiver, FrameSender};
pub use schema::protocol_schema;
pub use version::{negotiate, UpdateSide, VersionRange};
pub use wire::{
    BrowserBrand, Bytes, FrameId, InstallId, InstanceId, InvalidValue, Origin, SessionId, TabRef,
};
