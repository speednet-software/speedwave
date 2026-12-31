use std::borrow::Cow;
use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// An invalid wire value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidValue {
    kind: &'static str,
}

impl InvalidValue {
    #[doc(hidden)]
    pub fn new(kind: &'static str) -> Self {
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
            .and_then(|bytes| <[u8; N]>::try_from(bytes.as_slice()).ok())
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

/// Secret of a pairing code, zeroized on drop; a clone is zeroized too.
#[derive(Clone)]
pub struct PairSecret(Zeroizing<[u8; 32]>);

impl PairSecret {
    /// Wraps raw bytes.
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Decodes base64url.
    pub fn from_text(text: &str) -> Result<Self, InvalidValue> {
        let decoded = b64_decode(text);
        let mut bytes = Zeroizing::new([0u8; 32]);
        match decoded.as_deref().map(Vec::as_slice) {
            Some(raw) if raw.len() == 32 => {
                bytes.copy_from_slice(raw);
                Ok(Self::from_zeroizing(bytes))
            }
            _ => Err(InvalidValue::new("base64url value")),
        }
    }

    /// The raw bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The base64url text without padding.
    pub fn to_text(&self) -> Zeroizing<String> {
        Zeroizing::new(b64_encode(self.0.as_slice()))
    }

    fn from_zeroizing(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self(bytes)
    }
}

impl Zeroize for PairSecret {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for PairSecret {}

impl PartialEq for PairSecret {
    fn eq(&self, other: &Self) -> bool {
        self.0.ct_eq(&*other.0).into()
    }
}

impl Eq for PairSecret {}

impl fmt::Debug for PairSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairSecret(..)")
    }
}

impl Serialize for PairSecret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_text())
    }
}

impl<'de> Deserialize<'de> for PairSecret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Zeroizing::new(String::deserialize(deserializer)?);
        Self::from_text(&text).map_err(D::Error::custom)
    }
}

impl JsonSchema for PairSecret {
    fn schema_name() -> Cow<'static, str> {
        Bytes::<32>::schema_name()
    }

    fn schema_id() -> Cow<'static, str> {
        Bytes::<32>::schema_id()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Bytes::<32>::json_schema(generator)
    }
}

/// Pairing id.
pub type PairingId = Bytes<16>;
/// Nonce.
pub type Nonce = Bytes<32>;
/// P-256 public key.
pub type PublicKey = Bytes<65>;
/// SHA-256 or HMAC value.
pub type Digest = Bytes<32>;

