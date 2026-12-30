use std::sync::Arc;

use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use crate::audit;
use crate::codec::{Codec, Credentials, Format};
use crate::headers::is_hop_by_hop;
use crate::ner::NerOutcome;
use crate::pii::{self, PiiEngineState};
use crate::router::{resolve, resolve_prefix, Auth, BareAuth, Config, Route, Scheme};
use crate::usage::{append_usage, RequestStatus, UsageAcc, UsageLine};

/// Cap on the SSE sniff buffer. A partial line past this is not a real usage
/// frame; drop it so a newline-free upstream cannot grow the buffer unbounded.
const MAX_SNIFF_BUF: usize = 1024 * 1024;
const SESSION_ID_HEADER: &str = "x-claude-code-session-id";

/// Drops the sniff buffer if a not-yet-complete line exceeds `max`. Keeps RAM
/// flat against a newline-free upstream.
fn bound_sniff_buffer(buf: &mut String, max: usize) {
    if buf.len() > max {
        buf.clear();
    }
}

/// True when the upstream response body is an SSE stream (`Content-Type:
/// text/event-stream`, parameters and case tolerated) — selects the rewrite arm.
fn is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.trim_start()
                .to_ascii_lowercase()
                .starts_with("text/event-stream")
        })
}

/// OpenRouter's generation id from the `X-Generation-Id` response header, which
/// its `/messages` endpoint sends instead of a `gen-` body id.
fn generation_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-generation-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|id| id.starts_with("gen-"))
        .map(str::to_string)
}

/// Drain all complete (`\n`-terminated) lines from `buf`, CRLF-stripped.
/// Any remaining incomplete line stays in `buf`.
pub(crate) fn drain_complete_lines(buf: &mut String) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(pos) = buf.find('\n') {
        let line = buf[..pos].trim_end_matches('\r').to_string();
        *buf = buf[pos + 1..].to_string();
        lines.push(line);
    }
    lines
}

/// Build the outbound `HeaderMap`: passthrough copies auth verbatim; swap drops
/// inbound auth and injects the provider key from `/tokens` (ADR-073 contract).
pub fn outbound_headers(codec: &dyn Codec, auth: &Auth, inbound: &HeaderMap) -> HeaderMap {
    outbound_headers_with(codec, auth, inbound, crate::keys::provider_key_for_env_name)
}

/// Testable variant — `lookup` provides the provider key for swap legs.
pub fn outbound_headers_with(
    codec: &dyn Codec,
    auth: &Auth,
    inbound: &HeaderMap,
    lookup: impl Fn(&str) -> Option<String>,
) -> HeaderMap {
    match auth {
        Auth::Bare(BareAuth::Passthrough) => codec.client_headers(inbound, Credentials::Forwarded),
        Auth::Bare(BareAuth::None) => codec.client_headers(inbound, Credentials::Withheld),
        Auth::Swap { env, scheme } => {
            let mut out = codec.client_headers(inbound, Credentials::Withheld);
            match (scheme, lookup(env)) {
                (Scheme::Bearer, Some(key)) => {
                    let value = format!("Bearer {key}");
                    if let Ok(v) = value.parse() {
                        out.insert(axum::http::header::AUTHORIZATION, v);
                    }
                }
                (Scheme::Bearer, None) => {
                    log::warn!("swap leg: no provider key for {env}; forwarding without auth");
                }
                (Scheme::None, _) => {}
            }
            out
        }
    }
}

/// Rewrites the parsed body's `model` to drop the route prefix (`local/foo` →
/// `foo`); returns `body` unchanged when no prefix or re-serialisation fails.
fn strip_model_prefix(body: &[u8], parsed: &serde_json::Value, model: &str) -> Vec<u8> {
    let Some((_, bare)) = model.split_once('/') else {
        return body.to_vec();
    };
    let mut v = parsed.clone();
    if let Some(m) = v.get_mut("model") {
        *m = serde_json::Value::String(bare.to_string());
    }
    serde_json::to_vec(&v).unwrap_or_else(|_| body.to_vec())
}

/// Host[:port] of an upstream `base_url` — scheme and path stripped. Never the
/// full URL (no path/query), so the traffic log carries no key-bearing suffix.
fn upstream_host(base_url: &str) -> &str {
    let after_scheme = base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url);
    after_scheme.split('/').next().unwrap_or(after_scheme)
}

/// One-line inbound traffic record: routing metadata only, no auth/body.
fn format_req_log(
    model: &str,
    prefix: &str,
    provider_kind: &str,
    provider_id: &str,
    base_url: &str,
) -> String {
    format!(
        "proxy req: model='{model}' prefix='{prefix}' provider={provider_kind}/{provider_id} → {}",
        upstream_host(base_url)
    )
}

