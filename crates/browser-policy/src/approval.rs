use std::collections::VecDeque;
use std::fmt;
use std::time::Instant;

use speedwave_browser_protocol::PageUrl;

use crate::consent::CONSENT_WAIT;
use crate::policy::{ProjectPolicy, UrlTarget};

const MAX_HELD: usize = 64;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct SiteApprovals {
    waits: VecDeque<(String, Instant)>,
    shown: VecDeque<(PageUrl, Instant)>,
    answers: u64,
}

/// Where a call waiting for a site approval stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteWait {
    /// The call starts waiting.
    Asked,
    /// The same call waited before.
    Waiting,
    /// The call waited longer than a request lives.
    Expired,
}

impl SiteApprovals {
    pub(crate) fn wait(&mut self, call: &str, now: Instant) -> SiteWait {
        match self.waits.iter().position(|(held, _)| held == call) {
            Some(at) if self.waits[at].1 + CONSENT_WAIT <= now => {
                self.waits.remove(at);
                SiteWait::Expired
            }
            Some(_) => SiteWait::Waiting,
            None => {
                push_bounded(&mut self.waits, (call.to_string(), now));
                SiteWait::Asked
            }
        }
    }

    pub(crate) fn end(&mut self, call: &str) {
        self.waits.retain(|(held, _)| held != call);
    }

    pub(crate) fn send(&mut self, url: &PageUrl, policy: &ProjectPolicy, now: Instant) {
        self.expire(now);
        if policy.url_target(url) == Ok(UrlTarget::NewSite) && !self.shows(url) {
            push_bounded(&mut self.shown, (url.clone(), now));
        }
    }

    pub(crate) fn answer(&mut self) {
        self.answers += 1;
    }

    pub(crate) fn shows(&self, url: &PageUrl) -> bool {
        self.shown.iter().any(|(held, _)| held == url)
    }

    pub(crate) fn answers(&self) -> u64 {
        self.answers
    }

    pub(crate) fn expire(&mut self, now: Instant) {
        self.shown.retain(|(_, at)| *at + CONSENT_WAIT > now);
    }
}

impl fmt::Debug for SiteApprovals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SiteApprovals")
            .field("waits", &self.waits.len())
            .field("shown", &self.shown.len())
            .field("answers", &self.answers)
            .finish()
    }
}

fn push_bounded<T>(queue: &mut VecDeque<T>, item: T) {
    if queue.len() == MAX_HELD {
        queue.pop_front();
    }
    queue.push_back(item);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use speedwave_browser_protocol::SitesMode;

    use super::*;
    use crate::settings::{BrowserLevel, BrowserSettings, SiteRule};

    fn url(text: &str) -> PageUrl {
        PageUrl::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn ask(sites: &[&str]) -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Browse,
                sites: SitesMode::Ask,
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

    #[test]
    fn a_call_waits_once_and_the_same_call_expires_after_ten_minutes() {
        let start = Instant::now();
        let mut approvals = SiteApprovals::default();
        assert_eq!(approvals.wait("navigate a", start), SiteWait::Asked);
        assert_eq!(approvals.wait("navigate b", start), SiteWait::Asked);
        let later = start + Duration::from_secs(9 * 60);
        assert_eq!(approvals.wait("navigate a", later), SiteWait::Waiting);
        let expired = start + Duration::from_secs(10 * 60);
        assert_eq!(approvals.wait("navigate a", expired), SiteWait::Expired);
        assert_eq!(approvals.wait("navigate a", expired), SiteWait::Asked);
        approvals.end("navigate b");
        assert_eq!(approvals.wait("navigate b", expired), SiteWait::Asked);
    }

    #[test]
    fn an_address_sent_to_a_new_site_is_shown_until_ten_minutes_pass() {
        let start = Instant::now();
        let mut approvals = SiteApprovals::default();
        let first = url("https://new.example/a?q=1");
        let second = url("https://new.example/b?q=2");
        approvals.send(&first, &ask(&[]), start);
        approvals.send(&second, &ask(&[]), start);
        approvals.answer();
        assert!(approvals.shows(&first));
        assert!(approvals.shows(&second));
        assert!(!approvals.shows(&url("https://new.example/c?q=3")));
        approvals.expire(start + Duration::from_secs(10 * 60));
        assert!(!approvals.shows(&first));
    }

    #[test]
    fn the_debug_text_holds_no_call_and_no_address() {
        let mut approvals = SiteApprovals::default();
        approvals.wait(
            "navigate {\"url\":\"https://new.example/?q=secret\"}",
            Instant::now(),
        );
        approvals.send(
            &url("https://new.example/?q=secret"),
            &ask(&[]),
            Instant::now(),
        );
        let text = format!("{approvals:?}");
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("new.example"), "{text}");
    }

    #[test]
    fn an_address_of_a_listed_site_is_not_shown() {
        let now = Instant::now();
        let mut approvals = SiteApprovals::default();
        let listed = url("https://wiki.example.com/");
        approvals.send(&listed, &ask(&["https://wiki.example.com"]), now);
        assert!(!approvals.shows(&listed));
    }
}
