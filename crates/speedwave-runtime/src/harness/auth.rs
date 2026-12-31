use speedwave_llm_config::AccessClass;

use super::HarnessPlugin;

use crate::compose::SessionSwitch;

use crate::config::{self, LlmProviderKind};

use crate::runtime::LockedRuntime;

use crate::settings::ProjectSettings;

pub(crate) fn check_signed_in(
    plugin: &HarnessPlugin,
    runtime: &LockedRuntime,
    project: &str,
    switch: Option<&SessionSwitch>,
    ensure_healthy: impl FnOnce(&LockedRuntime, &str) -> anyhow::Result<()>,
) -> anyhow::Result<bool> {
    let needs_login = match switch {
        Some(switch) => signs_in_to(plugin) && switch.entry.kind == LlmProviderKind::AnthropicOauth,
        None => project_needs_login(plugin, project)?,
    };
    let mut signed_in = true;
    if needs_login {
        let container = crate::runtime::project_claude_container_name(project);
        let session_env = switch
            .map(|switch| switch.env.exec_argv())
            .unwrap_or_default();
        ensure_healthy(runtime, &container)?;
        signed_in = probe(plugin, runtime, &container, &session_env)?;
    } else {
        log::info!("the provider of the session needs no harness login, skipping the probe");
    }
    Ok(signed_in)
}

/// Asks the harness in `container` whether it is signed in.
pub fn probe_signed_in(
    plugin: &HarnessPlugin,
    runtime: &LockedRuntime,
    container: &str,
) -> anyhow::Result<bool> {
    probe(plugin, runtime, container, &[])
}

fn probe(
    plugin: &HarnessPlugin,
    runtime: &LockedRuntime,
    container: &str,
    session_env: &[String],
) -> anyhow::Result<bool> {
    log::info!("checking the harness sign-in in container {container}");
    let argv = probe_argv(plugin, session_env);
    let argv_refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut cmd = runtime.container_exec_piped(container, &argv_refs)?;
    let output = crate::binary::run_with_timeout_capture(
        &mut cmd,
        crate::consts::CONTAINER_EXEC_PROBE_TIMEOUT,
    )?;
    log::info!("sign-in probe in {container} exited with {}", output.status);
    Ok(output.status.success())
}

fn project_needs_login(plugin: &HarnessPlugin, project: &str) -> anyhow::Result<bool> {
    let mut settings = crate::settings::load_user(project).unwrap_or_else(|e| {
        log::warn!("failed to load the project settings, defaulting to the subscription path: {e}");
        ProjectSettings::default()
    });
    let limits = crate::settings::limits()?;
    crate::llm_policy::restrict_settings(&mut settings, &limits);
    Ok(needs_login(plugin, &settings))
}

/// True when the active provider of the project is signed in to inside `plugin`'s harness.
pub fn needs_login(plugin: &HarnessPlugin, settings: &ProjectSettings) -> bool {
    signs_in_to(plugin) && active_provider_is_subscription(settings)
}

fn signs_in_to(plugin: &HarnessPlugin) -> bool {
    plugin
        .manifest()
        .model_access
        .contains(&AccessClass::ProducerSubscription)
}

fn probe_argv(plugin: &HarnessPlugin, session_env: &[String]) -> Vec<String> {
    let probe = &plugin.manifest().auth_probe;
    let offline = crate::consts::CLAUDE_OFFLINE_HTTPS_PROXY;
    let mut argv = vec![crate::consts::SPEEDWAVE_EXEC_WRAPPER.to_string()];
    argv.extend(
        probe
            .env
            .iter()
            .map(|(name, value)| format!("{name}={value}")),
    );
    argv.extend([
        format!("https_proxy={offline}"),
        format!("HTTPS_PROXY={offline}"),
        "no_proxy=".to_string(),
        "NO_PROXY=".to_string(),
    ]);
    argv.extend(session_env.iter().cloned());
    argv.extend(probe.command.iter().cloned());
    argv
}

