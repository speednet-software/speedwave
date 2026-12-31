use crate::configuration::{Configuration, DefaultPair};
use crate::kind::Kind;
use std::collections::HashSet;

const NAME_MAX_CHARS: usize = 64;

const MODEL_PUNCTUATION: &str = "._:/@+-~[],=";

#[derive(Clone, Copy)]
struct Rules {
    one_entry_per_kind: bool,
}

impl Rules {
    const CURRENT: Rules = Rules {
        one_entry_per_kind: true,
    };
}

/// Why a list of configurations is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationError {
    /// An id is empty.
    EmptyId,
    /// Two configurations share an id.
    DuplicateId(String),
    /// Two configurations share a kind.
    DuplicateKind(Kind),
    /// A name is empty, too long, padded or holds a control character.
    InvalidName(String),
    /// A model is no word a provider can name a model with.
    InvalidModel(String),
    /// A local server has no address or no model.
    IncompleteLocalServer,
    /// A context window is zero.
    ZeroContextTokens(String),
    /// The default pair names a configuration that does not exist.
    UnknownDefault(String),
    /// A key or a header is empty.
    EmptyCredential,
    /// A key or a header holds a control character.
    ControlCharacterInCredential,
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyId => write!(f, "a configuration has an empty id"),
            Self::DuplicateId(id) => write!(f, "two configurations share the id '{id}'"),
            Self::DuplicateKind(kind) => {
                write!(f, "a second configuration of kind {kind:?} is not allowed")
            }
            Self::InvalidName(id) => write!(f, "the name of configuration '{id}' is not valid"),
            Self::InvalidModel(id) => write!(f, "the model of configuration '{id}' is not valid"),
            Self::IncompleteLocalServer => {
                write!(f, "a local server needs an address and a model")
            }
            Self::ZeroContextTokens(id) => write!(
                f,
                "context_tokens of configuration '{id}' must be greater than 0"
            ),
            Self::UnknownDefault(id) => {
                write!(f, "the default names the unknown configuration '{id}'")
            }
            Self::EmptyCredential => write!(f, "a key or header must not be empty"),
            Self::ControlCharacterInCredential => {
                write!(f, "a key or header must not contain control characters")
            }
        }
    }
}

impl std::error::Error for ValidationError {}

/// Checks the configurations against the rules in force.
pub fn validate(configurations: &[Configuration]) -> Result<(), ValidationError> {
    validate_with(configurations, Rules::CURRENT)
}

fn validate_with(configurations: &[Configuration], rules: Rules) -> Result<(), ValidationError> {
    let mut ids = HashSet::new();
    let mut kinds = HashSet::new();
    configurations
        .iter()
        .try_for_each(|configuration| check(configuration, rules, &mut ids, &mut kinds))
}

/// Checks that a configuration the person saves has what its kind needs.
pub fn validate_complete(configuration: &Configuration) -> Result<(), ValidationError> {
    let incomplete = configuration.kind == Kind::LocalServer
        && (configuration.base_url.is_none() || configuration.model.is_none());
    if incomplete {
        Err(ValidationError::IncompleteLocalServer)
    } else {
        Ok(())
    }
}

/// Checks that the default pair names an existing configuration.
pub fn validate_default(
    configurations: &[Configuration],
    default: &DefaultPair,
) -> Result<(), ValidationError> {
    if configurations
        .iter()
        .any(|c| c.id == default.configuration_id)
    {
        Ok(())
    } else {
        Err(ValidationError::UnknownDefault(
            default.configuration_id.clone(),
        ))
    }
}

fn check<'a>(
    configuration: &'a Configuration,
    rules: Rules,
    ids: &mut HashSet<&'a str>,
    kinds: &mut HashSet<Kind>,
) -> Result<(), ValidationError> {
    if configuration.id.is_empty() {
        Err(ValidationError::EmptyId)
    } else if !ids.insert(configuration.id.as_str()) {
        Err(ValidationError::DuplicateId(configuration.id.clone()))
    } else if !is_valid_name(&configuration.name) {
        Err(ValidationError::InvalidName(configuration.id.clone()))
    } else if configuration
        .model
        .as_deref()
        .is_some_and(|model| !model.trim().is_empty() && !is_valid_model(model))
    {
        Err(ValidationError::InvalidModel(configuration.id.clone()))
    } else if configuration.context_tokens == Some(0) {
        Err(ValidationError::ZeroContextTokens(configuration.id.clone()))
    } else if !kinds.insert(configuration.kind) && rules.one_entry_per_kind {
        Err(ValidationError::DuplicateKind(configuration.kind))
    } else {
        Ok(())
    }
}

/// Whether `model` is one word a provider can name a model with.
pub fn is_valid_model(model: &str) -> bool {
    !model.is_empty() && !model.starts_with('-') && model.chars().all(is_model_character)
}

fn is_model_character(character: char) -> bool {
    character.is_alphanumeric() || MODEL_PUNCTUATION.contains(character)
}

