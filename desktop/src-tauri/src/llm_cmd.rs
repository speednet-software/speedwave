pub(crate) mod discovery;
pub(crate) mod usage;

pub(crate) use discovery::validate_llm_base_url;

pub(crate) use discovery::{
    __cmd__discover_llm_models, __tauri_command_name_discover_llm_models, discover_llm_models,
};
pub(crate) use usage::{
    __cmd__get_conversation_cost, __cmd__get_llm_usage, __cmd__get_usage_for_response,
    __tauri_command_name_get_conversation_cost, __tauri_command_name_get_llm_usage,
    __tauri_command_name_get_usage_for_response, get_conversation_cost, get_llm_usage,
    get_usage_for_response,
};

pub(crate) const DISCOVERY_TIMEOUT_SECS: u64 = 5;

pub(crate) fn load_managed_config(
) -> Result<Option<speedwave_runtime::api::managed_config::ManagedConfig>, String> {
    speedwave_runtime::api::managed_config::load_managed_config().map_err(|e| e.to_string())
}

pub(crate) fn restrict_to_llm_policy(
    user_config: &mut speedwave_runtime::api::config::SpeedwaveUserConfig,
) -> Result<(), String> {
    let managed = load_managed_config()?;
    speedwave_runtime::api::llm_policy::restrict_user_config(user_config, managed.as_ref());
    Ok(())
}

pub(crate) fn build_llm_probe_client_with_auth(
    bearer: Option<&str>,
    custom_headers: Option<&str>,
) -> Result<reqwest::Client, String> {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION};

    let mut headers = HeaderMap::new();
    if let Some(token) = bearer {
        let value = format!("Bearer {token}");
        let header_value = HeaderValue::from_str(&value)
            .map_err(|e| format!("invalid Bearer token (header construction): {e}"))?;
        headers.insert(AUTHORIZATION, header_value);
    }
    if let Some(blob) = custom_headers {
        for (idx, line) in blob.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (name, rest) = line
                .split_once(':')
                .ok_or_else(|| format!("custom_headers line {} missing ':'", idx + 1))?;
            let name = name.trim();
            let value = rest.trim();
            if name.eq_ignore_ascii_case("authorization") {
                return Err(
                    "custom_headers must not contain Authorization (use api_key)".to_string(),
                );
            }
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| format!("invalid header name '{name}': {e}"))?;
            let header_value = HeaderValue::from_str(value)
                .map_err(|e| format!("invalid header value for '{name}': {e}"))?;
            headers.insert(header_name, header_value);
        }
    }

    crate::http_util::build_hardened_client(Some(headers))
}

pub(crate) fn strip_bearer_prefix(s: &str) -> Option<String> {
    let trimmed = s.trim();
    let stripped = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("Bearer ") {
        trimmed[7..].trim_start()
    } else {
        trimmed
    };
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    #[expect(clippy::expect_used, reason = "test fixture")]
    pub(crate) fn llm_egress_policy() -> speedwave_runtime::api::managed_config::ManagedConfig {
        serde_json::from_str(r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#)
            .expect("policy fixture parses")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_client_rejects_authorization_in_custom_headers() {
        let r = build_llm_probe_client_with_auth(None, Some("Authorization: Bearer foo"));
        assert!(
            r.is_err(),
            "Authorization in custom_headers must be rejected"
        );
    }

    #[test]
    fn build_client_with_bearer_succeeds() {
        let r = build_llm_probe_client_with_auth(Some("sk-test"), None);
        assert!(r.is_ok());
    }

    #[test]
    fn build_client_with_multiline_custom_headers_succeeds() {
        let r = build_llm_probe_client_with_auth(None, Some("X-Foo: bar\nX-Baz: qux"));
        assert!(r.is_ok());
    }

    #[test]
    fn build_client_rejects_invalid_header_name() {
        let r = build_llm_probe_client_with_auth(None, Some("X Foo: bar"));
        assert!(r.is_err());
    }

    #[test]
    fn strip_bearer_prefix_handles_all_cases() {
        assert_eq!(strip_bearer_prefix("sk-test"), Some("sk-test".to_string()));
        assert_eq!(
            strip_bearer_prefix("Bearer sk-test"),
            Some("sk-test".to_string())
        );
        assert_eq!(
            strip_bearer_prefix("bearer sk-x"),
            Some("sk-x".to_string()),
            "case-insensitive"
        );
        assert_eq!(
            strip_bearer_prefix("  sk-trim  "),
            Some("sk-trim".to_string())
        );
        assert_eq!(strip_bearer_prefix(""), None);
        assert_eq!(strip_bearer_prefix("   "), None);
        assert_eq!(strip_bearer_prefix("Bearer"), Some("Bearer".to_string()));
    }
}