fn active_provider_is_subscription(settings: &ProjectSettings) -> bool {
    let llm = settings.llm_view();
    match llm.as_ref() {
        Some(llm) if !llm.providers.is_empty() => llm
            .active_provider()
            .is_some_and(|entry| entry.kind == LlmProviderKind::AnthropicOauth),
        Some(llm) if llm.schema_version.is_some() => false,
        _ => {
            let provider = llm.as_ref().and_then(|l| l.provider.as_deref());
            provider.is_some() && !config::is_local_provider(provider)
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;
    use crate::config::{ClaudeOverrides, LlmActive, LlmConfig, LlmProviderEntry};
    use crate::harness::claude_code;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;

    fn with_legacy_provider(provider: Option<&str>) -> ProjectSettings {
        ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(LlmConfig {
                    provider: provider.map(str::to_string),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        }
    }

    fn with_active_kind(kind: LlmProviderKind, active_id: &str) -> ProjectSettings {
        ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(LlmConfig {
                    schema_version: Some(config::LLM_SCHEMA_VERSION),
                    providers: vec![LlmProviderEntry {
                        id: "p1".to_string(),
                        kind,
                        base_url: None,
                        model: None,
                        has_api_key: false,
                        context_tokens: None,
                        has_custom_headers: false,
                    }],
                    active: Some(LlmActive {
                        provider_id: active_id.to_string(),
                        model: None,
                    }),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn only_the_subscription_kind_needs_a_login() {
        for (kind, expected) in [
            (LlmProviderKind::AnthropicOauth, true),
            (LlmProviderKind::AnthropicApiKey, false),
            (LlmProviderKind::Local, false),
            (LlmProviderKind::OpenRouter, false),
        ] {
            let settings = with_active_kind(kind, "p1");
            assert_eq!(needs_login(claude_code(), &settings), expected, "{kind:?}");
        }
    }

    #[test]
    fn a_legacy_provider_name_needs_a_login_unless_it_is_local() {
        for (provider, expected) in [
            (Some("ollama"), false),
            (Some("lmstudio"), false),
            (Some("llamacpp"), false),
            (Some("local"), false),
            (Some("anthropic"), true),
            (None, false),
        ] {
            let settings = with_legacy_provider(provider);
            assert_eq!(
                needs_login(claude_code(), &settings),
                expected,
                "{provider:?}"
            );
        }
    }

    #[test]
    fn settings_without_a_provider_need_no_login() {
        assert!(!needs_login(claude_code(), &ProjectSettings::default()));
        let no_llm = ProjectSettings {
            claude: Some(ClaudeOverrides::default()),
            ..Default::default()
        };
        assert!(!needs_login(claude_code(), &no_llm));
    }

    #[test]
    fn an_active_provider_that_does_not_exist_needs_no_login() {
        let settings = with_active_kind(LlmProviderKind::OpenRouter, "ghost");
        assert!(!needs_login(claude_code(), &settings));
    }

    #[test]
    fn a_harness_without_the_subscription_route_needs_no_login() {
        let mut manifest = claude_code().manifest().clone();
        manifest.model_access = vec![AccessClass::ApiKey];
        let plugin =
            crate::harness::test_support::plugin(manifest, "speedwave-harness-claude-code");
        let settings = with_active_kind(LlmProviderKind::AnthropicOauth, "p1");

        assert!(!needs_login(&plugin, &settings));
    }

    #[test]
    fn the_probe_runs_the_manifest_command_offline_under_the_exec_wrapper() {
        let (runtime, handles) = MockRuntimeBuilder::new().build();

        assert!(probe_signed_in(claude_code(), &runtime, "proj_claude").unwrap());

        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].container, "proj_claude");
        assert_eq!(
            calls[0].argv,
            [
                "/usr/local/bin/speedwave-exec",
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
                "https_proxy=http://127.0.0.1:1",
                "HTTPS_PROXY=http://127.0.0.1:1",
                "no_proxy=",
                "NO_PROXY=",
                "/usr/local/bin/claude",
                "auth",
                "status",
            ]
        );
    }

    fn switch_to(configuration: &str, applied: &str) -> SessionSwitch {
        crate::compose::session_switch(
            &crate::compose::session_env_test_support::project(applied),
            &crate::compose::session_env_test_support::conversation(configuration, None),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn a_session_on_the_subscription_is_probed_in_its_own_environment_once_the_container_is_healthy(
    ) {
        let (runtime, handles) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("not signed in")
            .build();
        let switch = switch_to("anthropic", "openrouter");
        let mut healthy = None;

        let signed_in = check_signed_in(
            claude_code(),
            &runtime,
            "acme",
            Some(&switch),
            |_, container| {
                healthy = Some(container.to_string());
                Ok(())
            },
        )
        .unwrap();

        assert!(!signed_in);
        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(healthy.as_deref(), Some(calls[0].container.as_str()));
        let env = switch.env.exec_argv();
        assert!(calls[0].argv.windows(env.len()).any(|part| part == env));
    }

    #[test]
    fn a_session_on_a_routed_configuration_starts_without_a_probe_on_a_subscription_project() {
        let (runtime, handles) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("not signed in")
            .build();

        let signed_in = check_signed_in(
            claude_code(),
            &runtime,
            "acme",
            Some(&switch_to("openrouter", "anthropic")),
            |_, _| panic!("no probe, no repair"),
        );

        assert!(signed_in.unwrap());
        assert!(handles.exec_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_probe_reports_a_harness_that_is_not_signed_in() {
        let (runtime, _handles) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("not signed in")
            .build();

        assert!(!probe_signed_in(claude_code(), &runtime, "proj_claude").unwrap());
    }

    #[test]
    fn the_probe_passes_on_an_exec_error() {
        let (runtime, _handles) = MockRuntimeBuilder::new()
            .with_exec_piped_error("boom")
            .build();

        let error = probe_signed_in(claude_code(), &runtime, "proj_claude").unwrap_err();

        assert!(error.to_string().contains("boom"));
    }
}
