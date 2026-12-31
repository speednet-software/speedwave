use std::fmt;

use serde::{Deserialize, Serialize};
use speedwave_harness_protocol::{Reason, Violation};

use crate::system_config::PROVIDER_PREFIX;

/// Environment variable that names the provider file the core renders.
pub const LLM_FILE_ENV: &str = "SPEEDWAVE_OPENCODE_LLM_FILE";

pub(crate) const MAX_LLM_FILE_BYTES: usize = 256 * 1024;

const MAX_PROVIDERS: usize = 16;
const MAX_MODELS: usize = 256;
const MAX_NAME_LEN: usize = 64;
const MAX_DISPLAY_NAME_LEN: usize = 128;
const MAX_URL_LEN: usize = 512;
const MAX_PATH_LEN: usize = 256;
const MAX_MODEL_ID_LEN: usize = 128;
const MAX_CONTEXT_WINDOW: u64 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProviderKind {
    Anthropic,
    Openai,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LlmModel {
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    pub(crate) context_window: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LlmProvider {
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) display_name: Option<String>,
    pub(crate) kind: ProviderKind,
    pub(crate) base_url: String,
    pub(crate) caller_token_file: String,
    pub(crate) models: Vec<LlmModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LlmFile {
    pub(crate) providers: Vec<LlmProvider>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LlmFileError {
    TooLarge,
    Malformed,
    Invalid(Violation),
}

impl fmt::Display for LlmFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "the provider file is over {MAX_LLM_FILE_BYTES} bytes"),
            Self::Malformed => write!(f, "the provider file is not valid"),
            Self::Invalid(violation) => write!(f, "the provider file: {violation}"),
        }
    }
}

impl std::error::Error for LlmFileError {}

pub(crate) fn parse_llm_file(text: &str) -> Result<LlmFile, LlmFileError> {
    if text.len() > MAX_LLM_FILE_BYTES {
        return Err(LlmFileError::TooLarge);
    }
    let file: LlmFile = serde_json::from_str(text).map_err(|_| LlmFileError::Malformed)?;
    check_file(&file).map_err(LlmFileError::Invalid)?;
    Ok(file)
}

impl LlmFile {
    pub(crate) fn find_model(&self, id: &str) -> Option<(&LlmProvider, &LlmModel)> {
        self.providers
            .iter()
            .find_map(|p| p.models.iter().find(|m| m.id == id).map(|m| (p, m)))
    }

    pub(crate) fn first_model(&self) -> Option<(&LlmProvider, &LlmModel)> {
        self.providers
            .iter()
            .find_map(|p| p.models.first().map(|m| (p, m)))
    }
}

type Checked = Result<(), Violation>;

fn check_file(file: &LlmFile) -> Checked {
    count("providers", file.providers.len(), 1, MAX_PROVIDERS)?;
    file.providers.iter().try_for_each(check_provider)?;
    let mut names: Vec<&str> = file.providers.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    consistent("providers", names.len() == file.providers.len())
}

fn check_provider(provider: &LlmProvider) -> Checked {
    check_name(&provider.name)?;
    if let Some(display) = &provider.display_name {
        plain("display_name", display, MAX_DISPLAY_NAME_LEN)?;
    }
    check_base_url(&provider.base_url)?;
    check_token_file(&provider.caller_token_file)?;
    count("models", provider.models.len(), 1, MAX_MODELS)?;
    provider.models.iter().try_for_each(check_model)?;
    let mut ids: Vec<&str> = provider.models.iter().map(|m| m.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    consistent("models", ids.len() == provider.models.len())
}

fn check_name(name: &str) -> Checked {
    let tail = name.strip_prefix(PROVIDER_PREFIX).unwrap_or_default();
    if tail.is_empty() {
        return Err(violation("name", Reason::Empty));
    }
    if name.len() > MAX_NAME_LEN {
        return Err(violation("name", Reason::TooLong { max: MAX_NAME_LEN }));
    }
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    if !tail.bytes().all(allowed) {
        return Err(violation("name", Reason::BadCharacter));
    }
    Ok(())
}

fn check_base_url(url: &str) -> Checked {
    plain("base_url", url, MAX_URL_LEN)?;
    let scheme_ok = url.starts_with("http://") || url.starts_with("https://");
    if !scheme_ok || url.chars().any(char::is_whitespace) {
        return Err(violation("base_url", Reason::BadCharacter));
    }
    Ok(())
}

fn check_token_file(path: &str) -> Checked {
    plain("caller_token_file", path, MAX_PATH_LEN)?;
    let bad = |c: char| c.is_whitespace() || matches!(c, '{' | '}');
    if !path.starts_with('/') || path.chars().any(bad) {
        return Err(violation("caller_token_file", Reason::BadCharacter));
    }
    Ok(())
}

fn check_model(model: &LlmModel) -> Checked {
    if model.id.is_empty() {
        return Err(violation("id", Reason::Empty));
    }
    if model.id.len() > MAX_MODEL_ID_LEN {
        return Err(violation(
            "id",
            Reason::TooLong {
                max: MAX_MODEL_ID_LEN,
            },
        ));
    }
    let allowed = |b: u8| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/' | b'[' | b']')
    };
    if !model.id.bytes().all(allowed) {
        return Err(violation("id", Reason::BadCharacter));
    }
    if let Some(name) = &model.name {
        plain("name", name, MAX_DISPLAY_NAME_LEN)?;
    }
    consistent(
        "context_window",
        (1..=MAX_CONTEXT_WINDOW).contains(&model.context_window),
    )
}

