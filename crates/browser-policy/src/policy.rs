use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use speedwave_browser_protocol::{
    denied, ConsentMode as WireConsent, ErrorCode, Level, Origin, PageUrl, SessionPagesBody, Site,
    SitesMode, SitesPolicy, CAPABILITY_ACT_SCREENSHOTS, CAPABILITY_LEVEL_ACT,
    CAPABILITY_LEVEL_BROWSE, MAX_SESSION_SENSITIVE_PAGES, MAX_SITE_RULES,
};
use url::Url;

use crate::settings::{
    check_rule, check_sensitive_pages, effective_level, BrowserLevel, BrowserSettings, ConsentMode,
    InvalidSettings, SensitivePage, SiteRule, MAX_SENSITIVE_PAGES,
};

const MAX_POLICY_SENSITIVE_PAGES: usize = MAX_SESSION_SENSITIVE_PAGES;
const _: () = assert!(MAX_POLICY_SENSITIVE_PAGES == 2 * MAX_SENSITIVE_PAGES);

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
    screenshot_sites: Vec<Site>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlTarget {
    Listed,
    NewSite,
}

/// What a project's settings keep the person from turning on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingsLocks {
    /// Relaxed cannot be chosen.
    pub relaxed: bool,
    /// Sites that cannot be marked trusted.
    pub trusted_sites: Vec<String>,
    /// Sites that cannot be turned to working from screenshots.
    pub work_from_screenshots: Vec<String>,
}

/// What the organization allows at most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(with = "PolicyFile")]
pub struct OrganizationLimits {
    /// Highest level.
    pub max_level: BrowserLevel,
    /// Relaxed consent allowed.
    pub relaxed: bool,
    /// Trusted sites allowed.
    pub trusted_sites: bool,
    /// Sensitive pages added to every project.
    pub sensitive_pages: Vec<SensitivePage>,
    /// Working from screenshots allowed.
    pub work_from_screenshots: bool,
}

impl Default for OrganizationLimits {
    fn default() -> Self {
        Self {
            max_level: BrowserLevel::Act,
            relaxed: true,
            trusted_sites: true,
            sensitive_pages: Vec::new(),
            work_from_screenshots: true,
        }
    }
}

