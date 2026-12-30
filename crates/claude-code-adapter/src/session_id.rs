use std::fmt;

const SEGMENT_LENS: [usize; 5] = [8, 4, 4, 4, 12];

/// Why a string is not the session id Claude Code writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIdError {
    /// It does not have five dash-separated parts.
    Shape,
    /// A part has the wrong length.
    SegmentLength,
    /// A part holds a character other than a lowercase hex digit.
    Character,
}

impl fmt::Display for SessionIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Shape => "invalid session id: expected UUID format",
            Self::SegmentLength => "invalid session id: wrong segment length",
            Self::Character => "invalid session id: non-hex or uppercase character",
        };
        f.write_str(text)
    }
}

impl std::error::Error for SessionIdError {}

/// Accepts the session id shape Claude Code writes: a lowercase UUID.
pub fn check_session_id(id: &str) -> Result<(), SessionIdError> {
    let parts: Vec<&str> = id.split('-').collect();
    if parts.len() == SEGMENT_LENS.len() {
        parts
            .iter()
            .zip(SEGMENT_LENS)
            .try_for_each(|(part, len)| check_segment(part, len))
    } else {
        Err(SessionIdError::Shape)
    }
}

fn check_segment(part: &str, len: usize) -> Result<(), SessionIdError> {
    let lowercase_hex = part
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
    if part.len() != len {
        Err(SessionIdError::SegmentLength)
    } else if !lowercase_hex {
        Err(SessionIdError::Character)
    } else {
        Ok(())
    }
}
