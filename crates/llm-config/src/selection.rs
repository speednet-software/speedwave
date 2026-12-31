use crate::compatibility::{EnabledHarnesses, HarnessDescription};
use crate::configuration::{selector_of, Configuration, ConversationPair, DefaultPair};
use crate::kind::Kind;
use crate::model::{same_model, DEFAULT_MODEL_ALIAS};
use crate::validation::is_valid_model;
use serde::Serialize;

/// One way to start a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pair {
    /// Slug of the harness plugin.
    pub harness: String,
    /// The model.
    pub model: Option<String>,
    /// Id of the configuration the harness runs on.
    pub configuration_id: String,
    /// The name the person sees.
    pub configuration_name: String,
}

impl Pair {
    /// The pair without its name.
    pub fn to_default(&self) -> DefaultPair {
        DefaultPair {
            harness: self.harness.clone(),
            model: self.model.clone(),
            configuration_id: self.configuration_id.clone(),
        }
    }
}

/// One model of a harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelChoice {
    /// The model.
    pub model: Option<String>,
    /// Id of the configuration the model runs on.
    pub configuration_id: String,
    /// The name the person sees.
    pub configuration_name: String,
    /// The saved model an account default starts.
    pub saved_model: Option<String>,
    /// Why no session can start on it.
    pub unavailable: Option<ModelUnavailable>,
}

/// Why no session can start on a model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelUnavailable {
    /// The sentence the person reads.
    pub reason: String,
    /// An organization policy is the reason.
    pub by_policy: bool,
}

/// Why a harness cannot be picked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unavailable {
    /// The reason.
    pub reason: String,
    /// The kinds the harness accepts.
    pub accepts: Vec<Kind>,
}

/// A harness as the pickers list it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HarnessChoice {
    /// Slug of the harness plugin.
    pub slug: String,
    /// The name the person sees.
    pub name: String,
    /// The harness is experimental.
    pub experimental: bool,
    /// The models of the harness.
    pub models: Vec<ModelChoice>,
    /// Why the harness cannot be picked.
    pub unavailable: Option<Unavailable>,
}

/// Why a request names no single pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// The harness is unknown.
    HarnessUnavailable(String),
    /// The harness exists and the experimental flag hides it.
    HarnessBehindFlag(String),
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
            Self::HarnessBehindFlag(harness) => write!(
                f,
                "the harness '{harness}' is experimental and hidden until the feature experimental_harnesses is on"
            ),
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
                let selectors: Vec<String> = candidates.iter().map(|pair| pair.selector()).collect();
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

impl Pair {
    fn selector(&self) -> String {
        selector_of(self.model.as_deref(), &self.configuration_id)
    }
}

impl ResolveError {
    /// The error that names the experimental flag.
    pub fn naming_the_flag(self, all: &[HarnessDescription], experimental: bool) -> Self {
        match self {
            Self::HarnessUnavailable(harness)
                if !experimental && all.iter().any(|d| d.slug == harness && d.experimental) =>
            {
                Self::HarnessBehindFlag(harness)
            }
            other => other,
        }
    }
}

/// Every pair a project can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairs {
    harnesses: Vec<String>,
    pairs: Vec<Pair>,
    open_configurations: Vec<String>,
    account_configurations: Vec<String>,
}