/// What an extension announced in `ext.hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Announced {
    /// The highest level.
    pub level: Level,
    /// Whether it works from screenshots.
    pub screenshots: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    max_level: Option<BrowserLevel>,
    relaxed: Option<bool>,
    trusted_sites: Option<bool>,
    sensitive_pages: Option<Vec<SensitivePage>>,
    work_from_screenshots: Option<bool>,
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
        let mut screenshot_sites = Vec::new();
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
            if rule.work_from_screenshots {
                screenshot_sites.push(site.clone());
            }
            rules.push(site);
        }
        let level = effective_level(settings.level, read_only);
        if level != BrowserLevel::Act || !settings.screenshot {
            screenshot_sites.clear();
        }
        Self {
            level,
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
                .take(MAX_SENSITIVE_PAGES)
                .cloned()
                .collect(),
            show_actions: settings.show_actions,
            screenshot_sites,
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
        if !limits.work_from_screenshots || self.level != BrowserLevel::Act {
            self.screenshot_sites.clear();
        }
        for page in &limits.sensitive_pages {
            if self.sensitive_pages.len() == MAX_POLICY_SENSITIVE_PAGES {
                break;
            }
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

    pub(crate) fn sites_mode(&self) -> SitesMode {
        self.sites.mode
    }

    /// Whether a session tab stays on the origin.
    pub fn keeps(&self, origin: &Origin) -> bool {
        self.level >= BrowserLevel::Browse && self.allows(origin)
    }

    /// Consent mode.
    pub fn consent(&self) -> ConsentMode {
        self.consent
    }

    /// Whether the origin is trusted.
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

    /// Sites that work from screenshots.
    pub fn screenshot_sites(&self) -> &[Site] {
        &self.screenshot_sites
    }

    pub(crate) fn works_from_screenshots(&self) -> bool {
        !self.screenshot_sites.is_empty()
    }

    pub(crate) fn works_from_screenshots_on(&self, origin: &Origin) -> bool {
        self.screenshot_sites
            .iter()
            .any(|site| site.as_str() == origin.as_str())
    }

    pub(crate) fn url_target(&self, url: &PageUrl) -> Result<UrlTarget, ErrorCode> {
        let parsed = Url::parse(url.as_str()).map_err(|_| ErrorCode::UrlNotFromPage)?;
        let origin = Origin::new(parsed.origin().ascii_serialization())
            .map_err(|_| ErrorCode::UrlNotFromPage)?;
        if denied(&origin) {
            return Err(ErrorCode::OriginDeniedFixed);
        }
        if !self.sites.allows(&origin) {
            return if self.asks_about(&origin) {
                Ok(UrlTarget::NewSite)
            } else {
                Err(ErrorCode::OriginNotAllowed)
            };
        }
        let exact = |site: &Site| site.as_str() == origin.as_str();
        let allowed = self.build_urls.iter().any(exact)
            || (is_start_url(&parsed) && self.sites.rules.iter().any(exact));
        if allowed {
            Ok(UrlTarget::Listed)
        } else {
            Err(ErrorCode::UrlNotFromPage)
        }
    }

    pub(crate) fn asks_about(&self, origin: &Origin) -> bool {
        self.sites.mode == SitesMode::Ask && can_be_a_rule(origin)
    }

    /// The `session.pages` body the extension gets.
    pub fn session_pages(&self, screenshots_capable: bool) -> SessionPagesBody {
        SessionPagesBody {
            sensitive_pages: self
                .sensitive_pages
                .iter()
                .map(|page| page.pattern().clone())
                .collect(),
            show_actions: self.show_actions,
            work_from_screenshots: self
                .screenshot_sites
                .iter()
                .filter(|_| screenshots_capable)
                .filter_map(|site| Origin::new(site.as_str()).ok())
                .collect(),
        }
    }

    /// The level and sites policy the extension gets.
    pub fn wire(&self, extension: Level) -> (Level, SitesPolicy) {
        let project = match self.level {
            BrowserLevel::View => Level::View,
            BrowserLevel::Browse => Level::Browse,
            BrowserLevel::Act => Level::Act,
        };
        (project.min(extension), self.sites.clone())
    }

    /// The consent mode the extension shows.
    pub fn wire_consent(&self) -> WireConsent {
        match self.consent {
            ConsentMode::Careful => WireConsent::Ask,
            ConsentMode::Relaxed => WireConsent::Relaxed,
        }
    }
}

impl OrganizationLimits {
    /// The fields of `stored` the person cannot turn on.
    pub fn locks(&self, stored: &BrowserSettings) -> SettingsLocks {
        SettingsLocks {
            relaxed: !self.relaxed && stored.consent != ConsentMode::Relaxed,
            trusted_sites: unflagged_sites(stored, self.trusted_sites, |rule| rule.trusted),
            work_from_screenshots: unflagged_sites(stored, self.work_from_screenshots, |rule| {
                rule.work_from_screenshots
            }),
        }
    }

    /// Checks a settings change.
    pub fn check_change(
        &self,
        stored: &BrowserSettings,
        next: &BrowserSettings,
    ) -> Result<(), InvalidSettings> {
        if next.level > self.max_level && next.level != stored.level {
            return Err(InvalidSettings::LevelAboveOrganization(self.max_level));
        }
        if !self.relaxed
            && next.consent == ConsentMode::Relaxed
            && stored.consent != ConsentMode::Relaxed
        {
            return Err(InvalidSettings::RelaxedLockedByOrganization);
        }
        let trusted = first_newly_flagged(stored, next, |rule| rule.trusted)
            .filter(|_| !self.trusted_sites)
            .map(InvalidSettings::TrustedLockedByOrganization);
        let screenshots = first_newly_flagged(stored, next, |rule| rule.work_from_screenshots)
            .filter(|_| !self.work_from_screenshots)
            .map(InvalidSettings::ScreenshotsLockedByOrganization);
        match trusted.or(screenshots) {
            Some(locked) => Err(locked),
            None => Ok(()),
        }
    }
}

impl<'de> Deserialize<'de> for OrganizationLimits {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PolicyFile::deserialize(deserializer)?
            .limits()
            .map_err(serde::de::Error::custom)
    }
}

