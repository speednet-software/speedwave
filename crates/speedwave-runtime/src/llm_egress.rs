use schemars::JsonSchema;
use serde::de::IgnoredAny;
use serde::Deserialize;
use std::collections::BTreeMap;

const RESERVED_HEADER_NAMES: [&str; 12] = [
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "anthropic-version",
    "authorization",
    "x-api-key",
];

#[derive(Deserialize, JsonSchema)]
struct RawLlmEgress {
    anthropic_base_url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    project_header: Option<String>,
    #[serde(flatten)]
    #[schemars(skip)]
    ignored: BTreeMap<String, IgnoredAny>,
}

/// Gateway of the organization for the Anthropic route.
#[derive(Clone, JsonSchema)]
#[schemars(with = "RawLlmEgress")]
pub(crate) struct LlmEgress {
    base_url: String,
    headers: BTreeMap<String, String>,
    project_header: Option<String>,
    ignored_fields: Vec<String>,
}

const MALFORMED: &str = "llm_egress is malformed: expected anthropic_base_url (string), \
                         headers (map of strings) and project_header (string), each at most once";

impl<'de> Deserialize<'de> for LlmEgress {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawLlmEgress::deserialize(deserializer)
            .map_err(|_| <D::Error as serde::de::Error>::custom(MALFORMED))?;
        Self::try_from(raw).map_err(<D::Error as serde::de::Error>::custom)
    }
}

impl TryFrom<RawLlmEgress> for LlmEgress {
    type Error = String;

    fn try_from(raw: RawLlmEgress) -> Result<Self, Self::Error> {
        let base_url = normalized_base_url(&raw.anthropic_base_url)?;
        for (name, value) in &raw.headers {
            validate_header_name(name).map_err(|e| format!("llm_egress.headers: {e}"))?;
            if value.chars().any(char::is_control) {
                return Err(format!(
                    "llm_egress.headers: value of {name:?} contains a control character"
                ));
            }
        }
        if let Some(name) = &raw.project_header {
            validate_header_name(name).map_err(|e| format!("llm_egress.project_header: {e}"))?;
        }
        Ok(Self {
            base_url,
            headers: raw.headers,
            project_header: raw.project_header,
            ignored_fields: raw.ignored.into_keys().collect(),
        })
    }
}

impl LlmEgress {
    pub(crate) fn require_https_unless(&self, allow_http: bool) -> anyhow::Result<()> {
        if !allow_http && self.base_url.starts_with("http://") {
            anyhow::bail!("llm_egress.anthropic_base_url must use https://");
        }
        Ok(())
    }

    pub(crate) fn base_url(&self) -> &str {
        &self.base_url
    }

    pub(crate) fn route_headers(&self, project: &str) -> BTreeMap<String, String> {
        let mut headers = self.headers.clone();
        if let Some(name) = &self.project_header {
            headers.insert(name.clone(), project.to_string());
        }
        headers
    }

    pub(crate) fn ignored_fields(&self) -> &[String] {
        &self.ignored_fields
    }
}

impl std::fmt::Debug for LlmEgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmEgress")
            .field("base_url", &self.base_url)
            .field("header_names", &self.headers.keys().collect::<Vec<_>>())
            .field("project_header", &self.project_header)
            .field("ignored_fields", &self.ignored_fields)
            .finish()
    }
}

