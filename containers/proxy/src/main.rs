//! Per-project LLM forwarder and git transport: routes LLM requests by wire format, tokenizes and
//! detokenizes them both ways, and is the sole appender of the usage JSONL.

use std::sync::Arc;

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
    Router,
};

mod audit;
mod caller_auth;
mod codec;
mod config;
mod count_tokens;
mod forward;
mod git;
mod headers;
mod keys;
mod ner;
mod pii;
mod rewrite;
mod router;
pub(crate) mod usage;

use config::Config;

/// Header the `claude` container sends with the per-project caller secret.
const CALLER_AUTH_HEADER: &str = "x-speedwave-proxy-auth";

const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024 * 1024;

/// Rejects model-endpoint callers lacking the per-project secret: the proxy shares the
/// network with every worker, which could else relay the real key (confused deputy).
async fn require_caller_auth(
    State(cfg): State<Arc<Config>>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let expected = match caller_auth::expected(&cfg) {
        caller_auth::Expected::Unrestricted => return Ok(next.run(request).await),
        caller_auth::Expected::Unavailable => return Err(StatusCode::UNAUTHORIZED),
        caller_auth::Expected::Token(token) => token,
    };
    let presented = headers
        .get(CALLER_AUTH_HEADER)
        .and_then(|v| v.to_str().ok());
    if presented.is_some_and(|p| caller_auth::matches(p, &expected)) {
        Ok(next.run(request).await)
    } else {
        log::warn!("rejected model request with missing or invalid caller auth");
        Err(StatusCode::UNAUTHORIZED)
    }
}

