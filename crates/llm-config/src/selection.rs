use crate::compatibility::EnabledHarnesses;
use crate::configuration::{Configuration, DefaultPair};
use serde::Serialize;

/// One way to start a session: a harness, a model and the configuration it runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pair {
    /// Slug of the harness plugin.
    pub harness: String,
    /// The model, or none for the account default.
    pub model: Option<String>,
    /// Id of the configuration the harness runs on.
    pub configuration_id: String,
    /// The name the person sees.
    pub configuration_name: String,
}

impl Pair {
    /// The pair as the project stores its default.
    pub fn to_default(&self) -> DefaultPair {
        DefaultPair {
            harness: self.harness.clone(),
            model: self.model.clone(),
            configuration_id: self.configuration_id.clone(),
        }
    }

    /// The text that names the pair's model in the configuration: `model@configuration`.
    pub fn selector(&self) -> String {
        format!(
            "{}@{}",
            self.model.as_deref().unwrap_or_default(),
            self.configuration_id
        )
    }
}

/// Why a request names no single pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// The harness is unknown or hidden behind the experimental flag.
    HarnessUnavailable(String),
    /// None of the project's configurations works with the harness.
    NoCompatibleConfiguration(String),
    /// The configuration is not one the harness works with.
    UnknownConfiguration {
        /// The harness asked for.
        harness: String,
        /// The configuration asked for.
        configuration: String,
    },
    /// The harness has no such model in the configurations it works with.
    UnknownModel {
        /// The harness asked for.
        harness: String,
        /// The model asked for.
        model: String,
    },
    /// The model is offered by several configurations.
    Ambiguous {
        /// The model asked for.
        model: String,
        /// Every pair that matches.
        candidates: Vec<Pair>,
    },
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HarnessUnavailable(harness) => {
                write!(f, "the harness '{harness}' is not available")
            }
            Self::NoCompatibleConfiguration(harness) => write!(
                f,
                "none of the configurations of this project works with the harness '{harness}'"
            ),
            Self::UnknownConfiguration {
                harness,
                configuration,
            } => write!(
                f,
                "the configuration '{configuration}' does not work with the harness '{harness}'"
            ),
            Self::UnknownModel { harness, model } => write!(
                f,
                "the harness '{harness}' has no model '{model}' in the configurations it works with"
            ),
            Self::Ambiguous { model, candidates } => {
                let selectors: Vec<String> = candidates.iter().map(Pair::selector).collect();
                write!(
                    f,
                    "the model '{model}' is in several configurations: {}; name one as model@configuration",
                    selectors.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// Every pair a project can start, for the enabled harnesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairs {
    harnesses: Vec<String>,
    pairs: Vec<Pair>,
}

impl Pairs {
    /// The pairs of `configurations` and the enabled harnesses. `models` lists the models a
    /// harness offers on a configuration; an empty list gives one pair on the account default.
    pub fn of(
        enabled: &EnabledHarnesses<'_>,
        configurations: &[Configuration],
        models: impl Fn(&str, &Configuration) -> Vec<String>,
    ) -> Self {
        let mut pairs = Vec::new();
        for harness in enabled.harnesses() {
            for configuration in enabled.configurations_for(&harness.slug, configurations) {
                let offered = models(&harness.slug, configuration);
                let chosen: Vec<Option<String>> = if offered.is_empty() {
                    vec![None]
                } else {
                    offered.into_iter().map(Some).collect()
                };
                pairs.extend(chosen.into_iter().map(|model| Pair {
                    harness: harness.slug.clone(),
                    model,
                    configuration_id: configuration.id.clone(),
                    configuration_name: configuration.name.clone(),
                }));
            }
        }
        Self {
            harnesses: enabled.harnesses().iter().map(|h| h.slug.clone()).collect(),
            pairs,
        }
    }

    /// The pairs, grouped by harness and configuration in the order they were given.
    pub fn all(&self) -> &[Pair] {
        &self.pairs
    }

    /// Whether the project can start `pair`. A pair without a model matches any model of its
    /// harness and configuration.
    pub fn contains(&self, pair: &DefaultPair) -> bool {
        self.pairs.iter().any(|candidate| {
            candidate.harness == pair.harness
                && candidate.configuration_id == pair.configuration_id
                && (pair.model.is_none() || candidate.model == pair.model)
        })
    }

    /// The one pair a request names: the harness and `model`, or `model@configuration`.
    pub fn resolve(&self, harness: &str, model: &str) -> Result<&Pair, ResolveError> {
        let (model, configuration) = split_selector(model);
        let of_harness = self.of_harness(harness)?;
        let in_configuration: Vec<&Pair> = match configuration {
            Some(id) => of_harness
                .iter()
                .copied()
                .filter(|pair| pair.configuration_id == id)
                .collect(),
            None => of_harness.clone(),
        };
        let matching: Vec<&Pair> = in_configuration
            .iter()
            .copied()
            .filter(|pair| pair.model.as_deref() == Some(model))
            .collect();
        match (matching.as_slice(), configuration) {
            ([pair], _) => Ok(pair),
            ([], Some(configuration)) if in_configuration.is_empty() => {
                Err(ResolveError::UnknownConfiguration {
                    harness: harness.to_string(),
                    configuration: configuration.to_string(),
                })
            }
            ([], _) => Err(ResolveError::UnknownModel {
                harness: harness.to_string(),
                model: model.to_string(),
            }),
            (several, _) => Err(ResolveError::Ambiguous {
                model: model.to_string(),
                candidates: several.iter().map(|pair| (*pair).clone()).collect(),
            }),
        }
    }

    fn of_harness(&self, harness: &str) -> Result<Vec<&Pair>, ResolveError> {
        let known = self.harnesses.iter().any(|slug| slug == harness);
        let pairs: Vec<&Pair> = self
            .pairs
            .iter()
            .filter(|pair| pair.harness == harness)
            .collect();
        if !known {
            Err(ResolveError::HarnessUnavailable(harness.to_string()))
        } else if pairs.is_empty() {
            Err(ResolveError::NoCompatibleConfiguration(harness.to_string()))
        } else {
            Ok(pairs)
        }
    }
}

fn split_selector(text: &str) -> (&str, Option<&str>) {
    match text.rsplit_once('@') {
        Some((model, configuration)) if !model.is_empty() && !configuration.is_empty() => {
            (model, Some(configuration))
        }
        _ => (text, None),
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "test code")]
mod tests {
    use super::*;
    use crate::compatibility::HarnessDescription;
    use crate::kind::{AccessClass, Kind, WireFormat};

    fn description(
        slug: &str,
        access: &[AccessClass],
        wire: &[WireFormat],
        experimental: bool,
    ) -> HarnessDescription {
        HarnessDescription {
            slug: slug.to_string(),
            accepted_access: access.to_vec(),
            accepted_wire_formats: wire.to_vec(),
            preinstalled_trusted: true,
            experimental,
        }
    }

    fn harnesses() -> Vec<HarnessDescription> {
        vec![
            description(
                "claude-code",
                &[AccessClass::ProducerSubscription, AccessClass::ApiKey],
                &[WireFormat::AnthropicMessages],
                false,
            ),
            description(
                "codex",
                &[AccessClass::ProducerSubscription, AccessClass::ApiKey],
                &[WireFormat::OpenAiResponses],
                true,
            ),
            description(
                "opencode",
                &[AccessClass::ApiKey],
                &[WireFormat::AnthropicMessages, WireFormat::OpenAiResponses],
                true,
            ),
        ]
    }

    fn configurations() -> Vec<Configuration> {
        let mut openrouter = Configuration::new("openrouter", Kind::OpenRouter);
        openrouter.model = Some("shared-model".to_string());
        let mut local = Configuration::new("local", Kind::LocalServer);
        local.model = Some("shared-model".to_string());
        vec![
            Configuration::new("anthropic", Kind::AnthropicSubscription),
            Configuration::new("chatgpt", Kind::ChatgptSubscription),
            Configuration::new("openai", Kind::OpenAiApiKey),
            openrouter,
            local,
        ]
    }

    fn offered(harness: &str, configuration: &Configuration) -> Vec<String> {
        match (harness, configuration.kind) {
            (_, Kind::AnthropicSubscription) => vec!["opus".to_string(), "sonnet".to_string()],
            ("codex", Kind::ChatgptSubscription) => vec!["gpt-5.5".to_string()],
            _ => configuration.model.iter().cloned().collect(),
        }
    }

    fn pairs(experimental: bool) -> Pairs {
        let all = harnesses();
        Pairs::of(
            &EnabledHarnesses::of(&all, experimental),
            &configurations(),
            offered,
        )
    }

    fn labels(pairs: &Pairs) -> Vec<String> {
        pairs
            .all()
            .iter()
            .map(|p| {
                format!(
                    "{}/{}/{}",
                    p.harness,
                    p.model.as_deref().unwrap_or("-"),
                    p.configuration_id
                )
            })
            .collect()
    }

    #[test]
    fn the_pairs_follow_the_harnesses_and_what_each_accepts() {
        assert_eq!(
            labels(&pairs(true)),
            [
                "claude-code/opus/anthropic",
                "claude-code/sonnet/anthropic",
                "claude-code/shared-model/openrouter",
                "claude-code/shared-model/local",
                "codex/gpt-5.5/chatgpt",
                "codex/-/openai",
                "opencode/-/openai",
                "opencode/shared-model/openrouter",
                "opencode/shared-model/local",
            ]
        );
    }

    #[test]
    fn with_the_flag_off_only_claude_code_pairs_remain() {
        assert!(pairs(false)
            .all()
            .iter()
            .all(|pair| pair.harness == "claude-code"));
    }

    #[test]
    fn a_pair_carries_the_name_the_person_sees() {
        let found = pairs(false);
        let pair = found.all().first().expect("a pair");

        assert_eq!(pair.configuration_name, "Claude subscription");
    }

    #[test]
    fn a_unique_model_resolves_with_or_without_the_configuration() {
        let found = pairs(true);

        assert_eq!(
            found.resolve("claude-code", "opus").map(Pair::selector),
            Ok("opus@anthropic".to_string())
        );
        assert_eq!(
            found
                .resolve("claude-code", "opus@anthropic")
                .map(Pair::selector),
            Ok("opus@anthropic".to_string())
        );
    }

    #[test]
    fn a_model_in_two_configurations_is_ambiguous_and_lists_them() {
        let found = pairs(true);

        let error = found
            .resolve("claude-code", "shared-model")
            .expect_err("ambiguous");

        assert_eq!(
            error.to_string(),
            "the model 'shared-model' is in several configurations: shared-model@openrouter, shared-model@local; name one as model@configuration"
        );
        assert!(
            matches!(error, ResolveError::Ambiguous { ref candidates, .. } if candidates.len() == 2)
        );
    }

    #[test]
    fn naming_the_configuration_resolves_the_ambiguity() {
        let found = pairs(true);

        let pair = found
            .resolve("claude-code", "shared-model@local")
            .expect("one pair");

        assert_eq!(pair.configuration_id, "local");
    }

    #[test]
    fn a_configuration_the_harness_does_not_work_with_is_named() {
        let found = pairs(true);

        assert_eq!(
            found.resolve("claude-code", "gpt-5.5@chatgpt"),
            Err(ResolveError::UnknownConfiguration {
                harness: "claude-code".to_string(),
                configuration: "chatgpt".to_string()
            })
        );
    }

    #[test]
    fn an_unknown_model_names_the_harness_and_the_model() {
        let found = pairs(true);

        assert_eq!(
            found.resolve("claude-code", "nope").map(Pair::selector),
            Err(ResolveError::UnknownModel {
                harness: "claude-code".to_string(),
                model: "nope".to_string()
            })
        );
        assert_eq!(
            found
                .resolve("claude-code", "nope@anthropic")
                .map(Pair::selector),
            Err(ResolveError::UnknownModel {
                harness: "claude-code".to_string(),
                model: "nope".to_string()
            })
        );
    }

    #[test]
    fn a_hidden_or_unknown_harness_is_unavailable() {
        let found = pairs(false);

        for harness in ["codex", "nope"] {
            assert_eq!(
                found.resolve(harness, "gpt-5.5").map(Pair::selector),
                Err(ResolveError::HarnessUnavailable(harness.to_string()))
            );
        }
    }

    #[test]
    fn a_harness_with_no_compatible_configuration_says_so() {
        let all = harnesses();
        let only_anthropic = [Configuration::new("anthropic", Kind::AnthropicSubscription)];
        let found = Pairs::of(&EnabledHarnesses::of(&all, true), &only_anthropic, offered);

        let error = found.resolve("codex", "gpt-5.5").expect_err("no pair");

        assert_eq!(
            error,
            ResolveError::NoCompatibleConfiguration("codex".to_string())
        );
        assert_eq!(
            error.to_string(),
            "none of the configurations of this project works with the harness 'codex'"
        );
    }

    #[test]
    fn a_default_is_available_only_when_a_pair_matches_it() {
        let found = pairs(false);
        let pair = |harness: &str, model: Option<&str>, configuration: &str| DefaultPair {
            harness: harness.to_string(),
            model: model.map(str::to_string),
            configuration_id: configuration.to_string(),
        };

        assert!(found.contains(&pair("claude-code", Some("opus"), "anthropic")));
        assert!(found.contains(&pair("claude-code", None, "anthropic")));
        assert!(!found.contains(&pair("claude-code", Some("gpt-5.5"), "anthropic")));
        assert!(!found.contains(&pair("claude-code", None, "chatgpt")));
        assert!(!found.contains(&pair("codex", None, "chatgpt")));
    }

    #[test]
    fn a_pair_becomes_the_stored_default() {
        let found = pairs(false);
        let pair = found.all().first().expect("a pair");

        assert_eq!(
            pair.to_default(),
            DefaultPair {
                harness: "claude-code".to_string(),
                model: Some("opus".to_string()),
                configuration_id: "anthropic".to_string()
            }
        );
    }

    #[test]
    fn an_at_sign_with_an_empty_side_is_part_of_the_model() {
        assert_eq!(split_selector("model@"), ("model@", None));
        assert_eq!(split_selector("@config"), ("@config", None));
        assert_eq!(split_selector("a@b@c"), ("a@b", Some("c")));
    }
}
