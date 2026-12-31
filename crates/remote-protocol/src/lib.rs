//! Protocol v1 between Speedwave Desktop and a remote client.

mod body;
mod codes;
mod consts;
mod crypto;
mod frame;
mod qr;
mod schema;
mod version;
mod wire;

pub use body::{
    AuthOkBody, Block, Body, ByeBody, ClientHelloBody, DeviceChangedBody, EffortSetBody, EmptyBody,
    ErrorBody, HistoryBody, HistoryPageBody, Message, MessageSendBody, ModelSetBody,
    PairRequestBody, ProjectInfo, ProjectsBody, ProofBody, Question, QuestionAnswerBody,
    QuestionOption, QueueSetBody, QueuedText, ServerHelloBody, SessionInfo, TabEventBody, TabInfo,
    TabOpenBody, TabOpenedBody, TabRefBody, TabSnapshotBody, ToolResult, TurnEvent,
};
pub use codes::{
    AnsweredOn, BlockKind, ByeReason, DeviceKind, Direction, ErrorCode, EventKind, FrameType,
    HelloMode, Level, PairMethod, QrKind, Role, Stage, TurnOrigin, TurnState,
};
pub use consts::{
    MAX_ANSWER_BYTES, MAX_DEVICE_NAME_CHARS, MAX_FRAME_BYTES, MAX_HANDSHAKE_FRAME_BYTES,
    MAX_HISTORY_PAGE, MAX_MESSAGE_BYTES, MAX_PAIRINGS, MAX_QR_ADDRS, MAX_QUESTIONS, MAX_SEQ,
    PAIRING_ECDH_PURPOSE, PAIRING_WINDOW_SECS, PROTOCOL_CURRENT, PROTOCOL_PREVIOUS,
};
pub use crypto::{
    auth_transcript_hash, desktop_pairing_key_pair, device_auth_proof, match_device_proof,
    pair_done_proof, pair_secret_proof, pair_transcript_hash, pairing_key, server_auth_proof,
    session_keys, PairTranscript, SessionKeys,
};
pub use frame::{Frame, FrameError, FrameReceiver, FrameSender};
pub use qr::{QrError, QrPayload};
pub use schema::protocol_schema;
pub use speedwave_secure_channel::{
    proofs_match, AeadKey, Bytes, Digest, EcdhKeyPair, EphemeralKeyPair, InvalidKey, InvalidValue,
    Nonce, PairSecret, PairingId, PairingKey, PairingKeyError, PublicKey, SharedSecret,
    VersionRange,
};
pub use version::{local_version_range, negotiate, UpdateSide};
pub use wire::{
    DeviceName, EffortLevel, FrameId, HistoryCursor, HostAddr, InstallId, MessageId, ModelId,
    ProjectName, TabId, ToolUseId,
};
