use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Slug of the Claude Code harness plugin.
pub const CLAUDE_CODE_HARNESS: &str = "claude-code";

const CODEX_HARNESS: &str = "codex";

/// Where a kind sits in the "add configuration" menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KindGroup {
    /// Signs in with a subscription of a model producer.
    Subscription,
    /// Holds an API key of a hosted service.
    ApiKey,
    /// Points at a server the user runs.
    OwnServer,
}

/// What a harness must accept for a configuration to work with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessClass {
    /// The subscription of the model producer.
    ProducerSubscription,
    /// An API key.
    ApiKey,
}

/// The request format a configuration speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireFormat {
    /// Anthropic Messages.
    #[serde(rename = "anthropic-messages")]
    AnthropicMessages,
    /// OpenAI Responses.
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
}

/// The kind of an LLM configuration.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum Kind {
    /// Anthropic through a Claude subscription.
    #[serde(rename = "anthropic_oauth")]
    AnthropicSubscription,
    /// Anthropic through an API key.
    #[serde(rename = "anthropic_api_key")]
    AnthropicApiKey,
    /// A server the user runs, speaking Anthropic Messages.
    #[serde(rename = "local")]
    LocalServer,
    /// OpenRouter.
    #[serde(rename = "open_router")]
    OpenRouter,
    /// OpenAI through a ChatGPT subscription.
    #[serde(rename = "chatgpt_oauth")]
    ChatgptSubscription,
    /// OpenAI through an API key.
    #[serde(rename = "openai_api_key")]
    OpenAiApiKey,
}

impl Kind {
    pub(crate) const ALL: [Kind; 6] = [
        Kind::AnthropicSubscription,
        Kind::ChatgptSubscription,
        Kind::AnthropicApiKey,
        Kind::OpenAiApiKey,
        Kind::OpenRouter,
        Kind::LocalServer,
    ];

    /// The menu group of the kind.
    pub fn group(self) -> KindGroup {
        match self {
            Self::AnthropicSubscription | Self::ChatgptSubscription => KindGroup::Subscription,
            Self::AnthropicApiKey | Self::OpenAiApiKey | Self::OpenRouter => KindGroup::ApiKey,
            Self::LocalServer => KindGroup::OwnServer,
        }
    }

    pub(crate) fn access_class(self) -> AccessClass {
        match self.group() {
            KindGroup::Subscription => AccessClass::ProducerSubscription,
            KindGroup::ApiKey | KindGroup::OwnServer => AccessClass::ApiKey,
        }
    }

    pub(crate) fn wire_format(self) -> WireFormat {
        match self {
            Self::AnthropicSubscription
            | Self::AnthropicApiKey
            | Self::LocalServer
            | Self::OpenRouter => WireFormat::AnthropicMessages,
            Self::ChatgptSubscription | Self::OpenAiApiKey => WireFormat::OpenAiResponses,
        }
    }

