use std::fmt;

use crate::consts::{
    MAX_ANSWER_BYTES, MAX_COMMANDS, MAX_EFFORT_LEN, MAX_ERROR_MESSAGE_BYTES, MAX_HISTORY_MESSAGES,
    MAX_ID_LEN, MAX_LAUNCH_ARGS, MAX_LAUNCH_ARG_BYTES, MAX_LAUNCH_SETTINGS_BYTES, MAX_MODEL_LEN,
    MAX_OPTIONS, MAX_QUESTIONS, MAX_USER_BLOCKS, MAX_USER_MESSAGE_BYTES, MAX_WORKFLOW_ENTRIES,
    MAX_WORKING_DIR_LEN,
};
use crate::payload::WireContentBlock;
use crate::to_adapter::CoreMessage;
use crate::to_core::AdapterMessage;

/// Which rule a field broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The value is empty.
    Empty,
    /// The value is longer than the limit.
    TooLong {
        /// The limit in bytes.
        max: usize,
    },
    /// The value has a character the field does not allow.
    BadCharacter,
    /// The list is longer than the limit.
    TooMany {
        /// The limit in items.
        max: usize,
    },
    /// The value contradicts another field.
    Inconsistent,
}

/// A field that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Violation {
    /// Name of the field.
    pub field: &'static str,
    /// The rule it broke.
    pub reason: Reason,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.reason {
            Reason::Empty => write!(f, "field {} is empty", self.field),
            Reason::TooLong { max } => {
                write!(f, "field {} is longer than {max} bytes", self.field)
            }
            Reason::BadCharacter => {
                write!(f, "field {} has a character it does not allow", self.field)
            }
            Reason::TooMany { max } => {
                write!(f, "field {} has more than {max} items", self.field)
            }
            Reason::Inconsistent => write!(f, "field {} contradicts another field", self.field),
        }
    }
}

impl std::error::Error for Violation {}

type Checked = Result<(), Violation>;

pub(crate) fn check_adapter(message: &AdapterMessage) -> Checked {
    match message {
        AdapterMessage::ToolStart { tool_id, .. }
        | AdapterMessage::ToolInputDelta { tool_id, .. }
        | AdapterMessage::ToolInputComplete { tool_id, .. }
        | AdapterMessage::ToolResult { tool_id, .. }
        | AdapterMessage::TaskStatus { tool_id, .. } => id("tool_id", tool_id),
        AdapterMessage::TurnEnd { session_id, .. } => session_id
            .as_deref()
            .map_or(Ok(()), |s| id("session_id", s)),
        AdapterMessage::QueueDrained { session_id, .. } => id("session_id", session_id),
        AdapterMessage::AskUserQuestion {
            tool_id, questions, ..
        } => {
            id("tool_id", tool_id)?;
            count("questions", questions.len(), MAX_QUESTIONS)?;
            questions
                .iter()
                .try_for_each(|q| count("options", q.options.len(), MAX_OPTIONS))
        }
        AdapterMessage::SessionInit {
            session_id,
            slash_commands,
            ..
        } => {
            session_id
                .as_deref()
                .map_or(Ok(()), |s| id("session_id", s))?;
            count(
                "slash_commands",
                slash_commands.as_ref().map_or(0, Vec::len),
                MAX_COMMANDS,
            )
        }
        AdapterMessage::UserMessageCommit { uuid } => id("uuid", uuid),
        AdapterMessage::SubagentActivity {
            parent_tool_id,
            tool_id,
            ..
        } => {
            id("parent_tool_id", parent_tool_id)?;
            id("tool_id", tool_id)
        }
        AdapterMessage::WorkflowProgress {
            tool_id,
            phases,
            agents,
        } => {
            id("tool_id", tool_id)?;
            count("phases", phases.len(), MAX_WORKFLOW_ENTRIES)?;
            count("agents", agents.len(), MAX_WORKFLOW_ENTRIES)
        }
        AdapterMessage::PermissionRequest {
            request_id,
            tool_id,
            ..
        } => {
            id("request_id", request_id)?;
            id("tool_id", tool_id)
        }
        AdapterMessage::ControlReply { request_id, .. } => id("request_id", request_id),
        AdapterMessage::CommandList {
            request_id,
            commands,
        } => {
            id("request_id", request_id)?;
            count("commands", commands.len(), MAX_COMMANDS)
        }
        AdapterMessage::HistoryChunk {
            request_id,
            messages,
            ..
        } => {
            id("request_id", request_id)?;
            count("messages", messages.len(), MAX_HISTORY_MESSAGES)
        }
        AdapterMessage::CurrentSession {
            request_id,
            session_id,
        } => {
            id("request_id", request_id)?;
            session_id
                .as_deref()
                .map_or(Ok(()), |s| id("session_id", s))
        }
        AdapterMessage::OperationFailed {
            request_id, error, ..
        } => {
            id("request_id", request_id)?;
            if error.message.len() > MAX_ERROR_MESSAGE_BYTES {
                return Err(violation(
                    "message",
                    Reason::TooLong {
                        max: MAX_ERROR_MESSAGE_BYTES,
                    },
                ));
            }
            Ok(())
        }
        AdapterMessage::Ready { .. }
        | AdapterMessage::SessionEnded { .. }
        | AdapterMessage::Text { .. }
        | AdapterMessage::Thinking { .. }
        | AdapterMessage::Error { .. }
        | AdapterMessage::ModelCommandRefused { .. }
        | AdapterMessage::RateLimit { .. }
        | AdapterMessage::ControlChip { .. }
        | AdapterMessage::TurnStarted { .. } => Ok(()),
    }
}