impl PolicyFile {
    fn limits(self) -> Result<OrganizationLimits, String> {
        if self.relaxed == Some(true) {
            return Err(
                "relaxed can only be false, omit it to leave the consent mode to the project"
                    .into(),
            );
        }
        if self.trusted_sites == Some(true) {
            return Err(
                "trusted_sites can only be false, omit it to leave trusted sites to the project"
                    .into(),
            );
        }
        if self.work_from_screenshots == Some(true) {
            return Err(
                "work_from_screenshots can only be false, omit it to leave working from \
                 screenshots to the project"
                    .into(),
            );
        }
        let sensitive_pages = self.sensitive_pages.unwrap_or_default();
        check_sensitive_pages(&sensitive_pages).map_err(|e| e.to_string())?;
        Ok(OrganizationLimits {
            max_level: self.max_level.unwrap_or(BrowserLevel::Act),
            relaxed: self.relaxed.is_none(),
            trusted_sites: self.trusted_sites.is_none(),
            sensitive_pages,
            work_from_screenshots: self.work_from_screenshots.is_none(),
        })
    }
}

impl Announced {
    /// Whether it announced the act level.
    pub fn acts(&self) -> bool {
        self.level == Level::Act
    }
}

/// What an extension announced through its capabilities.
pub fn announced(capabilities: &[String]) -> Announced {
    let level = announced_level(capabilities);
    Announced {
        level,
        screenshots: level == Level::Act
            && capabilities.iter().any(|c| c == CAPABILITY_ACT_SCREENSHOTS),
    }
}

fn announced_level(capabilities: &[String]) -> Level {
    let has = |capability: &str| capabilities.iter().any(|c| c == capability);
    if has(CAPABILITY_LEVEL_ACT) {
        Level::Act
    } else if has(CAPABILITY_LEVEL_BROWSE) {
        Level::Browse
    } else {
        Level::View
    }
}

fn can_be_a_rule(origin: &Origin) -> bool {
    check_rule(&SiteRule {
        site: origin.as_str().to_string(),
        build_urls: false,
        trusted: false,
        work_from_screenshots: false,
    })
    .is_ok()
}

fn unflagged_sites(
    stored: &BrowserSettings,
    allowed: bool,
    flag: fn(&SiteRule) -> bool,
) -> Vec<String> {
    stored
        .allowlist
        .iter()
        .filter(|rule| !flag(rule))
        .filter(|rule| !allowed || is_wildcard(&rule.site))
        .map(|rule| rule.site.clone())
        .collect()
}

fn is_wildcard(site: &str) -> bool {
    Site::new(site).is_ok_and(|s| s.wildcard_domain().is_some())
}