/// One-line outbound traffic record: status, latency, sniffed token counts.
/// Absent counts render as `-` (count_tokens shim, errors, unpriced).
fn format_resp_log(
    model: &str,
    status: u16,
    latency_ms: u64,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
) -> String {
    let fmt = |t: Option<u64>| t.map(|n| n.to_string()).unwrap_or_else(|| "-".to_string());
    format!(
        "proxy resp: model='{model}' status={status} latency={latency_ms}ms in={} out={}",
        fmt(prompt_tokens),
        fmt(completion_tokens)
    )
}

/// Cap on an in-band error field before logging — a crafted upstream `error` frame
/// must not be able to flood the proxy log.
const MAX_LOGGED_ERROR_MESSAGE: usize = 200;

/// Strips control characters (so a crafted value can't forge extra log lines) and caps
/// `s` at `max` bytes (rounded down to a char boundary), appending `…` when truncated.
fn bound_for_log(s: &str, max: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if cleaned.len() <= max {
        return cleaned;
    }
    let mut end = max;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &cleaned[..end])
}

/// Claude Code's gateway token for a rejected mid-conversation `{role:"system"}` turn: on a 400
/// carrying exactly this message it resends without such turns until `/clear` or `/compact`.
const MID_CONV_SYSTEM_REJECTION: &str = "capability_rejected: mid_conv_system";

/// True for the native Anthropic route, the only upstream that accepts mid-conversation system
/// turns; a route file without `provider_kind` falls back to the `anthropic` prefix.
fn is_anthropic_route(route: &Route) -> bool {
    if route.provider_kind.is_empty() {
        route.prefix == "anthropic"
    } else {
        route.provider_kind.starts_with("anthropic")
    }
}

/// True when `messages` carries a `{role:"system"}` turn (Claude Code's `mid_conv_system`).
fn has_mid_conversation_system_turn(body: &serde_json::Value) -> bool {
    body.get("messages")
        .and_then(|m| m.as_array())
        .is_some_and(|messages| {
            messages
                .iter()
                .any(|m| m.get("role").and_then(|r| r.as_str()) == Some("system"))
        })
}

/// Answers a routed request that carries a mid-conversation system turn with Claude Code's
/// rejection token instead of forwarding it; `None` lets the request through.
fn reject_routed_mid_conversation_system(
    cfg: &Config,
    body: &serde_json::Value,
) -> Option<Response> {
    let model = body.get("model").and_then(|m| m.as_str())?;
    let route = resolve(cfg, model)?;
    if is_anthropic_route(route) || !has_mid_conversation_system_turn(body) {
        return None;
    }
    log::info!(
        "proxy req: model='{}' carries a mid-conversation system turn; answering 400 '{}' so \
         Claude Code resends without it",
        bound_for_log(model, MAX_LOGGED_ERROR_MESSAGE),
        MID_CONV_SYSTEM_REJECTION
    );
    Some(
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "type": "error",
                "error": {"type": "invalid_request_error", "message": MID_CONV_SYSTEM_REJECTION}
            })),
        )
            .into_response(),
    )
}

const NO_PROVIDER_MESSAGE: &str =
    "No LLM provider selected. Choose one in Speedwave Desktop → Projects → your project → LLM provider.";

fn reject_without_provider(cfg: &Config) -> Option<Response> {
    cfg.routes.is_empty().then(|| {
        log::info!("proxy req: no LLM provider is selected, answering 400 locally");
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "type": "error",
                "error": {"type": "invalid_request_error", "message": NO_PROVIDER_MESSAGE}
            })),
        )
            .into_response()
    })
}

/// Cap on a logged upstream connection error: long enough for reqwest's full source chain.
const MAX_LOGGED_UPSTREAM_ERROR: usize = 600;

/// `err` and every `source()` under it, joined with `: `; reqwest's own Display stops at
/// "error sending request", which hides whether DNS, TCP or TLS failed.
fn error_chain(err: &dyn std::error::Error) -> String {
    let mut chain = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        chain.push_str(": ");
        chain.push_str(&cause.to_string());
        source = cause.source();
    }
    chain
}

/// Terminal status for a forwarded request: failure on an upstream ≥400, an aborted byte
/// stream, or an in-band SSE `error` frame; success otherwise.
fn resolve_request_status(
    status_code: u16,
    stream_errored: bool,
    in_band_error: bool,
) -> RequestStatus {
    if status_code >= 400 || stream_errored || in_band_error {
        RequestStatus::Failure
    } else {
        RequestStatus::Success
    }
}

pub async fn messages(State(cfg): State<Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
    let parsed = match parse_body(&body) {
        Ok(parsed) => parsed,
        Err(rejection) => return rejection,
    };
    if let Some(rejection) = reject_without_provider(&cfg) {
        return rejection;
    }
    if let Some(rejection) = reject_routed_mid_conversation_system(&cfg, &parsed) {
        return rejection;
    }
    relay(cfg, Format::Messages, None, headers, parsed).await
}

pub async fn responses(
    State(cfg): State<Arc<Config>>,
    Path(route_prefix): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let parsed = match parse_body(&body) {
        Ok(parsed) => parsed,
        Err(rejection) => return rejection,
    };
    if let Some(rejection) = reject_without_provider(&cfg) {
        return rejection;
    }
    relay(cfg, Format::Responses, Some(route_prefix), headers, parsed).await
}

