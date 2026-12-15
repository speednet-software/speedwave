use crate::config::{
    LlmActive, LlmConfig, LlmProviderEntry, SpeedwaveUserConfig, ANTHROPIC_PROVIDER_ID,
};
use crate::managed_config::ManagedConfig;

const MANAGED_LLM_ERROR: &str = "LLM providers are managed by your organization.";

/// Restricts the config to Anthropic under the policy; true when the policy applies.
pub fn restrict_llm(llm: &mut LlmConfig, managed: Option<&ManagedConfig>) -> bool {
    let restricted = is_restricted(managed);
    if restricted {
        llm.restrict_to_anthropic();
    }
    restricted
}

/// Restricts the stored LLM config of every project to Anthropic under the policy.
pub fn restrict_user_config(
    user_config: &mut SpeedwaveUserConfig,
    managed: Option<&ManagedConfig>,
) {
    if !is_restricted(managed) {
        return;
    }
    for project in &mut user_config.projects {
        if let Some(llm) = project.claude.as_mut().and_then(|c| c.llm.as_mut()) {
            llm.restrict_to_anthropic();
        }
    }
}

/// Refuses a non-Anthropic provider id under the policy.
pub fn ensure_provider_allowed(
    managed: Option<&ManagedConfig>,
    provider_id: &str,
) -> Result<(), String> {
    if is_restricted(managed) && provider_id != ANTHROPIC_PROVIDER_ID {
        return Err(MANAGED_LLM_ERROR.to_string());
    }
    Ok(())
}

/// Refuses an LLM settings update that touches a non-Anthropic provider under the policy.
pub fn ensure_llm_update_allowed(
    managed: Option<&ManagedConfig>,
    provider: Option<&str>,
    providers: Option<&[LlmProviderEntry]>,
    active: Option<&LlmActive>,
    stored_providers: &[LlmProviderEntry],
    sets_local_credentials: bool,
    disables_proxy: bool,
) -> Result<(), String> {
    if !is_restricted(managed) {
        return Ok(());
    }
    let effective = providers.unwrap_or(stored_providers);
    let names_other_provider = provider.is_some_and(|id| id != ANTHROPIC_PROVIDER_ID)
        || providers.is_some_and(|list| list.iter().any(|e| !e.kind.is_anthropic()))
        || providers.is_some_and(|list| {
            list.iter().any(|e| {
                stored_providers
                    .iter()
                    .any(|s| s.id == e.id && !s.kind.is_anthropic())
            })
        })
        || active.is_some_and(|a| {
            !effective
                .iter()
                .any(|p| p.id == a.provider_id && p.kind.is_anthropic())
        });
    if names_other_provider || sets_local_credentials || disables_proxy {
        return Err(MANAGED_LLM_ERROR.to_string());
    }
    Ok(())
}

/// Appends the stored non-Anthropic entries to a saved provider list under the policy.
pub fn keep_stored_non_anthropic(
    providers: &mut Vec<LlmProviderEntry>,
    stored_providers: &[LlmProviderEntry],
    managed: Option<&ManagedConfig>,
) {
    if !is_restricted(managed) {
        return;
    }
    for entry in stored_providers.iter().filter(|e| !e.kind.is_anthropic()) {
        if !providers.iter().any(|p| p.id == entry.id) {
            providers.push(entry.clone());
        }
    }
}

