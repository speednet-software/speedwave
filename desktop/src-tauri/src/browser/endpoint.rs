use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Context;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use speedwave_runtime::api::consts;
use speedwave_runtime::api::host_mcp_process::lock::{self, LockFile, LockService};
use tokio::sync::broadcast;

use super::channel::{Caller, Channel};
use crate::bridges::host_bridge::bind_with_retry;
use speedwave_runtime::api::mirror_relay::RelayedPort;

const MAX_BODY_BYTES: usize = 1024 * 1024;
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(5);
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-11-25"];
const LATEST_PROTOCOL_VERSION: &str = SUPPORTED_PROTOCOL_VERSIONS[2];
const SERVER_NAME: &str = "speedwave-browser";

pub(super) type Authorize = Arc<dyn Fn(&str) -> Option<Caller> + Send + Sync>;

struct EndpointState {
    authorize: Authorize,
    channel: Arc<Channel>,
}

pub(super) struct Endpoint {
    port: u16,
    lock_path: PathBuf,
    shutdown_tx: Option<broadcast::Sender<()>>,
    watchdog_stop: Option<std::sync::mpsc::Sender<()>>,
    server_thread: Option<JoinHandle<()>>,
    watchdog_thread: Option<JoinHandle<()>>,
    relay: Option<Arc<RelayedPort>>,
}

impl Endpoint {
    pub(super) fn start(
        data_dir: &Path,
        channel: Arc<Channel>,
        authorize: Authorize,
    ) -> anyhow::Result<Self> {
        speedwave_runtime::api::firewall::ensure_firewall_rule();
        let lock_path = data_dir
            .join(speedwave_browser_protocol::BROWSER_SUBDIR)
            .join(consts::BROWSER_MCP_LOCK_FILE);
        let preferred = lock::read(&lock_path, LockService::BrowserMcp).map(|l| l.port);
        let listener = match preferred {
            Some(port) => bind_with_retry("browser-mcp", Some(port))
                .or_else(|_| bind_with_retry("browser-mcp", None))?,
            None => bind_with_retry("browser-mcp", None)?,
        };
        let port = listener.local_addr()?.port();
        let router = build_router(Arc::new(EndpointState { authorize, channel }));

        let (shutdown_tx, _) = broadcast::channel(1);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let mut server_shutdown = shutdown_tx.subscribe();
        let server_thread = std::thread::Builder::new()
            .name("browser::mcp".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("tokio runtime: {e}")));
                        return;
                    }
                };
                rt.block_on(async move {
                    listener.set_nonblocking(true).ok();
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("TcpListener::from_std: {e}")));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    let serve = axum::serve(listener, router).with_graceful_shutdown(async move {
                        let _ = server_shutdown.recv().await;
                    });
                    if let Err(e) = serve.await {
                        log::error!("browser MCP endpoint stopped with an error: {e}");
                    }
                });
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => anyhow::bail!("browser MCP endpoint failed to start: {e}"),
            Err(e) => anyhow::bail!("browser MCP endpoint ready signal timed out: {e}"),
        }

        let relay = Arc::new(RelayedPort::new(port));
        let lock = LockFile::new(
            LockService::BrowserMcp,
            std::process::id(),
            port,
            String::new(),
        );
        if let Err(e) = lock::write(&lock_path, &lock) {
            let _ = shutdown_tx.send(());
            let _ = server_thread.join();
            return Err(e).context("writing the browser MCP lock; endpoint rolled back");
        }

        let watchdog_lock_path = lock_path.clone();
        let watchdog_relay = Arc::clone(&relay);
        let (watchdog_stop, watchdog_rx) = std::sync::mpsc::channel::<()>();
        let watchdog_thread = std::thread::Builder::new()
            .name("browser::mcp_watchdog".into())
            .spawn(move || {
                let mut ticks: u32 = 0;
                while matches!(
                    watchdog_rx.recv_timeout(WATCHDOG_INTERVAL),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    ticks = ticks.wrapping_add(1);
                    if !watchdog_lock_path.exists() {
                        if let Err(e) = lock::write(&watchdog_lock_path, &lock) {
                            log::warn!("browser MCP watchdog failed to re-create the lock: {e}");
                        }
                    }
                    if ticks.is_multiple_of(6) {
                        watchdog_relay.ensure_relay();
                    }
                }
            })?;
        log::info!("browser MCP endpoint listening on port {port}");

        Ok(Self {
            port,
            lock_path,
            shutdown_tx: Some(shutdown_tx),
            watchdog_stop: Some(watchdog_stop),
            server_thread: Some(server_thread),
            watchdog_thread: Some(watchdog_thread),
            relay: Some(relay),
        })
    }

    pub(super) fn port(&self) -> u16 {
        self.port
    }

    fn stop(&mut self) -> anyhow::Result<()> {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        drop(self.watchdog_stop.take());
        if let Some(h) = self.server_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.watchdog_thread.take() {
            let _ = h.join();
        }
        drop(self.relay.take());
        match std::fs::remove_file(&self.lock_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).context("removing the browser MCP lock"),
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            log::warn!("browser MCP endpoint stop failed: {e}");
        }
    }
}

