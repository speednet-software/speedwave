use std::fmt;

const PREFIX: &str = "ses";

const MAX_LEN: usize = 256;

/// Why a string is not a session id of OpenCode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIdError {
    /// It does not start with `ses`.
    Prefix,
    /// It is longer than the protocol allows.
    TooLong,
    /// It holds a character other than a letter, a digit, `_` or `-`.
    Character,
}

impl fmt::Display for SessionIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Prefix => "invalid session id: expected the prefix ses",
            Self::TooLong => "invalid session id: too long",
            Self::Character => "invalid session id: unexpected character",
        };
        f.write_str(text)
    }
}

impl std::error::Error for SessionIdError {}

/// Accepts the session id shape of OpenCode: `ses` followed by letters, digits, `_` and `-`.
pub fn check_session_id(id: &str) -> Result<(), SessionIdError> {
    if !id.starts_with(PREFIX) {
        Err(SessionIdError::Prefix)
    } else if id.len() > MAX_LEN {
        Err(SessionIdError::TooLong)
    } else if !id.bytes().all(is_id_byte) {
        Err(SessionIdError::Character)
    } else {
        Ok(())
    }
}

fn is_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_starts_with_ses() {
        assert_eq!(check_session_id("ses_2c9af86fd001"), Ok(()));
        assert_eq!(check_session_id("ses"), Ok(()));
        assert_eq!(
            check_session_id("msg_2c9af86fd001"),
            Err(SessionIdError::Prefix)
        );
        assert_eq!(check_session_id(""), Err(SessionIdError::Prefix));
    }

    #[test]
    fn a_session_id_cannot_leave_a_path_or_a_command_line() {
        for refused in ["ses/../x", "ses x", "ses\n", "ses;rm", "ses\u{e9}"] {
            assert_eq!(
                check_session_id(refused),
                Err(SessionIdError::Character),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_session_id_is_bounded() {
        assert_eq!(
            check_session_id(&format!("ses{}", "a".repeat(MAX_LEN - 3))),
            Ok(())
        );
        assert_eq!(
            check_session_id(&format!("ses{}", "a".repeat(MAX_LEN))),
            Err(SessionIdError::TooLong)
        );
    }
}
