use crate::config::{LlmConfig, ANTHROPIC_PROVIDER_ID};
use crate::settings::{Limits, ProjectSettings};

pub(crate) const MANAGED_LLM_ERROR: &str = "LLM providers are managed by your organization.";

/// Restricts the config to Anthropic under the policy; true when the policy applies.
pub fn restrict_llm(llm: &mut LlmConfig, limits: &Limits) -> bool {
    let restricted = limits.restricts_llm_to_anthropic();
    if restricted {
        llm.restrict_to_anthropic();
    }
    restricted
}

/// Restricts the LLM settings.
pub fn restrict_settings(settings: &mut ProjectSettings, limits: &Limits) {
    if !limits.restricts_llm_to_anthropic() {
        return;
    }
    settings.restrict_llm_to_anthropic();
}

/// Refuses a non-Anthropic provider id under the policy.
pub fn ensure_provider_allowed(limits: &Limits, provider_id: &str) -> Result<(), String> {
    if limits.restricts_llm_to_anthropic() && provider_id != ANTHROPIC_PROVIDER_ID {
        return Err(MANAGED_LLM_ERROR.to_string());
    }
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test fixtures")]
mod tests {
    use super::*;
    use crate::config::{LlmActive, LlmProviderEntry, LlmProviderKind};

    const REFUSAL: &str = "LLM providers are managed by your organization.";

    fn policy() -> Limits {
        serde_json::from_str(r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#)
            .unwrap()
    }

    fn entry(id: &str, kind: LlmProviderKind) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.to_string(),
            kind,
            base_url: None,
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn anthropic() -> LlmProviderEntry {
        entry("anthropic", LlmProviderKind::AnthropicOauth)
    }

    fn openrouter() -> LlmProviderEntry {
        entry("openrouter", LlmProviderKind::OpenRouter)
    }

    fn active(id: &str) -> LlmActive {
        LlmActive {
            provider_id: id.to_string(),
            model: None,
        }
    }

    fn ids(providers: &[LlmProviderEntry]) -> Vec<&str> {
        providers.iter().map(|p| p.id.as_str()).collect()
    }

    fn stored_llm() -> LlmConfig {
        LlmConfig {
            providers: vec![anthropic(), openrouter()],
            active: Some(active("openrouter")),
            ..Default::default()
        }
    }

    #[test]
    fn restrict_llm_keeps_only_anthropic_under_the_policy_and_reports_it() {
        let mut llm = stored_llm();

        let restricted = restrict_llm(&mut llm, &policy());

        assert!(restricted);
        assert_eq!(ids(&llm.providers), vec!["anthropic"]);
        assert!(llm.active.is_none());
    }

    #[test]
    fn restrict_llm_changes_nothing_without_the_policy() {
        let mut llm = stored_llm();

        assert!(!restrict_llm(&mut llm, &Limits::default()));

        assert_eq!(ids(&llm.providers), vec!["anthropic", "openrouter"]);
        assert!(llm.active.is_some());
    }

    #[test]
    fn restrict_settings_restricts_the_stored_llm_of_a_project() {
        let mut settings = ProjectSettings::default();
        settings.set_llm_view(&stored_llm());

        restrict_settings(&mut settings, &policy());

        let llm = settings.llm_view().unwrap();
        assert_eq!(ids(&llm.providers), vec!["anthropic"]);
        assert!(llm.active.is_none());
    }

    #[test]
    fn restrict_settings_leaves_the_stored_llm_alone_without_the_policy() {
        let mut settings = ProjectSettings::default();
        settings.set_llm_view(&stored_llm());

        restrict_settings(&mut settings, &Limits::default());

        let llm = settings.llm_view().unwrap();
        assert_eq!(ids(&llm.providers), vec!["anthropic", "openrouter"]);
    }

    #[test]
    fn a_non_anthropic_provider_id_is_refused_only_under_the_policy() {
        for id in ["openrouter", "local", "ollama"] {
            assert_eq!(
                ensure_provider_allowed(&policy(), id),
                Err(REFUSAL.to_string())
            );
            assert_eq!(ensure_provider_allowed(&Limits::default(), id), Ok(()));
        }
        assert_eq!(ensure_provider_allowed(&policy(), "anthropic"), Ok(()));
    }
}