/// Scan the request, resolve the route, forward it, then rewrite the response stream while
/// sniffing usage, and append one usage line on end.
async fn relay(
    cfg: Arc<Config>,
    format: Format,
    route_prefix: Option<String>,
    headers: HeaderMap,
    mut parsed: serde_json::Value,
) -> Response {
    let codec = format.codec();
    let (policy, key) = match cfg.pii.as_ref() {
        PiiEngineState::Ready { policy, key } => (policy, key),
        PiiEngineState::Failed(reason) => {
            log::error!(
                "PII engine unavailable, rejecting {}: {reason}",
                codec.endpoint()
            );
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "PII policy engine unavailable"})),
            )
                .into_response();
        }
    };
    let external = match cfg.ner.as_deref() {
        None => Ok(None),
        Some(ner) => match ner
            .detect_batch(&pii::collect_scan_leaves(codec, &parsed))
            .await
        {
            NerOutcome::Spans(spans) => Ok(Some(spans)),
            NerOutcome::Unavailable(reason) => {
                ner.warn_unavailable(&reason);
                audit::write_ner_unavailable(cfg.audit_dir.as_deref());
                Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"error": "PII NER detector unavailable"})),
                )
                    .into_response())
            }
        },
    };
    let scanned = external.and_then(|external| {
        pii::scan_request_with_external(codec, policy, key, &mut parsed, external).map_err(|e| {
            log::error!("PII scan failed, rejecting {}: {e}", codec.endpoint());
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "PII scan failed"})),
            )
                .into_response()
        })
    });
    let report = match scanned {
        Ok(report) => report,
        Err(rejection) => return rejection,
    };
    audit::write_pii_audit(cfg.audit_dir.as_deref(), &report.detections);
    audit::write_pii_audit_with_source(
        cfg.audit_dir.as_deref(),
        &report.external,
        Some(audit::NER_SOURCE),
    );

    let scanned_body = match serde_json::to_vec(&parsed) {
        Ok(b) => b,
        Err(e) => {
            log::error!("failed to serialize scanned request body: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "failed to serialize scanned request"})),
            )
                .into_response();
        }
    };

    let model = parsed
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();

    let route = match find_route(&cfg, format, route_prefix.as_deref(), &model) {
        Some(r) => r,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": no_route_message(route_prefix.as_deref(), &model)})),
            )
                .into_response();
        }
    };

    log::info!(
        "{}",
        format_req_log(
            &model,
            &route.prefix,
            &route.provider_kind,
            &route.provider_id,
            &route.base_url
        )
    );

    let out_headers = outbound_headers(codec, &route.auth, &headers);
    let upstream_url = format!("{}{}", route.base_url, codec.upstream_path());
    let outbound_body = match route_prefix {
        Some(_) => scanned_body,
        None => strip_model_prefix(&scanned_body, &parsed, &model),
    };
    let provider_kind = route.provider_kind.clone();
    let provider_id = route.provider_id.clone();
    let session_hash = session_hash(&headers);

    let client = cfg.client.clone();

    let mut req = client.post(&upstream_url).body(outbound_body);
    for (name, value) in &out_headers {
        req = req.header(name, value);
    }
    for (name, value) in route.headers.iter() {
        req = req.header(name, value);
    }

    let start = std::time::Instant::now();
    let upstream = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            let cause = bound_for_log(&error_chain(&e.without_url()), MAX_LOGGED_UPSTREAM_ERROR);
            log::warn!(
                "upstream request for model '{}' via prefix '{}' to {} failed: {cause}",
                bound_for_log(&model, MAX_LOGGED_ERROR_MESSAGE),
                route.prefix,
                upstream_host(&route.base_url)
            );
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": format!("upstream error: {cause}")})),
            )
                .into_response();
        }
    };

    let status = upstream.status();
    if status.as_u16() >= 400 {
        log::warn!(
            "upstream {} for model '{}' via prefix '{}'",
            status.as_u16(),
            model,
            route.prefix
        );
    }
    let response_headers = upstream.headers().clone();
    let upstream_is_sse = is_event_stream(&response_headers);
    let header_gen_id = generation_id(&response_headers);

    let usage_path = cfg.usage_path.clone();
    let model_owned = model.clone();
    let status_code = status.as_u16();
    let pii_state = cfg.pii.clone();

    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(16);

    tokio::spawn(async move {
        let PiiEngineState::Ready { policy, key } = pii_state.as_ref() else {
            log::error!("PII engine unavailable for response rewrite; dropping stream");
            return;
        };
        let mut byte_stream = upstream.bytes_stream();
        let mut acc = UsageAcc {
            gen_id: header_gen_id,
            ..UsageAcc::default()
        };
        let mut line_buf = String::new();
        let mut rewrite_buffer = crate::rewrite::ResponseRewriter::new(codec, upstream_is_sse);
        let mut stream_errored = false;
        let mut client_disconnected = false;

        use futures_util::StreamExt;
        loop {
            let chunk = tokio::select! {
                biased;
                () = tx.closed() => {
                    client_disconnected = true;
                    break;
                }
                next = byte_stream.next() => match next {
                    Some(chunk) => chunk,
                    None => break,
                },
            };
            match chunk {
                Ok(bytes) => {
                    if let Ok(text) = std::str::from_utf8(&bytes) {
                        line_buf.push_str(text);
                        for line in drain_complete_lines(&mut line_buf) {
                            if let Some(data) = line.strip_prefix("data: ") {
                                if data != "[DONE]" {
                                    if let Ok(frame) =
                                        serde_json::from_str::<serde_json::Value>(data)
                                    {
                                        acc.absorb(codec.observe(&frame), start);
                                    }
                                }
                            }
                        }
                        bound_sniff_buffer(&mut line_buf, MAX_SNIFF_BUF);
                    }
                    let forward_bytes =
                        match rewrite_buffer.push_chunk(&bytes, policy.keywords(), key) {
                            Ok(b) => b,
                            Err(e) => {
                                log::error!("response rewrite failed mid-stream, aborting: {e}");
                                let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                                stream_errored = true;
                                break;
                            }
                        };
                    if !forward_bytes.is_empty()
                        && tx.send(Ok(Bytes::from(forward_bytes))).await.is_err()
                    {
                        client_disconnected = true;
                        break;
                    }
                }
                Err(e) => {
                    log::warn!("upstream byte stream failed mid-response: {e}");
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    stream_errored = true;
                    break;
                }
            }
        }

        if !stream_errored && !client_disconnected {
            match rewrite_buffer.finish(policy.keywords(), key) {
                Ok(remaining) if !remaining.is_empty() => {
                    let _ = tx.send(Ok(Bytes::from(remaining))).await;
                }
                Ok(_) => {}
                Err(e) => {
                    log::error!("PII detokenization failed flushing response tail: {e}");
                    stream_errored = true;
                }
            }
        }

        let latency_ms = start.elapsed().as_millis() as u64;
        if let Some(err) = &acc.in_band_error {
            log::warn!(
                "in-band SSE error from upstream: type='{}' message='{}'",
                bound_for_log(&err.kind, MAX_LOGGED_ERROR_MESSAGE),
                bound_for_log(&err.message, MAX_LOGGED_ERROR_MESSAGE)
            );
        }
        let req_status =
            resolve_request_status(status_code, stream_errored, acc.in_band_error.is_some());
        if req_status == RequestStatus::Failure && codec.records_failure_without_usage() {
            acc.keep_line();
        }
        let (in_tok, out_tok) = if acc.saw_usage {
            (Some(acc.prompt_tokens), Some(acc.completion_tokens))
        } else {
            (None, None)
        };
        log::info!(
            "{}",
            format_resp_log(&model_owned, status_code, latency_ms, in_tok, out_tok)
        );
        if let Some(line) = acc.finish(
            &model_owned,
            latency_ms,
            &provider_kind,
            &provider_id,
            req_status,
        ) {
            append_usage(
                &usage_path,
                &UsageLine {
                    session_hash,
                    ..line
                },
            );
        }
    });

    let stream = ReceiverStream::new(rx);
    let mut builder = Response::builder().status(status);
    for (name, value) in &response_headers {
        if !is_hop_by_hop(name.as_str()) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn parse_body(body: &Bytes) -> Result<serde_json::Value, Response> {
    serde_json::from_slice(body).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"request body is not valid JSON"})),
        )
            .into_response()
    })
}

