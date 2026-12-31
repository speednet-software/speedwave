use serde::{Deserialize, Serialize};

use std::collections::{BTreeMap, HashSet};

const MANIFEST_KIND: &str = "harness";

const MANIFEST_MAX_BYTES: usize = 64 * 1024;

const NAME_MAX_CHARS: usize = 64;

const PATH_MAX_BYTES: usize = 256;

const ARGV_MAX_ARGS: usize = 32;

const ARG_MAX_BYTES: usize = 512;

const HASH_INPUTS_MAX: usize = 64;

const LOGOUT_FILES_MAX: usize = 16;

const ENV_VARS_MAX: usize = 16;

const ENV_NAME_MAX_BYTES: usize = 128;

const ENV_VALUE_MAX_BYTES: usize = 512;

const VERSION_ARG_MAX_BYTES: usize = 64;

const CALLBACK_PORT_MIN: u16 = 1024;

const CALLBACK_PATH_MAX_BYTES: usize = 128;

const CONTAINER_PROGRAM_DIR: &str = "/usr/local/bin/";

const CONTAINER_SCRIPT_DIR: &str = "/usr/local/lib/speedwave-harness/";

/// Manifest of a harness plugin: the data Speedwave needs to build, start, log in to and describe one agent harness.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessManifest {
    kind: String,
    /// Plugin slug, the same gate as every other plugin type.
    pub slug: String,
    /// Display name shown in texts about the harness.
    pub name: String,
    pub(crate) version_pin: String,
    pub(crate) image: HarnessImage,
    pub(crate) adapter: HarnessAdapter,
    pub(crate) container: HarnessContainer,
    pub(crate) interactive: HarnessInteractive,
    pub(crate) wire_formats: Vec<WireFormat>,
    pub(crate) model_access: Vec<ModelAccess>,
    /// What the harness supports.
    pub capabilities: HarnessCapabilities,
    pub(crate) config_dir: String,
    pub(crate) credentials: HarnessCredentials,
    pub(crate) login: HarnessLogin,
    pub(crate) auth_probe: HarnessAuthProbe,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessImage {
    pub(crate) context_dir: String,
    pub(crate) containerfile: String,
    pub(crate) version_arg: String,
    pub(crate) hash_inputs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessAdapter {
    pub(crate) command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessContainer {
    pub(crate) prepare: String,
    pub(crate) setup: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessInteractive {
    pub(crate) command: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub(crate) enum WireFormat {
    #[serde(rename = "anthropic-messages")]
    AnthropicMessages,
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModelAccess {
    ProducerSubscription,
    ApiKey,
}

/// Capabilities a harness declares; the UI hides what a harness does not report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessCapabilities {
    #[serde(default)]
    control_channel: bool,
    #[serde(default)]
    plan_limits: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessCredentials {
    pub(crate) login_proof: String,
    pub(crate) logout_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessLogin {
    pub(crate) command: Vec<String>,
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) callback: Option<LoginCallback>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoginCallback {
    pub(crate) port: u16,
    pub(crate) path: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessAuthProbe {
    pub(crate) command: Vec<String>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
}

pub(super) fn parse_harness_manifest(json: &str) -> anyhow::Result<HarnessManifest> {
    if json.len() > MANIFEST_MAX_BYTES {
        anyhow::bail!("harness manifest exceeds {MANIFEST_MAX_BYTES} bytes");
    }
    let manifest: HarnessManifest =
        serde_json::from_str(json).map_err(|e| anyhow::anyhow!("invalid harness manifest: {e}"))?;
    manifest.validate()?;
    Ok(manifest)
}

impl HarnessManifest {
    fn validate(&self) -> anyhow::Result<()> {
        if self.kind != MANIFEST_KIND {
            anyhow::bail!(
                "manifest kind must be \"{MANIFEST_KIND}\", got '{}'",
                self.kind
            );
        }
        speedwave_fs::validate_slug(&self.slug)?;
        crate::plugin::validate_slug_not_reserved(&self.slug)?;
        validate_name(&self.name)?;
        validate_version_pin(&self.version_pin)?;
        self.validate_image()?;
        validate_argv("adapter.command", &self.adapter.command)?;
        validate_container_path(
            "container.prepare",
            &self.container.prepare,
            CONTAINER_SCRIPT_DIR,
        )?;
        validate_container_path(
            "container.setup",
            &self.container.setup,
            CONTAINER_SCRIPT_DIR,
        )?;
        validate_argv("interactive.command", &self.interactive.command)?;
        validate_distinct("wire_formats", &self.wire_formats)?;
        validate_distinct("model_access", &self.model_access)?;
        validate_relative_path("config_dir", &self.config_dir)?;
        self.validate_credentials()?;
        validate_argv("login.command", &self.login.command)?;
        self.validate_login()?;
        validate_argv("auth_probe.command", &self.auth_probe.command)?;
        validate_probe_env(&self.auth_probe.env)?;
        Ok(())
    }

    fn validate_image(&self) -> anyhow::Result<()> {
        let image = &self.image;
        validate_relative_path("image.context_dir", &image.context_dir)?;
        validate_relative_path("image.containerfile", &image.containerfile)?;
        validate_version_arg(&image.version_arg)?;
        if image.hash_inputs.is_empty() || image.hash_inputs.len() > HASH_INPUTS_MAX {
            anyhow::bail!("image.hash_inputs must hold 1 to {HASH_INPUTS_MAX} entries");
        }
        for input in &image.hash_inputs {
            validate_relative_path("image.hash_inputs", input)?;
        }
        if !image.hash_inputs.contains(&image.containerfile) {
            anyhow::bail!("image.hash_inputs must list image.containerfile");
        }
        Ok(())
    }

    fn validate_login(&self) -> anyhow::Result<()> {
        speedwave_fs::validate_slug(&self.login.source)
            .map_err(|e| anyhow::anyhow!("login.source: {e}"))?;
        if let Some(callback) = &self.login.callback {
            validate_callback(callback)?;
        }
        Ok(())
    }

    fn validate_credentials(&self) -> anyhow::Result<()> {
        let credentials = &self.credentials;
        validate_relative_path("credentials.login_proof", &credentials.login_proof)?;
        if credentials.logout_files.is_empty() || credentials.logout_files.len() > LOGOUT_FILES_MAX
        {
            anyhow::bail!("credentials.logout_files must hold 1 to {LOGOUT_FILES_MAX} entries");
        }
        for file in &credentials.logout_files {
            validate_relative_path("credentials.logout_files", file)?;
        }
        Ok(())
    }
}

fn validate_callback(callback: &LoginCallback) -> anyhow::Result<()> {
    if callback.port < CALLBACK_PORT_MIN {
        anyhow::bail!("login.callback.port must be {CALLBACK_PORT_MIN} to 65535");
    }
    let path = &callback.path;
    let Some(relative) = path.strip_prefix('/') else {
        anyhow::bail!("login.callback.path must start with '/'");
    };
    if path.len() > CALLBACK_PATH_MAX_BYTES {
        anyhow::bail!("login.callback.path exceeds {CALLBACK_PATH_MAX_BYTES} bytes");
    }
    validate_relative_path("login.callback.path", relative)
}

fn validate_name(name: &str) -> anyhow::Result<()> {
    if name.trim().is_empty() || name.chars().count() > NAME_MAX_CHARS {
        anyhow::bail!("name must hold 1 to {NAME_MAX_CHARS} characters");
    }
    if name != name.trim() || name.chars().any(char::is_control) {
        anyhow::bail!("name must not carry surrounding whitespace or control characters");
    }
    Ok(())
}

fn validate_version_pin(pin: &str) -> anyhow::Result<()> {
    let version = semver::Version::parse(pin)
        .map_err(|e| anyhow::anyhow!("version_pin '{pin}' is not a concrete semver: {e}"))?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        anyhow::bail!("version_pin '{pin}' must be major.minor.patch without suffixes");
    }
    Ok(())
}

fn validate_version_arg(name: &str) -> anyhow::Result<()> {
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_uppercase());
    if !starts_well
        || name.len() > VERSION_ARG_MAX_BYTES
        || !chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        anyhow::bail!("image.version_arg '{name}' must be an upper-case build argument name");
    }
    Ok(())
}

fn validate_argv(field: &str, argv: &[String]) -> anyhow::Result<()> {
    let Some(program) = argv.first() else {
        anyhow::bail!("{field} must not be empty");
    };
    if argv.len() > ARGV_MAX_ARGS {
        anyhow::bail!("{field} holds more than {ARGV_MAX_ARGS} arguments");
    }
    validate_container_path(field, program, CONTAINER_PROGRAM_DIR)?;
    for arg in argv {
        if arg.is_empty() || arg.len() > ARG_MAX_BYTES || arg.chars().any(char::is_control) {
            anyhow::bail!(
                "{field} arguments must hold 1 to {ARG_MAX_BYTES} bytes without control characters"
            );
        }
    }
    Ok(())
}

fn validate_container_path(field: &str, path: &str, dir: &str) -> anyhow::Result<()> {
    let Some(relative) = path.strip_prefix(dir) else {
        anyhow::bail!("{field} must be a path under {dir} inside the container, got '{path}'");
    };
    validate_relative_path(field, relative)
}

fn validate_relative_path(field: &str, path: &str) -> anyhow::Result<()> {
    if path.is_empty() || path.len() > PATH_MAX_BYTES {
        anyhow::bail!("{field} must hold 1 to {PATH_MAX_BYTES} bytes");
    }
    if !path.chars().all(is_path_char) {
        anyhow::bail!(
            "{field} '{path}' holds a character outside a-z, A-Z, 0-9, '.', '_', '-', '/'"
        );
    }
    if path.starts_with('/') || path.split('/').any(|c| matches!(c, "" | "." | "..")) {
        anyhow::bail!("{field} '{path}' must be a relative path without '.', '..' or empty parts");
    }
    Ok(())
}

fn is_path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')
}

fn validate_distinct<T: std::hash::Hash + Eq>(field: &str, values: &[T]) -> anyhow::Result<()> {
    if values.is_empty() {
        anyhow::bail!("{field} must not be empty");
    }
    let mut seen = HashSet::new();
    if !values.iter().all(|value| seen.insert(value)) {
        anyhow::bail!("{field} must not repeat an entry");
    }
    Ok(())
}

fn validate_probe_env(env: &BTreeMap<String, String>) -> anyhow::Result<()> {
    if env.len() > ENV_VARS_MAX {
        anyhow::bail!("auth_probe.env holds more than {ENV_VARS_MAX} variables");
    }
    for (name, value) in env {
        if !crate::consts::is_env_key_name(name) || name.len() > ENV_NAME_MAX_BYTES {
            anyhow::bail!("auth_probe.env name '{name}' is not a valid variable name");
        }
        if crate::consts::is_speedwave_owned_env_key(name) {
            anyhow::bail!("auth_probe.env name '{name}' is set by Speedwave for the container");
        }
        if value.len() > ENV_VALUE_MAX_BYTES {
            anyhow::bail!("auth_probe.env value of '{name}' exceeds {ENV_VALUE_MAX_BYTES} bytes");
        }
    }
    crate::plugin::validate_env_vars("auth_probe.env", env.iter())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const CLAUDE_CODE_MANIFEST: &str = include_str!("../../harnesses/claude-code/plugin.json");

    const CODEX_MANIFEST: &str = include_str!("../../harnesses/codex/plugin.json");

    fn bundled() -> Value {
        serde_json::from_str(CLAUDE_CODE_MANIFEST).unwrap()
    }

    fn parse(value: &Value) -> anyhow::Result<HarnessManifest> {
        parse_harness_manifest(&value.to_string())
    }

    fn error_of(mutate: impl FnOnce(&mut Value)) -> String {
        let mut value = bundled();
        mutate(&mut value);
        format!("{:#}", parse(&value).unwrap_err())
    }

    #[test]
    fn the_bundled_manifest_is_accepted() {
        assert!(parse(&bundled()).is_ok());
    }

    #[test]
    fn a_missing_top_level_field_is_rejected() {
        let keys: Vec<String> = bundled().as_object().unwrap().keys().cloned().collect();

        for key in keys {
            let mut value = bundled();
            value.as_object_mut().unwrap().remove(&key);
            assert!(
                parse(&value).is_err(),
                "manifest without '{key}' was accepted"
            );
        }
    }

    #[test]
    fn a_missing_nested_field_is_rejected() {
        for (section, key) in [
            ("image", "context_dir"),
            ("image", "containerfile"),
            ("image", "version_arg"),
            ("image", "hash_inputs"),
            ("adapter", "command"),
            ("container", "prepare"),
            ("container", "setup"),
            ("interactive", "command"),
            ("credentials", "login_proof"),
            ("credentials", "logout_files"),
            ("login", "command"),
            ("login", "source"),
            ("auth_probe", "command"),
        ] {
            let mut value = bundled();
            value[section].as_object_mut().unwrap().remove(key);
            assert!(
                parse(&value).is_err(),
                "manifest without {section}.{key} was accepted"
            );
        }
    }

    #[test]
    fn a_missing_capability_means_the_harness_lacks_it() {
        let mut value = bundled();
        value["capabilities"] = json!({ "control_channel": true });

        let manifest = parse(&value).unwrap();

        assert!(manifest.capabilities.control_channel);
        assert!(!manifest.capabilities.plan_limits);
    }

    #[test]
    fn an_empty_value_is_rejected() {
        for (pointer, empty) in [
            ("/slug", json!("")),
            ("/name", json!("")),
            ("/name", json!("   ")),
            ("/version_pin", json!("")),
            ("/image/context_dir", json!("")),
            ("/image/containerfile", json!("")),
            ("/image/version_arg", json!("")),
            ("/image/hash_inputs", json!([])),
            ("/adapter/command", json!([])),
            ("/container/prepare", json!("")),
            ("/container/setup", json!("")),
            ("/interactive/command", json!([])),
            ("/wire_formats", json!([])),
            ("/model_access", json!([])),
            ("/config_dir", json!("")),
            ("/credentials/login_proof", json!("")),
            ("/credentials/logout_files", json!([])),
            ("/login/command", json!([])),
            ("/login/source", json!("")),
            ("/auth_probe/command", json!([])),
        ] {
            let mut value = bundled();
            *value.pointer_mut(pointer).unwrap() = empty;
            assert!(parse(&value).is_err(), "empty {pointer} was accepted");
        }
    }

    #[test]
    fn text_that_is_not_json_is_rejected() {
        assert!(parse_harness_manifest("not json").is_err());
        assert!(parse_harness_manifest("").is_err());
        assert!(parse_harness_manifest("[]").is_err());
    }

    #[test]
    fn a_wrong_kind_is_rejected() {
        let error = error_of(|v| v["kind"] = json!("plugin"));

        assert!(error.contains("kind"), "{error}");
    }

    #[test]
    fn an_unknown_field_is_rejected_at_every_level() {
        assert!(error_of(|v| v["extra"] = json!(1)).contains("unknown field"));
        assert!(error_of(|v| v["image"]["extra"] = json!(1)).contains("unknown field"));
        assert!(error_of(|v| v["capabilities"]["extra"] = json!(true)).contains("unknown field"));
    }

    #[test]
    fn the_slug_goes_through_the_shared_slug_gate() {
        let too_long = "a".repeat(65);

        for slug in [
            "Claude-Code",
            "1code",
            "claude code",
            "a/b",
            too_long.as_str(),
        ] {
            assert!(parse(&{
                let mut v = bundled();
                v["slug"] = json!(slug);
                v
            })
            .is_err());
        }
    }

    #[test]
    fn a_slug_of_a_built_in_service_is_rejected() {
        for slug in ["slack", "claude", "proxy", "oauth"] {
            let error = error_of(|v| v["slug"] = json!(slug));
            assert!(error.contains("built-in"), "{slug}: {error}");
        }
    }

    #[test]
    fn the_name_is_bounded_and_free_of_control_characters() {
        assert!(parse(&{
            let mut v = bundled();
            v["name"] = json!("n".repeat(NAME_MAX_CHARS));
            v
        })
        .is_ok());
        assert!(error_of(|v| v["name"] = json!("n".repeat(NAME_MAX_CHARS + 1))).contains("name"));
        assert!(error_of(|v| v["name"] = json!("Claude\nCode")).contains("name"));
        assert!(error_of(|v| v["name"] = json!(" Claude Code")).contains("name"));
    }

    #[test]
    fn the_version_pin_is_a_concrete_release() {
        for pin in [
            "latest",
            "stable",
            "2.1",
            "v2.1.352",
            "2.1.352-beta.1",
            "2.1.352+build",
            "2.1.x",
        ] {
            assert!(
                error_of(|v| v["version_pin"] = json!(pin)).contains("version_pin"),
                "{pin}"
            );
        }
    }

    #[test]
    fn the_version_argument_is_an_upper_case_name() {
        let too_long = "A".repeat(65);

        for name in [
            "claude_version",
            "1VERSION",
            "CLAUDE-VERSION",
            "CLAUDE VERSION",
            too_long.as_str(),
        ] {
            assert!(
                error_of(|v| v["image"]["version_arg"] = json!(name)).contains("version_arg"),
                "{name}"
            );
        }
    }

    #[test]
    fn paths_must_stay_relative_and_inside_the_tree() {
        let bad = [
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "./a",
            "a/",
            "a\\b",
            "a b",
            "a:b",
            "a\0b",
        ];

        for path in bad {
            assert!(
                parse(&{
                    let mut v = bundled();
                    v["image"]["context_dir"] = json!(path);
                    v
                })
                .is_err(),
                "context_dir {path:?}"
            );
            assert!(
                parse(&{
                    let mut v = bundled();
                    v["config_dir"] = json!(path);
                    v
                })
                .is_err(),
                "config_dir {path:?}"
            );
            assert!(
                parse(&{
                    let mut v = bundled();
                    v["credentials"]["login_proof"] = json!(path);
                    v
                })
                .is_err(),
                "login_proof {path:?}"
            );
            assert!(
                parse(&{
                    let mut v = bundled();
                    v["credentials"]["logout_files"] = json!([path]);
                    v
                })
                .is_err(),
                "logout_files {path:?}"
            );
        }
    }

    #[test]
    fn the_containerfile_is_one_of_the_hash_inputs() {
        let error = error_of(|v| {
            v["image"]["containerfile"] = json!("containers/Containerfile.other");
        });

        assert!(error.contains("hash_inputs"), "{error}");
    }

    #[test]
    fn a_hash_input_must_be_a_safe_relative_path() {
        assert!(
            error_of(|v| v["image"]["hash_inputs"][1] = json!("../entrypoint.sh"))
                .contains("hash_inputs")
        );
        assert!(
            error_of(|v| v["image"]["hash_inputs"][1] = json!("/entrypoint.sh"))
                .contains("hash_inputs")
        );
    }

    #[test]
    fn every_command_starts_with_a_path_under_the_program_directory() {
        for section in ["adapter", "interactive", "login", "auth_probe"] {
            for program in [
                "claude",
                "./claude",
                "/usr/local/bin/../../../workspace/x",
                "/usr/local/bin/cl aude",
                "/usr/local/bin/",
                "/usr/bin/claude",
                "/workspace/claude",
                "/tmp/claude",
            ] {
                let error = error_of(|v| v[section]["command"][0] = json!(program));
                assert!(error.contains("command"), "{section} {program}: {error}");
            }
        }
    }

    #[test]
    fn the_container_scripts_are_paths_under_the_harness_directory() {
        for field in ["prepare", "setup"] {
            for path in [
                "setup.sh",
                "./setup.sh",
                "/usr/local/lib/speedwave-harness/../../../../workspace/setup.sh",
                "/usr/local/lib/speedwave-harness/set up.sh",
                "/usr/local/lib/speedwave-harness/",
                "/workspace/setup.sh",
                "/usr/local/bin/setup.sh",
                "/usr/local/lib/speedwave-harness-evil/setup.sh",
            ] {
                let error = error_of(|v| v["container"][field] = json!(path));
                assert!(
                    error.contains(&format!("container.{field}")),
                    "{field} {path}: {error}"
                );
            }
        }
    }

    #[test]
    fn a_command_argument_is_bounded_and_free_of_control_characters() {
        for section in ["adapter", "interactive", "login", "auth_probe"] {
            assert!(
                error_of(|v| v[section]["command"][0] = json!("/usr/local/bin/x\n"))
                    .contains("command")
            );
            assert!(
                error_of(|v| v[section]["command"] = json!(["/usr/local/bin/x", ""]))
                    .contains("command")
            );
            assert!(
                error_of(|v| v[section]["command"] = json!(["/usr/local/bin/x", "a\0b"]))
                    .contains("command")
            );
            let long = "a".repeat(ARG_MAX_BYTES + 1);
            assert!(
                error_of(|v| v[section]["command"] = json!(["/usr/local/bin/x", long]))
                    .contains("command")
            );
            let many: Vec<String> = std::iter::once("/usr/local/bin/x".to_string())
                .chain((0..ARGV_MAX_ARGS).map(|i| format!("a{i}")))
                .collect();
            assert!(error_of(|v| v[section]["command"] = json!(many)).contains("command"));
        }
    }

    #[test]
    fn a_command_at_the_limits_is_accepted() {
        let at_limit: Vec<String> = std::iter::once("/usr/local/bin/x".to_string())
            .chain((1..ARGV_MAX_ARGS).map(|_| "a".repeat(ARG_MAX_BYTES)))
            .collect();
        let mut value = bundled();
        value["adapter"]["command"] = json!(at_limit);

        assert!(parse(&value).is_ok());
    }

    #[test]
    fn an_unknown_wire_format_is_rejected() {
        assert!(
            error_of(|v| v["wire_formats"] = json!(["openai-chat"])).contains("unknown variant")
        );
    }

    #[test]
    fn the_responses_wire_format_is_accepted() {
        let mut value = bundled();
        value["wire_formats"] = json!(["anthropic-messages", "openai-responses"]);

        assert_eq!(
            parse(&value).unwrap().wire_formats,
            [WireFormat::AnthropicMessages, WireFormat::OpenAiResponses]
        );
    }

    #[test]
    fn an_unknown_model_access_is_rejected() {
        assert!(error_of(|v| v["model_access"] = json!(["oauth"])).contains("unknown variant"));
    }

    #[test]
    fn a_repeated_wire_format_or_model_access_is_rejected() {
        assert!(error_of(
            |v| v["wire_formats"] = json!(["anthropic-messages", "anthropic-messages"])
        )
        .contains("repeat"));
        assert!(error_of(|v| v["model_access"] = json!(["api_key", "api_key"])).contains("repeat"));
    }

    #[test]
    fn the_list_caps_are_enforced() {
        let too_many_inputs: Vec<String> = (0..=HASH_INPUTS_MAX)
            .map(|i| format!("containers/f{i}"))
            .collect();
        let mut value = bundled();
        value["image"]["hash_inputs"] = json!(too_many_inputs);
        assert!(parse(&value).is_err());

        let too_many_files: Vec<String> = (0..=LOGOUT_FILES_MAX).map(|i| format!("f{i}")).collect();
        let mut value = bundled();
        value["credentials"]["logout_files"] = json!(too_many_files);
        assert!(parse(&value).is_err());
    }

    #[test]
    fn a_path_over_the_cap_is_rejected() {
        let long = "a".repeat(PATH_MAX_BYTES + 1);

        assert!(error_of(|v| v["config_dir"] = json!(long)).contains("config_dir"));
    }

    #[test]
    fn the_probe_environment_rejects_reserved_and_malformed_entries() {
        for name in ["PATH", "LD_PRELOAD", "NODE_OPTIONS", "HOME"] {
            let error = error_of(|v| v["auth_probe"]["env"] = json!({ name: "x" }));
            assert!(error.contains("reserved"), "{name}: {error}");
        }
        for name in ["", "1A", "A=B", "A B", "A-B", " A", "BASH_FUNC_f%%", "A\nB"] {
            let error = error_of(|v| v["auth_probe"]["env"] = json!({ name: "x" }));
            assert!(error.contains("auth_probe.env"), "{name:?}: {error}");
        }
        assert!(
            error_of(|v| v["auth_probe"]["env"] = json!({ "A": "x\ny" }))
                .contains("auth_probe.env")
        );
    }

    #[test]
    fn the_probe_environment_rejects_keys_speedwave_owns() {
        for name in [
            "SPEEDWAVE_HARNESS_SETUP",
            "spw_ner_url",
            "CLAUDE_VERSION",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_3",
        ] {
            let error = error_of(|v| v["auth_probe"]["env"] = json!({ name: "x" }));
            assert!(error.contains("set by Speedwave"), "{name}: {error}");
        }
        let mut value = bundled();
        value["auth_probe"]["env"] = json!({ "GIT_AUTHOR_NAME": "x" });
        assert!(parse(&value).is_ok());
    }

    #[test]
    fn the_probe_environment_is_bounded() {
        let long = "v".repeat(ENV_VALUE_MAX_BYTES + 1);
        assert!(error_of(|v| v["auth_probe"]["env"] = json!({ "A": long })).contains("exceeds"));

        let many: serde_json::Map<String, Value> = (0..=ENV_VARS_MAX)
            .map(|i| (format!("VAR_{i}"), json!("x")))
            .collect();
        assert!(error_of(|v| v["auth_probe"]["env"] = Value::Object(many)).contains("more than"));
    }

    #[test]
    fn the_probe_environment_may_be_omitted() {
        let mut value = bundled();
        value["auth_probe"].as_object_mut().unwrap().remove("env");

        assert!(parse(&value).unwrap().auth_probe.env.is_empty());
    }

    fn codex() -> Value {
        serde_json::from_str(CODEX_MANIFEST).unwrap()
    }

    fn callback_error_of(callback: Value) -> String {
        let mut value = codex();
        value["login"]["callback"] = callback;
        format!("{:#}", parse(&value).unwrap_err())
    }

    #[test]
    fn the_login_source_goes_through_the_slug_gate() {
        let too_long = "a".repeat(65);

        for source in ["Anthropic", "1a", "a b", "a/b", "a_b", too_long.as_str()] {
            assert!(
                error_of(|v| v["login"]["source"] = json!(source)).contains("login.source"),
                "{source}"
            );
        }
        assert!(parse(&{
            let mut v = bundled();
            v["login"]["source"] = json!("a-b1");
            v
        })
        .is_ok());
    }

    #[test]
    fn the_login_callback_is_optional_and_read_from_the_codex_manifest() {
        let claude = parse(&bundled()).unwrap();
        let codex = parse(&codex()).unwrap();

        assert_eq!(claude.login.source, "anthropic");
        assert_eq!(claude.login.callback, None);
        assert_eq!(codex.login.source, "chatgpt");
        assert_eq!(
            codex.login.callback,
            Some(LoginCallback {
                port: 1455,
                path: "/auth/callback".to_string()
            })
        );
    }

    #[test]
    fn a_login_callback_misses_neither_port_nor_path() {
        for key in ["port", "path"] {
            let mut callback = codex()["login"]["callback"].clone();
            callback.as_object_mut().unwrap().remove(key);

            assert!(callback_error_of(callback).contains(key), "{key}");
        }
        assert!(callback_error_of(json!({})).contains("missing field"));
        assert!(
            callback_error_of(json!({ "port": 1455, "path": "/a", "host": "x" }))
                .contains("unknown field")
        );
    }

    #[test]
    fn a_login_callback_port_is_an_unprivileged_port_number() {
        for port in [json!(0), json!(80), json!(1023)] {
            let error = callback_error_of(json!({ "port": port, "path": "/a" }));
            assert!(error.contains("login.callback.port"), "{port}: {error}");
        }
        for port in [
            json!(65536),
            json!(-1),
            json!(1455.5),
            json!("1455"),
            json!(null),
            json!([1455]),
        ] {
            assert!(
                parse(&{
                    let mut v = codex();
                    v["login"]["callback"]["port"] = port.clone();
                    v
                })
                .is_err(),
                "{port}"
            );
        }
        for port in [1024, 65535] {
            let mut value = codex();
            value["login"]["callback"]["port"] = json!(port);
            assert!(parse(&value).is_ok(), "{port}");
        }
    }

    #[test]
    fn a_login_callback_path_is_an_absolute_path_of_plain_segments() {
        for path in [
            "",
            "/",
            "auth/callback",
            "//a",
            "/a//b",
            "/a/",
            "/a/./b",
            "/a/../b",
            "/a?x=1",
            "/a#f",
            "/a b",
            "/a\\b",
            "/a\nb",
            "/a\0b",
            "/\u{105}",
            "http://x/a",
        ] {
            let error = callback_error_of(json!({ "port": 1455, "path": path }));
            assert!(error.contains("login.callback.path"), "{path:?}: {error}");
        }
        for path in [json!(null), json!(1), json!(["/a"])] {
            assert!(parse(&{
                let mut v = codex();
                v["login"]["callback"]["path"] = path;
                v
            })
            .is_err());
        }
    }

    #[test]
    fn a_login_callback_path_is_capped() {
        let at_limit = format!("/{}", "a".repeat(CALLBACK_PATH_MAX_BYTES - 1));
        let mut value = codex();
        value["login"]["callback"]["path"] = json!(at_limit);
        assert!(parse(&value).is_ok());

        let over = format!("/{}", "a".repeat(CALLBACK_PATH_MAX_BYTES));
        let error = callback_error_of(json!({ "port": 1455, "path": over }));
        assert!(error.contains("exceeds"), "{error}");
    }

    #[test]
    fn a_manifest_over_the_size_cap_is_rejected_before_parsing() {
        let padded = format!("{}{}", " ".repeat(MANIFEST_MAX_BYTES), bundled());

        let error = parse_harness_manifest(&padded).unwrap_err().to_string();

        assert!(error.contains("exceeds"), "{error}");
    }

    #[test]
    fn a_harness_manifest_is_not_installable_as_an_mcp_or_resource_plugin() {
        let parsed = serde_json::from_str::<crate::plugin::PluginManifest>(CLAUDE_CODE_MANIFEST);

        assert!(parsed.is_err());
    }
}
