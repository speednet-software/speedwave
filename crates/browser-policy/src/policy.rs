use speedwave_browser_protocol::{
    denied, ErrorCode, Level, Origin, PageUrl, Site, SitesMode, SitesPolicy, MAX_SITE_RULES,
};
use url::Url;

use crate::settings::{
    check_rule, effective_level, BrowserLevel, BrowserSettings, ConsentMode, SensitivePage,
    MAX_SENSITIVE_PAGES,
};

/// The browser policy of one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPolicy {
    level: BrowserLevel,
    read_only: bool,
    sites: SitesPolicy,
    build_urls: Vec<Site>,
    consent: ConsentMode,
    trusted: Vec<Site>,
    sensitive_pages: Vec<SensitivePage>,
    show_actions: bool,
}

/// What the organization allows at most.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizationLimits {
    /// Highest level.
    pub max_level: BrowserLevel,
    /// Relaxed consent allowed.
    pub relaxed: bool,
    /// Trusted sites allowed.
    pub trusted_sites: bool,
    /// Sensitive pages added to every project.
    pub sensitive_pages: Vec<SensitivePage>,
}

impl Default for OrganizationLimits {
    fn default() -> Self {
        Self {
            max_level: BrowserLevel::Act,
            relaxed: true,
            trusted_sites: true,
            sensitive_pages: Vec::new(),
        }
    }
}

impl Default for ProjectPolicy {
    fn default() -> Self {
        let narrowest = BrowserSettings {
            level: BrowserLevel::View,
            sites: SitesMode::List,
            allowlist: Vec::new(),
            screenshot: false,
            ..BrowserSettings::default()
        };
        Self::new(&narrowest, false)
    }
}

impl ProjectPolicy {
    /// The policy of stored settings.
    pub fn new(settings: &BrowserSettings, read_only: bool) -> Self {
        let mut rules = Vec::new();
        let mut build_urls = Vec::new();
        let mut trusted = Vec::new();
        for rule in &settings.allowlist {
            if rules.len() == MAX_SITE_RULES {
                break;
            }
            let Ok(site) = check_rule(rule) else {
                continue;
            };
            if rules.contains(&site) {
                continue;
            }
            if rule.build_urls {
                build_urls.push(site.clone());
            }
            if rule.trusted {
                trusted.push(site.clone());
            }
            rules.push(site);
        }
        Self {
            level: effective_level(settings.level, read_only),
            read_only,
            sites: SitesPolicy {
                mode: settings.sites,
                rules,
            },
            build_urls,
            consent: settings.consent,
            trusted,
            sensitive_pages: settings
                .sensitive_pages
                .iter()
                .filter_map(|text| SensitivePage::new(text).ok())
                .take(MAX_SENSITIVE_PAGES)
                .collect(),
            show_actions: settings.show_actions,
        }
    }

    /// This policy within the organization's limits.
    pub fn limited(mut self, limits: &OrganizationLimits) -> Self {
        self.level = self.level.min(limits.max_level);
        if !limits.relaxed {
            self.consent = ConsentMode::Careful;
        }
        if !limits.trusted_sites {
            self.trusted.clear();
        }
        for page in &limits.sensitive_pages {
            if !self.sensitive_pages.contains(page) {
                self.sensitive_pages.push(page.clone());
            }
        }
        self
    }

    /// Level that applies.
    pub fn level(&self) -> BrowserLevel {
        self.level
    }

    /// Whether read-only mode applies.
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// Whether the origin is allowed.
    pub fn allows(&self, origin: &Origin) -> bool {
        self.sites.allows(origin)
    }

    /// Whether a session tab stays on the origin.
    pub fn keeps(&self, origin: &Origin) -> bool {
        self.level >= BrowserLevel::Browse && self.allows(origin)
    }

    /// Consent mode.
    pub fn consent(&self) -> ConsentMode {
        self.consent
    }

    /// Whether the agent acts on the origin without asking.
    pub fn trusts(&self, origin: &Origin) -> bool {
        self.trusted
            .iter()
            .any(|site| site.as_str() == origin.as_str())
    }

    /// Sensitive pages of the project and the organization.
    pub fn sensitive_pages(&self) -> &[SensitivePage] {
        &self.sensitive_pages
    }

