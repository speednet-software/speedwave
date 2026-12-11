use std::borrow::Cow;
use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// An invalid wire value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidValue {
    kind: &'static str,
}

impl InvalidValue {
    pub(crate) fn new(kind: &'static str) -> Self {
        Self { kind }
    }

    /// Name of the wire type whose rule failed.
    pub fn kind(&self) -> &'static str {
        self.kind
    }
}

impl fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}", self.kind)
    }
}

impl std::error::Error for InvalidValue {}

pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn b64_decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $wire:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $(#[doc = $wire] $variant,)+
        }

        impl $name {
            /// Every value.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The spelling on the wire.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }

            /// Reads the spelling on the wire.
            pub fn from_wire(text: &str) -> Option<Self> {
                match text {
                    $($wire => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = <String as serde::Deserialize>::deserialize(deserializer)?;
                Self::from_wire(&text).ok_or_else(|| {
                    <D::Error as serde::de::Error>::unknown_variant(&text, &[$($wire),+])
                })
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({ "type": "string", "enum": [$($wire),+] })
            }
        }
    };
}

pub(crate) use wire_enum;

const MAX_ORIGIN_BYTES: usize = 300;
const JPEG_MAGIC: [u8; 3] = [0xFF, 0xD8, 0xFF];

macro_rules! checked_string {
    ($(#[$meta:meta])* $name:ident, $kind:literal, $pattern:literal, max $max:ident, $check:path) => {
        checked_string!(@schema $(#[$meta])* $name, $kind, { "type": "string", "pattern": $pattern, "maxLength": $max }, $check);
    };
    ($(#[$meta:meta])* $name:ident, $kind:literal, $pattern:literal, $check:path) => {
        checked_string!(@schema $(#[$meta])* $name, $kind, { "type": "string", "pattern": $pattern }, $check);
    };
    (@schema $(#[$meta:meta])* $name:ident, $kind:literal, $schema:tt, $check:path) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Checks the value.
            pub fn new(value: impl Into<String>) -> Result<Self, $crate::wire::InvalidValue> {
                let value = value.into();
                if $check(&value) {
                    Ok(Self(value))
                } else {
                    Err($crate::wire::InvalidValue::new($kind))
                }
            }

            /// The value as text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = <String as serde::Deserialize>::deserialize(deserializer)?;
                Self::new(value).map_err(<D::Error as serde::de::Error>::custom)
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!($schema)
            }
        }
    };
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
    /// Origin.
    Origin,
    "origin",
    "^[a-z][a-z0-9+.-]*://([a-z0-9._-]+|\\[[0-9a-f:]+\\])(:[0-9]{1,5})?$",
    max MAX_ORIGIN_BYTES,
    is_origin
);

checked_string!(
    /// JPEG image as base64url.
    JpegImage,
    "jpeg image",
    "^_9j_[A-Za-z0-9_-]*$",
    is_jpeg
);

/// Fixed-length binary value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Bytes<const N: usize>([u8; N]);

impl<const N: usize> Bytes<N> {
    /// Wraps raw bytes.
    pub fn new(bytes: [u8; N]) -> Self {
        Self(bytes)
    }

    /// Decodes base64url.
    pub fn from_text(text: &str) -> Result<Self, InvalidValue> {
        b64_decode(text)
            .and_then(|bytes| <[u8; N]>::try_from(bytes).ok())
            .map(Self)
            .ok_or(InvalidValue::new("base64url value"))
    }

    /// The raw bytes.
    pub fn as_bytes(&self) -> &[u8; N] {
        &self.0
    }

    /// The base64url text without padding.
    pub fn to_text(&self) -> String {
        b64_encode(&self.0)
    }
}

impl<const N: usize> Serialize for Bytes<N> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_text())
    }
}

impl<'de, const N: usize> Deserialize<'de> for Bytes<N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_text(&text).map_err(D::Error::custom)
    }
}

impl<const N: usize> JsonSchema for Bytes<N> {
    fn schema_name() -> Cow<'static, str> {
        format!("Base64Url{N}").into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let pattern = format!("^[A-Za-z0-9_-]{{{}}}$", (4 * N).div_ceil(3));
        json_schema!({ "type": "string", "pattern": pattern })
    }
}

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

    #[test]
    fn bytes_reject_padding_wrong_length_and_other_alphabets() {
        let value = Bytes::<4>::new([1, 2, 3, 4]);
        assert_eq!(value.to_text(), "AQIDBA");
        assert_eq!(Bytes::<4>::from_text("AQIDBA"), Ok(value));
        assert!(Bytes::<4>::from_text("AQIDBA==").is_err());
        assert!(Bytes::<4>::from_text("AQID").is_err());
        assert!(Bytes::<2>::from_text("+/8").is_err());
        assert!(Bytes::<2>::from_text("-_8").is_ok());
    }
}
