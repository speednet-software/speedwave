use super::applied_llm::{is_default, routed_model, Access, Container};
use super::llm::{self, ClaudeLlmEnv, LlmRoute};
use crate::config::{LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind};
use speedwave_llm_config::{is_valid_model, ConversationPair};

const AUTH_TOKEN_ENV: &str = "ANTHROPIC_AUTH_TOKEN";

const CALLER_HEADERS_ENV: &str = "ANTHROPIC_CUSTOM_HEADERS";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionEnv {
    set: Vec<(String, String)>,
    unset: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionProvider {
    pub(crate) entry: LlmProviderEntry,
    pub(crate) env: Option<SessionEnv>,
    pub(crate) flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SwitchRefusal {
    Unknown(String),
    NoDefault,
    ProxyOff,
    DefaultBypassesProxy(String),
    CustomHeaders(String),
    AnthropicRoute(String),
    InvalidModel(String),
    Unusable(String),
    NotApplied(String),
}

impl std::fmt::Display for SwitchRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(id) => write!(
                f,
                "the configuration '{id}' is not one Claude Code can start in this project"
            ),
            Self::NoDefault => f.write_str(
                "the project has no default configuration, so no session starts on a chosen one",
            ),
            Self::ProxyOff => f.write_str(
                "the LLM proxy is turned off for this project, so a session starts only on the default configuration and the model stored in it",
            ),
            Self::DefaultBypassesProxy(id) => write!(
                f,
                "the default configuration '{id}' sends custom headers and bypasses the LLM proxy, so a session starts only on it and the model stored in it"
            ),
            Self::CustomHeaders(id) => write!(
                f,
                "the configuration '{id}' sends custom headers and bypasses the LLM proxy, so a session starts on it only while it is the default configuration"
            ),
            Self::AnthropicRoute(id) => write!(
                f,
                "an Anthropic subscription and an Anthropic API key share one proxy route, which the project renders for its default configuration, so a session starts on '{id}' only while it is the default configuration"
            ),
            Self::InvalidModel(id) => write!(
                f,
                "the model stored in the configuration '{id}' is not a model id, so no session starts on it; choose another model in the configuration"
            ),
            Self::Unusable(reason) => f.write_str(reason),
            Self::NotApplied(id) => write!(
                f,
                "the running containers of this project cannot serve the configuration '{id}' until its pending changes are applied"
            ),
        }
    }
}

pub(crate) fn session_provider(
    settings: &LlmConfig,
    container: &Container,
    conversation: &ConversationPair,
) -> Result<SessionProvider, SwitchRefusal> {
    let entry = target_entry(settings, conversation)?;
    if !is_default(settings, &entry) {
        check_served(settings, container, &entry)?;
    }
    let env = match container.access_to(settings, &entry) {
        Access::ContainerEnvironment => Ok(None),
        Access::OwnEnvironment => own_environment(settings, container, &entry).map(Some),
        Access::AfterApply => Err(SwitchRefusal::NotApplied(entry.id.clone())),
    }?;
    Ok(SessionProvider {
        env,
        flags: crate::config::session_flags(Some(entry.kind)),
        entry,
    })
}

fn target_entry(
    settings: &LlmConfig,
    conversation: &ConversationPair,
) -> Result<LlmProviderEntry, SwitchRefusal> {
    let id = conversation.configuration_id();
    let entry = settings
        .providers
        .iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| SwitchRefusal::Unknown(id.to_string()))?;
    let other_model = conversation
        .model()
        .filter(|model| !entry.kind.is_anthropic() && entry.model.as_deref() != Some(*model));
    Ok(match other_model {
        Some(model) => LlmProviderEntry {
            model: Some(model.to_string()),
            context_tokens: conversation.context_tokens().filter(|window| *window > 0),
            ..entry.clone()
        },
        None => entry.clone(),
    })
}

