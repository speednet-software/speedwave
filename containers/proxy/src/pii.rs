//! Native PII engine state (ADR-073 F4): fail-closed load at startup, scans the roots the
//! request's codec names before every forward using the same crate the hub wraps in wasm.

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use crate::codec::{Codec, LeafClass, RootKind};
use rand::RngCore;
use speedwave_pii_engine::{
    alias_json, collect_string_leaves, collect_string_leaves_with_keys, compile_policy_v3,
    default_policy_json, detokenize_text, detokenize_text_with, incomplete_token_span_start,
    scan_json, scan_json_with_external, unalias_text_preserving_tokens,
    unalias_text_preserving_tokens_with, CompiledKeyword, CompiledPolicy, Detection,
    DetokenizeError, EngineKey, ExternalSpan, ScanError,
};

const READ_ATTEMPTS: u32 = 20;
const READ_RETRY_DELAY: Duration = Duration::from_millis(250);

/// Loaded PII engine state: ready to scan, or a fatal load error. `Failed` is surfaced by
/// every scanned request as a 5xx: never a silent fallback to an unscanned forward.
pub enum PiiEngineState {
    Ready {
        policy: CompiledPolicy,
        key: EngineKey,
    },
    Failed(String),
}

/// Loads the engine from `POLICY_FILE` (+ sibling `key` file) when set, else the compiled-in
/// default policy with an ephemeral per-process key (dev / no-`POLICY_FILE` mode).
pub fn load_engine_state() -> std::sync::Arc<PiiEngineState> {
    std::sync::Arc::new(load_engine_state_from_env(
        std::env::var("POLICY_FILE").ok(),
    ))
}

fn load_engine_state_from_env(policy_file: Option<String>) -> PiiEngineState {
    match policy_file {
        Some(path) => load_from_file(Path::new(&path), READ_ATTEMPTS, READ_RETRY_DELAY),
        None => default_state(),
    }
}

fn default_state() -> PiiEngineState {
    match compile_policy_v3(&default_policy_json()) {
        Ok(policy) => PiiEngineState::Ready {
            policy,
            key: ephemeral_key(),
        },
        Err(e) => PiiEngineState::Failed(format!("default policy failed to compile: {e}")),
    }
}

/// 32 random bytes per process: only reached when `POLICY_FILE` is unset (dev/fail-safe);
/// production always supplies a persistent key via `POLICY_FILE`'s sibling `key` file.
fn ephemeral_key() -> EngineKey {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    EngineKey::from_bytes(bytes)
}

/// Reads and compiles `policy_file` plus its sibling `key` file; any failure is `Failed`, never a
/// silent default.
fn load_from_file(policy_file: &Path, attempts: u32, delay: Duration) -> PiiEngineState {
    let policy_json = match read_retrying_not_found(policy_file, attempts, delay) {
        Ok(s) => s,
        Err(e) => {
            return PiiEngineState::Failed(format!(
                "reading policy file '{}': {e}",
                policy_file.display()
            ))
        }
    };
    let policy = match compile_policy_v3(&policy_json) {
        Ok(p) => p,
        Err(e) => {
            return PiiEngineState::Failed(format!(
                "compiling policy file '{}': {e}",
                policy_file.display()
            ))
        }
    };
    let Some(key_path) = policy_file.parent().map(|p| p.join("key")) else {
        return PiiEngineState::Failed(format!(
            "policy file '{}' has no parent directory",
            policy_file.display()
        ));
    };
    let key_hex = match read_retrying_not_found(&key_path, attempts, delay) {
        Ok(s) => s,
        Err(e) => {
            return PiiEngineState::Failed(format!(
                "reading policy key '{}': {e}",
                key_path.display()
            ))
        }
    };
    match EngineKey::from_hex(key_hex.trim()) {
        Ok(key) => PiiEngineState::Ready { policy, key },
        Err(e) => {
            PiiEngineState::Failed(format!("decoding policy key '{}': {e}", key_path.display()))
        }
    }
}

fn read_retrying_not_found(path: &Path, attempts: u32, delay: Duration) -> std::io::Result<String> {
    let mut attempt = 1;
    loop {
        match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && attempt < attempts => {
                attempt += 1;
                std::thread::sleep(delay);
            }
            result => return result,
        }
    }
}

/// Merges one scan call's detections into a per-(category, action) running aggregate.
fn merge_detections(agg: &mut Vec<Detection>, more: Vec<Detection>) {
    for d in more {
        if let Some(existing) = agg
            .iter_mut()
            .find(|e| e.category == d.category && e.action == d.action)
        {
            existing.count += d.count;
        } else {
            agg.push(d);
        }
    }
}

/// Rule and host-detector (NER) detection aggregates of one request scan.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct ScanReport {
    pub detections: Vec<Detection>,
    pub external: Vec<Detection>,
}

pub fn collect_scan_leaves(codec: &dyn Codec, body: &serde_json::Value) -> Vec<String> {
    let mut leaves = Vec::new();
    for root in codec.scan_roots(body) {
        let Some(subtree) = body.pointer(&root.pointer) else {
            continue;
        };
        let mut subtree = subtree.clone();
        take_opaque(&mut subtree, codec.opaque_keys());
        decode_json_leaves(codec, &mut subtree);
        match root.kind {
            RootKind::Instructions => {
                leaves.extend(
                    collect_string_leaves(&subtree)
                        .iter()
                        .map(|_| String::new()),
                );
            }
            RootKind::Conversation => leaves.extend(
                collect_string_leaves_with_keys(&subtree)
                    .into_iter()
                    .map(|leaf| match leaf.key {
                        Some(key) if codec.non_prose_keys().contains(&key) => String::new(),
                        _ => leaf.text.to_string(),
                    }),
            ),
        }
    }
    leaves
}

pub fn scan_request_with_external(
    codec: &dyn Codec,
    policy: &CompiledPolicy,
    key: &EngineKey,
    body: &mut serde_json::Value,
    external: Option<Vec<Vec<ExternalSpan>>>,
) -> Result<ScanReport, ScanError> {
    let mut report = ScanReport::default();
    let mut lists = external.map(std::collections::VecDeque::from);
    let mut scan_subtree =
        |subtree: &mut serde_json::Value, report: &mut ScanReport| -> Result<(), ScanError> {
            match lists.as_mut() {
                None => merge_detections(&mut report.detections, scan_json(policy, key, subtree)?),
                Some(queue) => {
                    let wanted = collect_string_leaves(subtree).len();
                    let taken: Vec<Vec<ExternalSpan>> =
                        queue.drain(..wanted.min(queue.len())).collect();
                    let outcome = scan_json_with_external(policy, key, subtree, &taken)?;
                    merge_detections(&mut report.detections, outcome.detections);
                    merge_detections(&mut report.external, outcome.external_detections);
                }
            }
            mask_keywords(subtree, policy.keywords());
            Ok(())
        };
    for root in codec.scan_roots(body) {
        if let Some(subtree) = body.pointer_mut(&root.pointer) {
            let held = take_opaque(subtree, codec.opaque_keys());
            let encoded = decode_json_leaves(codec, subtree);
            scan_subtree(subtree, &mut report)?;
            encode_json_leaves(codec, subtree, encoded);
            restore_opaque(subtree, codec.opaque_keys(), held);
        }
    }
    Ok(report)
}

fn take_opaque(value: &mut serde_json::Value, keys: &[&str]) -> VecDeque<String> {
    let mut held = VecDeque::new();
    swap_opaque(value, keys, &mut |text| {
        held.push_back(std::mem::take(text))
    });
    held
}

