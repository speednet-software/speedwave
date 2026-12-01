//! Conversation state-tree types (ADR-042). [`state_tree`] is the SSOT for shapes mirrored by
//! the Angular frontend and `chat_stream` wire types; the old JSON-Patch transport was retired.

pub(crate) mod state_tree;
mod turn_error;

pub use state_tree::{
    AskUserOption, AskUserQuestionItem, QueuedMessage, MAX_ASK_USER_QUESTIONS,
    MAX_ASK_USER_WIRE_BYTES,
};
pub use turn_error::{classify_turn_error, TurnErrorKind};