    /// Whether the agent shows what it does.
    pub fn show_actions(&self) -> bool {
        self.show_actions
    }

    /// Whether the agent may open the address it built.
    pub fn url_target(&self, url: &PageUrl) -> Result<(), ErrorCode> {
        let parsed = Url::parse(url.as_str()).map_err(|_| ErrorCode::UrlNotFromPage)?;
        let origin = Origin::new(parsed.origin().ascii_serialization())
            .map_err(|_| ErrorCode::UrlNotFromPage)?;
        if denied(&origin) {
            return Err(ErrorCode::OriginDeniedFixed);
        }
        let exact = |site: &Site| site.as_str() == origin.as_str();
        let allowed = self.build_urls.iter().any(exact)
            || (is_start_url(&parsed) && self.sites.rules.iter().any(exact));
        if allowed {
            Ok(())
        } else {
            Err(ErrorCode::UrlNotFromPage)
        }
    }

    /// The level and sites policy the extension gets.
    pub fn wire(&self, browse_capable: bool) -> (Level, SitesPolicy) {
        let level = match self.level {
            BrowserLevel::Browse | BrowserLevel::Act if browse_capable => Level::Browse,
            _ => Level::View,
        };
        (level, self.sites.clone())
    }
}

pub(crate) fn is_start_address(url: &PageUrl) -> bool {
    Url::parse(url.as_str()).is_ok_and(|parsed| is_start_url(&parsed))
}

