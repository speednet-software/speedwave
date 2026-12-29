use super::HarnessPlugin;
use crate::runtime::LockedRuntime;
use std::process::ExitStatus;

/// One interactive run of a harness in its container: the person works in the harness
/// terminal UI, or signs in to it.
#[derive(Debug)]
pub struct Interactive {
    instance_id: String,
    argv: Vec<String>,
    harness_name: String,
}

impl Interactive {
    /// The interactive session of `plugin`, started from the manifest command with `flags`.
    pub fn session(plugin: &HarnessPlugin, flags: &[String]) -> Self {
        let mut command = plugin.manifest().interactive.command.clone();
        command.extend(flags.iter().cloned());
        Self::stamped(plugin, command)
    }

    /// The sign-in of `plugin`, started from the manifest login command with the
    /// provider settings of the container cleared.
    pub fn login(plugin: &HarnessPlugin) -> Self {
        let command: Vec<&str> = plugin
            .manifest()
            .login
            .command
            .iter()
            .map(String::as_str)
            .collect();
        let script = format!(
            "unset {}; export ANTHROPIC_BASE_URL={}; exec {}",
            crate::compose::anthropic_login_unset_keys().join(" "),
            crate::compose::PROXY_BASE_URL,
            crate::runtime::shell_quote_argv(&command),
        );
        Self::stamped(plugin, vec!["sh".to_string(), "-lc".to_string(), script])
    }

    /// Runs it in `container` with the terminal of the caller and waits for it to end.
    pub fn run(&self, runtime: &LockedRuntime, container: &str) -> std::io::Result<ExitStatus> {
        let argv: Vec<&str> = self.argv.iter().map(String::as_str).collect();
        runtime.container_exec(container, &argv).status()
    }

    /// Ends what is left of the run in `container`.
    pub fn reap(&self, runtime: &LockedRuntime, container: &str) -> anyhow::Result<()> {
        crate::session::reap_instance(runtime, container, &self.instance_id)
    }

    /// Display name of the harness the run belongs to.
    pub fn harness_name(&self) -> &str {
        &self.harness_name
    }

    fn stamped(plugin: &HarnessPlugin, command: Vec<String>) -> Self {
        let instance_id = crate::session::new_instance_id();
        let mut argv = crate::session::instance_env_argv(&instance_id);
        argv.extend(command);
        Self {
            instance_id,
            argv,
            harness_name: plugin.manifest().name.clone(),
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
    use crate::consts::SPEEDWAVE_EXEC_WRAPPER;
    use crate::harness::claude_code;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;
    use crate::session::SESSION_INSTANCE_ENV;

    fn executed(interactive: &Interactive) -> Vec<String> {
        let (runtime, handles) = MockRuntimeBuilder::new().build();
        let status = interactive.run(&runtime, "proj_claude").unwrap();
        assert!(status.success());
        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].container, "proj_claude");
        calls[0].argv.clone()
    }

    #[test]
    fn a_session_runs_the_manifest_command_with_the_flags_under_the_instance_marker() {
        let flags = vec!["--flag".to_string(), "value".to_string()];
        let interactive = Interactive::session(claude_code(), &flags);

        let argv = executed(&interactive);

        assert_eq!(
            argv,
            [
                SPEEDWAVE_EXEC_WRAPPER.to_string(),
                format!("{SESSION_INSTANCE_ENV}={}", interactive.instance_id),
                "/usr/local/bin/claude".to_string(),
                "--flag".to_string(),
                "value".to_string(),
            ]
        );
    }

    #[test]
    fn every_session_gets_its_own_instance_marker() {
        let first = Interactive::session(claude_code(), &[]);
        let second = Interactive::session(claude_code(), &[]);

        assert_ne!(executed(&first)[1], executed(&second)[1]);
    }

    #[test]
    fn a_login_clears_the_provider_settings_then_runs_the_manifest_login_command() {
        let interactive = Interactive::login(claude_code());

        let argv = executed(&interactive);

        assert_eq!(argv[0], SPEEDWAVE_EXEC_WRAPPER);
        assert_eq!(
            argv[1],
            format!("{SESSION_INSTANCE_ENV}={}", interactive.instance_id)
        );
        assert_eq!(argv[2..4], ["sh", "-lc"]);
        let script = &argv[4];
        let unset = script.find("unset ").unwrap();
        let export = script
            .find(&format!(
                "export ANTHROPIC_BASE_URL={}",
                crate::compose::PROXY_BASE_URL
            ))
            .unwrap();
        let exec = script
            .find("exec /usr/local/bin/claude auth login --claudeai")
            .unwrap();
        assert!(unset < export && export < exec, "{script}");
        for key in crate::compose::anthropic_login_unset_keys() {
            assert!(script.contains(key), "unset list misses {key}: {script}");
        }
    }

    #[test]
    fn the_run_names_the_harness_it_belongs_to() {
        assert_eq!(
            Interactive::session(claude_code(), &[]).harness_name(),
            "Claude Code"
        );
    }
}
