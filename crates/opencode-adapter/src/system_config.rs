use serde_json::{json, Value};

/// Prefix of every provider the adapter generates, the only providers the system policy allows.
pub const PROVIDER_PREFIX: &str = "sw-";

/// Path of the system configuration file of OpenCode in the container.
pub const SYSTEM_CONFIG_PATH: &str = "/etc/opencode/opencode.json";

/// The system configuration of OpenCode: policies that leave the adapter's providers as the only way to a model.
pub fn system_config() -> Value {
    json!({
        "$schema": "https://opencode.ai/config.json",
        "update": "disable",
        "policies": [
            policy("provider.use", "*", "deny"),
            policy("provider.use", &format!("{PROVIDER_PREFIX}*"), "allow"),
            policy("integration.connect", "*", "deny"),
            policy("websearch.use", "*", "deny"),
            policy("experimental.server.pair", "*", "deny"),
        ],
    })
}

fn policy(action: &str, resource: &str, effect: &str) -> Value {
    json!({ "action": action, "resource": resource, "effect": effect })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(config: &Value, action: &str, resource: &str) -> &'static str {
        let mut effect = "allow";
        for statement in config["policies"].as_array().into_iter().flatten() {
            let matches = statement["action"] == action
                && glob_matches(statement["resource"].as_str().unwrap_or_default(), resource);
            if matches {
                effect = if statement["effect"] == "deny" {
                    "deny"
                } else {
                    "allow"
                };
            }
        }
        effect
    }

    fn glob_matches(pattern: &str, text: &str) -> bool {
        match pattern.split_once('*') {
            Some((head, tail)) => {
                text.len() >= head.len() + tail.len()
                    && text.starts_with(head)
                    && text.ends_with(tail)
            }
            None => pattern == text,
        }
    }

    #[test]
    fn only_the_providers_of_the_adapter_are_usable() {
        let config = system_config();

        for provider in ["sw-anthropic", "sw-openai", "sw-my-openrouter"] {
            assert_eq!(
                decide(&config, "provider.use", provider),
                "allow",
                "{provider}"
            );
        }
        for provider in [
            "anthropic",
            "openai",
            "opencode",
            "claude-agent",
            "ollama",
            "swanthropic",
        ] {
            assert_eq!(
                decide(&config, "provider.use", provider),
                "deny",
                "{provider}"
            );
        }
    }

    #[test]
    fn connecting_an_integration_and_searching_the_web_are_denied() {
        let config = system_config();

        for (action, resource) in [
            ("integration.connect", "openai"),
            ("integration.connect", "anthropic"),
            ("websearch.use", "exa"),
            ("websearch.use", "opencode"),
            ("experimental.server.pair", "anything"),
        ] {
            assert_eq!(
                decide(&config, action, resource),
                "deny",
                "{action} {resource}"
            );
        }
    }

    #[test]
    fn updates_are_disabled() {
        assert_eq!(system_config()["update"], "disable");
    }
}
