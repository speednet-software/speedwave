use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use speedwave_browser_protocol::{
    ErrorCode, Level, Op, Origin, PageUrl, SessionId, TabInfo, TabRef,
};

use crate::approval::{SiteApprovals, SiteWait};
use crate::policy::ProjectPolicy;

/// An added tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    /// Origin.
    pub origin: Origin,
    /// Title.
    pub title: String,
    /// The agent opened the tab.
    pub opened_by_agent: bool,
}

/// The added tabs of one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    id: SessionId,
    project: String,
    tabs: BTreeMap<TabRef, SessionTab>,
    read_origins: BTreeSet<Origin>,
    approvals: SiteApprovals,
    denied_sites: BTreeSet<Origin>,
}

/// What a navigation did to a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Navigation {
    /// The tab stays.
    Kept,
    /// The tab left the session.
    Dropped,
    /// The tab is not in the session.
    Unknown,
}

/// What a result of an agent operation did to its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// The tab stays on the reported origin.
    Kept,
    /// The result is refused.
    Refused {
        /// Error code of the call.
        code: ErrorCode,
        /// The tab left the session.
        removed: bool,
    },
}

impl Session {
    /// An empty session.
    pub fn new(id: SessionId, project: impl Into<String>) -> Self {
        Self {
            id,
            project: project.into(),
            tabs: BTreeMap::new(),
            read_origins: BTreeSet::new(),
            approvals: SiteApprovals::default(),
            denied_sites: BTreeSet::new(),
        }
    }

    /// Session id.
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Project.
    pub fn project(&self) -> &str {
        &self.project
    }

    /// Adds or replaces `tab`.
    pub fn add_tab(&mut self, tab: TabRef, origin: Origin, title: impl Into<String>) {
        let opened_by_agent = self.tabs.get(&tab).is_some_and(|t| t.opened_by_agent);
        self.tabs.insert(
            tab,
            SessionTab {
                origin,
                title: title.into(),
                opened_by_agent,
            },
        );
    }

    /// Adds `tab` as one the agent opened.
    pub fn mark_opened_by_agent(&mut self, tab: TabRef, origin: Origin) {
        let held = self.tabs.entry(tab).or_insert_with(|| SessionTab {
            origin: origin.clone(),
            title: String::new(),
            opened_by_agent: true,
        });
        held.origin = origin;
        held.opened_by_agent = true;
    }

    /// Removes `tab`.
    pub fn remove_tab(&mut self, tab: &TabRef) -> bool {
        self.tabs.remove(tab).is_some()
    }

    /// Applies a navigation of `tab` to `origin` in a session at `level`.
    pub fn navigate(
        &mut self,
        tab: &TabRef,
        origin: Origin,
        level: Level,
        policy: &ProjectPolicy,
    ) -> Navigation {
        let Some(held) = self.tabs.get_mut(tab) else {
            return Navigation::Unknown;
        };
        if held.origin == origin || (level != Level::View && policy.keeps(&origin)) {
            held.origin = origin;
            Navigation::Kept
        } else {
            self.tabs.remove(tab);
            Navigation::Dropped
        }
    }

    /// Applies the result of `op` that left `tab` on `origin`.
    pub fn arrive(
        &mut self,
        op: Op,
        tab: &TabRef,
        origin: Origin,
        policy: &ProjectPolicy,
    ) -> Arrival {
        let held = self.tabs.get(tab).map(|t| t.origin.clone());
        let refuse = |session: &mut Self, code| Arrival::Refused {
            code,
            removed: session.tabs.remove(tab).is_some(),
        };
        match op {
            Op::Navigate | Op::OpenTab if !policy.allows(&origin) => {
                refuse(self, ErrorCode::OriginNotAllowed)
            }
            Op::OpenTab => {
                self.mark_opened_by_agent(tab.clone(), origin);
                Arrival::Kept
            }
            Op::Navigate => match self.tabs.get_mut(tab) {
                Some(held) => {
                    held.origin = origin;
                    Arrival::Kept
                }
                None => refuse(self, ErrorCode::TabNotInSession),
            },
            _ if held.as_ref() == Some(&origin) => {
                if matches!(op, Op::ReadPage | Op::Screenshot) {
                    self.read_origins.insert(origin);
                }
                Arrival::Kept
            }
            _ => refuse(self, ErrorCode::TabNotInSession),
        }
    }

