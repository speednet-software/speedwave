use crate::validation::ValidationError;

/// A secret a configuration stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credential {
    /// An API key.
    Key,
    /// Custom headers, one per line.
    Headers,
}

impl Credential {
    /// The words a message names the credential with.
    pub fn label(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Headers => "custom headers",
        }
    }

    /// The value to store for `raw`.
    pub fn clean(self, raw: &str) -> Result<String, ValidationError> {
        let value = raw.trim();
        let value = value.strip_prefix("Bearer ").unwrap_or(value).trim();
        let newline_allowed = matches!(self, Self::Headers);
        if value.is_empty() {
            return Err(ValidationError::EmptyCredential);
        }
        if value
            .chars()
            .any(|c| c.is_control() && !(newline_allowed && c == '\n'))
        {
            return Err(ValidationError::ControlCharacterInCredential);
        }
        Ok(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_stored_without_padding_and_without_the_bearer_prefix() {
        assert_eq!(
            Credential::Key.clean("  Bearer sk-abc \n"),
            Ok("sk-abc".to_string())
        );
    }

    #[test]
    fn an_empty_value_is_refused() {
        for raw in ["", "   "] {
            assert_eq!(
                Credential::Key.clean(raw),
                Err(ValidationError::EmptyCredential),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn a_key_takes_no_newline_and_headers_take_one_per_line() {
        assert_eq!(
            Credential::Key.clean("sk-a\nb"),
            Err(ValidationError::ControlCharacterInCredential)
        );
        assert_eq!(
            Credential::Headers.clean("X-A: 1\nX-B: 2"),
            Ok("X-A: 1\nX-B: 2".to_string())
        );
    }

    #[test]
    fn another_control_character_is_refused_in_a_key_and_in_headers() {
        for credential in [Credential::Key, Credential::Headers] {
            assert_eq!(
                credential.clean("a\u{7}b"),
                Err(ValidationError::ControlCharacterInCredential),
                "{credential:?}"
            );
        }
    }
}