fn restore_opaque(value: &mut serde_json::Value, keys: &[&str], mut held: VecDeque<String>) {
    swap_opaque(value, keys, &mut |text| {
        if let Some(original) = held.pop_front() {
            *text = original;
        }
    });
}

fn swap_opaque(value: &mut serde_json::Value, keys: &[&str], swap: &mut impl FnMut(&mut String)) {
    if keys.is_empty() {
        return;
    }
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                match child {
                    serde_json::Value::String(text) if keys.contains(&key.as_str()) => swap(text),
                    _ => swap_opaque(child, keys, swap),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                swap_opaque(item, keys, swap);
            }
        }
        _ => {}
    }
}

struct DecodedLeaf {
    original: String,
    value: serde_json::Value,
}

fn decode_json_leaves(
    codec: &dyn Codec,
    value: &mut serde_json::Value,
) -> VecDeque<Option<DecodedLeaf>> {
    let mut encoded = VecDeque::new();
    visit_json_leaves(codec, value, &mut |leaf| {
        let decoded = leaf.as_str().and_then(|text| {
            serde_json::from_str::<serde_json::Value>(text)
                .ok()
                .map(|decoded| (text.to_string(), decoded))
        });
        let is_decoded = decoded.is_some();
        encoded.push_back(decoded.map(|(original, decoded)| {
            *leaf = serde_json::Value::Array(
                scan_texts(&decoded)
                    .into_iter()
                    .map(serde_json::Value::String)
                    .collect(),
            );
            DecodedLeaf {
                original,
                value: decoded,
            }
        }));
        is_decoded
    });
    encoded
}

fn encode_json_leaves(
    codec: &dyn Codec,
    value: &mut serde_json::Value,
    mut encoded: VecDeque<Option<DecodedLeaf>>,
) {
    visit_json_leaves(codec, value, &mut |leaf| {
        let Some(decoded) = encoded.pop_front().flatten() else {
            return false;
        };
        let mut scanned: VecDeque<String> = leaf
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        let rebuilt = rebuild_scanned(&decoded.value, &mut scanned);
        let text = if rebuilt == decoded.value {
            decoded.original
        } else {
            rebuilt.to_string()
        };
        *leaf = serde_json::Value::String(text);
        true
    });
}

fn scan_texts(value: &serde_json::Value) -> Vec<String> {
    let mut texts = Vec::new();
    push_scan_texts(value, &mut texts);
    texts
}

fn push_scan_texts(value: &serde_json::Value, texts: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => texts.push(text.clone()),
        serde_json::Value::Number(number) => texts.push(number.to_string()),
        serde_json::Value::Array(items) => {
            for item in items {
                push_scan_texts(item, texts);
            }
        }
        serde_json::Value::Object(map) => {
            for (name, child) in map {
                texts.push(name.clone());
                push_scan_texts(child, texts);
            }
        }
        serde_json::Value::Bool(_) | serde_json::Value::Null => {}
    }
}

fn rebuild_scanned(value: &serde_json::Value, scanned: &mut VecDeque<String>) -> serde_json::Value {
    match value {
        serde_json::Value::String(_) => {
            serde_json::Value::String(scanned.pop_front().unwrap_or_default())
        }
        serde_json::Value::Number(number) => match scanned.pop_front() {
            Some(text) if text == number.to_string() => value.clone(),
            Some(text) => serde_json::Value::String(text),
            None => value.clone(),
        },
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .iter()
                .map(|item| rebuild_scanned(item, scanned))
                .collect(),
        ),
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(name, child)| {
                    let name = scanned.pop_front().unwrap_or_else(|| name.clone());
                    (name, rebuild_scanned(child, scanned))
                })
                .collect(),
        ),
        serde_json::Value::Bool(_) | serde_json::Value::Null => value.clone(),
    }
}

fn visit_json_leaves(
    codec: &dyn Codec,
    value: &mut serde_json::Value,
    visit: &mut impl FnMut(&mut serde_json::Value) -> bool,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                let visited = codec.leaf_class(Some(key)) == LeafClass::Json && visit(child);
                if !visited {
                    visit_json_leaves(codec, child, visit);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                visit_json_leaves(codec, item, visit);
            }
        }
        _ => {}
    }
}

/// Masks every configured keyword to its alias across `value`'s string leaves, case-pattern
/// preserving via the engine's `alias_json`. A no-op when `keywords` is empty.
fn mask_keywords(value: &mut serde_json::Value, keywords: &[CompiledKeyword]) {
    for keyword in keywords {
        let fields_modified = alias_json(value, keyword);
        if fields_modified > 0 {
            log::debug!(
                "keyword mask: alias='{}' fields_modified={fields_modified}",
                keyword.alias
            );
        }
    }
}

/// Longest plausible PII token span held back at the tail of the streaming rewrite buffer:
/// `[` + a generous category id + `:TOKEN_` + base64url(AES-SIV ciphertext) + `]`. Built-in
/// categories (email, phone, IBAN, card, API key) top out well under 1 KiB; a custom rule
/// pattern matching an exceptionally long value (design doc has no upper bound on match
/// length) can still exceed this and would then surface as an undecrypted literal span
/// rather than a cleartext leak (see `ResponseRewriteBuffer` docs) — a practical bound, not
/// a mathematical guarantee.
const MAX_TOKEN_SPAN_LEN: usize = 4096;

/// Unmasks every configured keyword (alias → match) across `text`, skipping any already-
/// formed PII token span so a coincidental alias-shaped substring inside a token's
/// ciphertext is never touched. Mirrors `mask_keywords`; a no-op when `keywords` is empty.
pub fn unmask_keywords_text(text: &str, keywords: &[CompiledKeyword]) -> String {
    let mut result = text.to_string();
    for keyword in keywords {
        let unmasked = unalias_text_preserving_tokens(
            &result,
            &keyword.match_text,
            &keyword.alias,
            keyword.case_sensitive,
        );
        if unmasked != result {
            log::debug!("keyword unmask: alias='{}'", keyword.alias);
        }
        result = unmasked;
    }
    result
}

/// Full inbound response rewrite (design doc §5.1, §7.2/§7.3): keywords unmasked first
/// (alias → match), then PII token spans decrypted — the inverse of `scan_request_with_external`'s
/// tokenize-then-mask order. Fail-closed: a token failing SIV verification is an `Err`,
/// never a silent pass-through of the literal span.
pub fn unmask_and_detokenize_response(
    text: &str,
    keywords: &[CompiledKeyword],
    key: &EngineKey,
) -> Result<String, DetokenizeError> {
    let unmasked = unmask_keywords_text(text, keywords);
    detokenize_text(key, &unmasked)
}