fn plain(field: &'static str, value: &str, max: usize) -> Checked {
    if value.is_empty() {
        return Err(violation(field, Reason::Empty));
    }
    if value.len() > max {
        return Err(violation(field, Reason::TooLong { max }));
    }
    if value.chars().any(char::is_control) {
        return Err(violation(field, Reason::BadCharacter));
    }
    Ok(())
}

fn count(field: &'static str, len: usize, min: usize, max: usize) -> Checked {
    if len < min {
        return Err(violation(field, Reason::Empty));
    }
    if len > max {
        return Err(violation(field, Reason::TooMany { max }));
    }
    Ok(())
}

fn consistent(field: &'static str, holds: bool) -> Checked {
    if holds {
        Ok(())
    } else {
        Err(violation(field, Reason::Inconsistent))
    }
}

fn violation(field: &'static str, reason: Reason) -> Violation {
    Violation { field, reason }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

    use serde_json::{json, Value};

    use super::*;

    fn valid() -> Value {
        json!({
            "providers": [{
                "name": "sw-openrouter",
                "display_name": "OpenRouter",
                "kind": "custom",
                "base_url": "http://proxy:4000/v1",
                "caller_token_file": "/run/speedwave/secrets/caller-token",
                "models": [
                    {"id": "sw-openrouter/anthropic/claude-sonnet-5.5", "context_window": 200000},
                    {"id": "local/qwen3:32b", "name": "Qwen", "context_window": 32768}
                ]
            }]
        })
    }

    fn parse(value: &Value) -> Result<LlmFile, LlmFileError> {
        parse_llm_file(&value.to_string())
    }

    fn violation_of(value: &Value) -> Violation {
        match parse(value) {
            Err(LlmFileError::Invalid(violation)) => violation,
            other => panic!("expected a violation, got {other:?}"),
        }
    }

    #[test]
    fn a_rendered_file_is_read_with_its_providers_and_models() {
        let file = parse(&valid()).unwrap();

        assert_eq!(file.providers.len(), 1);
        assert_eq!(file.providers[0].kind, ProviderKind::Custom);
        assert_eq!(file.providers[0].models[1].context_window, 32768);
        assert_eq!(
            file.find_model("local/qwen3:32b")
                .map(|(p, _)| p.name.as_str()),
            Some("sw-openrouter")
        );
    }

    #[test]
    fn a_file_the_core_wrote_survives_a_round_trip() {
        let file = parse(&valid()).unwrap();

        let again = parse_llm_file(&serde_json::to_string(&file).unwrap()).unwrap();

        assert_eq!(again, file);
    }

    #[test]
    fn a_provider_outside_the_allowed_prefix_is_refused() {
        for name in ["openrouter", "sw-", "sw-Upper", "sw-a b", "sw-a/b"] {
            let mut file = valid();
            file["providers"][0]["name"] = json!(name);
            assert_eq!(violation_of(&file).field, "name", "{name}");
        }
    }

    #[test]
    fn the_caller_token_reference_cannot_break_out_of_its_template() {
        for path in ["relative", "/a}b", "/a{b", "/a b", "/a\nb", ""] {
            let mut file = valid();
            file["providers"][0]["caller_token_file"] = json!(path);
            assert_eq!(violation_of(&file).field, "caller_token_file", "{path:?}");
        }
    }

    #[test]
    fn a_base_url_must_be_http_without_whitespace() {
        for url in ["ftp://x", "proxy:4000", "http://a b", "http://a\n", ""] {
            let mut file = valid();
            file["providers"][0]["base_url"] = json!(url);
            assert_eq!(violation_of(&file).field, "base_url", "{url:?}");
        }
    }

    #[test]
    fn model_fields_are_bounded() {
        let mut file = valid();
        file["providers"][0]["models"][0]["context_window"] = json!(0);
        assert_eq!(violation_of(&file).field, "context_window");

        let mut file = valid();
        file["providers"][0]["models"][0]["id"] = json!("a".repeat(MAX_MODEL_ID_LEN + 1));
        assert_eq!(violation_of(&file).field, "id");

        let mut file = valid();
        file["providers"][0]["models"][0]["id"] = json!("bad id");
        assert_eq!(violation_of(&file).field, "id");

        let mut file = valid();
        file["providers"][0]["models"] = json!([]);
        assert_eq!(violation_of(&file).field, "models");
    }

    #[test]
    fn duplicates_and_unknown_fields_are_refused() {
        let mut file = valid();
        let provider = file["providers"][0].clone();
        file["providers"] = json!([provider.clone(), provider]);
        assert_eq!(violation_of(&file).field, "providers");

        let mut file = valid();
        file["providers"][0]["api_key"] = json!("x");
        assert_eq!(parse(&file), Err(LlmFileError::Malformed));
    }

    #[test]
    fn an_oversize_or_broken_file_is_refused() {
        assert_eq!(
            parse_llm_file(&" ".repeat(MAX_LLM_FILE_BYTES + 1)),
            Err(LlmFileError::TooLarge)
        );
        assert_eq!(parse_llm_file("{"), Err(LlmFileError::Malformed));
        assert_eq!(
            parse_llm_file(r#"{"providers":[]}"#)
                .map_err(|e| matches!(e, LlmFileError::Invalid(_))),
            Err(true)
        );
    }
}
