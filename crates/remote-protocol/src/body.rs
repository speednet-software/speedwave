use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use speedwave_secure_channel::{nullable, Digest, Nonce, PairingId, PublicKey};

use crate::codes::{
    AnsweredOn, BlockKind, ByeReason, DeviceKind, ErrorCode, EventKind, FrameType, HelloMode,
    Level, PairMethod, Role, TurnOrigin, TurnState,
};
use crate::consts::{MAX_ANSWER_BYTES, MAX_HISTORY_PAGE, MAX_MESSAGE_BYTES, MAX_QUESTIONS};
use crate::wire::{
    DeviceName, EffortLevel, HistoryCursor, InstallId, MessageId, ModelId, ProjectName, TabId,
    ToolUseId,
};

fn text_within<'de, D: Deserializer<'de>>(deserializer: D, max: usize) -> Result<String, D::Error> {
    let text = String::deserialize(deserializer)?;
    if (1..=max).contains(&text.len()) {
        Ok(text)
    } else {
        Err(D::Error::custom(format!("text must have 1 to {max} bytes")))
    }
}

fn message_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    text_within(deserializer, MAX_MESSAGE_BYTES)
}

fn answer_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    text_within(deserializer, MAX_ANSWER_BYTES)
}

fn history_limit<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    let limit = usize::deserialize(deserializer)?;
    if (1..=MAX_HISTORY_PAGE).contains(&limit) {
        Ok(limit)
    } else {
        Err(D::Error::custom(format!(
            "limit must be 1 to {MAX_HISTORY_PAGE}"
        )))
    }
}

fn questions<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Question>, D::Error> {
    let questions = Vec::<Question>::deserialize(deserializer)?;
    if questions.len() <= MAX_QUESTIONS {
        Ok(questions)
    } else {
        Err(D::Error::custom(format!(
            "at most {MAX_QUESTIONS} questions"
        )))
    }
}

/// Body of `client.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClientHelloBody {
    /// Lowest protocol version.
    pub protocol_min: u32,
    /// Highest protocol version.
    pub protocol_max: u32,
    /// App version.
    pub app_version: String,
    /// Capabilities, unknown entries are ignored.
    pub capabilities: Vec<String>,
    /// Mode of the connection.
    pub mode: HelloMode,
    /// Pairing id, only when pairing.
    #[serde(deserialize_with = "nullable")]
    pub pairing_id: Option<PairingId>,
    /// Client nonce.
    pub client_nonce: Nonce,
    /// Ephemeral public key.
    pub eph_pub: PublicKey,
}

/// Body of `server.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServerHelloBody {
    /// Lowest protocol version.
    pub protocol_min: u32,
    /// Highest protocol version.
    pub protocol_max: u32,
    /// Server version.
    pub server_version: String,
    /// Capabilities, unknown entries are ignored.
    pub capabilities: Vec<String>,
    /// Server nonce.
    pub server_nonce: Nonce,
    /// Ephemeral public key.
    pub eph_pub: PublicKey,
}

/// Body of `pair.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRequestBody {
    /// Pairing method.
    pub method: PairMethod,
    /// Install id of the device.
    pub install_id: InstallId,
    /// Name of the device.
    pub device_name: DeviceName,
    /// Kind of the device.
    pub device_kind: DeviceKind,
    /// Public key of the device.
    pub device_pub: PublicKey,
    /// Proof of the QR secret.
    pub proof: Digest,
}

/// Body of `pair.done`, `auth.proof` and `auth.confirm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProofBody {
    /// Proof.
    pub proof: Digest,
}

/// Body of `auth.ok`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthOkBody {
    /// Level of the device.
    pub level: Level,
    /// Name of the computer.
    pub server_name: String,
}

/// Body of `projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsBody {
    /// Projects open to remote access.
    pub projects: Vec<ProjectInfo>,
}

/// Body of `tab.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabOpenBody {
    /// Project.
    pub project: ProjectName,
    /// Model, `null` for the default of the project.
    #[serde(deserialize_with = "nullable")]
    pub model: Option<ModelId>,
}

/// Body of `tab.close`, `tab.subscribe`, `tab.unsubscribe`, `tab.closed`, `queue.cancel` and `turn.stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabRefBody {
    /// Tab.
    pub tab_id: TabId,
}

/// Body of `tab.opened`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabOpenedBody {
    /// Project.
    pub project: ProjectName,
    /// Tab.
    pub tab_id: TabId,
}

/// Body of `tab.snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabSnapshotBody {
    /// Session of the tab.
    pub session: SessionInfo,
    /// Latest finished messages.
    pub messages: Vec<Message>,
    /// Cursor of the older messages.
    #[serde(deserialize_with = "nullable")]
    pub older: Option<HistoryCursor>,
    /// Events of the running turn.
    pub turn: Vec<TurnEvent>,
    /// The server shortened the content to fit the frame.
    pub truncated: bool,
}

/// Body of `history.page`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryPageBody {
    /// Tab.
    pub tab_id: TabId,
    /// Cursor to read before.
    pub before: HistoryCursor,
    /// Messages wanted.
    #[serde(deserialize_with = "history_limit")]
    #[schemars(range(min = 1, max = MAX_HISTORY_PAGE))]
    pub limit: usize,
}

/// Body of `history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryBody {
    /// Tab.
    pub tab_id: TabId,
    /// Messages of the page.
    pub messages: Vec<Message>,
    /// Cursor of the older messages.
    #[serde(deserialize_with = "nullable")]
    pub older: Option<HistoryCursor>,
}

/// Body of `tab.event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabEventBody {
    /// Tab.
    pub tab_id: TabId,
    /// Event.
    pub event: TurnEvent,
}

/// Body of `message.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageSendBody {
    /// Tab.
    pub tab_id: TabId,
    /// Text of the message.
    #[serde(deserialize_with = "message_text")]
    #[schemars(length(min = 1))]
    pub text: String,
}