fn build_router(cfg: Arc<Config>) -> Router {
    let guarded = Router::new()
        .route("/v1/messages", post(forward::messages))
        .route("/v1/messages/count_tokens", post(count_tokens::shim))
        .route("/r/{route}/v1/responses", post(forward::responses))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            cfg.clone(),
            require_caller_auth,
        ));
    Router::new()
        .route("/git/{host}/{*path}", axum::routing::any(git::handler))
        .route(
            "/health",
            get(|| async { ([("content-type", "application/json")], r#"{"status":"ok"}"#) }),
        )
        .merge(guarded)
        .with_state(cfg)
}

#[tokio::main]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let config_path =
        std::env::var("SPW_CONFIG_PATH").unwrap_or_else(|_| "/config/proxy.json".to_string());
    let cfg = match Config::load_from(std::path::Path::new(&config_path)) {
        Ok(c) => {
            log::info!("loaded {} route(s) from {config_path}", c.routes.len());
            Arc::new(c)
        }
        Err(e) => {
            log::error!("failed to load proxy config from {config_path}: {e}");
            std::process::exit(1);
        }
    };
    let app = build_router(cfg);
    let listener = match tokio::net::TcpListener::bind("0.0.0.0:4000").await {
        Ok(l) => l,
        Err(e) => {
            log::error!("failed to bind 0.0.0.0:4000: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = axum::serve(listener, app).await {
        log::error!("server error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test fixture setup, failure aborts the test"
    )]
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use bytes::Bytes;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_config() -> Arc<Config> {
        Arc::new(Config::default())
    }

    #[tokio::test]
    async fn health_returns_status_ok() {
        let app = build_router(test_config());
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: Bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], br#"{"status":"ok"}"#);
    }

    async fn spawn_mock_sse_backend() -> std::net::SocketAddr {
        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(|| async {
                    let sse = concat!(
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_test\",\"usage\":{\"input_tokens\":10}}}\n\n",
                        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
                        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n",
                        "data: [DONE]\n\n",
                    );
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        sse,
                    )
                        .into_response()
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    /// Mock SSE backend that completes a content block, then emits an in-band `error` event
    /// (Anthropic's mid-stream failure shape) before a normal, well-terminated stream end.
    async fn spawn_mock_sse_backend_with_in_band_error() -> std::net::SocketAddr {
        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(|| async {
                    let sse = concat!(
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_err\",\"usage\":{\"input_tokens\":10}}}\n\n",
                        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
                        "data: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"Internal server error\"}}\n\n",
                    );
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        sse,
                    )
                        .into_response()
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    /// Mock SSE backend that echoes `text` back as a single content delta — used to simulate
    /// a model response that still carries a PII token span and/or a keyword alias exactly as
    /// the proxy's outbound scan left them, so the inbound rewrite can be exercised end to end.
    async fn spawn_mock_sse_backend_with_text(text: String) -> std::net::SocketAddr {
        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(move || {
                    let text = text.clone();
                    async move {
                        let delta = serde_json::json!({
                            "type": "content_block_delta",
                            "delta": {"type": "text_delta", "text": text}
                        });
                        let sse = format!("data: {delta}\n\ndata: [DONE]\n\n");
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            sse,
                        )
                            .into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    /// Mock SSE backend that echoes `text` split into tiny `text_delta` events with `event:`
    /// lines and start/stop framing — the real API's streaming shape, where a token span
    /// never fits inside one delta fragment.
    async fn spawn_mock_sse_backend_with_split_text(text: String) -> std::net::SocketAddr {
        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(move || {
                    let text = text.clone();
                    async move {
                        let mut sse = String::from(
                            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                        );
                        let chars: Vec<char> = text.chars().collect();
                        for piece in chars.chunks(4) {
                            let delta = serde_json::json!({
                                "type": "content_block_delta",
                                "index": 0,
                                "delta": {"type": "text_delta", "text": piece.iter().collect::<String>()}
                            });
                            sse.push_str(&format!(
                                "event: content_block_delta\ndata: {delta}\n\n"
                            ));
                        }
                        sse.push_str("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
                        sse.push_str("data: [DONE]\n\n");
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            sse,
                        )
                            .into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    /// Mock backend that captures the raw request body it received (for asserting what the
    /// proxy actually forwards) and replies with a minimal SSE-shaped 200.
    async fn spawn_capturing_backend() -> (
        std::net::SocketAddr,
        std::sync::Arc<tokio::sync::Mutex<Vec<u8>>>,
    ) {
        use axum::response::IntoResponse;
        let captured = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let captured_for_handler = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(move |body: Bytes| {
                    let captured = captured_for_handler.clone();
                    async move {
                        *captured.lock().await = body.to_vec();
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            "data: [DONE]\n\n",
                        )
                            .into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        (addr, captured)
    }

    /// Raw TCP mock: writes a chunked SSE response with a `message_start` frame, then drops
    /// the connection without the terminating `0\r\n\r\n` — the byte stream must yield `Err`.
    async fn spawn_aborting_chunked_backend() -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let mut received = Vec::new();
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                received.extend_from_slice(&buf[..n]);
                if n == 0 || received.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let headers = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: text/event-stream\r\n",
                "Transfer-Encoding: chunked\r\n",
                "\r\n",
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            let chunk = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_abort\",\"usage\":{\"input_tokens\":10}}}\n\n";
            let framed = format!("{size:x}\r\n{chunk}\r\n", size = chunk.len());
            socket.write_all(framed.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            drop(socket);
        });
        addr
    }

    fn config_pointing_at(addr: &std::net::SocketAddr, usage_path: std::path::PathBuf) -> Config {
        use crate::router::{Auth, Route};
        Config {
            routes: vec![Route {
                prefix: "local".to_string(),
                base_url: format!("http://{addr}"),
                auth: Auth::Swap {
                    env: "SPW_KEY_LOCAL".to_string(),
                    scheme: crate::router::Scheme::None,
                },
                provider_kind: "local".to_string(),
                provider_id: "local".to_string(),
                headers: Default::default(),
                format: crate::codec::Format::Messages,
            }],
            usage_path,
            ..Default::default()
        }
    }

    /// Polls `path` every 10ms for up to 2s until it exists with at least one line —
    /// avoids a race with the usage-writer task on a loaded CI runner.
    async fn wait_for_usage_lines(path: &std::path::Path) -> Vec<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Ok(contents) = std::fs::read_to_string(path) {
                let lines: Vec<String> = contents.lines().map(str::to_string).collect();
                if !lines.is_empty() {
                    return lines;
                }
            }
            if std::time::Instant::now() >= deadline {
                return Vec::new();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn relays_stream_and_appends_one_usage_line() {
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");

        let addr = spawn_mock_sse_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let cfg = Arc::new(config_pointing_at(&addr, usage_path.clone()));
        let app = build_router(cfg);

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let lines = wait_for_usage_lines(&usage_path).await;
        assert_eq!(
            lines.len(),
            1,
            "expected exactly one usage line, got: {lines:?}"
        );
        assert!(
            lines[0].contains("\"completion_tokens\":"),
            "usage line must contain completion_tokens: {}",
            lines[0]
        );
        let parsed: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert!(
            parsed["completion_tokens"].as_u64().unwrap_or(0) > 0,
            "completion_tokens must be non-zero: {}",
            lines[0]
        );
        assert_eq!(
            parsed["status"], "success",
            "a normal message_delta stream must not be classified as a failure: {}",
            lines[0]
        );
    }

    async fn usage_line_for_request(session_header: Option<&str>) -> serde_json::Value {
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");
        let addr = spawn_mock_sse_backend().await;
        let app = build_router(Arc::new(config_pointing_at(&addr, usage_path.clone())));

        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/messages")
            .header("content-type", "application/json");
        if let Some(value) = session_header {
            request = request.header("x-claude-code-session-id", value);
        }
        let resp = app
            .oneshot(
                request
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let lines = wait_for_usage_lines(&usage_path).await;
        assert_eq!(lines.len(), 1, "expected one usage line, got: {lines:?}");
        serde_json::from_str(&lines[0]).unwrap()
    }

    #[tokio::test]
    async fn usage_line_carries_session_hash_only_when_the_session_header_is_sent() {
        let with_session =
            usage_line_for_request(Some("6f1c2a9e-4b7d-4c1e-9a3f-0d2b8e5c7a41")).await;
        assert_eq!(
            with_session["session_hash"],
            "b651b3f34e51109a5a5cd32efbb86cf6be94ec58d212caafee9d34a6a93c6b04"
        );

        let without_session = usage_line_for_request(None).await;
        assert!(
            without_session.get("session_hash").is_none(),
            "no header must mean no field: {without_session}"
        );

        let empty_session = usage_line_for_request(Some("")).await;
        assert!(
            empty_session.get("session_hash").is_none(),
            "an empty header must mean no field: {empty_session}"
        );
    }

    /// An in-band `{"type":"error"}` frame after a completed content block, with a proper
    /// stream end, must still mark the usage line as a failure — not a success.
    #[tokio::test]
    async fn in_band_error_after_content_block_marks_usage_failure() {
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");

        let addr = spawn_mock_sse_backend_with_in_band_error().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let cfg = Arc::new(config_pointing_at(&addr, usage_path.clone()));
        let app = build_router(cfg);

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            resp.status(),
            200,
            "Anthropic sends in-band errors under a 200, not a 4xx/5xx"
        );
        let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body_text = String::from_utf8_lossy(&body_bytes);
        assert!(
            body_text.contains(
                r#"data: {"type":"error","error":{"type":"api_error","message":"Internal server error"}}"#
            ),
            "the error frame must reach the client byte-for-byte: {body_text}"
        );

        let lines = wait_for_usage_lines(&usage_path).await;
        assert_eq!(
            lines.len(),
            1,
            "expected exactly one usage line, got: {lines:?}"
        );
        let parsed: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(
            parsed["status"], "failure",
            "an in-band error must mark the usage line as failure: {}",
            lines[0]
        );
    }

    /// An aborted byte stream (upstream closes the socket mid-body without the chunked
    /// terminator) must mark the usage line as a failure.
    #[tokio::test]
    async fn aborted_byte_stream_marks_usage_failure() {
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");

        let addr = spawn_aborting_chunked_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let cfg = Arc::new(config_pointing_at(&addr, usage_path.clone()));
        let app = build_router(cfg);

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await;

        let lines = wait_for_usage_lines(&usage_path).await;
        assert_eq!(
            lines.len(),
            1,
            "expected exactly one usage line, got: {lines:?}"
        );
        let parsed: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(
            parsed["status"], "failure",
            "an aborted byte stream must mark the usage line as failure: {}",
            lines[0]
        );
    }

    struct SilentBackend {
        addr: std::net::SocketAddr,
        request_received: tokio::sync::oneshot::Receiver<()>,
        closed: tokio::sync::oneshot::Receiver<()>,
    }

    async fn spawn_silent_backend(send_headers: bool) -> SilentBackend {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (received_tx, request_received) = tokio::sync::oneshot::channel();
        let (closed_tx, closed) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let mut received = Vec::new();
            while !received.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&buf[..n]);
            }
            let _ = received_tx.send(());
            if send_headers {
                let headers = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Transfer-Encoding: chunked\r\n",
                    "\r\n",
                );
                socket.write_all(headers.as_bytes()).await.unwrap();
                socket.flush().await.unwrap();
            }
            loop {
                match socket.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            let _ = closed_tx.send(());
        });
        SilentBackend {
            addr,
            request_received,
            closed,
        }
    }

    async fn send_then_hang_up(
        upstream: std::net::SocketAddr,
        request_received: tokio::sync::oneshot::Receiver<()>,
        wait_for_head: bool,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let usage_dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(config_pointing_at(
            &upstream,
            usage_dir.path().join("usage.jsonl"),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, build_router(cfg)).await.unwrap();
        });

        let body =
            r#"{"model":"local/x","stream":true,"messages":[{"role":"user","content":"hi"}]}"#;
        let request = format!(
            "POST /v1/messages HTTP/1.1\r\nHost: proxy\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut client = tokio::net::TcpStream::connect(proxy_addr).await.unwrap();
        client.write_all(request.as_bytes()).await.unwrap();
        if wait_for_head {
            let mut head = Vec::new();
            let mut buf = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = client.read(&mut buf).await.unwrap();
                assert_ne!(n, 0, "proxy closed before sending the response head");
                head.extend_from_slice(&buf[..n]);
            }
            assert!(
                head.starts_with(b"HTTP/1.1 200"),
                "{}",
                String::from_utf8_lossy(&head)
            );
        } else {
            let forwarded =
                tokio::time::timeout(std::time::Duration::from_secs(10), request_received).await;
            assert!(
                matches!(forwarded, Ok(Ok(()))),
                "the proxy never forwarded the request to the upstream"
            );
        }
        drop(client);
    }

    #[tokio::test]
    async fn client_hang_up_after_the_response_head_closes_a_silent_upstream() {
        let backend = spawn_silent_backend(true).await;
        send_then_hang_up(backend.addr, backend.request_received, true).await;
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), backend.closed).await;
        assert!(
            matches!(outcome, Ok(Ok(()))),
            "the proxy must drop a silent upstream once its client is gone"
        );
    }

    #[tokio::test]
    async fn client_hang_up_before_the_response_head_closes_the_upstream() {
        let backend = spawn_silent_backend(false).await;
        send_then_hang_up(backend.addr, backend.request_received, false).await;
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), backend.closed).await;
        assert!(
            matches!(outcome, Ok(Ok(()))),
            "the proxy must drop the upstream request once its client is gone"
        );
    }

    #[tokio::test]
    async fn v1_follows_a_rotated_caller_token_without_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = caller_file(dir.path(), "first").unwrap();
        let cfg = Arc::new(Config {
            caller_token_file: Some(file.clone()),
            ..Config::default()
        });
        assert_ne!(v1_status_with(cfg.clone(), "first").await, 401);
        std::fs::write(&file, "second").unwrap();
        assert_eq!(v1_status_with(cfg.clone(), "first").await, 401);
        assert_ne!(v1_status_with(cfg, "second").await, 401);
    }

    #[tokio::test]
    async fn v1_is_rejected_while_the_caller_token_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(Config {
            caller_token_file: Some(dir.path().join("caller-token")),
            ..Config::default()
        });
        assert_eq!(v1_status_with(cfg, "anything").await, 401);
    }

    #[tokio::test]
    async fn v1_rejected_without_caller_token_when_configured() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(Config {
            caller_token_file: caller_file(dir.path(), "secret-abc"),
            ..Config::default()
        });
        let app = build_router(cfg);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .body(Body::from(r#"{"model":"local/x"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 401, "missing caller auth must be rejected");
    }

    #[tokio::test]
    async fn v1_rejected_with_wrong_caller_token() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(Config {
            caller_token_file: caller_file(dir.path(), "secret-abc"),
            ..Config::default()
        });
        let app = build_router(cfg);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header(CALLER_AUTH_HEADER, "wrong")
                    .body(Body::from(r#"{"model":"local/x"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);
    }

    async fn post_messages_of(bytes: usize) -> StatusCode {
        build_router(test_config())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(vec![b'x'; bytes]))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn a_messages_body_above_axums_two_mib_default_reaches_the_handler() {
        let status = post_messages_of(3 * 1024 * 1024).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a 3 MiB body must be parsed (and rejected as invalid JSON), not refused as too large"
        );
    }

    #[tokio::test]
    async fn a_messages_body_up_to_the_upstream_cap_reaches_the_handler() {
        let status = post_messages_of(MAX_REQUEST_BODY_BYTES).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_messages_body_over_the_upstream_cap_is_refused_as_too_large() {
        let status = post_messages_of(MAX_REQUEST_BODY_BYTES + 1).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn health_needs_no_caller_token() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(Config {
            caller_token_file: caller_file(dir.path(), "secret-abc"),
            ..Config::default()
        });
        let app = build_router(cfg);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "health probe must not require auth");
    }

    #[tokio::test]
    async fn v1_allowed_with_correct_caller_token() {
        let usage_dir = tempfile::tempdir().unwrap();
        let addr = spawn_mock_sse_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        let dir = tempfile::tempdir().unwrap();
        cfg.caller_token_file = caller_file(dir.path(), "secret-abc");
        let app = build_router(Arc::new(cfg));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .header(CALLER_AUTH_HEADER, "secret-abc")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "correct caller token must pass");
    }

    fn caller_file(dir: &std::path::Path, value: &str) -> Option<std::path::PathBuf> {
        let path = dir.join("caller-token");
        std::fs::write(&path, value).unwrap();
        Some(path)
    }

    async fn v1_status_with(cfg: Arc<Config>, presented: &str) -> StatusCode {
        build_router(cfg)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header(CALLER_AUTH_HEADER, presented)
                    .body(Body::from(r#"{"model":"local/x"}"#))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn count_tokens_shim_returns_200_with_zero_input_tokens() {
        let app = build_router(test_config());
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages/count_tokens")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"claude-opus-4-8","messages":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: Bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["input_tokens"], 0);
    }

    #[tokio::test]
    async fn v1_messages_scans_and_tokenizes_before_forwarding() {
        let usage_dir = tempfile::tempdir().unwrap();
        let (addr, captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let cfg = Arc::new(config_pointing_at(
            &addr,
            usage_dir.path().join("usage.jsonl"),
        ));
        let app = build_router(cfg);

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"local/x","system":"contact bob@example.com","messages":[{"role":"user","content":"hi alice@example.com"}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let body_sent = captured.lock().await.clone();
        let parsed: serde_json::Value = serde_json::from_slice(&body_sent).unwrap();
        assert!(!parsed["system"]
            .as_str()
            .unwrap()
            .contains("bob@example.com"));
        assert!(parsed["system"].as_str().unwrap().contains("[EMAIL:TOKEN_"));
        assert!(!parsed["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("alice@example.com"));
        assert_eq!(
            parsed["model"], "x",
            "route prefix must still be stripped after scanning"
        );
    }

    /// Regression guard: the anthropic passthrough leg (bare model, no route prefix) rebuilds
    /// its outbound body from `parsed`/`scanned_body`, not the raw inbound `body` — swapping
    /// `forward.rs::strip_model_prefix`'s first argument back to `&body` must turn this red.
    #[tokio::test]
    async fn v1_messages_anthropic_passthrough_scans_and_tokenizes_before_forwarding() {
        use crate::router::{Auth, BareAuth, Route};
        let usage_dir = tempfile::tempdir().unwrap();
        let (addr, captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.routes.push(Route {
            prefix: "anthropic".to_string(),
            base_url: format!("http://{addr}"),
            auth: Auth::Bare(BareAuth::Passthrough),
            provider_kind: "anthropic_oauth".to_string(),
            provider_id: "anthropic".to_string(),
            headers: Default::default(),
            format: crate::codec::Format::Messages,
        });
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"claude-opus-4-8","system":"PESEL 44051401359, contact bob@example.com","messages":[{"role":"user","content":"hi alice@example.com"}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let body_sent = captured.lock().await.clone();
        let parsed: serde_json::Value = serde_json::from_slice(&body_sent).unwrap();
        assert_eq!(
            parsed["model"], "claude-opus-4-8",
            "anthropic passthrough has no prefix to strip"
        );
        let system = parsed["system"].as_str().unwrap();
        assert!(
            !system.contains("bob@example.com"),
            "system email leaked: {system}"
        );
        assert!(
            !system.contains("44051401359"),
            "system PESEL leaked: {system}"
        );
        assert!(
            system.contains("[EMAIL:TOKEN_"),
            "system not tokenized: {system}"
        );
        assert!(
            system.contains("[PESEL:TOKEN_"),
            "system not tokenized: {system}"
        );
        let content = parsed["messages"][0]["content"].as_str().unwrap();
        assert!(
            !content.contains("alice@example.com"),
            "message content leaked: {content}"
        );
        assert!(
            content.contains("[EMAIL:TOKEN_"),
            "message content not tokenized: {content}"
        );
    }

    #[tokio::test]
    async fn v1_messages_without_any_llm_route_is_answered_locally_in_the_anthropic_error_format() {
        let usage_dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            usage_path: usage_dir.path().join("usage.jsonl"),
            ..Default::default()
        };
        let app = build_router(Arc::new(cfg));

        for model in ["none/none", "claude-opus-4-8"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/messages")
                        .header("content-type", "application/json")
                        .body(Body::from(format!(
                            r#"{{"model":"{model}","messages":[{{"role":"user","content":"hi"}}]}}"#
                        )))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), 400, "model {model}");
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                parsed,
                serde_json::json!({
                    "type": "error",
                    "error": {
                        "type": "invalid_request_error",
                        "message": "No LLM provider selected. Choose one in Speedwave Desktop \u{2192} Projects \u{2192} your project \u{2192} LLM provider."
                    }
                }),
                "model {model}"
            );
        }
        assert!(
            !usage_dir.path().join("usage.jsonl").exists(),
            "a locally answered request is not a usage line"
        );
    }

    #[tokio::test]
    async fn v1_messages_reaches_a_gateway_path_prefix_with_the_route_headers_and_the_login() {
        use axum::response::IntoResponse;
        let received = std::sync::Arc::new(tokio::sync::Mutex::new(None));
        let received_by_handler = received.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/api/ai-egress/anthropic/v1/messages",
                axum::routing::post(move |headers: axum::http::HeaderMap| {
                    let received = received_by_handler.clone();
                    async move {
                        *received.lock().await = Some(headers);
                        (
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            "{}",
                        )
                            .into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("proxy.json");
        std::fs::write(
            &config_path,
            format!(
                r#"{{"routes":[{{"prefix":"anthropic","base_url":"http://{addr}/api/ai-egress/anthropic","auth":"passthrough","provider_kind":"anthropic_oauth","provider_id":"anthropic","headers":{{"X-Auditor-Host-Token":"TOKEN_HOSTA","X-Auditor-Project":"acme"}}}}]}}"#
            ),
        )
        .unwrap();
        let mut cfg = Config::load_from(&config_path).unwrap();
        cfg.usage_path = dir.path().join("usage.jsonl");
        cfg.caller_token_file = None;
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer user-login")
                    .body(Body::from(
                        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let headers = received.lock().await.clone().unwrap();
        assert_eq!(headers["x-auditor-host-token"], "TOKEN_HOSTA");
        assert_eq!(headers["x-auditor-project"], "acme");
        assert_eq!(headers["authorization"], "Bearer user-login");
    }

    #[tokio::test]
    async fn v1_messages_answers_a_routed_system_turn_with_the_rejection_token_and_never_calls_upstream(
    ) {
        use crate::router::{Auth, BareAuth, Route};
        let usage_dir = tempfile::tempdir().unwrap();
        let audit_dir = tempfile::tempdir().unwrap();
        let (addr, captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.routes.push(Route {
            prefix: "my-or".to_string(),
            base_url: format!("http://{addr}"),
            auth: Auth::Bare(BareAuth::None),
            provider_kind: "openrouter".to_string(),
            provider_id: "my-or".to_string(),
            headers: Default::default(),
            format: crate::codec::Format::Messages,
        });
        cfg.audit_dir = Some(audit_dir.path().to_path_buf());
        let app = build_router(Arc::new(cfg));

        for model in ["local/qwen3.8-27b", "my-or/anthropic/claude-sonnet-5"] {
            let body = serde_json::json!({
                "model": model,
                "messages": [
                    {"role": "user", "content": "hi"},
                    {"role": "system", "content": [{"type": "text", "text": "mail bob@example.com"}]}
                ]
            });
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/messages")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), 400, "{model}");
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(parsed["type"], "error", "{model}");
            assert_eq!(parsed["error"]["type"], "invalid_request_error", "{model}");
            assert_eq!(
                parsed["error"]["message"], "capability_rejected: mid_conv_system",
                "{model}: Claude Code matches the whole message exactly"
            );
        }
        assert!(
            captured.lock().await.is_empty(),
            "a rejected system turn must never reach the upstream"
        );
        assert_eq!(
            std::fs::read_dir(audit_dir.path()).unwrap().count(),
            0,
            "a request answered locally leaves no PII audit entry"
        );
    }

    #[tokio::test]
    async fn v1_messages_forwards_an_anthropic_system_turn_unchanged() {
        use crate::router::{Auth, BareAuth, Route};
        let usage_dir = tempfile::tempdir().unwrap();
        let (addr, captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.routes.push(Route {
            prefix: "anthropic".to_string(),
            base_url: format!("http://{addr}"),
            auth: Auth::Bare(BareAuth::Passthrough),
            provider_kind: "anthropic_oauth".to_string(),
            provider_id: "anthropic".to_string(),
            headers: Default::default(),
            format: crate::codec::Format::Messages,
        });
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"claude-sonnet-5","messages":[{"role":"user","content":"hi"},{"role":"system","content":"reminder"}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let body_sent = captured.lock().await.clone();
        let parsed: serde_json::Value = serde_json::from_slice(&body_sent).unwrap();
        assert_eq!(parsed["messages"][1]["role"], "system");
        assert_eq!(parsed["messages"][1]["content"], "reminder");
    }

    #[tokio::test]
    async fn v1_messages_rejects_with_5xx_when_pii_engine_failed_and_never_calls_upstream() {
        let usage_dir = tempfile::tempdir().unwrap();
        let (addr, captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.pii = Arc::new(crate::pii::PiiEngineState::Failed("boom".to_string()));
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"local/x","system":"secret@example.com"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(resp.status().is_server_error());
        assert!(
            captured.lock().await.is_empty(),
            "engine failure must never reach the upstream"
        );
    }

    #[tokio::test]
    async fn unreachable_upstream_answers_502_naming_the_connection_cause() {
        let usage_dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = listener.local_addr().unwrap();
        drop(listener);
        let cfg = Arc::new(config_pointing_at(
            &closed,
            usage_dir.path().join("usage.jsonl"),
        ));
        let resp = build_router(cfg)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","messages":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 502);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let error = parsed["error"].as_str().unwrap();
        assert!(error.starts_with("upstream error: "), "{error}");
        assert!(
            error.contains("os error"),
            "the 502 must carry the root cause, not only reqwest's top line: {error}"
        );
        assert!(
            !error.contains("http://") && !error.contains("/v1/messages"),
            "the upstream URL stays out of the error, only its host is logged: {error}"
        );
    }

    #[tokio::test]
    async fn v1_messages_audits_detections_to_audit_dir() {
        let usage_dir = tempfile::tempdir().unwrap();
        let audit_dir = tempfile::tempdir().unwrap();
        let (addr, _captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.audit_dir = Some(audit_dir.path().to_path_buf());
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"local/x","system":"contact bob@example.com"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let audit_path = audit_dir.path().join("audit-proxy.jsonl");
        let contents = std::fs::read_to_string(&audit_path).unwrap();
        let line: serde_json::Value =
            serde_json::from_str(contents.lines().next().unwrap()).unwrap();
        assert_eq!(line["layer"], "llm-request");
        assert_eq!(line["category"], "EMAIL");
        assert_eq!(line["action"], "tokenized");
        assert_eq!(line["session"], serde_json::Value::Null);
        assert_eq!(line["tool"], serde_json::Value::Null);
    }

    /// Full round trip end to end: what the outbound scan leaves in a request
    /// (a PII token span plus a masked keyword alias) is exactly what a real model would
    /// echo back; the inbound rewrite must hand the client the original plaintext, with no
    /// token span or alias surviving in the streamed response body (design doc §5.1/§7.3).
    #[tokio::test]
    async fn v1_messages_detokenizes_pii_and_unmasks_keywords_in_streamed_response() {
        let policy_json = r#"{
            "version": 3,
            "source": { "policies": [], "forced": [] },
            "rules": [
                { "id": "EMAIL", "displayName": "E-mail", "patterns": ["[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\\.[a-zA-Z]{2,}"], "caseSensitive": true, "tokenize": true, "log": false }
            ],
            "keywords": [
                { "match": "Coca-Cola", "alias": "Brandex", "caseSensitive": true }
            ]
        }"#;
        let policy = speedwave_pii_engine::compile_policy_v3(policy_json).unwrap();
        let key = speedwave_pii_engine::EngineKey::from_bytes([9u8; 32]);

        let mut body = serde_json::json!({"system": "Contact bob@example.com at Coca-Cola"});
        crate::pii::scan_request_with_external(
            crate::codec::Format::Messages.codec(),
            &policy,
            &key,
            &mut body,
            None,
        )
        .unwrap();
        let upstream_echo = body["system"].as_str().unwrap().to_string();
        assert!(upstream_echo.contains("[EMAIL:TOKEN_"));
        assert!(upstream_echo.contains("Brandex"));

        let usage_dir = tempfile::tempdir().unwrap();
        let addr = spawn_mock_sse_backend_with_text(upstream_echo).await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.pii = std::sync::Arc::new(crate::pii::PiiEngineState::Ready { policy, key });
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body_text = String::from_utf8_lossy(&body_bytes);

        assert!(
            body_text.contains("Contact bob@example.com at Coca-Cola"),
            "response must be fully detokenized and unmasked: {body_text}"
        );
        assert!(
            !body_text.contains("TOKEN_"),
            "no literal PII token may reach the agent: {body_text}"
        );
        assert!(
            !body_text.contains("Brandex"),
            "no keyword alias may reach the agent: {body_text}"
        );
    }

    /// Concatenated `text_delta` payloads of an SSE body (test-side reassembly).
    fn collect_text_deltas(body: &str) -> String {
        let mut text = String::new();
        for line in body.lines() {
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let Ok(frame) = serde_json::from_str::<serde_json::Value>(data) else {
                continue;
            };
            if frame["type"] == "content_block_delta" {
                if let Some(s) = frame["delta"]["text"].as_str() {
                    text.push_str(s);
                }
            }
        }
        text
    }

    /// The production failure shape: a token span split across many tiny delta events must
    /// still be detokenized and the keyword alias unmasked; framing events pass through.
    #[tokio::test]
    async fn v1_messages_detokenizes_span_split_across_streamed_delta_events() {
        let policy_json = r#"{
            "version": 3,
            "source": { "policies": [], "forced": [] },
            "rules": [
                { "id": "EMAIL", "displayName": "E-mail", "patterns": ["[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\\.[a-zA-Z]{2,}"], "caseSensitive": true, "tokenize": true, "log": false }
            ],
            "keywords": [
                { "match": "Coca-Cola", "alias": "Brandex", "caseSensitive": true }
            ]
        }"#;
        let policy = speedwave_pii_engine::compile_policy_v3(policy_json).unwrap();
        let key = speedwave_pii_engine::EngineKey::from_bytes([9u8; 32]);

        let original = "Contact user.ee7b972986@example.com at Coca-Cola";
        let mut body = serde_json::json!({ "system": original });
        crate::pii::scan_request_with_external(
            crate::codec::Format::Messages.codec(),
            &policy,
            &key,
            &mut body,
            None,
        )
        .unwrap();
        let upstream_echo = body["system"].as_str().unwrap().to_string();
        assert!(upstream_echo.contains("[EMAIL:TOKEN_"));
        assert!(upstream_echo.contains("Brandex"));

        let usage_dir = tempfile::tempdir().unwrap();
        let addr = spawn_mock_sse_backend_with_split_text(upstream_echo).await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let mut cfg = config_pointing_at(&addr, usage_dir.path().join("usage.jsonl"));
        cfg.pii = std::sync::Arc::new(crate::pii::PiiEngineState::Ready { policy, key });
        let app = build_router(Arc::new(cfg));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body_text = String::from_utf8_lossy(&body_bytes);

        assert_eq!(
            collect_text_deltas(&body_text),
            original,
            "reassembled delta text must equal the pre-scan original: {body_text}"
        );
        assert!(
            !body_text.contains("TOKEN_"),
            "no literal PII token may reach the agent: {body_text}"
        );
        assert!(
            !body_text.contains("Brandex"),
            "no keyword alias may reach the agent: {body_text}"
        );
        assert!(body_text.contains("content_block_start"));
        assert!(body_text.contains("content_block_stop"));
        assert!(body_text.contains("data: [DONE]"));
    }

    /// Mock host NER detector: answers `status` with `body`, counting calls and capturing
    /// the last request body.
    async fn spawn_mock_ner(
        status: u16,
        body: &'static str,
    ) -> (
        std::net::SocketAddr,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        std::sync::Arc<tokio::sync::Mutex<Vec<u8>>>,
    ) {
        use axum::response::IntoResponse;
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let (calls_h, seen_h) = (calls.clone(), seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/detect",
                axum::routing::post(move |headers: HeaderMap, req: Bytes| {
                    let (calls, seen) = (calls_h.clone(), seen_h.clone());
                    async move {
                        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        *seen.lock().await = req.to_vec();
                        if headers
                            .get(crate::ner::NER_AUTH_HEADER)
                            .and_then(|v| v.to_str().ok())
                            != Some("ner-secret")
                        {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        (
                            StatusCode::from_u16(status).unwrap(),
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            body,
                        )
                            .into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        (addr, calls, seen)
    }

    fn ner_client(addr: &std::net::SocketAddr) -> crate::ner::NerClient {
        crate::ner::NerClient::for_test(crate::ner::NerConfig {
            url: format!("http://{addr}"),
            token: "ner-secret".to_string(),
            min_confidence: 0.6,
            labels: vec!["SURNAME".to_string(), "CITY".to_string()],
            timeout_ms: 2000,
        })
    }

    async fn post_with_ner(
        ner: crate::ner::NerClient,
        audit_dir: &std::path::Path,
    ) -> (axum::http::StatusCode, Vec<u8>, Vec<u8>) {
        let usage_dir = tempfile::tempdir().unwrap();
        let (upstream, captured) = spawn_capturing_backend().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut cfg = config_pointing_at(&upstream, usage_dir.path().join("usage.jsonl"));
        cfg.ner = Some(Arc::new(ner));
        cfg.audit_dir = Some(audit_dir.to_path_buf());
        let app = build_router(Arc::new(cfg));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"local/x","system":"Jan Kowalski","messages":[{"role":"user","content":"Jan Kowalski"},{"role":"user","content":"mieszka w Gdańsku"}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let answer = resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec();
        let body_sent = captured.lock().await.clone();
        (status, body_sent, answer)
    }

    fn audit_rows(dir: &std::path::Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(dir.join("audit-proxy.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn v1_messages_seals_detector_spans_with_one_call_per_request() {
        let (ner_addr, calls, seen) = spawn_mock_ner(
            200,
            r#"{"spans":[[{"start":4,"end":12,"label":"SURNAME","confidence":0.97}],[{"start":10,"end":18,"label":"CITY","confidence":0.9},{"start":0,"end":7,"label":"URL","confidence":0.99}]]}"#,
        )
        .await;
        let audit_dir = tempfile::tempdir().unwrap();
        let (status, forwarded, _) = post_with_ner(ner_client(&ner_addr), audit_dir.path()).await;
        assert_eq!(status, 200);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let request: serde_json::Value = serde_json::from_slice(&seen.lock().await).unwrap();
        assert_eq!(
            request["texts"],
            serde_json::json!(["Jan Kowalski", "mieszka w Gdańsku"])
        );

        let body = String::from_utf8(forwarded).unwrap();
        let forwarded: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            forwarded["messages"][0]["content"]
                .as_str()
                .unwrap()
                .starts_with("Jan [SURNAME:TOKEN_"),
            "{body}"
        );
        assert!(
            forwarded["messages"][1]["content"]
                .as_str()
                .unwrap()
                .starts_with("mieszka w [CITY:TOKEN_"),
            "{body}"
        );
        assert_eq!(
            forwarded["system"], "Jan Kowalski",
            "the client's scaffolding goes upstream verbatim: sealing it made \
             Anthropic reject the OAuth leg"
        );
        let rows = audit_rows(audit_dir.path());
        assert!(rows.iter().all(|r| r["source"] == "ner"), "{rows:?}");
        assert!(rows
            .iter()
            .any(|r| r["category"] == "SURNAME" && r["action"] == "tokenized"));
        assert!(rows.iter().any(|r| r["category"] == "CITY"));
    }

    #[tokio::test]
    async fn unavailable_detector_refuses_the_request_and_audits_the_gap() {
        let (ner_addr, calls, _) = spawn_mock_ner(503, r#"{"error":"loading"}"#).await;
        let audit_dir = tempfile::tempdir().unwrap();
        let (status, forwarded, answer) =
            post_with_ner(ner_client(&ner_addr), audit_dir.path()).await;
        assert_eq!(status, 503);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&answer).unwrap(),
            serde_json::json!({"error": "PII NER detector unavailable"})
        );
        assert!(forwarded.is_empty(), "the request must not reach the model");
        assert!(
            calls.load(std::sync::atomic::Ordering::SeqCst) > 1,
            "a loading detector is asked again before the proxy refuses"
        );
        let rows = audit_rows(audit_dir.path());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["category"], crate::audit::NER_UNAVAILABLE_CATEGORY);
        assert_eq!(rows[0]["action"], "passed");
    }

    #[tokio::test]
    async fn malformed_or_mismatched_detector_answers_refuse_the_request() {
        for body in [
            r#"{"spans":[[]]}"#,
            r#"not json"#,
            r#"{"spans":[[],[],[]]}"#,
        ] {
            let (ner_addr, _, _) = spawn_mock_ner(200, body).await;
            let audit_dir = tempfile::tempdir().unwrap();
            let (status, forwarded, _) =
                post_with_ner(ner_client(&ner_addr), audit_dir.path()).await;
            assert_eq!(status, 503, "{body}");
            assert!(forwarded.is_empty(), "{body}");
            assert_eq!(audit_rows(audit_dir.path()).len(), 1, "{body}");
        }
    }

    #[tokio::test]
    async fn wrong_detector_token_refuses_the_request() {
        let (ner_addr, _, _) = spawn_mock_ner(200, r#"{"spans":[[],[]]}"#).await;
        let mut client_cfg = crate::ner::NerConfig {
            url: format!("http://{ner_addr}"),
            token: "wrong".to_string(),
            min_confidence: 0.6,
            labels: vec![],
            timeout_ms: 2000,
        };
        client_cfg.labels.push("SURNAME".to_string());
        let audit_dir = tempfile::tempdir().unwrap();
        let (status, forwarded, _) = post_with_ner(
            crate::ner::NerClient::for_test(client_cfg),
            audit_dir.path(),
        )
        .await;
        assert_eq!(status, 503);
        assert!(forwarded.is_empty());
        assert_eq!(
            audit_rows(audit_dir.path())[0]["category"],
            "NER_UNAVAILABLE"
        );
    }

    type CapturedRequest = std::sync::Arc<tokio::sync::Mutex<Option<(HeaderMap, Vec<u8>)>>>;

    async fn spawn_responses_backend(
        status: u16,
        content_type: &'static str,
        body: String,
    ) -> (std::net::SocketAddr, CapturedRequest) {
        use axum::response::IntoResponse;
        let captured: CapturedRequest = Default::default();
        let for_handler = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/responses",
                axum::routing::post(move |headers: HeaderMap, request: Bytes| {
                    let captured = for_handler.clone();
                    let body = body.clone();
                    async move {
                        *captured.lock().await = Some((headers, request.to_vec()));
                        (
                            StatusCode::from_u16(status).unwrap(),
                            [(axum::http::header::CONTENT_TYPE, content_type)],
                            body,
                        )
                            .into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        (addr, captured)
    }

    fn responses_config(addr: &std::net::SocketAddr, usage_path: std::path::PathBuf) -> Config {
        use crate::router::{Auth, BareAuth, Route};
        Config {
            routes: vec![
                Route {
                    prefix: "chatgpt".to_string(),
                    base_url: format!("http://{addr}"),
                    auth: Auth::Bare(BareAuth::Passthrough),
                    provider_kind: "openai_chatgpt".to_string(),
                    provider_id: "chatgpt".to_string(),
                    headers: Default::default(),
                    format: crate::codec::Format::Responses,
                },
                Route {
                    prefix: "local".to_string(),
                    base_url: format!("http://{addr}"),
                    auth: Auth::Bare(BareAuth::None),
                    provider_kind: "local".to_string(),
                    provider_id: "local".to_string(),
                    headers: Default::default(),
                    format: crate::codec::Format::Messages,
                },
            ],
            usage_path,
            ..Default::default()
        }
    }

    async fn post_responses(app: Router, route: &str, body: String) -> Response {
        app.oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/r/{route}/v1/responses"))
                .header("content-type", "application/json")
                .header("authorization", "Bearer chatgpt-REAL")
                .header("chatgpt-account-id", "acct-1")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
    }

    async fn body_text(resp: Response) -> String {
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned()
    }

    fn sse(frames: &[serde_json::Value]) -> String {
        frames
            .iter()
            .map(|frame| {
                format!(
                    "event: {}\ndata: {frame}\n\n",
                    frame["type"].as_str().unwrap()
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn responses_passthrough_route_forwards_the_client_bearer_and_logs_one_usage_line() {
        let request = serde_json::json!({"model": "gpt-5.5", "stream": true, "input": "hello"});
        let upstream_stream = sse(&[
            serde_json::json!({"type": "response.created", "response": {"id": "resp_1", "usage": null}}),
            serde_json::json!({"type": "response.completed", "response": {"id": "resp_1", "output": [], "usage": {
                "input_tokens": 120, "output_tokens": 9}}}),
        ]);
        let (addr, captured) =
            spawn_responses_backend(200, "text/event-stream", upstream_stream.clone()).await;
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");
        let cfg = responses_config(&addr, usage_path.clone());

        let resp =
            post_responses(build_router(Arc::new(cfg)), "chatgpt", request.to_string()).await;

        assert_eq!(resp.status(), 200);
        assert_eq!(body_text(resp).await, upstream_stream);
        let (upstream_headers, _) = captured.lock().await.clone().unwrap();
        assert_eq!(upstream_headers["authorization"], "Bearer chatgpt-REAL");
        let lines = wait_for_usage_lines(&usage_path).await;
        assert_eq!(lines.len(), 1);
        let usage: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(usage["status"], "success");
        assert_eq!(usage["provider_kind"], "openai_chatgpt");
        assert_eq!(usage["prompt_tokens"], 120);
        assert_eq!(usage["completion_tokens"], 9);
    }

    #[tokio::test]
    async fn responses_non_streamed_body_logs_one_usage_line_like_the_streamed_one() {
        let upstream =
            serde_json::json!({"id": "resp_2", "status": "completed", "output": [], "usage": {
            "input_tokens": 120, "output_tokens": 9,
            "input_tokens_details": {"cached_tokens": 20},
            "output_tokens_details": {"reasoning_tokens": 4}}})
            .to_string();
        let (addr, _) = spawn_responses_backend(200, "application/json", upstream.clone()).await;
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");

        let resp = post_responses(
            build_router(Arc::new(responses_config(&addr, usage_path.clone()))),
            "chatgpt",
            r#"{"model":"gpt-5.5","input":"hi"}"#.to_string(),
        )
        .await;

        assert_eq!(resp.status(), 200);
        assert_eq!(body_text(resp).await, upstream);
        let lines = wait_for_usage_lines(&usage_path).await;
        assert_eq!(lines.len(), 1);
        let usage: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(usage["status"], "success");
        assert_eq!(usage["model"], "gpt-5.5");
        assert_eq!(usage["response_id"], "resp_2");
        assert_eq!(usage["provider_kind"], "openai_chatgpt");
        assert_eq!(usage["prompt_tokens"], 100);
        assert_eq!(usage["completion_tokens"], 9);
        assert_eq!(usage["cache_read"], 20);
        assert_eq!(usage["reasoning_tokens"], 4);
    }

    #[tokio::test]
    async fn responses_upstream_401_and_429_reach_the_harness_and_count_as_failures() {
        for status in [401u16, 429] {
            let error = r#"{"error":{"message":"rejected upstream","code":"denied"}}"#;
            let (addr, _) =
                spawn_responses_backend(status, "application/json", error.to_string()).await;
            let usage_dir = tempfile::tempdir().unwrap();
            let usage_path = usage_dir.path().join("usage.jsonl");
            let cfg = responses_config(&addr, usage_path.clone());

            let resp = post_responses(
                build_router(Arc::new(cfg)),
                "chatgpt",
                r#"{"model":"gpt-5.5","input":"hi"}"#.to_string(),
            )
            .await;

            assert_eq!(resp.status(), status);
            assert_eq!(body_text(resp).await, error);
            let lines = wait_for_usage_lines(&usage_path).await;
            assert_eq!(lines.len(), 1, "status {status}: {lines:?}");
            let usage: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
            assert_eq!(usage["status"], "failure", "status {status}");
        }
    }

    #[tokio::test]
    async fn responses_route_is_chosen_by_path_prefix_among_routes_of_its_format() {
        let (addr, _) = spawn_responses_backend(200, "text/event-stream", String::new()).await;
        let cfg = Arc::new(responses_config(
            &addr,
            tempfile::tempdir().unwrap().path().join("u.jsonl"),
        ));
        let body = r#"{"model":"gpt-5.5","input":"hi"}"#;

        let unknown = post_responses(build_router(cfg.clone()), "nowhere", body.to_string()).await;
        let other_format =
            post_responses(build_router(cfg.clone()), "local", body.to_string()).await;
        let messages_to_responses_route = build_router(cfg)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"chatgpt/gpt-5.5","messages":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert_eq!(other_format.status(), StatusCode::NOT_FOUND);
        assert_eq!(messages_to_responses_route.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn responses_route_needs_the_caller_token_and_refuses_websocket_upgrades() {
        let dir = tempfile::tempdir().unwrap();
        let (addr, _) = spawn_responses_backend(200, "text/event-stream", String::new()).await;
        let cfg = Arc::new(Config {
            caller_token_file: caller_file(dir.path(), "secret-abc"),
            ..responses_config(&addr, dir.path().join("u.jsonl"))
        });

        let anonymous =
            post_responses(build_router(cfg.clone()), "chatgpt", "{}".to_string()).await;
        let upgrade = build_router(cfg)
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/r/chatgpt/v1/responses")
                    .header(CALLER_AUTH_HEADER, "secret-abc")
                    .header("connection", "upgrade")
                    .header("upgrade", "websocket")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(upgrade.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn a_responses_body_has_the_same_cap_as_a_messages_body() {
        let post = |bytes: usize| async move {
            build_router(test_config())
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/r/chatgpt/v1/responses")
                        .header("content-type", "application/json")
                        .body(Body::from(vec![b'x'; bytes]))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        };

        assert_eq!(post(MAX_REQUEST_BODY_BYTES).await, StatusCode::BAD_REQUEST);
        assert_eq!(
            post(MAX_REQUEST_BODY_BYTES + 1).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[tokio::test]
    async fn responses_usage_survives_multibyte_text_split_across_chunks_and_a_huge_final_frame() {
        let polish = "zażółć gęślą jaźń ".repeat(90_000);
        let stream = sse(&[
            serde_json::json!({"type": "response.created", "response": {"id": "resp_pl", "usage": null}}),
            serde_json::json!({"type": "response.output_text.delta", "item_id": "m", "content_index": 0, "delta": "zażółć"}),
            serde_json::json!({"type": "response.completed", "response": {
                "id": "resp_pl",
                "output": [{"type": "message", "content": [{"type": "output_text", "text": polish}]}],
                "usage": {"input_tokens": 70, "output_tokens": 8}}}),
        ]);
        assert!(stream.len() > 1024 * 1024);
        let (addr, _) = spawn_responses_backend(200, "text/event-stream", stream).await;
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");

        let resp = post_responses(
            build_router(Arc::new(responses_config(&addr, usage_path.clone()))),
            "chatgpt",
            r#"{"model":"gpt-5.5","input":"hi"}"#.to_string(),
        )
        .await;

        assert_eq!(resp.status(), 200);
        let _ = body_text(resp).await;
        let lines = wait_for_usage_lines(&usage_path).await;
        let usage: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(usage["response_id"], "resp_pl");
        assert_eq!(usage["prompt_tokens"], 70);
        assert_eq!(usage["completion_tokens"], 8);
    }

    #[tokio::test]
    async fn responses_route_without_a_provider_answers_in_the_openai_error_format() {
        let resp = post_responses(
            build_router(Arc::new(Config::default())),
            "chatgpt",
            r#"{"model":"gpt-5.5","input":"hi"}"#.to_string(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body: serde_json::Value = serde_json::from_str(&body_text(resp).await).unwrap();
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No LLM provider"));
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert!(body.get("type").is_none(), "{body}");
    }

    async fn spawn_messages_backend(
        content_type: &'static str,
        body: String,
    ) -> std::net::SocketAddr {
        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/v1/messages",
                axum::routing::post(move || {
                    let body = body.clone();
                    async move {
                        ([(axum::http::header::CONTENT_TYPE, content_type)], body).into_response()
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    async fn usage_line_of_messages_reply(
        content_type: &'static str,
        body: String,
    ) -> serde_json::Value {
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");
        let addr = spawn_messages_backend(content_type, body).await;
        let app = build_router(Arc::new(config_pointing_at(&addr, usage_path.clone())));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"local/x","stream":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let _ = resp.into_body().collect().await;
        let lines = wait_for_usage_lines(&usage_path).await;
        serde_json::from_str(&lines[0]).unwrap()
    }

    #[tokio::test]
    async fn messages_usage_is_kept_when_the_chunk_carrying_it_fails_to_rewrite() {
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_x\",\"usage\":{\"input_tokens\":10}}}\n\n",
            "data: not json\n\n",
        );

        let usage = usage_line_of_messages_reply("text/event-stream", body.to_string()).await;

        assert_eq!(usage["status"], "failure");
        assert_eq!(usage["prompt_tokens"], 10);
        assert_eq!(usage["response_id"], "msg_x");
    }

    #[tokio::test]
    async fn responses_usage_is_kept_when_the_chunk_carrying_it_fails_to_rewrite() {
        let body = format!(
            "{}data: not json\n\n",
            sse(&[
                serde_json::json!({"type": "response.completed", "response": {
                "id": "resp_x", "output": [], "usage": {"input_tokens": 70, "output_tokens": 8}}})
            ])
        );
        let (addr, _) = spawn_responses_backend(200, "text/event-stream", body).await;
        let usage_dir = tempfile::tempdir().unwrap();
        let usage_path = usage_dir.path().join("usage.jsonl");

        let resp = post_responses(
            build_router(Arc::new(responses_config(&addr, usage_path.clone()))),
            "chatgpt",
            r#"{"model":"gpt-5.5","input":"hi"}"#.to_string(),
        )
        .await;
        let _ = resp.into_body().collect().await;

        let lines = wait_for_usage_lines(&usage_path).await;
        let usage: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(usage["status"], "failure");
        assert_eq!(usage["prompt_tokens"], 70);
        assert_eq!(usage["completion_tokens"], 8);
    }

    #[tokio::test]
    async fn messages_usage_is_read_from_data_lines_whatever_the_content_type() {
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_y\",\"usage\":{\"input_tokens\":10}}}\n\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n",
        );

        let usage = usage_line_of_messages_reply("text/plain", body.to_string()).await;

        assert_eq!(usage["status"], "success");
        assert_eq!(usage["prompt_tokens"], 10);
        assert_eq!(usage["completion_tokens"], 7);
    }
}