/// Largest byte index `<= at` that lands on a UTF-8 character boundary of `s`.
fn floor_char_boundary(s: &str, at: usize) -> usize {
    let mut idx = at.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Longest prefix of `text` that no potential token span or keyword alias can straddle:
/// transforming the prefix and the tail (plus any future text) independently equals one
/// whole-text pass. Typical text has no viable tail, so streaming adds no latency.
pub fn safe_prefix_len(text: &str, keywords: &[CompiledKeyword]) -> usize {
    let mut safe = text.len();
    if let Some(start) = incomplete_token_span_start(text) {
        if text.len() - start <= MAX_TOKEN_SPAN_LEN {
            safe = safe.min(start);
        }
    }
    for keyword in keywords {
        safe = safe.min(alias_prefix_start(
            text,
            &keyword.alias,
            keyword.case_sensitive,
        ));
    }
    floor_char_boundary(text, safe)
}

/// Earliest byte offset whose suffix is a PROPER prefix of `alias` (a complete alias is
/// replaceable now and never held); `text.len()` when no suffix qualifies.
fn alias_prefix_start(text: &str, alias: &str, case_sensitive: bool) -> usize {
    let alias_chars: Vec<char> = alias.chars().collect();
    if alias_chars.len() < 2 {
        return text.len();
    }
    let positions: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    let window = positions.len().saturating_sub(alias_chars.len() - 1);
    for &pos in &positions[window..] {
        if suffix_is_proper_alias_prefix(&text[pos..], &alias_chars, case_sensitive) {
            return pos;
        }
    }
    text.len()
}

/// True when `tail` is a non-empty proper prefix of the alias, honoring case sensitivity.
fn suffix_is_proper_alias_prefix(tail: &str, alias_chars: &[char], case_sensitive: bool) -> bool {
    let tail_chars: Vec<char> = tail.chars().collect();
    if tail_chars.is_empty() || tail_chars.len() >= alias_chars.len() {
        return false;
    }
    tail_chars.iter().zip(alias_chars).all(|(&t, &a)| {
        if case_sensitive {
            t == a
        } else {
            t.eq_ignore_ascii_case(&a)
        }
    })
}

fn json_string_escape(s: &str) -> String {
    let quoted = serde_json::Value::String(s.to_string()).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

pub fn unmask_and_detokenize_json_fragment(
    text: &str,
    keywords: &[CompiledKeyword],
    key: &EngineKey,
) -> Result<String, DetokenizeError> {
    let mut result = text.to_string();
    for keyword in keywords {
        result = unalias_text_preserving_tokens_with(
            &result,
            &keyword.match_text,
            &keyword.alias,
            keyword.case_sensitive,
            &json_string_escape,
        );
    }
    detokenize_text_with(key, &result, &json_string_escape)
}

/// Accumulates a non-SSE response body and rewrites it once at stream end. SSE responses go
/// through the event-aware rewriter instead (`rewrite::SseRewriter`); a whole JSON body is
/// only parseable complete, so buffering it avoids splitting a match at an arbitrary cut.
#[derive(Default)]
pub struct ResponseRewriteBuffer {
    buffer: Vec<u8>,
}

impl ResponseRewriteBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `chunk`; all output is deferred to [`Self::finish`]. Callers bound the total
    /// buffered size (`rewrite::ResponseRewriter` enforces the cap and fails closed).
    pub fn push_chunk(&mut self, chunk: &[u8]) -> usize {
        self.buffer.extend_from_slice(chunk);
        self.buffer.len()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buffer
    }

    /// Transforms and returns the whole accumulated body (fail-closed on a bad token).
    pub fn finish(
        self,
        keywords: &[CompiledKeyword],
        key: &EngineKey,
    ) -> Result<Vec<u8>, DetokenizeError> {
        if self.buffer.is_empty() {
            return Ok(Vec::new());
        }
        let text = String::from_utf8_lossy(&self.buffer);
        let transformed = unmask_and_detokenize_response(&text, keywords, key)?;
        Ok(transformed.into_bytes())
    }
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
    use serde_json::json;
    use speedwave_pii_engine::DetectionAction;

    fn test_policy_and_key() -> (CompiledPolicy, EngineKey) {
        let policy = compile_policy_v3(&default_policy_json()).expect("default policy compiles");
        (policy, EngineKey::from_bytes([9u8; 32]))
    }

    fn scan_request(
        policy: &CompiledPolicy,
        key: &EngineKey,
        body: &mut serde_json::Value,
    ) -> Result<Vec<Detection>, ScanError> {
        scan_request_with_external(Format::Messages.codec(), policy, key, body, None)
            .map(|report| report.detections)
    }

    #[test]
    fn default_state_is_ready() {
        assert!(matches!(default_state(), PiiEngineState::Ready { .. }));
    }

    #[test]
    fn load_engine_state_from_env_none_is_ready_default() {
        assert!(matches!(
            load_engine_state_from_env(None),
            PiiEngineState::Ready { .. }
        ));
    }

    #[test]
    fn missing_policy_file_fails_closed() {
        let state = load_from_file(
            Path::new("/nonexistent/policy.json"),
            3,
            Duration::from_millis(1),
        );
        assert!(matches!(state, PiiEngineState::Failed(_)));
    }

    #[test]
    fn a_policy_file_that_appears_while_retrying_loads_ready() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::write(dir.path().join("key"), "ab".repeat(32)).unwrap();
        let late = path.clone();
        let staging = dir.path().join("policy.json.tmp");
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            std::fs::write(&staging, default_policy_json()).unwrap();
            std::fs::rename(&staging, &late).unwrap();
        });
        let state = load_from_file(&path, 200, Duration::from_millis(5));
        writer.join().unwrap();
        assert!(matches!(state, PiiEngineState::Ready { .. }));
    }

    #[test]
    fn a_read_error_other_than_not_found_is_not_retried() {
        let dir = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        let result = read_retrying_not_found(dir.path(), 50, Duration::from_millis(100));
        assert_ne!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn malformed_policy_json_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::write(&path, "not json").unwrap();
        assert!(matches!(
            load_from_file(&path, 1, Duration::ZERO),
            PiiEngineState::Failed(_)
        ));
    }

    #[test]
    fn missing_key_file_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::write(&path, default_policy_json()).unwrap();
        assert!(matches!(
            load_from_file(&path, 1, Duration::ZERO),
            PiiEngineState::Failed(_)
        ));
    }

    #[test]
    fn malformed_key_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::write(&path, default_policy_json()).unwrap();
        std::fs::write(dir.path().join("key"), "not-hex").unwrap();
        assert!(matches!(
            load_from_file(&path, 1, Duration::ZERO),
            PiiEngineState::Failed(_)
        ));
    }

    #[test]
    fn valid_policy_and_key_load_ready() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::write(&path, default_policy_json()).unwrap();
        std::fs::write(dir.path().join("key"), "ab".repeat(32)).unwrap();
        assert!(matches!(
            load_from_file(&path, 1, Duration::ZERO),
            PiiEngineState::Ready { .. }
        ));
    }

    #[test]
    fn scan_request_tokenizes_system_and_message_content() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({
            "model": "claude-x",
            "system": "Contact bob@example.com for details",
            "messages": [
                {"role": "user", "content": "Email me at alice@example.com"}
            ]
        });
        let detections = scan_request(&policy, &key, &mut body).unwrap();
        assert!(!body["system"].as_str().unwrap().contains("bob@example.com"));
        assert!(body["system"].as_str().unwrap().contains("[EMAIL:TOKEN_"));
        assert!(!body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("alice@example.com"));
        assert_eq!(
            body["model"], "claude-x",
            "protocol field must be untouched"
        );
        assert_eq!(
            body["messages"][0]["role"], "user",
            "role must be untouched"
        );
        let email = detections.iter().find(|d| d.category == "EMAIL").unwrap();
        assert_eq!(email.count, 2);
    }

    #[test]
    fn scan_request_scans_system_as_array_of_text_blocks() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({
            "system": [{"type": "text", "text": "contact dave@example.com for access"}],
            "messages": []
        });
        let detections = scan_request(&policy, &key, &mut body).unwrap();
        let text = body["system"][0]["text"].as_str().unwrap();
        assert!(!text.contains("dave@example.com"));
        assert!(text.contains("[EMAIL:TOKEN_"));
        assert_eq!(
            body["system"][0]["type"], "text",
            "block type must be untouched"
        );
        assert!(detections.iter().any(|d| d.category == "EMAIL"));
    }

    #[test]
    fn scan_request_scans_tool_result_content_blocks() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({
            "messages": [
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": "found carol@example.com"}
                ]}
            ]
        });
        let detections = scan_request(&policy, &key, &mut body).unwrap();
        let content = &body["messages"][0]["content"][0]["content"];
        assert!(!content.as_str().unwrap().contains("carol@example.com"));
        assert_eq!(body["messages"][0]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][0]["content"][0]["tool_use_id"], "toolu_1");
        assert!(detections.iter().any(|d| d.category == "EMAIL"));
    }

    #[test]
    fn scan_request_is_idempotent_for_already_tokenized_history() {
        let (policy, key) = test_policy_and_key();
        let mut first = json!({"messages": [{"role": "user", "content": "dan@example.com"}]});
        let first_detections = scan_request(&policy, &key, &mut first).unwrap();
        assert_eq!(first_detections.len(), 1);

        let mut second = json!({
            "messages": [
                first["messages"][0].clone(),
                {"role": "user", "content": "erin@example.com"}
            ]
        });
        let second_detections = scan_request(&policy, &key, &mut second).unwrap();
        let email = second_detections
            .iter()
            .find(|d| d.category == "EMAIL")
            .unwrap();
        assert_eq!(
            email.count, 1,
            "only the new value must be counted, not the replayed token"
        );
        assert_eq!(
            second["messages"][0], first["messages"][0],
            "already-tokenized history must be untouched"
        );
    }

    #[test]
    fn scan_request_missing_system_and_messages_is_a_noop() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({"model": "claude-x", "max_tokens": 16});
        let detections = scan_request(&policy, &key, &mut body).unwrap();
        assert!(detections.is_empty());
        assert_eq!(body, json!({"model": "claude-x", "max_tokens": 16}));
    }

    #[test]
    fn scan_request_handles_a_large_history_without_panicking() {
        let (policy, key) = test_policy_and_key();
        let messages: Vec<_> = (0..2000)
            .map(|i| json!({"role": "user", "content": format!("row {i} contact user{i}@example.com")}))
            .collect();
        let mut body = json!({"messages": messages});
        let detections = scan_request(&policy, &key, &mut body).unwrap();
        let email = detections.iter().find(|d| d.category == "EMAIL").unwrap();
        assert_eq!(email.count, 2000);
    }

    #[test]
    fn merge_detections_sums_counts_across_calls() {
        let mut agg = vec![Detection {
            category: "EMAIL".into(),
            action: DetectionAction::Tokenized,
            count: 2,
        }];
        merge_detections(
            &mut agg,
            vec![Detection {
                category: "EMAIL".into(),
                action: DetectionAction::Tokenized,
                count: 3,
            }],
        );
        assert_eq!(agg.len(), 1);
        assert_eq!(agg[0].count, 5);
    }

    /// Builds a checksum-valid PESEL from a seed; digit runs are assembled at runtime so
    /// no fixture literal in this file matches a PII rule.
    fn generated_pesel(seed: u32) -> String {
        let weights = [1, 3, 7, 9, 1, 3, 7, 9, 1, 3];
        let base: Vec<u32> = (0..10).map(|i| (seed + 3 * i) % 10).collect();
        let sum: u32 = base.iter().zip(weights.iter()).map(|(d, w)| d * w).sum();
        let checksum = (10 - sum % 10) % 10;
        base.into_iter()
            .chain(std::iter::once(checksum))
            .map(|d| char::from_digit(d, 10).expect("single digit"))
            .collect()
    }

    #[test]
    fn scan_request_tokenizes_newline_separated_pesels_without_phone_overlap() {
        let (policy, key) = test_policy_and_key();
        let list = (0..4).map(generated_pesel).collect::<Vec<_>>().join("\n");
        let mut body = json!({"messages": [{"role": "user", "content": list}]});

        let detections = scan_request(&policy, &key, &mut body).unwrap();
        assert!(!detections.iter().any(|d| d.category == "PHONE_PL"));
        let pesel = detections.iter().find(|d| d.category == "PESEL").unwrap();
        assert_eq!(pesel.count, 4);

        let content = body["messages"][0]["content"].as_str().unwrap();
        let lines: Vec<&str> = content.split('\n').collect();
        assert_eq!(lines.len(), 4);
        for line in lines {
            assert!(
                line.starts_with("[PESEL:TOKEN_") && line.ends_with(']'),
                "each line must be exactly one PESEL token span"
            );
        }
    }

    fn policy_with_keyword(match_text: &str, alias: &str, case_sensitive: bool) -> CompiledPolicy {
        let json = format!(
            r#"{{
                "version": 3,
                "source": {{ "policies": [], "forced": [] }},
                "rules": [],
                "keywords": [
                    {{ "match": "{match_text}", "alias": "{alias}", "caseSensitive": {case_sensitive} }}
                ]
            }}"#
        );
        compile_policy_v3(&json).expect("policy with one keyword compiles")
    }

    fn policy_with_email_rule_and_keyword(
        match_text: &str,
        alias: &str,
        case_sensitive: bool,
    ) -> CompiledPolicy {
        let json = format!(
            r#"{{
                "version": 3,
                "source": {{ "policies": [], "forced": [] }},
                "rules": [
                    {{ "id": "EMAIL", "displayName": "E-mail", "patterns": ["[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\\.[a-zA-Z]{{2,}}"], "caseSensitive": true, "tokenize": true, "log": false }}
                ],
                "keywords": [
                    {{ "match": "{match_text}", "alias": "{alias}", "caseSensitive": {case_sensitive} }}
                ]
            }}"#
        );
        compile_policy_v3(&json).expect("policy with EMAIL rule and one keyword compiles")
    }

    #[test]
    fn scan_request_masks_keyword_in_system_field() {
        let policy = policy_with_keyword("Globex", "BigCorp", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({"system": "Acme purchased Globex today"});

        scan_request(&policy, &key, &mut body).unwrap();
        assert_eq!(body["system"], "Acme purchased BigCorp today");
    }

    #[test]
    fn scan_request_masks_keyword_case_insensitively_preserving_pattern() {
        let policy = policy_with_keyword("Coca-Cola", "Brandex", false);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({
            "messages": [{"role": "user", "content": "coca-cola is here"}]
        });

        scan_request(&policy, &key, &mut body).unwrap();
        assert_eq!(body["messages"][0]["content"], "brandex is here");
    }

    #[test]
    fn scan_request_masks_keyword_across_every_message() {
        let policy = policy_with_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({
            "messages": [
                {"role": "user", "content": "Use Coca-Cola API"},
                {"role": "assistant", "content": "OK, done"}
            ]
        });

        scan_request(&policy, &key, &mut body).unwrap();
        assert_eq!(body["messages"][0]["content"], "Use Brandex API");
        assert_eq!(body["messages"][1]["content"], "OK, done");
    }

    #[test]
    fn scan_request_keyword_masking_skips_non_string_leaves() {
        let policy = policy_with_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "Coca-Cola order", "index": 3, "cached": true, "note": null}
                ]
            }]
        });

        scan_request(&policy, &key, &mut body).unwrap();
        let block = &body["messages"][0]["content"][0];
        assert_eq!(block["text"], "Brandex order");
        assert_eq!(block["index"], 3);
        assert_eq!(block["cached"], true);
        assert!(block["note"].is_null());
    }

    #[test]
    fn scan_request_masks_multiple_keywords_in_one_field() {
        let json = r#"{
            "version": 3,
            "source": { "policies": [], "forced": [] },
            "rules": [],
            "keywords": [
                { "match": "Coca-Cola", "alias": "Brandex", "caseSensitive": true },
                { "match": "Sprite", "alias": "Mixer", "caseSensitive": true }
            ]
        }"#;
        let policy = compile_policy_v3(json).expect("policy with two keywords compiles");
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({"system": "Use Coca-Cola with Sprite"});

        scan_request(&policy, &key, &mut body).unwrap();
        assert_eq!(body["system"], "Use Brandex with Mixer");
    }

    #[test]
    fn scan_request_does_not_mask_keywords_in_protocol_fields() {
        let policy = policy_with_keyword("claude-x", "REDACTED", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({
            "model": "claude-x",
            "messages": [{"role": "claude-x", "content": "hello"}]
        });

        scan_request(&policy, &key, &mut body).unwrap();
        assert_eq!(body["model"], "claude-x");
        assert_eq!(body["messages"][0]["role"], "claude-x");
    }

    #[test]
    fn scan_request_protects_keyword_already_sealed_inside_a_tokenized_pii_value() {
        let policy = policy_with_email_rule_and_keyword("secretco", "Vendor", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({"system": "Contact admin@secretco.com about the merger"});

        scan_request(&policy, &key, &mut body).unwrap();
        let system = body["system"].as_str().unwrap();
        assert!(
            !system.contains("secretco"),
            "the keyword must not survive in cleartext once its containing value is tokenized"
        );
        assert!(
            !system.contains("Vendor"),
            "no alias substitution should fire: the keyword text is already gone by the time \
             the keyword pass runs"
        );
        assert!(system.contains("[EMAIL:TOKEN_"));
    }

    #[test]
    fn scan_request_keyword_masking_is_a_noop_with_no_keywords_configured() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({"system": "Use Coca-Cola with Sprite"});

        scan_request(&policy, &key, &mut body).unwrap();
        assert_eq!(body["system"], "Use Coca-Cola with Sprite");
    }

    fn email_token(policy: &CompiledPolicy, key: &EngineKey, value: &str) -> String {
        speedwave_pii_engine::scan_text(policy, key, value)
            .expect("scan succeeds")
            .text
    }

    #[test]
    fn unmask_keywords_text_reverses_mask_keywords() {
        let keywords = vec![CompiledKeyword {
            match_text: "Coca-Cola".to_string(),
            alias: "Brandex".to_string(),
            case_sensitive: true,
        }];
        assert_eq!(
            unmask_keywords_text("Use Brandex API", &keywords),
            "Use Coca-Cola API"
        );
    }

    #[test]
    fn unmask_keywords_text_is_noop_with_no_keywords() {
        assert_eq!(
            unmask_keywords_text("Use Brandex API", &[]),
            "Use Brandex API"
        );
    }

    #[test]
    fn unmask_keywords_text_applies_every_configured_keyword() {
        let keywords = vec![
            CompiledKeyword {
                match_text: "Coca-Cola".to_string(),
                alias: "Brandex".to_string(),
                case_sensitive: true,
            },
            CompiledKeyword {
                match_text: "Sprite".to_string(),
                alias: "Mixer".to_string(),
                case_sensitive: true,
            },
        ];
        assert_eq!(
            unmask_keywords_text("Use Brandex with Mixer", &keywords),
            "Use Coca-Cola with Sprite"
        );
    }

    #[test]
    fn unmask_keywords_text_skips_a_pii_token_spans_ciphertext() {
        let policy = policy_with_email_rule_and_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let token = email_token(&policy, &key, "bob@example.com");
        let text = format!("Brandex shipped {token}");

        let result = unmask_keywords_text(
            &text,
            &[CompiledKeyword {
                match_text: "Coca-Cola".to_string(),
                alias: "Brandex".to_string(),
                case_sensitive: true,
            }],
        );
        assert_eq!(result, format!("Coca-Cola shipped {token}"));
    }

    #[test]
    fn unmask_and_detokenize_response_reverses_scan_request_end_to_end() {
        let policy = policy_with_email_rule_and_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({"system": "Contact bob@example.com at Coca-Cola"});
        scan_request(&policy, &key, &mut body).unwrap();
        let masked_and_tokenized = body["system"].as_str().unwrap();
        assert!(masked_and_tokenized.contains("[EMAIL:TOKEN_"));
        assert!(masked_and_tokenized.contains("Brandex"));

        let restored =
            unmask_and_detokenize_response(masked_and_tokenized, policy.keywords(), &key)
                .expect("detokenize succeeds");
        assert_eq!(restored, "Contact bob@example.com at Coca-Cola");
    }

    #[test]
    fn unmask_and_detokenize_response_fails_closed_on_a_corrupted_token() {
        let (policy, key) = test_policy_and_key();
        let token = email_token(&policy, &key, "bob@example.com");
        let mut bytes = token.into_bytes();
        let pos = bytes.len() - 5;
        bytes[pos] = if bytes[pos] == b'A' { b'B' } else { b'A' };
        let corrupted = String::from_utf8(bytes).expect("still valid utf8");

        assert!(unmask_and_detokenize_response(&corrupted, &[], &key).is_err());
    }

    fn kw(match_text: &str, alias: &str, case_sensitive: bool) -> CompiledKeyword {
        CompiledKeyword {
            match_text: match_text.to_string(),
            alias: alias.to_string(),
            case_sensitive,
        }
    }

    #[test]
    fn safe_prefix_len_full_when_no_candidates() {
        let text = "plain text with no brackets";
        assert_eq!(
            safe_prefix_len(text, &[kw("Coca-Cola", "Brandex", true)]),
            text.len()
        );
    }

    #[test]
    fn safe_prefix_len_holds_incomplete_token_span_tail() {
        assert_eq!(safe_prefix_len("abc [EMAIL:TOK", &[]), 4);
        assert_eq!(safe_prefix_len("abc [", &[]), 4);
    }

    #[test]
    fn safe_prefix_len_holds_partial_alias_tail_case_insensitively() {
        let text = "say bRa";
        assert_eq!(
            safe_prefix_len(text, &[kw("Coca-Cola", "Brandex", false)]),
            4
        );
        assert_eq!(
            safe_prefix_len(text, &[kw("Coca-Cola", "Brandex", true)]),
            text.len()
        );
    }

    #[test]
    fn safe_prefix_len_does_not_hold_complete_alias_unless_prefix_of_longer_alias() {
        let text = "use Brand";
        assert_eq!(
            safe_prefix_len(text, &[kw("Coca-Cola", "Brand", true)]),
            text.len()
        );
        assert_eq!(
            safe_prefix_len(
                text,
                &[
                    kw("Coca-Cola", "Brand", true),
                    kw("Sprite", "Brandex", true)
                ]
            ),
            4
        );
    }

    #[test]
    fn safe_prefix_len_gives_up_beyond_max_token_span_len() {
        let text = format!("[EMAIL:TOKEN_{}", "a".repeat(MAX_TOKEN_SPAN_LEN + 10));
        assert_eq!(safe_prefix_len(&text, &[]), text.len());
    }

    fn policy_with_secret_rule() -> CompiledPolicy {
        let json = r#"{
            "version": 3,
            "source": { "policies": [], "forced": [] },
            "rules": [
                { "id": "SECRET", "displayName": "Secret", "patterns": ["(?s)BEGIN.+END"], "caseSensitive": true, "tokenize": true, "log": false }
            ],
            "keywords": []
        }"#;
        compile_policy_v3(json).expect("secret-rule policy compiles")
    }

    #[test]
    fn json_fragment_escapes_quote_backslash_newline_in_detokenized_plaintext() {
        let policy = policy_with_secret_rule();
        let key = EngineKey::from_bytes([9u8; 32]);
        let plaintext = "BEGIN\"x\ny\\zEND";
        let token = speedwave_pii_engine::scan_text(&policy, &key, plaintext)
            .expect("scan succeeds")
            .text;
        assert!(token.starts_with("[SECRET:TOKEN_"));

        let fragment = format!("{{\"content\": \"{token}\"}}");
        let out = unmask_and_detokenize_json_fragment(&fragment, &[], &key).expect("fragment ok");
        let parsed: serde_json::Value =
            serde_json::from_str(&out).expect("fragment must stay valid JSON");
        assert_eq!(parsed["content"], plaintext);
    }

    #[test]
    fn json_fragment_escapes_keyword_match_replacement() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let keywords = vec![kw("Line1\nLine2 \"Q\"", "Brandex", true)];

        let fragment = r#"{"note": "Brandex ships"}"#;
        let out = unmask_and_detokenize_json_fragment(fragment, &keywords, &key).expect("ok");
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed["note"], "Line1\nLine2 \"Q\" ships");
    }

    #[test]
    fn json_fragment_without_matches_is_identity() {
        let key = EngineKey::from_bytes([9u8; 32]);
        let fragment = r#"{"note": "nothing here"}"#;
        assert_eq!(
            unmask_and_detokenize_json_fragment(fragment, &[], &key).expect("ok"),
            fragment
        );
    }

    #[test]
    fn buffer_accumulates_chunks_and_emits_only_at_finish() {
        let mut buffer = ResponseRewriteBuffer::new();
        let key = EngineKey::from_bytes([9u8; 32]);

        assert_eq!(buffer.push_chunk(b"Hello "), 6);
        assert_eq!(buffer.push_chunk(b"world"), 11);

        let flushed = buffer.finish(&[], &key).unwrap();
        assert_eq!(flushed, b"Hello world");
    }

    #[test]
    fn buffer_finish_on_empty_buffer_is_empty() {
        let key = EngineKey::from_bytes([9u8; 32]);
        assert!(ResponseRewriteBuffer::new()
            .finish(&[], &key)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn buffer_detokenizes_a_token_split_across_two_push_chunk_calls_at_finish() {
        let (policy, key) = test_policy_and_key();
        let token = email_token(&policy, &key, "split.alice@example.com");
        let (first_half, second_half) = token.split_at(token.len() / 2);

        let mut buffer = ResponseRewriteBuffer::new();
        buffer.push_chunk(first_half.as_bytes());
        buffer.push_chunk(second_half.as_bytes());

        let flushed = buffer.finish(&[], &key).unwrap();
        assert_eq!(
            String::from_utf8(flushed).unwrap(),
            "split.alice@example.com"
        );
    }

    #[test]
    fn buffer_detokenizes_token_straddling_the_old_rolling_boundary() {
        let (policy, key) = test_policy_and_key();
        let token = email_token(&policy, &key, "straddle.bob@example.com");
        let (first_half, second_half) = token.split_at(token.len() / 2);
        let chunk1 = format!("{}{first_half}", "A".repeat(MAX_TOKEN_SPAN_LEN + 900));
        let chunk2 = format!("{second_half}{}", "B".repeat(50));

        let mut buffer = ResponseRewriteBuffer::new();
        buffer.push_chunk(chunk1.as_bytes());
        buffer.push_chunk(chunk2.as_bytes());

        let out = String::from_utf8(buffer.finish(&[], &key).unwrap()).unwrap();
        assert!(out.contains("straddle.bob@example.com"));
        assert!(!out.contains("TOKEN_"), "no literal token may leak");
    }

    #[test]
    fn buffer_unmasks_alias_straddling_the_old_rolling_boundary() {
        let policy = policy_with_email_rule_and_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let chunk1 = format!("{}Bran", "A".repeat(MAX_TOKEN_SPAN_LEN + 900));

        let mut buffer = ResponseRewriteBuffer::new();
        buffer.push_chunk(chunk1.as_bytes());
        buffer.push_chunk(b"dex done");

        let out = String::from_utf8(buffer.finish(policy.keywords(), &key).unwrap()).unwrap();
        assert!(
            out.ends_with("Coca-Cola done"),
            "got tail: {}",
            &out[out.len() - 30..]
        );
    }

    #[test]
    fn buffer_unmasks_keywords_before_detokenizing_at_finish() {
        let policy = policy_with_email_rule_and_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let original = "kw.carol@example.com works at Coca-Cola";
        let mut body = json!({ "system": original });
        scan_request(&policy, &key, &mut body).unwrap();
        let upstream_text = body["system"].as_str().unwrap().to_string();
        assert!(upstream_text.contains("Brandex"));
        assert!(upstream_text.contains("[EMAIL:TOKEN_"));

        let mut buffer = ResponseRewriteBuffer::new();
        buffer.push_chunk(upstream_text.as_bytes());
        let flushed = buffer.finish(policy.keywords(), &key).unwrap();
        assert_eq!(String::from_utf8(flushed).unwrap(), original);
    }

    #[test]
    fn buffer_propagates_detokenize_failure_and_never_emits_the_literal_token() {
        let (policy, key) = test_policy_and_key();
        let token = email_token(&policy, &key, "corrupt.dave@example.com");
        let mut bytes = token.into_bytes();
        let pos = bytes.len() - 5;
        bytes[pos] = if bytes[pos] == b'A' { b'B' } else { b'A' };

        let mut buffer = ResponseRewriteBuffer::new();
        buffer.push_chunk(&bytes);
        assert!(buffer.finish(&[], &key).is_err());
    }

    fn external(start: usize, end: usize, category: &str) -> ExternalSpan {
        ExternalSpan {
            start,
            end,
            category: category.to_string(),
        }
    }

    #[test]
    fn scan_leaves_are_every_string_under_system_and_message_content_in_walk_order() {
        let body = json!({
            "model": "claude",
            "system": [{"type": "text", "text": "sys"}],
            "messages": [
                {"role": "user", "content": "first"},
                {"role": "assistant", "content": [{"type": "text", "text": "second"}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "id", "content": [{"type": "text", "text": "third"}]}]}
            ],
            "metadata": {"user_id": "ignored"}
        });
        let leaves = collect_scan_leaves(Format::Messages.codec(), &body);
        assert_eq!(leaves, ["", "", "first", "", "second", "", "", "", "third"]);
        assert_eq!(
            leaves.len(),
            collect_string_leaves(&body["system"]).len()
                + body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| collect_string_leaves(&m["content"]).len())
                    .sum::<usize>(),
            "blanking must not change how many leaves the scan indexes"
        );
        assert!(collect_scan_leaves(Format::Messages.codec(), &json!({"model": "x"})).is_empty());
    }

    #[test]
    fn the_client_scaffolding_is_never_offered_to_the_detector() {
        let body = json!({
            "system": [
                {"type": "text", "text": "You are a Claude agent, built on Anthropic's Claude Agent SDK."},
                {"type": "text", "text": "Jan Kowalski, mikolaj@example.com"}
            ],
            "messages": [{"role": "user", "content": "Jan Kowalski"}]
        });
        let leaves = collect_scan_leaves(Format::Messages.codec(), &body);
        assert_eq!(leaves, ["", "", "", "", "Jan Kowalski"]);
        assert_eq!(
            leaves.len(),
            collect_string_leaves(&body["system"]).len() + 1,
            "system keeps one slot per leaf so the per-leaf answers stay aligned"
        );
    }

    #[test]
    fn an_attached_image_is_blanked_instead_of_being_sent_to_the_detector() {
        let body = json!({
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgoAAAA"}},
                    {"type": "text", "text": "Jan Kowalski"}
                ]
            }]
        });
        let leaves = collect_scan_leaves(Format::Messages.codec(), &body);
        assert_eq!(leaves, ["", "", "", "", "", "Jan Kowalski"]);
    }

    #[test]
    fn external_spans_are_sealed_per_leaf_and_reported_separately() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({
            "system": "Jan Kowalski",
            "messages": [
                {"role": "user", "content": "nothing here"},
                {"role": "user", "content": [{"type": "text", "text": "mieszka w Gdańsku"}]}
            ]
        });
        let leaves = collect_scan_leaves(Format::Messages.codec(), &body);
        assert_eq!(leaves, ["", "nothing here", "", "mieszka w Gdańsku"]);
        let external = vec![
            vec![],
            vec![external(0, 7, "SURNAME")],
            vec![],
            vec![external(10, 18, "CITY")],
        ];
        let report = scan_request_with_external(
            Format::Messages.codec(),
            &policy,
            &key,
            &mut body,
            Some(external),
        )
        .unwrap();
        assert!(report.detections.is_empty());
        assert_eq!(report.external.len(), 2);
        assert!(report
            .external
            .iter()
            .all(|d| d.action == DetectionAction::Tokenized && d.count == 1));
        assert_eq!(
            body["system"], "Jan Kowalski",
            "the client's scaffolding is forwarded verbatim"
        );
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("[SURNAME:TOKEN_"));
        let city = body["messages"][1]["content"][0]["text"].as_str().unwrap();
        assert!(city.starts_with("mieszka w [CITY:TOKEN_"), "{city}");
    }

    #[test]
    fn external_spans_defer_to_rules_and_a_short_list_is_an_error() {
        let (policy, key) = test_policy_and_key();
        let text = "PESEL 44051401359 and someone@example.org";
        let mut body = json!({"system": text});
        let external = vec![vec![
            external(6, 17, "GOVERNMENT_ID"),
            external(0, 5, "SURNAME"),
        ]];
        let report = scan_request_with_external(
            Format::Messages.codec(),
            &policy,
            &key,
            &mut body,
            Some(external),
        )
        .unwrap();
        assert!(report.detections.iter().any(|d| d.category == "PESEL"));
        assert!(report.detections.iter().any(|d| d.category == "EMAIL"));
        assert_eq!(report.external.len(), 1);
        assert_eq!(report.external[0].category, "SURNAME");
        assert!(!body["system"].as_str().unwrap().contains("GOVERNMENT_ID"));

        let mut body = json!({"system": "a", "messages": [{"role": "user", "content": "b"}]});
        let err = scan_request_with_external(
            Format::Messages.codec(),
            &policy,
            &key,
            &mut body,
            Some(vec![vec![]]),
        )
        .unwrap_err();
        assert!(matches!(err, ScanError::ExternalSpanCount { .. }), "{err}");
    }

    #[test]
    fn scan_request_preserves_cache_breakpoints_and_produces_a_stable_prefix() {
        let (policy, key) = test_policy_and_key();
        let tools = json!([{
            "name": "send_mail",
            "description": "sends mail",
            "input_schema": {"type": "object", "properties": {}},
            "cache_control": {"type": "ephemeral"}
        }]);
        let body_for = || {
            json!({
                "model": "claude-x",
                "tools": tools.clone(),
                "system": [
                    {"type": "text", "text": "you are helpful"},
                    {"type": "text", "text": "reach me at fixture@example.invalid",
                     "cache_control": {"type": "ephemeral"}}
                ],
                "messages": [{
                    "role": "user",
                    "content": [{"type": "text", "text": "mail fixture@example.invalid",
                                 "cache_control": {"type": "ephemeral"}}]
                }]
            })
        };

        let mut first = body_for();
        scan_request(&policy, &key, &mut first).unwrap();

        assert_eq!(
            first["tools"], tools,
            "tool definitions must survive the scan untouched"
        );
        assert_eq!(
            first["system"][1]["cache_control"],
            json!({"type": "ephemeral"}),
            "a system breakpoint marker must survive the scan"
        );
        assert_eq!(
            first["messages"][0]["content"][0]["cache_control"],
            json!({"type": "ephemeral"}),
            "a message breakpoint marker must survive the scan"
        );
        assert_eq!(first["system"].as_array().unwrap().len(), 2);
        assert_eq!(first["system"][0]["text"], json!("you are helpful"));
        assert_eq!(first["messages"][0]["content"][0]["type"], json!("text"));

        let system_text = first["system"][1]["text"].as_str().unwrap();
        assert!(
            !system_text.contains("fixture@example.invalid"),
            "the address must be sealed: {system_text}"
        );

        let mut second = body_for();
        scan_request(&policy, &key, &mut second).unwrap();
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            serde_json::to_string(&second).unwrap(),
            "a repeated prefix must scan to identical bytes or every turn is a cache miss"
        );
    }

    fn responses_request() -> serde_json::Value {
        json!({
            "model": "gpt-5.5",
            "instructions": "Reach ada.9f3c21b7e4@example.com for help",
            "input": [
                {"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "Mail bob.5f6a7b8c9d@example.com"},
                    {"type": "input_image", "image_url": "data:image/png;base64,ada.1111111111@example.com", "detail": "auto"}
                ]},
                {"type": "reasoning", "id": "rs_1", "encrypted_content": "carl.2222222222@example.com",
                 "summary": [{"type": "summary_text", "text": "Check dan.3333333333@example.com"}]},
                {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "send",
                 "arguments": "{\"to\":\"eve.4444444444@example.com\"}"},
                {"type": "function_call_output", "call_id": "call_1",
                 "output": "sent to fay.5555555555@example.com"}
            ]
        })
    }

    #[test]
    fn responses_request_masks_pii_in_instructions_messages_tool_arguments_and_tool_output() {
        let (policy, key) = test_policy_and_key();
        let mut body = responses_request();

        let report =
            scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
                .unwrap();

        let sent = body.to_string();
        for email in [
            "ada.9f3c21b7e4@example.com",
            "bob.5f6a7b8c9d@example.com",
            "dan.3333333333@example.com",
            "eve.4444444444@example.com",
            "fay.5555555555@example.com",
        ] {
            assert!(
                !sent.contains(email),
                "{email} reached the upstream body: {sent}"
            );
        }
        assert_eq!(report.detections.iter().map(|d| d.count).sum::<u32>(), 5);
        assert!(body["input"][2]["arguments"]
            .as_str()
            .unwrap()
            .contains("[EMAIL:TOKEN_"));
    }

    #[test]
    fn responses_request_leaves_protocol_and_binary_fields_untouched() {
        let (policy, key) = test_policy_and_key();
        let mut body = responses_request();

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        let original = responses_request();
        assert_eq!(
            body["input"][0]["content"][1],
            original["input"][0]["content"][1]
        );
        assert_eq!(
            body["input"][1]["encrypted_content"],
            original["input"][1]["encrypted_content"]
        );
        assert_eq!(body["input"][2]["call_id"], "call_1");
        assert_eq!(body["input"][2]["name"], "send");
        assert_eq!(body["model"], "gpt-5.5");
    }

    #[test]
    fn responses_request_is_idempotent_for_already_tokenized_history() {
        let (policy, key) = test_policy_and_key();
        let mut once = responses_request();
        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut once, None)
            .unwrap();
        let mut twice = once.clone();

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut twice, None)
            .unwrap();

        assert_eq!(once, twice);
    }

    fn replayed_call(arguments: &str) -> serde_json::Value {
        json!({"input": [
            {"type": "function_call", "call_id": "call_1", "name": "write", "arguments": arguments}
        ]})
    }

    fn sent_arguments(body: &serde_json::Value) -> serde_json::Value {
        serde_json::from_str(body["input"][0]["arguments"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn responses_replayed_arguments_are_tokenized_decoded_and_a_reused_token_round_trips() {
        let policy = policy_with_secret_rule();
        let key = EngineKey::from_bytes([9u8; 32]);
        let plaintext = "BEGIN\"x\ny\\zEND";
        let mut body = replayed_call(&json!({"text": plaintext}).to_string());

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        let sent = sent_arguments(&body);
        let token = sent["text"].as_str().unwrap();
        assert_eq!(
            token,
            speedwave_pii_engine::scan_text(&policy, &key, plaintext)
                .unwrap()
                .text
        );
        let reused = json!({"text": token}).to_string();
        let received = unmask_and_detokenize_json_fragment(&reused, &[], &key).unwrap();
        let received: serde_json::Value = serde_json::from_str(&received).unwrap();
        assert_eq!(received["text"], plaintext);
    }

    #[test]
    fn responses_replayed_arguments_mask_a_keyword_containing_a_double_quote() {
        let policy = policy_with_keyword(r#"Acme \"Blue\""#, "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = replayed_call(&json!({"query": "about Acme \"Blue\" project"}).to_string());

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        assert_eq!(sent_arguments(&body)["query"], "about Brandex project");
    }

    #[test]
    fn responses_replayed_arguments_are_idempotent_once_tokenized() {
        let policy = policy_with_secret_rule();
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut once = replayed_call(&json!({"text": "BEGIN\"x\ny\\zEND"}).to_string());
        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut once, None)
            .unwrap();
        let mut twice = once.clone();

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut twice, None)
            .unwrap();

        assert_eq!(once, twice);
    }

    #[test]
    fn responses_arguments_without_a_match_are_forwarded_byte_for_byte() {
        let (policy, key) = test_policy_and_key();
        let arguments = "{ \"b\": 1.0, \"a\": 12345678901234567890123 }";
        let mut body = replayed_call(arguments);

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        assert_eq!(body["input"][0]["arguments"], arguments);
    }

    #[test]
    fn responses_replayed_arguments_mask_pii_that_is_a_json_number() {
        let (policy, key) = test_policy_and_key();
        let mut body = replayed_call("{\"contact\": 48501234567, \"retries\": 3}");

        let report =
            scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
                .unwrap();

        let sent = sent_arguments(&body);
        assert!(sent["contact"]
            .as_str()
            .is_some_and(|text| text.starts_with("[PHONE_PL:TOKEN_")));
        assert_eq!(sent["retries"], 3);
        assert_eq!(report.detections.iter().map(|d| d.count).sum::<u32>(), 1);
    }

    #[test]
    fn responses_replayed_arguments_mask_pii_that_is_an_object_key() {
        let (policy, key) = test_policy_and_key();
        let mut body =
            replayed_call(&json!({"eve.4444444444@example.com": {"seen": true}}).to_string());

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        let sent = body["input"][0]["arguments"].as_str().unwrap();
        assert!(!sent.contains("eve.4444444444@example.com"), "{sent}");
        let sent = sent_arguments(&body);
        let (name, value) = sent.as_object().unwrap().iter().next().unwrap();
        assert!(name.starts_with("[EMAIL:TOKEN_"), "{name}");
        assert_eq!(value["seen"], true);
    }

    #[test]
    fn responses_rewritten_arguments_keep_key_order_and_big_integers() {
        let (policy, key) = test_policy_and_key();
        let mut body = replayed_call(
            "{\"z\": 12345678901234567890123, \"to\": \"eve.4444444444@example.com\", \"a\": 1.50}",
        );

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        let sent = body["input"][0]["arguments"].as_str().unwrap();
        assert!(
            sent.starts_with("{\"z\":12345678901234567890123,\"to\":\"[EMAIL:TOKEN_"),
            "{sent}"
        );
        assert!(sent.ends_with("\"a\":1.50}"), "{sent}");
    }

    #[test]
    fn responses_arguments_that_are_not_json_are_scanned_as_plain_text() {
        let (policy, key) = test_policy_and_key();
        let mut body = replayed_call("{\"to\":\"eve.4444444444@example.com");

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        let sent = body["input"][0]["arguments"].as_str().unwrap();
        assert!(sent.starts_with("{\"to\":\"[EMAIL:TOKEN_"), "{sent}");
    }

    #[test]
    fn responses_external_spans_address_the_decoded_argument_leaves() {
        let (policy, key) = test_policy_and_key();
        let mut body = replayed_call(&json!({"name": "Jan \"Kowalski\""}).to_string());
        let leaves = collect_scan_leaves(Format::Responses.codec(), &body);
        assert_eq!(leaves, ["", "", "", "name", "Jan \"Kowalski\""]);
        let spans = vec![
            vec![],
            vec![],
            vec![],
            vec![],
            vec![external(4, 14, "SURNAME")],
        ];

        scan_request_with_external(
            Format::Responses.codec(),
            &policy,
            &key,
            &mut body,
            Some(spans),
        )
        .unwrap();

        let name = sent_arguments(&body)["name"].as_str().unwrap().to_string();
        assert!(name.starts_with("Jan [SURNAME:TOKEN_"), "{name}");
        assert_eq!(body["input"][0]["name"], "write");
    }

    #[test]
    fn responses_request_keywords_are_masked_in_prose_only() {
        let policy = policy_with_keyword("Coca-Cola", "Brandex", true);
        let key = EngineKey::from_bytes([9u8; 32]);
        let mut body = json!({
            "instructions": "Serve Coca-Cola",
            "input": [{"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "Coca-Cola"},
                {"type": "input_image", "image_url": "Coca-Cola"}
            ]}]
        });

        scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
            .unwrap();

        assert_eq!(body["instructions"], "Serve Brandex");
        assert_eq!(body["input"][0]["content"][0]["text"], "Brandex");
        assert_eq!(body["input"][0]["content"][1]["image_url"], "Coca-Cola");
    }

    #[test]
    fn responses_scan_leaves_blank_instructions_and_protocol_fields_and_keep_alignment() {
        let body = json!({
            "instructions": "base prompt",
            "input": [
                {"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "Jan Kowalski"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
                ]},
                {"type": "function_call", "call_id": "c1", "name": "run", "arguments": "{}"}
            ],
            "tools": [{"type": "function", "name": "ignored"}]
        });

        let leaves = collect_scan_leaves(Format::Responses.codec(), &body);

        assert_eq!(leaves, ["", "", "", "", "Jan Kowalski", "", "", "", "", ""]);
    }

    #[test]
    fn responses_request_without_instructions_or_input_is_a_noop() {
        let (policy, key) = test_policy_and_key();
        let mut body = json!({"model": "gpt-5.5", "stream": true});

        let report =
            scan_request_with_external(Format::Responses.codec(), &policy, &key, &mut body, None)
                .unwrap();

        assert!(report.detections.is_empty());
        assert_eq!(body, json!({"model": "gpt-5.5", "stream": true}));
        assert!(collect_scan_leaves(Format::Responses.codec(), &body).is_empty());
    }
}
