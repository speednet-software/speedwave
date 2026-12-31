use crate::configuration::DefaultPair;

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
    /// The project holds no default pair for the pinned fields.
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
            Self::NoPinnedPair => f.write_str(
                "the policy of your organization sets a default pair this project cannot start, so no session can start on a chosen pair",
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

    /// The first pinned field in which `candidate` departs from the pinned pair.
    pub fn departure_of(&self, candidate: &DefaultPair) -> Option<PinDeparture> {
        match &self.pair {
            None => Some(PinDeparture::NoPinnedPair),
            Some(pinned) => self.field_departure(pinned, candidate),
        }
    }

    /// The pinned model when a session of the pinned pair would run `model` instead.
    pub fn model_departure(&self, model: Option<&str>) -> Option<PinDeparture> {
        self.pair
            .as_ref()
            .and_then(|pinned| pinned.model.as_deref())
            .filter(|pinned| self.fields.model && model != Some(*pinned))
            .map(|pinned| PinDeparture::Model(pinned.to_string()))
    }

    fn field_departure(
        &self,
        pinned: &DefaultPair,
        candidate: &DefaultPair,
    ) -> Option<PinDeparture> {
        if self.fields.harness && candidate.harness != pinned.harness {
            Some(PinDeparture::Harness(pinned.harness.clone()))
        } else if self.fields.configuration && candidate.configuration_id != pinned.configuration_id
        {
            Some(PinDeparture::Configuration(pinned.configuration_id.clone()))
        } else {
            self.model_departure(candidate.model.as_deref())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: PinnedFields = PinnedFields {
        harness: true,
        model: true,
        configuration: true,
    };

    fn pair(harness: &str, model: Option<&str>, configuration: &str) -> DefaultPair {
        DefaultPair {
            harness: harness.to_string(),
            model: model.map(str::to_string),
            configuration_id: configuration.to_string(),
        }
    }

    fn pinned(fields: PinnedFields) -> Option<PinnedDefault> {
        PinnedDefault::of(
            Some(&pair("claude-code", Some("opus"), "anthropic")),
            fields,
        )
    }

    fn departure(fields: PinnedFields, candidate: &DefaultPair) -> Option<PinDeparture> {
        pinned(fields).and_then(|pin| pin.departure_of(candidate))
    }

    #[test]
    fn a_policy_that_sets_no_field_pins_nothing() {
        assert_eq!(pinned(PinnedFields::default()), None);
    }

    #[test]
    fn the_pinned_pair_itself_departs_in_nothing() {
        let same = pair("claude-code", Some("opus"), "anthropic");

        assert_eq!(departure(WHOLE, &same), None);
    }

    #[test]
    fn a_whole_pin_refuses_another_harness_configuration_or_model_and_names_the_pinned_one() {
        let other_harness = pair("codex", Some("opus"), "anthropic");
        let other_configuration = pair("claude-code", Some("opus"), "openrouter");
        let other_model = pair("claude-code", Some("sonnet"), "anthropic");
        let account_default = pair("claude-code", None, "anthropic");

        assert_eq!(
            departure(WHOLE, &other_harness),
            Some(PinDeparture::Harness("claude-code".to_string()))
        );
        assert_eq!(
            departure(WHOLE, &other_configuration),
            Some(PinDeparture::Configuration("anthropic".to_string()))
        );
        assert_eq!(
            departure(WHOLE, &other_model),
            Some(PinDeparture::Model("opus".to_string()))
        );
        assert_eq!(
            departure(WHOLE, &account_default),
            Some(PinDeparture::Model("opus".to_string()))
        );
    }

    #[test]
    fn a_pin_of_the_configuration_alone_leaves_the_model_and_the_harness_free() {
        let configuration = PinnedFields {
            configuration: true,
            ..PinnedFields::default()
        };

        assert_eq!(
            departure(configuration, &pair("codex", Some("sonnet"), "anthropic")),
            None
        );
        assert_eq!(
            departure(configuration, &pair("claude-code", Some("opus"), "local")),
            Some(PinDeparture::Configuration("anthropic".to_string()))
        );
    }

    #[test]
    fn a_pin_of_the_model_alone_refuses_only_another_model() {
        let model = PinnedFields {
            model: true,
            ..PinnedFields::default()
        };

        assert_eq!(
            departure(model, &pair("codex", Some("opus"), "openrouter")),
            None
        );
        assert_eq!(
            departure(model, &pair("claude-code", Some("haiku"), "anthropic")),
            Some(PinDeparture::Model("opus".to_string()))
        );
    }

    #[test]
    fn a_pinned_model_refuses_another_model_of_a_running_session_and_accepts_itself() {
        let departure = |model| pinned(WHOLE).and_then(|pin| pin.model_departure(model));

        assert_eq!(departure(Some("opus")), None);
        assert_eq!(
            departure(Some("sonnet")),
            Some(PinDeparture::Model("opus".to_string()))
        );
        assert_eq!(
            departure(None),
            Some(PinDeparture::Model("opus".to_string()))
        );
    }

    #[test]
    fn a_pin_that_leaves_the_model_free_accepts_every_model_of_a_running_session() {
        let configuration = PinnedFields {
            configuration: true,
            ..PinnedFields::default()
        };
        let without_model = PinnedDefault::of(Some(&pair("claude-code", None, "anthropic")), WHOLE);

        assert_eq!(
            pinned(configuration).and_then(|pin| pin.model_departure(Some("sonnet"))),
            None
        );
        assert_eq!(
            without_model.and_then(|pin| pin.model_departure(Some("sonnet"))),
            None
        );
    }

    #[test]
    fn a_pin_without_a_pair_to_compare_with_refuses_every_pair() {
        let pin = PinnedDefault::of(None, WHOLE);

        let refused = pin.and_then(|pin| pin.departure_of(&pair("claude-code", None, "anthropic")));

        assert_eq!(refused, Some(PinDeparture::NoPinnedPair));
    }

    #[test]
    fn the_refusal_names_the_policy_and_the_pinned_value() {
        let text = PinDeparture::Configuration("anthropic".to_string()).to_string();

        assert_eq!(
            text,
            "the policy of your organization sets the LLM configuration of this project to 'anthropic', so a session cannot start on another one"
        );
    }
}
