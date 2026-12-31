use axum::http::HeaderMap;
use serde_json::Value;

use super::{
    copy_headers, count_at, string_at, Codec, Counts, Credentials, Fragment, FrameRole, LeafClass,
    Observation, RootKind, ScanRoot, Scope, StreamKey, TextClass, UsageReport,
};
use crate::headers::is_hop_by_hop;
use crate::usage::InBandError;

pub(super) struct Responses;

pub(super) static RESPONSES: Responses = Responses;

const NON_PROSE_KEYS: &[&str] = &["url"];

const OPAQUE_KEYS: &[&str] = &[
    "type",
    "role",
    "status",
    "name",
    "id",
    "call_id",
    "item_id",
    "encrypted_content",
    "image_url",
    "file_data",
    "file_id",
    "file_url",
    "detail",
    "partial_image_b64",
];

const JSON_KEYS: &[&str] = &["arguments"];

const WITHHELD_HEADERS: &[&str] = &["content-type", "accept", "openai-beta"];

const NOT_FORWARDED_HEADERS: &[&str] = &["host", "content-length", "accept-encoding"];

const FINAL_FRAMES: &[&str] = &[
    "response.completed",
    "response.failed",
    "response.incomplete",
];

const BINARY_DELTA_FRAMES: &[&str] = &["response.audio.delta"];

impl Codec for Responses {
    fn endpoint(&self) -> &'static str {
        "/v1/responses"
    }

    fn upstream_path(&self) -> &'static str {
        "/responses"
    }

    fn scan_roots(&self, body: &Value) -> Vec<ScanRoot> {
        [
            ("/instructions", RootKind::Instructions),
            ("/input", RootKind::Conversation),
        ]
        .into_iter()
        .filter(|(pointer, _)| body.pointer(pointer).is_some())
        .map(|(pointer, kind)| ScanRoot {
            pointer: pointer.to_string(),
            kind,
        })
        .collect()
    }

    fn non_prose_keys(&self) -> &'static [&'static str] {
        NON_PROSE_KEYS
    }

    fn opaque_keys(&self) -> &'static [&'static str] {
        OPAQUE_KEYS
    }

    fn classify(&self, frame: &Value) -> FrameRole {
        let kind = string_at(frame, "/type").unwrap_or("");
        if BINARY_DELTA_FRAMES.contains(&kind) {
            return FrameRole::Passthrough;
        }
        let is_text_delta =
            kind.ends_with(".delta") && frame.get("delta").is_some_and(Value::is_string);
        if !is_text_delta {
            return FrameRole::Whole(whole_scope(kind, frame));
        }
        FrameRole::Fragment(Fragment {
            key: StreamKey {
                scope: string_at(frame, "/item_id").unwrap_or("").to_string(),
                part: format!(
                    "{kind}|{}|{}",
                    index_of(frame, "content_index"),
                    index_of(frame, "summary_index")
                ),
            },
            payload: "/delta",
            class: if kind.ends_with("arguments.delta") {
                TextClass::JsonFragment
            } else {
                TextClass::Plain
            },
        })
    }

    fn leaf_class(&self, key: Option<&str>) -> LeafClass {
        match key {
            Some(key) if OPAQUE_KEYS.contains(&key) => LeafClass::Skip,
            Some(key) if JSON_KEYS.contains(&key) => LeafClass::Json,
            _ => LeafClass::Plain,
        }
    }

    fn event_name<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        string_at(frame, "/type")
    }

    fn error_body(&self, message: &str) -> Value {
        serde_json::json!({
            "error": {"type": "invalid_request_error", "message": message}
        })
    }

    fn observe(&self, frame: &Value) -> Observation {
        let kind = string_at(frame, "/type").unwrap_or("");
        Observation {
            response_id: string_at(frame, "/response/id").map(str::to_string),
            usage: frame
                .pointer("/response/usage")
                .filter(|usage| usage.is_object())
                .map(report),
            text: kind == "response.output_text.delta"
                && string_at(frame, "/delta").is_some_and(|text| !text.is_empty()),
            error: error_of(kind, frame),
            ..Observation::default()
        }
    }

    fn observe_body(&self, body: &Value) -> Observation {
        let kind = match string_at(body, "/status") {
            Some("failed") => "response.failed",
            Some("incomplete") => "response.incomplete",
            _ => "response.completed",
        };
        Observation {
            response_id: string_at(body, "/id").map(str::to_string),
            usage: body
                .get("usage")
                .filter(|usage| usage.is_object())
                .map(report),
            error: response_error(kind, body),
            ..Observation::default()
        }
    }

    fn client_headers(&self, inbound: &HeaderMap, credentials: Credentials) -> HeaderMap {
        match credentials {
            Credentials::Withheld => copy_headers(inbound, WITHHELD_HEADERS),
            Credentials::Forwarded => {
                let mut out = HeaderMap::new();
                for (name, value) in inbound {
                    if forwards(name.as_str()) {
                        out.append(name.clone(), value.clone());
                    }
                }
                out
            }
        }
    }

    fn records_failure_without_usage(&self) -> bool {
        true
    }
}

fn index_of(frame: &Value, field: &str) -> String {
    frame.get(field).map(Value::to_string).unwrap_or_default()
}

fn whole_scope(kind: &str, frame: &Value) -> Scope {
    if FINAL_FRAMES.contains(&kind) {
        return Scope::All;
    }
    let item = string_at(frame, "/item_id").or_else(|| string_at(frame, "/item/id"));
    match item {
        Some(item) if kind.ends_with(".done") => Scope::Stream(item.to_string()),
        None if kind.ends_with(".done") => Scope::All,
        _ => Scope::Nothing,
    }
}

fn report(usage: &Value) -> UsageReport {
    let input = count_at(usage, "/input_tokens");
    let cached = count_at(usage, "/input_tokens_details/cached_tokens").unwrap_or(0);
    let written = count_at(usage, "/input_tokens_details/cache_write_tokens").unwrap_or(0);
    UsageReport {
        counts: Counts {
            prompt: input.map(|total| total.saturating_sub(cached).saturating_sub(written)),
            completion: count_at(usage, "/output_tokens"),
            cache_read: input.map(|_| cached),
            cache_write: input.map(|_| written),
            reasoning: count_at(usage, "/output_tokens_details/reasoning_tokens"),
        },
        ignore_zero: false,
    }
}

fn error_of(kind: &str, frame: &Value) -> Option<InBandError> {
    match kind {
        "error" => {
            let text = |pointer: &str| string_at(frame, pointer).unwrap_or("unknown").to_string();
            Some(InBandError {
                kind: text("/code"),
                message: text("/message"),
            })
        }
        _ => frame
            .get("response")
            .and_then(|response| response_error(kind, response)),
    }
}

fn response_error(kind: &str, response: &Value) -> Option<InBandError> {
    let text = |pointer: &str| {
        string_at(response, pointer)
            .unwrap_or("unknown")
            .to_string()
    };
    match kind {
        "response.failed" => Some(InBandError {
            kind: text("/error/code"),
            message: text("/error/message"),
        }),
        "response.incomplete" => Some(InBandError {
            kind: "incomplete".to_string(),
            message: text("/incomplete_details/reason"),
        }),
        _ => None,
    }
}

fn forwards(name: &str) -> bool {
    !is_hop_by_hop(name)
        && !NOT_FORWARDED_HEADERS.contains(&name)
        && name != crate::CALLER_AUTH_HEADER
}
