use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::codes::SitesMode;
use crate::consts::MAX_SITE_RULES;
use crate::wire::{Origin, Site};

/// Hosts the agent never opens.
pub const FIXED_DENYLIST: &[&str] = &[
    "chromewebstore.google.com",
    "chrome.google.com",
    "microsoftedge.microsoft.com",
    "vault.bitwarden.com",
    "vault.bitwarden.eu",
    "*.1password.com",
    "*.1password.eu",
    "*.1password.ca",
    "*.lastpass.com",
    "lastpass.com",
    "app.dashlane.com",
    "*.keepersecurity.com",
    "*.keepersecurity.eu",
    "app.nordpass.com",
    "pass.proton.me",
    "accounts.google.com",
    "myaccount.google.com",
    "passwords.google.com",
    "admin.google.com",
    "login.microsoftonline.com",
    "login.live.com",
    "account.live.com",
    "account.microsoft.com",
    "mysignins.microsoft.com",
    "id.atlassian.com",
    "appleid.apple.com",
    "account.apple.com",
    "idmsa.apple.com",
    "signin.aws.amazon.com",
    "account.proton.me",
];

/// Sites policy of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SitesPolicy {
    /// Mode.
    pub mode: SitesMode,
    /// Rules.
    #[schemars(length(max = MAX_SITE_RULES))]
    pub rules: Vec<Site>,
}

impl SitesPolicy {
    /// Whether the origin is allowed.
    pub fn allows(&self, origin: &Origin) -> bool {
        !denied(origin) && self.rules.iter().any(|rule| rule.matches(origin))
    }

    pub(crate) fn is_consistent(&self) -> bool {
        self.rules.len() <= MAX_SITE_RULES
    }
}

impl Site {
    /// Whether the rule matches the origin.
    pub fn matches(&self, origin: &Origin) -> bool {
        match self.wildcard_domain() {
            Some(domain) => origin
                .as_str()
                .strip_prefix("https://")
                .is_some_and(|host| !host.contains(':') && within(host, domain)),
            None => self.as_str() == origin.as_str(),
        }
    }
}

/// Whether the origin is on the fixed denylist.
pub fn denied(origin: &Origin) -> bool {
    let Some((_, authority)) = origin.as_str().split_once("://") else {
        return false;
    };
    let host = authority.split(':').next().unwrap_or(authority);
    FIXED_DENYLIST
        .iter()
        .any(|entry| match entry.strip_prefix("*.") {
            Some(domain) => within(host, domain),
            None => host == *entry,
        })
}

fn within(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::is_host;

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn policy(rules: &[&str]) -> SitesPolicy {
        SitesPolicy {
            mode: SitesMode::List,
            rules: rules
                .iter()
                .map(|r| Site::new(*r).unwrap_or_else(|e| panic!("{r}: {e}")))
                .collect(),
        }
    }

    #[test]
    fn an_exact_rule_matches_only_the_identical_origin() {
        let p = policy(&["https://example.com", "http://localhost:3000"]);
        assert!(p.allows(&origin("https://example.com")));
        assert!(p.allows(&origin("http://localhost:3000")));
        for other in [
            "http://example.com",
            "https://example.com:8443",
            "https://www.example.com",
            "http://localhost:3001",
            "https://localhost:3000",
        ] {
            assert!(!p.allows(&origin(other)), "{other}");
        }
    }

    #[test]
    fn a_wildcard_matches_https_without_port_on_the_domain_and_below() {
        let p = policy(&["*.example.com"]);
        for good in [
            "https://example.com",
            "https://docs.example.com",
            "https://a.b.example.com",
        ] {
            assert!(p.allows(&origin(good)), "{good}");
        }
        for bad in [
            "http://example.com",
            "http://docs.example.com",
            "https://docs.example.com:8443",
            "https://badexample.com",
            "https://example.com.evil.test",
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda",
        ] {
            assert!(!p.allows(&origin(bad)), "{bad}");
        }
    }

    #[test]
    fn a_denylist_entry_matches_the_host_whatever_the_scheme_or_port() {
        for denied_origin in [
            "https://accounts.google.com",
            "http://accounts.google.com:8080",
            "https://my.1password.com",
            "https://1password.com",
            "https://lastpass.com",
            "http://chromewebstore.google.com",
        ] {
            assert!(denied(&origin(denied_origin)), "{denied_origin}");
        }
        for open in [
            "https://docs.google.com",
            "https://sub.accounts.google.com",
            "https://notlastpass.com",
            "http://[::1]:3000",
        ] {
            assert!(!denied(&origin(open)), "{open}");
        }
    }

    #[test]
    fn the_denylist_wins_over_any_rule() {
        let p = policy(&[
            "*.google.com",
            "https://accounts.google.com",
            "http://chromewebstore.google.com:8080",
        ]);
        assert!(p.allows(&origin("https://docs.google.com")));
        assert!(!p.allows(&origin("https://accounts.google.com")));
        assert!(!p.allows(&origin("http://chromewebstore.google.com:8080")));
    }

    #[test]
    fn no_rule_allows_nothing() {
        assert!(!policy(&[]).allows(&origin("https://example.com")));
    }

    #[test]
    fn every_denylist_entry_is_a_host_or_a_wildcard_domain() {
        for entry in FIXED_DENYLIST {
            let host = entry.strip_prefix("*.").unwrap_or(entry);
            assert!(is_host(host) && host.contains('.'), "{entry}");
        }
    }

    #[test]
    fn a_policy_reads_with_at_most_the_rule_limit() {
        let rules: Vec<String> = (0..=MAX_SITE_RULES)
            .map(|i| format!("\"https://s{i}.example\""))
            .collect();
        let json = |n: usize| format!("{{\"mode\":\"ask\",\"rules\":[{}]}}", rules[..n].join(","));
        let read = |n| serde_json::from_str::<SitesPolicy>(&json(n));
        assert!(read(MAX_SITE_RULES).is_ok_and(|p| p.is_consistent()));
        assert!(read(MAX_SITE_RULES + 1).is_ok_and(|p| !p.is_consistent()));
        assert!(serde_json::from_str::<SitesPolicy>(
            "{\"mode\":\"list\",\"rules\":[\"https://example.com:443\"]}"
        )
        .is_err());
        assert!(serde_json::from_str::<SitesPolicy>("{\"mode\":\"always\",\"rules\":[]}").is_err());
    }
}
