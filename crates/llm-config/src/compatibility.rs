use crate::configuration::{Configuration, DefaultPair};
use crate::kind::{AccessClass, Kind, WireFormat};

/// What the compatibility rule needs to know about a harness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarnessDescription {
    /// Slug of the harness plugin.
    pub slug: String,
    /// The name the person sees.
    pub name: String,
    /// Access classes the plugin accepts.
    pub accepted_access: Vec<AccessClass>,
    /// Request formats the plugin accepts.
    pub accepted_wire_formats: Vec<WireFormat>,
    /// The plugin is the one Speedwave ships and builds the image of.
    pub preinstalled_trusted: bool,
    /// The harness is shown only while the experimental flag is on.
    pub experimental: bool,
}

impl HarnessDescription {
    /// Whether a configuration of `kind` works with the harness.
    pub fn accepts(&self, kind: Kind) -> bool {
        self.accepted_access.contains(&kind.access_class())
            && self.accepted_wire_formats.contains(&kind.wire_format())
            && self.owns_subscription_of(kind)
    }

    fn owns_subscription_of(&self, kind: Kind) -> bool {
        match kind.subscription_owner() {
            Some(owner) => self.preinstalled_trusted && self.slug == owner,
            None => true,
        }
    }
}

/// The harnesses a person can use right now.
#[derive(Clone, Debug)]
pub struct EnabledHarnesses<'a> {
    harnesses: Vec<&'a HarnessDescription>,
}

impl<'a> EnabledHarnesses<'a> {
    /// The harnesses of `all` that are not hidden behind the experimental flag.
    pub fn of(all: &'a [HarnessDescription], experimental_enabled: bool) -> Self {
        Self {
            harnesses: all
                .iter()
                .filter(|harness| experimental_enabled || !harness.experimental)
                .collect(),
        }
    }

    pub(crate) fn harnesses(&self) -> &[&'a HarnessDescription] {
        &self.harnesses
    }

    /// The pair a new configuration starts on as the first default.
    pub fn first_pair(&self, configuration: &Configuration) -> Option<DefaultPair> {
        self.working_with(configuration.kind)
            .first()
            .map(|harness| DefaultPair {
                harness: harness.slug.clone(),
                model: configuration.model.clone(),
                configuration_id: configuration.id.clone(),
            })
    }