/// Appends a 4-byte big-endian length and the bytes.
pub fn push_lp(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Reads a required key whose value may be `null`.
pub fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Reads a key that is present with a value.
pub fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Closed list of wire spellings.
#[macro_export]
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

/// String type checked by a function.
#[macro_export]
macro_rules! checked_string {
    ($(#[$meta:meta])* $name:ident, $kind:literal, $pattern:expr, max $max:ident, $check:path) => {
        $crate::checked_string!(@schema $(#[$meta])* $name, $kind, { "type": "string", "pattern": $pattern, "maxLength": $max }, $check);
    };
    ($(#[$meta:meta])* $name:ident, $kind:literal, $pattern:expr, $check:path) => {
        $crate::checked_string!(@schema $(#[$meta])* $name, $kind, { "type": "string", "pattern": $pattern }, $check);
    };
    (@schema $(#[$meta:meta])* $name:ident, $kind:literal, $schema:tt, $check:path) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Checks the value.
            pub fn new(value: impl Into<String>) -> Result<Self, $crate::InvalidValue> {
                let value = value.into();
                if $check(&value) {
                    Ok(Self(value))
                } else {
                    Err($crate::InvalidValue::new($kind))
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

fn b64_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn b64_decode(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::with_capacity(base64::decoded_len_estimate(text.len())));
    URL_SAFE_NO_PAD.decode_vec(text, &mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp_is_a_big_endian_length_then_the_bytes() {
        let mut out = Vec::new();
        push_lp(&mut out, b"ab");
        push_lp(&mut out, b"");
        assert_eq!(out, [0, 0, 0, 2, b'a', b'b', 0, 0, 0, 0]);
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

    #[test]
    fn bytes_serialize_as_base64url_and_name_their_schema_by_length() {
        let value = Bytes::<4>::new([1, 2, 3, 4]);
        assert_eq!(
            serde_json::to_string(&value).unwrap_or_default(),
            "\"AQIDBA\""
        );
        assert_eq!(
            serde_json::from_str::<Bytes<4>>("\"AQIDBA\"").ok(),
            Some(value)
        );
        assert!(serde_json::from_str::<Bytes<4>>("\"AQIDBA==\"").is_err());
        assert!(serde_json::from_str::<Bytes<4>>("5").is_err());
        assert_eq!(Bytes::<16>::schema_name(), "Base64Url16");
        let mut generator = SchemaGenerator::default();
        assert_eq!(
            Bytes::<16>::json_schema(&mut generator).to_value(),
            serde_json::json!({ "type": "string", "pattern": "^[A-Za-z0-9_-]{22}$" })
        );
    }

    fn assert_zeroize_on_drop<T: zeroize::ZeroizeOnDrop>() {}

    #[test]
    fn a_pair_secret_reads_and_writes_the_text_of_a_32_byte_value() {
        let text = Bytes::<32>::new([7u8; 32]).to_text();
        let secret = PairSecret::from_text(&text).unwrap_or_else(|_| panic!("valid"));
        assert_eq!(*secret.as_bytes(), [7u8; 32]);
        assert_eq!(*secret.to_text(), text);
        let adopted = PairSecret::from_zeroizing(Zeroizing::new([7u8; 32]));
        assert_eq!(adopted, secret);
        assert_eq!(
            serde_json::to_string(&secret).unwrap_or_default(),
            format!("\"{text}\"")
        );
        let read: PairSecret =
            serde_json::from_str(&format!("\"{text}\"")).unwrap_or_else(|_| panic!("parses"));
        assert_eq!(read, secret);
        for bad in ["", "AQID", &format!("{text}="), &"A".repeat(44)] {
            assert!(PairSecret::from_text(bad).is_err(), "{bad}");
            assert!(serde_json::from_str::<PairSecret>(&format!("\"{bad}\"")).is_err());
        }
        assert!(serde_json::from_str::<PairSecret>("5").is_err());
    }

    #[test]
    fn decoding_a_pair_secret_text_never_grows_its_buffer() {
        let text = Bytes::<32>::new([7u8; 32]).to_text();
        let decoded = b64_decode(&text).unwrap_or_else(|| panic!("valid"));
        assert_eq!(decoded.capacity(), base64::decoded_len_estimate(text.len()));
        assert_eq!(decoded.len(), 32);
    }

    #[test]
    fn a_pair_secret_compares_by_value_and_does_not_print_its_bytes() {
        let secret = PairSecret::new([0xabu8; 32]);
        assert_eq!(secret, secret.clone());
        assert_ne!(secret, PairSecret::new([0xacu8; 32]));
        let printed = format!("{secret:?}");
        assert_eq!(printed, "PairSecret(..)");
        assert!(!printed.contains(secret.to_text().as_str()));
        assert!(!printed.contains("171"));
    }

    #[test]
    fn a_pair_secret_and_its_clones_are_zeroized() {
        assert_zeroize_on_drop::<PairSecret>();
        let mut secret = PairSecret::new([9u8; 32]);
        let mut copy = secret.clone();
        zeroize::Zeroize::zeroize(&mut secret);
        assert_eq!(*secret.as_bytes(), [0u8; 32]);
        assert_eq!(*copy.as_bytes(), [9u8; 32]);
        zeroize::Zeroize::zeroize(&mut copy);
        assert_eq!(*copy.as_bytes(), [0u8; 32]);
    }

    #[test]
    fn a_pair_secret_has_the_schema_of_a_32_byte_value() {
        assert_eq!(PairSecret::schema_name(), Bytes::<32>::schema_name());
        assert_eq!(PairSecret::schema_id(), Bytes::<32>::schema_id());
        let mut generator = SchemaGenerator::default();
        assert_eq!(
            PairSecret::json_schema(&mut generator),
            Bytes::<32>::json_schema(&mut generator)
        );
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        #[serde(deserialize_with = "nullable")]
        nullable: Option<u8>,
        #[serde(default, deserialize_with = "present")]
        present: Option<u8>,
    }

    #[test]
    fn nullable_requires_the_key_and_present_rejects_null() {
        let both: Fields = serde_json::from_str(r#"{"nullable":null,"present":2}"#)
            .unwrap_or_else(|_| panic!("parses"));
        assert_eq!((both.nullable, both.present), (None, Some(2)));
        assert!(serde_json::from_str::<Fields>(r#"{"present":2}"#).is_err());
        assert!(serde_json::from_str::<Fields>(r#"{"nullable":1,"present":null}"#).is_err());
    }
}
