use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use speedwave_secure_channel::checked_string;

use crate::consts::{MAX_PAGE_PATTERN_CHARS, MAX_PAGE_URL_CHARS};

const MAX_ORIGIN_BYTES: usize = 300;
const MAX_HOST_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;
const MAX_LINK_DIGITS: usize = 16;
const JPEG_MAGIC: [u8; 3] = [0xFF, 0xD8, 0xFF];

fn b64_decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

fn is_ref(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_install_id(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.bytes().all(is_lower_hex))
}

fn is_instance_id(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(is_lower_hex)
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

fn is_extension_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn is_ax_role(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_brand(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
}

fn is_jpeg(value: &str) -> bool {
    b64_decode(value).is_some_and(|bytes| bytes.starts_with(&JPEG_MAGIC))
}

fn is_origin(value: &str) -> bool {
    let Some((scheme, authority)) = value.split_once("://") else {
        return false;
    };
    let scheme_ok = scheme
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b));
    scheme_ok && value.len() <= MAX_ORIGIN_BYTES && is_authority(authority)
}

fn is_authority(authority: &str) -> bool {
    let (host_ok, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let Some((inner, after)) = rest.split_once(']') else {
                return false;
            };
            let port = match after {
                "" => None,
                _ => match after.strip_prefix(':') {
                    Some(port) => Some(port),
                    None => return false,
                },
            };
            let host_ok = !inner.is_empty() && inner.bytes().all(|b| is_lower_hex(b) || b == b':');
            (host_ok, port)
        }
        None => {
            let (host, port) = match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            };
            let host_ok = !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-._".contains(&b));
            (host_ok, port)
        }
    };
    host_ok && port.is_none_or(is_port)
}

fn is_port(port: &str) -> bool {
    (1..=5).contains(&port.len())
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|n| n <= 65_535)
}