    /// Records frame reads.
    pub fn read_frames(&mut self, origins: &[Origin]) {
        self.read_origins.extend(origins.iter().cloned());
    }

    /// Records listed tabs as reads.
    pub fn read_titles(&mut self, listed: &[TabInfo]) {
        let shown = listed
            .iter()
            .filter(|info| self.tabs.contains_key(&info.tab))
            .map(|info| info.origin.clone());
        self.read_origins.extend(shown.collect::<Vec<_>>());
    }

    /// Looks up `tab`.
    pub fn tab(&self, tab: &TabRef) -> Option<&SessionTab> {
        self.tabs.get(tab)
    }

    /// Every tab.
    pub fn tabs(&self) -> impl Iterator<Item = (&TabRef, &SessionTab)> {
        self.tabs.iter()
    }

    /// Starts or continues the wait of `call` for a site answer.
    pub fn wait_for_site(&mut self, call: &str, now: Instant) -> SiteWait {
        self.approvals.wait(call, now)
    }

    /// Ends the wait of `call`.
    pub fn end_site_wait(&mut self, call: &str) {
        self.approvals.end(call);
    }

    /// Records an address on its way to the extension.
    pub fn send_address(&mut self, url: &PageUrl, policy: &ProjectPolicy, now: Instant) {
        self.approvals.send(url, policy, now);
    }

    /// Forgets the addresses sent longer ago than a request lives.
    pub fn expire_addresses(&mut self, now: Instant) {
        self.approvals.expire(now);
    }

    /// Records the person's answer to a site prompt.
    pub fn answer_site(&mut self) {
        self.approvals.answer();
    }

    /// Records the person's denial of the site `origin`.
    pub fn deny_site(&mut self, origin: Origin) {
        self.denied_sites.insert(origin);
        self.approvals.answer();
    }

    pub(crate) fn denies_site(&self, origin: &Origin) -> bool {
        self.denied_sites.contains(origin)
    }

    /// How many site prompts the person answered.
    pub fn site_answers(&self) -> u64 {
        self.approvals.answers()
    }

    pub(crate) fn shows_address(&self, url: &PageUrl) -> bool {
        self.approvals.shows(url)
    }

