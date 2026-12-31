use crate::configuration::DefaultPair;
use crate::model::{same_model, DEFAULT_MODEL_ALIAS};
use crate::selection::Pairs;

/// The fields of the default pair an organization policy sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinnedFields {
    /// The policy sets the harness.
    pub harness: bool,
    /// The policy sets the model.
    pub model: bool,
    /// The policy sets the configuration.
    pub configuration: bool,
}

/// The default pair of a project as far as an organization policy sets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedDefault {
    pair: Option<DefaultPair>,
    fields: PinnedFields,
}

/// What keeps a pair from starting under a pinned default pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinDeparture {
    /// The pair runs another harness than the pinned one.
    Harness(String),
    /// The pair runs on another configuration than the pinned one.
    Configuration(String),
    /// The pair runs another model than the pinned one.
    Model(String),
    /// The project cannot start the pinned model.
    ModelNotStartable(String),
    /// The project cannot start the pinned pair.
    NoPinnedPair,
}

impl std::fmt::Display for PinDeparture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Harness(pinned) => write!(
                f,
                "the policy of your organization sets the harness of this project to '{pinned}', so a session cannot start on another one"
            ),
            Self::Configuration(pinned) => write!(
                f,
                "the policy of your organization sets the LLM configuration of this project to '{pinned}', so a session cannot start on another one"
            ),
            Self::Model(pinned) => write!(
                f,
                "the policy of your organization sets the model of this project to '{pinned}', so a session cannot start on another one"
            ),
            Self::ModelNotStartable(pinned) => write!(
                f,
                "the policy of your organization sets the model of this project to '{pinned}', which this project cannot start, so no session can start"
            ),
            Self::NoPinnedPair => f.write_str(
                "the policy of your organization sets a default pair this project cannot start, so no session can start",
            ),
        }
    }
}

impl PinnedDefault {
    /// The pin of `fields` on `pair`, or none when the policy sets no field.
    pub fn of(pair: Option<&DefaultPair>, fields: PinnedFields) -> Option<Self> {
        (fields != PinnedFields::default()).then(|| Self {
            pair: pair.cloned(),
            fields,
        })
    }

    /// The pair of `pairs` a session starts on: the pinned one, or `asked` within the pin.
    pub fn pair_to_run(
        &self,
        pairs: &Pairs,
        asked: Option<&DefaultPair>,
    ) -> Result<DefaultPair, PinDeparture> {
        let default = self.default_among(pairs)?;
        asked.map_or(Ok(default), |asked| self.applied_to(asked))
    }

    fn default_among(&self, pairs: &Pairs) -> Result<DefaultPair, PinDeparture> {
        let pinned = self.pair.as_ref().ok_or(PinDeparture::NoPinnedPair)?;
        let any_model = DefaultPair {
            model: None,
            ..pinned.clone()
        };
        if pairs.contains(pinned) {
            Ok(pinned.clone())
        } else if !pairs.contains(&any_model) {
            Err(PinDeparture::NoPinnedPair)
        } else {
            match self.model() {
                Some(model) => Err(PinDeparture::ModelNotStartable(model.to_string())),
                None => Ok(any_model),
            }
        }
    }

    fn applied_to(&self, candidate: &DefaultPair) -> Result<DefaultPair, PinDeparture> {
        let pinned = self.pair.as_ref().ok_or(PinDeparture::NoPinnedPair)?;
        if self.fields.harness && candidate.harness != pinned.harness {
            Err(PinDeparture::Harness(pinned.harness.clone()))
        } else if self.fields.configuration && candidate.configuration_id != pinned.configuration_id
        {
            Err(PinDeparture::Configuration(pinned.configuration_id.clone()))
        } else {
            self.model_to_run(candidate.model.as_deref())
                .map(|model| DefaultPair {
                    model: model.map(str::to_string),
                    ..candidate.clone()
                })
        }
    }