fn is_start_url(parsed: &Url) -> bool {
    matches!(parsed.path(), "" | "/")
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SiteRule;

    fn settings(level: BrowserLevel, mode: SitesMode, rules: &[(&str, bool)]) -> BrowserSettings {
        BrowserSettings {
            level,
            sites: mode,
            allowlist: rules
                .iter()
                .map(|(site, build_urls)| SiteRule {
                    site: (*site).into(),
                    build_urls: *build_urls,
                    trusted: false,
                })
                .collect(),
            screenshot: false,
            ..BrowserSettings::default()
        }
    }

    fn act(consent: ConsentMode, trusted: &[&str], pages: &[&str]) -> BrowserSettings {
        BrowserSettings {
            level: BrowserLevel::Act,
            sites: SitesMode::List,
            allowlist: ["https://jira.example.com", "https://wiki.example.com"]
                .iter()
                .map(|site| SiteRule {
                    site: (*site).into(),
                    build_urls: false,
                    trusted: trusted.contains(site),
                })
                .collect(),
            consent,
            sensitive_pages: pages.iter().map(|p| (*p).to_string()).collect(),
            ..BrowserSettings::default()
        }
    }

    fn page(text: &str) -> SensitivePage {
        SensitivePage::new(text).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn the_act_settings_reach_the_policy() {
        let policy = ProjectPolicy::new(
            &act(
                ConsentMode::Relaxed,
                &["https://jira.example.com"],
                &["jira.example.com/secure/admin/*", "not a page"],
            ),
            false,
        );
        assert_eq!(policy.level(), BrowserLevel::Act);
        assert_eq!(policy.consent(), ConsentMode::Relaxed);
        assert!(policy.trusts(&origin("https://jira.example.com")));
        assert!(!policy.trusts(&origin("https://wiki.example.com")));
        assert!(!policy.trusts(&origin("https://other.example")));
        assert_eq!(
            policy.sensitive_pages(),
            [page("jira.example.com/secure/admin/*")]
        );
        assert!(policy.show_actions());
        assert!(policy.keeps(&origin("https://wiki.example.com")));
    }

    #[test]
    fn the_default_policy_is_careful_trusts_nothing_and_shows_actions() {
        let policy = ProjectPolicy::default();
        assert_eq!(policy.consent(), ConsentMode::Careful);
        assert!(policy.sensitive_pages().is_empty());
        assert!(policy.show_actions());
    }

    #[test]
    fn read_only_makes_act_view_and_the_wire_offers_act_as_browse_for_now() {
        let read_only = ProjectPolicy::new(&act(ConsentMode::Careful, &[], &[]), true);
        assert_eq!(read_only.level(), BrowserLevel::View);
        let policy = ProjectPolicy::new(&act(ConsentMode::Careful, &[], &[]), false);
        assert_eq!(policy.wire(true).0, Level::Browse);
        assert_eq!(policy.wire(false).0, Level::View);
    }

    #[test]
    fn organization_limits_only_tighten() {
        let stored = act(
            ConsentMode::Relaxed,
            &["https://jira.example.com"],
            &["jira.example.com/secure/admin/*"],
        );
        let open = ProjectPolicy::new(&stored, false).limited(&OrganizationLimits::default());
        assert_eq!(open, ProjectPolicy::new(&stored, false));
        let limits = OrganizationLimits {
            max_level: BrowserLevel::Browse,
            relaxed: false,
            trusted_sites: false,
            sensitive_pages: vec![
                page("*.bank.example/admin/*"),
                page("jira.example.com/secure/admin/*"),
            ],
        };
        let limited = ProjectPolicy::new(&stored, false).limited(&limits);
        assert_eq!(limited.level(), BrowserLevel::Browse);
        assert_eq!(limited.consent(), ConsentMode::Careful);
        assert!(!limited.trusts(&origin("https://jira.example.com")));
        assert_eq!(
            limited.sensitive_pages(),
            [
                page("jira.example.com/secure/admin/*"),
                page("*.bank.example/admin/*")
            ]
        );
        let view = ProjectPolicy::new(&settings(BrowserLevel::View, SitesMode::Ask, &[]), false)
            .limited(&limits);
        assert_eq!(
            view.level(),
            BrowserLevel::View,
            "a cap never raises the level"
        );
    }

    #[test]
    fn the_start_address_has_no_path_query_fragment_or_user() {
        for start in ["https://a.example", "https://a.example/"] {
            assert!(is_start_address(&url(start)), "{start}");
        }
        for built in [
            "https://a.example/x",
            "https://a.example/?q=1",
            "https://a.example/#x",
            "https://u@a.example/",
            "https://[bad/",
        ] {
            assert!(!is_start_address(&url(built)), "{built}");
        }
    }

    fn browse(rules: &[(&str, bool)]) -> ProjectPolicy {
        ProjectPolicy::new(
            &settings(BrowserLevel::Browse, SitesMode::List, rules),
            false,
        )
    }

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn url(text: &str) -> PageUrl {
        PageUrl::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn the_default_policy_is_view_with_no_sites_whatever_the_default_settings() {
        assert_eq!(BrowserSettings::default().level, BrowserLevel::Browse);
        let policy = ProjectPolicy::default();
        assert_eq!(policy.level(), BrowserLevel::View);
        assert!(!policy.read_only());
        assert_eq!(
            policy.wire(true),
            (
                Level::View,
                SitesPolicy {
                    mode: SitesMode::List,
                    rules: vec![]
                }
            )
        );
    }

    #[test]
    fn read_only_makes_the_level_view() {
        let policy = ProjectPolicy::new(&settings(BrowserLevel::Browse, SitesMode::Ask, &[]), true);
        assert_eq!(policy.level(), BrowserLevel::View);
        assert!(policy.read_only());
        assert_eq!(policy.wire(true).0, Level::View);
    }

    #[test]
    fn the_browse_level_goes_only_to_an_extension_that_announced_it() {
        let policy = browse(&[("https://a.example", false)]);
        assert_eq!(policy.wire(true).0, Level::Browse);
        assert_eq!(policy.wire(false).0, Level::View);
        assert_eq!(policy.wire(false).1.rules.len(), 1);
    }

    #[test]
    fn rules_that_fail_validation_are_dropped_not_used() {
        let policy = browse(&[
            ("https://a.example", false),
            ("https://a.example", true),
            ("*.co.uk", false),
            ("https://accounts.google.com", false),
            ("*.b.example", true),
            ("nope", false),
        ]);
        let (_, sites) = policy.wire(true);
        let rules: Vec<&str> = sites.rules.iter().map(Site::as_str).collect();
        assert_eq!(rules, ["https://a.example"]);
        assert_eq!(
            policy.url_target(&url("https://a.example/x?q=1")),
            Err(ErrorCode::UrlNotFromPage),
            "the duplicate with build_urls is dropped"
        );
    }

    #[test]
    fn a_rule_past_the_limit_gives_no_built_addresses() {
        let names: Vec<String> = (0..=MAX_SITE_RULES)
            .map(|i| format!("https://s{i}.example.com"))
            .collect();
        let rules: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        let policy = browse(&rules);
        assert_eq!(policy.wire(true).1.rules.len(), MAX_SITE_RULES);
        let last = &names[MAX_SITE_RULES - 1];
        assert_eq!(policy.url_target(&url(&format!("{last}/a?q=1"))), Ok(()));
        let cut = &names[MAX_SITE_RULES];
        assert_eq!(
            policy.url_target(&url(&format!("{cut}/a?q=1"))),
            Err(ErrorCode::UrlNotFromPage)
        );
    }

    #[test]
    fn a_tab_stays_only_on_an_allowed_origin_at_browse_level() {
        let policy = browse(&[("*.example.com", false)]);
        assert!(policy.allows(&origin("https://docs.example.com")));
        assert!(policy.keeps(&origin("https://docs.example.com")));
        assert!(!policy.keeps(&origin("https://other.test")));
        let view = ProjectPolicy::new(
            &settings(
                BrowserLevel::View,
                SitesMode::List,
                &[("*.example.com", false)],
            ),
            false,
        );
        assert!(view.allows(&origin("https://docs.example.com")));
        assert!(!view.keeps(&origin("https://docs.example.com")));
    }

    #[test]
    fn a_built_address_needs_the_flag_of_its_exact_origin() {
        let policy = browse(&[
            ("https://jira.example.com", true),
            ("https://wiki.example.com", false),
            ("*.example.com", false),
        ]);
        for allowed in [
            "https://jira.example.com/issues/?jql=project%3DABC",
            "https://jira.example.com/",
            "https://JIRA.example.com/browse/ABC-1#c",
        ] {
            assert_eq!(policy.url_target(&url(allowed)), Ok(()), "{allowed}");
        }
        for refused in [
            "https://wiki.example.com/page?q=secret",
            "https://wiki.example.com/x",
            "https://docs.example.com/",
            "http://jira.example.com/a",
            "https://jira.example.com:8443/a",
            "https://evil.test/?q=1",
        ] {
            assert_eq!(
                policy.url_target(&url(refused)),
                Err(ErrorCode::UrlNotFromPage),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_start_address_of_an_exact_rule_is_accepted_without_the_flag() {
        let policy = browse(&[
            ("https://wiki.example.com", false),
            ("*.example.org", false),
        ]);
        for start in ["https://wiki.example.com", "https://wiki.example.com/"] {
            assert_eq!(policy.url_target(&url(start)), Ok(()), "{start}");
        }
        for refused in [
            "https://wiki.example.com/?q=1",
            "https://wiki.example.com/#top",
            "https://wiki.example.com/a",
            "https://user@wiki.example.com/",
            "https://u:p@wiki.example.com/",
            "https://docs.example.org/",
            "https://example.org/",
        ] {
            assert_eq!(
                policy.url_target(&url(refused)),
                Err(ErrorCode::UrlNotFromPage),
                "{refused}"
            );
        }
    }

    #[test]
    fn ask_mode_accepts_no_address_outside_the_rules() {
        let policy =
            ProjectPolicy::new(&settings(BrowserLevel::Browse, SitesMode::Ask, &[]), false);
        assert_eq!(policy.wire(true).1.mode, SitesMode::Ask);
        assert_eq!(
            policy.url_target(&url("https://new.example/")),
            Err(ErrorCode::UrlNotFromPage)
        );
    }

    #[test]
    fn a_denied_host_is_refused_before_provenance() {
        let policy = browse(&[]);
        for denied_url in [
            "https://accounts.google.com/",
            "https://ACCOUNTS.google.com/signin?x=1",
            "http://my.1password.com:8080/",
            "https://admin.google.com/ac/users",
        ] {
            assert_eq!(
                policy.url_target(&url(denied_url)),
                Err(ErrorCode::OriginDeniedFixed),
                "{denied_url}"
            );
        }
    }

    #[test]
    fn an_unparsable_address_is_not_from_the_page() {
        assert_eq!(
            browse(&[]).url_target(&url("https://[bad/")),
            Err(ErrorCode::UrlNotFromPage)
        );
    }
}