    pub(crate) fn reads(&self) -> &BTreeSet<Origin> {
        &self.read_origins
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{BrowserLevel, BrowserSettings, SiteRule};

    fn browse(sites: &[&str]) -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Browse,
                allowlist: sites
                    .iter()
                    .map(|site| SiteRule {
                        site: (*site).into(),
                        build_urls: false,
                        trusted: false,
                        work_from_screenshots: false,
                    })
                    .collect(),
                ..BrowserSettings::default()
            },
            false,
        )
    }

    fn tab(text: &str) -> TabRef {
        TabRef::new(text).unwrap_or_else(|_| panic!("tab ref"))
    }

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap_or_else(|_| panic!("origin"))
    }

    fn session() -> Session {
        Session::new(
            SessionId::new("s1").unwrap_or_else(|_| panic!("id")),
            "demo",
        )
    }

    #[test]
    fn the_frame_origins_of_a_read_join_the_reads() {
        let mut s = session();
        s.read_frames(&[
            origin("https://frame.example"),
            origin("https://other.example"),
        ]);
        assert_eq!(
            s.reads().iter().map(Origin::as_str).collect::<Vec<_>>(),
            ["https://frame.example", "https://other.example"]
        );
    }

    #[test]
    fn a_new_session_is_empty() {
        let s = session();
        assert_eq!(s.tabs().count(), 0);
        assert_eq!(s.project(), "demo");
        assert_eq!(s.id().as_str(), "s1");
    }

    #[test]
    fn tabs_are_added_and_removed() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        assert!(s.remove_tab(&tab("t1")));
        assert!(!s.remove_tab(&tab("t1")));
        assert!(s.tab(&tab("t1")).is_none());
    }

    #[test]
    fn a_navigation_within_the_origin_keeps_the_tab_at_view_level() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        assert_eq!(
            s.navigate(
                &tab("t1"),
                origin("https://a.example"),
                Level::View,
                &ProjectPolicy::default()
            ),
            Navigation::Kept
        );
        assert_eq!(
            s.tab(&tab("t1")).map(|t| t.origin.as_str()),
            Some("https://a.example")
        );
    }

    #[test]
    fn a_navigation_to_another_origin_drops_the_tab_at_view_level() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        assert_eq!(
            s.navigate(
                &tab("t1"),
                origin("https://b.example"),
                Level::View,
                &ProjectPolicy::default()
            ),
            Navigation::Dropped
        );
        assert!(s.tab(&tab("t1")).is_none());
    }

    #[test]
    fn a_navigation_of_a_tab_outside_the_session_changes_nothing() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        assert_eq!(
            s.navigate(
                &tab("t2"),
                origin("https://b.example"),
                Level::View,
                &ProjectPolicy::default()
            ),
            Navigation::Unknown
        );
        assert_eq!(s.tabs().count(), 1);
    }

    #[test]
    fn adding_a_tab_again_replaces_it() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        s.add_tab(tab("t1"), origin("https://c.example"), "C");
        assert_eq!(s.tabs().count(), 1);
        assert_eq!(s.tab(&tab("t1")).map(|t| t.title.as_str()), Some("C"));
    }

    #[test]
    fn a_browse_session_keeps_a_tab_that_moves_to_an_allowed_origin() {
        let mut s = session();
        let policy = browse(&["*.example.com"]);
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        assert_eq!(
            s.navigate(
                &tab("t1"),
                origin("https://b.example.com"),
                Level::Browse,
                &policy
            ),
            Navigation::Kept
        );
        assert_eq!(
            s.tab(&tab("t1")).map(|t| t.origin.as_str()),
            Some("https://b.example.com")
        );
        assert_eq!(
            s.navigate(
                &tab("t1"),
                origin("https://evil.test"),
                Level::Browse,
                &policy
            ),
            Navigation::Dropped
        );
        assert!(s.tab(&tab("t1")).is_none());
    }

    #[test]
    fn an_act_session_keeps_a_tab_that_moves_to_an_allowed_origin() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        assert_eq!(
            s.navigate(
                &tab("t1"),
                origin("https://b.example.com"),
                Level::Act,
                &browse(&["*.example.com"])
            ),
            Navigation::Kept
        );
    }

    #[test]
    fn a_view_session_drops_a_moved_tab_even_when_the_policy_allows_the_origin() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        assert_eq!(
            s.navigate(
                &tab("t1"),
                origin("https://b.example.com"),
                Level::View,
                &browse(&["*.example.com"])
            ),
            Navigation::Dropped
        );
    }

    #[test]
    fn an_agent_tab_is_added_once_and_keeps_its_mark_when_the_event_follows() {
        let mut s = session();
        s.mark_opened_by_agent(tab("t2"), origin("https://a.example.com"));
        assert_eq!(s.tab(&tab("t2")).map(|t| t.opened_by_agent), Some(true));
        s.add_tab(tab("t2"), origin("https://a.example.com"), "Opened");
        let held = s.tab(&tab("t2")).cloned();
        assert_eq!(held.as_ref().map(|t| t.opened_by_agent), Some(true));
        assert_eq!(held.map(|t| t.title), Some("Opened".to_string()));
        s.add_tab(tab("t1"), origin("https://a.example.com"), "Mine");
        assert_eq!(s.tab(&tab("t1")).map(|t| t.opened_by_agent), Some(false));
        s.mark_opened_by_agent(tab("t1"), origin("https://b.example.com"));
        assert_eq!(s.tabs().count(), 2);
    }

    #[test]
    fn a_navigation_result_moves_the_tab_only_to_an_allowed_origin() {
        let policy = browse(&["*.example.com"]);
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        assert_eq!(
            s.arrive(
                Op::Navigate,
                &tab("t1"),
                origin("https://b.example.com"),
                &policy
            ),
            Arrival::Kept
        );
        assert_eq!(
            s.tab(&tab("t1")).map(|t| t.origin.as_str()),
            Some("https://b.example.com")
        );
        assert_eq!(
            s.arrive(
                Op::Navigate,
                &tab("t1"),
                origin("https://evil.test"),
                &policy
            ),
            Arrival::Refused {
                code: ErrorCode::OriginNotAllowed,
                removed: true
            }
        );
        assert_eq!(
            s.arrive(
                Op::Navigate,
                &tab("t9"),
                origin("https://b.example.com"),
                &policy
            ),
            Arrival::Refused {
                code: ErrorCode::TabNotInSession,
                removed: false
            }
        );
    }

    #[test]
    fn an_opened_tab_joins_the_session_as_the_agent_s_only_on_an_allowed_origin() {
        let policy = browse(&["*.example.com"]);
        let mut s = session();
        assert_eq!(
            s.arrive(
                Op::OpenTab,
                &tab("t2"),
                origin("https://b.example.com"),
                &policy
            ),
            Arrival::Kept
        );
        assert_eq!(s.tab(&tab("t2")).map(|t| t.opened_by_agent), Some(true));
        assert_eq!(
            s.arrive(
                Op::OpenTab,
                &tab("t3"),
                origin("https://evil.test"),
                &policy
            ),
            Arrival::Refused {
                code: ErrorCode::OriginNotAllowed,
                removed: false
            }
        );
        assert!(s.tab(&tab("t3")).is_none());
    }

    #[test]
    fn the_session_remembers_the_origins_its_reads_came_from() {
        let policy = browse(&["*.example.com"]);
        let mut s = session();
        let reads = |s: &Session| -> Vec<String> {
            s.reads().iter().map(|o| o.as_str().to_string()).collect()
        };
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        s.arrive(
            Op::Scroll,
            &tab("t1"),
            origin("https://a.example.com"),
            &policy,
        );
        assert!(reads(&s).is_empty(), "a scroll is no read");
        s.arrive(
            Op::ReadPage,
            &tab("t1"),
            origin("https://a.example.com"),
            &policy,
        );
        assert_eq!(reads(&s), ["https://a.example.com"]);
        s.arrive(
            Op::Screenshot,
            &tab("t1"),
            origin("https://c.example.com"),
            &policy,
        );
        assert_eq!(
            reads(&s),
            ["https://a.example.com"],
            "a refused result is no read"
        );
        s.add_tab(tab("t2"), origin("https://b.example.com"), "B");
        s.arrive(
            Op::Screenshot,
            &tab("t2"),
            origin("https://b.example.com"),
            &policy,
        );
        assert_eq!(
            reads(&s),
            ["https://a.example.com", "https://b.example.com"]
        );
    }

    #[test]
    fn a_scroll_result_from_another_origin_drops_the_tab() {
        let policy = browse(&["*.example.com"]);
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        assert_eq!(
            s.arrive(
                Op::Scroll,
                &tab("t1"),
                origin("https://a.example.com"),
                &policy
            ),
            Arrival::Kept
        );
        assert_eq!(
            s.arrive(
                Op::Scroll,
                &tab("t1"),
                origin("https://b.example.com"),
                &policy
            ),
            Arrival::Refused {
                code: ErrorCode::TabNotInSession,
                removed: true
            }
        );
    }

    #[test]
    fn a_read_result_is_checked_against_the_origin_the_tab_holds_when_it_arrives() {
        let policy = browse(&["*.example.com"]);
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example.com"), "A");
        s.navigate(
            &tab("t1"),
            origin("https://b.example.com"),
            Level::Browse,
            &policy,
        );
        for op in [Op::ReadPage, Op::Screenshot] {
            assert_eq!(
                s.arrive(op, &tab("t1"), origin("https://b.example.com"), &policy),
                Arrival::Kept,
                "{op:?}"
            );
        }
        assert_eq!(
            s.arrive(
                Op::ReadPage,
                &tab("t1"),
                origin("https://a.example.com"),
                &policy
            ),
            Arrival::Refused {
                code: ErrorCode::TabNotInSession,
                removed: true
            }
        );
        assert_eq!(
            s.arrive(
                Op::Screenshot,
                &tab("t1"),
                origin("https://b.example.com"),
                &policy
            ),
            Arrival::Refused {
                code: ErrorCode::TabNotInSession,
                removed: false
            }
        );
    }
}
