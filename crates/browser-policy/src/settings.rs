use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use speedwave_browser_protocol::{denied, Origin, Site, SitesMode, SitesPolicy, MAX_SITE_RULES};

use crate::decide::{screenshot_access, ScreenshotAccess};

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

/// One allowlist rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteRule {
    /// Origin or wildcard.
    pub site: String,
    /// The agent may build page addresses.
    #[serde(default)]
    pub build_urls: bool,
}

/// Browser settings of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserSettings {
    /// Level.
    pub level: BrowserLevel,
    /// Sites mode.
    pub sites: SitesMode,
    /// Allowlist.
    pub allowlist: Vec<SiteRule>,
    /// Screenshots allowed.
    pub screenshot: bool,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            level: BrowserLevel::Browse,
            sites: SitesMode::Ask,
            allowlist: Vec::new(),
            screenshot: true,
        }
    }
}

/// Settings that cannot be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidSettings {
    /// More rules than allowed.
    TooManyRules(usize),
    /// A rule whose site has no valid shape.
    InvalidSite(String),
    /// A wildcard with no registrable domain.
    PublicSuffix(String),
    /// A site on the fixed denylist.
    DeniedSite(String),
    /// A wildcard that lets the agent build addresses.
    BuildUrlsOnWildcard(String),
    /// A site listed twice.
    DuplicateSite(String),
}

impl fmt::Display for InvalidSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyRules(count) => write!(
                f,
                "The allowlist has {count} rules; at most {MAX_SITE_RULES} are allowed."
            ),
            Self::InvalidSite(site) => write!(
                f,
                "\"{site}\" is not a site. Use an origin such as https://example.com or a \
                 wildcard such as *.example.com."
            ),
            Self::PublicSuffix(site) => write!(
                f,
                "\"{site}\" covers a public suffix that many unrelated owners share. Use a \
                 wildcard below a domain one owner controls, such as *.example.com."
            ),
            Self::DeniedSite(site) => write!(
                f,
                "\"{site}\" is a site Speedwave never opens (extension stores, password \
                 managers, account and sign-in pages, the Google Workspace admin \
                 console)."
            ),
            Self::BuildUrlsOnWildcard(site) => write!(
                f,
                "\"{site}\" is a wildcard. The agent can build page addresses only for an \
                 exact site address."
            ),
            Self::DuplicateSite(site) => write!(f, "\"{site}\" is on the allowlist twice."),
        }
    }
}

impl std::error::Error for InvalidSettings {}

impl BrowserSettings {
    /// Checks every rule.
    pub fn validate(&self) -> Result<(), InvalidSettings> {
        if self.allowlist.len() > MAX_SITE_RULES {
            return Err(InvalidSettings::TooManyRules(self.allowlist.len()));
        }
        for rule in &self.allowlist {
            check_rule(rule)?;
        }
        let mut seen = HashSet::new();
        match self
            .allowlist
            .iter()
            .find(|rule| !seen.insert(rule.site.as_str()))
        {
            Some(rule) => Err(InvalidSettings::DuplicateSite(rule.site.clone())),
            None => Ok(()),
        }
    }

    /// Adds an origin the person approved in ask mode.
    pub fn approve(&mut self, origin: &Origin) -> bool {
        let allowed = SitesPolicy {
            mode: self.sites,
            rules: self
                .allowlist
                .iter()
                .filter_map(|rule| check_rule(rule).ok())
                .collect(),
        }
        .allows(origin);
        let rule = SiteRule {
            site: origin.as_str().to_string(),
            build_urls: false,
        };
        let fits = self.sites == SitesMode::Ask
            && !allowed
            && self.allowlist.len() < MAX_SITE_RULES
            && check_rule(&rule).is_ok();
        if fits {
            self.allowlist.push(rule);
        }
        fits
    }

    /// These settings under the project's PII policy.
    pub fn under_pii_policy(mut self, active: bool) -> Self {
        self.screenshot = screenshot_access(self.screenshot, active) == ScreenshotAccess::Enabled;
        self
    }
}

/// Why the integration is read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadOnlyCause {
    /// Managed config.
    Organization,
    /// Project read-only mode.
    Project,
    /// Integration access.
    Integration,
}

