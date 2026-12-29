use std::collections::HashSet;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use speedwave_browser_protocol::{
    denied, Origin, PagePattern, Site, SitesMode, SitesPolicy, MAX_SITE_RULES,
};
use url::Url;

use crate::decide::{screenshot_access, ScreenshotAccess};

pub(crate) const MAX_SENSITIVE_PAGES: usize = 100;

type RuleConflict = fn(String) -> InvalidSettings;

/// What the agent may do in the browser.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BrowserLevel {
    /// Read the added tabs.
    View,
    /// Also load pages on allowed sites.
    Browse,
    /// Browse and act.
    Act,
}

/// Which actions ask for consent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConsentMode {
    /// Careful.
    #[default]
    Careful,
    /// Relaxed.
    Relaxed,
}

/// A sensitive page pattern.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct SensitivePage(PagePattern);

/// One allowlist rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteRule {
    /// Origin or wildcard.
    pub site: String,
    /// The agent may build page addresses.
    #[serde(default)]
    pub build_urls: bool,
    /// Trusted.
    #[serde(default)]
    pub trusted: bool,
    /// The agent works from screenshots.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub work_from_screenshots: bool,
}

/// An address of the allowlist stored as its origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShortenedSite {
    /// The stored origin.
    pub site: String,
    /// The address had a path, a query or a fragment.
    pub path_dropped: bool,
}

/// Browser settings of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    /// Consent mode.
    pub consent: ConsentMode,
    /// Sensitive page patterns.
    pub sensitive_pages: Vec<SensitivePage>,
    /// Show what the agent does.
    pub show_actions: bool,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            level: BrowserLevel::Browse,
            sites: SitesMode::Ask,
            allowlist: Vec::new(),
            screenshot: false,
            consent: ConsentMode::Careful,
            sensitive_pages: Vec::new(),
            show_actions: true,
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
    /// A wildcard marked trusted.
    TrustedOnWildcard(String),
    /// More sensitive pages than allowed.
    TooManySensitivePages(usize),
    /// A sensitive page with no valid shape.
    InvalidSensitivePage(String),
    /// A sensitive page listed twice.
    DuplicateSensitivePage(String),
    /// A level above the organization's highest.
    LevelAboveOrganization(BrowserLevel),
    /// Relaxed consent the organization does not allow.
    RelaxedLockedByOrganization,
    /// A trusted site the organization does not allow.
    TrustedLockedByOrganization(String),
    /// A wildcard that works from screenshots.
    ScreenshotsOnWildcard(String),
    /// A trusted site that works from screenshots.
    ScreenshotsOnTrustedSite(String),
    /// Working from screenshots the organization does not allow.
    ScreenshotsLockedByOrganization(String),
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
            Self::TrustedOnWildcard(site) => write!(
                f,
                "\"{site}\" is a wildcard. The agent can act without asking only on an exact \
                 site address."
            ),
            Self::TooManySensitivePages(count) => write!(
                f,
                "The sensitive pages list has {count} patterns; at most \
                 {MAX_SENSITIVE_PAGES} are allowed."
            ),
            Self::InvalidSensitivePage(page) => write!(
                f,
                "\"{page}\" is not a page pattern. Use a host or a wildcard with an optional \
                 path, such as gitlab.example.com/-/user_settings/* or *.example.com/admin/*."
            ),
            Self::DuplicateSensitivePage(page) => {
                write!(f, "\"{page}\" is on the sensitive pages list twice.")
            }
            Self::LevelAboveOrganization(level) => write!(
                f,
                "Your organization allows the agent at most the {} level.",
                level_label(*level)
            ),
            Self::RelaxedLockedByOrganization => {
                write!(
                    f,
                    "Your organization does not allow the relaxed consent mode."
                )
            }
            Self::TrustedLockedByOrganization(site) => write!(
                f,
                "Your organization does not allow trusted sites, so \"{site}\" cannot be \
                 trusted."
            ),
            Self::ScreenshotsOnWildcard(site) => write!(
                f,
                "\"{site}\" is a wildcard. The agent can work from screenshots only on an \
                 exact site address."
            ),
            Self::ScreenshotsOnTrustedSite(site) => write!(
                f,
                "\"{site}\" is trusted. On a site where the agent works from screenshots it \
                 asks before every change, so the site cannot be trusted as well."
            ),
            Self::ScreenshotsLockedByOrganization(site) => write!(
                f,
                "Your organization does not allow working from screenshots, so it cannot be \
                 turned on for \"{site}\"."
            ),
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
        if let Some(rule) = self
            .allowlist
            .iter()
            .find(|rule| !seen.insert(rule.site.as_str()))
        {
            return Err(InvalidSettings::DuplicateSite(rule.site.clone()));
        }
        check_sensitive_pages(&self.sensitive_pages)
    }

    /// Stores every address of the allowlist as its origin.
    pub fn sites_as_origins(mut self) -> (Self, Vec<ShortenedSite>) {
        let mut shortened = Vec::new();
        for rule in &mut self.allowlist {
            if let Some(site) = address_origin(&rule.site) {
                rule.site.clone_from(&site.site);
                shortened.push(site);
            }
        }
        (self, shortened)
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
            trusted: false,
            work_from_screenshots: false,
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
        if active {
            for rule in &mut self.allowlist {
                rule.work_from_screenshots = false;
            }
        }
        self
    }
}

