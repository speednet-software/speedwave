/// Directory under the home of the container user that holds the only global OpenCode configuration.
pub const GLOBAL_CONFIG_DIR_NAME: &str = ".config/speedwave-opencode";

/// Environment of the `opencode serve` process that closes the routes to a model other than the proxy.
pub fn server_environment(home: &str) -> Vec<(&'static str, String)> {
    vec![
        ("OPENCODE_DISABLE_PROJECT_CONFIG", "1".to_string()),
        ("OPENCODE_DISABLE_MODELS_FETCH", "1".to_string()),
        ("OPENCODE_DISABLE_AUTOUPDATE", "1".to_string()),
        (
            "OPENCODE_CONFIG_DIR",
            format!("{}/{GLOBAL_CONFIG_DIR_NAME}", home.trim_end_matches('/')),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of(env: &[(&'static str, String)], name: &str) -> Option<String> {
        env.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    }

    #[test]
    fn project_configuration_the_catalog_download_and_updates_are_switched_off() {
        let env = server_environment("/home/speedwave");

        for name in [
            "OPENCODE_DISABLE_PROJECT_CONFIG",
            "OPENCODE_DISABLE_MODELS_FETCH",
            "OPENCODE_DISABLE_AUTOUPDATE",
        ] {
            assert_eq!(value_of(&env, name).as_deref(), Some("1"), "{name}");
        }
    }

    #[test]
    fn the_global_configuration_directory_is_the_one_under_the_home() {
        assert_eq!(
            value_of(
                &server_environment("/home/speedwave/"),
                "OPENCODE_CONFIG_DIR"
            )
            .as_deref(),
            Some("/home/speedwave/.config/speedwave-opencode")
        );
    }

    #[test]
    fn no_provider_credential_is_part_of_the_environment() {
        for (name, _) in server_environment("/home/speedwave") {
            assert!(
                name.starts_with("OPENCODE_") && !name.contains("KEY") && !name.contains("TOKEN"),
                "{name}"
            );
        }
    }
}
