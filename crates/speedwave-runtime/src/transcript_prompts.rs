use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

const MAX_PROMPTS: usize = 20;
const NAME_CHARS: std::ops::RangeInclusive<usize> = 1..=60;
const TEXT_CHARS: std::ops::RangeInclusive<usize> = 1..=10_000;

/// A named chat prompt.
#[derive(Serialize, Deserialize, Clone, PartialEq, schemars::JsonSchema)]
pub struct TranscriptPrompt {
    /// The prompt's name.
    pub name: String,
    /// The prompt's text.
    pub text: String,
}

impl fmt::Debug for TranscriptPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranscriptPrompt")
            .field("name_chars", &self.name.chars().count())
            .field("text_chars", &self.text.chars().count())
            .finish()
    }
}

/// Why a prompt list is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptPromptsError {
    /// The list is too long.
    TooMany,
    /// The name at this position has a bad length.
    NameLength(usize),
    /// The text at this position has a bad length.
    TextLength(usize),
    /// The name at this position is a repeat.
    DuplicateName(usize),
}

impl fmt::Display for TranscriptPromptsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany => write!(f, "at most {MAX_PROMPTS} prompts are allowed"),
            Self::NameLength(i) => write!(
                f,
                "prompt {}: the name must have {} to {} characters",
                i + 1,
                NAME_CHARS.start(),
                NAME_CHARS.end()
            ),
            Self::TextLength(i) => write!(
                f,
                "prompt {}: the text must have {} to {} characters",
                i + 1,
                TEXT_CHARS.start(),
                TEXT_CHARS.end()
            ),
            Self::DuplicateName(i) => write!(f, "prompt {}: the name is already used", i + 1),
        }
    }
}

impl std::error::Error for TranscriptPromptsError {}

pub(crate) fn validated(
    prompts: Vec<TranscriptPrompt>,
) -> Result<Vec<TranscriptPrompt>, TranscriptPromptsError> {
    validate(&prompts)?;
    Ok(prompts
        .iter()
        .map(|p| TranscriptPrompt {
            name: trimmed(&p.name).to_string(),
            text: trimmed(&p.text).to_string(),
        })
        .collect())
}

fn validate(prompts: &[TranscriptPrompt]) -> Result<(), TranscriptPromptsError> {
    if prompts.len() > MAX_PROMPTS {
        return Err(TranscriptPromptsError::TooMany);
    }
    let mut seen = HashSet::new();
    prompts
        .iter()
        .enumerate()
        .try_for_each(|(i, prompt)| check(i, prompt, &mut seen))
}

fn check(
    index: usize,
    prompt: &TranscriptPrompt,
    seen: &mut HashSet<String>,
) -> Result<(), TranscriptPromptsError> {
    let name = trimmed(&prompt.name);
    if !NAME_CHARS.contains(&name.chars().count()) {
        Err(TranscriptPromptsError::NameLength(index))
    } else if !TEXT_CHARS.contains(&trimmed(&prompt.text).chars().count()) {
        Err(TranscriptPromptsError::TextLength(index))
    } else if !seen.insert(name.to_lowercase()) {
        Err(TranscriptPromptsError::DuplicateName(index))
    } else {
        Ok(())
    }
}

