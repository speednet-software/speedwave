use std::fmt;
use std::io;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use speedwave_secure_channel::{nullable, PairSecret, PairingId, PublicKey};
use zeroize::Zeroizing;

use crate::codes::{PairMethod, QrKind};
use crate::consts::MAX_QR_ADDRS;
use crate::wire::{is_object_text, HostAddr};

/// Reason a QR text is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrError {
    /// Not one strict JSON object of the payload.
    Malformed,
    /// A `pair` code lacks `method`, `pairing_id`, `pair_secret` or `desktop_pub`.
    PairFieldMissing,
    /// A `locate` code carries `method`, `pairing_id`, `pair_secret` or `desktop_pub`.
    LocateFieldPresent,
    /// No address or more than the limit.
    AddrCount,
    /// Port 0.
    PortZero,
}

impl fmt::Display for QrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed QR code",
            Self::PairFieldMissing => "pair QR code without its secret fields",
            Self::LocateFieldPresent => "locate QR code with secret fields",
            Self::AddrCount => "QR code needs 1 to 8 addresses",
            Self::PortZero => "QR code port is 0",
        })
    }
}

impl std::error::Error for QrError {}

/// Content of the QR code Desktop shows.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QrPayload {
    /// Protocol version Desktop shows.
    pub v: u32,
    /// Kind of the code.
    pub kind: QrKind,
    /// Pairing method, only for `pair`.
    #[serde(deserialize_with = "nullable")]
    pub method: Option<PairMethod>,
    /// Pairing id, only for `pair`.
    #[serde(deserialize_with = "nullable")]
    pub pairing_id: Option<PairingId>,
    /// Pairing secret, only for `pair`.
    #[serde(deserialize_with = "nullable")]
    pub pair_secret: Option<PairSecret>,
    /// Desktop public key, only for `pair`.
    #[serde(deserialize_with = "nullable")]
    pub desktop_pub: Option<PublicKey>,
    /// Addresses of the computer.
    #[schemars(length(min = 1, max = MAX_QR_ADDRS))]
    pub addrs: Vec<HostAddr>,
    /// Port of the server.
    #[schemars(range(min = 1))]
    pub port: u16,
    /// Name of the computer.
    pub name: String,
}

impl fmt::Debug for QrPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QrPayload")
            .field("v", &self.v)
            .field("kind", &self.kind)
            .field("method", &self.method)
            .field("pairing_id", &self.pairing_id)
            .field("pair_secret", &self.pair_secret.as_ref().map(|_| ".."))
            .field("desktop_pub", &self.desktop_pub)
            .field("addrs", &self.addrs)
            .field("port", &self.port)
            .field("name", &self.name)
            .finish()
    }
}

impl QrPayload {
    /// Reads and checks the text of a code.
    pub fn parse(text: &str) -> Result<Self, QrError> {
        if !is_object_text(text.as_bytes()) {
            return Err(QrError::Malformed);
        }
        let payload: Self = serde_json::from_str(text).map_err(|_| QrError::Malformed)?;
        payload.check().map(|()| payload)
    }

    /// The text to put in the code.
    pub fn to_text(&self) -> Zeroizing<String> {
        let mut counter = ByteCounter(0);
        serde_json::to_writer(&mut counter, self)
            .ok()
            .and_then(|()| {
                let mut buffer = Zeroizing::new(Vec::with_capacity(counter.0));
                serde_json::to_writer(&mut *buffer, self)
                    .ok()
                    .map(|()| buffer)
            })
            .and_then(|mut buffer| {
                debug_assert_eq!(buffer.len(), counter.0);
                String::from_utf8(std::mem::take(&mut *buffer))
                    .map_err(|error| drop(Zeroizing::new(error.into_bytes())))
                    .ok()
            })
            .map(Zeroizing::new)
            .unwrap_or_else(|| Zeroizing::new(String::new()))
    }

    fn check(&self) -> Result<(), QrError> {
        let secrets = [
            self.method.is_some(),
            self.pairing_id.is_some(),
            self.pair_secret.is_some(),
            self.desktop_pub.is_some(),
        ];
        if !(1..=MAX_QR_ADDRS).contains(&self.addrs.len()) {
            Err(QrError::AddrCount)
        } else if self.port == 0 {
            Err(QrError::PortZero)
        } else if self.kind == QrKind::Pair && secrets.contains(&false) {
            Err(QrError::PairFieldMissing)
        } else if self.kind == QrKind::Locate && secrets.contains(&true) {
            Err(QrError::LocateFieldPresent)
        } else {
            Ok(())
        }
    }
}

struct ByteCounter(usize);