fn is_valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name == name.trim()
        && name.chars().count() <= NAME_MAX_CHARS
        && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(id: &str, kind: Kind) -> Configuration {
        Configuration::new(id, kind)
    }

    #[test]
    fn distinct_ids_and_kinds_pass() {
        let list = [
            config("anthropic", Kind::AnthropicSubscription),
            config("openrouter", Kind::OpenRouter),
        ];

        assert_eq!(validate(&list), Ok(()));
    }

    #[test]
    fn an_empty_list_passes() {
        assert_eq!(validate(&[]), Ok(()));
    }

    #[test]
    fn a_repeated_id_is_refused() {
        let list = [
            config("one", Kind::OpenRouter),
            config("one", Kind::LocalServer),
        ];

        assert_eq!(
            validate(&list),
            Err(ValidationError::DuplicateId("one".to_string()))
        );
    }

    #[test]
    fn an_empty_id_is_refused() {
        assert_eq!(
            validate(&[config("", Kind::OpenRouter)]),
            Err(ValidationError::EmptyId)
        );
    }

    #[test]
    fn a_second_configuration_of_one_kind_is_refused_by_the_rules_in_force() {
        let list = [
            config("key-a", Kind::AnthropicApiKey),
            config("key-b", Kind::AnthropicApiKey),
        ];

        assert_eq!(
            validate(&list),
            Err(ValidationError::DuplicateKind(Kind::AnthropicApiKey))
        );
    }

    #[test]
    fn with_the_kind_rule_off_two_configurations_of_one_kind_pass() {
        let list = [
            config("key-a", Kind::AnthropicApiKey),
            config("key-b", Kind::AnthropicApiKey),
        ];
        let rules = Rules {
            one_entry_per_kind: false,
        };

        assert_eq!(validate_with(&list, rules), Ok(()));
    }

    #[test]
    fn the_id_rule_holds_with_the_kind_rule_off() {
        let list = [
            config("same", Kind::AnthropicApiKey),
            config("same", Kind::AnthropicApiKey),
        ];
        let rules = Rules {
            one_entry_per_kind: false,
        };

        assert_eq!(
            validate_with(&list, rules),
            Err(ValidationError::DuplicateId("same".to_string()))
        );
    }

    #[test]
    fn a_model_that_could_pass_as_a_flag_or_holds_a_control_character_is_refused() {
        for model in ["-x", "--dangerous", "a\nb", "a\u{7}b"] {
            let mut entry = config("one", Kind::OpenRouter);
            entry.model = Some(model.to_string());

            assert_eq!(
                validate(&[entry]),
                Err(ValidationError::InvalidModel("one".to_string())),
                "{model:?}"
            );
        }
    }

    #[test]
    fn a_model_a_shell_would_read_as_more_than_a_word_is_refused() {
        for character in "'\"`$;&|<>()\\*?!#%^{} \u{a0}".chars() {
            let model = format!("vendor/a{character}b");

            assert!(!is_valid_model(&model), "{model:?}");
        }
    }

    #[test]
    fn the_ids_providers_use_and_no_model_pass() {
        for model in [
            "vendor/model-1",
            "anthropic/claude-sonnet-5:free",
            "~vendor/latest",
            "qwen3@q4_k_m",
            "claude-opus-4-8[1m]",
            "Qwen2.5-Coder-32B-Instruct.gguf",
            "a+b,c",
            "modèle",
        ] {
            let mut entry = config("one", Kind::OpenRouter);
            entry.model = Some(model.to_string());

            assert_eq!(validate(&[entry]), Ok(()), "{model:?}");
        }
        assert_eq!(validate(&[config("two", Kind::OpenRouter)]), Ok(()));
    }

    #[test]
    fn only_a_local_server_needs_an_address_and_a_model() {
        let mut server = config("local", Kind::LocalServer);
        assert_eq!(
            validate_complete(&server),
            Err(ValidationError::IncompleteLocalServer)
        );
        server.base_url = Some("http://host.docker.internal:4000".to_string());
        assert!(validate_complete(&server).is_err());
        server.model = Some("qwen".to_string());
        assert_eq!(validate_complete(&server), Ok(()));

        assert_eq!(
            validate_complete(&config("anthropic", Kind::AnthropicSubscription)),
            Ok(())
        );
    }

    #[test]
    fn a_context_window_of_zero_is_refused_and_a_positive_or_unknown_one_passes() {
        let with_window = |window: Option<u32>| {
            let mut entry = config("one", Kind::OpenRouter);
            entry.context_tokens = window;
            validate(&[entry])
        };

        assert_eq!(
            with_window(Some(0)),
            Err(ValidationError::ZeroContextTokens("one".to_string()))
        );
        assert_eq!(with_window(Some(1)), Ok(()));
        assert_eq!(with_window(None), Ok(()));
    }

    #[test]
    fn a_bad_name_is_refused() {
        let long = "x".repeat(NAME_MAX_CHARS + 1);
        for name in ["", "   ", " padded", "padded ", "tab\there", long.as_str()] {
            let mut entry = config("one", Kind::OpenRouter);
            entry.name = name.to_string();

            assert_eq!(
                validate(&[entry]),
                Err(ValidationError::InvalidName("one".to_string())),
                "{name:?}"
            );
        }
    }

    #[test]
    fn a_name_of_the_limit_length_with_unicode_passes() {
        let mut entry = config("one", Kind::OpenRouter);
        entry.name = "ż".repeat(NAME_MAX_CHARS);

        assert_eq!(validate(&[entry]), Ok(()));
    }

    #[test]
    fn the_default_must_name_an_existing_configuration() {
        let list = [config("anthropic", Kind::AnthropicSubscription)];
        let pair = |id: &str| DefaultPair {
            harness: "claude-code".to_string(),
            model: None,
            configuration_id: id.to_string(),
        };

        assert_eq!(validate_default(&list, &pair("anthropic")), Ok(()));
        assert_eq!(
            validate_default(&list, &pair("gone")),
            Err(ValidationError::UnknownDefault("gone".to_string()))
        );
    }
}