fn is_link_ref(value: &str) -> bool {
    value.strip_prefix('e').is_some_and(|digits| {
        (1..=MAX_LINK_DIGITS).contains(&digits.len())
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn is_page_url(value: &str) -> bool {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty())
        && value.chars().count() <= MAX_PAGE_URL_CHARS
        && !value.chars().any(|c| c.is_ascii_control() || c == ' ')
}

fn is_site(value: &str) -> bool {
    if let Some(domain) = value.strip_prefix("*.") {
        return domain.contains('.') && is_host(domain);
    }
    let (default_port, authority) = match value.strip_prefix("https://") {
        Some(authority) => ("443", authority),
        None => match value.strip_prefix("http://") {
            Some(authority) => ("80", authority),
            None => return false,
        },
    };
    match authority.split_once(':') {
        Some((host, port)) => {
            is_host(host) && is_port(port) && !port.starts_with('0') && port != default_port
        }
        None => is_host(authority),
    }
}

fn is_page_pattern(value: &str) -> bool {
    let (host, path) = value.split_at(value.find('/').unwrap_or(value.len()));
    let name = host.strip_prefix("*.").unwrap_or(host);
    value.len() <= MAX_PAGE_PATTERN_CHARS
        && is_host(name)
        && path
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'?' && b != b'#')
}

pub(crate) fn is_host(host: &str) -> bool {
    host.len() <= MAX_HOST_BYTES
        && host.split('.').all(is_label)
        && host
            .rsplit('.')
            .next()
            .is_some_and(|last| !last.bytes().all(|b| b.is_ascii_digit()))
}

fn is_label(label: &str) -> bool {
    (1..=MAX_LABEL_BYTES).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

checked_string!(
    /// Frame id.
    FrameId,
    "frame id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Session id.
    SessionId,
    "session id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Tab reference.
    TabRef,
    "tab ref",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Prepared action id.
    PrepareId,
    "prepare id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Consent request id.
    ConsentId,
    "consent id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Extension install id.
    InstallId,
    "install id",
    "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    is_install_id
);

checked_string!(
    /// Desktop instance id.
    InstanceId,
    "instance id",
    "^[0-9a-f]{16}$",
    is_instance_id
);

checked_string!(
    /// Chrome extension id.
    ExtensionId,
    "extension id",
    "^[a-p]{32}$",
    is_extension_id
);

checked_string!(
    /// Browser brand.
    BrowserBrand,
    "browser brand",
    "^[A-Za-z0-9 ._-]{1,64}$",
    is_brand
);

checked_string!(
    /// Accessibility role.
    AxRole,
    "accessibility role",
    "^[A-Za-z]{1,64}$",
    is_ax_role
);

checked_string!(
    /// Origin.
    Origin,
    "origin",
    "^[a-z][a-z0-9+.-]*://([a-z0-9._-]+|\\[[0-9a-f:]+\\])(:[0-9]{1,5})?$",
    max MAX_ORIGIN_BYTES,
    is_origin
);

checked_string!(
    /// Link reference.
    LinkRef,
    "link ref",
    "^e[1-9][0-9]{0,15}$",
    is_link_ref
);

checked_string!(
    /// Page address.
    PageUrl,
    "page url",
    "^https?://[^\\x00-\\x20\\x7f]+$",
    max MAX_PAGE_URL_CHARS,
    is_page_url
);

checked_string!(
    /// Site rule.
    Site,
    "site",
    "^(https?://[a-z0-9-]+(\\.[a-z0-9-]+)*(:[1-9][0-9]{0,4})?|\\*\\.[a-z0-9-]+(\\.[a-z0-9-]+)+)$",
    max MAX_ORIGIN_BYTES,
    is_site
);

impl Site {
    /// The domain of a wildcard rule.
    pub fn wildcard_domain(&self) -> Option<&str> {
        self.0.strip_prefix("*.")
    }
}

checked_string!(
    /// Host and path pattern of a page.
    PagePattern,
    "page pattern",
    "^(\\*\\.)?[a-z0-9.-]+(/[!-\"$->@-~]*)?$",
    max MAX_PAGE_PATTERN_CHARS,
    is_page_pattern
);

checked_string!(
    /// JPEG image as base64url.
    JpegImage,
    "jpeg image",
    "^_9j_[A-Za-z0-9_-]*$",
    is_jpeg
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_accept_the_charset_and_length() {
        assert!(FrameId::new("a1_-Z").is_ok());
        assert!(FrameId::new("x".repeat(64)).is_ok());
        assert!(FrameId::new("").is_err());
        assert!(FrameId::new("x".repeat(65)).is_err());
        assert!(FrameId::new("a.b").is_err());
        assert!(FrameId::new("ą").is_err());
    }

    #[test]
    fn a_page_pattern_is_a_host_or_wildcard_with_an_optional_path() {
        for good in [
            "gitlab.example.com",
            "gitlab.example.com/-/user_settings/*",
            "*.bank.example/admin/*",
            "*.example",
            "a.example/*/settings/*.json",
            "a.example/%C5%82*",
        ] {
            assert!(PagePattern::new(good).is_ok(), "{good}");
        }
        let longest = format!("a.example/{}", "x".repeat(MAX_PAGE_PATTERN_CHARS - 10));
        assert!(PagePattern::new(longest.clone()).is_ok());
        for bad in [
            "",
            "/admin",
            "https://a.example/admin",
            "a.example:8443/admin",
            "A.example/admin",
            "a.example/admin?tab=1",
            "a.example/admin#x",
            "a.example/ad min",
            "a.example/żółw",
            "*.*.example",
            "a*.example",
            "10.0.0.1/admin",
            "a_b.example",
            "-a.example",
        ] {
            assert!(PagePattern::new(bad).is_err(), "{bad}");
        }
        assert!(PagePattern::new(format!("{longest}x")).is_err());
    }

    #[test]
    fn origins_are_scheme_host_and_port_only() {
        for good in [
            "https://example.com",
            "http://localhost:8080",
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda",
            "http://[::1]:3000",
            "http://[::1]",
            "https://xn--bcher-kva.example",
        ] {
            assert!(Origin::new(good).is_ok(), "{good}");
        }
        for bad in [
            "https://example.com/",
            "https://example.com/path",
            "https://example.com?q=1",
            "https://example.com#f",
            "https://user@example.com",
            "https://Example.com",
            "https://example.com:99999",
            "https://example.com:",
            "example.com",
            "https://",
            "1http://example.com",
            "http://[::1]x",
        ] {
            assert!(Origin::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn link_refs_are_e_and_a_number_without_leading_zero() {
        for good in ["e1", "e12", "e9999999999999999"] {
            assert!(LinkRef::new(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "e",
            "e0",
            "e012",
            "#e12",
            "E12",
            "f1e2",
            "e1a",
            "e12345678901234567",
        ] {
            assert!(LinkRef::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn page_urls_are_http_or_https_without_controls_or_spaces() {
        for good in [
            "https://example.com",
            "http://example.com/a?b=c#d",
            "https://example.com/ścieżka",
        ] {
            assert!(PageUrl::new(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "https://",
            "ftp://example.com",
            "HTTPS://example.com",
            "javascript:alert(1)",
            "https://example.com/a b",
            "https://example.com/\n",
            "https://example.com/\u{7f}",
        ] {
            assert!(PageUrl::new(bad).is_err(), "{bad}");
        }
        let prefix = "https://example.com/";
        let longest = format!("{prefix}{}", "ż".repeat(MAX_PAGE_URL_CHARS - prefix.len()));
        assert!(PageUrl::new(longest.clone()).is_ok());
        assert!(PageUrl::new(format!("{longest}a")).is_err());
    }

    #[test]
    fn origins_and_wildcards_are_sites() {
        for site in [
            "https://example.com",
            "http://example.com",
            "https://sub.example.com:8443",
            "http://localhost:3000",
            "https://xn--bcher-kva.example",
            "*.example.com",
            "*.co.uk",
            "https://a-b.example",
            "http://example.com:443",
            "https://example.com:80",
        ] {
            assert!(Site::new(site).is_ok(), "{site}");
            assert!(site.starts_with('*') || Origin::new(site).is_ok(), "{site}");
        }
        assert_eq!(
            Site::new("*.example.com")
                .ok()
                .as_ref()
                .and_then(Site::wildcard_domain),
            Some("example.com")
        );
        assert_eq!(
            Site::new("https://example.com")
                .ok()
                .as_ref()
                .and_then(Site::wildcard_domain),
            None
        );
    }

    #[test]
    fn anything_else_is_not_a_site() {
        for site in [
            "",
            "*",
            "*.",
            "*.com",
            "example.com",
            "ftp://example.com",
            "https://",
            "https://Example.com",
            "https://example.com/",
            "https://example.com/path",
            "https://example.com?q=1",
            "https://example.com#top",
            "https://user@example.com",
            "https://example.com:0",
            "https://example.com:08080",
            "https://example.com:65536",
            "https://example.com:",
            "https://example.com:443",
            "http://example.com:80",
            "https://example..com",
            "https://example.com.",
            "https://-example.com",
            "https://exa_mple.com",
            "https://127.0.0.1",
            "http://192.168.1.10:8080",
            "*.10.0.0.1",
            "https://[::1]",
            "*.*.example.com",
            "https://żółw.example",
            "https://*.example.com",
        ] {
            assert!(Site::new(site).is_err(), "{site}");
        }
        assert!(Site::new(format!("https://{}.example", "a".repeat(64))).is_err());
        assert!(Site::new(format!("https://{}.example", "a".repeat(63))).is_ok());
    }

    #[test]
    fn install_and_instance_ids_follow_their_shape() {
        assert!(InstallId::new("0f8fad5b-d9cb-469f-a165-70867728950e").is_ok());
        assert!(InstallId::new("0F8FAD5B-d9cb-469f-a165-70867728950e").is_err());
        assert!(InstallId::new("0f8fad5bd9cb469fa16570867728950e").is_err());
        assert!(InstanceId::new("0123456789abcdef").is_ok());
        assert!(InstanceId::new("0123456789abcde").is_err());
    }

    #[test]
    fn extension_ids_are_32_letters_a_to_p() {
        assert!(ExtensionId::new("idfhaokoogcmdgjaippibfcflfaoafda").is_ok());
        assert!(ExtensionId::new("a".repeat(32)).is_ok());
        assert!(ExtensionId::new("p".repeat(32)).is_ok());
        assert!(ExtensionId::new("a".repeat(31)).is_err());
        assert!(ExtensionId::new("a".repeat(33)).is_err());
        assert!(ExtensionId::new("q".repeat(32)).is_err());
        assert!(ExtensionId::new("A".repeat(32)).is_err());
        assert!(ExtensionId::new("").is_err());
    }

    #[test]
    fn a_jpeg_image_is_base64url_of_bytes_that_start_like_a_jpeg() {
        assert!(JpegImage::new("_9j_").is_ok());
        assert!(JpegImage::new("_9j_4AAQ").is_ok());
        assert!(JpegImage::new("").is_err());
        assert!(JpegImage::new("_9j_4AAQ==").is_err());
        assert!(JpegImage::new("/9j/4AAQ").is_err());
        assert!(JpegImage::new("iVBORw0KGgo").is_err());
        assert!(JpegImage::new("_9j").is_err());
        assert!(JpegImage::new("_9j_4A.Q").is_err());
    }
}