    /// The enabled harnesses a configuration of `kind` works with.
    pub fn working_with(&self, kind: Kind) -> Vec<&'a HarnessDescription> {
        self.harnesses
            .iter()
            .filter(|harness| harness.accepts(kind))
            .copied()
            .collect()
    }

    /// The kinds some enabled harness accepts, in the order of the menu.
    pub fn kinds(&self) -> Vec<Kind> {
        Kind::ALL
            .into_iter()
            .filter(|kind| self.harnesses.iter().any(|harness| harness.accepts(*kind)))
            .collect()
    }

    /// The OpenAI Responses configurations the harness of `default` works with.
    pub fn responses_for_session(
        &self,
        configurations: &[Configuration],
        default: Option<&DefaultPair>,
    ) -> Vec<Configuration> {
        let session =
            default.and_then(|pair| self.harnesses.iter().find(|h| h.slug == pair.harness));
        configurations
            .iter()
            .filter(|c| c.kind.wire_format() == WireFormat::OpenAiResponses)
            .filter(|c| session.is_some_and(|harness| harness.accepts(c.kind)))
            .cloned()
            .collect()
    }

    pub(crate) fn configurations_for<'c>(
        &self,
        slug: &str,
        configurations: &'c [Configuration],
    ) -> Vec<&'c Configuration> {
        let harness = self.harnesses.iter().find(|harness| harness.slug == slug);
        configurations
            .iter()
            .filter(|configuration| harness.is_some_and(|h| h.accepts(configuration.kind)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harness(
        slug: &str,
        access: &[AccessClass],
        wire: &[WireFormat],
        trusted: bool,
        experimental: bool,
    ) -> HarnessDescription {
        HarnessDescription {
            slug: slug.to_string(),
            name: slug.to_uppercase(),
            accepted_access: access.to_vec(),
            accepted_wire_formats: wire.to_vec(),
            preinstalled_trusted: trusted,
            experimental,
        }
    }

    fn claude_code() -> HarnessDescription {
        harness(
            "claude-code",
            &[AccessClass::ProducerSubscription, AccessClass::ApiKey],
            &[WireFormat::AnthropicMessages],
            true,
            false,
        )
    }

    fn codex() -> HarnessDescription {
        harness(
            "codex",
            &[AccessClass::ProducerSubscription, AccessClass::ApiKey],
            &[WireFormat::OpenAiResponses],
            true,
            true,
        )
    }

    fn opencode() -> HarnessDescription {
        harness(
            "opencode",
            &[AccessClass::ApiKey],
            &[WireFormat::AnthropicMessages, WireFormat::OpenAiResponses],
            true,
            true,
        )
    }

    fn all() -> Vec<HarnessDescription> {
        vec![claude_code(), codex(), opencode()]
    }

    fn slugs(harnesses: &[&HarnessDescription]) -> Vec<String> {
        harnesses.iter().map(|h| h.slug.clone()).collect()
    }

    fn pair_of(harness: &str) -> DefaultPair {
        DefaultPair {
            harness: harness.to_string(),
            model: None,
            configuration_id: "openai".to_string(),
        }
    }

    fn ids_of(configurations: &[Configuration]) -> Vec<&str> {
        configurations.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn a_responses_route_exists_only_for_the_enabled_harness_of_the_default_pair() {
        let harnesses = vec![claude_code(), codex()];
        let stored = [
            Configuration::new("openai", Kind::OpenAiApiKey),
            Configuration::new("openrouter", Kind::OpenRouter),
        ];
        let flag_on = EnabledHarnesses::of(&harnesses, true);
        let flag_off = EnabledHarnesses::of(&harnesses, false);

        let session_is_codex_flag_on =
            flag_on.responses_for_session(&stored, Some(&pair_of("codex")));
        let session_is_codex_flag_off =
            flag_off.responses_for_session(&stored, Some(&pair_of("codex")));
        let session_is_claude_code =
            flag_on.responses_for_session(&stored, Some(&pair_of("claude-code")));
        let no_default = flag_on.responses_for_session(&stored, None);

        assert_eq!(ids_of(&session_is_codex_flag_on), ["openai"]);
        assert!(session_is_codex_flag_off.is_empty());
        assert!(session_is_claude_code.is_empty());
        assert!(no_default.is_empty());
    }

    #[test]
    fn the_matrix_of_kinds_and_harnesses() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, true);
        let expected: [(Kind, &[&str]); 6] = [
            (Kind::AnthropicSubscription, &["claude-code"]),
            (Kind::ChatgptSubscription, &["codex"]),
            (Kind::AnthropicApiKey, &["claude-code", "opencode"]),
            (Kind::OpenAiApiKey, &["codex", "opencode"]),
            (Kind::OpenRouter, &["claude-code", "opencode"]),
            (Kind::LocalServer, &["claude-code", "opencode"]),
        ];

        for (kind, works_with) in expected {
            assert_eq!(slugs(&enabled.working_with(kind)), works_with, "{kind:?}");
        }
    }

    #[test]
    fn the_anthropic_subscription_is_not_for_codex_or_opencode() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, true);

        let works_with = slugs(&enabled.working_with(Kind::AnthropicSubscription));

        assert!(!works_with.contains(&"codex".to_string()));
        assert!(!works_with.contains(&"opencode".to_string()));
    }

    #[test]
    fn chatgpt_works_only_with_codex() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, true);

        assert_eq!(
            slugs(&enabled.working_with(Kind::ChatgptSubscription)),
            ["codex"]
        );
    }

    #[test]
    fn a_harness_with_the_right_slug_but_not_preinstalled_gets_no_subscription() {
        let mut impostor = claude_code();
        impostor.preinstalled_trusted = false;

        assert!(!impostor.accepts(Kind::AnthropicSubscription));
        assert!(impostor.accepts(Kind::AnthropicApiKey));
    }

    #[test]
    fn a_harness_accepting_every_class_still_needs_its_own_subscription() {
        let greedy = harness(
            "greedy",
            &[AccessClass::ProducerSubscription, AccessClass::ApiKey],
            &[WireFormat::AnthropicMessages, WireFormat::OpenAiResponses],
            true,
            false,
        );

        assert!(!greedy.accepts(Kind::AnthropicSubscription));
        assert!(!greedy.accepts(Kind::ChatgptSubscription));
        assert!(greedy.accepts(Kind::OpenAiApiKey));
    }

    #[test]
    fn with_the_flag_off_only_claude_code_and_its_kinds_remain() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, false);

        assert_eq!(slugs(enabled.harnesses()), ["claude-code"]);
        assert_eq!(
            enabled.kinds(),
            [
                Kind::AnthropicSubscription,
                Kind::AnthropicApiKey,
                Kind::OpenRouter,
                Kind::LocalServer
            ]
        );
    }

    #[test]
    fn with_the_flag_on_every_kind_is_offered() {
        let harnesses = all();

        assert_eq!(
            EnabledHarnesses::of(&harnesses, true).kinds(),
            Kind::ALL.to_vec()
        );
    }

    #[test]
    fn a_configuration_no_enabled_harness_accepts_works_with_none() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, false);

        assert!(enabled.working_with(Kind::ChatgptSubscription).is_empty());
        assert!(enabled.working_with(Kind::OpenAiApiKey).is_empty());
    }

    #[test]
    fn no_harness_enabled_means_no_kind() {
        let enabled = EnabledHarnesses::of(&[], true);

        assert!(enabled.kinds().is_empty());
        assert!(enabled.working_with(Kind::OpenRouter).is_empty());
    }

    #[test]
    fn a_harness_gets_the_configurations_it_accepts() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, true);
        let configurations = [
            Configuration::new("anthropic", Kind::AnthropicSubscription),
            Configuration::new("openai", Kind::OpenAiApiKey),
            Configuration::new("openrouter", Kind::OpenRouter),
        ];
        let ids = |slug: &str| -> Vec<String> {
            enabled
                .configurations_for(slug, &configurations)
                .iter()
                .map(|c| c.id.clone())
                .collect()
        };

        assert_eq!(ids("claude-code"), ["anthropic", "openrouter"]);
        assert_eq!(ids("codex"), ["openai"]);
        assert_eq!(ids("opencode"), ["openai", "openrouter"]);
        assert!(ids("unknown").is_empty());
    }

    #[test]
    fn a_disabled_harness_gets_no_configurations() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, false);
        let configurations = [Configuration::new("openai", Kind::OpenAiApiKey)];

        assert!(enabled
            .configurations_for("codex", &configurations)
            .is_empty());
    }

    #[test]
    fn two_configurations_of_one_kind_are_both_matched() {
        let harnesses = all();
        let enabled = EnabledHarnesses::of(&harnesses, true);
        let configurations = [
            Configuration::new("key-a", Kind::AnthropicApiKey),
            Configuration::new("key-b", Kind::AnthropicApiKey),
        ];

        assert_eq!(
            enabled
                .configurations_for("claude-code", &configurations)
                .len(),
            2
        );
    }
}
