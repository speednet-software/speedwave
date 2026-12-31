use std::fmt;

use serde_json::Value;
use speedwave_pii_engine::{CompiledKeyword, DetokenizeError, EngineKey};

use crate::codec::{
    Codec, Fragment, FrameRole, LeafClass, Observation, Scope, StreamKey, TextClass,
};
use crate::pii::{
    safe_prefix_len, unmask_and_detokenize_json_fragment, unmask_and_detokenize_response,
    ResponseRewriteBuffer,
};

/// Cap on one buffered SSE event and on a whole buffered non-SSE body; exceeding it aborts
/// the stream (fail-closed) — the rewriter never forwards bytes it could not rewrite.
const MAX_BUFFERED_BYTES: usize = 8 * 1024 * 1024;
const MAX_HELD_STREAMS: usize = 256;
const MAX_USAGE_LINE_BYTES: usize = 1024 * 1024;
const DATA_FIELD: &[u8] = b"data:";

/// A response-rewrite failure; the relay aborts the stream, never forwarding unrewritten bytes.
#[derive(Debug)]
pub enum RewriteError {
    /// A token span failed SIV verification (fail-closed detokenization).
    Detokenize(DetokenizeError),
    /// An event could not be decoded, so its content could not be rewritten.
    UnparseableEvent(&'static str),
    /// A single event (or the whole non-SSE body) outgrew [`MAX_BUFFERED_BYTES`].
    Oversized,
}

impl fmt::Display for RewriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detokenize(e) => write!(f, "{e}"),
            Self::UnparseableEvent(reason) => write!(f, "unrewritable SSE event: {reason}"),
            Self::Oversized => write!(f, "buffered response content exceeded the rewrite cap"),
        }
    }
}

impl std::error::Error for RewriteError {}

impl From<DetokenizeError> for RewriteError {
    fn from(e: DetokenizeError) -> Self {
        Self::Detokenize(e)
    }
}

fn transform(
    class: TextClass,
    text: &str,
    keywords: &[CompiledKeyword],
    key: &EngineKey,
) -> Result<String, RewriteError> {
    let result = match class {
        TextClass::JsonFragment => unmask_and_detokenize_json_fragment(text, keywords, key),
        TextClass::Plain => unmask_and_detokenize_response(text, keywords, key),
    };
    result.map_err(RewriteError::Detokenize)
}

/// Facade the forwarder streams every upstream chunk through; the arm is picked once from
/// the upstream Content-Type (SSE event rewriting vs whole-body buffering).
pub struct ResponseRewriter {
    inner: Inner,
}

enum Inner {
    Sse(SseRewriter),
    Raw {
        codec: &'static dyn Codec,
        buffer: ResponseRewriteBuffer,
        total: usize,
        lines: DataLines,
        observations: Vec<Observation>,
    },
}

impl ResponseRewriter {
    pub fn new(codec: &'static dyn Codec, is_event_stream: bool) -> Self {
        let inner = if is_event_stream {
            Inner::Sse(SseRewriter::new(codec))
        } else {
            Inner::Raw {
                codec,
                buffer: ResponseRewriteBuffer::new(),
                total: 0,
                lines: DataLines::default(),
                observations: Vec::new(),
            }
        };
        Self { inner }
    }

    /// Feeds one upstream chunk; returns the rewritten bytes safe to forward now.
    pub fn push_chunk(
        &mut self,
        chunk: &[u8],
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<Vec<u8>, RewriteError> {
        match &mut self.inner {
            Inner::Sse(sse) => sse.push_chunk(chunk, keywords, key),
            Inner::Raw {
                codec,
                buffer,
                total,
                lines,
                observations,
            } => {
                observations.extend(lines.push(*codec, chunk));
                *total = buffer.push_chunk(chunk);
                if *total > MAX_BUFFERED_BYTES {
                    return Err(RewriteError::Oversized);
                }
                Ok(Vec::new())
            }
        }
    }

    /// Flushes and rewrites everything still buffered at stream end.
    pub fn finish(
        &mut self,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<Vec<u8>, RewriteError> {
        match &mut self.inner {
            Inner::Sse(sse) => sse.finish(keywords, key),
            Inner::Raw {
                codec,
                buffer,
                lines,
                observations,
                ..
            } => {
                observations.extend(lines.end_line(*codec));
                let buffered = std::mem::replace(buffer, ResponseRewriteBuffer::new());
                match serde_json::from_slice::<Value>(buffered.bytes()) {
                    Ok(body) => {
                        observations.push(codec.observe_body(&body));
                        rewrite_json_body(*codec, body, buffered.bytes(), keywords, key)
                    }
                    Err(_) => buffered
                        .finish(keywords, key)
                        .map_err(RewriteError::Detokenize),
                }
            }
        }
    }

    pub fn take_observations(&mut self) -> Vec<Observation> {
        match &mut self.inner {
            Inner::Sse(sse) => std::mem::take(&mut sse.observations),
            Inner::Raw { observations, .. } => std::mem::take(observations),
        }
    }
}

fn rewrite_json_body(
    codec: &dyn Codec,
    mut body: Value,
    raw: &[u8],
    keywords: &[CompiledKeyword],
    key: &EngineKey,
) -> Result<Vec<u8>, RewriteError> {
    let mut changed = false;
    rewrite_leaves(codec, &mut body, None, keywords, key, &mut changed)?;
    if changed {
        Ok(body.to_string().into_bytes())
    } else {
        Ok(raw.to_vec())
    }
}

#[derive(Default)]
struct DataLines {
    partial: Vec<u8>,
    skipping: bool,
}

impl DataLines {
    fn push(&mut self, codec: &dyn Codec, chunk: &[u8]) -> Vec<Observation> {
        let mut seen = Vec::new();
        let mut rest = chunk;
        while let Some(nl) = rest.iter().position(|&b| b == b'\n') {
            self.extend(&rest[..nl]);
            seen.extend(self.end_line(codec));
            rest = &rest[nl + 1..];
        }
        self.extend(rest);
        seen
    }

    fn end_line(&mut self, codec: &dyn Codec) -> Option<Observation> {
        let line = std::mem::take(&mut self.partial);
        self.skipping = false;
        observe_data_line(codec, &line)
    }

    fn extend(&mut self, bytes: &[u8]) {
        if !self.skipping {
            let head: Vec<u8> = self
                .partial
                .iter()
                .chain(bytes)
                .take(DATA_FIELD.len())
                .copied()
                .collect();
            self.skipping = self.partial.len() + bytes.len() > MAX_USAGE_LINE_BYTES
                || !DATA_FIELD.starts_with(&head);
            if self.skipping {
                self.partial = Vec::new();
            } else {
                self.partial.extend_from_slice(bytes);
            }
        }
    }
}

fn observe_data_line(codec: &dyn Codec, line: &[u8]) -> Option<Observation> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let data = strip_field(line, DATA_FIELD)?;
    serde_json::from_slice::<Value>(data)
        .ok()
        .map(|frame| codec.observe(&frame))
}

struct SseRewriter {
    codec: &'static dyn Codec,
    line_buf: Vec<u8>,
    event_raw: Vec<u8>,
    event_data: Vec<String>,
    saw_event_name: bool,
    use_event_names: bool,
    held: Vec<Held>,
    observations: Vec<Observation>,
}

impl SseRewriter {
    fn new(codec: &'static dyn Codec) -> Self {
        Self {
            codec,
            line_buf: Vec::new(),
            event_raw: Vec::new(),
            event_data: Vec::new(),
            saw_event_name: false,
            use_event_names: false,
            held: Vec::new(),
            observations: Vec::new(),
        }
    }