fn is_restricted(managed: Option<&ManagedConfig>) -> bool {
    managed.is_some_and(|m| m.restricts_llm_to_anthropic())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test fixtures")]
mod tests {
    use super::*;
    use crate::config::LlmProviderKind;

    const REFUSAL: &str = "LLM providers are managed by your organization.";

    fn policy() -> ManagedConfig {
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

    fn update_allowed(
        managed: Option<&ManagedConfig>,
        provider: Option<&str>,
        providers: Option<&[LlmProviderEntry]>,
        active: Option<&LlmActive>,
    ) -> Result<(), String> {
        ensure_llm_update_allowed(
            managed,
            provider,
            providers,
            active,
            &[anthropic(), openrouter()],
            false,
            false,
        )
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

        let restricted = restrict_llm(&mut llm, Some(&policy()));

        assert!(restricted);
        assert_eq!(ids(&llm.providers), vec!["anthropic"]);
        assert!(llm.active.is_none());
    }

    #[test]
    fn restrict_llm_changes_nothing_without_the_policy() {
        let mut llm = stored_llm();

        assert!(!restrict_llm(&mut llm, None));
        assert!(!restrict_llm(&mut llm, Some(&ManagedConfig::default())));

        assert_eq!(ids(&llm.providers), vec!["anthropic", "openrouter"]);
        assert!(llm.active.is_some());
    }

    #[test]
    fn restrict_user_config_restricts_the_stored_llm_of_every_project() {
        let project = |name: &str| crate::config::ProjectUserEntry {
            name: name.to_string(),
            dir: format!("/tmp/{name}"),
            claude: Some(crate::config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(stored_llm()),
            }),
            integrations: None,
            plugin_settings: None,
            policy: None,
            effort_pin: None,
            read_only: false,
        };
        let mut config = SpeedwaveUserConfig {
            projects: vec![project("a"), project("b")],
            ..Default::default()
        };

        restrict_user_config(&mut config, Some(&policy()));

        for entry in &config.projects {
            let llm = entry.claude.as_ref().unwrap().llm.as_ref().unwrap();
            assert_eq!(ids(&llm.providers), vec!["anthropic"]);
            assert!(llm.active.is_none());
        }
    }

    #[test]
    fn a_non_anthropic_provider_id_is_refused_only_under_the_policy() {
        for id in ["openrouter", "local", "ollama"] {
            assert_eq!(
                ensure_provider_allowed(Some(&policy()), id),
                Err(REFUSAL.to_string())
            );
            assert_eq!(ensure_provider_allowed(None, id), Ok(()));
        }
        assert_eq!(
            ensure_provider_allowed(Some(&policy()), "anthropic"),
            Ok(())
        );
    }

    #[test]
    fn an_update_selecting_or_adding_another_provider_is_refused_under_the_policy() {
        let managed = Some(&policy());
        let both = [anthropic(), openrouter()];
        let refused = Err(REFUSAL.to_string());

        assert_eq!(
            update_allowed(managed, None, Some(&both), Some(&active("openrouter"))),
            refused
        );
        assert_eq!(
            update_allowed(managed, None, None, Some(&active("openrouter"))),
            refused
        );
        assert_eq!(update_allowed(managed, Some("local"), None, None), refused);
        assert_eq!(update_allowed(managed, None, Some(&both), None), refused);
        assert_eq!(
            update_allowed(
                managed,
                None,
                Some(&[entry("openrouter", LlmProviderKind::AnthropicApiKey)]),
                None
            ),
            refused
        );
    }

    #[test]
    fn an_update_selecting_anthropic_is_allowed_under_the_policy() {
        assert_eq!(
            update_allowed(
                Some(&policy()),
                Some("anthropic"),
                Some(&[anthropic()]),
                Some(&active("anthropic"))
            ),
            Ok(())
        );
    }

    #[test]
    fn an_update_of_local_credentials_or_a_disabled_proxy_is_refused_under_the_policy() {
        for (credentials, proxy_off) in [(true, false), (false, true)] {
            assert_eq!(
                ensure_llm_update_allowed(
                    Some(&policy()),
                    None,
                    None,
                    None,
                    &[],
                    credentials,
                    proxy_off
                ),
                Err(REFUSAL.to_string())
            );
        }
    }

    #[test]
    fn every_update_is_allowed_without_the_policy() {
        assert_eq!(
            ensure_llm_update_allowed(
                None,
                Some("local"),
                Some(&[openrouter()]),
                Some(&active("openrouter")),
                &[],
                true,
                true
            ),
            Ok(())
        );
    }

    #[test]
    fn a_saved_provider_list_keeps_the_stored_non_anthropic_entries_under_the_policy() {
        let mut saved = vec![anthropic()];

        keep_stored_non_anthropic(&mut saved, &[anthropic(), openrouter()], Some(&policy()));

        assert_eq!(ids(&saved), vec!["anthropic", "openrouter"]);
    }

    #[test]
    fn a_saved_provider_list_is_left_alone_without_the_policy() {
        let mut saved = vec![anthropic()];

        keep_stored_non_anthropic(&mut saved, &[anthropic(), openrouter()], None);

        assert_eq!(ids(&saved), vec!["anthropic"]);
    }
}
