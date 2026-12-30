use std::fmt;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::check::{check_adapter, check_core, Violation};
use crate::consts::MAX_LINE_BYTES;
use crate::to_adapter::CoreMessage;
use crate::to_core::AdapterMessage;
use crate::version::{check_version, VersionError};

/// Why a line is not a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineError {
    /// The line has no content.
    Empty,
    /// The line is longer than the limit.
    TooLong {
        /// Length of the line in bytes.
        len: usize,
    },
    /// The line is not a message of this protocol.
    Malformed {
        /// Column where parsing stopped.
        column: usize,
    },
    /// The message has a field that breaks a rule.
    Invalid(Violation),
    /// The adapter's first message was not `ready`.
    ReadyExpected,
    /// The adapter sent `ready` after the first message.
    ReadyRepeated,
    /// The adapter speaks another protocol version.
    UnsupportedVersion(VersionError),
}

/// Reads the lines of one adapter and enforces their order.
#[derive(Debug, Default)]
pub struct AdapterReader {
    ready: bool,
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "empty line"),
            Self::TooLong { len } => {
                write!(
                    f,
                    "line of {len} bytes is over the {MAX_LINE_BYTES} byte limit"
                )
            }
            Self::Malformed { column } => {
                write!(
                    f,
                    "line is not a protocol message (stopped at column {column})"
                )
            }
            Self::Invalid(violation) => write!(f, "{violation}"),
            Self::ReadyExpected => write!(f, "the first message of the adapter is not ready"),
            Self::ReadyRepeated => write!(f, "the adapter sent ready twice"),
            Self::UnsupportedVersion(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for LineError {}

impl AdapterReader {
    /// A reader that expects `ready` first.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes and validates the next line of the adapter.
    pub fn accept(&mut self, line: &str) -> Result<AdapterMessage, LineError> {
        let message = decode_adapter_line(line)?;
        let accepted = match (&message, self.ready) {
            (AdapterMessage::Ready { protocol_version }, false) => check_version(*protocol_version)
                .map_err(LineError::UnsupportedVersion)
                .map(|()| self.ready = true),
            (AdapterMessage::Ready { .. }, true) => Err(LineError::ReadyRepeated),
            (_, false) => Err(LineError::ReadyExpected),
            (_, true) => Ok(()),
        };
        accepted.map(|()| message)
    }
}

/// Decodes and validates one line from an adapter, without its line break.
pub fn decode_adapter_line(line: &str) -> Result<AdapterMessage, LineError> {
    let message: AdapterMessage = decode(line)?;
    check_adapter(&message).map_err(LineError::Invalid)?;
    Ok(message)
}

/// Decodes and validates one line from the core, without its line break.
pub fn decode_core_line(line: &str) -> Result<CoreMessage, LineError> {
    let message: CoreMessage = decode(line)?;
    check_core(&message).map_err(LineError::Invalid)?;
    Ok(message)
}

/// Validates a message of the adapter and writes it as one line with its line break.
pub fn encode_adapter_line(message: &AdapterMessage) -> Result<String, LineError> {
    check_adapter(message).map_err(LineError::Invalid)?;
    encode(message)
}

/// Validates a message of the core and writes it as one line with its line break.
pub fn encode_core_line(message: &CoreMessage) -> Result<String, LineError> {
    check_core(message).map_err(LineError::Invalid)?;
    encode(message)
}

fn decode<T: DeserializeOwned>(line: &str) -> Result<T, LineError> {
    let line = line.trim_end_matches(['\r', '\n']);
    let bounds = if line.len() > MAX_LINE_BYTES {
        Err(LineError::TooLong { len: line.len() })
    } else if line.trim().is_empty() {
        Err(LineError::Empty)
    } else {
        Ok(())
    };
    bounds.and_then(|()| {
        serde_json::from_str(line).map_err(|error| LineError::Malformed {
            column: error.column(),
        })
    })
}

fn encode<T: Serialize>(message: &T) -> Result<String, LineError> {
    let mut line =
        serde_json::to_string(message).map_err(|_| LineError::Malformed { column: 0 })?;
    if line.len() > MAX_LINE_BYTES {
        Err(LineError::TooLong { len: line.len() })
    } else {
        line.push('\n');
        Ok(line)
    }
}
