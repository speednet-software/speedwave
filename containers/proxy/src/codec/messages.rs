use axum::http::HeaderMap;
use serde_json::Value;

use super::{
    copy_headers, count_at, string_at, Codec, Counts, Credentials, Fragment, FrameRole, LeafClass,
    Observation, RootKind, ScanRoot, Scope, StreamKey, TextClass, UsageReport,
};
use crate::usage::InBandError;

pub(super) struct Messages;

pub(super) static MESSAGES: Messages = Messages;

const NON_PROSE_KEYS: &[&str] = &[
    "type",
    "id",
    "tool_use_id",
    "media_type",
    "data",
    "signature",
    "url",
    "file_id",
];

const FORWARDED_HEADERS: &[&str] = &[
    "authorization",
    "x-api-key",
    "anthropic-beta",
    "anthropic-version",
    "content-type",
];

const WITHHELD_HEADERS: &[&str] = &["anthropic-version", "content-type"];

impl Codec for Messages {
    fn endpoint(&self) -> &'static str {
        "/v1/messages"
    }

    fn upstream_path(&self) -> &'static str {
        "/v1/messages"
    }

    fn scan_roots(&self, body: &Value) -> Vec<ScanRoot> {
        let mut roots = Vec::new();
        if body.get("system").is_some() {
            roots.push(ScanRoot {
                pointer: "/system".to_string(),
                kind: RootKind::Instructions,
            });
        }
        if let Some(messages) = body.get("messages").and_then(Value::as_array) {
            for (index, message) in messages.iter().enumerate() {
                if message.get("content").is_some() {
                    roots.push(ScanRoot {
                        pointer: format!("/messages/{index}/content"),
                        kind: RootKind::Conversation,
                    });
                }
            }
        }
        roots
    }

    fn non_prose_keys(&self) -> &'static [&'static str] {
        NON_PROSE_KEYS
    }

    fn opaque_keys(&self) -> &'static [&'static str] {
        &[]
    }

    fn classify(&self, frame: &Value) -> FrameRole {
        let scope = || Scope::Stream(block_index(frame).to_string());
        match string_at(frame, "/type") {
            Some("content_block_delta") => match delta_text(frame) {
                Some((payload, class)) => FrameRole::Fragment(Fragment {
                    key: StreamKey {
                        scope: block_index(frame).to_string(),
                        part: String::new(),
                    },
                    payload,
                    class,
                }),
                None => FrameRole::Boundary(scope()),
            },
            Some("content_block_stop") => FrameRole::Boundary(scope()),
            _ => FrameRole::Passthrough,
        }
    }

    fn leaf_class(&self, _key: Option<&str>) -> LeafClass {
        LeafClass::Plain
    }

    fn event_name<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        string_at(frame, "/type")
    }

    fn error_body(&self, message: &str) -> Value {
        serde_json::json!({
            "type": "error",
            "error": {"type": "invalid_request_error", "message": message}
        })
    }

    fn observe(&self, frame: &Value) -> Observation {
        let mut seen = Observation {
            gen_id: gen_id(frame),
            text: is_first_text(frame),
            ..Observation::default()
        };
        match string_at(frame, "/type").unwrap_or("") {
            "message_start" => {
                seen.response_id = string_at(frame, "/message/id").map(str::to_string);
                seen.usage = frame
                    .pointer("/message/usage")
                    .map(|usage| report(usage, false));
            }
            "message_delta" => seen.usage = frame.get("usage").map(|usage| report(usage, true)),
            "error" => seen.error = Some(error_of(frame)),
            _ => {}
        }
        seen
    }

    fn observe_body(&self, _body: &Value) -> Observation {
        Observation::default()
    }

    fn client_headers(&self, inbound: &HeaderMap, credentials: Credentials) -> HeaderMap {
        match credentials {
            Credentials::Forwarded => copy_headers(inbound, FORWARDED_HEADERS),
            Credentials::Withheld => copy_headers(inbound, WITHHELD_HEADERS),
        }
    }

    fn records_failure_without_usage(&self) -> bool {
        false
    }
}

fn block_index(frame: &Value) -> u64 {
    frame.get("index").and_then(Value::as_u64).unwrap_or(0)
}

fn delta_text(frame: &Value) -> Option<(&'static str, TextClass)> {
    match string_at(frame, "/delta/type")? {
        "text_delta" => Some(("/delta/text", TextClass::Plain)),
        "input_json_delta" => Some(("/delta/partial_json", TextClass::JsonFragment)),
        "thinking_delta" => Some(("/delta/thinking", TextClass::Plain)),
        _ => None,
    }
}

fn gen_id(frame: &Value) -> Option<String> {
    [string_at(frame, "/id"), string_at(frame, "/message/id")]
        .into_iter()
        .flatten()
        .find(|id| id.starts_with("gen-"))
        .map(str::to_string)
}

fn is_first_text(frame: &Value) -> bool {
    string_at(frame, "/type") == Some("content_block_delta")
        && string_at(frame, "/delta/type") == Some("text_delta")
        && string_at(frame, "/delta/text").is_some_and(|text| !text.is_empty())
}

fn report(usage: &Value, ignore_zero: bool) -> UsageReport {
    UsageReport {
        counts: Counts {
            prompt: count_at(usage, "/input_tokens"),
            completion: count_at(usage, "/output_tokens"),
            cache_read: count_at(usage, "/cache_read_input_tokens"),
            cache_write: count_at(usage, "/cache_creation_input_tokens"),
            reasoning: None,
        },
        ignore_zero,
    }
}

fn error_of(frame: &Value) -> InBandError {
    let field = |name: &str| {
        frame
            .get("error")
            .and_then(|error| error.get(name))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string()
    };
    InBandError {
        kind: field("type"),
        message: field("message"),
    }
}
