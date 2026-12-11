use std::fmt;

use serde::{Deserialize, Serialize};

const MAX_ALLOWLIST_RULES: usize = 100;
const MAX_HOST_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;

/// What the agent may do in the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserLevel {
    /// Read the added tabs.
    #[default]
    View,
    /// Also load pages on allowed sites.
    Browse,
}

/// How the agent reaches a site that is not on the allowlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SitesMode {
    /// Only sites on the allowlist.
    #[default]
    List,
    /// The person approves each new site.
    Ask,
}

/// One allowlist rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteRule {
    /// Origin or wildcard.
    pub site: String,
    /// Whether the agent may build page addresses on the site.
    #[serde(default)]
    pub build_urls: bool,
}

/// Browser settings of a project.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserSettings {
    /// Level.
    pub level: BrowserLevel,
    /// Sites mode.
    pub sites: SitesMode,
    /// Allowlist.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowlist: Vec<SiteRule>,
    /// Whether the agent may take screenshots.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub screenshot: bool,
}

/// Settings that cannot be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidSettings {
    /// More rules than allowed.
    TooManyRules(usize),
    /// A rule whose site has no valid shape.
    InvalidSite(String),
}

impl fmt::Display for InvalidSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyRules(count) => write!(
                f,
                "The allowlist has {count} rules; at most {MAX_ALLOWLIST_RULES} are allowed."
            ),
            Self::InvalidSite(site) => write!(
                f,
                "\"{site}\" is not a site. Use an origin such as https://example.com or a \
                 wildcard such as *.example.com."
            ),
        }
    }
}

impl std::error::Error for InvalidSettings {}

impl BrowserSettings {
    /// Checks every rule.
    pub fn validate(&self) -> Result<(), InvalidSettings> {
        if self.allowlist.len() > MAX_ALLOWLIST_RULES {
            return Err(InvalidSettings::TooManyRules(self.allowlist.len()));
        }
        match self.allowlist.iter().find(|rule| !is_site(&rule.site)) {
            Some(rule) => Err(InvalidSettings::InvalidSite(rule.site.clone())),
            None => Ok(()),
        }
    }
}

/// The level that applies.
pub fn effective_level(level: BrowserLevel, read_only: bool) -> BrowserLevel {
    if read_only {
        BrowserLevel::View
    } else {
        level
    }
}

fn is_site(text: &str) -> bool {
    if let Some(domain) = text.strip_prefix("*.") {
        return domain.contains('.') && is_host(domain);
    }
    let Some(authority) = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
    else {
        return false;
    };
    match authority.split_once(':') {
        Some((host, port)) => is_host(host) && is_port(port),
        None => is_host(authority),
    }
}

fn is_host(host: &str) -> bool {
    host.len() <= MAX_HOST_BYTES
        && host.split('.').all(is_label)
        && host
            .rsplit('.')
            .next()
            .is_some_and(|last| !last.bytes().all(|b| b.is_ascii_digit()))
}