    fn push_chunk(
        &mut self,
        chunk: &[u8],
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<Vec<u8>, RewriteError> {
        self.line_buf.extend_from_slice(chunk);
        if self.line_buf.len() + self.event_raw.len() > MAX_BUFFERED_BYTES {
            return Err(RewriteError::Oversized);
        }
        let mut out = Vec::new();
        while let Some(nl) = self.line_buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.line_buf.drain(..=nl).collect();
            self.consume_line(&line, &mut out, keywords, key)?;
            if self.event_raw.len() > MAX_BUFFERED_BYTES {
                return Err(RewriteError::Oversized);
            }
        }
        Ok(out)
    }

    fn finish(
        &mut self,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<Vec<u8>, RewriteError> {
        let mut out = Vec::new();
        if !self.line_buf.is_empty() {
            let mut last = std::mem::take(&mut self.line_buf);
            last.push(b'\n');
            self.consume_line(&last, &mut out, keywords, key)?;
        }
        if !self.event_raw.is_empty() || !self.event_data.is_empty() {
            self.on_event_complete(&mut out, keywords, key)?;
        }
        self.flush(&Scope::All, &mut out, keywords, key)?;
        Ok(out)
    }

    /// Consumes one raw line (terminator included). The raw bytes ride along for verbatim
    /// pass-through; only `data:`/`event:` fields and the blank event boundary are decoded.
    fn consume_line(
        &mut self,
        raw: &[u8],
        out: &mut Vec<u8>,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<(), RewriteError> {
        self.event_raw.extend_from_slice(raw);
        let mut line = raw;
        if line.ends_with(b"\n") {
            line = &line[..line.len() - 1];
        }
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
        if line.is_empty() {
            return self.on_event_complete(out, keywords, key);
        }
        if let Some(rest) = strip_field(line, DATA_FIELD) {
            let text = std::str::from_utf8(rest)
                .map_err(|_| RewriteError::UnparseableEvent("data line is not valid UTF-8"))?;
            self.event_data.push(text.to_string());
        } else if strip_field(line, b"event:").is_some() {
            self.saw_event_name = true;
        }
        Ok(())
    }

    fn on_event_complete(
        &mut self,
        out: &mut Vec<u8>,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<(), RewriteError> {
        let raw = std::mem::take(&mut self.event_raw);
        let data = std::mem::take(&mut self.event_data);
        let had_event_name = std::mem::take(&mut self.saw_event_name);

        if data.is_empty() {
            out.extend_from_slice(&raw);
            return Ok(());
        }
        let joined = data.join("\n");
        if joined == "[DONE]" {
            out.extend_from_slice(&raw);
            return Ok(());
        }
        let frame: Value = serde_json::from_str(&joined)
            .map_err(|_| RewriteError::UnparseableEvent("data content is not valid JSON"))?;
        self.observations.push(self.codec.observe(&frame));
        match self.codec.classify(&frame) {
            FrameRole::Fragment(fragment) => {
                self.use_event_names = had_event_name;
                self.hold(fragment, frame, raw.len(), out, keywords, key)?;
            }
            FrameRole::Boundary(scope) => {
                self.flush(&scope, out, keywords, key)?;
                out.extend_from_slice(&raw);
            }
            FrameRole::Whole(scope) => {
                self.flush(&scope, out, keywords, key)?;
                self.use_event_names = had_event_name;
                self.rewrite_whole(frame, &raw, out, keywords, key)?;
            }
            FrameRole::Passthrough => out.extend_from_slice(&raw),
        }
        Ok(())
    }

    fn hold(
        &mut self,
        fragment: Fragment,
        frame: Value,
        frame_bytes: usize,
        out: &mut Vec<u8>,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<(), RewriteError> {
        let Fragment {
            key: stream,
            payload,
            class,
        } = fragment;
        let text = frame
            .pointer(payload)
            .and_then(Value::as_str)
            .ok_or(RewriteError::UnparseableEvent(
                "delta payload is not a string",
            ))?
            .to_string();
        let changed_kind = self
            .held
            .iter()
            .any(|h| h.key == stream && (h.payload != payload || h.class != class));
        if changed_kind {
            self.flush_matching(|h| h.key == stream, out, keywords, key)?;
        }
        let position = match self.held.iter().position(|h| h.key == stream) {
            Some(position) => position,
            None => {
                self.held.push(Held {
                    key: stream,
                    payload,
                    class,
                    template: Value::Null,
                    template_bytes: 0,
                    pending: String::new(),
                });
                self.held.len() - 1
            }
        };
        let held = &mut self.held[position];
        held.template = frame;
        held.template_bytes = frame_bytes;
        held.pending.push_str(&text);
        let safe = safe_prefix_len(&held.pending, keywords);
        if safe > 0 {
            let tail = held.pending.split_off(safe);
            let prefix = std::mem::replace(&mut held.pending, tail);
            let transformed = transform(class, &prefix, keywords, key)?;
            let template = held.template.clone();
            self.emit_text(template, payload, &transformed, out);
        }
        self.held.retain(|h| !h.pending.is_empty());
        let held_bytes: usize = self
            .held
            .iter()
            .map(|h| h.pending.len() + h.template_bytes)
            .sum();
        if self.held.len() > MAX_HELD_STREAMS || held_bytes > MAX_BUFFERED_BYTES {
            return Err(RewriteError::Oversized);
        }
        Ok(())
    }

    fn flush(
        &mut self,
        scope: &Scope,
        out: &mut Vec<u8>,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<(), RewriteError> {
        self.flush_matching(
            |h| match scope {
                Scope::Nothing => false,
                Scope::Stream(stream) => &h.key.scope == stream,
                Scope::All => true,
            },
            out,
            keywords,
            key,
        )
    }

    fn flush_matching(
        &mut self,
        matches: impl Fn(&Held) -> bool,
        out: &mut Vec<u8>,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<(), RewriteError> {
        let (flushing, kept): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|h| matches(h));
        self.held = kept;
        for held in flushing {
            if held.pending.is_empty() {
                continue;
            }
            let transformed = transform(held.class, &held.pending, keywords, key)?;
            self.emit_text(held.template, held.payload, &transformed, out);
        }
        Ok(())
    }

    fn rewrite_whole(
        &mut self,
        mut frame: Value,
        raw: &[u8],
        out: &mut Vec<u8>,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<(), RewriteError> {
        let mut changed = false;
        rewrite_leaves(self.codec, &mut frame, None, keywords, key, &mut changed)?;
        if changed {
            self.emit_frame(&frame, out);
        } else {
            out.extend_from_slice(raw);
        }
        Ok(())
    }

    fn emit_text(&self, mut template: Value, payload: &str, text: &str, out: &mut Vec<u8>) {
        if text.is_empty() {
            return;
        }
        if let Some(slot) = template.pointer_mut(payload) {
            *slot = Value::String(text.to_string());
        }
        self.emit_frame(&template, out);
    }

    fn emit_frame(&self, frame: &Value, out: &mut Vec<u8>) {
        if let Some(kind) = self.codec.event_name(frame) {
            if self.use_event_names {
                out.extend_from_slice(format!("event: {kind}\n").as_bytes());
            }
        }
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(frame.to_string().as_bytes());
        out.extend_from_slice(b"\n\n");
    }
}

struct Held {
    key: StreamKey,
    payload: &'static str,
    class: TextClass,
    template: Value,
    template_bytes: usize,
    pending: String,
}

fn rewrite_leaves(
    codec: &dyn Codec,
    value: &mut Value,
    name: Option<&str>,
    keywords: &[CompiledKeyword],
    key: &EngineKey,
    changed: &mut bool,
) -> Result<(), RewriteError> {
    match value {
        Value::String(text) => {
            let class = match codec.leaf_class(name) {
                LeafClass::Skip => None,
                LeafClass::Plain => Some(TextClass::Plain),
                LeafClass::Json => Some(TextClass::JsonFragment),
            };
            if let Some(class) = class {
                let rewritten = transform(class, text, keywords, key)?;
                if rewritten != *text {
                    *text = rewritten;
                    *changed = true;
                }
            }
        }
        Value::Object(map) => {
            for (child_name, child) in map.iter_mut() {
                rewrite_leaves(codec, child, Some(child_name), keywords, key, changed)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_leaves(codec, item, name, keywords, key, changed)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Strips an SSE field name plus one optional following space; `None` when the line does
/// not start with the field.
fn strip_field<'a>(line: &'a [u8], field: &[u8]) -> Option<&'a [u8]> {
    let rest = line.strip_prefix(field)?;
    Some(rest.strip_prefix(b" ").unwrap_or(rest))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test fixture setup, failure aborts the test"
)]
mod tests {
    use super::*;
    use crate::codec::Format;
    use speedwave_pii_engine::{compile_policy_v3, default_policy_json, scan_text, CompiledPolicy};

    fn default_policy_and_key() -> (CompiledPolicy, EngineKey) {
        (
            compile_policy_v3(&default_policy_json()).expect("default policy compiles"),
            EngineKey::from_bytes([9u8; 32]),
        )
    }

    fn keyword_policy() -> CompiledPolicy {
        let json = r#"{
            "version": 3,
            "source": { "policies": [], "forced": [] },
            "rules": [
                { "id": "EMAIL", "displayName": "E-mail", "patterns": ["[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\\.[a-zA-Z]{2,}"], "caseSensitive": true, "tokenize": true, "log": false }
            ],
            "keywords": [
                { "match": "Coca-Cola", "alias": "Brandex", "caseSensitive": true }
            ]
        }"#;
        compile_policy_v3(json).expect("keyword policy compiles")
    }

    fn secret_policy() -> CompiledPolicy {
        let json = r#"{
            "version": 3,
            "source": { "policies": [], "forced": [] },
            "rules": [
                { "id": "SECRET", "displayName": "Secret", "patterns": ["(?s)BEGIN.+END"], "caseSensitive": true, "tokenize": true, "log": false }
            ],
            "keywords": []
        }"#;
        compile_policy_v3(json).expect("secret policy compiles")
    }

    fn token_for(policy: &CompiledPolicy, key: &EngineKey, value: &str) -> String {
        scan_text(policy, key, value).expect("scan succeeds").text
    }

    fn delta_event(
        index: u64,
        kind: &str,
        payload_key: &str,
        text: &str,
        event_line: bool,
    ) -> String {
        let payload = serde_json::to_string(text).expect("string serializes");
        let data = format!(
            r#"{{"type":"content_block_delta","index":{index},"delta":{{"type":"{kind}","{payload_key}":{payload}}}}}"#
        );
        if event_line {
            format!("event: content_block_delta\ndata: {data}\n\n")
        } else {
            format!("data: {data}\n\n")
        }
    }

    fn split_deltas(index: u64, kind: &str, payload_key: &str, text: &str, piece: usize) -> String {
        let chars: Vec<char> = text.chars().collect();
        chars
            .chunks(piece)
            .map(|c| {
                delta_event(
                    index,
                    kind,
                    payload_key,
                    &c.iter().collect::<String>(),
                    true,
                )
            })
            .collect()
    }

    fn stop_event(index: u64) -> String {
        format!("event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{index}}}\n\n")
    }

    fn run(
        stream: &str,
        chunk: usize,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<String, RewriteError> {
        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), true);
        let mut out = Vec::new();
        for part in stream.as_bytes().chunks(chunk) {
            out.extend(rewriter.push_chunk(part, keywords, key)?);
        }
        out.extend(rewriter.finish(keywords, key)?);
        Ok(String::from_utf8(out).expect("output is valid utf8"))
    }

    fn delta_text(output: &str, index: u64) -> String {
        let mut text = String::new();
        for line in output.lines() {
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let Ok(frame) = serde_json::from_str::<serde_json::Value>(data) else {
                continue;
            };
            if frame["type"] == "content_block_delta"
                && frame["index"].as_u64().unwrap_or(0) == index
            {
                for k in ["text", "partial_json", "thinking"] {
                    if let Some(s) = frame["delta"][k].as_str() {
                        text.push_str(s);
                    }
                }
            }
        }
        text
    }

    #[test]
    fn sse_span_split_across_multiple_delta_events_detokenizes() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.813b4c5c4a@example.com");
        let stream = format!(
            "{}{}",
            split_deltas(0, "text_delta", "text", &format!("Contact {token} now"), 3),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(
            delta_text(&out, 0),
            format!("Contact {} now", "user.813b4c5c4a@example.com")
        );
        assert!(!out.contains("TOKEN_"), "no literal token may survive");
    }

    #[test]
    fn sse_span_split_across_event_and_transport_chunks() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.f42d16939a@example.com");
        let stream = format!(
            "{}{}",
            split_deltas(0, "text_delta", "text", &format!("hi {token}!"), 4),
            stop_event(0)
        );

        let out = run(&stream, 5, &[], &key).unwrap();
        assert_eq!(
            delta_text(&out, 0),
            format!("hi {}!", "user.f42d16939a@example.com")
        );
        assert!(!out.contains("TOKEN_"));
    }

    #[test]
    fn sse_alias_split_across_delta_events_unmasks() {
        let policy = keyword_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = format!(
            "{}{}",
            split_deltas(0, "text_delta", "text", "Meet Brandex today", 2),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, policy.keywords(), &key).unwrap();
        assert_eq!(delta_text(&out, 0), "Meet Coca-Cola today");
    }

    #[test]
    fn sse_alias_straddling_emit_boundary_is_held_then_unmasked() {
        let policy = keyword_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), true);

        let ev1 = delta_event(0, "text_delta", "text", "see Bran", true);
        let out1 = rewriter
            .push_chunk(ev1.as_bytes(), policy.keywords(), &key)
            .unwrap();
        let out1 = String::from_utf8(out1).unwrap();
        assert_eq!(delta_text(&out1, 0), "see ", "partial alias must be held");

        let ev2 = delta_event(0, "text_delta", "text", "dex go", true);
        let mut rest = rewriter
            .push_chunk(ev2.as_bytes(), policy.keywords(), &key)
            .unwrap();
        rest.extend(rewriter.finish(policy.keywords(), &key).unwrap());
        let rest = String::from_utf8(rest).unwrap();
        assert_eq!(
            format!("{}{}", delta_text(&out1, 0), delta_text(&rest, 0)),
            "see Coca-Cola go"
        );
    }

    #[test]
    fn sse_input_json_delta_replacement_is_json_escaped() {
        let policy = secret_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let plaintext = "BEGIN\"x\ny\\zEND";
        let token = token_for(&policy, &key, plaintext);
        assert!(token.starts_with("[SECRET:TOKEN_"));

        let tool_input = serde_json::json!({ "content": token }).to_string();
        let stream = format!(
            "{}{}",
            split_deltas(0, "input_json_delta", "partial_json", &tool_input, 4),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        let reassembled = delta_text(&out, 0);
        let parsed: serde_json::Value =
            serde_json::from_str(&reassembled).expect("partial_json must reassemble to valid JSON");
        assert_eq!(parsed["content"], plaintext);
    }

    #[test]
    fn sse_interleaved_blocks_rewrite_independently() {
        let (policy, key) = default_policy_and_key();
        let token0 = token_for(&policy, &key, "user.292a9fcc6f@example.com");
        let token1 = token_for(&policy, &key, "user.8e6a804878@example.com");
        let ev0: Vec<String> = split_deltas(0, "text_delta", "text", &format!("a {token0} b"), 3)
            .split_inclusive("\n\n")
            .map(str::to_string)
            .collect();
        let ev1: Vec<String> = split_deltas(1, "text_delta", "text", &format!("c {token1} d"), 3)
            .split_inclusive("\n\n")
            .map(str::to_string)
            .collect();
        let mut stream = String::new();
        for i in 0..ev0.len().max(ev1.len()) {
            if let Some(e) = ev0.get(i) {
                stream.push_str(e);
            }
            if let Some(e) = ev1.get(i) {
                stream.push_str(e);
            }
        }
        stream.push_str(&stop_event(0));
        stream.push_str(&stop_event(1));

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(
            delta_text(&out, 0),
            format!("a {} b", "user.292a9fcc6f@example.com")
        );
        assert_eq!(
            delta_text(&out, 1),
            format!("c {} d", "user.8e6a804878@example.com")
        );
        assert!(!out.contains("TOKEN_"));
    }

    #[test]
    fn sse_thinking_delta_is_rewritten() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.65a1e26a3e@example.com");
        let stream = format!(
            "{}{}",
            split_deltas(0, "thinking_delta", "thinking", &format!("re {token}"), 3),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(
            delta_text(&out, 0),
            format!("re {}", "user.65a1e26a3e@example.com")
        );
    }

    #[test]
    fn sse_ping_message_delta_done_and_comments_pass_through_verbatim() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = concat!(
            "event: ping\r\ndata: {\"type\":\"ping\"}\r\n\r\n",
            ": keep-alive comment\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":5}}\n\n",
            "data: [DONE]\n\n",
        );

