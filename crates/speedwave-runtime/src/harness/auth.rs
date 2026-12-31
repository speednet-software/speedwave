use speedwave_llm_config::AccessClass;

use super::HarnessPlugin;

use crate::config::LlmProviderKind;

use crate::runtime::LockedRuntime;

pub(crate) fn check_signed_in(
    plugin: &HarnessPlugin,
    runtime: &LockedRuntime,
    project: &str,
    kind: LlmProviderKind,
    session_env: impl FnOnce(&LockedRuntime, &str) -> anyhow::Result<Vec<String>>,
) -> anyhow::Result<bool> {
    if signs_in_to(plugin, kind) {
        let container = crate::runtime::project_claude_container_name(project);
        let session_env = session_env(runtime, &container)?;
        probe(plugin, runtime, &container, &session_env)
    } else {
        log::info!("the provider of the session needs no harness login, skipping the probe");
        Ok(true)
    }
}

/// Asks the harness in `container` whether it is signed in to its subscription.
pub fn probe_signed_in(
    plugin: &HarnessPlugin,
    runtime: &LockedRuntime,
    container: &str,
) -> anyhow::Result<bool> {
    probe(
        plugin,
        runtime,
        container,
        &crate::compose::login_env_argv(),
    )
}

fn signs_in_to(plugin: &HarnessPlugin, kind: LlmProviderKind) -> bool {
    kind == LlmProviderKind::AnthropicOauth
        && plugin
            .manifest()
            .model_access
            .contains(&AccessClass::ProducerSubscription)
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

fn probe_argv(plugin: &HarnessPlugin, session_env: &[String]) -> Vec<String> {
    let probe = &plugin.manifest().auth_probe;
    let offline = crate::consts::CLAUDE_OFFLINE_HTTPS_PROXY;
    let mut argv = vec![crate::consts::SPEEDWAVE_EXEC_WRAPPER.to_string()];
    argv.extend(session_env.iter().cloned());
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
    argv.extend(probe.command.iter().cloned());
    argv
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;
    use crate::harness::claude_code;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;

    #[test]
    fn only_a_session_on_the_subscription_is_probed() {
        for kind in [
            LlmProviderKind::AnthropicApiKey,
            LlmProviderKind::Local,
            LlmProviderKind::OpenRouter,
        ] {
            let (runtime, handles) = MockRuntimeBuilder::new()
                .push_exec_piped_failure("not signed in")
                .build();

            let signed_in = check_signed_in(claude_code(), &runtime, "acme", kind, |_, _| {
                panic!("no probe, no repair")
            });

            assert!(signed_in.unwrap(), "{kind:?}");
            assert!(handles.exec_calls.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_harness_without_the_subscription_route_is_not_probed() {
        let mut manifest = claude_code().manifest().clone();
        manifest.model_access = vec![AccessClass::ApiKey];
        let plugin =
            crate::harness::test_support::plugin(manifest, "speedwave-harness-claude-code");

        assert!(!signs_in_to(&plugin, LlmProviderKind::AnthropicOauth));
    }

    #[test]
    fn a_session_on_the_subscription_is_probed_in_its_own_environment_with_the_probe_switches_last()
    {
        let (runtime, handles) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("not signed in")
            .build();
        let env = [
            "A=1",
            "env",
            "-u",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
        ];
        let mut healthy = None;

        let signed_in = check_signed_in(
            claude_code(),
            &runtime,
            "acme",
            LlmProviderKind::AnthropicOauth,
            |_, container| {
                healthy = Some(container.to_string());
                Ok(env.map(str::to_string).to_vec())
            },
        );

        assert!(!signed_in.unwrap());
        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(healthy.as_deref(), Some(calls[0].container.as_str()));
        assert_eq!(calls[0].argv[1..5], env);
        assert_eq!(
            calls[0].argv[5],
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"
        );
    }

    #[test]
    fn the_sign_in_is_asked_offline_without_the_provider_settings_of_the_container() {
        let (runtime, handles) = MockRuntimeBuilder::new().build();

        assert!(probe_signed_in(claude_code(), &runtime, "proj_claude").unwrap());

        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].container, "proj_claude");
        let argv = &calls[0].argv;
        assert_eq!(argv[0], "/usr/local/bin/speedwave-exec");
        for cleared in ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"] {
            assert!(
                argv.windows(2).any(|part| part == ["-u", cleared]),
                "{argv:?}"
            );
        }
        assert_eq!(
            argv[argv.len() - 8..],
            [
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
