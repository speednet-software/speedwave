//! Protocol v1 between Speedwave Desktop and a remote client.

mod body;
mod codes;
mod consts;
mod qr;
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
pub use qr::{QrError, QrPayload};
pub use speedwave_secure_channel::{
    Bytes, Digest, InvalidValue, Nonce, PairingId, PublicKey, VersionRange,
};
pub use version::{local_version_range, negotiate, UpdateSide};
pub use wire::{
    DeviceName, EffortLevel, FrameId, HistoryCursor, HostAddr, InstallId, MessageId, ModelId,
    ProjectName, TabId, ToolUseId,
};