fn first_newly_flagged(
    stored: &BrowserSettings,
    next: &BrowserSettings,
    flag: fn(&SiteRule) -> bool,
) -> Option<String> {
    let flagged_before = |site: &str| {
        stored
            .allowlist
            .iter()
            .any(|rule| flag(rule) && rule.site == site)
    };
    next.allowlist
        .iter()
        .find(|rule| flag(rule) && !flagged_before(&rule.site))
        .map(|rule| rule.site.clone())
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
                    work_from_screenshots: false,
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
                    work_from_screenshots: false,
                })
                .collect(),
            consent,
            sensitive_pages: pages.iter().map(|p| page(p)).collect(),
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
                &["jira.example.com/secure/admin/*"],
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
    fn the_wire_consent_follows_the_effective_consent_mode() {
        let careful = ProjectPolicy::new(&act(ConsentMode::Careful, &[], &[]), false);
        assert_eq!(careful.wire_consent(), WireConsent::Ask);
        let relaxed = ProjectPolicy::new(&act(ConsentMode::Relaxed, &[], &[]), false);
        assert_eq!(relaxed.wire_consent(), WireConsent::Relaxed);
        let capped = relaxed.limited(&OrganizationLimits {
            relaxed: false,
            ..OrganizationLimits::default()
        });
        assert_eq!(capped.wire_consent(), WireConsent::Ask);
    }

    #[test]
    fn read_only_makes_act_view_and_the_wire_offers_act_only_to_an_act_extension() {
        let read_only = ProjectPolicy::new(&act(ConsentMode::Careful, &[], &[]), true);
        assert_eq!(read_only.level(), BrowserLevel::View);
        assert_eq!(read_only.wire(Level::Act).0, Level::View);
        let policy = ProjectPolicy::new(&act(ConsentMode::Careful, &[], &[]), false);
        assert_eq!(policy.wire(Level::Act).0, Level::Act);
        assert_eq!(policy.wire(Level::Browse).0, Level::Browse);
        assert_eq!(policy.wire(Level::View).0, Level::View);
    }

    #[test]
    fn the_locks_name_what_the_write_check_would_refuse() {
        let mut stored = act(ConsentMode::Careful, &["https://wiki.example.com"], &[]);
        stored.allowlist.push(SiteRule {
            site: "*.example.org".into(),
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
        });
        let open = OrganizationLimits::default().locks(&stored);
        assert!(!open.relaxed);
        assert_eq!(open.trusted_sites, ["*.example.org"]);
        let strict = OrganizationLimits {
            relaxed: false,
            trusted_sites: false,
            ..OrganizationLimits::default()
        };
        let locks = strict.locks(&stored);
        assert!(locks.relaxed);
        assert_eq!(
            locks.trusted_sites,
            ["https://jira.example.com", "*.example.org"]
        );
        for site in &locks.trusted_sites {
            let mut next = stored.clone();
            for rule in &mut next.allowlist {
                rule.trusted |= rule.site == *site;
            }
            assert!(strict.check_change(&stored, &next).is_err() || site.starts_with("*."));
        }
        let relaxed = act(ConsentMode::Relaxed, &[], &[]);
        assert!(
            !strict.locks(&relaxed).relaxed,
            "a stored value stays editable"
        );
    }

    #[test]
    fn the_announced_level_is_the_highest_capability() {
        let caps = |list: &[&str]| list.iter().map(|c| (*c).to_string()).collect::<Vec<_>>();
        let level = |list: &[&str]| announced(&caps(list)).level;
        assert_eq!(level(&[]), Level::View);
        assert_eq!(level(&["level.browse"]), Level::Browse);
        assert_eq!(level(&["level.browse", "level.act"]), Level::Act);
        assert_eq!(level(&["level.acts", "x"]), Level::View);
        assert!(announced(&caps(&["level.act"])).acts());
        assert!(!announced(&caps(&["level.browse"])).acts());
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
            work_from_screenshots: true,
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
    fn the_session_pages_carry_the_show_actions_switch() {
        let shown = ProjectPolicy::new(&act(ConsentMode::Careful, &[], &[]), false);
        assert!(shown.session_pages(false).show_actions);
        let hidden = BrowserSettings {
            show_actions: false,
            ..act(ConsentMode::Careful, &[], &[])
        };
        assert!(
            !ProjectPolicy::new(&hidden, false)
                .session_pages(false)
                .show_actions
        );
    }

    #[test]
    fn a_full_project_list_keeps_every_organization_pattern() {
        let patterns = |prefix: &str| -> Vec<SensitivePage> {
            (0..MAX_SENSITIVE_PAGES)
                .map(|i| page(&format!("{prefix}{i}.example/admin")))
                .collect()
        };
        let stored = BrowserSettings {
            sensitive_pages: patterns("p"),
            ..act(ConsentMode::Careful, &[], &[])
        };
        let limits = OrganizationLimits {
            sensitive_pages: patterns("o"),
            ..OrganizationLimits::default()
        };
        let policy = ProjectPolicy::new(&stored, false).limited(&limits);
        assert_eq!(policy.sensitive_pages().len(), 200);
        let wire = policy.session_pages(false);
        assert_eq!(wire.sensitive_pages.len(), MAX_SESSION_SENSITIVE_PAGES);
        assert_eq!(wire.sensitive_pages[0].as_str(), "p0.example/admin");
        assert_eq!(
            wire.sensitive_pages[MAX_SENSITIVE_PAGES].as_str(),
            "o0.example/admin"
        );
        assert!(limits
            .sensitive_pages
            .iter()
            .all(|p| policy.sensitive_pages().contains(p)));
    }

    fn file(json: &str) -> Result<OrganizationLimits, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }

    #[test]
    fn the_organization_policy_file_only_tightens() {
        assert_eq!(file("{}"), Ok(OrganizationLimits::default()));
        assert_eq!(
            file(
                r#"{"max_level":"browse","relaxed":false,"trusted_sites":false,"sensitive_pages":["*.bank.example/admin/*"]}"#
            ),
            Ok(OrganizationLimits {
                max_level: BrowserLevel::Browse,
                relaxed: false,
                trusted_sites: false,
                sensitive_pages: vec![page("*.bank.example/admin/*")],
                work_from_screenshots: true,
            })
        );
        assert_eq!(
            file(r#"{"max_level":"act"}"#),
            Ok(OrganizationLimits::default())
        );
        for (json, says) in [
            (r#"{"relaxed":true}"#, "relaxed can only be false"),
            (
                r#"{"trusted_sites":true}"#,
                "trusted_sites can only be false",
            ),
            (r#"{"max_level":"all"}"#, "unknown variant"),
            (r#"{"maxlevel":"view"}"#, "unknown field"),
            (
                r#"{"sensitive_pages":["https://a.example/x"]}"#,
                "is not a page pattern",
            ),
            (
                r#"{"sensitive_pages":["a.example/x","a.example/x"]}"#,
                "twice",
            ),
        ] {
            let err = file(json).err().unwrap_or_default();
            assert!(err.contains(says), "{json}: {err}");
        }
        let many: Vec<String> = (0..=MAX_SENSITIVE_PAGES)
            .map(|i| format!("s{i}.example/admin"))
            .collect();
        let json = serde_json::json!({ "sensitive_pages": many }).to_string();
        assert!(file(&json).err().unwrap_or_default().contains("at most"));
    }

    fn strict() -> OrganizationLimits {
        OrganizationLimits {
            max_level: BrowserLevel::Browse,
            relaxed: false,
            trusted_sites: false,
            sensitive_pages: vec![page("*.bank.example/admin/*")],
            work_from_screenshots: false,
        }
    }

    #[test]
    fn a_write_cannot_move_a_locked_field_past_the_organization() {
        let stored = act(ConsentMode::Careful, &[], &[]);
        let browse = BrowserSettings {
            level: BrowserLevel::Browse,
            ..stored.clone()
        };
        let limits = strict();
        assert_eq!(limits.check_change(&browse, &browse), Ok(()));
        assert_eq!(
            limits.check_change(&browse, &stored),
            Err(InvalidSettings::LevelAboveOrganization(
                BrowserLevel::Browse
            ))
        );
        let relaxed = BrowserSettings {
            consent: ConsentMode::Relaxed,
            ..browse.clone()
        };
        assert_eq!(
            limits.check_change(&browse, &relaxed),
            Err(InvalidSettings::RelaxedLockedByOrganization)
        );
        let trusting = BrowserSettings {
            level: BrowserLevel::Browse,
            ..act(ConsentMode::Careful, &["https://jira.example.com"], &[])
        };
        let err = limits.check_change(&browse, &trusting).err();
        assert_eq!(
            err,
            Some(InvalidSettings::TrustedLockedByOrganization(
                "https://jira.example.com".into()
            ))
        );
        let shown = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(shown.contains("organization"), "{shown}");
        assert_eq!(
            OrganizationLimits::default().check_change(&browse, &trusting),
            Ok(())
        );
        assert_eq!(
            OrganizationLimits::default().check_change(&browse, &relaxed),
            Ok(())
        );
    }

    #[test]
    fn a_stored_value_past_the_organization_stays_and_applies_clamped() {
        let stored = act(ConsentMode::Relaxed, &["https://jira.example.com"], &[]);
        let limits = strict();
        let other_site = BrowserSettings {
            sites: SitesMode::Ask,
            ..stored.clone()
        };
        assert_eq!(limits.check_change(&stored, &other_site), Ok(()));
        let tighter = BrowserSettings {
            level: BrowserLevel::View,
            consent: ConsentMode::Careful,
            allowlist: vec![],
            ..stored.clone()
        };
        assert_eq!(limits.check_change(&stored, &tighter), Ok(()));
        let policy = ProjectPolicy::new(&other_site, false).limited(&limits);
        assert_eq!(policy.level(), BrowserLevel::Browse);
        assert_eq!(policy.consent(), ConsentMode::Careful);
        assert!(!policy.trusts(&origin("https://jira.example.com")));
    }

    const EXCEL: &str = "https://euc-excel.officeapps.live.com";

    fn screenshots_on(site: &str) -> BrowserSettings {
        let mut settings = BrowserSettings {
            screenshot: true,
            ..act(ConsentMode::Careful, &[], &[])
        };
        settings.allowlist.push(SiteRule {
            site: site.into(),
            build_urls: false,
            trusted: false,
            work_from_screenshots: true,
        });
        settings
    }

    fn sent_sites(policy: &ProjectPolicy, capable: bool) -> Vec<String> {
        policy
            .session_pages(capable)
            .work_from_screenshots
            .iter()
            .map(|o| o.as_str().to_string())
            .collect()
    }

    #[test]
    fn a_flagged_site_works_from_screenshots_at_act_with_screenshots_on() {
        let policy = ProjectPolicy::new(&screenshots_on(EXCEL), false)
            .limited(&OrganizationLimits::default());
        assert!(policy.works_from_screenshots());
        assert_eq!(sent_sites(&policy, true), [EXCEL]);
        let listed: Vec<&str> = policy.screenshot_sites().iter().map(Site::as_str).collect();
        assert_eq!(listed, [EXCEL]);
        let capped =
            ProjectPolicy::new(&screenshots_on(EXCEL), false).limited(&OrganizationLimits {
                work_from_screenshots: false,
                ..OrganizationLimits::default()
            });
        assert!(capped.screenshot_sites().is_empty());
    }

    #[test]
    fn a_flagged_site_works_from_screenshots_with_shown_actions_off() {
        let hidden = BrowserSettings {
            show_actions: false,
            ..screenshots_on(EXCEL)
        };
        let policy = ProjectPolicy::new(&hidden, false).limited(&OrganizationLimits::default());
        assert!(policy.works_from_screenshots());
        assert!(!policy.show_actions());
        let pages = policy.session_pages(true);
        assert!(!pages.show_actions);
        assert_eq!(sent_sites(&policy, true), [EXCEL]);
    }

    #[test]
    fn each_missing_condition_turns_working_from_screenshots_off() {
        let flagged = screenshots_on(EXCEL);
        let off = |settings: BrowserSettings, read_only: bool, limits: OrganizationLimits| {
            ProjectPolicy::new(&settings, read_only).limited(&limits)
        };
        let cases = [
            (
                "browse level",
                off(
                    BrowserSettings {
                        level: BrowserLevel::Browse,
                        ..flagged.clone()
                    },
                    false,
                    OrganizationLimits::default(),
                ),
            ),
            (
                "read-only",
                off(flagged.clone(), true, OrganizationLimits::default()),
            ),
            (
                "screenshots off",
                off(
                    BrowserSettings {
                        screenshot: false,
                        ..flagged.clone()
                    },
                    false,
                    OrganizationLimits::default(),
                ),
            ),
            (
                "PII policy",
                off(
                    flagged.clone().under_pii_policy(true),
                    false,
                    OrganizationLimits::default(),
                ),
            ),
            (
                "organization block",
                off(
                    flagged.clone(),
                    false,
                    OrganizationLimits {
                        work_from_screenshots: false,
                        ..OrganizationLimits::default()
                    },
                ),
            ),
            (
                "organization level cap",
                off(
                    flagged.clone(),
                    false,
                    OrganizationLimits {
                        max_level: BrowserLevel::Browse,
                        ..OrganizationLimits::default()
                    },
                ),
            ),
            (
                "wildcard rule",
                off(
                    screenshots_on("*.officeapps.live.com"),
                    false,
                    OrganizationLimits::default(),
                ),
            ),
        ];
        for (name, policy) in &cases {
            assert!(!policy.works_from_screenshots(), "{name}");
            assert!(sent_sites(policy, true).is_empty(), "{name}");
        }
        let capable = off(flagged, false, OrganizationLimits::default());
        assert!(
            sent_sites(&capable, false).is_empty(),
            "an extension without the capability gets no site"
        );
    }

    #[test]
    fn the_organization_key_for_working_from_screenshots_accepts_only_false() {
        assert_eq!(
            file(r#"{"work_from_screenshots":false}"#),
            Ok(OrganizationLimits {
                work_from_screenshots: false,
                ..OrganizationLimits::default()
            })
        );
        assert!(OrganizationLimits::default().work_from_screenshots);
        for (json, says) in [
            (
                r#"{"work_from_screenshots":true}"#,
                "work_from_screenshots can only be false",
            ),
            (r#"{"work_from_screenshots":"false"}"#, "invalid type"),
            (r#"{"work_from_screenshots":0}"#, "invalid type"),
        ] {
            let err = file(json).err().unwrap_or_default();
            assert!(err.contains(says), "{json}: {err}");
        }
    }

    #[test]
    fn the_organization_keeps_a_site_from_being_turned_on_and_leaves_a_stored_one() {
        let limits = OrganizationLimits {
            work_from_screenshots: false,
            ..OrganizationLimits::default()
        };
        let plain = act(ConsentMode::Careful, &[], &[]);
        let mut turned_on = plain.clone();
        turned_on.allowlist[0].work_from_screenshots = true;
        let err = limits.check_change(&plain, &turned_on).err();
        assert_eq!(
            err,
            Some(InvalidSettings::ScreenshotsLockedByOrganization(
                "https://jira.example.com".into()
            ))
        );
        let shown = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(shown.contains("organization"), "{shown}");
        assert_eq!(limits.check_change(&turned_on, &turned_on), Ok(()));
        assert_eq!(
            OrganizationLimits::default().check_change(&plain, &turned_on),
            Ok(())
        );
        let mut stored = turned_on.clone();
        stored.allowlist.push(SiteRule {
            site: "*.example.org".into(),
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
        });
        assert_eq!(
            OrganizationLimits::default()
                .locks(&stored)
                .work_from_screenshots,
            ["*.example.org"]
        );
        assert_eq!(
            limits.locks(&stored).work_from_screenshots,
            ["https://wiki.example.com", "*.example.org"]
        );
    }

    #[test]
    fn the_extension_works_from_screenshots_only_when_it_also_announced_the_act_level() {
        let caps = |list: &[&str]| list.iter().map(|c| (*c).to_string()).collect::<Vec<_>>();
        let screenshots = |list: &[&str]| announced(&caps(list)).screenshots;
        assert!(screenshots(&["level.act", "act.screenshots"]));
        assert!(!screenshots(&["level.act"]));
        assert!(!screenshots(&["level.browse", "act.screenshots"]));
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
            policy.wire(Level::Browse),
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
        assert_eq!(policy.wire(Level::Browse).0, Level::View);
    }

    #[test]
    fn the_browse_level_goes_only_to_an_extension_that_announced_it() {
        let policy = browse(&[("https://a.example", false)]);
        assert_eq!(policy.wire(Level::Browse).0, Level::Browse);
        assert_eq!(policy.wire(Level::View).0, Level::View);
        assert_eq!(policy.wire(Level::View).1.rules.len(), 1);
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
        let (_, sites) = policy.wire(Level::Browse);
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
        assert_eq!(policy.wire(Level::Browse).1.rules.len(), MAX_SITE_RULES);
        let last = &names[MAX_SITE_RULES - 1];
        assert_eq!(
            policy.url_target(&url(&format!("{last}/a?q=1"))),
            Ok(UrlTarget::Listed)
        );
        let cut = &names[MAX_SITE_RULES];
        assert_eq!(
            policy.url_target(&url(&format!("{cut}/a?q=1"))),
            Err(ErrorCode::OriginNotAllowed)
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
            assert_eq!(
                policy.url_target(&url(allowed)),
                Ok(UrlTarget::Listed),
                "{allowed}"
            );
        }
        for refused in [
            "https://wiki.example.com/page?q=secret",
            "https://wiki.example.com/x",
            "https://docs.example.com/",
        ] {
            assert_eq!(
                policy.url_target(&url(refused)),
                Err(ErrorCode::UrlNotFromPage),
                "{refused}"
            );
        }
        for off_list in [
            "http://jira.example.com/a",
            "https://jira.example.com:8443/a",
            "https://evil.test/?q=1",
        ] {
            assert_eq!(
                policy.url_target(&url(off_list)),
                Err(ErrorCode::OriginNotAllowed),
                "{off_list}"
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
            assert_eq!(
                policy.url_target(&url(start)),
                Ok(UrlTarget::Listed),
                "{start}"
            );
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
    fn ask_mode_sends_any_address_outside_the_rules_to_the_person_and_list_mode_refuses_it() {
        let rules = [("https://wiki.example.com", false)];
        let ask = ProjectPolicy::new(
            &settings(BrowserLevel::Browse, SitesMode::Ask, &rules),
            false,
        );
        assert_eq!(ask.wire(Level::Browse).1.mode, SitesMode::Ask);
        assert_eq!(ask.sites_mode(), SitesMode::Ask);
        for new_site in ["https://new.example/", "https://new.example/a/b?token=1#x"] {
            assert_eq!(
                ask.url_target(&url(new_site)),
                Ok(UrlTarget::NewSite),
                "{new_site}"
            );
        }
        for (refused, code) in [
            ("http://10.0.0.1/", ErrorCode::OriginNotAllowed),
            ("https://accounts.google.com/", ErrorCode::OriginDeniedFixed),
            ("https://wiki.example.com/x", ErrorCode::UrlNotFromPage),
        ] {
            assert_eq!(ask.url_target(&url(refused)), Err(code), "{refused}");
        }
        let list = browse(&rules);
        assert_eq!(list.sites_mode(), SitesMode::List);
        assert_eq!(
            list.url_target(&url("https://new.example/")),
            Err(ErrorCode::OriginNotAllowed)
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
