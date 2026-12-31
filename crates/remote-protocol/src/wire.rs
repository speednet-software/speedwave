use std::net::IpAddr;

use speedwave_secure_channel::checked_string;

use crate::consts::MAX_DEVICE_NAME_CHARS;

const MAX_MODEL_ID_BYTES: usize = 128;
const MAX_EFFORT_BYTES: usize = 16;
const MAX_CURSOR_BYTES: usize = 128;
const MAX_PROJECT_NAME_BYTES: usize = 63;

const FORMAT_CHAR_RANGES: &[(char, char)] = &[
    ('\u{ad}', '\u{ad}'),
    ('\u{600}', '\u{605}'),
    ('\u{61c}', '\u{61c}'),
    ('\u{6dd}', '\u{6dd}'),
    ('\u{70f}', '\u{70f}'),
    ('\u{890}', '\u{891}'),
    ('\u{8e2}', '\u{8e2}'),
    ('\u{180e}', '\u{180e}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{202a}', '\u{202e}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{fff9}', '\u{fffb}'),
    ('\u{110bd}', '\u{110bd}'),
    ('\u{110cd}', '\u{110cd}'),
    ('\u{13430}', '\u{1343f}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0001}', '\u{e0001}'),
    ('\u{e0020}', '\u{e007f}'),
];

checked_string!(
    /// Frame id.
    FrameId,
    "frame id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Tool use id.
    ToolUseId,
    "tool use id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Message id.
    MessageId,
    "message id",
    "^[A-Za-z0-9_-]{1,64}$",
    is_ref
);

checked_string!(
    /// Tab id.
    TabId,
    "tab id",
    "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    is_uuid
);

checked_string!(
    /// Install id of a device.
    InstallId,
    "install id",
    "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    is_uuid
);

checked_string!(
    /// Project name.
    ProjectName,
    "project name",
    "^[a-z0-9][a-z0-9_.-]{0,62}$",
    is_project_name
);

checked_string!(
    /// Opaque history cursor.
    HistoryCursor,
    "history cursor",
    "^[A-Za-z0-9_-]{1,128}$",
    is_cursor
);

checked_string!(
    /// Model id.
    ModelId,
    "model id",
    "^[!-~]{1,128}$",
    is_model_id
);

checked_string!(
    /// Effort level.
    EffortLevel,
    "effort level",
    "^[a-z]{1,16}$",
    is_effort_level
);

checked_string!(
    /// Name of a device.
    DeviceName,
    "device name",
    device_name_pattern(),
    max MAX_DEVICE_NAME_CHARS,
    is_device_name
);

checked_string!(
    /// Address of a host, an IPv4 or IPv6 literal without a zone.
    HostAddr,
    "host address",
    "^[0-9A-Fa-f:.]{2,45}$",
    is_host_addr
);

fn is_ref(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(is_url_safe)
}

fn is_cursor(value: &str) -> bool {
    (1..=MAX_CURSOR_BYTES).contains(&value.len()) && value.bytes().all(is_url_safe)
}

fn is_url_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(group, len)| {
            group.len() == len
                && group
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn is_project_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    first_ok
        && value.len() <= MAX_PROJECT_NAME_BYTES
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}

fn is_model_id(value: &str) -> bool {
    (1..=MAX_MODEL_ID_BYTES).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic())
}

fn is_effort_level(value: &str) -> bool {
    (1..=MAX_EFFORT_BYTES).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_lowercase())
}

fn is_device_name(value: &str) -> bool {
    let chars = value.chars().count();
    (1..=MAX_DEVICE_NAME_CHARS).contains(&chars)
        && !value.chars().any(|c| c.is_control() || is_format_char(c))
}

fn is_format_char(c: char) -> bool {
    FORMAT_CHAR_RANGES
        .iter()
        .any(|&(start, end)| (start..=end).contains(&c))
}

fn device_name_pattern() -> String {
    let mut class = String::from("\\u0000-\\u001f\\u007f-\\u009f");
    for &(start, end) in FORMAT_CHAR_RANGES
        .iter()
        .filter(|(_, end)| *end <= '\u{ffff}')
    {
        class.push_str(&format!("\\u{:04x}", start as u32));
        if start != end {
            class.push_str(&format!("-\\u{:04x}", end as u32));
        }
    }
    format!("^[^{class}]+$")
}

fn is_host_addr(value: &str) -> bool {
    value.parse::<IpAddr>().is_ok()
}