fn build_router(state: Arc<EndpointState>) -> Router {
    Router::new()
        .route("/", post(rpc))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

async fn rpc(
    State(state): State<Arc<EndpointState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .to_string();
    let authorize = Arc::clone(&state.authorize);
    let caller = if presented.is_empty() {
        None
    } else {
        tokio::task::spawn_blocking(move || authorize(&presented))
            .await
            .ok()
            .flatten()
    };
    let Some(caller) = caller else {
        return StatusCode::UNAUTHORIZED.into_response();
    };

    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(rpc_error(Value::Null, -32700, "Parse error")),
        )
            .into_response();
    };
    let Some(id) = request.get("id").cloned() else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let result = match request.get("method").and_then(Value::as_str) {
        Some("initialize") => initialize_result(&params),
        Some("ping") => json!({}),
        Some("tools/list") => speedwave_browser_policy::tools_list(),
        Some("tools/call") => {
            let name = params.get("name").and_then(Value::as_str);
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            match name {
                Some(name) if arguments.is_object() => {
                    state.channel.call(&caller, name, &arguments).await
                }
                _ => return Json(rpc_error(id, -32602, "Invalid params")).into_response(),
            }
        }
        _ => return Json(rpc_error(id, -32601, "Method not found")).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn initialize_result(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .and_then(|v| SUPPORTED_PROTOCOL_VERSIONS.into_iter().find(|s| *s == v))
        .unwrap_or(LATEST_PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": SERVER_NAME, "version": env!("SPEEDWAVE_VERSION") },
    })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::browser::channel::tests::{caller, channel};
    use crate::browser::channel::{Announced, LinkCommand};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use speedwave_browser_policy::ScreenshotAccess;
    use speedwave_browser_protocol::{
        EventBody, EventKind, JpegImage, Op, OpOutput, OpResultBody, Origin, PairingId,
        ReadPageOutput, ScreenshotOutput, TabRef,
    };
    use tower::ServiceExt;

    const TOKEN: &str = "bearer-of-demo";

    fn router(channel: Arc<Channel>) -> Router {
        router_with(channel, ScreenshotAccess::Disabled)
    }

    fn router_with(channel: Arc<Channel>, screenshot: ScreenshotAccess) -> Router {
        build_router(Arc::new(EndpointState {
            authorize: Arc::new(move |t: &str| (t == TOKEN).then(|| caller("demo", screenshot))),
            channel,
        }))
    }

    async fn post(router: Router, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let resp = router
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn call(name: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
    }

    fn journal_lines(tmp: &Path) -> Vec<String> {
        crate::browser::journal::test_support::audit_text(&tmp.join("browser"), "demo")
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[tokio::test]
    async fn a_missing_or_wrong_bearer_is_unauthorized() {
        let tmp = tempfile::tempdir().unwrap();
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        for token in [None, Some(""), Some("other")] {
            let (status, _) = post(router(channel(tmp.path())), token, ping.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
        }
        let resp = router(channel(tmp.path()))
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("authorization", TOKEN)
                    .body(Body::from(ping.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    async fn initialize(version: Value) -> Value {
        let tmp = tempfile::tempdir().unwrap();
        let (status, body) = post(
            router(channel(tmp.path())),
            Some(TOKEN),
            json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": version, "capabilities": {}}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["id"], "a");
        assert_eq!(body["result"]["capabilities"], json!({"tools": {}}));
        assert_eq!(body["result"]["serverInfo"]["name"], SERVER_NAME);
        body["result"]["protocolVersion"].clone()
    }

    #[tokio::test]
    async fn initialize_echoes_a_supported_version_and_answers_the_latest_otherwise() {
        assert_eq!(initialize(json!("2025-03-26")).await, "2025-03-26");
        for unsupported in [
            json!("2025-06-18"),
            json!("1999-01-01"),
            json!(7),
            Value::Null,
        ] {
            assert_eq!(initialize(unsupported).await, "2025-11-25");
        }
    }

    #[tokio::test]
    async fn a_notification_is_accepted_without_a_body() {
        let tmp = tempfile::tempdir().unwrap();
        let resp = router(channel(tmp.path()))
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::from(
                        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes.is_empty());
    }

    #[tokio::test]
    async fn tools_list_is_the_generated_hub_contract() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, body) = post(
            router(channel(tmp.path())),
            Some(TOKEN),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        )
        .await;
        let contract: Value = serde_json::from_str(include_str!(
            "../../../../mcp-servers/hub/src/contracts/browser-tools.json"
        ))
        .unwrap();
        assert_eq!(body["result"], contract);
    }

    #[tokio::test]
    async fn bad_requests_get_json_rpc_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let resp = router(channel(tmp.path()))
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::from("{not json"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let (_, body) = post(
            router(channel(tmp.path())),
            Some(TOKEN),
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}),
        )
        .await;
        assert_eq!(body["error"]["code"], -32601);
        let (_, body) = post(
            router(channel(tmp.path())),
            Some(TOKEN),
            call("readPage", json!("t1")),
        )
        .await;
        assert_eq!(body["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn an_oversized_body_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let resp = router(channel(tmp.path()))
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::from(big))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn a_call_without_a_browser_teaches_how_to_connect_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (status, body) = post(
            router(channel(tmp.path())),
            Some(TOKEN),
            call("listTabs", json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let errors: Value = serde_json::from_str(include_str!(
            "../../../../mcp-servers/hub/src/contracts/browser-error-results.json"
        ))
        .unwrap();
        assert_eq!(body["result"], errors["notConnected"]);
        let journal = journal_lines(tmp.path());
        assert_eq!(journal.len(), 1);
        assert!(journal[0].contains("\"outcome\":\"BROWSER_NOT_CONNECTED\""));
    }

    fn fake_link(channel: &Arc<Channel>) -> tokio::sync::mpsc::UnboundedReceiver<LinkCommand> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        channel.attach_link(
            PairingId::new([1; 16]),
            1,
            tx,
            Announced {
                level: speedwave_browser_protocol::Level::Browse,
                screenshots: false,
            },
            &[],
        );
        rx
    }

    #[tokio::test]
    async fn a_call_without_a_session_teaches_to_add_the_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _link = fake_link(&channel);
        let (_, body) = post(router(channel), Some(TOKEN), call("listTabs", json!({}))).await;
        let errors: Value = serde_json::from_str(include_str!(
            "../../../../mcp-servers/hub/src/contracts/browser-error-results.json"
        ))
        .unwrap();
        assert_eq!(body["result"], errors["noSession"]);
    }

    #[tokio::test]
    async fn a_call_through_a_linked_session_returns_the_page_and_journals_no_text() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut link = fake_link(&channel);
        let pairing = PairingId::new([1; 16]);
        let session = channel.request_session(&pairing, "demo").unwrap().id;
        let tab = TabRef::new("t1").unwrap();
        let origin = Origin::new("https://example.com").unwrap();
        channel.event(
            &pairing,
            Some(&session),
            EventBody {
                kind: EventKind::TabAdded,
                tab: Some(tab.clone()),
                origin: Some(origin.clone()),
                title: Some("SENTINEL-997-title".into()),
                blocker: None,
            },
        );
        let answering = tokio::spawn(async move {
            loop {
                match link.recv().await {
                    Some(LinkCommand::OpCall { body, reply, .. }) => {
                        let _ = reply.send(OpResultBody {
                            result: Some(OpOutput::ReadPage(ReadPageOutput {
                                tab: body.tab.unwrap(),
                                origin: Origin::new("https://example.com").unwrap(),
                                text: "SENTINEL-997-page text".into(),
                                cursor: Some(4_242),
                                skipped_frames: vec![],
                                frame_origins: vec![],
                            })),
                            error: None,
                        });
                        break;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        });
        let (_, body) = post(
            router(Arc::clone(&channel)),
            Some(TOKEN),
            call("readPage", json!({"tabRef": "t1", "cursor": 1_717})),
        )
        .await;
        answering.await.unwrap();
        let result = &body["result"];
        assert!(result.get("isError").is_none(), "{result}");
        let text = result["structuredContent"]["text"].as_str().unwrap();
        assert!(text.starts_with("<untrusted-page-text-"), "{text}");
        assert!(
            text.contains("\nSENTINEL-997-page text\n</untrusted-page-text-"),
            "{text}"
        );
        assert_eq!(result["structuredContent"]["tabRef"], "t1");
        assert_eq!(result["structuredContent"]["cursor"], 4_242);

        let journal = journal_lines(tmp.path()).join("\n");
        assert!(journal.contains("\"kind\":\"tool.call\""));
        assert!(journal.contains("\"outcome\":\"ok\""));
        assert!(journal.contains("\"kind\":\"tab.added\""));
        assert!(journal.contains("\"tool\":\"read_page\""));
        assert!(!journal.contains("SENTINEL-997"));
        assert!(!journal.contains("1717"));
        assert!(!journal.contains("4242"));
    }

    #[tokio::test]
    async fn a_screenshot_returns_the_image_and_journals_no_image() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut link = fake_link(&channel);
        let pairing = PairingId::new([1; 16]);
        let session = channel.request_session(&pairing, "demo").unwrap().id;
        channel.event(
            &pairing,
            Some(&session),
            EventBody {
                kind: EventKind::TabAdded,
                tab: Some(TabRef::new("t1").unwrap()),
                origin: Some(Origin::new("https://example.com").unwrap()),
                title: Some("Example".into()),
                blocker: None,
            },
        );
        let image = format!("_9j_{}", "U0VOVElORUwtOTk3".repeat(4));
        let sent_image = image.clone();
        let answering = tokio::spawn(async move {
            while let Some(command) = link.recv().await {
                if let LinkCommand::OpCall { body, reply, .. } = command {
                    assert_eq!(body.op, Op::Screenshot);
                    let _ = reply.send(OpResultBody {
                        result: Some(OpOutput::Screenshot(ScreenshotOutput {
                            tab: body.tab.unwrap(),
                            origin: Origin::new("https://example.com").unwrap(),
                            image: JpegImage::new(sent_image).unwrap(),
                            width: 640,
                            height: 480,
                            masked: 2,
                            frame_origins: Vec::new(),
                        })),
                        error: None,
                    });
                    break;
                }
            }
        });
        let (_, body) = post(
            router_with(Arc::clone(&channel), ScreenshotAccess::Enabled),
            Some(TOKEN),
            call("screenshot", json!({"tabRef": "t1"})),
        )
        .await;
        answering.await.unwrap();
        let result = &body["result"];
        assert!(result.get("isError").is_none(), "{result}");
        assert_eq!(result["structuredContent"]["maskedAreas"], 2);
        assert_eq!(result["content"][1]["mimeType"], "image/jpeg");

        let journal = journal_lines(tmp.path()).join("\n");
        assert!(journal.contains("\"tool\":\"screenshot\""), "{journal}");
        assert!(journal.contains("\"outcome\":\"ok\""));
        assert!(!journal.contains("U0VOVElORUwtOTk3"));
        assert!(!journal.contains("SENTINEL-997"));
        assert!(!journal.contains("/9j/"));
        assert!(!journal.contains("_9j_"));
    }

    #[tokio::test]
    async fn a_screenshot_while_the_switch_is_off_is_refused_and_journaled() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _link = fake_link(&channel);
        channel
            .request_session(&PairingId::new([1; 16]), "demo")
            .unwrap();
        let (_, body) = post(
            router(channel),
            Some(TOKEN),
            call("screenshot", json!({"tabRef": "t1"})),
        )
        .await;
        let errors: Value = serde_json::from_str(include_str!(
            "../../../../mcp-servers/hub/src/contracts/browser-error-results.json"
        ))
        .unwrap();
        assert_eq!(body["result"], errors["screenshotDisabled"]);
        let journal = journal_lines(tmp.path()).join("\n");
        assert!(journal.contains("\"tool\":\"screenshot\""), "{journal}");
        assert!(journal.contains("\"outcome\":\"SCREENSHOT_DISABLED\""));
    }

    #[tokio::test]
    async fn an_extension_error_comes_back_as_a_teaching_error() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut link = fake_link(&channel);
        let pairing = PairingId::new([1; 16]);
        channel.request_session(&pairing, "demo").unwrap();
        tokio::spawn(async move {
            while let Some(command) = link.recv().await {
                if let LinkCommand::OpCall { reply, .. } = command {
                    let _ = reply.send(OpResultBody {
                        result: None,
                        error: Some(speedwave_browser_protocol::ErrorCode::Internal),
                    });
                }
            }
        });
        let (_, body) = post(router(channel), Some(TOKEN), call("listTabs", json!({}))).await;
        assert_eq!(body["result"]["isError"], true);
        let text = body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Error: The browser could not complete the call."));
    }

    #[tokio::test]
    async fn a_blocked_audit_refuses_the_call_over_http_without_an_op() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut link = fake_link(&channel);
        channel
            .request_session(&PairingId::new([1; 16]), "demo")
            .unwrap();
        crate::browser::journal::test_support::block_audit(&tmp.path().join("browser"), "demo");
        let (status, body) = post(router(channel), Some(TOKEN), call("listTabs", json!({}))).await;
        assert_eq!(status, StatusCode::OK);
        let errors: Value = serde_json::from_str(include_str!(
            "../../../../mcp-servers/hub/src/contracts/browser-error-results.json"
        ))
        .unwrap();
        assert_eq!(body["result"], errors["auditUnavailable"]);
        while let Ok(command) = link.try_recv() {
            assert!(
                !matches!(command, LinkCommand::OpCall { .. }),
                "no op.call may go out"
            );
        }
    }

    #[tokio::test]
    async fn a_link_that_goes_away_mid_call_is_not_connected() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut link = fake_link(&channel);
        channel
            .request_session(&PairingId::new([1; 16]), "demo")
            .unwrap();
        tokio::spawn(async move {
            while let Some(command) = link.recv().await {
                if let LinkCommand::OpCall { reply, .. } = command {
                    drop(reply);
                }
            }
        });
        let (_, body) = post(router(channel), Some(TOKEN), call("listTabs", json!({}))).await;
        let text = body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Chrome is not connected to Speedwave"));
    }
}
