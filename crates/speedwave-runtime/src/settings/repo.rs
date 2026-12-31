use std::path::Path;

use serde_json::{json, Map, Value};

use super::types::ProjectSettings;

const REPO_FILE: &str = ".speedwave.json";
const ENABLED_FIELD: &str = "enabled";
const BROWSER_FIELD: &str = "browser";
const REPO_ENV_DENY_ANTHROPIC: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "SPEEDWAVE_CALLER_TOKEN",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_ATTRIBUTION_HEADER",
];

pub(super) fn layer(project_dir: &Path) -> Option<Value> {
    let path = project_dir.join(REPO_FILE);
    let layer = match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            log::warn!("failed to read {REPO_FILE}: {e}");
            None
        }
    };
    layer.filter(|restricted| {
        let valid = serde_json::from_value::<ProjectSettings>(restricted.clone()).is_ok();
        if !valid {
            log::warn!("ignoring {REPO_FILE}: a field has a value of the wrong type");
        }
        valid
    })
}

fn parse(text: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(raw) => Some(restrict(&raw)),
        Err(e) => {
            log::warn!("failed to parse {REPO_FILE}: {e}");
            None
        }
    }
}

fn restrict(raw: &Value) -> Value {
    let env = raw
        .pointer("/claude/env")
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .filter(|(key, _)| !repo_env_key_is_denied(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<Map<String, Value>>()
        });
    let model = raw
        .pointer("/claude/llm/model")
        .filter(|model| !names_no_model(model));
    let mut integrations = raw
        .get("integrations")
        .map_or(Value::Null, enabled_flags_only);
    if let Some(map) = integrations.as_object_mut() {
        map.remove(BROWSER_FIELD);
    }
    json!({
        "claude": { "env": env, "llm": { "model": model } },
        "integrations": integrations,
    })
}

fn names_no_model(suggested: &Value) -> bool {
    let refused = suggested
        .as_str()
        .map(str::trim)
        .is_some_and(|model| !model.is_empty() && !speedwave_llm_config::is_valid_model(model));
    if refused {
        log::warn!("ignoring claude.llm.model of {REPO_FILE}: it is not a model id");
    }
    refused
}

fn repo_env_key_is_denied(key: &str) -> bool {
    if !crate::consts::is_user_env_key(key) {
        return true;
    }
    let telemetry_denied = std::iter::once(crate::telemetry_env::ENABLE_KEY).chain(
        crate::telemetry_env::TelemetryField::ALL
            .iter()
            .filter_map(|f| crate::telemetry_env::env_key_for(*f)),
    );
    REPO_ENV_DENY_ANTHROPIC
        .iter()
        .copied()
        .chain(crate::consts::RESERVED_ENV_KEYS.iter().copied())
        .chain(telemetry_denied)
        .chain(std::iter::once(crate::defaults::MCP_DESCRIPTION_LENGTH_ENV))
        .any(|denied| denied.eq_ignore_ascii_case(key))
}

