use crate::kind::Kind;
use crate::model::DEFAULT_MODEL_ALIAS;
use crate::validation::is_valid_model;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One LLM configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Configuration {
    /// Unique slug of the configuration.
    pub id: String,
    /// What the configuration connects to.
    pub kind: Kind,
    /// The name the person sees.
    pub name: String,
    /// Address of a server the person runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The model the configuration routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Context window of the model, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    /// A key is stored.
    #[serde(default)]
    pub has_api_key: bool,
    /// Custom headers are stored.
    #[serde(default)]
    pub has_custom_headers: bool,
}

impl Configuration {
    /// A configuration of `kind` with its default name and no stored values.
    pub fn new(id: impl Into<String>, kind: Kind) -> Self {
        Self {
            id: id.into(),
            kind,
            name: kind.default_name().to_string(),
            base_url: None,
            model: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
        }
    }

    /// An id for a new configuration of `kind` that none of `existing` has.
    pub fn unused_id(kind: Kind, existing: &[Configuration]) -> String {
        let stem = kind.id_stem();
        let taken = |id: &str| existing.iter().any(|c| c.id == id);
        let numbered = (2u32..).map(|n| format!("{stem}-{n}"));
        std::iter::once(stem.to_string())
            .chain(numbered)
            .find(|id| !taken(id))
            .unwrap_or_else(|| stem.to_string())
    }
}

/// The harness, model and configuration new chats and the CLI start with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultPair {
    /// Slug of the harness plugin.
    pub harness: String,
    /// The model, or none for the account default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The configuration the harness runs on.
    pub configuration_id: String,
}

/// The pair one conversation runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationPair {
    /// The harness, the model and the configuration.
    #[serde(flatten)]
    pub pair: DefaultPair,
    /// Context window of a model the configuration does not store, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
}

impl ConversationPair {
    /// Whether the pair names a harness and a configuration, and no model it could not start.
    pub fn is_well_formed(&self) -> bool {
        !self.pair.harness.is_empty()
            && !self.pair.configuration_id.is_empty()
            && self.pair.model.as_deref().is_none_or(is_valid_model)
    }

    /// The pair after its session took `model` on `kind`.
    pub fn on_model(
        &self,
        kind: Kind,
        model: &str,
        context_tokens: Option<u32>,
        lists: impl Fn(&str) -> bool,
    ) -> Self {
        let named = Some(model.to_string());
        let (model, context_tokens) = if kind.is_anthropic() && model == DEFAULT_MODEL_ALIAS {
            (None, None)
        } else if kind.is_anthropic() && lists(model) {
            (named, None)
        } else if kind.is_anthropic() || model == DEFAULT_MODEL_ALIAS || named == self.pair.model {
            (self.pair.model.clone(), self.context_tokens)
        } else {
            (named, context_tokens)
        };
        Self {
            pair: DefaultPair {
                model,
                ..self.pair.clone()
            },
            context_tokens,
        }
    }
}

impl From<DefaultPair> for ConversationPair {
    fn from(pair: DefaultPair) -> Self {
        Self {
            pair,
            context_tokens: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(model: Option<&str>, context_tokens: Option<u32>) -> ConversationPair {
        ConversationPair {
            pair: DefaultPair {
                harness: "claude-code".to_string(),
                model: model.map(str::to_string),
                configuration_id: "any".to_string(),
            },
            context_tokens,
        }
    }

    #[test]
    fn a_routed_conversation_takes_the_model_and_the_window_of_a_switch() {
        let started = conversation(Some("vendor/x"), Some(1_000));
        let after = |model, window| started.on_model(Kind::OpenRouter, model, window, |_| false);

        assert_eq!(
            after("vendor/y", Some(2_000)),
            conversation(Some("vendor/y"), Some(2_000))
        );
        assert_eq!(
            after("vendor/y", None),
            conversation(Some("vendor/y"), None)
        );
        assert_eq!(after("vendor/x", None), started);
        assert_eq!(after("default", None), started);
    }

    #[test]
    fn an_anthropic_conversation_takes_a_listed_model_and_the_account_default() {
        let started = conversation(Some("claude-opus-5"), None);
        let after = |model| {
            started.on_model(Kind::AnthropicSubscription, model, Some(1), |listed| {
                listed == "claude-sonnet-5[1m]"
            })
        };

        assert_eq!(
            after("claude-sonnet-5[1m]"),
            conversation(Some("claude-sonnet-5[1m]"), None)
        );
        assert_eq!(after("default"), conversation(None, None));
        assert_eq!(after("opus"), started);
    }

    #[test]
    fn a_conversation_pair_is_stored_as_the_flat_pair_with_an_optional_window() {
        let text = |pair: &ConversationPair| serde_json::to_string(pair).unwrap_or_default();

        assert_eq!(
            text(&conversation(Some("vendor/x"), Some(8_192))),
            r#"{"harness":"claude-code","model":"vendor/x","configuration_id":"any","context_tokens":8192}"#
        );
        assert_eq!(
            text(&conversation(None, None)),
            r#"{"harness":"claude-code","configuration_id":"any"}"#
        );
        assert_eq!(
            serde_json::from_str::<ConversationPair>(
                r#"{"harness":"claude-code","model":null,"configuration_id":"any"}"#
            )
            .ok(),
            Some(conversation(None, None))
        );
    }

    #[test]
    fn a_first_configuration_of_a_kind_takes_the_stem_of_the_kind() {
        let id = Configuration::unused_id(Kind::OpenRouter, &[]);

        assert_eq!(id, "openrouter");
    }

    #[test]
    fn a_taken_stem_gets_the_next_free_number() {
        let taken = [
            Configuration::new("openai", Kind::OpenAiApiKey),
            Configuration::new("openai-2", Kind::OpenAiApiKey),
        ];

        assert_eq!(
            Configuration::unused_id(Kind::OpenAiApiKey, &taken),
            "openai-3"
        );
    }

    #[test]
    fn an_id_is_unused_across_kinds() {
        let taken = [Configuration::new("local", Kind::OpenRouter)];

        assert_eq!(
            Configuration::unused_id(Kind::LocalServer, &taken),
            "local-2"
        );
    }
}