fn check_served(
    settings: &LlmConfig,
    container: &Container,
    target: &LlmProviderEntry,
) -> Result<(), SwitchRefusal> {
    if !matches!(llm::llm_route(settings), Ok(LlmRoute::Proxy)) {
        Err(off_the_proxy(settings))
    } else if target.kind == LlmProviderKind::Local && target.has_custom_headers {
        Err(SwitchRefusal::CustomHeaders(target.id.clone()))
    } else if target.kind.is_anthropic() && !container.passes_anthropic(settings, target.kind) {
        Err(SwitchRefusal::AnthropicRoute(target.id.clone()))
    } else if routed_model(target).is_some_and(|model| !is_valid_model(&model)) {
        Err(SwitchRefusal::InvalidModel(target.id.clone()))
    } else {
        Ok(())
    }
}

fn off_the_proxy(settings: &LlmConfig) -> SwitchRefusal {
    match settings.active_provider() {
        None => SwitchRefusal::NoDefault,
        Some(_) if !settings.proxy_enabled.unwrap_or(true) => SwitchRefusal::ProxyOff,
        Some(default) => SwitchRefusal::DefaultBypassesProxy(default.id.clone()),
    }
}

fn own_environment(
    settings: &LlmConfig,
    container: &Container,
    target: &LlmProviderEntry,
) -> Result<SessionEnv, SwitchRefusal> {
    check_served(settings, container, target)?;
    let of_target = LlmConfig {
        active: Some(LlmActive {
            provider_id: target.id.clone(),
            model: target.model.clone(),
        }),
        providers: vec![target.clone()],
        ..settings.clone()
    };
    llm::proxy_llm_env(&of_target)
        .map(SessionEnv::replacing_the_applied)
        .map_err(|e| SwitchRefusal::Unusable(e.to_string()))
}

impl SessionProvider {
    pub(crate) fn exec_env(&self) -> Vec<String> {
        self.env
            .as_ref()
            .map(SessionEnv::exec_argv)
            .unwrap_or_default()
    }
}

impl SessionEnv {
    pub(crate) fn exec_argv(&self) -> Vec<String> {
        let mut argv: Vec<String> = self
            .set
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        argv.push("env".to_string());
        for key in &self.unset {
            argv.push("-u".to_string());
            argv.push(key.clone());
        }
        argv
    }