/// Body of `queue.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueueSetBody {
    /// Tab.
    pub tab_id: TabId,
    /// Text to queue.
    #[serde(deserialize_with = "message_text")]
    #[schemars(length(min = 1))]
    pub text: String,
}

/// Body of `question.answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionAnswerBody {
    /// Tab.
    pub tab_id: TabId,
    /// Tool use that asked.
    pub tool_use_id: ToolUseId,
    /// Index of the question.
    pub question_index: u32,
    /// The answer.
    #[serde(deserialize_with = "answer_text")]
    #[schemars(length(min = 1))]
    pub answer: String,
}

/// Body of `model.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelSetBody {
    /// Tab.
    pub tab_id: TabId,
    /// Model.
    pub model: ModelId,
}

/// Body of `effort.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffortSetBody {
    /// Tab.
    pub tab_id: TabId,
    /// Effort level.
    pub level: EffortLevel,
}

/// Body of `device.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceChangedBody {
    /// Effective level of the device.
    pub level: Level,
}

/// Body of `projects.list` and `ok`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyBody {}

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

/// A project in `projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectInfo {
    /// Project name.
    pub name: ProjectName,
    /// Read-only mode is on.
    pub read_only: bool,
    /// Open tabs.
    pub tabs: Vec<TabInfo>,
}

/// A tab in `projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabInfo {
    /// Tab.
    pub tab_id: TabId,
    /// Title.
    pub title: String,
    /// Model.
    pub model: ModelId,
    /// State of the turn.
    pub turn: TurnState,
    /// A message waits in the queue.
    pub queued: bool,
}

/// State of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionInfo {
    /// Project.
    pub project: ProjectName,
    /// Tab.
    pub tab_id: TabId,
    /// Title.
    pub title: String,
    /// Model.
    pub model: ModelId,
    /// Effort level.
    pub effort: EffortLevel,
    /// Read-only mode is on.
    pub read_only: bool,
    /// State of the turn.
    pub turn: TurnState,
    /// The queued message.
    #[serde(deserialize_with = "nullable")]
    pub queued: Option<QueuedText>,
}

/// A finished message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Message {
    /// Message id.
    pub id: MessageId,
    /// Author.
    pub role: Role,
    /// Content.
    pub blocks: Vec<Block>,
}

/// A block of a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Block {
    /// Text.
    Text {
        /// The text.
        text: String,
    },
    /// Thinking.
    Thinking {
        /// The text.
        text: String,
    },
    /// Tool call.
    Tool {
        /// Tool use id.
        tool_id: ToolUseId,
        /// Tool name.
        name: String,
        /// Input as JSON text.
        input_json: String,
        /// Result, `null` while the tool runs.
        #[serde(deserialize_with = "nullable")]
        result: Option<ToolResult>,
    },
    /// Image, kept on the computer.
    Image {},
}

impl Block {
    /// The type of the block.
    pub fn kind(&self) -> BlockKind {
        match self {
            Self::Text { .. } => BlockKind::Text,
            Self::Thinking { .. } => BlockKind::Thinking,
            Self::Tool { .. } => BlockKind::Tool,
            Self::Image {} => BlockKind::Image,
        }
    }
}

/// Result of a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolResult {
    /// Output text.
    pub text: String,
    /// The tool failed.
    pub is_error: bool,
    /// The server shortened the text.
    pub truncated: bool,
}

/// A question of the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// Question text.
    pub question: String,
    /// Short header.
    pub header: String,
    /// Options.
    pub options: Vec<QuestionOption>,
    /// More than one option can be chosen.
    pub multi_select: bool,
}

/// An option of a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    /// Label.
    pub label: String,
    /// Value sent back as the answer.
    pub value: String,
}

/// The queued message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueuedText {
    /// Text.
    #[serde(deserialize_with = "message_text")]
    #[schemars(length(min = 1))]
    pub text: String,
}

/// An event of a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum TurnEvent {
    /// The turn started.
    #[serde(rename = "turn.started")]
    TurnStarted {
        /// Origin of the turn.
        origin: TurnOrigin,
    },
    /// A message was sent.
    #[serde(rename = "user.message")]
    UserMessage {
        /// The message.
        message: Message,
    },
    /// Text of the answer.
    #[serde(rename = "text")]
    Text {
        /// The text.
        text: String,
    },
    /// Thinking.
    #[serde(rename = "thinking")]
    Thinking {
        /// The text.
        text: String,
    },
    /// A tool started.
    #[serde(rename = "tool.started")]
    ToolStarted {
        /// Tool use id.
        tool_id: ToolUseId,
        /// Tool name.
        name: String,
    },
    /// Input of a tool.
    #[serde(rename = "tool.input")]
    ToolInput {
        /// Tool use id.
        tool_id: ToolUseId,
        /// Input as JSON text.
        input_json: String,
    },
    /// Result of a tool.
    #[serde(rename = "tool.result")]
    ToolResult {
        /// Tool use id.
        tool_id: ToolUseId,
        /// Output text.
        text: String,
        /// The tool failed.
        is_error: bool,
        /// The server shortened the text.
        truncated: bool,
    },
    /// The agent asks.
    #[serde(rename = "question.asked")]
    QuestionAsked {
        /// Tool use that asks.
        tool_use_id: ToolUseId,
        /// Questions.
        #[serde(deserialize_with = "questions")]
        #[schemars(length(max = MAX_QUESTIONS))]
        questions: Vec<Question>,
    },
    /// A question was answered.
    #[serde(rename = "question.answered")]
    QuestionAnswered {
        /// Tool use that asked.
        tool_use_id: ToolUseId,
        /// Index of the question.
        question_index: u32,
        /// Where it was answered.
        answered_on: AnsweredOn,
        /// Device that answered, `null` on the computer.
        #[serde(deserialize_with = "nullable")]
        device_name: Option<DeviceName>,
    },
    /// The queue changed.
    #[serde(rename = "queue.changed")]
    QueueChanged {
        /// The queued message.
        #[serde(deserialize_with = "nullable")]
        queued: Option<QueuedText>,
    },
    /// The session changed.
    #[serde(rename = "session.changed")]
    SessionChanged {
        /// The session.
        session: SessionInfo,
    },
    /// The turn failed.
    #[serde(rename = "turn.error")]
    TurnError {
        /// Error text.
        text: String,
        /// The turn ended with the error.
        turn_ended: bool,
    },
    /// The turn ended.
    #[serde(rename = "turn.ended")]
    TurnEnded {
        /// Model of the turn.
        model: ModelId,
    },
}