    /// The model a session asked to run `asked` runs.
    pub fn model_to_run<'a>(
        &'a self,
        asked: Option<&'a str>,
    ) -> Result<Option<&'a str>, PinDeparture> {
        let asked_by_name = asked.filter(|model| *model != DEFAULT_MODEL_ALIAS);
        match (self.model(), asked_by_name) {
            (None, _) => Ok(asked),
            (Some(pinned), None) => Ok(Some(pinned)),
            (Some(pinned), Some(model)) if same_model(pinned, model) => Ok(Some(model)),
            (Some(pinned), Some(_)) => Err(PinDeparture::Model(pinned.to_string())),
        }
    }

    /// Refuses a model that `others`, the configurations beside the one a session runs on, serve.
    pub fn check_route(&self, asked: &str, others: &[String]) -> Result<(), PinDeparture> {
        let leaves = asked
            .split_once('/')
            .is_some_and(|(prefix, _)| others.iter().any(|id| id == prefix));
        match self.configuration().filter(|_| leaves) {
            Some(pinned) => Err(PinDeparture::Configuration(pinned.to_string())),
            None => Ok(()),
        }
    }

    /// The model the policy sets.
    pub fn model(&self) -> Option<&str> {
        self.pair
            .as_ref()
            .filter(|_| self.fields.model)
            .and_then(|pinned| pinned.model.as_deref())
    }

    /// The configuration the policy sets.
    pub fn configuration(&self) -> Option<&str> {
        self.pair
            .as_ref()
            .filter(|_| self.fields.configuration)
            .map(|pinned| pinned.configuration_id.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compatibility::{EnabledHarnesses, HarnessDescription};
    use crate::configuration::Configuration;
    use crate::kind::{AccessClass, Kind, WireFormat, CLAUDE_CODE_HARNESS};

    const WHOLE: PinnedFields = PinnedFields {
        harness: true,
        model: true,
        configuration: true,
    };

    const CONFIGURATION: PinnedFields = PinnedFields {
        harness: false,
        model: false,
        configuration: true,
    };

    const MODEL: PinnedFields = PinnedFields {
        harness: false,
        model: true,
        configuration: false,
    };

    fn pair(harness: &str, model: Option<&str>, configuration: &str) -> DefaultPair {
        DefaultPair {
            harness: harness.to_string(),
            model: model.map(str::to_string),
            configuration_id: configuration.to_string(),
        }
    }

    fn anthropic(model: Option<&str>) -> DefaultPair {
        pair(CLAUDE_CODE_HARNESS, model, "anthropic")
    }

    fn pinned_to(pair: &DefaultPair, fields: PinnedFields) -> PinnedDefault {
        PinnedDefault {
            pair: Some(pair.clone()),
            fields,
        }
    }

    fn pinned(fields: PinnedFields) -> PinnedDefault {
        pinned_to(&anthropic(Some("claude-opus-5")), fields)
    }

    fn pairs() -> Pairs {
        let claude_code = [HarnessDescription {
            slug: CLAUDE_CODE_HARNESS.to_string(),
            name: "Claude Code".to_string(),
            accepted_access: vec![AccessClass::ProducerSubscription, AccessClass::ApiKey],
            accepted_wire_formats: vec![WireFormat::AnthropicMessages],
            preinstalled_trusted: true,
            experimental: false,
        }];
        let mut openrouter = Configuration::new("openrouter", Kind::OpenRouter);
        openrouter.model = Some("vendor/x".to_string());
        let configurations = [
            Configuration::new("anthropic", Kind::AnthropicSubscription),
            openrouter,
        ];
        Pairs::of(
            &EnabledHarnesses::of(&claude_code, false),
            &configurations,
            |_, configuration| match &configuration.model {
                Some(model) => vec![model.clone()],
                None => vec!["claude-opus-5".to_string(), "claude-sonnet-5".to_string()],
            },
        )
    }

    #[test]
    fn a_policy_that_sets_no_field_pins_nothing() {
        assert_eq!(
            PinnedDefault::of(Some(&anthropic(None)), PinnedFields::default()),
            None
        );
    }

    #[test]
    fn the_pinned_pair_itself_runs_as_it_was_asked_for() {
        let same = anthropic(Some("claude-opus-5"));

        assert_eq!(pinned(WHOLE).applied_to(&same), Ok(same));
    }

    #[test]
    fn a_whole_pin_refuses_another_harness_configuration_or_model_and_names_the_pinned_one() {
        let refused = |candidate: &DefaultPair| pinned(WHOLE).applied_to(candidate);

        assert_eq!(
            refused(&pair("codex", Some("claude-opus-5"), "anthropic")),
            Err(PinDeparture::Harness("claude-code".to_string()))
        );
        assert_eq!(
            refused(&pair("claude-code", Some("claude-opus-5"), "openrouter")),
            Err(PinDeparture::Configuration("anthropic".to_string()))
        );
        assert_eq!(
            refused(&anthropic(Some("claude-sonnet-5"))),
            Err(PinDeparture::Model("claude-opus-5".to_string()))
        );
    }

    #[test]
    fn a_pair_without_a_model_or_with_the_default_alias_runs_the_pinned_model() {
        let pinned_model = Ok(anthropic(Some("claude-opus-5")));

        assert_eq!(pinned(WHOLE).applied_to(&anthropic(None)), pinned_model);
        assert_eq!(
            pinned(WHOLE).applied_to(&anthropic(Some("default"))),
            pinned_model
        );
    }

    #[test]
    fn the_1m_spelling_of_a_model_is_the_pinned_model_on_either_side() {
        let bare = anthropic(Some("claude-opus-5"));
        let one_million = anthropic(Some("claude-opus-5[1m]"));

        assert_eq!(
            pinned_to(&bare, WHOLE).applied_to(&one_million),
            Ok(one_million.clone())
        );
        assert_eq!(
            pinned_to(&one_million, WHOLE).applied_to(&bare),
            Ok(bare.clone())
        );
    }

    #[test]
    fn a_pin_of_the_configuration_alone_leaves_the_model_and_the_harness_free() {
        let other_model = pair("codex", Some("claude-sonnet-5"), "anthropic");

        assert_eq!(
            pinned(CONFIGURATION).applied_to(&other_model),
            Ok(other_model.clone())
        );
        assert_eq!(
            pinned(CONFIGURATION).applied_to(&pair("claude-code", None, "local")),
            Err(PinDeparture::Configuration("anthropic".to_string()))
        );
    }

    #[test]
    fn a_pin_of_the_model_alone_refuses_only_another_model() {
        let elsewhere = pair("codex", Some("claude-opus-5"), "openrouter");

        assert_eq!(pinned(MODEL).applied_to(&elsewhere), Ok(elsewhere.clone()));
        assert_eq!(
            pinned(MODEL).applied_to(&anthropic(Some("claude-sonnet-5"))),
            Err(PinDeparture::Model("claude-opus-5".to_string()))
        );
    }

    #[test]
    fn a_running_session_keeps_the_pinned_model_whatever_spelling_asks_for_it() {
        let pin = pinned(WHOLE);

        assert_eq!(
            pin.model_to_run(Some("claude-opus-5[1m]")),
            Ok(Some("claude-opus-5[1m]"))
        );
        assert_eq!(pin.model_to_run(Some("default")), Ok(Some("claude-opus-5")));
        assert_eq!(pin.model_to_run(None), Ok(Some("claude-opus-5")));
        assert_eq!(
            pin.model_to_run(Some("opus")),
            Err(PinDeparture::Model("claude-opus-5".to_string()))
        );
    }

    #[test]
    fn a_pin_that_leaves_the_model_free_runs_every_model_as_asked() {
        let without_model = pinned_to(&anthropic(None), WHOLE);

        for pin in [pinned(CONFIGURATION), without_model] {
            assert_eq!(
                pin.model_to_run(Some("claude-sonnet-5")),
                Ok(Some("claude-sonnet-5"))
            );
            assert_eq!(pin.model_to_run(None), Ok(None));
        }
    }

    #[test]
    fn a_pinned_configuration_refuses_a_model_of_another_one_and_keeps_every_model_of_its_own() {
        let others = ["openrouter".to_string()];
        let refused = Err(PinDeparture::Configuration("anthropic".to_string()));

        for pin in [pinned(CONFIGURATION), pinned(WHOLE)] {
            assert_eq!(pin.check_route("openrouter/vendor/x", &others), refused);
            for own in ["claude-sonnet-5", "default", "vendor/openrouter/x"] {
                assert_eq!(pin.check_route(own, &others), Ok(()), "{own}");
            }
        }
        assert_eq!(
            pinned(MODEL).check_route("openrouter/vendor/x", &others),
            Ok(())
        );
    }

    #[test]
    fn a_pin_without_a_pair_to_compare_with_refuses_every_pair() {
        let pin = PinnedDefault {
            pair: None,
            fields: WHOLE,
        };

        assert_eq!(
            pin.applied_to(&anthropic(None)),
            Err(PinDeparture::NoPinnedPair)
        );
        assert_eq!(pin.default_among(&pairs()), Err(PinDeparture::NoPinnedPair));
    }

    #[test]
    fn a_session_without_a_request_starts_on_the_pinned_pair_the_project_lists() {
        let one_million = anthropic(Some("claude-opus-5[1m]"));

        assert_eq!(
            pinned(WHOLE).default_among(&pairs()),
            Ok(anthropic(Some("claude-opus-5")))
        );
        assert_eq!(
            pinned_to(&one_million, WHOLE).default_among(&pairs()),
            Ok(one_million.clone())
        );
    }

    #[test]
    fn a_model_the_policy_leaves_free_and_the_pinned_configuration_lacks_is_dropped() {
        let leftover = anthropic(Some("vendor/x"));

        assert_eq!(
            pinned_to(&leftover, CONFIGURATION).default_among(&pairs()),
            Ok(anthropic(None))
        );
    }

    #[test]
    fn a_pinned_model_the_project_does_not_list_is_refused_and_named() {
        let alias = pinned_to(&anthropic(Some("opus")), WHOLE);
        let routed = pinned_to(&pair("claude-code", Some("vendor/y"), "openrouter"), WHOLE);

        assert_eq!(
            alias.default_among(&pairs()),
            Err(PinDeparture::ModelNotStartable("opus".to_string()))
        );
        assert_eq!(
            routed.default_among(&pairs()),
            Err(PinDeparture::ModelNotStartable("vendor/y".to_string()))
        );
    }

    #[test]
    fn a_pair_is_asked_for_within_the_pin_and_only_while_the_pinned_one_can_start() {
        let within = anthropic(Some("claude-opus-5[1m]"));
        let alias = pinned_to(&anthropic(Some("opus")), WHOLE);

        assert_eq!(
            pinned(WHOLE).pair_to_run(&pairs(), None),
            Ok(anthropic(Some("claude-opus-5")))
        );
        assert_eq!(
            pinned(WHOLE).pair_to_run(&pairs(), Some(&within)),
            Ok(within.clone())
        );
        assert_eq!(
            alias.pair_to_run(&pairs(), Some(&anthropic(Some("opus")))),
            Err(PinDeparture::ModelNotStartable("opus".to_string()))
        );
    }

    #[test]
    fn a_pinned_configuration_the_project_does_not_list_is_refused() {
        let gone = pinned_to(&pair("claude-code", None, "gone"), CONFIGURATION);

        assert_eq!(
            gone.default_among(&pairs()),
            Err(PinDeparture::NoPinnedPair)
        );
    }

    #[test]
    fn the_refusal_names_the_policy_and_the_pinned_value() {
        assert_eq!(
            PinDeparture::Configuration("anthropic".to_string()).to_string(),
            "the policy of your organization sets the LLM configuration of this project to 'anthropic', so a session cannot start on another one"
        );
        assert_eq!(
            PinDeparture::ModelNotStartable("opus".to_string()).to_string(),
            "the policy of your organization sets the model of this project to 'opus', which this project cannot start, so no session can start"
        );
    }
}
