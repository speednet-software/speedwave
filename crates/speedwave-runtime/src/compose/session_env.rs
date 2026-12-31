use super::llm::{self, ClaudeLlmEnv, LlmRoute};
use crate::config::{LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind};
use crate::model_id::wire_model_id;
use speedwave_llm_config::{is_valid_model, ConversationPair};

const AUTH_TOKEN_ENV: &str = "ANTHROPIC_AUTH_TOKEN";

const CALLER_HEADERS_ENV: &str = "ANTHROPIC_CUSTOM_HEADERS";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionEnv {
    set: Vec<(String, String)>,
    unset: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionSwitch {
    pub(crate) entry: LlmProviderEntry,
    pub(crate) env: SessionEnv,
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
        }
    }
}

pub(crate) fn session_switch(
    applied: &LlmConfig,
    conversation: &ConversationPair,
) -> Result<Option<SessionSwitch>, SwitchRefusal> {
    let target = target_entry(applied, conversation)?;
    if serves(applied, &target) {
        Ok(None)
    } else {
        switch_to(applied, target).map(Some)
    }
}

pub(crate) fn switch_from_stale_container(
    applied: &LlmConfig,
    conversation: &ConversationPair,
    rendered_model: Option<&str>,
) -> Option<SessionSwitch> {
    target_entry(applied, conversation)
        .ok()
        .filter(|target| target.kind != LlmProviderKind::AnthropicApiKey)
        .filter(|target| routed_model(target).as_deref() != rendered_model)
        .and_then(|target| switch_to(applied, target).ok())
}

fn target_entry(
    applied: &LlmConfig,
    conversation: &ConversationPair,
) -> Result<LlmProviderEntry, SwitchRefusal> {
    let id = &conversation.pair.configuration_id;
    let entry = applied
        .providers
        .iter()
        .find(|entry| &entry.id == id)
        .ok_or_else(|| SwitchRefusal::Unknown(id.clone()))?;
    let other_model = conversation
        .pair
        .model
        .clone()
        .filter(|model| !entry.kind.is_anthropic() && entry.model.as_ref() != Some(model));
    Ok(match other_model {
        Some(model) => LlmProviderEntry {
            model: Some(model),
            context_tokens: conversation.context_tokens.filter(|window| *window > 0),
            ..entry.clone()
        },
        None => entry.clone(),
    })
}

fn serves(applied: &LlmConfig, target: &LlmProviderEntry) -> bool {
    applied
        .active_provider()
        .is_some_and(|entry| entry.id == target.id && entry.model == target.model)
}

fn routed_model(target: &LlmProviderEntry) -> Option<String> {
    target
        .model
        .as_deref()
        .filter(|_| !target.kind.is_anthropic())
        .map(|model| wire_model_id(target.kind, &target.id, model))
}

fn switch_to(
    applied: &LlmConfig,
    target: LlmProviderEntry,
) -> Result<SessionSwitch, SwitchRefusal> {
    if let Some(refusal) = refusal_of(applied, &target) {
        return Err(refusal);
    }
    let switched = LlmConfig {
        active: Some(LlmActive {
            provider_id: target.id.clone(),
            model: target.model.clone(),
        }),
        providers: vec![target.clone()],
        ..applied.clone()
    };
    let env = llm::proxy_llm_env(&switched).map_err(|e| SwitchRefusal::Unusable(e.to_string()))?;
    Ok(SessionSwitch {
        env: SessionEnv::replacing_the_applied(env),
        flags: crate::config::session_flags(Some(target.kind)),
        entry: target,
    })
}

fn refusal_of(applied: &LlmConfig, target: &LlmProviderEntry) -> Option<SwitchRefusal> {
    if !matches!(llm::llm_route(applied), Ok(LlmRoute::Proxy)) {
        Some(off_the_proxy(applied))
    } else if target.kind == LlmProviderKind::Local && target.has_custom_headers {
        Some(SwitchRefusal::CustomHeaders(target.id.clone()))
    } else if target.kind.is_anthropic() && target.kind != llm::anthropic_route_kind(applied) {
        Some(SwitchRefusal::AnthropicRoute(target.id.clone()))
    } else if routed_model(target).is_some_and(|model| !is_valid_model(&model)) {
        Some(SwitchRefusal::InvalidModel(target.id.clone()))
    } else {
        None
    }
}