/// The cause that applies.
pub fn read_only_cause(
    organization: bool,
    project: bool,
    integration: bool,
) -> Option<ReadOnlyCause> {
    if organization {
        Some(ReadOnlyCause::Organization)
    } else if project {
        Some(ReadOnlyCause::Project)
    } else if integration {
        Some(ReadOnlyCause::Integration)
    } else {
        None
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

pub(crate) fn check_rule(rule: &SiteRule) -> Result<Site, InvalidSettings> {
    let named = |make: fn(String) -> InvalidSettings| make(rule.site.clone());
    let site = Site::new(rule.site.as_str()).map_err(|_| named(InvalidSettings::InvalidSite))?;
    let host = match site.wildcard_domain() {
        Some(domain) => {
            if psl::domain_str(domain).is_none() {
                return Err(named(InvalidSettings::PublicSuffix));
            }
            if rule.build_urls {
                return Err(named(InvalidSettings::BuildUrlsOnWildcard));
            }
            format!("https://{domain}")
        }
        None => site.as_str().to_string(),
    };
    match Origin::new(host) {
        Ok(origin) if !denied(&origin) => Ok(site),
        _ => Err(named(InvalidSettings::DeniedSite)),
    }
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
    fn the_defaults_are_browse_ask_no_rules_and_screenshots() {
        let settings = BrowserSettings::default();
        assert_eq!(settings.level, BrowserLevel::Browse);
        assert_eq!(settings.sites, SitesMode::Ask);
        assert!(settings.allowlist.is_empty());
        assert!(settings.screenshot);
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
            r#"{"level":"browse","sites":"ask","allowlist":[],"screenshot":true}"#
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

    fn rule(site: &str, build_urls: bool) -> BrowserSettings {
        BrowserSettings {
            allowlist: vec![SiteRule {
                site: site.into(),
                build_urls,
            }],
            ..BrowserSettings::default()
        }
    }

    #[test]
    fn origins_and_wildcards_below_a_registrable_domain_are_stored() {
        for site in [
            "https://example.com",
            "http://example.com",
            "https://sub.example.com:8443",
            "http://localhost:3000",
            "https://xn--bcher-kva.example",
            "*.example.com",
            "*.atlassian.net",
            "*.speednet.pl",
            "*.example.co.uk",
            "*.google.com",
        ] {
            assert_eq!(with_sites(&[site]).validate(), Ok(()), "{site}");
        }
    }

    #[test]
    fn a_site_of_the_wrong_shape_is_refused_through_the_protocol_rule() {
        for site in [
            "",
            "*",
            "example.com",
            "https://Example.com",
            "https://example.com/path",
            "https://example.com:443",
            "http://example.com:80",
            "https://127.0.0.1",
            "https://*.example.com",
        ] {
            assert_eq!(
                with_sites(&[site]).validate(),
                Err(InvalidSettings::InvalidSite(site.into())),
                "{site}"
            );
        }
    }

    #[test]
    fn a_wildcard_over_a_public_suffix_is_refused() {
        for site in ["*.co.uk", "*.github.io", "*.com.pl", "*.blogspot.com"] {
            let err = invalid(&with_sites(&[site]));
            assert_eq!(err, InvalidSettings::PublicSuffix(site.into()), "{site}");
            assert!(err.to_string().contains(&format!("\"{site}\"")));
            assert!(err.to_string().contains("public suffix"));
        }
        for site in ["*.com", "*.pl"] {
            assert!(with_sites(&[site]).validate().is_err(), "{site}");
        }
    }

    #[test]
    fn a_site_on_the_fixed_denylist_is_refused() {
        for site in [
            "https://accounts.google.com",
            "http://chromewebstore.google.com:8080",
            "https://my.1password.com",
            "*.1password.com",
            "*.lastpass.com",
            "*.accounts.google.com",
            "https://admin.google.com",
        ] {
            let err = invalid(&with_sites(&[site]));
            assert_eq!(err, InvalidSettings::DeniedSite(site.into()), "{site}");
            assert!(err.to_string().contains("never opens"));
        }
    }

    #[test]
    fn building_addresses_is_allowed_only_for_an_exact_site() {
        assert_eq!(rule("https://jira.example.com", true).validate(), Ok(()));
        assert_eq!(rule("*.example.com", false).validate(), Ok(()));
        let err = invalid(&rule("*.example.com", true));
        assert_eq!(
            err,
            InvalidSettings::BuildUrlsOnWildcard("*.example.com".into())
        );
        assert!(err.to_string().contains("only for an exact site address"));
    }

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn an_ask_mode_approval_adds_an_exact_rule_without_built_addresses() {
        let mut settings = BrowserSettings {
            sites: SitesMode::Ask,
            ..with_sites(&["*.example.com"])
        };
        assert!(settings.approve(&origin("https://new.test")));
        assert_eq!(
            settings.allowlist.last(),
            Some(&SiteRule {
                site: "https://new.test".into(),
                build_urls: false,
            })
        );
        assert_eq!(settings.validate(), Ok(()));
        assert!(
            !settings.approve(&origin("https://new.test")),
            "already there"
        );
        assert!(
            !settings.approve(&origin("https://docs.example.com")),
            "a wildcard allows it already"
        );
        assert!(!settings.approve(&origin("https://accounts.google.com")));
        assert!(!settings.approve(&origin(
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda"
        )));
        assert!(!settings.approve(&origin("http://[::1]:3000")));
        assert_eq!(settings.allowlist.len(), 2);
    }

    #[test]
    fn an_approval_outside_ask_mode_or_over_the_limit_adds_nothing() {
        let mut list = BrowserSettings {
            sites: SitesMode::List,
            ..with_sites(&[])
        };
        assert!(!list.approve(&origin("https://new.test")));
        assert!(list.allowlist.is_empty());
        let sites: Vec<String> = (0..MAX_SITE_RULES)
            .map(|i| format!("https://s{i}.example"))
            .collect();
        let refs: Vec<&str> = sites.iter().map(String::as_str).collect();
        let mut full = BrowserSettings {
            sites: SitesMode::Ask,
            ..with_sites(&refs)
        };
        assert!(!full.approve(&origin("https://new.test")));
        assert_eq!(full.allowlist.len(), MAX_SITE_RULES);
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
        let sites: Vec<String> = (0..=MAX_SITE_RULES)
            .map(|i| format!("https://s{i}.example"))
            .collect();
        let refs: Vec<&str> = sites.iter().map(String::as_str).collect();
        assert_eq!(with_sites(&refs[..MAX_SITE_RULES]).validate(), Ok(()));
        let err = invalid(&with_sites(&refs));
        assert_eq!(err, InvalidSettings::TooManyRules(MAX_SITE_RULES + 1));
        assert!(err.to_string().contains("at most 100"));
    }

    #[test]
    fn a_site_listed_twice_is_refused() {
        let err = invalid(&with_sites(&[
            "https://a.example",
            "*.b.example",
            "https://a.example",
        ]));
        assert_eq!(
            err,
            InvalidSettings::DuplicateSite("https://a.example".into())
        );
        assert!(err.to_string().contains("\"https://a.example\""));
        assert_eq!(
            with_sites(&["https://a.example", "http://a.example"]).validate(),
            Ok(())
        );
    }

    #[test]
    fn an_active_pii_policy_turns_screenshots_off() {
        let shots = BrowserSettings {
            screenshot: true,
            ..with_sites(&["https://a.example"])
        };
        let guarded = shots.clone().under_pii_policy(true);
        assert!(!guarded.screenshot);
        assert_eq!(guarded.allowlist, shots.allowlist);
        assert_eq!(shots.clone().under_pii_policy(false), shots);
    }

    #[test]
    fn the_organization_wins_over_the_project_over_the_integration() {
        assert_eq!(read_only_cause(false, false, false), None);
        assert_eq!(
            read_only_cause(true, true, true),
            Some(ReadOnlyCause::Organization)
        );
        assert_eq!(
            read_only_cause(false, true, true),
            Some(ReadOnlyCause::Project)
        );
        assert_eq!(
            read_only_cause(false, false, true),
            Some(ReadOnlyCause::Integration)
        );
        assert_eq!(
            serde_json::to_string(&ReadOnlyCause::Organization).unwrap_or_default(),
            r#""organization""#
        );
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