fn trimmed(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn prompt(name: &str, text: &str) -> TranscriptPrompt {
        TranscriptPrompt {
            name: name.to_string(),
            text: text.to_string(),
        }
    }

    fn numbered(count: usize) -> Vec<TranscriptPrompt> {
        (0..count)
            .map(|i| prompt(&format!("name {i}"), "text"))
            .collect()
    }

    #[test]
    fn an_empty_list_is_valid() {
        assert_eq!(validate(&[]), Ok(()));
    }

    #[test]
    fn twenty_prompts_pass_and_twenty_one_fail() {
        assert_eq!(validate(&numbered(20)), Ok(()));
        assert_eq!(
            validate(&numbered(21)),
            Err(TranscriptPromptsError::TooMany)
        );
    }

    #[test]
    fn a_name_of_one_to_sixty_characters_passes() {
        assert_eq!(validate(&[prompt("a", "t")]), Ok(()));
        assert_eq!(validate(&[prompt(&"a".repeat(60), "t")]), Ok(()));
        assert_eq!(
            validate(&[prompt(&"a".repeat(61), "t")]),
            Err(TranscriptPromptsError::NameLength(0))
        );
    }

    #[test]
    fn an_empty_or_blank_name_fails() {
        assert_eq!(
            validate(&[prompt("", "t")]),
            Err(TranscriptPromptsError::NameLength(0))
        );
        assert_eq!(
            validate(&[prompt("a", "t"), prompt(" \t\n ", "t")]),
            Err(TranscriptPromptsError::NameLength(1))
        );
    }

    #[test]
    fn name_length_ignores_surrounding_whitespace() {
        let padded = format!("  {}  ", "a".repeat(60));
        assert_eq!(validate(&[prompt(&padded, "t")]), Ok(()));
        let too_long = format!("  {}  ", "a".repeat(61));
        assert_eq!(
            validate(&[prompt(&too_long, "t")]),
            Err(TranscriptPromptsError::NameLength(0))
        );
    }

    #[test]
    fn a_text_of_one_to_ten_thousand_characters_passes() {
        assert_eq!(validate(&[prompt("n", "t")]), Ok(()));
        assert_eq!(validate(&[prompt("n", &"t".repeat(10_000))]), Ok(()));
        assert_eq!(
            validate(&[prompt("n", &"t".repeat(10_001))]),
            Err(TranscriptPromptsError::TextLength(0))
        );
    }

    #[test]
    fn an_empty_or_blank_text_fails() {
        assert_eq!(
            validate(&[prompt("n", "")]),
            Err(TranscriptPromptsError::TextLength(0))
        );
        assert_eq!(
            validate(&[prompt("n", "  \r\n\t ")]),
            Err(TranscriptPromptsError::TextLength(0))
        );
    }

    #[test]
    fn text_length_ignores_surrounding_whitespace() {
        let padded = format!("\n{}\n", "t".repeat(10_000));
        assert_eq!(validate(&[prompt("n", &padded)]), Ok(()));
    }

    #[test]
    fn lengths_count_characters_not_bytes() {
        assert_eq!(validate(&[prompt(&"ł".repeat(60), "t")]), Ok(()));
        assert_eq!(validate(&[prompt(&"😀".repeat(60), "t")]), Ok(()));
        assert_eq!(
            validate(&[prompt(&"ł".repeat(61), "t")]),
            Err(TranscriptPromptsError::NameLength(0))
        );
        assert_eq!(validate(&[prompt("n", &"ł".repeat(10_000))]), Ok(()));
        assert_eq!(validate(&[prompt("n", &"😀".repeat(10_000))]), Ok(()));
        assert_eq!(
            validate(&[prompt("n", &"😀".repeat(10_001))]),
            Err(TranscriptPromptsError::TextLength(0))
        );
    }

    #[test]
    fn names_are_unique_ignoring_case_and_padding() {
        assert_eq!(
            validate(&[prompt("Daily note", "t"), prompt("  daily NOTE ", "t")]),
            Err(TranscriptPromptsError::DuplicateName(1))
        );
        assert_eq!(
            validate(&[prompt("Zażółć", "t"), prompt("ZAŻÓŁĆ", "t")]),
            Err(TranscriptPromptsError::DuplicateName(1))
        );
        assert_eq!(
            validate(&[prompt("Daily note", "t"), prompt("Daily notes", "t")]),
            Ok(())
        );
    }

    #[test]
    fn transcript_prompt_limits_and_fields_match_ts_mirror() {
        let limits = include_str!(
            "../../../desktop/src/src/app/meeting-transcription/transcript-prompts.ts"
        );
        let model = include_str!("../../../desktop/src/src/app/models/transcript.ts");
        for expected in [
            format!("MAX_TRANSCRIPT_PROMPTS = {MAX_PROMPTS};"),
            format!("TRANSCRIPT_PROMPT_NAME_MAX_CHARS = {};", NAME_CHARS.end()),
            format!("TRANSCRIPT_PROMPT_TEXT_MAX_CHARS = {};", TEXT_CHARS.end()),
        ] {
            assert!(
                limits.contains(&expected),
                "transcript-prompts.ts must have `{expected}`"
            );
        }
        let json = serde_json::to_value(prompt("n", "t")).unwrap();
        let fields: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(fields, ["name", "text"]);
        assert!(
            model.contains(
                "export interface TranscriptPrompt {\n  name: string;\n  text: string;\n}"
            ),
            "models/transcript.ts must mirror TranscriptPrompt with name and text"
        );
    }

    #[test]
    fn a_byte_order_mark_counts_as_padding() {
        assert_eq!(
            validate(&[prompt("\u{feff}", "t")]),
            Err(TranscriptPromptsError::NameLength(0))
        );
        assert_eq!(validate(&[prompt("n", "\u{feff}t\u{feff}")]), Ok(()));
    }

    #[test]
    fn validated_stores_the_trimmed_name_and_text() {
        let stored = validated(vec![prompt("  Daily \n", "\u{feff} text\r\n")]).unwrap();
        assert_eq!(stored, vec![prompt("Daily", "text")]);
    }

    #[test]
    fn a_text_padded_with_megabytes_of_whitespace_is_stored_as_its_one_character() {
        let padded = format!("a{}", " ".repeat(10_000_000));
        let stored = validated(vec![prompt("n", &padded)]).unwrap();
        assert_eq!(stored[0].text, "a");
    }

    #[test]
    fn the_first_broken_prompt_is_reported() {
        assert_eq!(
            validate(&[prompt("a", "t"), prompt("a", ""), prompt("", "t")]),
            Err(TranscriptPromptsError::TextLength(1))
        );
    }

    #[test]
    fn debug_output_and_error_text_carry_no_prompt_content() {
        let secret = prompt("SENTINEL-997-name", "SENTINEL-997-text");
        assert!(!format!("{secret:?}").contains("SENTINEL-997"));
        let list = vec![secret.clone(), secret];
        let error = validate(&list).unwrap_err();
        assert!(!format!("{error:?} {error}").contains("SENTINEL-997"));
    }

    #[test]
    fn error_texts_name_the_position_and_the_limit() {
        assert_eq!(
            TranscriptPromptsError::TooMany.to_string(),
            "at most 20 prompts are allowed"
        );
        assert_eq!(
            TranscriptPromptsError::NameLength(2).to_string(),
            "prompt 3: the name must have 1 to 60 characters"
        );
        assert_eq!(
            TranscriptPromptsError::TextLength(0).to_string(),
            "prompt 1: the text must have 1 to 10000 characters"
        );
        assert_eq!(
            TranscriptPromptsError::DuplicateName(1).to_string(),
            "prompt 2: the name is already used"
        );
    }
}