impl TurnEvent {
    /// The kind of the event.
    pub fn kind(&self) -> EventKind {
        match self {
            Self::TurnStarted { .. } => EventKind::TurnStarted,
            Self::UserMessage { .. } => EventKind::UserMessage,
            Self::Text { .. } => EventKind::Text,
            Self::Thinking { .. } => EventKind::Thinking,
            Self::ToolStarted { .. } => EventKind::ToolStarted,
            Self::ToolInput { .. } => EventKind::ToolInput,
            Self::ToolResult { .. } => EventKind::ToolResult,
            Self::QuestionAsked { .. } => EventKind::QuestionAsked,
            Self::QuestionAnswered { .. } => EventKind::QuestionAnswered,
            Self::QueueChanged { .. } => EventKind::QueueChanged,
            Self::SessionChanged { .. } => EventKind::SessionChanged,
            Self::TurnError { .. } => EventKind::TurnError,
            Self::TurnEnded { .. } => EventKind::TurnEnded,
        }
    }

    fn is_consistent(&self) -> bool {
        match self {
            Self::QuestionAnswered {
                answered_on,
                device_name,
                ..
            } => (*answered_on == AnsweredOn::Device) == device_name.is_some(),
            _ => true,
        }
    }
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

            /// Parses the body text of a frame of `frame_type`.
            pub fn parse(frame_type: FrameType, text: &str) -> Result<Self, serde_json::Error> {
                let body = match frame_type {
                    $(FrameType::$variant => serde_json::from_str::<$ty>(text).map(Self::$variant),)+
                }?;
                let literal = serde_json::from_str::<serde_json::Value>(text)?;
                if body.is_consistent() && body.to_value()? == literal {
                    Ok(body)
                } else {
                    Err(<serde_json::Error as serde::de::Error>::custom("inconsistent body"))
                }
            }

            fn to_value(&self) -> Result<serde_json::Value, serde_json::Error> {
                match self {
                    $(Self::$variant(body) => serde_json::to_value(body),)+
                }
            }

