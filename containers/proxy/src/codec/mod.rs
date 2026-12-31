mod messages;
mod responses;

use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::Value;

use crate::usage::InBandError;

use messages::MESSAGES;
use responses::RESPONSES;

#[derive(Debug, Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    #[default]
    Messages,
    Responses,
}

impl Format {
    pub(crate) fn codec(self) -> &'static dyn Codec {
        match self {
            Self::Messages => &MESSAGES,
            Self::Responses => &RESPONSES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootKind {
    Instructions,
    Conversation,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ScanRoot {
    pub(crate) pointer: String,
    pub(crate) kind: RootKind,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Nothing,
    Stream(String),
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextClass {
    Plain,
    JsonFragment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamKey {
    pub(crate) scope: String,
    pub(crate) part: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Fragment {
    pub(crate) key: StreamKey,
    pub(crate) payload: &'static str,
    pub(crate) class: TextClass,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FrameRole {
    Fragment(Fragment),
    Boundary(Scope),
    Whole(Scope),
    Passthrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeafClass {
    Skip,
    Plain,
    Json,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) prompt: Option<u64>,
    pub(crate) completion: Option<u64>,
    pub(crate) cache_read: Option<u64>,
    pub(crate) cache_write: Option<u64>,
    pub(crate) reasoning: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UsageReport {
    pub(crate) counts: Counts,
    pub(crate) ignore_zero: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Observation {
    pub(crate) response_id: Option<String>,
    pub(crate) gen_id: Option<String>,
    pub(crate) usage: Option<UsageReport>,
    pub(crate) text: bool,
    pub(crate) error: Option<InBandError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Credentials {
    Forwarded,
    Withheld,
}

pub(crate) trait Codec: Sync {
    fn endpoint(&self) -> &'static str;
    fn upstream_path(&self) -> &'static str;
    fn scan_roots(&self, body: &Value) -> Vec<ScanRoot>;
    fn non_prose_keys(&self) -> &'static [&'static str];
    fn opaque_keys(&self) -> &'static [&'static str];
    fn classify(&self, frame: &Value) -> FrameRole;
    fn leaf_class(&self, key: Option<&str>) -> LeafClass;
    fn event_name<'a>(&self, frame: &'a Value) -> Option<&'a str>;
    fn observe(&self, frame: &Value) -> Observation;
    fn observe_body(&self, body: &Value) -> Observation;
    fn error_body(&self, message: &str) -> Value;
    fn client_headers(&self, inbound: &HeaderMap, credentials: Credentials) -> HeaderMap;
    fn records_failure_without_usage(&self) -> bool;
}

fn copy_headers(inbound: &HeaderMap, names: &[&'static str]) -> HeaderMap {
    let mut out = HeaderMap::new();
    for name in names {
        if let Some(value) = inbound.get(*name) {
            out.insert(
                axum::http::header::HeaderName::from_static(name),
                value.clone(),
            );
        }
    }
    out
}

fn string_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn count_at(value: &Value, pointer: &str) -> Option<u64> {
    value.pointer(pointer).and_then(Value::as_u64)
}