        let out = run(stream, 7, &[], &key).unwrap();
        assert_eq!(out, stream, "non-delta events must pass through byte-exact");
    }

    #[test]
    fn sse_signature_delta_flushes_pending_thinking_first() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = format!(
            "{}{}{}",
            delta_event(0, "thinking_delta", "thinking", "deep [EMAIL:TOK", true),
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        let held = out.find("[EMAIL:TOK").expect("held tail must be flushed");
        let signature = out
            .find("signature_delta")
            .expect("signature passes through");
        assert!(
            held < signature,
            "buffered thinking text must flush before the signature event"
        );
    }

    #[test]
    fn sse_stop_flushes_tail_before_stop_event() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = format!(
            "{}{}",
            delta_event(0, "text_delta", "text", "tail [EMAIL:TOK", true),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        let held = out.find("[EMAIL:TOK").expect("held tail must be flushed");
        let stop = out.find("content_block_stop").expect("stop passes through");
        assert!(held < stop, "tail must be emitted before the stop event");
    }

    #[test]
    fn sse_unparseable_data_line_fails_closed() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let result = run("data: {not json\n\n", 64 * 1024, &[], &key);
        assert!(matches!(result, Err(RewriteError::UnparseableEvent(_))));
    }

    #[test]
    fn sse_oversized_event_fails_closed() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), true);
        let huge = format!("data: {}", "x".repeat(MAX_BUFFERED_BYTES + 1));
        assert!(matches!(
            rewriter.push_chunk(huge.as_bytes(), &[], &key),
            Err(RewriteError::Oversized)
        ));
    }

    #[test]
    fn sse_corrupted_token_aborts_mid_stream() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.f24ee5c55d@example.com");
        let mut bytes = token.into_bytes();
        let pos = bytes.len() - 5;
        bytes[pos] = if bytes[pos] == b'A' { b'B' } else { b'A' };
        let corrupted = String::from_utf8(bytes).unwrap();
        let stream = format!(
            "{}{}",
            split_deltas(0, "text_delta", "text", &corrupted, 6),
            stop_event(0)
        );

        let result = run(&stream, 64 * 1024, &[], &key);
        assert!(matches!(result, Err(RewriteError::Detokenize(_))));
    }

    #[test]
    fn non_sse_json_body_transforms_via_raw_buffer() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.dd95ef9b85@example.com");
        let body = format!("{{\"content\":[{{\"type\":\"text\",\"text\":\"mail {token}\"}}]}}");

        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), false);
        let (first, second) = body.as_bytes().split_at(body.len() / 2);
        assert!(rewriter.push_chunk(first, &[], &key).unwrap().is_empty());
        assert!(rewriter.push_chunk(second, &[], &key).unwrap().is_empty());
        let out = String::from_utf8(rewriter.finish(&[], &key).unwrap()).unwrap();
        assert!(out.contains("mail user.dd95ef9b85@example.com"));
        assert!(!out.contains("TOKEN_"));
    }

    fn run_body(format: Format, body: &str, key: &EngineKey) -> (String, Vec<Observation>) {
        let mut rewriter = ResponseRewriter::new(format.codec(), false);
        let (first, second) = body.as_bytes().split_at(body.len() / 2);
        rewriter.push_chunk(first, &[], key).unwrap();
        rewriter.push_chunk(second, &[], key).unwrap();
        let out = String::from_utf8(rewriter.finish(&[], key).unwrap()).unwrap();
        (out, rewriter.take_observations())
    }

    #[test]
    fn non_sse_body_restores_a_value_with_json_special_characters_as_valid_json() {
        let policy = compile_policy_v3(
            r#"{"version":3,"source":{"policies":[],"forced":[]},"rules":[
            {"id":"SECRET","displayName":"Secret","patterns":["(?s)BEGIN.+END"],"caseSensitive":true,"tokenize":true,"log":false}
            ],"keywords":[]}"#,
        )
        .unwrap();
        let key = EngineKey::from_bytes([9u8; 32]);
        let secret = "BEGIN\"x\ny\\zEND";
        let token = token_for(&policy, &key, secret);
        let call_arguments = serde_json::json!({"note": token}).to_string();
        let body = serde_json::json!({
            "id": "resp_1",
            "output": [
                {"type": "message", "content": [{"type": "output_text", "text": format!("got {token}")}]},
                {"type": "function_call", "call_id": "call_1", "arguments": call_arguments}
            ]
        })
        .to_string();

        let (out, _) = run_body(Format::Responses, &body, &key);

        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            parsed["output"][0]["content"][0]["text"],
            format!("got {secret}")
        );
        let arguments: serde_json::Value =
            serde_json::from_str(parsed["output"][1]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments["note"], secret);
        assert_eq!(parsed["output"][1]["call_id"], "call_1");
    }

    #[test]
    fn non_sse_json_body_without_a_token_is_returned_byte_for_byte() {
        let (_, key) = default_policy_and_key();
        let body = "{ \"b\": 1.0,  \"a\": 12345678901234567890123 }";

        let (out, _) = run_body(Format::Responses, body, &key);

        assert_eq!(out, body);
    }

    #[test]
    fn non_sse_responses_body_reports_its_id_usage_and_failure() {
        let (_, key) = default_policy_and_key();
        let body = serde_json::json!({
            "id": "resp_9", "status": "failed",
            "error": {"code": "server_error", "message": "boom"},
            "usage": {"input_tokens": 100, "output_tokens": 7,
                "input_tokens_details": {"cached_tokens": 40},
                "output_tokens_details": {"reasoning_tokens": 5}}
        })
        .to_string();

        let (_, seen) = run_body(Format::Responses, &body, &key);

        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].response_id.as_deref(), Some("resp_9"));
        let counts = &seen[0].usage.as_ref().unwrap().counts;
        assert_eq!(counts.prompt, Some(60));
        assert_eq!(counts.completion, Some(7));
        assert_eq!(counts.cache_read, Some(40));
        assert_eq!(counts.reasoning, Some(5));
        assert_eq!(seen[0].error.as_ref().unwrap().kind, "server_error");
    }

    fn usage_line_bytes(rewriter: &ResponseRewriter) -> usize {
        match &rewriter.inner {
            Inner::Raw { lines, .. } => lines.partial.len(),
            Inner::Sse(_) => 0,
        }
    }

    const USAGE_FRAME: &str = r#"{"type":"message_start","message":{"id":"msg_1","usage":{"input_tokens":3,"output_tokens":1}}}"#;

    #[test]
    fn non_sse_body_without_newlines_does_not_grow_the_usage_line() {
        let (_, key) = default_policy_and_key();
        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), false);
        let chunk = vec![b'a'; 64 * 1024];
        for _ in 0..48 {
            rewriter.push_chunk(&chunk, &[], &key).unwrap();
            assert!(usage_line_bytes(&rewriter) <= MAX_USAGE_LINE_BYTES);
        }
        assert_eq!(usage_line_bytes(&rewriter), 0);

        let tail = format!("\ndata: {USAGE_FRAME}\n");
        rewriter.push_chunk(tail.as_bytes(), &[], &key).unwrap();
        let seen = rewriter.take_observations();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].usage.is_some());
    }

    #[test]
    fn non_sse_data_line_above_the_cap_is_dropped_and_the_next_one_is_read() {
        let (_, key) = default_policy_and_key();
        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), false);
        rewriter.push_chunk(b"data: \"", &[], &key).unwrap();
        let chunk = vec![b'a'; 64 * 1024];
        for _ in 0..24 {
            rewriter.push_chunk(&chunk, &[], &key).unwrap();
            assert!(usage_line_bytes(&rewriter) <= MAX_USAGE_LINE_BYTES);
        }
        assert_eq!(usage_line_bytes(&rewriter), 0);

        let tail = format!("\"\ndata: {USAGE_FRAME}\n");
        rewriter.push_chunk(tail.as_bytes(), &[], &key).unwrap();
        let seen = rewriter.take_observations();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].usage.is_some());
    }

    #[test]
    fn non_sse_data_line_split_across_chunks_is_read_at_finish() {
        let (_, key) = default_policy_and_key();
        let mut rewriter = ResponseRewriter::new(Format::Messages.codec(), false);
        let line = format!("da|ta: {USAGE_FRAME}");
        for part in line.split('|') {
            rewriter.push_chunk(part.as_bytes(), &[], &key).unwrap();
        }
        assert!(rewriter.take_observations().is_empty());

        rewriter.finish(&[], &key).unwrap();
        let seen = rewriter.take_observations();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].usage.is_some());
    }

    #[test]
    fn sse_finish_flushes_unterminated_event_and_blocks() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.7880093b09@example.com");
        let event = delta_event(0, "text_delta", "text", &format!("end {token}"), true);
        let stream = event.trim_end_matches('\n');

        let out = run(stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(
            delta_text(&out, 0),
            format!("end {}", "user.7880093b09@example.com")
        );
    }

    #[test]
    fn sse_synthesized_event_line_mirrors_upstream_style() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.8529f1d4de@example.com");
        let bare = format!(
            "{}data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            delta_event(0, "text_delta", "text", &format!("x {token}"), false)
        );

        let out = run(&bare, 64 * 1024, &[], &key).unwrap();
        assert!(
            !out.contains("event:"),
            "bare data: streams must not grow event names: {out}"
        );
        assert_eq!(
            delta_text(&out, 0),
            format!("x {}", "user.8529f1d4de@example.com")
        );
    }

    #[test]
    fn sse_delta_kind_change_mid_block_flushes_old_kind() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = format!(
            "{}{}{}",
            delta_event(0, "text_delta", "text", "held [EMAIL:TOK", true),
            delta_event(0, "input_json_delta", "partial_json", "{}", true),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        let text_pos = out.find("[EMAIL:TOK").expect("old-kind text flushed");
        let json_pos = out.find("input_json_delta").expect("new kind emitted");
        assert!(
            text_pos < json_pos,
            "old kind must flush before the new kind"
        );
        assert!(out.contains("text_delta"));
    }

    #[test]
    fn sse_missing_index_defaults_to_block_zero() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "user.c04045e4e2@example.com");
        let payload = serde_json::to_string(&format!("no-index {token}")).unwrap();
        let stream = format!(
            "data: {{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":{payload}}}}}\n\ndata: {{\"type\":\"content_block_stop\"}}\n\n"
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(
            delta_text(&out, 0),
            format!("no-index {}", "user.c04045e4e2@example.com")
        );
    }

    #[test]
    fn sse_multiple_data_lines_join_per_spec() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = "data: {\"type\":\ndata: \"ping\"}\n\n";

        let out = run(stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(
            out, stream,
            "multi-data-line non-delta event passes verbatim"
        );
    }

    #[test]
    fn sse_empty_text_delta_produces_no_output_and_no_error() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = format!(
            "{}{}",
            delta_event(0, "text_delta", "text", "", true),
            stop_event(0)
        );

        let out = run(&stream, 64 * 1024, &[], &key).unwrap();
        assert_eq!(delta_text(&out, 0), "");
        assert!(out.contains("content_block_stop"));
    }

    #[test]
    fn sse_unknown_frame_fields_survive_reassembly() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, "fixture@example.invalid");
        let payload = serde_json::to_string(&format!("write to {token}")).unwrap();
        let stream = format!(
            "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"future_top\":\"keep-me\",\"delta\":{{\"type\":\"text_delta\",\"text\":{payload},\"future_delta\":42}}}}\n\n"
        );
        let out = run(&stream, 4096, policy.keywords(), &key).unwrap();

        let frames: Vec<serde_json::Value> = out
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str::<serde_json::Value>(d).ok())
            .filter(|f| f["type"] == "content_block_delta")
            .collect();
        assert!(
            !frames.is_empty(),
            "expected at least one synthesized delta"
        );
        for frame in &frames {
            assert_eq!(frame["future_top"], serde_json::json!("keep-me"));
            assert_eq!(frame["delta"]["future_delta"], serde_json::json!(42));
            assert_eq!(frame["delta"]["type"], serde_json::json!("text_delta"));
            assert_eq!(frame["index"], serde_json::json!(0));
        }
        assert_eq!(delta_text(&out, 0), "write to fixture@example.invalid");
    }

    fn responses_event(kind: &str, fields: serde_json::Value) -> String {
        let mut frame = fields;
        frame["type"] = serde_json::json!(kind);
        format!("event: {kind}\ndata: {frame}\n\n")
    }

    fn responses_deltas(kind: &str, item: &str, text: &str, piece: usize) -> String {
        text.chars()
            .collect::<Vec<char>>()
            .chunks(piece)
            .map(|chars| {
                responses_event(
                    kind,
                    serde_json::json!({
                        "item_id": item,
                        "output_index": 0,
                        "content_index": 0,
                        "delta": chars.iter().collect::<String>(),
                    }),
                )
            })
            .collect()
    }

    fn run_responses(
        stream: &str,
        chunk: usize,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<String, RewriteError> {
        let mut rewriter = ResponseRewriter::new(Format::Responses.codec(), true);
        let mut out = Vec::new();
        for part in stream.as_bytes().chunks(chunk) {
            out.extend(rewriter.push_chunk(part, keywords, key)?);
        }
        out.extend(rewriter.finish(keywords, key)?);
        Ok(String::from_utf8(out).expect("output is valid utf8"))
    }

    fn frames_of(output: &str, kind: &str) -> Vec<serde_json::Value> {
        output
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok())
            .filter(|frame| frame["type"] == kind)
            .collect()
    }

    fn joined_deltas(output: &str, kind: &str) -> String {
        frames_of(output, kind)
            .iter()
            .filter_map(|frame| frame["delta"].as_str())
            .collect()
    }

    const ADA: &str = "ada.9f3c21b7e4@example.com";

    #[test]
    fn responses_text_split_across_deltas_is_detokenized_in_every_frame_that_repeats_it() {
        let (policy, key) = default_policy_and_key();
        let text = format!("write to {} now", token_for(&policy, &key, ADA));
        let message = |text: &str| {
            serde_json::json!({
                "id": "msg_1",
                "type": "message",
                "content": [{"type": "output_text", "text": text}]
            })
        };
        let stream = [
            responses_deltas("response.output_text.delta", "msg_1", &text, 3),
            responses_event(
                "response.output_text.done",
                serde_json::json!({"item_id": "msg_1", "content_index": 0, "text": text}),
            ),
            responses_event(
                "response.content_part.done",
                serde_json::json!({"item_id": "msg_1", "part": {"type": "output_text", "text": text}}),
            ),
            responses_event(
                "response.output_item.done",
                serde_json::json!({"item": message(&text)}),
            ),
            responses_event(
                "response.completed",
                serde_json::json!({"response": {"id": "resp_1", "output": [message(&text)]}}),
            ),
        ]
        .concat();

        let out = run_responses(&stream, 7, &[], &key).unwrap();

        let expected = format!("write to {ADA} now");
        assert_eq!(joined_deltas(&out, "response.output_text.delta"), expected);
        let done = &frames_of(&out, "response.output_text.done")[0];
        assert_eq!(done["text"], expected);
        let part = &frames_of(&out, "response.content_part.done")[0];
        assert_eq!(part["part"]["text"], expected);
        let item = &frames_of(&out, "response.output_item.done")[0];
        assert_eq!(item["item"]["content"][0]["text"], expected);
        let completed = &frames_of(&out, "response.completed")[0];
        assert_eq!(
            completed["response"]["output"][0]["content"][0]["text"],
            expected
        );
        assert!(
            !out.contains("TOKEN_"),
            "no token may reach the harness: {out}"
        );
    }

    #[test]
    fn responses_tool_arguments_stay_valid_json_in_deltas_and_in_the_done_frames() {
        let policy = secret_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let plaintext = "BEGIN\"x\ny\\zEND";
        let token = token_for(&policy, &key, plaintext);
        let arguments = serde_json::json!({"content": token}).to_string();
        let call = |arguments: &str| serde_json::json!({"id": "fc_1", "type": "function_call", "call_id": "call_1", "arguments": arguments});
        let stream = [
            responses_deltas(
                "response.function_call_arguments.delta",
                "fc_1",
                &arguments,
                4,
            ),
            responses_event(
                "response.function_call_arguments.done",
                serde_json::json!({"item_id": "fc_1", "arguments": arguments}),
            ),
            responses_event(
                "response.output_item.done",
                serde_json::json!({"item": call(&arguments)}),
            ),
            responses_event(
                "response.completed",
                serde_json::json!({"response": {"output": [call(&arguments)]}}),
            ),
        ]
        .concat();

        let out = run_responses(&stream, 64 * 1024, &[], &key).unwrap();

        let from_deltas = joined_deltas(&out, "response.function_call_arguments.delta");
        let reassembled: serde_json::Value = serde_json::from_str(&from_deltas).unwrap();
        assert_eq!(reassembled["content"], plaintext);
        let in_frame = |frame: &serde_json::Value| -> serde_json::Value {
            serde_json::from_str(frame.as_str().unwrap()).unwrap()
        };
        let done = &frames_of(&out, "response.function_call_arguments.done")[0];
        assert_eq!(in_frame(&done["arguments"])["content"], plaintext);
        let item = &frames_of(&out, "response.output_item.done")[0];
        assert_eq!(in_frame(&item["item"]["arguments"])["content"], plaintext);
        let completed = &frames_of(&out, "response.completed")[0];
        assert_eq!(
            in_frame(&completed["response"]["output"][0]["arguments"])["content"],
            plaintext
        );
    }

    #[test]
    fn responses_reasoning_text_and_summary_are_detokenized_in_deltas_and_done_frames() {
        let (policy, key) = default_policy_and_key();
        let text = format!("note {}", token_for(&policy, &key, ADA));
        let stream = [
            responses_deltas("response.reasoning_text.delta", "rs_1", &text, 3),
            responses_event(
                "response.reasoning_text.done",
                serde_json::json!({"item_id": "rs_1", "content_index": 0, "text": text}),
            ),
            responses_deltas("response.reasoning_summary_text.delta", "rs_1", &text, 3),
            responses_event(
                "response.reasoning_summary_text.done",
                serde_json::json!({"item_id": "rs_1", "summary_index": 0, "text": text}),
            ),
        ]
        .concat();

        let out = run_responses(&stream, 64 * 1024, &[], &key).unwrap();

        let expected = format!("note {ADA}");
        assert_eq!(
            joined_deltas(&out, "response.reasoning_text.delta"),
            expected
        );
        assert_eq!(
            frames_of(&out, "response.reasoning_text.done")[0]["text"],
            expected
        );
        assert_eq!(
            joined_deltas(&out, "response.reasoning_summary_text.delta"),
            expected
        );
        assert_eq!(
            frames_of(&out, "response.reasoning_summary_text.done")[0]["text"],
            expected
        );
    }

    #[test]
    fn responses_custom_tool_input_deltas_are_rewritten_like_any_other_text_stream() {
        let (policy, key) = default_policy_and_key();
        let text = format!("patch {}", token_for(&policy, &key, ADA));
        let stream = responses_deltas("response.custom_tool_call_input.delta", "ctc_1", &text, 3);

        let out = run_responses(&stream, 64 * 1024, &[], &key).unwrap();

        assert_eq!(
            joined_deltas(&out, "response.custom_tool_call_input.delta"),
            format!("patch {ADA}")
        );
    }

    #[test]
    fn responses_keyword_alias_is_unmasked_in_deltas_and_in_the_final_frame() {
        let policy = keyword_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = [
            responses_deltas(
                "response.output_text.delta",
                "msg_1",
                "Meet Brandex today",
                2,
            ),
            responses_event(
                "response.completed",
                serde_json::json!({"response": {"instructions": "Work for Brandex", "output": []}}),
            ),
        ]
        .concat();

        let out = run_responses(&stream, 64 * 1024, policy.keywords(), &key).unwrap();

        assert_eq!(
            joined_deltas(&out, "response.output_text.delta"),
            "Meet Coca-Cola today"
        );
        let completed = &frames_of(&out, "response.completed")[0];
        assert_eq!(completed["response"]["instructions"], "Work for Coca-Cola");
    }

    #[test]
    fn responses_protocol_fields_are_never_rewritten() {
        let policy = keyword_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = responses_event(
            "response.output_item.done",
            serde_json::json!({"item": {
                "id": "rs_Brandex",
                "type": "reasoning",
                "encrypted_content": "gAAAABrandexgAAAA",
                "summary": [{"type": "summary_text", "text": "Brandex"}]
            }}),
        );

        let out = run_responses(&stream, 64 * 1024, policy.keywords(), &key).unwrap();

        let item = &frames_of(&out, "response.output_item.done")[0]["item"];
        assert_eq!(item["id"], "rs_Brandex");
        assert_eq!(item["encrypted_content"], "gAAAABrandexgAAAA");
        assert_eq!(item["summary"][0]["text"], "Coca-Cola");
    }

    #[test]
    fn responses_frames_without_text_to_rewrite_pass_through_byte_exact() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = concat!(
            "event: response.created\r\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"usage\":null}}\r\n\r\n",
            ": keep-alive\n\n",
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"msg_1\",\"type\":\"message\"}}\n\n",
            "data: [DONE]\n\n",
        );

        let out = run_responses(stream, 7, &[], &key).unwrap();

        assert_eq!(out, stream);
    }

    #[test]
    fn responses_held_tail_is_flushed_before_the_done_frame_of_its_item() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let stream = [
            responses_deltas("response.output_text.delta", "msg_1", "tail [EMAIL:TOK", 64),
            responses_event(
                "response.output_text.done",
                serde_json::json!({"item_id": "msg_1", "text": "tail [EMAIL:TOK"}),
            ),
        ]
        .concat();

        let out = run_responses(&stream, 64 * 1024, &[], &key).unwrap();

        let held = out.find("[EMAIL:TOK").unwrap();
        let done = out.find("response.output_text.done").unwrap();
        assert!(
            held < done,
            "the held tail must precede the done frame: {out}"
        );
    }

    #[test]
    fn responses_audio_transcript_is_rewritten_but_audio_bytes_pass_through() {
        let policy = keyword_policy();
        let key = EngineKey::from_bytes([9u8; 32]);
        let audio = responses_event(
            "response.audio.delta",
            serde_json::json!({"delta": "QnJhbmRleA==Brandex"}),
        );
        let stream = [
            audio.clone(),
            responses_deltas(
                "response.audio.transcript.delta",
                "msg_1",
                "say Brandex",
                64,
            ),
        ]
        .concat();

        let out = run_responses(&stream, 64 * 1024, policy.keywords(), &key).unwrap();

        assert!(out.starts_with(&audio));
        assert_eq!(
            joined_deltas(&out, "response.audio.transcript.delta"),
            "say Coca-Cola"
        );
    }

    #[test]
    fn responses_items_streaming_at_once_are_rewritten_independently() {
        let (policy, key) = default_policy_and_key();
        let first = token_for(&policy, &key, "ada.0a1b2c3d4e@example.com");
        let second = token_for(&policy, &key, "bob.5f6a7b8c9d@example.com");
        let a = responses_deltas(
            "response.output_text.delta",
            "msg_a",
            &format!("a {first} b"),
            3,
        );
        let b = responses_deltas(
            "response.output_text.delta",
            "msg_b",
            &format!("c {second} d"),
            3,
        );
        let (a, b): (Vec<&str>, Vec<&str>) = (
            a.split_inclusive("\n\n").collect(),
            b.split_inclusive("\n\n").collect(),
        );
        let mut stream = String::new();
        for i in 0..a.len().max(b.len()) {
            stream.push_str(a.get(i).copied().unwrap_or(""));
            stream.push_str(b.get(i).copied().unwrap_or(""));
        }

        let out = run_responses(&stream, 64 * 1024, &[], &key).unwrap();

        let text_of = |item: &str| -> String {
            frames_of(&out, "response.output_text.delta")
                .iter()
                .filter(|frame| frame["item_id"] == item)
                .filter_map(|frame| frame["delta"].as_str())
                .collect()
        };
        assert_eq!(text_of("msg_a"), "a ada.0a1b2c3d4e@example.com b");
        assert_eq!(text_of("msg_b"), "c bob.5f6a7b8c9d@example.com d");
    }

    #[test]
    fn responses_corrupted_token_in_a_done_frame_aborts_the_stream() {
        let (policy, key) = default_policy_and_key();
        let mut bytes = token_for(&policy, &key, ADA).into_bytes();
        let pos = bytes.len() - 5;
        bytes[pos] = if bytes[pos] == b'A' { b'B' } else { b'A' };
        let corrupted = String::from_utf8(bytes).unwrap();
        let stream = responses_event(
            "response.output_text.done",
            serde_json::json!({"item_id": "msg_1", "text": corrupted}),
        );

        let result = run_responses(&stream, 64 * 1024, &[], &key);

        assert!(matches!(result, Err(RewriteError::Detokenize(_))));
    }

    #[test]
    fn responses_synthesized_event_line_mirrors_upstream_style() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, ADA);
        let bare = format!(
            "data: {}\n\n",
            serde_json::json!({"type": "response.output_text.delta", "item_id": "m", "delta": token})
        );

        let out = run_responses(&bare, 64 * 1024, &[], &key).unwrap();

        assert!(
            !out.contains("event:"),
            "bare data: streams must not grow event names: {out}"
        );
        assert_eq!(joined_deltas(&out, "response.output_text.delta"), ADA);
    }

    #[test]
    fn responses_a_token_split_by_a_frame_between_two_deltas_is_still_detokenized() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, ADA);
        let (first, second) = token.split_at(token.len() / 2);
        let delta = |text: &str| {
            responses_event(
                "response.output_text.delta",
                serde_json::json!({"item_id": "msg_1", "content_index": 0, "delta": text}),
            )
        };
        let stream = [
            delta(&format!("mail {first}")),
            responses_event(
                "response.output_text.annotation.added",
                serde_json::json!({"item_id": "msg_1", "content_index": 0, "annotation_index": 0, "annotation": {"type": "url_citation"}}),
            ),
            delta(&format!("{second} now")),
            responses_event(
                "response.output_text.done",
                serde_json::json!({"item_id": "msg_1", "content_index": 0, "text": "x"}),
            ),
        ]
        .concat();

        let out = run_responses(&stream, 64 * 1024, &[], &key).unwrap();

        assert_eq!(
            joined_deltas(&out, "response.output_text.delta"),
            format!("mail {ADA} now")
        );
        assert!(!out.contains("TOKEN_"), "{out}");
    }

    #[test]
    fn responses_streams_that_keep_a_tail_held_are_capped_and_fail_closed() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut rewriter = ResponseRewriter::new(Format::Responses.codec(), true);
        let mut result = Ok(Vec::new());
        for item in 0..5000 {
            let frame = responses_event(
                "response.output_text.delta",
                serde_json::json!({"item_id": format!("msg_{item}"), "delta": "[EMAIL:TOK"}),
            );
            result = rewriter.push_chunk(frame.as_bytes(), &[], &key);
            if result.is_err() {
                break;
            }
        }

        assert!(matches!(result, Err(RewriteError::Oversized)));
    }

    #[test]
    fn responses_streams_that_release_their_text_hold_nothing_afterwards() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut rewriter = ResponseRewriter::new(Format::Responses.codec(), true);
        for item in 0..5000 {
            let frame = responses_event(
                "response.output_text.delta",
                serde_json::json!({"item_id": format!("msg_{item}"), "delta": "plain"}),
            );
            rewriter.push_chunk(frame.as_bytes(), &[], &key).unwrap();
        }

        assert!(rewriter.finish(&[], &key).unwrap().is_empty());
    }

    #[test]
    fn responses_held_text_of_large_frames_counts_towards_the_cap() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut rewriter = ResponseRewriter::new(Format::Responses.codec(), true);
        let padding = "x".repeat(40_000);
        let mut result = Ok(Vec::new());
        for item in 0..256 {
            let frame = responses_event(
                "response.output_text.delta",
                serde_json::json!({"item_id": format!("msg_{item}"), "delta": "[EMAIL:TOK", "padding": padding}),
            );
            result = rewriter.push_chunk(frame.as_bytes(), &[], &key);
            if result.is_err() {
                break;
            }
        }

        assert!(matches!(result, Err(RewriteError::Oversized)));
    }

    #[test]
    fn responses_every_done_frame_of_an_item_releases_its_held_text() {
        let (policy, key) = default_policy_and_key();
        let token = token_for(&policy, &key, ADA);
        let (first, _) = token.split_at(token.len() / 2);
        let done_frames = [
            serde_json::json!({"type": "response.output_item.done", "output_index": 0, "item": {"id": "msg_1", "type": "message"}}),
            serde_json::json!({"type": "response.content_part.done", "item_id": "msg_1", "content_index": 0, "part": {"type": "output_text", "text": "x"}}),
            serde_json::json!({"type": "response.output_text.done", "item_id": "msg_1", "content_index": 0, "text": "x"}),
            serde_json::json!({"type": "response.output_text.done", "content_index": 0, "text": "x"}),
        ];
        for done in done_frames {
            let kind = done["type"].as_str().unwrap().to_string();
            let mut rewriter = ResponseRewriter::new(Format::Responses.codec(), true);
            let delta = responses_event(
                "response.output_text.delta",
                serde_json::json!({"item_id": "msg_1", "content_index": 0, "delta": format!("mail {first}")}),
            );
            let before = rewriter
                .push_chunk(delta.as_bytes(), policy.keywords(), &key)
                .unwrap();
            let frame = format!("data: {done}\n\n");
            let after = rewriter
                .push_chunk(frame.as_bytes(), policy.keywords(), &key)
                .unwrap();

            assert!(!String::from_utf8(before).unwrap().contains(first));
            assert!(
                String::from_utf8(after).unwrap().contains(first),
                "{kind} must release the held text"
            );
        }
    }
}
