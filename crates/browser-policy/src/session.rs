use std::collections::BTreeMap;

use speedwave_browser_protocol::{Level, Origin, SessionId, TabRef};

/// An added tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    /// Origin.
    pub origin: Origin,
    /// Title.
    pub title: String,
}

/// The added tabs of one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    id: SessionId,
    project: String,
    tabs: BTreeMap<TabRef, SessionTab>,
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

impl Session {
    /// An empty session.
    pub fn new(id: SessionId, project: impl Into<String>) -> Self {
        Self {
            id,
            project: project.into(),
            tabs: BTreeMap::new(),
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
        self.tabs.insert(
            tab,
            SessionTab {
                origin,
                title: title.into(),
            },
        );
    }

    /// Removes `tab`.
    pub fn remove_tab(&mut self, tab: &TabRef) -> bool {
        self.tabs.remove(tab).is_some()
    }

    /// Applies a navigation of `tab` to `origin` at `level`.
    pub fn navigate(&mut self, tab: &TabRef, origin: Origin, level: Level) -> Navigation {
        let Some(held) = self.tabs.get(tab) else {
            return Navigation::Unknown;
        };
        match level {
            Level::View if held.origin == origin => Navigation::Kept,
            Level::View => {
                self.tabs.remove(tab);
                Navigation::Dropped
            }
        }
    }

    /// Looks up `tab`.
    pub fn tab(&self, tab: &TabRef) -> Option<&SessionTab> {
        self.tabs.get(tab)
    }

    /// Every tab.
    pub fn tabs(&self) -> impl Iterator<Item = (&TabRef, &SessionTab)> {
        self.tabs.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            s.navigate(&tab("t1"), origin("https://a.example"), Level::View),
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
            s.navigate(&tab("t1"), origin("https://b.example"), Level::View),
            Navigation::Dropped
        );
        assert!(s.tab(&tab("t1")).is_none());
    }

    #[test]
    fn a_navigation_of_a_tab_outside_the_session_changes_nothing() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        assert_eq!(
            s.navigate(&tab("t2"), origin("https://b.example"), Level::View),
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
}