impl Pairs {
    /// The pairs of the enabled harnesses on `configurations`.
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
        let ids_of = |wanted: fn(Kind) -> bool| {
            configurations
                .iter()
                .filter(|configuration| wanted(configuration.kind))
                .map(|configuration| configuration.id.clone())
                .collect()
        };
        Self {
            harnesses: enabled.harnesses().iter().map(|h| h.slug.clone()).collect(),
            pairs,
            open_configurations: ids_of(Kind::has_open_model_list),
            account_configurations: ids_of(Kind::is_anthropic),
        }
    }

    /// All pairs.
    pub fn all(&self) -> &[Pair] {
        &self.pairs
    }

    /// Whether a conversation can run on `pair`.
    pub fn can_run(&self, pair: &ConversationPair) -> bool {
        let (harness, configuration) = (pair.harness(), pair.configuration_id());
        self.listed(harness, configuration, pair.model()).is_some()
            || (self.offers(harness, configuration)
                && self
                    .open_configurations
                    .iter()
                    .any(|id| id == configuration)
                && pair.model().is_some_and(is_valid_model))
    }

    /// Whether the harness works with the configuration.
    pub fn offers(&self, harness: &str, configuration: &str) -> bool {
        self.listed(harness, configuration, None).is_some()
    }

    /// Whether the project lists `pair`.
    pub fn contains(&self, pair: &DefaultPair) -> bool {
        self.matching(pair).is_some()
    }

    /// The listed pair `pair` names.
    pub fn matching(&self, pair: &DefaultPair) -> Option<&Pair> {
        self.listed(&pair.harness, &pair.configuration_id, pair.model.as_deref())
    }

    /// The pair a session starts for `pair`, without a model the project no longer lists.
    pub fn startable(&self, pair: &DefaultPair) -> Option<DefaultPair> {
        let any_model = DefaultPair {
            model: None,
            ..pair.clone()
        };
        [pair.clone(), any_model]
            .into_iter()
            .find(|candidate| self.contains(candidate))
    }

    fn listed(&self, harness: &str, configuration: &str, model: Option<&str>) -> Option<&Pair> {
        self.pairs.iter().find(|candidate| {
            candidate.harness == harness
                && candidate.configuration_id == configuration
                && names_model_of(model, candidate)
        })
    }

    /// The harnesses with their models.
    pub fn choices(
        &self,
        enabled: &EnabledHarnesses<'_>,
        saved: Option<&str>,
        unavailable: impl Fn(&Pair) -> Option<ModelUnavailable>,
    ) -> Vec<HarnessChoice> {
        enabled
            .harnesses()
            .iter()
            .map(|harness| {
                let models: Vec<ModelChoice> = self
                    .offered_by(&harness.slug)
                    .into_iter()
                    .map(|pair| ModelChoice {
                        unavailable: unavailable(&pair),
                        saved_model: saved
                            .filter(|_| pair.model.is_none())
                            .filter(|_| {
                                self.account_configurations.contains(&pair.configuration_id)
                            })
                            .map(str::to_string),
                        model: pair.model,
                        configuration_id: pair.configuration_id,
                        configuration_name: pair.configuration_name,
                    })
                    .collect();
                let unavailable = models.is_empty().then(|| harness_unavailable(harness));
                HarnessChoice {
                    slug: harness.slug.clone(),
                    name: harness.name.clone(),
                    experimental: harness.experimental,
                    models,
                    unavailable,
                }
            })
            .collect()
    }

    fn offered_by(&self, harness: &str) -> Vec<Pair> {
        let mut offered: Vec<Pair> = Vec::new();
        for pair in self.pairs.iter().filter(|pair| pair.harness == harness) {
            let first_of_account = self.account_configurations.contains(&pair.configuration_id)
                && offered
                    .iter()
                    .all(|earlier| earlier.configuration_id != pair.configuration_id);
            if first_of_account && pair.model.is_some() {
                offered.push(Pair {
                    model: None,
                    ..pair.clone()
                });
            }
            offered.push(pair.clone());
        }
        offered
    }

    /// The one pair a request names.
    pub fn resolve(&self, harness: &str, text: &str) -> Result<Pair, ResolveError> {
        let of_harness = self.of_harness(harness)?;
        let (stem, suffix) = split_selector(text);
        let configuration =
            suffix.filter(|id| of_harness.iter().any(|pair| pair.configuration_id == *id));
        let model = if configuration.is_some() { stem } else { text };
        let matching: Vec<Pair> = self
            .offered_by(harness)
            .into_iter()
            .filter(|pair| configuration.is_none_or(|id| pair.configuration_id == id))
            .filter(|pair| {
                self.model_named(pair)
                    .is_some_and(|named| same_model(named, model))
            })
            .map(|pair| Pair {
                model: pair.model.map(|_| model.to_string()),
                ..pair
            })
            .collect();
        match (matching.as_slice(), suffix) {
            ([pair], _) => Ok(pair.clone()),
            ([], Some(unmatched)) if configuration.is_none() => {
                Err(ResolveError::UnknownConfiguration {
                    harness: harness.to_string(),
                    configuration: unmatched.to_string(),
                })
            }
            ([], _) => Err(ResolveError::UnknownModel {
                harness: harness.to_string(),
                model: model.to_string(),
            }),
            (several, _) => Err(ResolveError::Ambiguous {
                model: model.to_string(),
                candidates: several.to_vec(),
            }),
        }
    }

    fn model_named<'a>(&self, pair: &'a Pair) -> Option<&'a str> {
        let of_an_account = self.account_configurations.contains(&pair.configuration_id);
        pair.model
            .as_deref()
            .or(of_an_account.then_some(DEFAULT_MODEL_ALIAS))
    }

    /// The pair a request for `harness` starts.
    pub fn requested(
        &self,
        harness: &str,
        model: Option<&str>,
        default: Option<&DefaultPair>,
    ) -> Result<DefaultPair, ResolveError> {
        match (model, default) {
            (Some(model), _) => self.resolve(harness, model).map(|pair| pair.to_default()),
            (None, Some(default)) if default.harness == harness => Ok(default.clone()),
            (None, _) => self.first_of(harness).map(Pair::to_default),
        }
    }

    fn first_of(&self, harness: &str) -> Result<&Pair, ResolveError> {
        self.of_harness(harness).map(|pairs| pairs[0])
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

fn names_model_of(model: Option<&str>, listed: &Pair) -> bool {
    match (model, &listed.model) {
        (Some(named), Some(model)) => same_model(named, model),
        (named, _) => named.is_none(),
    }
}

fn harness_unavailable(harness: &HarnessDescription) -> Unavailable {
    let accepts: Vec<Kind> = Kind::ALL
        .into_iter()
        .filter(|kind| harness.accepts(*kind))
        .collect();
    let names: Vec<&str> = accepts.iter().map(|kind| kind.default_name()).collect();
    let reason = match names.split_last() {
        Some((last, [])) => format!("needs {last}"),
        Some((last, rest)) => format!("needs {} or {last}", rest.join(", ")),
        None => format!("no kind of configuration works with {}", harness.name),
    };
    Unavailable { reason, accepts }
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
    use crate::configuration::conversation_on;
    use crate::kind::{AccessClass, Kind, WireFormat};

    fn description(
        slug: &str,
        access: &[AccessClass],
        wire: &[WireFormat],
        experimental: bool,
    ) -> HarnessDescription {
        HarnessDescription {
            slug: slug.to_string(),
            name: display_name(slug).to_string(),
            accepted_access: access.to_vec(),
            accepted_wire_formats: wire.to_vec(),
            preinstalled_trusted: true,
            experimental,
        }
    }

    fn display_name(slug: &str) -> &'static str {
        match slug {
            "claude-code" => "Claude Code",
            "codex" => "Codex",
            _ => "OpenCode",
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

        assert_eq!(pair.configuration_name, "Anthropic subscription");
    }

    #[test]
    fn a_unique_model_resolves_with_or_without_the_configuration() {
        let found = pairs(true);

        assert_eq!(
            found
                .resolve("claude-code", "opus")
                .map(|pair| pair.selector()),
            Ok("opus@anthropic".to_string())
        );
        assert_eq!(
            found
                .resolve("claude-code", "opus@anthropic")
                .map(|pair| pair.selector()),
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
            found
                .resolve("claude-code", "nope")
                .map(|pair| pair.selector()),
            Err(ResolveError::UnknownModel {
                harness: "claude-code".to_string(),
                model: "nope".to_string()
            })
        );
        assert_eq!(
            found
                .resolve("claude-code", "nope@anthropic")
                .map(|pair| pair.selector()),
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
                found
                    .resolve(harness, "gpt-5.5")
                    .map(|pair| pair.selector()),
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
    fn a_harness_without_a_model_starts_on_its_first_compatible_configuration() {
        let found = pairs(true);

        let claude_code = found.first_of("claude-code").map(|pair| pair.selector());
        let codex = found.first_of("codex").map(|pair| pair.selector());

        assert_eq!(claude_code, Ok("opus@anthropic".to_string()));
        assert_eq!(codex, Ok("gpt-5.5@chatgpt".to_string()));
    }

    #[test]
    fn a_hidden_harness_has_no_first_pair() {
        assert_eq!(
            pairs(false).first_of("codex").map(|pair| pair.selector()),
            Err(ResolveError::HarnessUnavailable("codex".to_string()))
        );
    }

    #[test]
    fn a_harness_with_no_compatible_configuration_has_no_first_pair() {
        let all = harnesses();
        let only_anthropic = [Configuration::new("anthropic", Kind::AnthropicSubscription)];
        let found = Pairs::of(&EnabledHarnesses::of(&all, true), &only_anthropic, offered);

        assert_eq!(
            found.first_of("codex").map(|pair| pair.selector()),
            Err(ResolveError::NoCompatibleConfiguration("codex".to_string()))
        );
    }

    #[test]
    fn the_default_alias_resolves_to_the_account_default_of_its_configuration() {
        let found = pairs(true);

        for text in ["default", "default@anthropic"] {
            let pair = found.resolve("claude-code", text).expect("one pair");

            assert_eq!(pair.model, None, "{text}");
            assert_eq!(pair.configuration_id, "anthropic", "{text}");
        }
        assert_eq!(
            found
                .resolve("claude-code", "default@openrouter")
                .map(|pair| pair.selector()),
            Err(ResolveError::UnknownModel {
                harness: "claude-code".to_string(),
                model: "default".to_string()
            })
        );
    }

    #[test]
    fn another_spelling_of_a_listed_anthropic_model_resolves_and_is_kept() {
        let all = harnesses();
        let subscription = [Configuration::new("anthropic", Kind::AnthropicSubscription)];
        let found = Pairs::of(&EnabledHarnesses::of(&all, false), &subscription, |_, _| {
            vec!["claude-opus-5".to_string()]
        });

        let pair = found
            .resolve("claude-code", "claude-opus-5[1m]@anthropic")
            .expect("one pair");

        assert_eq!(pair.model.as_deref(), Some("claude-opus-5[1m]"));
    }

    #[test]
    fn a_default_without_its_dropped_model_starts_and_one_on_a_gone_configuration_does_not() {
        let found = pairs(false);
        let on = |model, configuration| default_on("claude-code", model, configuration);

        assert_eq!(
            found.startable(&on(Some("opus"), "anthropic")),
            Some(on(Some("opus"), "anthropic"))
        );
        assert_eq!(
            found.startable(&on(Some("dropped"), "anthropic")),
            Some(on(None, "anthropic"))
        );
        assert_eq!(found.startable(&on(None, "gone")), None);
    }

    fn default_on(harness: &str, model: Option<&str>, configuration: &str) -> DefaultPair {
        DefaultPair {
            harness: harness.to_string(),
            model: model.map(str::to_string),
            configuration_id: configuration.to_string(),
        }
    }

    fn running_on(harness: &str, model: Option<&str>, configuration: &str) -> ConversationPair {
        conversation_on(default_on(harness, model, configuration))
    }

    #[test]
    fn a_request_with_a_model_starts_the_pair_the_model_names() {
        let default = default_on("claude-code", None, "anthropic");

        let requested = pairs(true).requested("claude-code", Some("sonnet"), Some(&default));

        assert_eq!(
            requested,
            Ok(default_on("claude-code", Some("sonnet"), "anthropic"))
        );
    }

    #[test]
    fn a_request_without_a_model_starts_the_default_pair_of_the_same_harness() {
        let default = default_on("claude-code", Some("sonnet"), "anthropic");

        let requested = pairs(true).requested("claude-code", None, Some(&default));

        assert_eq!(requested, Ok(default));
    }

    #[test]
    fn a_request_for_another_harness_than_the_default_starts_its_first_pair() {
        let default = default_on("claude-code", Some("sonnet"), "anthropic");
        let found = pairs(true);

        let other_harness = found.requested("codex", None, Some(&default));
        let no_default = found.requested("codex", None, None);

        let first = default_on("codex", Some("gpt-5.5"), "chatgpt");
        assert_eq!(other_harness, Ok(first.clone()));
        assert_eq!(no_default, Ok(first));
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
    fn a_conversation_runs_on_any_well_formed_model_of_a_server_or_openrouter() {
        let found = pairs(false);

        for configuration in ["openrouter", "local"] {
            let on = |model| running_on("claude-code", Some(model), configuration);
            assert!(found.can_run(&on("shared-model")));
            assert!(found.can_run(&on("vendor/discovered")));
            for malformed in ["", "  ", "--flag", "a\nb"] {
                assert!(!found.can_run(&on(malformed)), "{malformed:?}");
            }
        }
    }

    #[test]
    fn an_anthropic_conversation_and_one_on_an_unlisted_pair_keep_the_listed_models() {
        let found = pairs(false);

        assert!(found.can_run(&running_on("claude-code", Some("opus"), "anthropic")));
        assert!(!found.can_run(&running_on("claude-code", Some("discovered"), "anthropic")));
        assert!(!found.can_run(&running_on("codex", Some("discovered"), "openrouter")));
        assert!(!found.can_run(&running_on("claude-code", Some("discovered"), "gone")));
    }

    #[test]
    fn a_default_names_the_pair_with_the_configuration_name() {
        let found = pairs(true);
        let default = DefaultPair {
            harness: "codex".to_string(),
            model: Some("gpt-5.5".to_string()),
            configuration_id: "chatgpt".to_string(),
        };
        let unlisted = DefaultPair {
            model: Some("nothing".to_string()),
            ..default.clone()
        };

        let named = found
            .matching(&default)
            .map(|pair| pair.configuration_name.clone());

        assert_eq!(named, Some("ChatGPT subscription".to_string()));
        assert_eq!(found.matching(&unlisted), None);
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

    fn with_model(id: &str, kind: Kind, model: &str) -> Configuration {
        let mut configuration = Configuration::new(id, kind);
        configuration.model = Some(model.to_string());
        configuration
    }

    #[test]
    fn a_model_id_with_an_at_sign_and_no_configuration_suffix_is_the_whole_model() {
        let all = harnesses();
        let routed = [with_model("openrouter", Kind::OpenRouter, "vendor/x@beta")];
        let found = Pairs::of(&EnabledHarnesses::of(&all, false), &routed, offered);

        let pair = found
            .resolve("claude-code", "vendor/x@beta")
            .expect("one pair");
        let named = found
            .resolve("claude-code", "vendor/x@beta@openrouter")
            .expect("one pair");

        assert_eq!(pair.selector(), "vendor/x@beta@openrouter");
        assert_eq!(named.selector(), "vendor/x@beta@openrouter");
    }

    #[test]
    fn a_suffix_that_names_no_configuration_and_a_model_that_is_not_listed_names_the_suffix() {
        let found = pairs(false);

        assert_eq!(
            found
                .resolve("claude-code", "opus@typo")
                .map(|pair| pair.selector()),
            Err(ResolveError::UnknownConfiguration {
                harness: "claude-code".to_string(),
                configuration: "typo".to_string()
            })
        );
    }

    #[test]
    fn the_flag_is_named_only_when_it_is_what_hides_a_known_harness() {
        let all = harnesses();
        let unavailable = |slug: &str| ResolveError::HarnessUnavailable(slug.to_string());

        assert_eq!(
            unavailable("codex").naming_the_flag(&all, false),
            ResolveError::HarnessBehindFlag("codex".to_string())
        );
        assert_eq!(
            unavailable("codex").naming_the_flag(&all, true),
            unavailable("codex")
        );
        assert_eq!(
            unavailable("nope").naming_the_flag(&all, false),
            unavailable("nope")
        );
        assert!(ResolveError::HarnessBehindFlag("codex".to_string())
            .to_string()
            .contains("experimental_harnesses"));
    }

    #[test]
    fn an_at_sign_with_an_empty_side_is_part_of_the_model() {
        assert_eq!(split_selector("model@"), ("model@", None));
        assert_eq!(split_selector("@config"), ("@config", None));
        assert_eq!(split_selector("a@b@c"), ("a@b", Some("c")));
    }

    fn choices(experimental: bool, configurations: &[Configuration]) -> Vec<HarnessChoice> {
        let all = harnesses();
        let enabled = EnabledHarnesses::of(&all, experimental);
        Pairs::of(&enabled, configurations, offered).choices(&enabled, Some("saved"), |_| None)
    }

    fn choice<'a>(choices: &'a [HarnessChoice], slug: &str) -> &'a HarnessChoice {
        choices
            .iter()
            .find(|choice| choice.slug == slug)
            .expect("the harness is listed")
    }

    #[test]
    fn a_harness_with_a_compatible_configuration_lists_its_models_with_the_configuration_names() {
        let listed = choices(true, &configurations());

        let claude_code = choice(&listed, "claude-code");
        let models: Vec<(String, &str)> = claude_code
            .models
            .iter()
            .map(|m| {
                (
                    m.model.clone().unwrap_or_default(),
                    m.configuration_name.as_str(),
                )
            })
            .collect();
        assert_eq!(claude_code.name, "Claude Code");
        assert!(claude_code.unavailable.is_none());
        let saved: Vec<Option<&str>> = claude_code
            .models
            .iter()
            .map(|m| m.saved_model.as_deref())
            .collect();
        assert_eq!(saved, [Some("saved"), None, None, None, None]);
        assert_eq!(
            models,
            [
                (String::new(), "Anthropic subscription"),
                ("opus".to_string(), "Anthropic subscription"),
                ("sonnet".to_string(), "Anthropic subscription"),
                ("shared-model".to_string(), "OpenRouter"),
                ("shared-model".to_string(), "Local server"),
            ]
        );
    }

    #[test]
    fn a_model_the_project_cannot_start_now_is_listed_with_the_reason() {
        let all = harnesses();
        let enabled = EnabledHarnesses::of(&all, false);
        let refused = |pair: &Pair| {
            (pair.configuration_id == "local").then(|| ModelUnavailable {
                reason: "the server is off the proxy".to_string(),
                by_policy: false,
            })
        };

        let listed =
            Pairs::of(&enabled, &configurations(), offered).choices(&enabled, None, refused);

        let reasons: Vec<(&str, Option<&str>)> = choice(&listed, "claude-code")
            .models
            .iter()
            .map(|m| {
                (
                    m.configuration_id.as_str(),
                    m.unavailable.as_ref().map(|u| u.reason.as_str()),
                )
            })
            .collect();
        assert_eq!(
            reasons,
            [
                ("anthropic", None),
                ("anthropic", None),
                ("anthropic", None),
                ("openrouter", None),
                ("local", Some("the server is off the proxy")),
            ]
        );
    }

    #[test]
    fn a_harness_without_a_compatible_configuration_is_unavailable_with_what_it_needs() {
        let only_anthropic = [Configuration::new("anthropic", Kind::AnthropicSubscription)];

        let listed = choices(true, &only_anthropic);

        let codex = choice(&listed, "codex");
        let unavailable = codex
            .unavailable
            .as_ref()
            .expect("codex has nothing to run on");
        assert!(codex.models.is_empty());
        assert_eq!(
            unavailable.accepts,
            [Kind::ChatgptSubscription, Kind::OpenAiApiKey]
        );
        assert_eq!(
            unavailable.reason,
            "needs ChatGPT subscription or OpenAI API key"
        );
        assert!(codex.experimental);
    }

    #[test]
    fn the_reason_names_every_kind_the_harness_accepts_in_menu_order() {
        let listed = choices(false, &[]);

        let claude_code = choice(&listed, "claude-code");
        assert_eq!(
            claude_code.unavailable.as_ref().map(|u| u.reason.as_str()),
            Some("needs Anthropic subscription, Anthropic API key, OpenRouter or Local server")
        );
    }

    #[test]
    fn with_the_flag_off_only_claude_code_is_listed() {
        let listed = choices(false, &configurations());

        let slugs: Vec<&str> = listed.iter().map(|c| c.slug.as_str()).collect();
        assert_eq!(slugs, ["claude-code"]);
    }
}