            /// The body as JSON text.
            pub fn to_text(&self) -> Result<String, serde_json::Error> {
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
    ClientHello(ClientHelloBody),
    ServerHello(ServerHelloBody),
    PairRequest(PairRequestBody),
    PairDone(ProofBody),
    AuthProof(ProofBody),
    AuthConfirm(ProofBody),
    AuthOk(AuthOkBody),
    ProjectsList(EmptyBody),
    Projects(ProjectsBody),
    TabOpen(TabOpenBody),
    TabOpened(TabOpenedBody),
    TabClose(TabRefBody),
    TabSubscribe(TabRefBody),
    TabSnapshot(TabSnapshotBody),
    TabUnsubscribe(TabRefBody),
    TabEvent(TabEventBody),
    TabClosed(TabRefBody),
    HistoryPage(HistoryPageBody),
    History(HistoryBody),
    MessageSend(MessageSendBody),
    QueueSet(QueueSetBody),
    QueueCancel(TabRefBody),
    TurnStop(TabRefBody),
    QuestionAnswer(QuestionAnswerBody),
    ModelSet(ModelSetBody),
    EffortSet(EffortSetBody),
    DeviceChanged(DeviceChangedBody),
    Ok(EmptyBody),
    Error(ErrorBody),
    Bye(ByeBody),
}

impl Body {
    fn is_consistent(&self) -> bool {
        match self {
            Self::ClientHello(b) => {
                b.protocol_min <= b.protocol_max
                    && (b.mode == HelloMode::Pair) == b.pairing_id.is_some()
            }
            Self::ServerHello(b) => b.protocol_min <= b.protocol_max,
            Self::TabSnapshot(b) => b.turn.iter().all(TurnEvent::is_consistent),
            Self::TabEvent(b) => b.event.is_consistent(),
            _ => true,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code asserts via unwrap"
)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const TAB: &str = "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11";
    const OTHER_TAB: &str = "5c1d9e7a-2b3f-4a6c-8d0e-1f2a3b4c5d6e";
    const SESSION: &str = r#"{"project":"speedwave","tab_id":"0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11","title":"Refaktor modułu czatu","model":"claude-opus-4-1","effort":"high","read_only":false,"turn":"running","queued":null}"#;
    const CLIENT_HELLO_PAIR: &str = r#"{"protocol_min":1,"protocol_max":1,"app_version":"1.0.0","capabilities":[],"mode":"pair","pairing_id":"WlpaWlpaWlpaWlpaWlpaWg","client_nonce":"QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVpbXF1eX2A","eph_pub":"BJDpXgXK07eIHjs3prrbx0O50qzpk87Lm2TCQXuXMNYjaznLndtaUzzo0W3uMhiZswHOKGI6njm38OGDHPo_mt0"}"#;
    const CLIENT_HELLO_AUTH: &str = r#"{"protocol_min":1,"protocol_max":1,"app_version":"1.0.0","capabilities":[],"mode":"auth","pairing_id":null,"client_nonce":"QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVpbXF1eX2A","eph_pub":"BJDpXgXK07eIHjs3prrbx0O50qzpk87Lm2TCQXuXMNYjaznLndtaUzzo0W3uMhiZswHOKGI6njm38OGDHPo_mt0"}"#;
    const PAIR_REQUEST: &str = r#"{"method":"qr","install_id":"6f9619ff-8b86-4d01-b42d-00c04fc964ff","device_name":"Pixel 9","device_kind":"phone","device_pub":"BFFcPW6545a5BNP-yn9U_c0MwemXvzddylFa0KbDtANfRTa-OlDzGPv5pUdZAqIhUCvvDVfgjFOyzApW8X2fk1Q","proof":"PivcbU1o0mNRs7_VitsjgLeQtZOf2MudviWn4DvrFgw"}"#;

    fn examples() -> Vec<(FrameType, String)> {
        let by_tab = format!(r#"{{"tab_id":"{TAB}"}}"#);
        vec![
            (FrameType::ClientHello, CLIENT_HELLO_PAIR.to_string()),
            (FrameType::ClientHello, CLIENT_HELLO_AUTH.to_string()),
            (FrameType::ServerHello, r#"{"protocol_min":1,"protocol_max":1,"server_version":"0.24.0","capabilities":[],"server_nonce":"YWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXp7fH1-f4A","eph_pub":"BCSS7oNBHdMxfb3eygtPMTEPqU2vlw_4nX9xg-qQiEpw9co7WjYoUS6k_79boSPHDUJEWA_eRdUqq9H4BRDGKxA"}"#.to_string()),
            (FrameType::PairRequest, PAIR_REQUEST.to_string()),
            (FrameType::PairDone, r#"{"proof":"X_Jn3f7plyMG85bh3vcoTNtTI3Kklei3rzMuu4Y1Wrk"}"#.to_string()),
            (FrameType::AuthProof, r#"{"proof":"5aI3o6_gaG2NeUW1AcVtJOWd5gqt2l9WpRDPwHNDNsw"}"#.to_string()),
            (FrameType::AuthConfirm, r#"{"proof":"RSJ4vTyLQxxb7sGM433LBS8k2Xmr438rqMiEuTHOjJo"}"#.to_string()),
            (FrameType::AuthOk, r#"{"level":"full","server_name":"MacBook Kamila"}"#.to_string()),
            (FrameType::ProjectsList, "{}".to_string()),
            (FrameType::Projects, format!(r#"{{"projects":[{{"name":"speedwave","read_only":false,"tabs":[{{"tab_id":"{TAB}","title":"Refaktor modułu czatu","model":"claude-opus-4-1","turn":"running","queued":false}}]}}]}}"#)),
            (FrameType::TabOpen, r#"{"project":"speedwave","model":null}"#.to_string()),
            (FrameType::TabOpened, format!(r#"{{"project":"speedwave","tab_id":"{OTHER_TAB}"}}"#)),
            (FrameType::TabClose, format!(r#"{{"tab_id":"{OTHER_TAB}"}}"#)),
            (FrameType::TabSubscribe, by_tab.clone()),
            (FrameType::TabSnapshot, format!(r#"{{"session":{SESSION},"messages":[{{"id":"m41","role":"user","blocks":[{{"type":"text","text":"Przenieś parser do runtime"}},{{"type":"image"}}]}},{{"id":"m42","role":"assistant","blocks":[{{"type":"thinking","text":"Najpierw testy."}},{{"type":"tool","tool_id":"toolu_01","name":"Bash","input_json":"{{\"command\":\"ls\"}}","result":{{"text":"src\ntests","is_error":false,"truncated":false}}}},{{"type":"text","text":"Gotowe."}}]}}],"older":"cD00MQ","turn":[{{"kind":"turn.started","origin":"user"}},{{"kind":"text","text":"Sprawdzam"}}],"truncated":false}}"#)),
            (FrameType::TabUnsubscribe, by_tab.clone()),
            (FrameType::HistoryPage, format!(r#"{{"tab_id":"{TAB}","before":"cD00MQ","limit":30}}"#)),
            (FrameType::History, format!(r#"{{"tab_id":"{TAB}","messages":[{{"id":"m40","role":"assistant","blocks":[{{"type":"text","text":"Plan zapisany."}}]}}],"older":null}}"#)),
            (FrameType::TabEvent, format!(r#"{{"tab_id":"{TAB}","event":{{"kind":"text","text":" plik po pliku"}}}}"#)),
            (FrameType::TabClosed, format!(r#"{{"tab_id":"{OTHER_TAB}"}}"#)),
            (FrameType::MessageSend, format!(r#"{{"tab_id":"{TAB}","text":"Dodaj test dla pustej strony"}}"#)),
            (FrameType::QueueSet, format!(r#"{{"tab_id":"{TAB}","text":"Potem uruchom clippy"}}"#)),
            (FrameType::QueueCancel, by_tab.clone()),
            (FrameType::TurnStop, by_tab),
            (FrameType::QuestionAnswer, format!(r#"{{"tab_id":"{TAB}","tool_use_id":"toolu_07","question_index":0,"answer":"Wariant A"}}"#)),
            (FrameType::ModelSet, format!(r#"{{"tab_id":"{TAB}","model":"claude-sonnet-4-5"}}"#)),
            (FrameType::EffortSet, format!(r#"{{"tab_id":"{TAB}","level":"medium"}}"#)),
            (FrameType::DeviceChanged, r#"{"level":"read"}"#.to_string()),
            (FrameType::Ok, "{}".to_string()),
            (FrameType::Error, r#"{"code":"QUESTION_ALREADY_ANSWERED"}"#.to_string()),
            (FrameType::Bye, r#"{"reason":"revoked"}"#.to_string()),
        ]
    }

    fn event_examples() -> Vec<String> {
        vec![
            r#"{"kind":"turn.started","origin":"user"}"#.to_string(),
            r#"{"kind":"user.message","message":{"id":"m43","role":"user","blocks":[{"type":"text","text":"Dodaj test dla pustej strony"}]}}"#.to_string(),
            r#"{"kind":"text","text":"Dodaję test"}"#.to_string(),
            r#"{"kind":"thinking","text":"Pusta strona to brak kursora."}"#.to_string(),
            r#"{"kind":"tool.started","tool_id":"toolu_02","name":"Edit"}"#.to_string(),
            r#"{"kind":"tool.input","tool_id":"toolu_02","input_json":"{\"file_path\":\"src/history.rs\"}"}"#.to_string(),
            r#"{"kind":"tool.result","tool_id":"toolu_02","text":"ok","is_error":false,"truncated":false}"#.to_string(),
            r#"{"kind":"question.asked","tool_use_id":"toolu_07","questions":[{"question":"Który wariant?","header":"Wariant","options":[{"label":"A","value":"Wariant A"},{"label":"B","value":"Wariant B"}],"multi_select":false}]}"#.to_string(),
            r#"{"kind":"question.answered","tool_use_id":"toolu_07","question_index":0,"answered_on":"device","device_name":"Pixel 9"}"#.to_string(),
            r#"{"kind":"queue.changed","queued":{"text":"Potem uruchom clippy"}}"#.to_string(),
            format!(r#"{{"kind":"session.changed","session":{}}}"#, SESSION.replace("\"high\"", "\"medium\"").replace("false,\"turn\":\"running\"", "true,\"turn\":\"idle\"")),
            r#"{"kind":"turn.error","text":"API Error: overloaded","turn_ended":true}"#.to_string(),
            r#"{"kind":"turn.ended","model":"claude-opus-4-1"}"#.to_string(),
        ]
    }

    fn object_paths(value: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        match value {
            Value::Object(map) => {
                out.push(path.clone());
                for (key, child) in map {
                    path.push(key.clone());
                    object_paths(child, path, out);
                    path.pop();
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    path.push(index.to_string());
                    object_paths(child, path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }

    fn at_mut<'a>(value: &'a mut Value, path: &[String]) -> &'a mut Value {
        path.iter().fold(value, |current, step| match current {
            Value::Object(map) => map.get_mut(step).expect("key"),
            Value::Array(items) => items.get_mut(step.parse::<usize>().unwrap()).expect("item"),
            _ => panic!("path leaves the value"),
        })
    }

    fn deep_mutations(text: &str) -> Vec<(String, String)> {
        let value: Value = serde_json::from_str(text).unwrap();
        let mut paths = Vec::new();
        object_paths(&value, &mut Vec::new(), &mut paths);
        let mut out = Vec::new();
        for path in paths {
            let mut with_extra = value.clone();
            if let Value::Object(map) = at_mut(&mut with_extra, &path) {
                map.insert("zz".to_string(), Value::Null);
                out.push((format!("unknown key at {path:?}"), with_extra.to_string()));
            }
            let keys: Vec<String> = match at_mut(&mut value.clone(), &path) {
                Value::Object(map) => map.keys().cloned().collect(),
                _ => Vec::new(),
            };
            for key in keys {
                let mut without = value.clone();
                if let Value::Object(map) = at_mut(&mut without, &path) {
                    map.remove(&key);
                }
                out.push((format!("missing {key} at {path:?}"), without.to_string()));
            }
        }
        out
    }

    fn with_duplicate_first_key(text: &str) -> Option<String> {
        let value: Value = serde_json::from_str(text).unwrap();
        let (key, first) = value.as_object()?.iter().next()?;
        let rest = text.strip_prefix('{')?;
        Some(format!("{{\"{key}\":{first},{rest}"))
    }

    #[test]
    fn every_frame_type_has_a_body_and_every_example_parses_and_reserializes_identically() {
        let all = examples();
        for t in FrameType::ALL {
            assert!(all.iter().any(|(frame_type, _)| frame_type == t), "{t}");
        }
        for (frame_type, text) in &all {
            let body =
                Body::parse(*frame_type, text).unwrap_or_else(|e| panic!("{frame_type}: {e}"));
            assert_eq!(body.frame_type(), *frame_type);
            assert_eq!(body.to_text().unwrap(), *text, "{frame_type}");
        }
    }

    #[test]
    fn every_turn_event_example_parses_to_its_kind_and_reserializes_identically() {
        let events = event_examples();
        assert_eq!(events.len(), EventKind::ALL.len());
        for (text, kind) in events.iter().zip(EventKind::ALL) {
            let event: TurnEvent = serde_json::from_str(text).unwrap();
            assert_eq!(event.kind(), *kind);
            assert_eq!(serde_json::to_string(&event).unwrap(), *text);
            let name = serde_json::to_value(&event).unwrap()["kind"].clone();
            assert_eq!(name, json!(kind.as_str()));
        }
    }

    #[test]
    fn blocks_carry_their_type_tag() {
        let tool: Block = serde_json::from_str(
            r#"{"type":"tool","tool_id":"toolu_01","name":"Bash","input_json":"{}","result":null}"#,
        )
        .unwrap();
        let kinds: Vec<BlockKind> = [
            r#"{"type":"text","text":"a"}"#,
            r#"{"type":"thinking","text":"b"}"#,
            r#"{"type":"tool","tool_id":"t","name":"n","input_json":"{}","result":null}"#,
            r#"{"type":"image"}"#,
        ]
        .iter()
        .map(|text| serde_json::from_str::<Block>(text).unwrap().kind())
        .collect();
        assert_eq!(kinds, BlockKind::ALL);
        assert_eq!(tool.kind(), BlockKind::Tool);
        assert_eq!(
            serde_json::to_string(&tool).unwrap(),
            r#"{"type":"tool","tool_id":"toolu_01","name":"Bash","input_json":"{}","result":null}"#
        );
        assert!(serde_json::from_str::<Block>(r#"{"type":"audio"}"#).is_err());
        assert!(serde_json::from_str::<Block>(r#"{"text":"a"}"#).is_err());
        assert!(serde_json::from_str::<Block>(r#"{"type":"image","text":"a"}"#).is_err());
        assert!(serde_json::from_str::<Block>(r#"{"type":"text"}"#).is_err());
    }

    #[test]
    fn a_running_tool_has_a_null_result_and_a_finished_one_has_all_keys() {
        let running = r#"{"type":"tool","tool_id":"t","name":"n","input_json":"{}","result":null}"#;
        assert!(serde_json::from_str::<Block>(running).is_ok());
        let no_result = r#"{"type":"tool","tool_id":"t","name":"n","input_json":"{}"}"#;
        assert!(serde_json::from_str::<Block>(no_result).is_err());
        let partial = r#"{"type":"tool","tool_id":"t","name":"n","input_json":"{}","result":{"text":"a","is_error":false}}"#;
        assert!(serde_json::from_str::<Block>(partial).is_err());
    }

    #[test]
    fn a_body_of_another_frame_type_does_not_parse() {
        let (_, text) = examples()
            .into_iter()
            .find(|(t, _)| *t == FrameType::AuthOk)
            .unwrap();
        assert!(Body::parse(FrameType::Error, &text).is_err());
        assert!(Body::parse(FrameType::ProjectsList, &text).is_err());
        assert!(Body::parse(FrameType::Ok, "[]").is_err());
        assert!(Body::parse(FrameType::Ok, "").is_err());
        assert!(Body::parse(FrameType::Ok, "{} {}").is_err());
    }

    #[test]
    fn strict_parsing_refuses_an_unknown_or_missing_key_at_any_depth() {
        let mut checked = 0;
        for (frame_type, text) in examples().iter().filter(|(t, _)| *t != FrameType::Ok) {
            for (what, mutated) in deep_mutations(text) {
                assert!(
                    Body::parse(*frame_type, &mutated).is_err(),
                    "{frame_type}: {what}: {mutated}"
                );
                checked += 1;
            }
        }
        assert!(checked > 100, "{checked}");
    }

    #[test]
    fn strict_parsing_refuses_an_unknown_or_missing_key_in_every_event() {
        for text in event_examples() {
            for (what, mutated) in deep_mutations(&text) {
                assert!(
                    serde_json::from_str::<TurnEvent>(&mutated).is_err(),
                    "{what}: {mutated}"
                );
            }
        }
        for text in ["{}", r#"{"zz":null}"#] {
            assert!(serde_json::from_str::<EmptyBody>(text).is_ok() == (text == "{}"));
        }
    }

    #[test]
    fn strict_parsing_refuses_a_repeated_key() {
        let mut checked = 0;
        for (frame_type, text) in examples() {
            if let Some(repeated) = with_duplicate_first_key(&text) {
                let err = Body::parse(frame_type, &repeated).unwrap_err().to_string();
                assert!(err.contains("duplicate field"), "{frame_type}: {err}");
                checked += 1;
            }
        }
        assert_eq!(checked, examples().len() - 2);
        for text in event_examples() {
            let repeated = with_duplicate_first_key(&text).unwrap();
            assert!(
                serde_json::from_str::<TurnEvent>(&repeated).is_err(),
                "{repeated}"
            );
        }
    }

    #[test]
    fn a_repeated_key_in_a_nested_object_is_refused() {
        let nested =
            format!(r#"{{"tab_id":"{TAB}","event":{{"kind":"text","text":"a","text":"b"}}}}"#);
        assert!(Body::parse(FrameType::TabEvent, &nested).is_err());
        let block =
            r#"{"id":"m1","role":"user","blocks":[{"type":"text","text":"a","type":"text"}]}"#;
        assert!(serde_json::from_str::<Message>(block).is_err());
        let result = r#"{"type":"tool","tool_id":"t","name":"n","input_json":"{}","result":{"text":"a","is_error":false,"is_error":true,"truncated":false}}"#;
        assert!(serde_json::from_str::<Block>(result).is_err());
    }

    #[test]
    fn closed_values_and_checked_strings_refuse_what_is_not_listed() {
        let bad = |frame_type: FrameType, text: String| {
            assert!(Body::parse(frame_type, &text).is_err(), "{text}");
        };
        bad(FrameType::Bye, r#"{"reason":"gone"}"#.to_string());
        bad(FrameType::Error, r#"{"code":"NOPE"}"#.to_string());
        bad(
            FrameType::AuthOk,
            r#"{"level":"admin","server_name":"a"}"#.to_string(),
        );
        bad(
            FrameType::TabOpen,
            r#"{"project":"A","model":null}"#.to_string(),
        );
        bad(
            FrameType::TabOpen,
            r#"{"project":"a","model":"bad model"}"#.to_string(),
        );
        bad(
            FrameType::TabClose,
            r#"{"tab_id":"not-a-uuid"}"#.to_string(),
        );
        bad(
            FrameType::EffortSet,
            format!(r#"{{"tab_id":"{TAB}","level":"High"}}"#),
        );
        bad(FrameType::PairDone, r#"{"proof":"AQID"}"#.to_string());
        bad(FrameType::PairDone, r#"{"proof":null}"#.to_string());
        bad(FrameType::DeviceChanged, r#"{"level":"READ"}"#.to_string());
        bad(
            FrameType::QuestionAnswer,
            format!(r#"{{"tab_id":"{TAB}","tool_use_id":"t","question_index":-1,"answer":"a"}}"#),
        );
        bad(
            FrameType::QuestionAnswer,
            format!(r#"{{"tab_id":"{TAB}","tool_use_id":"t","question_index":"0","answer":"a"}}"#),
        );
    }

    #[test]
    fn a_device_name_is_one_to_sixty_four_characters_without_controls() {
        let request = |name: &str| PAIR_REQUEST.replace("Pixel 9", name);
        assert!(Body::parse(FrameType::PairRequest, &request("Pixel 9")).is_ok());
        assert!(Body::parse(FrameType::PairRequest, &request(&"a".repeat(64))).is_ok());
        assert!(Body::parse(FrameType::PairRequest, &request(&"a".repeat(65))).is_err());
        assert!(Body::parse(FrameType::PairRequest, &request("")).is_err());
        assert!(Body::parse(FrameType::PairRequest, &request("a\\nb")).is_err());
        assert!(Body::parse(FrameType::PairRequest, &request("a\\u0000b")).is_err());
        let method = PAIR_REQUEST.replace("\"qr\"", "\"code\"");
        assert!(Body::parse(FrameType::PairRequest, &method).is_err());
        let kind = PAIR_REQUEST.replace("\"phone\"", "\"watch\"");
        assert!(Body::parse(FrameType::PairRequest, &kind).is_err());
    }

    #[test]
    fn capabilities_tolerate_unknown_entries_and_nothing_else() {
        let with_unknown = CLIENT_HELLO_AUTH.replace(
            "\"capabilities\":[]",
            "\"capabilities\":[\"event.subagent\",\"pair.code\"]",
        );
        let body = Body::parse(FrameType::ClientHello, &with_unknown).unwrap();
        match body {
            Body::ClientHello(hello) => {
                assert_eq!(hello.capabilities, ["event.subagent", "pair.code"]);
            }
            other => panic!("{other:?}"),
        }
        let not_text = CLIENT_HELLO_AUTH.replace("\"capabilities\":[]", "\"capabilities\":[1]");
        assert!(Body::parse(FrameType::ClientHello, &not_text).is_err());
        let not_a_list = CLIENT_HELLO_AUTH.replace("\"capabilities\":[]", "\"capabilities\":null");
        assert!(Body::parse(FrameType::ClientHello, &not_a_list).is_err());
    }

    #[test]
    fn the_hello_range_must_not_be_empty() {
        let range = |min: u32, max: u32| {
            CLIENT_HELLO_AUTH
                .replace("\"protocol_min\":1", &format!("\"protocol_min\":{min}"))
                .replace("\"protocol_max\":1", &format!("\"protocol_max\":{max}"))
        };
        assert!(Body::parse(FrameType::ClientHello, &range(1, 1)).is_ok());
        assert!(Body::parse(FrameType::ClientHello, &range(1, 2)).is_ok());
        assert!(Body::parse(FrameType::ClientHello, &range(2, 1)).is_err());
        let server = r#"{"protocol_min":2,"protocol_max":1,"server_version":"0.24.0","capabilities":[],"server_nonce":"YWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXp7fH1-f4A","eph_pub":"BCSS7oNBHdMxfb3eygtPMTEPqU2vlw_4nX9xg-qQiEpw9co7WjYoUS6k_79boSPHDUJEWA_eRdUqq9H4BRDGKxA"}"#;
        assert!(Body::parse(FrameType::ServerHello, server).is_err());
        assert!(Body::parse(FrameType::ServerHello, &server.replace("2,", "1,")).is_ok());
    }

    #[test]
    fn a_pairing_id_goes_with_pair_mode_and_never_with_auth_mode() {
        let auth_with_id = CLIENT_HELLO_AUTH.replace(
            "\"pairing_id\":null",
            "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg\"",
        );
        assert!(Body::parse(FrameType::ClientHello, &auth_with_id).is_err());
        let pair_without_id = CLIENT_HELLO_PAIR.replace(
            "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg\"",
            "\"pairing_id\":null",
        );
        assert!(Body::parse(FrameType::ClientHello, &pair_without_id).is_err());
        let short_id = CLIENT_HELLO_PAIR.replace("WlpaWlpaWlpaWlpaWlpaWg", "WlpaWlpaWlpaWlpaWlpa");
        assert!(Body::parse(FrameType::ClientHello, &short_id).is_err());
    }

    #[test]
    fn the_history_limit_is_one_to_thirty() {
        let page =
            |limit: &str| format!(r#"{{"tab_id":"{TAB}","before":"cD00MQ","limit":{limit}}}"#);
        for good in ["1", "2", "29", "30"] {
            assert!(
                Body::parse(FrameType::HistoryPage, &page(good)).is_ok(),
                "{good}"
            );
        }
        for bad in ["0", "31", "-1", "300", "1.5", "\"30\"", "null"] {
            assert!(
                Body::parse(FrameType::HistoryPage, &page(bad)).is_err(),
                "{bad}"
            );
        }
        let without_cursor = format!(r#"{{"tab_id":"{TAB}","before":null,"limit":30}}"#);
        assert!(Body::parse(FrameType::HistoryPage, &without_cursor).is_err());
    }

    #[test]
    fn message_and_queue_text_is_one_to_a_million_bytes() {
        for (frame_type, key) in [
            (FrameType::MessageSend, "text"),
            (FrameType::QueueSet, "text"),
        ] {
            let body = |text: &str| format!(r#"{{"tab_id":"{TAB}","{key}":"{text}"}}"#);
            assert!(Body::parse(frame_type, &body("a")).is_ok());
            assert!(Body::parse(frame_type, &body(&"a".repeat(MAX_MESSAGE_BYTES))).is_ok());
            assert!(Body::parse(frame_type, &body(&"a".repeat(MAX_MESSAGE_BYTES + 1))).is_err());
            assert!(Body::parse(frame_type, &body("")).is_err());
            let wide = "ż".repeat(MAX_MESSAGE_BYTES / 2);
            let almost = "ż".repeat(MAX_MESSAGE_BYTES / 2 - 1);
            assert!(Body::parse(frame_type, &body(&wide)).is_ok());
            assert!(Body::parse(frame_type, &body(&format!("{almost}a"))).is_ok());
            assert!(Body::parse(frame_type, &body(&format!("{wide}a"))).is_err());
            assert!(Body::parse(frame_type, &body(&format!("{wide}ż"))).is_err());
        }
        let queued = |text: &str| format!(r#"{{"text":"{text}"}}"#);
        assert!(serde_json::from_str::<QueuedText>(&queued("a")).is_ok());
        assert!(serde_json::from_str::<QueuedText>(&queued("")).is_err());
        assert!(
            serde_json::from_str::<QueuedText>(&queued(&"a".repeat(MAX_MESSAGE_BYTES + 1)))
                .is_err()
        );
    }

    #[test]
    fn an_answer_is_one_to_twelve_kib() {
        let answer = |text: &str| {
            format!(
                r#"{{"tab_id":"{TAB}","tool_use_id":"toolu_07","question_index":0,"answer":"{text}"}}"#
            )
        };
        assert!(Body::parse(FrameType::QuestionAnswer, &answer("a")).is_ok());
        assert!(Body::parse(
            FrameType::QuestionAnswer,
            &answer(&"a".repeat(MAX_ANSWER_BYTES))
        )
        .is_ok());
        assert!(Body::parse(
            FrameType::QuestionAnswer,
            &answer(&"a".repeat(MAX_ANSWER_BYTES + 1))
        )
        .is_err());
        assert!(Body::parse(FrameType::QuestionAnswer, &answer("")).is_err());
        let wide = "ż".repeat(MAX_ANSWER_BYTES / 2);
        assert!(Body::parse(FrameType::QuestionAnswer, &answer(&wide)).is_ok());
        assert!(Body::parse(FrameType::QuestionAnswer, &answer(&format!("{wide}ż"))).is_err());
    }

    #[test]
    fn a_question_event_has_at_most_four_questions() {
        let question = r#"{"question":"Q?","header":"H","options":[],"multi_select":true}"#;
        let asked = |count: usize| {
            let list = vec![question; count].join(",");
            format!(r#"{{"kind":"question.asked","tool_use_id":"toolu_07","questions":[{list}]}}"#)
        };
        for good in [0, 1, MAX_QUESTIONS] {
            assert!(
                serde_json::from_str::<TurnEvent>(&asked(good)).is_ok(),
                "{good}"
            );
        }
        assert!(serde_json::from_str::<TurnEvent>(&asked(MAX_QUESTIONS + 1)).is_err());
    }

    #[test]
    fn an_answer_on_the_computer_has_no_device_name_and_one_on_a_device_has_one() {
        let answered = |on: &str, name: &str| {
            format!(
                r#"{{"tab_id":"{TAB}","event":{{"kind":"question.answered","tool_use_id":"toolu_07","question_index":1,"answered_on":"{on}","device_name":{name}}}}}"#
            )
        };
        assert!(Body::parse(FrameType::TabEvent, &answered("desktop", "null")).is_ok());
        assert!(Body::parse(FrameType::TabEvent, &answered("device", "\"Pixel 9\"")).is_ok());
        assert!(Body::parse(FrameType::TabEvent, &answered("desktop", "\"Pixel 9\"")).is_err());
        assert!(Body::parse(FrameType::TabEvent, &answered("device", "null")).is_err());
        assert!(Body::parse(FrameType::TabEvent, &answered("phone", "null")).is_err());
        assert!(Body::parse(FrameType::TabEvent, &answered("device", "\"\"")).is_err());
    }

    #[test]
    fn the_same_rule_holds_inside_a_snapshot() {
        let (_, text) = examples()
            .into_iter()
            .find(|(t, _)| *t == FrameType::TabSnapshot)
            .unwrap();
        let bad_event = r#"{"kind":"question.answered","tool_use_id":"toolu_07","question_index":0,"answered_on":"desktop","device_name":"Pixel 9"}"#;
        let broken = text.replace(r#"{"kind":"text","text":"Sprawdzam"}"#, bad_event);
        assert_ne!(broken, text);
        assert!(Body::parse(FrameType::TabSnapshot, &broken).is_err());
    }

    #[test]
    fn every_optional_value_is_written_as_null_and_never_left_out() {
        let value = serde_json::to_value(TabOpenBody {
            project: ProjectName::new("speedwave").unwrap(),
            model: None,
        })
        .unwrap();
        assert_eq!(value, json!({"project": "speedwave", "model": null}));
        let queue = serde_json::to_value(TurnEvent::QueueChanged { queued: None }).unwrap();
        assert_eq!(queue, json!({"kind": "queue.changed", "queued": null}));
        let history = serde_json::to_value(HistoryBody {
            tab_id: TabId::new(TAB).unwrap(),
            messages: Vec::new(),
            older: None,
        })
        .unwrap();
        assert_eq!(history["older"], Value::Null);
    }

    #[test]
    fn a_snapshot_with_no_messages_and_no_events_is_valid() {
        let text = format!(
            r#"{{"session":{SESSION},"messages":[],"older":null,"turn":[],"truncated":true}}"#
        );
        assert!(Body::parse(FrameType::TabSnapshot, &text).is_ok());
    }

    #[test]
    fn a_json_array_never_stands_in_for_an_object_at_any_depth() {
        assert!(Body::parse(
            FrameType::PairDone,
            r#"["AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA"]"#
        )
        .is_err());
        assert!(Body::parse(FrameType::Ok, "[]").is_err());
        assert!(Body::parse(FrameType::ProjectsList, "[]").is_err());
        assert!(serde_json::from_str::<Value>("[]").is_ok());
        let nested = format!(r#"{{"tab_id":"{TAB}","event":["text","a"]}}"#);
        assert!(Body::parse(FrameType::TabEvent, &nested).is_err());
        let block = format!(
            r#"{{"tab_id":"{TAB}","messages":[{{"id":"m1","role":"user","blocks":[["text","a"]]}}],"older":null}}"#
        );
        assert!(Body::parse(FrameType::History, &block).is_err());
        let session = format!(
            r#"{{"session":["speedwave","{TAB}","t","m","high",false,"idle",null],"messages":[],"older":null,"turn":[],"truncated":false}}"#
        );
        assert!(Body::parse(FrameType::TabSnapshot, &session).is_err());
    }

    #[test]
    fn json_that_is_not_an_object_never_parses_as_a_body() {
        for frame_type in FrameType::ALL {
            for text in ["null", "[]", "1", "\"a\"", ""] {
                assert!(
                    Body::parse(*frame_type, text).is_err(),
                    "{frame_type} {text:?}"
                );
            }
        }
    }
}