pub(crate) fn check_core(message: &CoreMessage) -> Checked {
    match message {
        CoreMessage::StartSession {
            model,
            effort,
            resume_session_id,
            resume_at_message,
            working_dir,
            launch_args,
            launch_settings,
            resume_snapshot,
        } => {
            model
                .as_deref()
                .map_or(Ok(()), |m| word("model", m, MAX_MODEL_LEN))?;
            effort
                .as_deref()
                .map_or(Ok(()), |e| word("effort", e, MAX_EFFORT_LEN))?;
            resume_session_id
                .as_deref()
                .map_or(Ok(()), |s| id("resume_session_id", s))?;
            resume_at_message
                .as_deref()
                .map_or(Ok(()), |m| id("resume_at_message", m))?;
            if resume_at_message.is_some() && resume_session_id.is_none() {
                return Err(violation("resume_at_message", Reason::Inconsistent));
            }
            if let Some(snapshot) = resume_snapshot {
                if resume_session_id.is_none() {
                    return Err(violation("resume_snapshot", Reason::Inconsistent));
                }
                snapshot
                    .model
                    .as_deref()
                    .map_or(Ok(()), |m| word("resume_snapshot.model", m, MAX_MODEL_LEN))?;
            }
            text("working_dir", working_dir, MAX_WORKING_DIR_LEN)?;
            count("launch_args", launch_args.len(), MAX_LAUNCH_ARGS)?;
            launch_args
                .iter()
                .try_for_each(|a| argument("launch_args", a, MAX_LAUNCH_ARG_BYTES))?;
            launch_settings.as_deref().map_or(Ok(()), |s| {
                argument("launch_settings", s, MAX_LAUNCH_SETTINGS_BYTES)
            })
        }
        CoreMessage::UserMessage { blocks } => {
            count("blocks", blocks.len(), MAX_USER_BLOCKS)?;
            let bytes: usize = blocks
                .iter()
                .map(|WireContentBlock::Text { text }| text.len())
                .sum();
            if bytes > MAX_USER_MESSAGE_BYTES {
                return Err(violation(
                    "blocks",
                    Reason::TooLong {
                        max: MAX_USER_MESSAGE_BYTES,
                    },
                ));
            }
            Ok(())
        }
        CoreMessage::SetModel { request_id, model } => {
            id("request_id", request_id)?;
            word("model", model, MAX_MODEL_LEN)
        }
        CoreMessage::SetEffort { request_id, level } => {
            id("request_id", request_id)?;
            word("level", level, MAX_EFFORT_LEN)
        }
        CoreMessage::AnswerQuestion {
            tool_id, answer, ..
        } => {
            id("tool_id", tool_id)?;
            if answer.len() > MAX_ANSWER_BYTES {
                return Err(violation(
                    "answer",
                    Reason::TooLong {
                        max: MAX_ANSWER_BYTES,
                    },
                ));
            }
            Ok(())
        }
        CoreMessage::AnswerPermission { request_id, .. }
        | CoreMessage::ControlQuery { request_id, .. }
        | CoreMessage::GenerateTitle { request_id, .. }
        | CoreMessage::ListCommands { request_id, .. }
        | CoreMessage::CurrentSessionId { request_id } => id("request_id", request_id),
        CoreMessage::ExportHistory {
            request_id,
            session_id,
        } => {
            id("request_id", request_id)?;
            id("session_id", session_id)
        }
        CoreMessage::InterruptTurn => Ok(()),
    }
}

fn violation(field: &'static str, reason: Reason) -> Violation {
    Violation { field, reason }
}

fn id(field: &'static str, value: &str) -> Checked {
    if value.is_empty() {
        return Err(violation(field, Reason::Empty));
    }
    if value.len() > MAX_ID_LEN {
        return Err(violation(field, Reason::TooLong { max: MAX_ID_LEN }));
    }
    if !value.bytes().all(is_id_byte) {
        return Err(violation(field, Reason::BadCharacter));
    }
    Ok(())
}

fn word(field: &'static str, value: &str, max: usize) -> Checked {
    if value.is_empty() {
        return Err(violation(field, Reason::Empty));
    }
    if value.len() > max {
        return Err(violation(field, Reason::TooLong { max }));
    }
    if !value
        .bytes()
        .all(|b| is_id_byte(b) || matches!(b, b'/' | b'[' | b']'))
    {
        return Err(violation(field, Reason::BadCharacter));
    }
    Ok(())
}

fn text(field: &'static str, value: &str, max: usize) -> Checked {
    if value.is_empty() {
        return Err(violation(field, Reason::Empty));
    }
    if value.len() > max {
        return Err(violation(field, Reason::TooLong { max }));
    }
    Ok(())
}

fn argument(field: &'static str, value: &str, max: usize) -> Checked {
    text(field, value, max)?;
    if value.contains('\0') {
        return Err(violation(field, Reason::BadCharacter));
    }
    Ok(())
}

fn count(field: &'static str, len: usize, max: usize) -> Checked {
    if len > max {
        return Err(violation(field, Reason::TooMany { max }));
    }
    Ok(())
}

fn is_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':')
}