fn normalized_base_url(raw: &str) -> Result<String, String> {
    let parsed = crate::url_validation::parse_http_url_no_creds(raw)
        .map_err(|e| format!("llm_egress.anthropic_base_url: {e}"))?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("llm_egress.anthropic_base_url must not contain a query or fragment".into());
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

fn validate_header_name(name: &str) -> Result<(), String> {
    let is_token_char = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    if name.is_empty() || !name.chars().all(is_token_char) {
        return Err(format!("{name:?} is not a valid header name"));
    }
    if RESERVED_HEADER_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
    {
        return Err(format!("header name {name:?} is reserved"));
    }
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<LlmEgress, serde_json::Error> {
        serde_json::from_str(json)
    }

    fn with_url(url: &str) -> String {
        format!(r#"{{"anthropic_base_url":"{url}"}}"#)
    }

    fn with_headers(headers: &str) -> String {
        format!(r#"{{"anthropic_base_url":"https://gw.example/anthropic","headers":{headers}}}"#)
    }

    #[test]
    fn base_url_keeps_its_path_prefix() {
        let egress = parse(&with_url("https://gw.example/api/ai-egress/anthropic")).unwrap();
        assert_eq!(
            egress.base_url(),
            "https://gw.example/api/ai-egress/anthropic"
        );
    }

    #[test]
    fn trailing_slashes_are_dropped_so_the_proxy_never_joins_with_a_double_slash() {
        for raw in [
            "https://gw.example/anthropic/",
            "https://gw.example/anthropic",
        ] {
            assert_eq!(
                parse(&with_url(raw)).unwrap().base_url(),
                "https://gw.example/anthropic"
            );
        }
        assert_eq!(
            parse(&with_url("https://gw.example/")).unwrap().base_url(),
            "https://gw.example"
        );
    }

    #[test]
    fn missing_base_url_is_an_error() {
        assert!(parse(r#"{"headers":{}}"#).is_err());
    }

    #[test]
    fn a_non_url_and_foreign_schemes_are_errors() {
        for raw in [
            "not a url",
            "ftp://x",
            "file:///etc/passwd",
            "gateway.example",
        ] {
            assert!(parse(&with_url(raw)).is_err(), "{raw}");
        }
    }

    #[test]
    fn credentials_query_and_fragment_in_the_base_url_are_errors() {
        for raw in [
            "https://user:pass@gw.example/a",
            "https://gw.example/a?x=1",
            "https://gw.example/a#frag",
        ] {
            assert!(parse(&with_url(raw)).is_err(), "{raw}");
        }
    }

    #[test]
    fn reserved_header_names_are_errors_in_any_case() {
        for name in RESERVED_HEADER_NAMES {
            for spelled in [name.to_string(), name.to_ascii_uppercase()] {
                let json = with_headers(&format!(r#"{{"{spelled}":"v"}}"#));
                assert!(parse(&json).is_err(), "{spelled}");
            }
        }
    }

    #[test]
    fn project_header_follows_the_same_name_rules() {
        for name in ["Authorization", "x-api-key", "Host", "", "bad name"] {
            let json = format!(
                r#"{{"anthropic_base_url":"https://gw.example/a","project_header":"{name}"}}"#
            );
            assert!(parse(&json).is_err(), "{name:?}");
        }
    }

    #[test]
    fn invalid_header_names_are_errors() {
        for name in ["", "two words", "colon:name", "nl\\n"] {
            let json = with_headers(&format!(r#"{{"{name}":"v"}}"#));
            assert!(parse(&json).is_err(), "{name:?}");
        }
    }

    #[test]
    fn header_values_with_cr_or_lf_are_errors() {
        for value in ["a\\rb", "a\\nb", "a\\r\\nX-Injected: 1"] {
            let json = with_headers(&format!(r#"{{"X-Token":"{value}"}}"#));
            assert!(parse(&json).is_err(), "{value:?}");
        }
    }

    #[test]
    fn route_headers_add_the_project_name_under_the_project_header() {
        let egress = parse(
            r#"{"anthropic_base_url":"https://gw.example/a","headers":{"X-Host-Token":"T"},"project_header":"X-Project"}"#,
        )
        .unwrap();
        let headers = egress.route_headers("acme");
        assert_eq!(headers["X-Host-Token"], "T");
        assert_eq!(headers["X-Project"], "acme");
        assert_eq!(headers.len(), 2);
    }

    #[test]
    fn route_headers_without_a_project_header_carry_no_project_name() {
        let egress = parse(&with_url("https://gw.example/a")).unwrap();
        assert!(egress.route_headers("acme").is_empty());
    }

    #[test]
    fn unknown_fields_are_collected_by_name_and_do_not_fail_the_parse() {
        let egress = parse(
            r#"{"anthropic_base_url":"https://gw.example/a","claude_env":{"ANTHROPIC_MODEL":"m"},"ca_certs":[]}"#,
        )
        .unwrap();
        assert_eq!(egress.ignored_fields(), ["ca_certs", "claude_env"]);
    }

    #[test]
    fn a_repeated_headers_key_is_an_error_that_shows_no_header_value() {
        let json = r#"{"anthropic_base_url":"https://gw.example/a","headers":{"X-Token":"TOKEN_SECRET"},"headers":{}}"#;
        let error = parse(json).unwrap_err().to_string();
        assert!(!error.contains("TOKEN_SECRET"), "{error}");
    }

    #[test]
    fn debug_shows_header_names_and_never_their_values() {
        let egress = parse(&with_headers(r#"{"X-Auditor-Host-Token":"TOKEN_HOSTA"}"#)).unwrap();
        let shown = format!("{egress:?}");
        assert!(shown.contains("X-Auditor-Host-Token"), "{shown}");
        assert!(!shown.contains("TOKEN_HOSTA"), "{shown}");
    }
}