pub(crate) fn is_object_text(text: &[u8]) -> bool {
    text.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'{')
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11";

    #[test]
    fn refs_accept_the_charset_and_length() {
        assert!(FrameId::new("a1_-Z").is_ok());
        assert!(FrameId::new("x".repeat(64)).is_ok());
        assert!(FrameId::new("").is_err());
        assert!(FrameId::new("x".repeat(65)).is_err());
        assert!(FrameId::new("a.b").is_err());
        assert!(FrameId::new("a b").is_err());
        assert!(FrameId::new("ą").is_err());
        assert!(ToolUseId::new("toolu_01").is_ok());
        assert!(ToolUseId::new("x".repeat(65)).is_err());
        assert!(MessageId::new("m41").is_ok());
        assert!(MessageId::new("").is_err());
        assert!(MessageId::new("m/41").is_err());
    }

    #[test]
    fn tab_and_install_ids_are_lowercase_uuids() {
        assert!(TabId::new(UUID).is_ok());
        assert!(InstallId::new("6f9619ff-8b86-4d01-b42d-00c04fc964ff").is_ok());
        for bad in [
            "",
            "0B6F3C2E-7A41-4C1E-9F0A-2D8E5B7C9A11",
            "0b6f3c2e7a414c1e9f0a2d8e5b7c9a11",
            "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a1",
            "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a111",
            "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a1g",
            "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11-",
            "{0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11}",
        ] {
            assert!(TabId::new(bad).is_err(), "{bad}");
            assert!(InstallId::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn project_names_start_with_a_letter_or_digit_and_stop_at_63_bytes() {
        for good in ["speedwave", "a", "0x", "my_project.v2-final"] {
            assert!(ProjectName::new(good).is_ok(), "{good}");
        }
        assert!(ProjectName::new("a".repeat(63)).is_ok());
        assert!(ProjectName::new("a".repeat(64)).is_err());
        for bad in ["", "_a", ".a", "-a", "A", "a b", "a/b", "ą", "a:b"] {
            assert!(ProjectName::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn history_cursors_are_opaque_url_safe_text() {
        assert!(HistoryCursor::new("cD00MQ").is_ok());
        assert!(HistoryCursor::new("x".repeat(128)).is_ok());
        assert!(HistoryCursor::new("x".repeat(129)).is_err());
        assert!(HistoryCursor::new("").is_err());
        assert!(HistoryCursor::new("cD00MQ==").is_err());
    }

    #[test]
    fn model_ids_are_printable_ascii_without_spaces() {
        assert!(ModelId::new("claude-opus-4-1").is_ok());
        assert!(ModelId::new("vendor/model:1.5[1m]").is_ok());
        assert!(ModelId::new("x".repeat(128)).is_ok());
        assert!(ModelId::new("x".repeat(129)).is_err());
        for bad in ["", "a b", "a\tb", "a\nb", "modèl", "a\u{7f}"] {
            assert!(ModelId::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn effort_levels_are_short_lowercase_words() {
        assert!(EffortLevel::new("medium").is_ok());
        assert!(EffortLevel::new("x".repeat(16)).is_ok());
        assert!(EffortLevel::new("x".repeat(17)).is_err());
        for bad in ["", "High", "x1", "a-b", "a b"] {
            assert!(EffortLevel::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn device_names_count_characters_and_refuse_controls() {
        assert!(DeviceName::new("Pixel 9").is_ok());
        assert!(DeviceName::new("Telefon Żółwia 🐢").is_ok());
        assert!(DeviceName::new("a".repeat(MAX_DEVICE_NAME_CHARS)).is_ok());
        assert!(DeviceName::new("a".repeat(MAX_DEVICE_NAME_CHARS + 1)).is_err());
        assert!(DeviceName::new("ż".repeat(MAX_DEVICE_NAME_CHARS)).is_ok());
        assert!(DeviceName::new("ż".repeat(MAX_DEVICE_NAME_CHARS + 1)).is_err());
        for bad in ["", "a\nb", "a\tb", "a\0b", "a\u{7f}b", "a\u{85}b"] {
            assert!(DeviceName::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn device_names_refuse_unicode_format_characters() {
        for bad in [
            "Pixel\u{202e}9",
            "\u{202a}Pixel",
            "Pixel\u{202c}",
            "Pixel\u{2066}9",
            "Pixel\u{2069}",
            "Pi\u{200b}xel",
            "Pi\u{200c}xel",
            "Pi\u{200d}xel",
            "Pi\u{2060}xel",
            "\u{feff}Pixel",
            "Pi\u{ad}xel",
            "Pixel\u{e0001}",
            "Pixel\u{e0041}",
        ] {
            assert!(DeviceName::new(bad).is_err(), "{bad:?}");
            assert!(
                serde_json::from_value::<DeviceName>(serde_json::Value::String(bad.into()))
                    .is_err(),
                "{bad:?}"
            );
        }
        assert!(DeviceName::new("Telefon \u{2065}").is_ok());
    }

    #[test]
    fn the_schema_pattern_of_a_device_name_excludes_controls_and_the_bmp_format_characters() {
        let schema = schemars::schema_for!(DeviceName);
        let pattern = schema
            .get("pattern")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("pattern"));
        assert_eq!(pattern, device_name_pattern());
        assert!(pattern.starts_with("^[^\\u0000-\\u001f\\u007f-\\u009f"));
        assert!(pattern.ends_with("]+$"));
        for &(start, end) in FORMAT_CHAR_RANGES {
            let item = if start == end {
                format!("\\u{:04x}", start as u32)
            } else {
                format!("\\u{:04x}-\\u{:04x}", start as u32, end as u32)
            };
            assert_eq!(
                pattern.contains(&item),
                end <= '\u{ffff}',
                "{start:?}-{end:?}"
            );
        }
        assert!(!pattern.contains("\\u{"));
        assert!(!pattern.contains("\\u0000-\\u001f\\u007f-\\u009f]"));
    }

    #[test]
    fn every_listed_format_character_range_is_refused_and_its_neighbours_are_not() {
        assert_eq!(FORMAT_CHAR_RANGES.len(), 21);
        let mut previous_end = None;
        for &(start, end) in FORMAT_CHAR_RANGES {
            assert!(start <= end);
            assert!(previous_end.is_none_or(|p| p < start));
            previous_end = Some(end);
            for c in start..=end {
                assert!(!is_device_name(&format!("a{c}b")), "U+{:04X}", c as u32);
            }
            let before = char::from_u32(start as u32 - 1).unwrap_or_else(|| panic!("char"));
            let after = char::from_u32(end as u32 + 1).unwrap_or_else(|| panic!("char"));
            let in_table = |c: char| {
                FORMAT_CHAR_RANGES
                    .iter()
                    .any(|&(s, e)| (s..=e).contains(&c))
            };
            for neighbour in [before, after] {
                if !in_table(neighbour) && !neighbour.is_control() {
                    assert!(
                        is_device_name(&format!("a{neighbour}b")),
                        "U+{:04X}",
                        neighbour as u32
                    );
                }
            }
        }
    }

    #[test]
    fn host_addresses_are_ip_literals_without_a_zone() {
        for good in [
            "192.168.1.20",
            "10.0.0.1",
            "fd00::20",
            "::1",
            "2001:db8::ff00:42:8329",
            "::ffff:192.0.2.1",
        ] {
            assert!(HostAddr::new(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "fe80::1%en0",
            "fe80::1%1",
            "example.com",
            "localhost",
            "192.168.1",
            "192.168.1.256",
            "192.168.1.20:80",
            "[::1]",
            " 192.168.1.20",
            "192.168.1.20 ",
            "0192.168.1.20",
        ] {
            assert!(HostAddr::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_text_that_starts_with_an_opening_brace_is_an_object() {
        for good in ["{}", " \n\t\r{\"a\":1}", "{"] {
            assert!(is_object_text(good.as_bytes()), "{good:?}");
        }
        for bad in ["", " ", "[]", " [{}]", "null", "1", "\"{\"", "x{"] {
            assert!(!is_object_text(bad.as_bytes()), "{bad:?}");
        }
    }

    #[test]
    fn checked_strings_serialize_as_plain_strings_and_check_on_parse() {
        let id = FrameId::new("c1").unwrap_or_else(|_| panic!("valid"));
        assert_eq!(serde_json::to_string(&id).unwrap_or_default(), "\"c1\"");
        assert!(serde_json::from_str::<FrameId>("\"c1\"").is_ok());
        assert!(serde_json::from_str::<FrameId>("\"a b\"").is_err());
        assert!(serde_json::from_str::<FrameId>("1").is_err());
        assert_eq!(
            FrameId::new("a b").err().map(|e| e.kind()),
            Some("frame id")
        );
    }
}