fn off_the_proxy(applied: &LlmConfig) -> SwitchRefusal {
    match applied.active_provider() {
        None => SwitchRefusal::NoDefault,
        Some(_) if !applied.proxy_enabled.unwrap_or(true) => SwitchRefusal::ProxyOff,
        Some(default) => SwitchRefusal::DefaultBypassesProxy(default.id.clone()),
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
    use crate::config::{LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind};
    use speedwave_llm_config::{ConversationPair, DefaultPair, CLAUDE_CODE_HARNESS};

    pub(crate) fn conversation(id: &str, model: Option<&str>) -> ConversationPair {
        ConversationPair::from(DefaultPair {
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
    use super::test_support::{conversation, entry, project};
    use super::*;
    use crate::defaults::DEFAULT_FLAGS;

    fn switch(applied: &LlmConfig, id: &str, model: Option<&str>) -> SessionSwitch {
        session_switch(applied, &conversation(id, model))
            .unwrap()
            .unwrap()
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

        let same = session_switch(&applied, &conversation("anthropic", Some("opus"))).unwrap();

        assert!(same.is_none());
    }

    #[test]
    fn a_routed_configuration_starts_once_on_its_proxy_route_with_the_placeholder_token() {
        let applied = project("anthropic");

        let switch = switch(&applied, "openrouter", Some("vendor/x"));

        assert_eq!(
            pairs(&switch.env),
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
            switch.env.unset,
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

        let set = pairs(&switch.env);
        assert!(set.contains(&("ANTHROPIC_MODEL", "local/qwen3")), "{set:?}");
        assert!(
            set.contains(&("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "32768")),
            "{set:?}"
        );
        assert_eq!(
            switch.env.unset,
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
        assert_eq!(switch.env.set, expected);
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
                switch.env.unset.iter().any(|unset| unset == key),
                "{key} stays set: {:?}",
                switch.env.unset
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
                env_value(&switch.env, "ANTHROPIC_MODEL"),
                Some("local/discovered"),
                "{active}"
            );
            assert_eq!(switch.entry.model.as_deref(), Some("discovered"));
            assert_eq!(
                env_value(&switch.env, "CLAUDE_CODE_MAX_CONTEXT_TOKENS"),
                None,
                "{active}: the window of the stored model"
            );
        }
    }

    #[test]
    fn the_window_of_a_conversation_belongs_to_the_model_the_configuration_does_not_store() {
        let with_window = |model| ConversationPair {
            context_tokens: Some(8_192),
            ..conversation("local", Some(model))
        };
        let window = |model| {
            let switch = session_switch(&project("anthropic"), &with_window(model))
                .unwrap()
                .unwrap();
            env_value(&switch.env, "CLAUDE_CODE_MAX_CONTEXT_TOKENS").map(str::to_string)
        };

        assert_eq!(window("discovered").as_deref(), Some("8192"));
        assert_eq!(window("qwen3").as_deref(), Some("32768"));
    }

    #[test]
    fn a_container_that_still_runs_another_configuration_leaves_the_session_its_own_environment() {
        let on_openrouter = project("openrouter");
        let stored = conversation("openrouter", Some("vendor/x"));
        let stale = |rendered| switch_from_stale_container(&on_openrouter, &stored, rendered);

        assert!(stale(Some("openrouter/vendor/x")).is_none());
        for rendered in [None, Some("local/qwen3")] {
            let switch = stale(rendered).unwrap();
            assert_eq!(
                env_value(&switch.env, "ANTHROPIC_MODEL"),
                Some("openrouter/vendor/x")
            );
        }
        let subscription = conversation("anthropic", None);
        let on_anthropic = project("anthropic");
        assert!(switch_from_stale_container(&on_anthropic, &subscription, None).is_none());
        assert!(
            switch_from_stale_container(&on_anthropic, &subscription, Some("local/qwen3"))
                .is_some()
        );
    }

    #[test]
    fn a_stale_container_keeps_a_session_the_proxy_does_not_serve() {
        let mut proxy_off = project("local");
        proxy_off.proxy_enabled = Some(false);
        let mut on_key = project("anthropic");
        on_key.providers[0].kind = LlmProviderKind::AnthropicApiKey;

        assert!(
            switch_from_stale_container(&proxy_off, &conversation("local", None), None).is_none()
        );
        assert!(switch_from_stale_container(
            &on_key,
            &conversation("anthropic", None),
            Some("local/qwen3")
        )
        .is_none());
    }

    #[test]
    fn the_caller_header_of_the_proxy_is_never_cleared_or_replaced() {
        for (applied, target) in [("anthropic", "openrouter"), ("openrouter", "anthropic")] {
            let env = switch(&project(applied), target, None).env;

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
            session_switch(&both, &conversation("anthropic-key", None)).unwrap_err();
        let subscription_on_key =
            session_switch(&on_key, &conversation("anthropic", None)).unwrap_err();
        let key_on_routed =
            session_switch(&routed, &conversation("anthropic-key", None)).unwrap_err();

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
        assert!(session_switch(&on_key, &conversation("openrouter", None))
            .unwrap()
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
            session_switch(&proxy_off, &conversation("openrouter", None)).unwrap_err(),
            SwitchRefusal::ProxyOff
        );
        assert_eq!(
            session_switch(&direct_default, &conversation("anthropic", None)).unwrap_err(),
            SwitchRefusal::DefaultBypassesProxy("local".into())
        );
        assert_eq!(
            session_switch(&direct_target, &conversation("local", None)).unwrap_err(),
            SwitchRefusal::CustomHeaders("local".into())
        );
        assert_eq!(
            session_switch(&no_default, &conversation("openrouter", None)).unwrap_err(),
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

        let refusal = session_switch(&applied, &conversation("openrouter", None)).unwrap_err();

        assert_eq!(refusal, SwitchRefusal::InvalidModel("openrouter".into()));
        assert!(!refusal.to_string().contains("$("), "{refusal}");
    }

    #[test]
    fn an_unknown_configuration_or_one_without_a_model_is_refused() {
        let mut applied = project("anthropic");
        applied.providers[1].model = None;

        let unknown = session_switch(&applied, &conversation("nothing", None)).unwrap_err();
        let without_model =
            session_switch(&applied, &conversation("openrouter", None)).unwrap_err();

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
        assert!(session_switch(&resolved.llm, &conversation(&default, None))
            .unwrap()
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