impl io::Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use serde_json::Value;

    const PAIR: &str = r#"{"v":1,"kind":"pair","method":"qr","pairing_id":"WlpaWlpaWlpaWlpaWlpaWg","pair_secret":"gYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6A","desktop_pub":"BB8UAUa_sbJR-E9N2-DUzc_Xev2YSpUg41eUAh-DErue7JlaCLH6dwTfPcwLUKlmUmP7dxH5X5-KRJxQluR8iSs","addrs":["192.168.1.20"],"port":49213,"name":"MacBook Kamila"}"#;
    const LOCATE: &str = r#"{"v":1,"kind":"locate","method":null,"pairing_id":null,"pair_secret":null,"desktop_pub":null,"addrs":["192.168.1.20","fd00::20"],"port":49213,"name":"MacBook Kamila"}"#;

    fn edited(text: &str, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) -> String {
        let mut value: Value = serde_json::from_str(text).unwrap();
        edit(value.as_object_mut().unwrap());
        value.to_string()
    }

    #[test]
    fn the_two_examples_parse_and_reserialize_byte_identically() {
        let pair = QrPayload::parse(PAIR).unwrap();
        assert_eq!(pair.kind, QrKind::Pair);
        assert_eq!(pair.method, Some(PairMethod::Qr));
        assert_eq!(pair.port, 49213);
        assert_eq!(pair.addrs.len(), 1);
        assert_eq!(pair.to_text().as_str(), PAIR);
        let locate = QrPayload::parse(LOCATE).unwrap();
        assert_eq!(locate.kind, QrKind::Locate);
        assert_eq!(locate.pairing_id, None);
        assert_eq!(locate.addrs.len(), 2);
        assert_eq!(locate.to_text().as_str(), LOCATE);
    }

    #[test]
    fn the_text_buffer_holds_exactly_the_text() {
        for text in [PAIR, LOCATE] {
            let produced = QrPayload::parse(text).unwrap().to_text();
            assert_eq!(produced.as_str(), text);
            assert_eq!(produced.capacity(), produced.len());
        }
    }

    #[test]
    fn debug_output_does_not_contain_the_pair_secret() {
        let payload = QrPayload::parse(PAIR).unwrap();
        let printed = format!("{payload:?}");
        let secret = "gYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6A";
        assert!(!printed.contains(secret));
        assert!(!printed.contains("129, 130"));
        assert!(printed.contains("pair_secret: Some(\"..\")"));
        let locate = format!("{:?}", QrPayload::parse(LOCATE).unwrap());
        assert!(locate.contains("pair_secret: None"));
    }

    #[test]
    fn a_payload_survives_to_text_and_parse() {
        for text in [PAIR, LOCATE] {
            let payload = QrPayload::parse(text).unwrap();
            assert_eq!(QrPayload::parse(&payload.to_text()), Ok(payload));
        }
    }

    #[test]
    fn white_space_around_the_object_is_read_and_dropped_on_write() {
        let spaced = format!("  \n{}\n", PAIR.replace(',', ", "));
        let payload = QrPayload::parse(&spaced).unwrap();
        assert_eq!(payload.to_text().as_str(), PAIR);
    }

    #[test]
    fn a_pair_code_needs_every_secret_field() {
        for key in ["method", "pairing_id", "pair_secret", "desktop_pub"] {
            let text = edited(PAIR, |map| {
                map.insert(key.to_string(), Value::Null);
            });
            assert_eq!(
                QrPayload::parse(&text),
                Err(QrError::PairFieldMissing),
                "{key}"
            );
        }
    }

    #[test]
    fn a_locate_code_carries_none_of_the_secret_fields() {
        let values = [
            ("method", "qr"),
            ("pairing_id", "WlpaWlpaWlpaWlpaWlpaWg"),
            ("pair_secret", "gYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6A"),
            ("desktop_pub", "BB8UAUa_sbJR-E9N2-DUzc_Xev2YSpUg41eUAh-DErue7JlaCLH6dwTfPcwLUKlmUmP7dxH5X5-KRJxQluR8iSs"),
        ];
        for (key, value) in values {
            let text = edited(LOCATE, |map| {
                map.insert(key.to_string(), Value::String(value.to_string()));
            });
            assert_eq!(
                QrPayload::parse(&text),
                Err(QrError::LocateFieldPresent),
                "{key}"
            );
        }
    }

    #[test]
    fn one_to_eight_addresses_are_accepted() {
        for count in [1, 2, MAX_QR_ADDRS] {
            let addrs: Vec<String> = (1..=count).map(|i| format!("10.0.0.{i}")).collect();
            let text = edited(LOCATE, |map| {
                map.insert("addrs".to_string(), serde_json::json!(addrs));
            });
            assert!(QrPayload::parse(&text).is_ok(), "{count}");
        }
    }

    #[test]
    fn no_address_or_more_than_eight_is_refused() {
        for count in [0, MAX_QR_ADDRS + 1, 20] {
            let addrs: Vec<String> = (1..=count).map(|i| format!("10.0.0.{i}")).collect();
            let text = edited(LOCATE, |map| {
                map.insert("addrs".to_string(), serde_json::json!(addrs));
            });
            assert_eq!(QrPayload::parse(&text), Err(QrError::AddrCount), "{count}");
        }
    }

    #[test]
    fn a_host_name_or_a_zone_in_an_address_is_refused() {
        for bad in [
            "fe80::1%en0",
            "example.com",
            "localhost",
            "192.168.1.20:49213",
            "[fd00::20]",
            "",
        ] {
            let text = edited(LOCATE, |map| {
                map.insert("addrs".to_string(), serde_json::json!([bad]));
            });
            assert_eq!(QrPayload::parse(&text), Err(QrError::Malformed), "{bad}");
        }
    }

    #[test]
    fn port_zero_is_refused_and_the_range_ends_at_65535() {
        let port = |value: u32| {
            edited(PAIR, |map| {
                map.insert("port".to_string(), serde_json::json!(value));
            })
        };
        assert_eq!(QrPayload::parse(&port(0)), Err(QrError::PortZero));
        assert!(QrPayload::parse(&port(1)).is_ok());
        assert!(QrPayload::parse(&port(65535)).is_ok());
        assert_eq!(QrPayload::parse(&port(65536)), Err(QrError::Malformed));
        let negative = PAIR.replace("49213", "-1");
        assert_eq!(QrPayload::parse(&negative), Err(QrError::Malformed));
    }

    #[test]
    fn an_unknown_missing_or_repeated_key_is_refused() {
        for text in [PAIR, LOCATE] {
            let extra = edited(text, |map| {
                map.insert("zz".to_string(), Value::Null);
            });
            assert_eq!(QrPayload::parse(&extra), Err(QrError::Malformed));
            for key in [
                "v",
                "kind",
                "method",
                "pairing_id",
                "pair_secret",
                "desktop_pub",
                "addrs",
                "port",
                "name",
            ] {
                let without = edited(text, |map| {
                    map.remove(key);
                });
                assert_eq!(QrPayload::parse(&without), Err(QrError::Malformed), "{key}");
            }
            let repeated = text.replacen('{', "{\"v\":1,", 1);
            assert_eq!(QrPayload::parse(&repeated), Err(QrError::Malformed));
        }
    }

    #[test]
    fn text_that_is_not_the_object_is_refused() {
        for text in [
            "",
            "null",
            "[]",
            "1",
            "\"pair\"",
            "{",
            &format!("{PAIR}{PAIR}"),
            &format!("{PAIR} x"),
        ] {
            assert_eq!(QrPayload::parse(text), Err(QrError::Malformed), "{text}");
        }
        let unknown_kind = PAIR.replace("\"kind\":\"pair\"", "\"kind\":\"scan\"");
        assert_eq!(QrPayload::parse(&unknown_kind), Err(QrError::Malformed));
        let unknown_method = PAIR.replace("\"method\":\"qr\"", "\"method\":\"code\"");
        assert_eq!(QrPayload::parse(&unknown_method), Err(QrError::Malformed));
        let short_secret = PAIR.replace("gYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6A", "gYKDhIWG");
        assert_eq!(QrPayload::parse(&short_secret), Err(QrError::Malformed));
        let padded_id = PAIR.replace("WlpaWlpaWlpaWlpaWlpaWg", "WlpaWlpaWlpaWlpaWlpaWg==");
        assert_eq!(QrPayload::parse(&padded_id), Err(QrError::Malformed));
    }

    #[test]
    fn the_fields_as_an_array_are_refused_although_the_derive_would_read_them() {
        let object: Value = serde_json::from_str(PAIR).unwrap();
        let fields = [
            "v",
            "kind",
            "method",
            "pairing_id",
            "pair_secret",
            "desktop_pub",
            "addrs",
            "port",
            "name",
        ];
        let array = Value::Array(fields.iter().map(|key| object[*key].clone()).collect());
        let text = array.to_string();
        assert!(serde_json::from_str::<QrPayload>(&text).is_ok());
        assert_eq!(QrPayload::parse(&text), Err(QrError::Malformed));
        assert_eq!(
            QrPayload::parse(&format!(" \n{text}")),
            Err(QrError::Malformed)
        );
    }

    #[test]
    fn a_wrong_value_type_is_refused() {
        for (from, to) in [
            ("\"v\":1", "\"v\":\"1\""),
            ("\"v\":1", "\"v\":-1"),
            ("\"name\":\"MacBook Kamila\"", "\"name\":null"),
            ("\"addrs\":[\"192.168.1.20\"]", "\"addrs\":\"192.168.1.20\""),
        ] {
            assert_eq!(
                QrPayload::parse(&PAIR.replace(from, to)),
                Err(QrError::Malformed),
                "{to}"
            );
        }
    }

    #[test]
    fn every_error_has_its_own_message() {
        let errors = [
            QrError::Malformed,
            QrError::PairFieldMissing,
            QrError::LocateFieldPresent,
            QrError::AddrCount,
            QrError::PortZero,
        ];
        let messages: std::collections::BTreeSet<String> =
            errors.iter().map(ToString::to_string).collect();
        assert_eq!(messages.len(), errors.len());
    }
}