fn is_label(label: &str) -> bool {
    (1..=MAX_LABEL_BYTES).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_port(port: &str) -> bool {
    (1..=5).contains(&port.len())
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|n| (1..=65_535).contains(&n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_sites(sites: &[&str]) -> BrowserSettings {
        BrowserSettings {
            allowlist: sites
                .iter()
                .map(|site| SiteRule {
                    site: (*site).to_string(),
                    build_urls: false,
                })
                .collect(),
            ..BrowserSettings::default()
        }
    }

    fn invalid(settings: &BrowserSettings) -> InvalidSettings {
        match settings.validate() {
            Err(err) => err,
            Ok(()) => panic!("expected invalid settings"),
        }
    }

    #[test]
    fn the_defaults_are_view_list_no_rules_and_no_screenshots() {
        let settings = BrowserSettings::default();
        assert_eq!(settings.level, BrowserLevel::View);
        assert_eq!(settings.sites, SitesMode::List);
        assert!(settings.allowlist.is_empty());
        assert!(!settings.screenshot);
        assert_eq!(settings.validate(), Ok(()));
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let parsed: BrowserSettings = serde_json::from_str("{}").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(parsed, BrowserSettings::default());
        let parsed: BrowserSettings = serde_json::from_str(
            r#"{"level":"browse","allowlist":[{"site":"https://example.com"}]}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(parsed.level, BrowserLevel::Browse);
        assert!(!parsed.allowlist[0].build_urls);
    }

    #[test]
    fn settings_round_trip_through_json() {
        let settings = BrowserSettings {
            level: BrowserLevel::Browse,
            sites: SitesMode::Ask,
            allowlist: vec![SiteRule {
                site: "*.example.com".into(),
                build_urls: true,
            }],
            screenshot: true,
        };
        let json = serde_json::to_string(&settings).unwrap_or_default();
        assert_eq!(
            json,
            r#"{"level":"browse","sites":"ask","allowlist":[{"site":"*.example.com","build_urls":true}],"screenshot":true}"#
        );
        let back: BrowserSettings = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, settings);
        assert_eq!(
            serde_json::to_string(&BrowserSettings::default()).unwrap_or_default(),
            r#"{"level":"view","sites":"list"}"#
        );
    }

    #[test]
    fn unknown_values_are_refused() {
        for json in [
            r#"{"level":"click"}"#,
            r#"{"sites":"any"}"#,
            r#"{"allowlist":[{"site":"https://a.example","extra":1}]}"#,
        ] {
            assert!(
                serde_json::from_str::<BrowserSettings>(json).is_err(),
                "{json}"
            );
        }
    }

    #[test]
    fn origins_and_wildcards_are_sites() {
        for site in [
            "https://example.com",
            "http://example.com",
            "https://sub.example.com:8443",
            "http://localhost:3000",
            "https://xn--bcher-kva.example",
            "*.example.com",
            "*.co.uk",
            "https://a-b.example",
        ] {
            assert!(is_site(site), "{site}");
        }
    }

    #[test]
    fn anything_else_is_not_a_site() {
        for site in [
            "",
            "*",
            "*.",
            "*.com",
            "example.com",
            "ftp://example.com",
            "https://",
            "https://Example.com",
            "https://example.com/",
            "https://example.com/path",
            "https://example.com?q=1",
            "https://example.com#top",
            "https://user@example.com",
            "https://example.com:0",
            "https://example.com:65536",
            "https://example.com:",
            "https://example..com",
            "https://example.com.",
            "https://-example.com",
            "https://exa_mple.com",
            "https://127.0.0.1",
            "http://192.168.1.10:8080",
            "*.10.0.0.1",
            "https://[::1]",
            "*.*.example.com",
            "https://żółw.example",
            "https://*.example.com",
        ] {
            assert!(!is_site(site), "{site}");
        }
        assert!(!is_site(&format!("https://{}.example", "a".repeat(64))));
        assert!(is_site(&format!("https://{}.example", "a".repeat(63))));
    }

    #[test]
    fn validation_names_the_first_invalid_rule() {
        let settings = with_sites(&["https://ok.example", "https://bad.example/x", "nope"]);
        let err = invalid(&settings);
        assert_eq!(
            err,
            InvalidSettings::InvalidSite("https://bad.example/x".into())
        );
        assert!(err.to_string().contains("\"https://bad.example/x\""));
    }

    #[test]
    fn at_most_a_hundred_rules_are_stored() {
        let sites: Vec<String> = (0..=100).map(|i| format!("https://s{i}.example")).collect();
        let refs: Vec<&str> = sites.iter().map(String::as_str).collect();
        assert_eq!(with_sites(&refs[..100]).validate(), Ok(()));
        let err = invalid(&with_sites(&refs));
        assert_eq!(err, InvalidSettings::TooManyRules(101));
        assert!(err.to_string().contains("at most 100"));
    }

    #[test]
    fn read_only_makes_the_level_view() {
        assert_eq!(
            effective_level(BrowserLevel::Browse, true),
            BrowserLevel::View
        );
        assert_eq!(
            effective_level(BrowserLevel::View, true),
            BrowserLevel::View
        );
        assert_eq!(
            effective_level(BrowserLevel::Browse, false),
            BrowserLevel::Browse
        );
        assert_eq!(
            effective_level(BrowserLevel::View, false),
            BrowserLevel::View
        );
    }
}