fn find_route<'a>(
    cfg: &'a Config,
    format: Format,
    route_prefix: Option<&str>,
    model: &str,
) -> Option<&'a Route> {
    match route_prefix {
        Some(prefix) => resolve_prefix(cfg, format, prefix),
        None => resolve(cfg, model),
    }
}

fn no_route_message(route_prefix: Option<&str>, model: &str) -> String {
    match route_prefix {
        Some(prefix) => format!("no route for path prefix: {prefix}"),
        None => format!("no route for model: {model}"),
    }
}

fn session_hash(headers: &HeaderMap) -> Option<String> {
    use sha2::{Digest, Sha256};
    let value = headers.get(SESSION_ID_HEADER)?.as_bytes();
    if value.is_empty() {
        return None;
    }
    Some(
        Sha256::digest(value)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test fixture setup, failure aborts the test"
    )]
    use super::*;
    use crate::codec::{MESSAGES, RESPONSES};

    fn sniff(frame: &serde_json::Value, acc: &mut UsageAcc) {
        acc.absorb(MESSAGES.observe(frame), std::time::Instant::now());
    }

    #[test]
    fn upstream_host_strips_scheme_and_path() {
        assert_eq!(
            upstream_host("http://10.155.3.101:4000"),
            "10.155.3.101:4000"
        );
        assert_eq!(
            upstream_host("https://api.openrouter.ai/api/v1"),
            "api.openrouter.ai"
        );
        assert_eq!(
            upstream_host("http://host:8080/v1/messages?x=1"),
            "host:8080"
        );
        assert_eq!(upstream_host("barehost:9000/x"), "barehost:9000");
    }

    #[test]
    fn req_log_has_routing_metadata_and_no_secret() {
        let line = format_req_log(
            "openrouter/z-ai/glm-5.2",
            "openrouter",
            "open_router",
            "openrouter",
            "https://api.openrouter.ai/api/v1",
        );
        assert!(line.contains("model='openrouter/z-ai/glm-5.2'"), "{line}");
        assert!(line.contains("prefix='openrouter'"), "{line}");
        assert!(line.contains("provider=open_router/openrouter"), "{line}");
        assert!(line.contains("api.openrouter.ai"), "{line}");
        assert!(
            !line.contains("/api/v1"),
            "req log must not carry the URL path: {line}"
        );
    }

    #[test]
    fn resp_log_carries_status_latency_and_tokens() {
        let line = format_resp_log("local/qwen3", 200, 1234, Some(50), Some(7));
        assert!(line.contains("status=200"), "{line}");
        assert!(line.contains("latency=1234ms"), "{line}");
        assert!(line.contains("in=50"), "{line}");
        assert!(line.contains("out=7"), "{line}");
        assert!(line.contains("model='local/qwen3'"), "{line}");
    }

    #[test]
    fn resp_log_renders_absent_tokens_as_dash() {
        let line = format_resp_log("claude-opus-4-8", 400, 90, None, None);
        assert!(line.contains("status=400"), "{line}");
        assert!(
            line.contains("in=- out=-"),
            "unpriced/no-usage → dashes: {line}"
        );
    }

    #[test]
    fn strip_model_prefix_removes_route_prefix() {
        let body = br#"{"model":"local/unsloth/Qwen3.6","max_tokens":16}"#;
        let parsed = serde_json::from_slice(body).unwrap();
        let out = strip_model_prefix(body, &parsed, "local/unsloth/Qwen3.6");
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["model"], "unsloth/Qwen3.6");
        assert_eq!(v["max_tokens"], 16);
    }

    #[test]
    fn strip_model_prefix_leaves_anthropic_untouched() {
        let body = br#"{"model":"claude-opus-4-8","max_tokens":16}"#;
        let parsed = serde_json::from_slice(body).unwrap();
        let out = strip_model_prefix(body, &parsed, "claude-opus-4-8");
        assert_eq!(out, body.to_vec());
    }

    #[test]
    fn strip_model_prefix_only_drops_first_segment() {
        let body = br#"{"model":"openrouter/anthropic/claude-3.5"}"#;
        let parsed = serde_json::from_slice(body).unwrap();
        let out = strip_model_prefix(body, &parsed, "openrouter/anthropic/claude-3.5");
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["model"], "anthropic/claude-3.5");
    }

    #[test]
    fn passthrough_forwards_oauth_bearer_verbatim() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer sk-ant-oat-REAL".parse().unwrap());
        let out = outbound_headers(&MESSAGES, &Auth::Bare(BareAuth::Passthrough), &h);
        assert_eq!(out.get("authorization").unwrap(), "Bearer sk-ant-oat-REAL");
    }

    #[test]
    fn responses_passthrough_forwards_the_subscription_headers_verbatim_and_adds_nothing() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer chatgpt-REAL".parse().unwrap());
        h.insert("chatgpt-account-id", "acct-1".parse().unwrap());
        h.insert("x-codex-turn-state", "state-1".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        h.insert("x-speedwave-proxy-auth", "caller-secret".parse().unwrap());
        h.insert("accept-encoding", "gzip".parse().unwrap());
        h.insert("host", "proxy:4000".parse().unwrap());
        h.insert("content-length", "12".parse().unwrap());

        let out = outbound_headers(&RESPONSES, &Auth::Bare(BareAuth::Passthrough), &h);

        let mut names: Vec<&str> = out.keys().map(|name| name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "authorization",
                "chatgpt-account-id",
                "content-type",
                "x-codex-turn-state"
            ]
        );
        assert_eq!(out.get("authorization").unwrap(), "Bearer chatgpt-REAL");
        assert_eq!(out.get("chatgpt-account-id").unwrap(), "acct-1");
    }

    #[test]
    fn responses_swap_replaces_the_client_credentials_with_the_stored_key() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            "Bearer sk-no-key-required".parse().unwrap(),
        );
        h.insert("chatgpt-account-id", "acct-1".parse().unwrap());
        h.insert("openai-organization", "org-1".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        h.insert("accept", "text/event-stream".parse().unwrap());
        let auth = Auth::Swap {
            env: "SPW_KEY_OPENAI".into(),
            scheme: Scheme::Bearer,
        };

        let out = outbound_headers_with(&RESPONSES, &auth, &h, |_| Some("sk-REALKEY".into()));

        assert_eq!(out.get("authorization").unwrap(), "Bearer sk-REALKEY");
        assert!(out.get("chatgpt-account-id").is_none());
        assert!(out.get("openai-organization").is_none());
        assert_eq!(out.get("content-type").unwrap(), "application/json");
        assert_eq!(out.get("accept").unwrap(), "text/event-stream");
    }

    #[test]
    fn swap_drops_dummy_and_injects_provider_key() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            "Bearer sk-no-key-required".parse().unwrap(),
        );
        h.insert("x-api-key", "sk-no-key-required".parse().unwrap());
        let auth = Auth::Swap {
            env: "SPW_KEY_OPENROUTER".into(),
            scheme: Scheme::Bearer,
        };
        let out = outbound_headers_with(&MESSAGES, &auth, &h, |_| Some("or-REALKEY".into()));
        assert_eq!(out.get("authorization").unwrap(), "Bearer or-REALKEY");
        assert!(
            out.get("x-api-key").is_none(),
            "x-api-key must not be forwarded on a Swap leg"
        );
    }

    #[test]
    fn passthrough_never_injects_a_stored_key() {
        let out = outbound_headers(
            &MESSAGES,
            &Auth::Bare(BareAuth::Passthrough),
            &HeaderMap::new(),
        );
        assert!(out.get("authorization").is_none() && out.get("x-api-key").is_none());
    }

    #[test]
    fn swap_bearer_with_no_key_drops_dummy_and_injects_nothing() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            "Bearer sk-no-key-required".parse().unwrap(),
        );
        h.insert("x-api-key", "sk-no-key-required".parse().unwrap());
        let auth = Auth::Swap {
            env: "SPW_KEY_OPENROUTER".into(),
            scheme: Scheme::Bearer,
        };
        let out = outbound_headers_with(&MESSAGES, &auth, &h, |_| None);
        assert!(
            out.get("authorization").is_none(),
            "no key → no Bearer header (dummy must not leak through)"
        );
        assert!(out.get("x-api-key").is_none());
    }

    #[test]
    fn swap_scheme_none_drops_dummy_and_injects_no_auth_header() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            "Bearer sk-no-key-required".parse().unwrap(),
        );
        h.insert("x-api-key", "sk-no-key-required".parse().unwrap());
        let auth = Auth::Swap {
            env: "SPW_KEY_LOCAL".into(),
            scheme: Scheme::None,
        };
        let out = outbound_headers_with(&MESSAGES, &auth, &h, |_| Some("local-key".into()));
        assert!(out.get("authorization").is_none());
        assert!(
            out.get("x-api-key").is_none(),
            "x-api-key must not be forwarded on a Swap/None leg"
        );
    }

    #[test]
    fn passthrough_copies_all_anthropic_headers() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer sk-ant-oat-REAL".parse().unwrap());
        h.insert("x-api-key", "sk-ant-key".parse().unwrap());
        h.insert("anthropic-beta", "messages-2023-12-15".parse().unwrap());
        h.insert("anthropic-version", "2023-06-01".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        let out = outbound_headers(&MESSAGES, &Auth::Bare(BareAuth::Passthrough), &h);
        assert_eq!(out.get("authorization").unwrap(), "Bearer sk-ant-oat-REAL");
        assert_eq!(out.get("x-api-key").unwrap(), "sk-ant-key");
        assert_eq!(out.get("anthropic-beta").unwrap(), "messages-2023-12-15");
        assert_eq!(out.get("anthropic-version").unwrap(), "2023-06-01");
        assert_eq!(out.get("content-type").unwrap(), "application/json");
    }

    #[test]
    fn swap_keeps_non_auth_anthropic_headers() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            "Bearer sk-no-key-required".parse().unwrap(),
        );
        h.insert("anthropic-version", "2023-06-01".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        let auth = Auth::Swap {
            env: "SPW_KEY_OPENROUTER".into(),
            scheme: Scheme::Bearer,
        };
        let out = outbound_headers_with(&MESSAGES, &auth, &h, |_| Some("or-REALKEY".into()));
        assert_eq!(out.get("anthropic-version").unwrap(), "2023-06-01");
        assert_eq!(out.get("content-type").unwrap(), "application/json");
        assert_eq!(out.get("authorization").unwrap(), "Bearer or-REALKEY");
    }

    /// A `data: {...}` SSE line split across two chunks must parse exactly
    /// once — no partial sniff on chunk 1, full parse on chunk 2's `\n`.
    #[test]
    fn split_sse_frame_across_chunks_parses_once() {
        let full_line = "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":42}}\n";
        let split_at = full_line.find("\"output_to").unwrap();
        let chunk1 = &full_line[..split_at];
        let chunk2 = &full_line[split_at..];

        let mut buf = String::new();
        let mut acc = UsageAcc::default();

        buf.push_str(chunk1);
        for line in drain_complete_lines(&mut buf) {
            if let Some(data) = line.strip_prefix("data: ") {
                if let Ok(frame) = serde_json::from_str::<serde_json::Value>(data) {
                    sniff(&frame, &mut acc);
                }
            }
        }
        assert_eq!(acc.completion_tokens, 0, "must not sniff before full line");

        buf.push_str(chunk2);
        for line in drain_complete_lines(&mut buf) {
            if let Some(data) = line.strip_prefix("data: ") {
                if let Ok(frame) = serde_json::from_str::<serde_json::Value>(data) {
                    sniff(&frame, &mut acc);
                }
            }
        }
        assert_eq!(acc.completion_tokens, 42, "must parse full frame once");
        assert!(
            buf.is_empty(),
            "buffer must be empty after complete line consumed"
        );
    }

    #[test]
    fn sniff_buffer_is_bounded_against_newlineless_stream() {
        let max = 64;
        let mut buf = String::new();
        buf.push_str(&"x".repeat(max + 10));
        assert!(drain_complete_lines(&mut buf).is_empty());
        bound_sniff_buffer(&mut buf, max);
        assert!(buf.is_empty(), "over-cap partial line must be dropped");

        buf.push_str("data: {\"type\":\"mes");
        bound_sniff_buffer(&mut buf, max);
        assert_eq!(
            buf, "data: {\"type\":\"mes",
            "under-cap partial must survive"
        );
    }

    #[test]
    fn sniff_recovers_after_buffer_reset() {
        let max = 64;
        let mut buf = String::new();
        let mut acc = UsageAcc::default();
        buf.push_str(&"y".repeat(max + 10));
        bound_sniff_buffer(&mut buf, max);
        buf.push_str("data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n");
        for line in drain_complete_lines(&mut buf) {
            if let Some(data) = line.strip_prefix("data: ") {
                if let Ok(frame) = serde_json::from_str::<serde_json::Value>(data) {
                    sniff(&frame, &mut acc);
                }
            }
        }
        assert_eq!(acc.completion_tokens, 7, "sniffing must resume after reset");
    }

    #[test]
    fn request_status_failure_on_4xx_5xx_or_abort() {
        assert_eq!(
            resolve_request_status(200, false, false),
            RequestStatus::Success
        );
        assert_eq!(
            resolve_request_status(200, true, false),
            RequestStatus::Failure
        );
        assert_eq!(
            resolve_request_status(401, false, false),
            RequestStatus::Failure
        );
        assert_eq!(
            resolve_request_status(429, false, false),
            RequestStatus::Failure
        );
        assert_eq!(
            resolve_request_status(500, false, false),
            RequestStatus::Failure
        );
        assert_eq!(
            resolve_request_status(503, true, false),
            RequestStatus::Failure
        );
        assert_eq!(
            resolve_request_status(200, false, true),
            RequestStatus::Failure,
            "an in-band error must fail the request even on a clean 200 stream"
        );
    }

    #[test]
    fn error_chain_follows_every_source() {
        let inner =
            std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "Connection refused");
        let outer = std::io::Error::other(inner);
        assert_eq!(error_chain(&outer), "Connection refused");
        let wrapped = std::io::Error::other(ChainLayer(outer));
        assert_eq!(
            error_chain(&wrapped),
            "client error (Connect): Connection refused"
        );
    }

    #[derive(Debug)]
    struct ChainLayer(std::io::Error);

    impl std::fmt::Display for ChainLayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("client error (Connect)")
        }
    }

    impl std::error::Error for ChainLayer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn bound_for_log_keeps_short_messages_unchanged() {
        assert_eq!(bound_for_log("short message", 200), "short message");
    }

    #[test]
    fn bound_for_log_caps_long_messages_with_ellipsis() {
        let long = "x".repeat(500);
        let out = bound_for_log(&long, 200);
        assert_eq!(out, format!("{}…", "x".repeat(200)));
    }

    #[test]
    fn bound_for_log_never_splits_a_utf8_char_boundary() {
        let s = "€".repeat(100);
        let out = bound_for_log(&s, 200);
        assert_eq!(out, format!("{}…", "€".repeat(66)));
    }

    #[test]
    fn bound_for_log_strips_control_characters_to_prevent_log_forging() {
        let out = bound_for_log("line one\nfake WARN\r\ninjected", 200);
        assert_eq!(out, "line one fake WARN  injected");
        assert!(!out.chars().any(|c| c.is_control()));
    }

    #[test]
    fn is_event_stream_matches_content_type_with_params_and_case() {
        let mut headers = HeaderMap::new();
        assert!(
            !is_event_stream(&headers),
            "missing content-type is not SSE"
        );

        headers.insert("content-type", "application/json".parse().unwrap());
        assert!(!is_event_stream(&headers));

        headers.insert("content-type", "text/event-stream".parse().unwrap());
        assert!(is_event_stream(&headers));

        headers.insert(
            "content-type",
            "Text/Event-Stream; charset=utf-8".parse().unwrap(),
        );
        assert!(is_event_stream(&headers), "params and case are tolerated");
    }

    #[test]
    fn generation_id_reads_the_openrouter_header() {
        let mut headers = HeaderMap::new();
        assert_eq!(generation_id(&headers), None, "no header, no id");

        headers.insert("x-generation-id", "gen-1781-abc".parse().unwrap());
        assert_eq!(generation_id(&headers).as_deref(), Some("gen-1781-abc"));

        headers.insert("x-generation-id", " gen-1781-abc ".parse().unwrap());
        assert_eq!(
            generation_id(&headers).as_deref(),
            Some("gen-1781-abc"),
            "surrounding whitespace is tolerated"
        );

        headers.insert(
            "x-generation-id",
            "msg_D1ZDR1ffBhjE6iopiVTd".parse().unwrap(),
        );
        assert_eq!(
            generation_id(&headers),
            None,
            "only a gen- id is a generation id"
        );

        headers.insert("x-generation-id", "".parse().unwrap());
        assert_eq!(generation_id(&headers), None, "an empty header is no id");
    }

    #[test]
    fn a_header_generation_id_survives_a_msg_body_id() {
        let mut acc = UsageAcc {
            gen_id: Some("gen-1781-abc".to_string()),
            ..UsageAcc::default()
        };
        let frame = serde_json::json!({
            "type": "message_start",
            "message": {"id": "msg_D1ZDR1ffBhjE6iopiVTd", "usage": {"input_tokens": 3, "output_tokens": 1}}
        });
        sniff(&frame, &mut acc);
        let line = acc
            .finish(
                "openrouter/m",
                1,
                "openrouter",
                "openrouter",
                RequestStatus::Success,
            )
            .unwrap();
        assert_eq!(line.gen_id.as_deref(), Some("gen-1781-abc"));
        assert_eq!(
            line.response_id.as_deref(),
            Some("msg_D1ZDR1ffBhjE6iopiVTd")
        );
    }

    fn route(prefix: &str, provider_kind: &str) -> Route {
        Route {
            prefix: prefix.to_string(),
            base_url: "http://upstream".to_string(),
            auth: Auth::Bare(BareAuth::None),
            provider_kind: provider_kind.to_string(),
            provider_id: prefix.to_string(),
            headers: Default::default(),
            format: Format::Messages,
        }
    }

    #[test]
    fn anthropic_route_is_told_apart_by_kind_then_by_prefix() {
        assert!(is_anthropic_route(&route("anthropic", "anthropic_oauth")));
        assert!(is_anthropic_route(&route("anthropic", "anthropic_api_key")));
        assert!(!is_anthropic_route(&route("local", "local")));
        assert!(!is_anthropic_route(&route("openrouter", "openrouter")));
        assert!(
            is_anthropic_route(&route("anthropic", "")),
            "a route file without provider_kind keeps the anthropic prefix native"
        );
        assert!(!is_anthropic_route(&route("local", "")));
    }

    #[test]
    fn mid_conversation_system_turn_is_any_system_role_in_messages() {
        let with = |messages: serde_json::Value| json!({"model": "local/x", "messages": messages});
        assert!(has_mid_conversation_system_turn(&with(json!([
            {"role": "user", "content": "hi"},
            {"role": "system", "content": [{"type": "text", "text": "reminder"}]}
        ]))));
        assert!(has_mid_conversation_system_turn(&with(json!([
            {"role": "system", "content": "first"},
            {"role": "user", "content": "hi"}
        ]))));
        assert!(!has_mid_conversation_system_turn(&with(json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "hello"}
        ]))));
        assert!(!has_mid_conversation_system_turn(&with(json!([]))));
        assert!(!has_mid_conversation_system_turn(
            &json!({"model": "local/x", "system": "top-level system prompt stays allowed"})
        ));
        assert!(!has_mid_conversation_system_turn(
            &json!({"model": "local/x", "messages": "not an array"})
        ));
    }

    #[test]
    fn only_a_routed_model_with_a_system_turn_is_rejected() {
        let cfg = Config {
            routes: vec![
                route("anthropic", "anthropic_oauth"),
                route("local", "local"),
            ],
            ..Default::default()
        };
        let system_turn = json!([
            {"role": "user", "content": "hi"},
            {"role": "system", "content": "reminder"}
        ]);
        let routed = json!({"model": "local/qwen3.8-27b", "messages": system_turn});
        assert_eq!(
            reject_routed_mid_conversation_system(&cfg, &routed).map(|r| r.status()),
            Some(StatusCode::BAD_REQUEST),
            "a routed system turn must be answered locally"
        );

        let native = json!({"model": "claude-sonnet-5", "messages": system_turn});
        assert!(reject_routed_mid_conversation_system(&cfg, &native).is_none());

        let plain =
            json!({"model": "local/qwen3.8-27b", "messages": [{"role": "user", "content": "hi"}]});
        assert!(reject_routed_mid_conversation_system(&cfg, &plain).is_none());

        let unrouted = json!({"model": "nowhere/model", "messages": system_turn});
        assert!(
            reject_routed_mid_conversation_system(&cfg, &unrouted).is_none(),
            "an unknown prefix keeps its existing no-route answer"
        );
        assert!(
            reject_routed_mid_conversation_system(&cfg, &json!({"messages": system_turn}))
                .is_none()
        );
    }
}
