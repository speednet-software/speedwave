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
    /// Context window of the model.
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
    /// A configuration of `kind` with its default name.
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

    /// An unused id for a configuration of `kind`.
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

/// A harness, a model and a configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultPair {
    /// Slug of the harness plugin.
    pub harness: String,
    /// The model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The configuration the harness runs on.
    pub configuration_id: String,
}

/// The pair one conversation runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationPair {
    harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    configuration_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_tokens: Option<u32>,
}

/// The pair of a conversation that starts on the default pair.
pub fn conversation_on(pair: DefaultPair) -> ConversationPair {
    ConversationPair {
        harness: pair.harness,
        model: pair.model,
        configuration_id: pair.configuration_id,
        context_tokens: None,
    }
}

impl ConversationPair {
    /// Slug of the harness plugin.
    pub fn harness(&self) -> &str {
        &self.harness
    }

    /// The model.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// The configuration the harness runs on.
    pub fn configuration_id(&self) -> &str {
        &self.configuration_id
    }

    /// Context window of the model.
    pub fn context_tokens(&self) -> Option<u32> {
        self.context_tokens
    }

    /// Whether every field of the pair is valid.
    pub fn is_well_formed(&self) -> bool {
        !self.harness.is_empty()
            && !self.configuration_id.is_empty()
            && self.model().is_none_or(is_valid_model)
    }

    /// The model to pass on the command line.
    pub fn model_to_pass(&self, kind: Kind) -> Option<&str> {
        self.model().filter(|_| kind.is_anthropic())
    }

    /// The text `--model` takes for the pair.
    pub fn selector(&self) -> String {
        selector_of(self.model(), &self.configuration_id)
    }

    /// The pair on another model and window of its configuration.
    pub fn with_model(&self, model: Option<String>, context_tokens: Option<u32>) -> Self {
        Self {
            model,
            context_tokens,
            ..self.clone()
        }
    }

    /// The pair after a switch of its session.
    pub fn on_model(
        &self,
        configuration_id: &str,
        model: &str,
        context_tokens: Option<u32>,
    ) -> Self {
        let same = self.model() == Some(model) && self.configuration_id == configuration_id;
        Self {
            harness: self.harness.clone(),
            model: Some(model.to_string()),
            configuration_id: configuration_id.to_string(),
            context_tokens: context_tokens.or(self.context_tokens.filter(|_| same)),
        }
    }
}

pub(crate) fn selector_of(model: Option<&str>, configuration_id: &str) -> String {
    format!(
        "{}@{configuration_id}",
        model.unwrap_or(DEFAULT_MODEL_ALIAS)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(model: Option<&str>, context_tokens: Option<u32>) -> ConversationPair {
        ConversationPair {
            harness: "claude-code".to_string(),
            model: model.map(str::to_string),
            configuration_id: "any".to_string(),
            context_tokens,
        }
    }

    #[test]
    fn a_conversation_takes_the_model_the_window_and_the_configuration_of_a_switch() {
        let started = conversation(Some("vendor/x"), Some(1_000));

        assert_eq!(
            started.on_model("any", "vendor/y", Some(2_000)),
            conversation(Some("vendor/y"), Some(2_000))
        );
        assert_eq!(
            started.on_model("any", "vendor/y", None),
            conversation(Some("vendor/y"), None)
        );
        assert_eq!(started.on_model("any", "vendor/x", None), started);
        let elsewhere = started.on_model("other", "vendor/x", None);
        assert_eq!(elsewhere.configuration_id(), "other");
        assert_eq!(elsewhere.context_tokens(), None);
    }

    #[test]
    fn a_conversation_on_the_default_pair_keeps_its_harness_model_and_configuration() {
        let default = DefaultPair {
            harness: "claude-code".to_string(),
            model: Some("vendor/x".to_string()),
            configuration_id: "any".to_string(),
        };

        assert_eq!(
            conversation_on(default),
            conversation(Some("vendor/x"), None)
        );
    }

    #[test]
    fn the_selector_names_the_model_or_the_account_default_with_the_configuration() {
        assert_eq!(
            conversation(Some("vendor/x"), None).selector(),
            "vendor/x@any"
        );
        assert_eq!(conversation(None, None).selector(), "default@any");
    }

    #[test]
    fn only_an_anthropic_conversation_passes_its_model() {
        let on_opus = conversation(Some("opus"), None);

        for (kind, passed) in [
            (Kind::AnthropicSubscription, Some("opus")),
            (Kind::AnthropicApiKey, Some("opus")),
            (Kind::OpenRouter, None),
            (Kind::LocalServer, None),
        ] {
            assert_eq!(on_opus.model_to_pass(kind), passed, "{kind:?}");
        }
        assert_eq!(
            conversation(None, None).model_to_pass(Kind::AnthropicSubscription),
            None
        );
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