impl SensitivePage {
    /// Checks the shape of a pattern.
    pub fn new(text: &str) -> Result<Self, InvalidSettings> {
        PagePattern::new(text)
            .map(Self)
            .map_err(|_| InvalidSettings::InvalidSensitivePage(text.to_string()))
    }

    /// The pattern text.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub(crate) fn pattern(&self) -> &PagePattern {
        &self.0
    }
}

impl TryFrom<String> for SensitivePage {
    type Error = InvalidSettings;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::new(&text)
    }
}

impl From<SensitivePage> for String {
    fn from(page: SensitivePage) -> Self {
        page.0.as_str().to_string()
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

pub(crate) fn effective_level(level: BrowserLevel, read_only: bool) -> BrowserLevel {
    if read_only {
        BrowserLevel::View
    } else {
        level
    }
}

fn level_label(level: BrowserLevel) -> &'static str {
    match level {
        BrowserLevel::View => "View only",
        BrowserLevel::Browse => "Browse",
        BrowserLevel::Act => "Browse and act",
    }
}

fn address_origin(text: &str) -> Option<ShortenedSite> {
    if Site::new(text).is_ok() {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let web = matches!(url.scheme(), "http" | "https");
    if !web || !url.username().is_empty() || url.password().is_some() || url.host().is_none() {
        return None;
    }
    let site = url.origin().ascii_serialization();
    let path_dropped = url.path() != "/" || url.query().is_some() || url.fragment().is_some();
    (site != text).then_some(ShortenedSite { site, path_dropped })
}

pub(crate) fn check_rule(rule: &SiteRule) -> Result<Site, InvalidSettings> {
    let site = Site::new(rule.site.as_str())
        .map_err(|_| InvalidSettings::InvalidSite(rule.site.clone()))?;
    match rule_conflict(rule, &site) {
        Some(make) => Err(make(rule.site.clone())),
        None => Ok(site),
    }
}

fn rule_conflict(rule: &SiteRule, site: &Site) -> Option<RuleConflict> {
    let conflict: Option<RuleConflict> = match site.wildcard_domain() {
        Some(domain) => wildcard_conflict(rule, domain),
        None if rule.trusted && rule.work_from_screenshots => {
            Some(InvalidSettings::ScreenshotsOnTrustedSite)
        }
        None => None,
    };
    conflict.or_else(|| denied_site(site).then_some(InvalidSettings::DeniedSite as RuleConflict))
}

fn wildcard_conflict(rule: &SiteRule, domain: &str) -> Option<RuleConflict> {
    let conflicts: [(bool, RuleConflict); 4] = [
        (
            psl::domain_str(domain).is_none(),
            InvalidSettings::PublicSuffix,
        ),
        (rule.build_urls, InvalidSettings::BuildUrlsOnWildcard),
        (rule.trusted, InvalidSettings::TrustedOnWildcard),
        (
            rule.work_from_screenshots,
            InvalidSettings::ScreenshotsOnWildcard,
        ),
    ];
    conflicts
        .into_iter()
        .find_map(|(conflict, make)| conflict.then_some(make))
}

fn denied_site(site: &Site) -> bool {
    let host = site.wildcard_domain().map_or_else(
        || site.as_str().to_string(),
        |domain| format!("https://{domain}"),
    );
    Origin::new(host).map_or(true, |origin| denied(&origin))
}

pub(crate) fn check_sensitive_pages(pages: &[SensitivePage]) -> Result<(), InvalidSettings> {
    if pages.len() > MAX_SENSITIVE_PAGES {
        return Err(InvalidSettings::TooManySensitivePages(pages.len()));
    }
    let mut seen = HashSet::new();
    match pages.iter().find(|page| !seen.insert(*page)) {
        Some(page) => Err(InvalidSettings::DuplicateSensitivePage(
            page.as_str().to_string(),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_browser_protocol::MAX_PAGE_PATTERN_CHARS;

    fn with_sites(sites: &[&str]) -> BrowserSettings {
        BrowserSettings {
            allowlist: sites
                .iter()
                .map(|site| SiteRule {
                    site: (*site).to_string(),
                    build_urls: false,
                    trusted: false,
                    work_from_screenshots: false,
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
    fn the_defaults_are_browse_ask_no_rules_and_no_screenshots() {
        let settings = BrowserSettings::default();
        assert_eq!(settings.level, BrowserLevel::Browse);
        assert_eq!(settings.sites, SitesMode::Ask);
        assert!(settings.allowlist.is_empty());
        assert!(!settings.screenshot);
        assert_eq!(settings.validate(), Ok(()));
    }

    #[test]
    fn screenshots_stay_off_without_the_field_and_a_stored_value_wins() {
        let parse = |json: &str| -> BrowserSettings {
            serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"))
        };
        assert!(!parse(r#"{"level":"act","sites":"ask","allowlist":[]}"#).screenshot);
        assert!(parse(r#"{"screenshot":true}"#).screenshot);
        assert!(!parse(r#"{"screenshot":false}"#).screenshot);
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
                trusted: false,
                work_from_screenshots: false,
            }],
            screenshot: true,
            ..BrowserSettings::default()
        };
        let json = serde_json::to_string(&settings).unwrap_or_default();
        assert_eq!(
            json,
            r#"{"level":"browse","sites":"ask","allowlist":[{"site":"*.example.com","build_urls":true,"trusted":false}],"screenshot":true,"consent":"careful","sensitive_pages":[],"show_actions":true}"#
        );
        let back: BrowserSettings = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, settings);
        assert_eq!(
            serde_json::to_string(&BrowserSettings::default()).unwrap_or_default(),
            r#"{"level":"browse","sites":"ask","allowlist":[],"screenshot":false,"consent":"careful","sensitive_pages":[],"show_actions":true}"#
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
                trusted: false,
                work_from_screenshots: false,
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
                trusted: false,
                work_from_screenshots: false,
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

    fn stored(sites: &[&str]) -> (Vec<String>, Vec<ShortenedSite>) {
        let (settings, shortened) = with_sites(sites).sites_as_origins();
        let stored = settings
            .allowlist
            .into_iter()
            .map(|rule| rule.site)
            .collect();
        (stored, shortened)
    }

    #[test]
    fn a_pasted_address_is_stored_as_its_origin() {
        let (sites, shortened) = stored(&[
            "https://www.r-gol.com/",
            "https://www.r-gol.com/buty?x=1#a",
            "https://shop.example?x=1",
            "http://localhost:3000/#top",
        ]);
        assert_eq!(
            sites,
            [
                "https://www.r-gol.com",
                "https://www.r-gol.com",
                "https://shop.example",
                "http://localhost:3000",
            ]
        );
        assert_eq!(
            shortened,
            [
                ShortenedSite {
                    site: "https://www.r-gol.com".into(),
                    path_dropped: false,
                },
                ShortenedSite {
                    site: "https://www.r-gol.com".into(),
                    path_dropped: true,
                },
                ShortenedSite {
                    site: "https://shop.example".into(),
                    path_dropped: true,
                },
                ShortenedSite {
                    site: "http://localhost:3000".into(),
                    path_dropped: true,
                },
            ]
        );
    }

    #[test]
    fn origins_wildcards_and_text_that_is_not_an_address_are_left_as_entered() {
        let entered = [
            "https://www.r-gol.com",
            "*.example.com",
            "*.co.uk",
            "example.com/path",
            "ftp://example.com/",
            "",
        ];
        let (sites, shortened) = stored(&entered);
        assert_eq!(sites, entered);
        assert_eq!(shortened, []);
    }

    #[test]
    fn an_address_with_a_user_or_password_is_refused_not_stripped() {
        for site in [
            "https://user:pass@www.r-gol.com/",
            "https://user@www.r-gol.com",
        ] {
            let (settings, shortened) = with_sites(&[site]).sites_as_origins();
            assert_eq!(shortened, [], "{site}");
            assert_eq!(
                settings.validate(),
                Err(InvalidSettings::InvalidSite(site.into())),
                "{site}"
            );
        }
    }

    #[test]
    fn a_shortened_address_meets_the_denylist_and_the_duplicate_check() {
        let (settings, _) =
            with_sites(&["https://accounts.google.com/signin?x=1"]).sites_as_origins();
        assert_eq!(
            settings.validate(),
            Err(InvalidSettings::DeniedSite(
                "https://accounts.google.com".into()
            ))
        );
        let (settings, _) =
            with_sites(&["https://www.r-gol.com", "https://www.r-gol.com/buty"]).sites_as_origins();
        assert_eq!(
            settings.validate(),
            Err(InvalidSettings::DuplicateSite(
                "https://www.r-gol.com".into()
            ))
        );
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
    fn the_act_level_is_stored_but_never_the_default_and_levels_are_ordered() {
        let parsed: BrowserSettings =
            serde_json::from_str(r#"{"level":"act"}"#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(parsed.level, BrowserLevel::Act);
        assert_ne!(BrowserSettings::default().level, BrowserLevel::Act);
        assert!(BrowserLevel::View < BrowserLevel::Browse);
        assert!(BrowserLevel::Browse < BrowserLevel::Act);
        assert_eq!(effective_level(BrowserLevel::Act, true), BrowserLevel::View);
        assert_eq!(effective_level(BrowserLevel::Act, false), BrowserLevel::Act);
    }

    #[test]
    fn the_act_settings_default_to_careful_untrusted_no_pages_and_shown_actions() {
        let settings = BrowserSettings::default();
        assert_eq!(settings.consent, ConsentMode::Careful);
        assert!(settings.sensitive_pages.is_empty());
        assert!(settings.show_actions);
        let parsed: BrowserSettings = serde_json::from_str(
            r#"{"level":"browse","sites":"ask","allowlist":[{"site":"https://a.example"}],"screenshot":true}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(!parsed.allowlist[0].trusted);
        assert_eq!(parsed.consent, ConsentMode::Careful);
        assert!(parsed.show_actions);
    }

    #[test]
    fn the_spec_example_round_trips() {
        let json = r#"{"level":"act","sites":"ask","allowlist":[{"site":"https://jira.example.com","build_urls":true,"trusted":false}],"screenshot":true,"consent":"careful","sensitive_pages":["gitlab.example.com/-/user_settings/*"],"show_actions":true}"#;
        let parsed: BrowserSettings = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(parsed.validate(), Ok(()));
        assert_eq!(serde_json::to_string(&parsed).unwrap_or_default(), json);
        let relaxed: BrowserSettings =
            serde_json::from_str(r#"{"consent":"relaxed","show_actions":false}"#)
                .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(relaxed.consent, ConsentMode::Relaxed);
        assert!(!relaxed.show_actions);
    }

    #[test]
    fn unknown_act_values_are_refused() {
        for json in [
            r#"{"level":"everything"}"#,
            r#"{"consent":"always"}"#,
            r#"{"consent":"never"}"#,
            r#"{"allowlist":[{"site":"https://a.example","trusted":"yes"}]}"#,
            r#"{"sensitive_pages":"gitlab.example.com"}"#,
            r#"{"show_actions":"on"}"#,
        ] {
            assert!(
                serde_json::from_str::<BrowserSettings>(json).is_err(),
                "{json}"
            );
        }
    }

    fn trusted(site: &str) -> BrowserSettings {
        BrowserSettings {
            allowlist: vec![SiteRule {
                site: site.into(),
                build_urls: false,
                trusted: true,
                work_from_screenshots: false,
            }],
            ..BrowserSettings::default()
        }
    }

    #[test]
    fn only_an_exact_site_can_be_trusted() {
        assert_eq!(trusted("https://jira.example.com").validate(), Ok(()));
        let err = invalid(&trusted("*.example.com"));
        assert_eq!(
            err,
            InvalidSettings::TrustedOnWildcard("*.example.com".into())
        );
        assert!(err.to_string().contains("only on an exact site address"));
    }

    fn from_screenshots(site: &str, trusted: bool) -> BrowserSettings {
        BrowserSettings {
            allowlist: vec![SiteRule {
                site: site.into(),
                build_urls: false,
                trusted,
                work_from_screenshots: true,
            }],
            ..BrowserSettings::default()
        }
    }

    #[test]
    fn a_stored_rule_without_the_screenshot_flag_loads_with_it_off() {
        let parsed: BrowserSettings = serde_json::from_str(
            r#"{"allowlist":[{"site":"https://a.example","build_urls":false,"trusted":true}]}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(!parsed.allowlist[0].work_from_screenshots);
        assert!(serde_json::from_str::<BrowserSettings>(
            r#"{"allowlist":[{"site":"https://a.example","work_from_screenshots":"yes"}]}"#
        )
        .is_err());
    }

    #[test]
    fn the_screenshot_flag_is_written_only_when_on() {
        let old_shape = r#"{"level":"browse","sites":"ask","allowlist":[{"site":"https://a.example","build_urls":false,"trusted":true}],"screenshot":false,"consent":"careful","sensitive_pages":[],"show_actions":true}"#;
        let parsed: BrowserSettings =
            serde_json::from_str(old_shape).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            serde_json::to_string(&parsed).unwrap_or_default(),
            old_shape
        );
        assert_eq!(
            serde_json::to_string(&from_screenshots("https://a.example", false).allowlist[0])
                .unwrap_or_default(),
            r#"{"site":"https://a.example","build_urls":false,"trusted":false,"work_from_screenshots":true}"#
        );
    }

    #[test]
    fn only_an_exact_site_that_is_not_trusted_works_from_screenshots() {
        assert_eq!(
            from_screenshots("https://euc-excel.officeapps.live.com", false).validate(),
            Ok(())
        );
        let err = invalid(&from_screenshots("*.officeapps.live.com", false));
        assert_eq!(
            err,
            InvalidSettings::ScreenshotsOnWildcard("*.officeapps.live.com".into())
        );
        assert_eq!(
            err.to_string(),
            "\"*.officeapps.live.com\" is a wildcard. The agent can work from screenshots \
             only on an exact site address."
        );
        let err = invalid(&from_screenshots("https://docs.google.com", true));
        assert_eq!(
            err,
            InvalidSettings::ScreenshotsOnTrustedSite("https://docs.google.com".into())
        );
        assert_eq!(
            err.to_string(),
            "\"https://docs.google.com\" is trusted. On a site where the agent works from \
             screenshots it asks before every change, so the site cannot be trusted as well."
        );
    }

    #[test]
    fn a_pii_policy_turns_working_from_screenshots_off_and_an_approval_never_turns_it_on() {
        let site = "https://euc-excel.officeapps.live.com";
        let kept = from_screenshots(site, false).under_pii_policy(false);
        assert!(kept.allowlist[0].work_from_screenshots);
        let cleared = from_screenshots(site, false).under_pii_policy(true);
        assert!(!cleared.allowlist[0].work_from_screenshots);
        let mut settings = BrowserSettings::default();
        assert!(settings.approve(&Origin::new(site).unwrap_or_else(|e| panic!("{e}"))));
        assert!(!settings.allowlist[0].work_from_screenshots);
    }

    fn pages(patterns: &[&str]) -> BrowserSettings {
        BrowserSettings {
            sensitive_pages: patterns
                .iter()
                .map(|p| SensitivePage::new(p).unwrap_or_else(|e| panic!("{e}")))
                .collect(),
            ..BrowserSettings::default()
        }
    }

    fn parsed_pages(patterns: &[&str]) -> Result<BrowserSettings, String> {
        let json = serde_json::json!({ "sensitive_pages": patterns }).to_string();
        serde_json::from_str(&json).map_err(|e| e.to_string())
    }

    #[test]
    fn a_sensitive_page_is_a_host_or_wildcard_with_an_optional_path() {
        for pattern in [
            "gitlab.example.com/-/user_settings/*",
            "gitlab.example.com",
            "gitlab.example.com/",
            "*.bank.example/admin/*",
            "*.bank.example",
            "localhost/admin",
            "xn--bcher-kva.example/a/*/b",
        ] {
            let parsed = parsed_pages(&[pattern]).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(parsed, pages(&[pattern]), "{pattern}");
            assert_eq!(parsed.validate(), Ok(()), "{pattern}");
            assert_eq!(
                serde_json::to_value(&parsed.sensitive_pages).unwrap_or_default(),
                serde_json::json!([pattern])
            );
        }
        for pattern in [
            "",
            "*",
            "*/admin",
            "https://gitlab.example.com/-/profile",
            "Gitlab.example.com",
            "gitlab.example.com:8443/a",
            "gitlab .example.com",
            "gitlab.example.com/a b",
            "gitlab.example.com/a?x=1",
            "gitlab.example.com/a#x",
            "a.*.example.com",
            "*.*.example.com",
            "/admin",
        ] {
            assert_eq!(
                SensitivePage::new(pattern),
                Err(InvalidSettings::InvalidSensitivePage(pattern.into())),
                "{pattern}"
            );
            let err = parsed_pages(&[pattern]).err().unwrap_or_default();
            assert!(err.contains("is not a page pattern"), "{pattern}: {err}");
        }
        let long = format!("a.example/{}", "x".repeat(MAX_PAGE_PATTERN_CHARS));
        assert!(parsed_pages(&[long.as_str()]).is_err());
    }

    #[test]
    fn sensitive_pages_are_limited_and_unique() {
        let many: Vec<String> = (0..=MAX_SENSITIVE_PAGES)
            .map(|i| format!("s{i}.example/admin"))
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(pages(&refs[..MAX_SENSITIVE_PAGES]).validate(), Ok(()));
        assert_eq!(
            invalid(&pages(&refs)),
            InvalidSettings::TooManySensitivePages(MAX_SENSITIVE_PAGES + 1)
        );
        let err = invalid(&pages(&["a.example/x", "a.example/x"]));
        assert_eq!(
            err,
            InvalidSettings::DuplicateSensitivePage("a.example/x".into())
        );
        assert!(err.to_string().contains("twice"));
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