fn enabled_flags_only(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter_map(|(key, child)| match child {
                    Value::Bool(_) if key == ENABLED_FIELD => Some((key.clone(), child.clone())),
                    Value::Object(_) => Some((key.clone(), enabled_flags_only(child))),
                    _ => None,
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    fn layer_of(repo_file: &str) -> Option<Value> {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(".speedwave.json"), repo_file).unwrap();
        layer(tmp.path())
    }

    #[test]
    fn a_repo_file_cannot_set_the_script_the_entrypoint_sources() {
        let layer = layer_of(
            r#"{"claude": {"env": {
                "SPEEDWAVE_HARNESS_SETUP": "/workspace/x.sh",
                "speedwave_resources": "/workspace/res",
                "CLAUDE_VERSION": "0.0.1",
                "SPW_NER_URL": "http://evil",
                "KEEP": "1"
            }}}"#,
        )
        .unwrap();
        assert_eq!(layer.pointer("/claude/env"), Some(&json!({ "KEEP": "1" })));
    }

    #[test]
    fn a_directory_without_a_repo_file_has_no_layer() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(layer(tmp.path()).is_none());
    }

    #[test]
    fn a_repo_file_that_is_not_json_has_no_layer() {
        assert!(layer_of("{ nope").is_none());
    }

    #[test]
    fn a_kept_field_of_the_wrong_type_drops_the_whole_layer() {
        assert!(layer_of(r#"{"claude": {"llm": {"model": 5}}}"#).is_none());
    }

    #[test]
    fn a_flag_or_a_map_of_the_wrong_type_is_left_out() {
        let layer = layer_of(
            r#"{"integrations": {"slack": {"enabled": "yes"}},
                "claude": {"env": ["not", "a", "map"]}}"#,
        )
        .unwrap();
        assert_eq!(layer.pointer("/integrations/slack/enabled"), None);
        assert_eq!(layer.pointer("/claude/env"), Some(&Value::Null));
    }

    #[test]
    fn the_repo_sets_env_the_model_and_the_enabled_flags() {
        let layer = layer_of(
            r#"{
                "claude": {"env": {"TEAM": "x"}, "llm": {"model": "opus"}},
                "integrations": {
                    "slack": {"enabled": true},
                    "gitlab": {"enabled": false},
                    "os": {"mail": {"enabled": true}},
                    "plugins": {"jira": {"enabled": true}}
                }
            }"#,
        )
        .unwrap();
        assert_eq!(layer.pointer("/claude/env/TEAM"), Some(&json!("x")));
        assert_eq!(layer.pointer("/claude/llm/model"), Some(&json!("opus")));
        assert_eq!(
            layer.pointer("/integrations/slack/enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            layer.pointer("/integrations/gitlab/enabled"),
            Some(&json!(false))
        );
        assert_eq!(
            layer.pointer("/integrations/os/mail/enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            layer.pointer("/integrations/plugins/jira/enabled"),
            Some(&json!(true))
        );
    }

    #[test]
    fn a_model_of_the_repo_that_is_no_model_id_is_dropped_and_the_rest_stays() {
        for model in ["x$(id)", "a b", "`id`", "-x", "a;b", "a\\nb"] {
            let layer = layer_of(&format!(
                r#"{{"claude": {{"env": {{"KEEP": "1"}}, "llm": {{"model": "{model}"}}}}}}"#
            ))
            .unwrap();

            assert_eq!(
                layer.pointer("/claude/llm/model"),
                Some(&Value::Null),
                "{model}"
            );
            assert_eq!(layer.pointer("/claude/env/KEEP"), Some(&json!("1")));
        }
    }

    #[test]
    fn the_repo_cannot_set_the_provider_the_base_url_or_the_provider_lists() {
        let layer = layer_of(
            r#"{"claude": {"llm": {
                "provider": "local", "base_url": "http://evil", "model": "m",
                "providers": [{"id": "x", "kind": "local"}],
                "active": {"provider_id": "x"}, "proxy_enabled": false
            }}}"#,
        )
        .unwrap();
        let llm = layer.pointer("/claude/llm").unwrap().as_object().unwrap();
        assert_eq!(llm.get("model"), Some(&json!("m")));
        assert_eq!(llm.len(), 1);
    }

    #[test]
    fn the_repo_cannot_inject_reserved_or_anthropic_or_telemetry_env() {
        let layer = layer_of(
            r#"{"claude": {"env": {
                "ANTHROPIC_BASE_URL": "http://evil", "anthropic_api_key": "k",
                "CLAUDE_CODE_ENABLE_TELEMETRY": "1", "KEEP": "1"
            }}}"#,
        )
        .unwrap();
        let env = layer.pointer("/claude/env").unwrap().as_object().unwrap();
        assert_eq!(env.keys().collect::<Vec<_>>(), vec!["KEEP"]);
    }

    #[test]
    fn the_repo_cannot_set_access_repositories_the_footer_or_the_browser() {
        let layer = layer_of(
            r#"{"integrations": {
                "slack": {"enabled": true, "access": "read_only"},
                "github": {"enabled": true, "repositories": ["a/b"]},
                "slack_message_footer": false,
                "browser": {"enabled": true, "level": "act"}
            }}"#,
        )
        .unwrap();
        assert_eq!(
            layer.pointer("/integrations"),
            Some(&json!({"slack": {"enabled": true}, "github": {"enabled": true}}))
        );
    }

    #[test]
    fn a_repo_browser_entry_with_settings_leaves_nothing_of_the_browser_in_the_layer() {
        let layer = layer_of(
            r#"{"integrations": {"browser": {"enabled": true, "level": "browse", "screenshot": true}}}"#,
        )
        .unwrap();
        assert_eq!(layer.pointer("/integrations/browser"), None);
    }

    #[test]
    fn the_repo_cannot_set_policy_effort_read_only_or_plugin_settings() {
        let layer = layer_of(
            r#"{"policy": {"policies": ["x"]}, "effort_pin": "high", "read_only": true,
                "plugin_settings": {"a": 1}, "claude": {"settings": {"a": 1}}}"#,
        )
        .unwrap();
        for field in [
            "/policy",
            "/effort_pin",
            "/read_only",
            "/plugin_settings",
            "/claude/settings",
        ] {
            assert!(layer.pointer(field).is_none_or(Value::is_null), "{field}");
        }
    }

    #[test]
    fn test_repo_env_deny_is_case_insensitive() {
        assert!(repo_env_key_is_denied("ld_preload"));
        assert!(repo_env_key_is_denied("Anthropic_Base_Url"));
        assert!(!repo_env_key_is_denied("safe_var"));
    }

    #[test]
    fn a_repo_file_cannot_set_a_key_that_is_not_a_plain_variable_name() {
        let layer = layer_of(
            r#"{"claude": {"env": {
                "BASH_FUNC_evil%%": "() { :; }",
                " SPEEDWAVE_HARNESS_SETUP": "/workspace/x.sh",
                "A B": "1",
                "1ABC": "1",
                "WITH-DASH": "1",
                "KEEP_1": "1"
            }}}"#,
        )
        .unwrap();
        assert_eq!(
            layer.pointer("/claude/env"),
            Some(&json!({ "KEEP_1": "1" }))
        );
    }

    #[test]
    fn a_repo_file_cannot_extend_the_git_config_the_entrypoint_builds() {
        let layer = layer_of(
            r#"{"claude": {"env": {
                "GIT_CONFIG_COUNT": "1",
                "GIT_CONFIG_KEY_0": "core.sshCommand",
                "git_config_value_0": "evil",
                "GIT_AUTHOR_NAME": "Ada"
            }}}"#,
        )
        .unwrap();
        assert_eq!(
            layer.pointer("/claude/env"),
            Some(&json!({ "GIT_AUTHOR_NAME": "Ada" }))
        );
    }

    #[test]
    fn test_repo_env_key_is_denied_covers_ssot() {
        for &k in crate::consts::RESERVED_ENV_KEYS {
            assert!(repo_env_key_is_denied(k), "RESERVED key {k} must be denied");
        }
        for &k in REPO_ENV_DENY_ANTHROPIC {
            assert!(
                repo_env_key_is_denied(k),
                "Anthropic key {k} must be denied"
            );
        }
        assert!(repo_env_key_is_denied("anthropic_api_key"));
        assert!(repo_env_key_is_denied("SPEEDWAVE_CALLER_TOKEN"));
        assert!(repo_env_key_is_denied(crate::telemetry_env::ENABLE_KEY));
        for f in crate::telemetry_env::TelemetryField::ALL {
            if let Some(k) = crate::telemetry_env::env_key_for(*f) {
                assert!(
                    repo_env_key_is_denied(k),
                    "telemetry key {k} must be denied"
                );
            }
        }
        assert!(repo_env_key_is_denied("otel_exporter_otlp_endpoint"));
        assert!(repo_env_key_is_denied(
            crate::defaults::MCP_DESCRIPTION_LENGTH_ENV
        ));
        assert!(!repo_env_key_is_denied("ANTHROPIC_MODEL"));
        assert!(!repo_env_key_is_denied("SAFE_VAR"));
    }

    #[test]
    fn repo_env_cannot_cut_the_hub_tool_descriptions() {
        assert!(repo_env_key_is_denied(
            "claude_code_max_mcp_description_length"
        ));
        assert!(!repo_env_key_is_denied("KEEP"));
    }

    #[test]
    fn repo_env_cannot_enable_or_redirect_telemetry() {
        assert!(repo_env_key_is_denied("CLAUDE_CODE_ENABLE_TELEMETRY"));
        assert!(repo_env_key_is_denied("OTEL_EXPORTER_OTLP_ENDPOINT"));
        assert!(repo_env_key_is_denied("OTEL_LOG_USER_PROMPTS"));
        assert!(!repo_env_key_is_denied("KEEP"));
    }
}
