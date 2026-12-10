use std::collections::BTreeMap;

use speedwave_browser_protocol::{Level, Origin, SessionId, TabRef};

/// A tab the person added to the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    /// Current origin of the tab.
    pub origin: Origin,
    /// Title the extension reported when the tab was added.
    pub title: String,
}

/// The tabs the person added, bound to one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    id: SessionId,
    project: String,
    level: Level,
    tabs: BTreeMap<TabRef, SessionTab>,
}

impl Session {
    /// An empty session of `project` at level View.
    pub fn new(id: SessionId, project: impl Into<String>) -> Self {
        Self {
            id,
            project: project.into(),
            level: Level::View,
            tabs: BTreeMap::new(),
        }
    }

    /// Session id.
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Project the session is bound to.
    pub fn project(&self) -> &str {
        &self.project
    }

    /// Access level.
    pub fn level(&self) -> Level {
        self.level
    }

    /// Adds `tab`, or replaces what the session knew about it.
    pub fn add_tab(&mut self, tab: TabRef, origin: Origin, title: impl Into<String>) {
        self.tabs.insert(
            tab,
            SessionTab {
                origin,
                title: title.into(),
            },
        );
    }

    /// Removes `tab`; false when the session did not hold it.
    pub fn remove_tab(&mut self, tab: &TabRef) -> bool {
        self.tabs.remove(tab).is_some()
    }

    /// Records a navigation of `tab` to `origin`; false when the session does not hold it.
    pub fn navigate(&mut self, tab: &TabRef, origin: Origin) -> bool {
        match self.tabs.get_mut(tab) {
            Some(entry) => {
                entry.origin = origin;
                true
            }
            None => false,
        }
    }

    /// The tab `tab`, when the session holds it.
    pub fn tab(&self, tab: &TabRef) -> Option<&SessionTab> {
        self.tabs.get(tab)
    }

    /// Every tab, ordered by reference.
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
    fn a_new_session_is_empty_and_view_only() {
        let s = session();
        assert_eq!(s.tabs().count(), 0);
        assert_eq!(s.level(), Level::View);
        assert_eq!(s.project(), "demo");
        assert_eq!(s.id().as_str(), "s1");
    }

    #[test]
    fn tabs_are_added_navigated_and_removed() {
        let mut s = session();
        s.add_tab(tab("t1"), origin("https://a.example"), "A");
        assert!(s.navigate(&tab("t1"), origin("https://b.example")));
        assert_eq!(
            s.tab(&tab("t1")).map(|t| t.origin.as_str()),
            Some("https://b.example")
        );
        assert!(!s.navigate(&tab("t2"), origin("https://b.example")));
        assert!(s.remove_tab(&tab("t1")));
        assert!(!s.remove_tab(&tab("t1")));
        assert!(s.tab(&tab("t1")).is_none());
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
