use crate::configuration::{Configuration, DefaultPair};
use crate::kind::Kind;

/// An entry of the provider list older releases stored.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyProvider {
    /// Slug of the provider.
    pub id: String,
    /// What the provider connects to.
    pub kind: Kind,
    /// Address of a server the person runs.
    pub base_url: Option<String>,
    /// The model the provider routes.
    pub model: Option<String>,
    /// Context window of the model, when known.
    pub context_tokens: Option<u32>,
    /// A key is stored.
    pub has_api_key: bool,
    /// Custom headers are stored.
    pub has_custom_headers: bool,
}

/// The provider older releases started sessions with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyActive {
    /// Slug of the selected provider.
    pub provider_id: String,
    /// The model the selection points at.
    pub model: Option<String>,
}

/// The configurations and the default pair a provider list becomes.
#[derive(Clone, Debug, PartialEq)]
pub struct Migrated {
    /// One configuration per provider, in order.
    pub configurations: Vec<Configuration>,
    /// The pair the selected provider becomes, when there is one.
    pub default: Option<DefaultPair>,
}

/// Turns the provider list and the selection of schema v3 into configurations and a default pair run by `harness`. The pair takes the model of the selection, else the model of the provider.
pub fn migrate_providers(
    providers: &[LegacyProvider],
    active: Option<&LegacyActive>,
    harness: &str,
) -> Migrated {
    let configurations: Vec<Configuration> = providers.iter().map(configuration_of).collect();
    let default = active
        .and_then(|active| providers.iter().find(|p| p.id == active.provider_id))
        .map(|provider| DefaultPair {
            harness: harness.to_string(),
            model: active
                .and_then(|a| a.model.as_deref())
                .or(provider.model.as_deref())
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .map(str::to_string),
            configuration_id: provider.id.clone(),
        });
    Migrated {
        configurations,
        default,
    }
}

fn configuration_of(provider: &LegacyProvider) -> Configuration {
    Configuration {
        base_url: provider.base_url.clone(),
        model: provider.model.clone(),
        context_tokens: provider.context_tokens,
        has_api_key: provider.has_api_key,
        has_custom_headers: provider.has_custom_headers,
        ..Configuration::new(provider.id.clone(), provider.kind)
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;
    use crate::validation::validate;

    fn provider(id: &str, kind: Kind) -> LegacyProvider {
        LegacyProvider {
            id: id.to_string(),
            kind,
            base_url: None,
            model: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
        }
    }

    fn selected(id: &str) -> LegacyActive {
        LegacyActive {
            provider_id: id.to_string(),
            model: None,
        }
    }

    #[test]
    fn every_v3_kind_becomes_a_configuration_with_its_default_name() {
        let providers: Vec<LegacyProvider> = [
            ("anthropic", Kind::AnthropicSubscription),
            ("anthropic-key", Kind::AnthropicApiKey),
            ("local", Kind::LocalServer),
            ("openrouter", Kind::OpenRouter),
        ]
        .into_iter()
        .map(|(id, kind)| provider(id, kind))
        .collect();

        let migrated = migrate_providers(&providers, None, "claude-code");

        let seen: Vec<(&str, Kind, &str)> = migrated
            .configurations
            .iter()
            .map(|c| (c.id.as_str(), c.kind, c.name.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    "anthropic",
                    Kind::AnthropicSubscription,
                    "Claude subscription"
                ),
                ("anthropic-key", Kind::AnthropicApiKey, "Anthropic API key"),
                ("local", Kind::LocalServer, "Local server"),
                ("openrouter", Kind::OpenRouter, "OpenRouter"),
            ]
        );
        assert_eq!(migrated.default, None);
        assert_eq!(validate(&migrated.configurations), Ok(()));
    }

    #[test]
    fn the_stored_fields_of_a_provider_survive() {
        let mut local = provider("local", Kind::LocalServer);
        local.base_url = Some("http://host.docker.internal:11434".to_string());
        local.model = Some("llama3.3".to_string());
        local.context_tokens = Some(32768);
        local.has_api_key = true;
        local.has_custom_headers = true;

        let migrated = migrate_providers(&[local], None, "claude-code");

        let config = &migrated.configurations[0];
        assert_eq!(
            config.base_url.as_deref(),
            Some("http://host.docker.internal:11434")
        );
        assert_eq!(config.model.as_deref(), Some("llama3.3"));
        assert_eq!(config.context_tokens, Some(32768));
        assert!(config.has_api_key);
        assert!(config.has_custom_headers);
    }

    #[test]
    fn the_selected_provider_becomes_the_default_pair_of_the_harness() {
        let mut openrouter = provider("openrouter", Kind::OpenRouter);
        openrouter.model = Some("openai/gpt-4o".to_string());
        let providers = [
            provider("anthropic", Kind::AnthropicSubscription),
            openrouter,
        ];

        let migrated = migrate_providers(&providers, Some(&selected("openrouter")), "claude-code");

        assert_eq!(
            migrated.default,
            Some(DefaultPair {
                harness: "claude-code".to_string(),
                model: Some("openai/gpt-4o".to_string()),
                configuration_id: "openrouter".to_string(),
            })
        );
    }

    #[test]
    fn the_model_of_the_selection_wins_over_the_model_of_the_provider() {
        let mut local = provider("local", Kind::LocalServer);
        local.model = Some("llama3.3".to_string());
        let active = LegacyActive {
            provider_id: "local".to_string(),
            model: Some("qwen3".to_string()),
        };

        let migrated = migrate_providers(&[local], Some(&active), "claude-code");

        assert_eq!(migrated.default.unwrap().model.as_deref(), Some("qwen3"));
    }

    #[test]
    fn a_provider_without_a_model_gives_a_pair_without_one() {
        let providers = [provider("anthropic", Kind::AnthropicSubscription)];

        let migrated = migrate_providers(&providers, Some(&selected("anthropic")), "claude-code");

        assert_eq!(migrated.default.unwrap().model, None);
    }

    #[test]
    fn a_blank_model_is_no_model() {
        let mut local = provider("local", Kind::LocalServer);
        local.model = Some("  ".to_string());

        let migrated = migrate_providers(&[local], Some(&selected("local")), "claude-code");

        assert_eq!(migrated.default.unwrap().model, None);
    }

    #[test]
    fn a_selection_that_names_no_provider_leaves_no_default() {
        let providers = [provider("anthropic", Kind::AnthropicSubscription)];

        let migrated = migrate_providers(&providers, Some(&selected("gone")), "claude-code");

        assert_eq!(migrated.default, None);
        assert_eq!(migrated.configurations.len(), 1);
    }

    #[test]
    fn an_empty_list_migrates_to_nothing() {
        let migrated = migrate_providers(&[], None, "claude-code");

        assert!(migrated.configurations.is_empty());
        assert_eq!(migrated.default, None);
    }

    #[test]
    fn two_providers_of_one_kind_are_kept_and_left_to_validation() {
        let providers = [
            provider("key-a", Kind::AnthropicApiKey),
            provider("key-b", Kind::AnthropicApiKey),
        ];

        let migrated = migrate_providers(&providers, None, "claude-code");

        assert_eq!(migrated.configurations.len(), 2);
        assert!(validate(&migrated.configurations).is_err());
    }
}