    /// The slug of the one harness a subscription kind works with.
    pub fn subscription_owner(self) -> Option<&'static str> {
        match self {
            Self::AnthropicSubscription => Some(CLAUDE_CODE_HARNESS),
            Self::ChatgptSubscription => Some(CODEX_HARNESS),
            Self::AnthropicApiKey | Self::LocalServer | Self::OpenRouter | Self::OpenAiApiKey => {
                None
            }
        }
    }

    pub(crate) fn id_stem(self) -> &'static str {
        match self {
            Self::AnthropicSubscription => "anthropic",
            Self::AnthropicApiKey => "anthropic-api-key",
            Self::LocalServer => "local",
            Self::OpenRouter => "openrouter",
            Self::ChatgptSubscription => "chatgpt",
            Self::OpenAiApiKey => "openai",
        }
    }

    /// The name a new configuration of the kind starts with.
    pub fn default_name(self) -> &'static str {
        match self {
            Self::AnthropicSubscription => "Anthropic subscription",
            Self::AnthropicApiKey => "Anthropic API key",
            Self::LocalServer => "Local server",
            Self::OpenRouter => "OpenRouter",
            Self::ChatgptSubscription => "ChatGPT subscription",
            Self::OpenAiApiKey => "OpenAI API key",
        }
    }

    pub(crate) fn has_open_model_list(self) -> bool {
        matches!(self, Self::LocalServer | Self::OpenRouter)
    }

    /// True for the two Anthropic kinds.
    pub fn is_anthropic(self) -> bool {
        matches!(self, Self::AnthropicSubscription | Self::AnthropicApiKey)
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    #[test]
    fn the_menu_lists_every_kind_once() {
        let mut kinds = Kind::ALL.to_vec();
        kinds.sort();
        kinds.dedup();

        assert_eq!(kinds.len(), 6);
    }

    #[test]
    fn stored_kinds_keep_the_strings_older_releases_wrote() {
        for (kind, text) in [
            (Kind::AnthropicSubscription, "anthropic_oauth"),
            (Kind::AnthropicApiKey, "anthropic_api_key"),
            (Kind::LocalServer, "local"),
            (Kind::OpenRouter, "open_router"),
            (Kind::ChatgptSubscription, "chatgpt_oauth"),
            (Kind::OpenAiApiKey, "openai_api_key"),
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{text}\""));
            assert_eq!(
                serde_json::from_str::<Kind>(&format!("\"{text}\"")).unwrap(),
                kind
            );
        }
    }

    #[test]
    fn the_manifest_vocabulary_has_its_documented_spelling() {
        assert_eq!(
            serde_json::to_string(&WireFormat::OpenAiResponses).unwrap(),
            "\"openai-responses\""
        );
        assert_eq!(
            serde_json::to_string(&WireFormat::AnthropicMessages).unwrap(),
            "\"anthropic-messages\""
        );
        assert_eq!(
            serde_json::to_string(&AccessClass::ProducerSubscription).unwrap(),
            "\"producer_subscription\""
        );
        assert_eq!(
            serde_json::to_string(&AccessClass::ApiKey).unwrap(),
            "\"api_key\""
        );
    }

    #[test]
    fn every_kind_has_a_distinct_slug_shaped_id_stem() {
        let stems: Vec<&str> = Kind::ALL.iter().map(|kind| kind.id_stem()).collect();
        let mut distinct = stems.clone();
        distinct.sort_unstable();
        distinct.dedup();

        assert_eq!(distinct.len(), stems.len());
        for stem in stems {
            assert!(
                stem.starts_with(|c: char| c.is_ascii_lowercase())
                    && stem
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{stem}"
            );
        }
    }

    #[test]
    fn the_stems_of_the_kinds_older_releases_stored_are_their_old_ids() {
        assert_eq!(Kind::AnthropicSubscription.id_stem(), "anthropic");
        assert_eq!(Kind::OpenRouter.id_stem(), "openrouter");
        assert_eq!(Kind::LocalServer.id_stem(), "local");
    }

    #[test]
    fn groups_serialize_as_the_names_the_menu_uses() {
        assert_eq!(
            serde_json::to_string(&KindGroup::Subscription).unwrap(),
            "\"subscription\""
        );
        assert_eq!(
            serde_json::to_string(&KindGroup::ApiKey).unwrap(),
            "\"api_key\""
        );
        assert_eq!(
            serde_json::to_string(&KindGroup::OwnServer).unwrap(),
            "\"own_server\""
        );
    }

    #[test]
    fn only_subscriptions_have_an_owner_harness() {
        for kind in Kind::ALL {
            assert_eq!(
                kind.subscription_owner().is_some(),
                kind.group() == KindGroup::Subscription,
                "{kind:?}"
            );
        }
        assert_eq!(
            Kind::AnthropicSubscription.subscription_owner(),
            Some("claude-code")
        );
        assert_eq!(
            Kind::ChatgptSubscription.subscription_owner(),
            Some("codex")
        );
    }

    #[test]
    fn a_kind_needs_the_access_class_of_its_group() {
        assert_eq!(
            Kind::ChatgptSubscription.access_class(),
            AccessClass::ProducerSubscription
        );
        assert_eq!(Kind::LocalServer.access_class(), AccessClass::ApiKey);
        assert_eq!(Kind::OpenRouter.access_class(), AccessClass::ApiKey);
    }

    #[test]
    fn only_a_server_of_the_user_and_openrouter_run_models_no_list_names() {
        let open: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|kind| kind.has_open_model_list())
            .collect();

        assert_eq!(open, [Kind::OpenRouter, Kind::LocalServer]);
    }

    #[test]
    fn the_openai_kinds_speak_responses_and_the_rest_anthropic_messages() {
        for kind in Kind::ALL {
            let expected = match kind {
                Kind::ChatgptSubscription | Kind::OpenAiApiKey => WireFormat::OpenAiResponses,
                _ => WireFormat::AnthropicMessages,
            };
            assert_eq!(kind.wire_format(), expected, "{kind:?}");
        }
    }
}