    fn replacing_the_applied(env: ClaudeLlmEnv) -> Self {
        let mut set: Vec<(String, String)> = env.plain.into_iter().collect();
        set.extend(
            env.auth_token
                .map(|token| (AUTH_TOKEN_ENV.to_string(), token)),
        );
        set.sort();
        let unset = llm::anthropic_login_unset_keys()
            .iter()
            .copied()
            .filter(|key| *key != CALLER_HEADERS_ENV)
            .chain([llm::ATTRIBUTION_HEADER_ENV])
            .filter(|key| set.iter().all(|(name, _)| name != key))
            .map(str::to_string)
            .collect();
        Self { set, unset }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::super::applied_llm::{AppliedLlm, Container, ProxyRoutes};
    use crate::config::{LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind};
    use speedwave_llm_config::{
        conversation_on, ConversationPair, DefaultPair, CLAUDE_CODE_HARNESS,
    };

    pub(crate) fn conversation(id: &str, model: Option<&str>) -> ConversationPair {
        conversation_on(DefaultPair {
            harness: CLAUDE_CODE_HARNESS.into(),
            model: model.map(Into::into),
            configuration_id: id.into(),
        })
    }

    pub(crate) fn entry(id: &str, kind: LlmProviderKind, model: Option<&str>) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.into(),
            kind,
            base_url: Some("http://host.docker.internal:11434".into()),
            model: model.map(Into::into),
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    pub(crate) fn running_as(settings: &LlmConfig) -> Container {
        let routes = ProxyRoutes {
            anthropic: Some(super::llm::anthropic_route_kind(settings)),
            configurations: settings
                .providers
                .iter()
                .filter(|entry| !entry.kind.is_anthropic())
                .map(|entry| entry.id.clone())
                .collect(),
        };
        Container::Recorded(AppliedLlm::rendered(settings, routes))
    }

    pub(crate) fn project(active: &str) -> LlmConfig {
        let mut window = entry("local", LlmProviderKind::Local, Some("qwen3"));
        window.context_tokens = Some(32_768);
        LlmConfig {
            schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
            providers: vec![
                entry("anthropic", LlmProviderKind::AnthropicOauth, None),
                entry("openrouter", LlmProviderKind::OpenRouter, Some("vendor/x")),
                window,
            ],
            active: Some(LlmActive {
                provider_id: active.into(),
                model: None,
            }),
            ..Default::default()
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::test_support::{conversation, entry, project, running_as};
    use super::*;
    use crate::defaults::DEFAULT_FLAGS;

    fn as_configured(
        settings: &LlmConfig,
        conversation: &ConversationPair,
    ) -> Result<SessionProvider, SwitchRefusal> {
        session_provider(settings, &Container::AsConfigured, conversation)
    }

    fn switch(applied: &LlmConfig, id: &str, model: Option<&str>) -> SessionProvider {
        as_configured(applied, &conversation(id, model)).unwrap()
    }

    fn own(provider: &SessionProvider) -> &SessionEnv {
        provider.env.as_ref().unwrap()
    }

    fn pairs(env: &SessionEnv) -> Vec<(&str, &str)> {
        env.set
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect()
    }

    fn pinned_anthropic_aliases() -> Vec<(String, String)> {
        let mut pins: Vec<(String, String)> = crate::defaults::anthropic_default_models_env()
            .into_iter()
            .collect();
        pins.sort();
        pins
    }

    #[test]
    fn the_applied_configuration_needs_no_session_environment() {
        let applied = project("anthropic");

        let same = switch(&applied, "anthropic", Some("opus"));

        assert_eq!(same.env, None);
        assert_eq!(same.entry.id, "anthropic");
        assert_eq!(same.flags, DEFAULT_FLAGS);
    }

    #[test]
    fn a_routed_configuration_starts_once_on_its_proxy_route_with_the_placeholder_token() {
        let applied = project("anthropic");

        let switch = switch(&applied, "openrouter", Some("vendor/x"));

        assert_eq!(
            pairs(own(&switch)),
            [
                ("ANTHROPIC_AUTH_TOKEN", "sk-no-key-required"),
                ("ANTHROPIC_BASE_URL", "http://proxy:4000"),
                ("ANTHROPIC_CUSTOM_MODEL_OPTION", "openrouter/vendor/x"),
                (
                    "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION",
                    "Served via Speedwave LLM proxy (openrouter)"
                ),
                (
                    "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
                    "vendor/x (openrouter)"
                ),
                ("ANTHROPIC_DEFAULT_FABLE_MODEL", "openrouter/vendor/x"),
                ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "openrouter/vendor/x"),
                ("ANTHROPIC_DEFAULT_OPUS_MODEL", "openrouter/vendor/x"),
                ("ANTHROPIC_DEFAULT_SONNET_MODEL", "openrouter/vendor/x"),
                ("ANTHROPIC_MODEL", "openrouter/vendor/x"),
                ("CLAUDE_CODE_ATTRIBUTION_HEADER", "0"),
                ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
                ("CLAUDE_CODE_DISABLE_UNKNOWN_MODEL_WINDOW_ENFORCEMENT", "1"),
            ]
        );
        assert_eq!(
            own(&switch).unset,
            [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_DEFAULT_MODEL",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS"
            ]
        );
        assert_eq!(switch.entry.kind, LlmProviderKind::OpenRouter);
        assert_eq!(switch.flags, DEFAULT_FLAGS);
    }

    #[test]
    fn a_local_server_starts_once_with_its_window_and_the_local_flags() {
        let applied = project("anthropic");

        let switch = switch(&applied, "local", Some("qwen3"));

        let set = pairs(own(&switch));
        assert!(set.contains(&("ANTHROPIC_MODEL", "local/qwen3")), "{set:?}");
        assert!(
            set.contains(&("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "32768")),
            "{set:?}"
        );
        assert_eq!(
            own(&switch).unset,
            [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_DEFAULT_MODEL",
                "CLAUDE_CODE_DISABLE_UNKNOWN_MODEL_WINDOW_ENFORCEMENT"
            ]
        );
        assert_eq!(switch.flags.len(), DEFAULT_FLAGS.len() + 3);
        assert_eq!(
            switch.flags[DEFAULT_FLAGS.len()],
            "--exclude-dynamic-system-prompt-sections"
        );
    }

    #[test]
    fn the_subscription_starts_once_without_the_token_and_the_model_of_a_routed_default() {
        let applied = project("openrouter");

        let switch = switch(&applied, "anthropic", Some("opus"));

        let mut expected = pinned_anthropic_aliases();
        expected.push(("ANTHROPIC_BASE_URL".into(), "http://proxy:4000".into()));
        expected.push(("CLAUDE_CODE_ATTRIBUTION_HEADER".into(), "0".into()));
        expected.sort();
        assert_eq!(own(&switch).set, expected);
        for key in [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
            "ANTHROPIC_CUSTOM_MODEL_OPTION",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
            "CLAUDE_CODE_DISABLE_UNKNOWN_MODEL_WINDOW_ENFORCEMENT",
        ] {
            assert!(
                own(&switch).unset.iter().any(|unset| unset == key),
                "{key} stays set: {:?}",
                own(&switch).unset
            );
        }
        assert_eq!(switch.flags, DEFAULT_FLAGS);
    }

    fn env_value<'a>(env: &'a SessionEnv, name: &str) -> Option<&'a str> {
        env.set
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn another_model_of_a_routed_configuration_gets_its_own_environment_default_or_not() {
        for active in ["local", "anthropic"] {
            let switch = switch(&project(active), "local", Some("discovered"));

            assert_eq!(
                env_value(own(&switch), "ANTHROPIC_MODEL"),
                Some("local/discovered"),
                "{active}"
            );
            assert_eq!(switch.entry.model.as_deref(), Some("discovered"));
            assert_eq!(
                env_value(own(&switch), "CLAUDE_CODE_MAX_CONTEXT_TOKENS"),
                None,
                "{active}: the window of the stored model"
            );
        }
    }

    #[test]
    fn the_window_of_a_conversation_belongs_to_the_model_the_configuration_does_not_store() {
        let with_window =
            |model: &str| conversation("local", None).with_model(Some(model.into()), Some(8_192));
        let window = |model| {
            let switch = as_configured(&project("anthropic"), &with_window(model)).unwrap();
            env_value(own(&switch), "CLAUDE_CODE_MAX_CONTEXT_TOKENS").map(str::to_string)
        };

        assert_eq!(window("discovered").as_deref(), Some("8192"));
        assert_eq!(window("qwen3").as_deref(), Some("32768"));
    }

    fn unrecorded(routed_model: Option<&str>) -> Container {
        Container::Unrecorded {
            routed_model: routed_model.map(str::to_string),
        }
    }

    #[test]
    fn without_a_record_a_session_compares_its_model_with_the_rendered_one() {
        let on_openrouter = project("openrouter");
        let on_anthropic = project("anthropic");
        let served = |settings: &LlmConfig, id: &str, rendered| {
            session_provider(settings, &unrecorded(rendered), &conversation(id, None)).unwrap()
        };

        assert_eq!(
            served(&on_openrouter, "openrouter", Some("openrouter/vendor/x")).env,
            None
        );
        for rendered in [None, Some("local/qwen3")] {
            assert_eq!(
                env_value(
                    own(&served(&on_openrouter, "openrouter", rendered)),
                    "ANTHROPIC_MODEL"
                ),
                Some("openrouter/vendor/x")
            );
        }
        assert_eq!(served(&on_anthropic, "anthropic", None).env, None);
        assert!(served(&on_anthropic, "anthropic", Some("local/qwen3"))
            .env
            .is_some());
    }

    #[test]
    fn without_a_record_a_default_the_exec_cannot_bridge_keeps_the_container_environment() {
        let mut proxy_off = project("local");
        proxy_off.proxy_enabled = Some(false);
        let on_key = with_a_key("anthropic-key");

        for (settings, id) in [(proxy_off, "local"), (on_key, "anthropic-key")] {
            let served = session_provider(
                &settings,
                &unrecorded(Some("other/model")),
                &conversation(id, None),
            );

            assert_eq!(served.unwrap().env, None, "{id}");
        }
    }

    fn with_a_key(active: &str) -> LlmConfig {
        let mut settings = project(active);
        settings.providers.push(entry(
            "anthropic-key",
            LlmProviderKind::AnthropicApiKey,
            None,
        ));
        settings
    }

    fn started(
        settings: &LlmConfig,
        container: &Container,
        id: &str,
    ) -> Result<SessionProvider, SwitchRefusal> {
        session_provider(settings, container, &conversation(id, None))
    }

    #[test]
    fn a_default_the_containers_were_started_with_runs_in_their_environment() {
        for active in ["anthropic", "openrouter", "local", "anthropic-key"] {
            let settings = with_a_key(active);

            let served = started(&settings, &running_as(&settings), active).unwrap();

            assert_eq!(served.env, None, "{active}");
        }
    }

    #[test]
    fn a_default_moved_from_a_routed_configuration_to_the_subscription_runs_on_it_before_an_apply()
    {
        let running = running_as(&project("openrouter"));

        let served = started(&project("anthropic"), &running, "anthropic").unwrap();

        let env = own(&served);
        assert_eq!(env_value(env, "ANTHROPIC_MODEL"), None);
        for cleared in ["ANTHROPIC_MODEL", "ANTHROPIC_AUTH_TOKEN"] {
            assert!(env.unset.iter().any(|key| key == cleared), "{cleared}");
        }
    }

    #[test]
    fn a_default_the_exec_cannot_bridge_to_asks_for_the_apply() {
        for (running, moved_to) in [
            ("openrouter", "anthropic-key"),
            ("anthropic", "anthropic-key"),
            ("anthropic-key", "anthropic"),
        ] {
            let container = running_as(&with_a_key(running));

            let refusal = started(&with_a_key(moved_to), &container, moved_to).unwrap_err();

            assert_eq!(refusal, SwitchRefusal::NotApplied(moved_to.into()));
            assert!(refusal.to_string().contains("changes are applied"));
        }
    }

    #[test]
    fn a_conversation_on_the_subscription_goes_on_until_a_new_key_default_is_applied() {
        let settings = with_a_key("anthropic-key");

        let before = started(
            &settings,
            &running_as(&with_a_key("anthropic")),
            "anthropic",
        );
        let after = started(&settings, &running_as(&settings), "anthropic");

        assert!(own(&before.unwrap())
            .unset
            .iter()
            .any(|key| key == "ANTHROPIC_API_KEY"));
        assert_eq!(
            after.unwrap_err(),
            SwitchRefusal::AnthropicRoute("anthropic".into())
        );
    }

    #[test]
    fn a_conversation_goes_on_in_its_own_environment_after_the_default_moved_away() {
        let running = running_as(&project("openrouter"));

        let served = started(&project("anthropic"), &running, "openrouter").unwrap();

        assert_eq!(
            env_value(own(&served), "ANTHROPIC_MODEL"),
            Some("openrouter/vendor/x")
        );
    }

    #[test]
    fn a_configuration_the_running_proxy_has_no_route_for_asks_for_the_apply() {
        let mut before = project("anthropic");
        before.providers.retain(|entry| entry.id != "openrouter");

        let refusal =
            started(&project("anthropic"), &running_as(&before), "openrouter").unwrap_err();

        assert_eq!(refusal, SwitchRefusal::NotApplied("openrouter".into()));
    }

    #[test]
    fn a_changed_model_or_window_of_the_default_reaches_the_next_session() {
        let mut settings = project("local");
        settings.providers[2].model = Some("qwen4".into());
        settings.providers[2].context_tokens = Some(65_536);

        let served = started(&settings, &running_as(&project("local")), "local").unwrap();

        let env = own(&served);
        assert_eq!(env_value(env, "ANTHROPIC_MODEL"), Some("local/qwen4"));
        assert_eq!(
            env_value(env, "CLAUDE_CODE_MAX_CONTEXT_TOKENS"),
            Some("65536")
        );
    }

    #[test]
    fn a_project_moved_on_or_off_the_proxy_asks_for_the_apply() {
        let proxied = project("local");
        let mut direct = project("local");
        direct.providers[2].has_custom_headers = true;

        for (settings, running) in [(&direct, &proxied), (&proxied, &direct)] {
            assert_eq!(
                started(settings, &running_as(running), "local").unwrap_err(),
                SwitchRefusal::NotApplied("local".into())
            );
        }
        assert_eq!(
            started(&direct, &running_as(&direct), "local").unwrap().env,
            None
        );
    }

    #[test]
    fn the_caller_header_of_the_proxy_is_never_cleared_or_replaced() {
        for (applied, target) in [("anthropic", "openrouter"), ("openrouter", "anthropic")] {
            let served = switch(&project(applied), target, None);
            let env = own(&served);

            assert!(env.unset.iter().all(|key| key != CALLER_HEADERS_ENV));
            assert!(env.set.iter().all(|(key, _)| key != CALLER_HEADERS_ENV));
        }
    }

    #[test]
    fn the_exec_arguments_set_the_values_then_clear_the_rest_through_env() {
        let env = SessionEnv {
            set: vec![("A".into(), "one two".into()), ("B".into(), "2".into())],
            unset: vec!["C".into(), "D".into()],
        };

        assert_eq!(
            env.exec_argv(),
            ["A=one two", "B=2", "env", "-u", "C", "-u", "D"]
        );
    }

    #[test]
    fn an_anthropic_api_key_and_a_subscription_do_not_swap_for_one_session() {
        let mut both = project("anthropic");
        both.providers.push(entry(
            "anthropic-key",
            LlmProviderKind::AnthropicApiKey,
            None,
        ));
        let mut on_key = both.clone();
        on_key.active = Some(LlmActive {
            provider_id: "anthropic-key".into(),
            model: None,
        });
        let mut routed = both.clone();
        routed.active = Some(LlmActive {
            provider_id: "openrouter".into(),
            model: None,
        });

        let key_on_subscription =
            as_configured(&both, &conversation("anthropic-key", None)).unwrap_err();
        let subscription_on_key =
            as_configured(&on_key, &conversation("anthropic", None)).unwrap_err();
        let key_on_routed =
            as_configured(&routed, &conversation("anthropic-key", None)).unwrap_err();

        assert_eq!(
            key_on_subscription,
            SwitchRefusal::AnthropicRoute("anthropic-key".into())
        );
        assert_eq!(
            subscription_on_key,
            SwitchRefusal::AnthropicRoute("anthropic".into())
        );
        assert_eq!(
            key_on_routed,
            SwitchRefusal::AnthropicRoute("anthropic-key".into())
        );
        assert!(key_on_routed
            .to_string()
            .contains("only while it is the default configuration"));
        assert!(as_configured(&on_key, &conversation("openrouter", None))
            .unwrap()
            .env
            .is_some());
    }

    #[test]
    fn a_stack_or_a_configuration_off_the_proxy_serves_only_the_default() {
        let mut proxy_off = project("anthropic");
        proxy_off.proxy_enabled = Some(false);
        let mut direct_default = project("local");
        direct_default.providers[2].has_custom_headers = true;
        let mut direct_target = project("anthropic");
        direct_target.providers[2].has_custom_headers = true;
        let mut no_default = project("anthropic");
        no_default.active = None;

        assert_eq!(
            as_configured(&proxy_off, &conversation("openrouter", None)).unwrap_err(),
            SwitchRefusal::ProxyOff
        );
        assert_eq!(
            as_configured(&direct_default, &conversation("anthropic", None)).unwrap_err(),
            SwitchRefusal::DefaultBypassesProxy("local".into())
        );
        assert_eq!(
            as_configured(&direct_target, &conversation("local", None)).unwrap_err(),
            SwitchRefusal::CustomHeaders("local".into())
        );
        assert_eq!(
            as_configured(&no_default, &conversation("openrouter", None)).unwrap_err(),
            SwitchRefusal::NoDefault
        );
    }

    #[test]
    fn each_refusal_off_the_proxy_says_what_keeps_the_session_on_the_default() {
        assert_eq!(
            SwitchRefusal::ProxyOff.to_string(),
            "the LLM proxy is turned off for this project, so a session starts only on the default configuration and the model stored in it"
        );
        assert_eq!(
            SwitchRefusal::DefaultBypassesProxy("local".into()).to_string(),
            "the default configuration 'local' sends custom headers and bypasses the LLM proxy, so a session starts only on it and the model stored in it"
        );
        assert_eq!(
            SwitchRefusal::NoDefault.to_string(),
            "the project has no default configuration, so no session starts on a chosen one"
        );
    }

    #[test]
    fn a_stored_model_that_is_no_model_id_never_reaches_the_arguments_of_a_session() {
        let mut applied = project("anthropic");
        applied.providers[1].model = Some("vendor/$(id)".into());

        let refusal = as_configured(&applied, &conversation("openrouter", None)).unwrap_err();

        assert_eq!(refusal, SwitchRefusal::InvalidModel("openrouter".into()));
        assert!(!refusal.to_string().contains("$("), "{refusal}");
    }

    #[test]
    fn an_unknown_configuration_or_one_without_a_model_is_refused() {
        let mut applied = project("anthropic");
        applied.providers[1].model = None;

        let unknown = as_configured(&applied, &conversation("nothing", None)).unwrap_err();
        let without_model = as_configured(&applied, &conversation("openrouter", None)).unwrap_err();

        assert_eq!(unknown, SwitchRefusal::Unknown("nothing".into()));
        assert!(
            matches!(&without_model, SwitchRefusal::Unusable(reason) if reason.contains("requires a model name")),
            "{without_model:?}"
        );
    }

    struct DefaultLaunch {
        env: Vec<(String, String)>,
        flags: Vec<String>,
    }

    fn default_launch_of_a_stored_file(text: &str) -> DefaultLaunch {
        let dir = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(dir.path(), "acme", project.path().to_str().unwrap())
            .unwrap();
        let path = dir.path().join("projects/acme/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let resolved = crate::config::resolve_project_config_in(dir.path(), "acme")
            .unwrap()
            .0;
        let default = resolved.llm.active_provider().unwrap().id.clone();
        assert!(as_configured(&resolved.llm, &conversation(&default, None))
            .unwrap()
            .env
            .is_none());
        let container = llm::claude_llm_env_in(dir.path(), &resolved.llm, "acme").unwrap();
        DefaultLaunch {
            env: SessionEnv::replacing_the_applied(container).set,
            flags: resolved.flags,
        }
    }

    fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        pairs.sort();
        pairs
    }

    fn anthropic_launch(attribution_off: bool) -> Vec<(String, String)> {
        let mut expected = pinned_anthropic_aliases();
        expected.push(("ANTHROPIC_BASE_URL".into(), "http://proxy:4000".into()));
        if attribution_off {
            expected.push(("CLAUDE_CODE_ATTRIBUTION_HEADER".into(), "0".into()));
        }
        expected.sort();
        expected
    }

    fn routed_launch(id: &str, model: &str, window: (&str, &str)) -> Vec<(String, String)> {
        let routed = format!("{id}/{model}");
        let name = format!("{model} ({id})");
        let description = format!("Served via Speedwave LLM proxy ({id})");
        owned(&[
            ("ANTHROPIC_AUTH_TOKEN", "sk-no-key-required"),
            ("ANTHROPIC_BASE_URL", "http://proxy:4000"),
            ("ANTHROPIC_CUSTOM_MODEL_OPTION", &routed),
            ("ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION", &description),
            ("ANTHROPIC_CUSTOM_MODEL_OPTION_NAME", &name),
            ("ANTHROPIC_DEFAULT_FABLE_MODEL", &routed),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", &routed),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", &routed),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", &routed),
            ("ANTHROPIC_MODEL", &routed),
            ("CLAUDE_CODE_ATTRIBUTION_HEADER", "0"),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
            window,
        ])
    }

    fn local_flags() -> Vec<String> {
        DEFAULT_FLAGS
            .iter()
            .copied()
            .chain([
                "--exclude-dynamic-system-prompt-sections",
                "--append-system-prompt",
                crate::prompts::local_llm_skills_nudge(),
            ])
            .map(str::to_string)
            .collect()
    }

    const UNKNOWN_WINDOW: (&str, &str) =
        ("CLAUDE_CODE_DISABLE_UNKNOWN_MODEL_WINDOW_ENFORCEMENT", "1");

    #[test]
    fn a_stored_provider_list_of_each_kind_launches_its_default_as_before_the_configurations() {
        let stored = |kind: &str, fields: &str| {
            format!(
                r#"{{"claude":{{"llm":{{"schema_version":3,"providers":[{{"id":"one","kind":"{kind}"{fields}}}],"active":{{"provider_id":"one"}}}}}}}}"#
            )
        };

        let subscription = default_launch_of_a_stored_file(&stored("anthropic_oauth", ""));
        let api_key = default_launch_of_a_stored_file(&stored("anthropic_api_key", ""));
        let local = default_launch_of_a_stored_file(&stored(
            "local",
            r#","base_url":"http://host.docker.internal:11434","model":"qwen3","context_tokens":32768"#,
        ));
        let open_router =
            default_launch_of_a_stored_file(&stored("open_router", r#","model":"vendor/x""#));

        assert_eq!(subscription.env, anthropic_launch(true));
        assert_eq!(subscription.flags, DEFAULT_FLAGS);
        assert_eq!(api_key.env, anthropic_launch(false));
        assert_eq!(api_key.flags, DEFAULT_FLAGS);
        assert_eq!(
            local.env,
            routed_launch("one", "qwen3", ("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "32768"))
        );
        assert_eq!(local.flags, local_flags());
        assert_eq!(
            open_router.env,
            routed_launch("one", "vendor/x", UNKNOWN_WINDOW)
        );
        assert_eq!(open_router.flags, DEFAULT_FLAGS);
    }

    #[test]
    fn a_stored_flat_provider_of_each_legacy_name_launches_its_default_as_before() {
        let flat = |provider: &str| {
            format!(r#"{{"claude":{{"llm":{{"provider":"{provider}","model":"qwen3"}}}}}}"#)
        };

        for provider in crate::config::LOCAL_PROVIDERS {
            let launch = default_launch_of_a_stored_file(&flat(provider));

            assert_eq!(
                launch.env,
                routed_launch("local", "qwen3", UNKNOWN_WINDOW),
                "{provider}"
            );
            assert_eq!(launch.flags, local_flags(), "{provider}");
        }
        let anthropic =
            default_launch_of_a_stored_file(r#"{"claude":{"llm":{"provider":"anthropic"}}}"#);
        assert_eq!(anthropic.env, anthropic_launch(true));
        assert_eq!(anthropic.flags, DEFAULT_FLAGS);
    }
}
