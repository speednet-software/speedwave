use std::collections::VecDeque;
use std::time::Instant;

use speedwave_browser_protocol::{ErrorCode, Origin, PageUrl};
use url::Url;

use crate::consent::CONSENT_WAIT;
use crate::policy::{ProjectPolicy, UrlTarget};

const MAX_HELD: usize = 64;

/// The site approvals in Chrome that the calls of one session wait for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SiteApprovals {
    waits: VecDeque<(String, Instant)>,
    shown: VecDeque<(PageUrl, Instant)>,
    granted: VecDeque<(PageUrl, Instant)>,
    approved: u64,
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
    /// Starts or continues the wait of `call`.
    pub fn wait(&mut self, call: &str, now: Instant) -> SiteWait {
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

    /// Ends the wait of `call`.
    pub fn end(&mut self, call: &str) {
        self.waits.retain(|(held, _)| held != call);
    }

    /// Records an address on its way to the extension.
    pub fn send(&mut self, url: &PageUrl, policy: &ProjectPolicy, now: Instant) {
        self.expire(now);
        match policy.url_target(url) {
            Ok(UrlTarget::NewSite) => push_bounded(&mut self.shown, (url.clone(), now)),
            Err(ErrorCode::UrlNotFromPage) => {
                if let Some(at) = self.granted.iter().position(|(held, _)| held == url) {
                    self.granted.remove(at);
                }
            }
            _ => {}
        }
    }

    /// Applies the person's approval of the site `origin`.
    pub fn approve(&mut self, origin: &Origin, now: Instant) {
        self.expire(now);
        self.approved += 1;
        let mut shown: Vec<PageUrl> = Vec::new();
        self.shown.retain(|(url, _)| {
            let on_site = origin_of(url).as_deref() == Some(origin.as_str());
            if on_site && !shown.contains(url) {
                shown.push(url.clone());
            }
            !on_site
        });
        if let [only] = shown.as_slice() {
            push_bounded(&mut self.granted, (only.clone(), now));
        }
    }

    /// Whether `url` may go once to the site the person approved for it.
    pub fn grants(&self, url: &PageUrl) -> bool {
        self.granted.iter().any(|(held, _)| held == url)
    }

    /// The approvals so far.
    pub fn approvals(&self) -> u64 {
        self.approved
    }

    /// Drops what outlived a request.
    pub fn expire(&mut self, now: Instant) {
        let live = |(_, at): &(PageUrl, Instant)| *at + CONSENT_WAIT > now;
        self.shown.retain(live);
        self.granted.retain(live);
    }
}

fn push_bounded<T>(queue: &mut VecDeque<T>, item: T) {
    if queue.len() == MAX_HELD {
        queue.pop_front();
    }
    queue.push_back(item);
}

fn origin_of(url: &PageUrl) -> Option<String> {
    Url::parse(url.as_str())
        .ok()
        .map(|parsed| parsed.origin().ascii_serialization())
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

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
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
    fn an_approval_grants_the_one_address_the_prompt_showed_once() {
        let now = Instant::now();
        let mut approvals = SiteApprovals::default();
        let built = url("https://new.example/search?q=1");
        approvals.send(&built, &ask(&[]), now);
        assert!(!approvals.grants(&built));
        approvals.approve(&origin("https://other.example"), now);
        assert!(!approvals.grants(&built));
        approvals.approve(&origin("https://new.example"), now);
        assert_eq!(approvals.approvals(), 2);
        assert!(approvals.grants(&built));
        assert!(!approvals.grants(&url("https://new.example/search?q=2")));
        approvals.send(&built, &ask(&["https://new.example"]), now);
        assert!(!approvals.grants(&built));
    }

    #[test]
    fn two_addresses_for_one_new_site_get_no_grant() {
        let now = Instant::now();
        let mut approvals = SiteApprovals::default();
        let first = url("https://new.example/a?q=1");
        let second = url("https://new.example/b?q=2");
        approvals.send(&first, &ask(&[]), now);
        approvals.send(&second, &ask(&[]), now);
        approvals.send(&first, &ask(&[]), now);
        approvals.approve(&origin("https://new.example"), now);
        assert!(!approvals.grants(&first));
        assert!(!approvals.grants(&second));
    }

    #[test]
    fn an_address_shown_or_granted_ten_minutes_ago_is_forgotten() {
        let start = Instant::now();
        let mut approvals = SiteApprovals::default();
        let old = url("https://new.example/a?q=1");
        approvals.send(&old, &ask(&[]), start);
        let later = start + Duration::from_secs(10 * 60);
        let fresh = url("https://new.example/b?q=2");
        approvals.send(&fresh, &ask(&[]), later);
        approvals.approve(&origin("https://new.example"), later);
        assert!(approvals.grants(&fresh));
        approvals.expire(later + Duration::from_secs(10 * 60));
        assert!(!approvals.grants(&fresh));
    }

    #[test]
    fn an_address_of_a_listed_site_is_not_shown() {
        let now = Instant::now();
        let mut approvals = SiteApprovals::default();
        let listed = url("https://wiki.example.com/");
        approvals.send(&listed, &ask(&["https://wiki.example.com"]), now);
        approvals.approve(&origin("https://wiki.example.com"), now);
        assert!(!approvals.grants(&listed));
    }
}
