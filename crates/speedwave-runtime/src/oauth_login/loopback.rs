use super::LoginProgress;
use crate::plugin::OAuthRedirectHost;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const EPHEMERAL_BIND_ATTEMPTS: usize = 8;
const CALLBACK_PATH: &str = "/callback";
pub(super) const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REQUEST_LINE_BYTES: usize = 16 * 1024;
const NOT_A_CALLBACK_ADDRESS: &str = "that is not a callback address, paste the whole address of the page the browser ended on (http://localhost:<port>/callback?code=...&state=...)";

pub(super) struct CallbackListeners {
    pub(super) primary: TcpListener,
    pub(super) secondary: Option<TcpListener>,
    host: OAuthRedirectHost,
    port: u16,
}

impl CallbackListeners {
    pub(super) fn redirect_uri(&self) -> String {
        format!("http://{}:{}{CALLBACK_PATH}", self.host.as_str(), self.port)
    }
}

#[derive(Debug)]
pub(super) enum CallbackFailure {
    Cancelled,
    TimedOut,
    Denied {
        provider_error: Option<String>,
        message: String,
    },
    Error(String),
}

impl CallbackFailure {
    pub(super) fn message(&self) -> &str {
        match self {
            CallbackFailure::Cancelled => "OAuth flow cancelled",
            CallbackFailure::TimedOut => "OAuth flow timed out",
            CallbackFailure::Denied { message, .. } => message,
            CallbackFailure::Error(message) => message,
        }
    }
}

pub(super) struct LoopbackSession {
    pub(super) primary: Option<TcpListener>,
    pub(super) secondary: Option<TcpListener>,
    pub(super) busy_port: Option<u16>,
    pub(super) redirect_uri: String,
    pub(super) authorize_url: String,
    pub(super) state: String,
    pub(super) verifier: String,
}

struct CallbackWait<'a> {
    primary: Option<&'a TcpListener>,
    secondary: Option<&'a TcpListener>,
    expected_state: &'a str,
    cancel: &'a CancellationToken,
    paste: &'a mut Option<mpsc::Receiver<String>>,
    on_rejected_paste: &'a (dyn Fn(String) + Send + Sync),
}

#[derive(Debug, PartialEq)]
enum CallbackOutcome {
    Code(String),
    Denied {
        provider_error: Option<String>,
        message: String,
    },
    StateMismatch,
}

#[derive(Debug, PartialEq)]
enum Ipv6BindFailure {
    PortTaken,
    Unavailable,
}

pub(super) async fn bind_callback_listeners(
    host: OAuthRedirectHost,
    port: u16,
) -> std::io::Result<CallbackListeners> {
    let mut attempts = 0;
    loop {
        // SSOT-allow: browser-side OAuth redirect listener, not the container-reach bind (ADR-069).
        let primary = TcpListener::bind(("127.0.0.1", port)).await?;
        let bound = primary.local_addr()?.port();
        let secondary = match host {
            OAuthRedirectHost::Loopback => None,
            OAuthRedirectHost::Localhost => match TcpListener::bind(("::1", bound)).await {
                Ok(v6) => Some(v6),
                Err(e) => match classify_ipv6_bind_error(&e) {
                    Ipv6BindFailure::PortTaken => {
                        attempts += 1;
                        if port != 0 || attempts >= EPHEMERAL_BIND_ATTEMPTS {
                            return Err(e);
                        }
                        continue;
                    }
                    Ipv6BindFailure::Unavailable => {
                        log::warn!(
                            "OAuth callback served on IPv4 only, IPv6 loopback unavailable: {e}"
                        );
                        None
                    }
                },
            },
        };
        return Ok(CallbackListeners {
            primary,
            secondary,
            host,
            port: bound,
        });
    }
}

fn classify_ipv6_bind_error(e: &std::io::Error) -> Ipv6BindFailure {
    match e.kind() {
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied => {
            Ipv6BindFailure::PortTaken
        }
        _ => Ipv6BindFailure::Unavailable,
    }
}

pub(super) fn build_authorize_url(
    authorize_url: &str,
    client_id: &str,
    redirect_uri: &str,
    scopes: &[String],
    state: &str,
    challenge: &str,
    scope_param: &str,
) -> Result<String, String> {
    let mut url = url::Url::parse(authorize_url).map_err(|e| format!("bad authorize_url: {e}"))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256");
    if !scopes.is_empty() {
        url.query_pairs_mut()
            .append_pair(scope_param, &scopes.join(" "));
    }
    Ok(url.to_string())
}

impl LoopbackSession {
    pub(super) async fn await_code(
        &self,
        cancel: &CancellationToken,
        paste: &mut Option<mpsc::Receiver<String>>,
        progress: &(dyn Fn(LoginProgress) + Send + Sync),
    ) -> Result<String, CallbackFailure> {
        progress(LoginProgress::AwaitingRedirect {
            authorize_url: self.authorize_url.clone(),
            redirect_uri: self.redirect_uri.clone(),
        });
        let on_rejected_paste =
            |reason: String| progress(LoginProgress::PastedAddressRejected(reason));
        wait_for_callback(CallbackWait {
            primary: self.primary.as_ref(),
            secondary: self.secondary.as_ref(),
            expected_state: &self.state,
            cancel,
            paste,
            on_rejected_paste: &on_rejected_paste,
        })
        .await
    }
}

async fn wait_for_callback(wait: CallbackWait<'_>) -> Result<String, CallbackFailure> {
    let CallbackWait {
        primary,
        secondary,
        expected_state,
        cancel,
        paste,
        on_rejected_paste,
    } = wait;
    tokio::select! {
        () = cancel.cancelled() => Err(CallbackFailure::Cancelled),
        () = tokio::time::sleep(CALLBACK_TIMEOUT) => Err(CallbackFailure::TimedOut),
        res = accept_callback(primary, secondary, expected_state) => res,
        res = read_pasted_callback(paste, expected_state, on_rejected_paste, primary.is_some()) => res,
    }
}

async fn accept_callback(
    primary: Option<&TcpListener>,
    secondary: Option<&TcpListener>,
    expected_state: &str,
) -> Result<String, CallbackFailure> {
    let Some(primary) = primary else {
        return std::future::pending().await;
    };
    loop {
        if let Some(done) = serve_one(primary, secondary, expected_state).await {
            break done;
        }
    }
}

async fn serve_one(
    primary: &TcpListener,
    secondary: Option<&TcpListener>,
    expected_state: &str,
) -> Option<Result<String, CallbackFailure>> {
    match accept_any(primary, secondary).await {
        Ok((mut stream, _)) => answer_request(&mut stream, expected_state).await,
        Err(e) => Some(Err(CallbackFailure::Error(format!(
            "callback accept failed: {e}"
        )))),
    }
}

async fn answer_request(
    stream: &mut tokio::net::TcpStream,
    expected_state: &str,
) -> Option<Result<String, CallbackFailure>> {
    match read_callback_request(stream).await {
        Ok(Some(query)) => match parse_callback_query(&query, expected_state) {
            CallbackOutcome::Code(code) => {
                let _ =
                    write_http_response(stream, "Authorization complete. You can close this tab.")
                        .await;
                Some(Ok(code))
            }
            CallbackOutcome::Denied {
                provider_error,
                message,
            } => {
                let _ =
                    write_http_response(stream, "Authorization failed. You can close this tab.")
                        .await;
                Some(Err(CallbackFailure::Denied {
                    provider_error,
                    message,
                }))
            }
            CallbackOutcome::StateMismatch => {
                log::debug!("oauth callback with wrong state ignored");
                let _ = write_http_response(stream, "Waiting…").await;
                None
            }
        },
        Ok(None) => {
            let _ = write_http_response(stream, "Waiting…").await;
            None
        }
        Err(e) => {
            log::debug!("oauth callback read error (ignored): {e}");
            None
        }
    }
}

async fn read_pasted_callback(
    paste: &mut Option<mpsc::Receiver<String>>,
    expected_state: &str,
    on_rejected: &(dyn Fn(String) + Send + Sync),
    listening: bool,
) -> Result<String, CallbackFailure> {
    let Some(receiver) = paste.as_mut() else {
        return nothing_pasted(listening).await;
    };
    loop {
        let settled = match receiver.recv().await {
            Some(line) => settle_pasted(&line, expected_state, on_rejected),
            None => Some(nothing_pasted(listening).await),
        };
        if let Some(done) = settled {
            break done;
        }
    }
}

async fn nothing_pasted(listening: bool) -> Result<String, CallbackFailure> {
    if listening {
        std::future::pending().await
    } else {
        Err(CallbackFailure::Error(
            "no callback address was pasted and nothing else can receive it, run the command again and paste the address the browser ends on"
                .to_string(),
        ))
    }
}

fn settle_pasted(
    line: &str,
    expected_state: &str,
    on_rejected: &(dyn Fn(String) + Send + Sync),
) -> Option<Result<String, CallbackFailure>> {
    match parse_pasted_callback(line, expected_state) {
        Ok(CallbackOutcome::Code(code)) => Some(Ok(code)),
        Ok(CallbackOutcome::Denied {
            provider_error,
            message,
        }) => Some(Err(CallbackFailure::Denied {
            provider_error,
            message,
        })),
        Ok(CallbackOutcome::StateMismatch) => {
            on_rejected(
                "the pasted address belongs to another sign-in attempt (state does not match)"
                    .to_string(),
            );
            None
        }
        Err(reason) => {
            on_rejected(reason);
            None
        }
    }
}

pub(super) async fn accept_any(
    primary: &tokio::net::TcpListener,
    secondary: Option<&tokio::net::TcpListener>,
) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
    match secondary {
        None => primary.accept().await,
        Some(second) => tokio::select! {
            res = primary.accept() => res,
            res = second.accept() => res,
        },
    }
}

async fn read_callback_request(
    stream: &mut tokio::net::TcpStream,
) -> Result<Option<String>, String> {
    let first_line = read_request_line(stream).await?;
    let target = first_line.split_whitespace().nth(1).unwrap_or("");
    let callback_prefix = format!("{CALLBACK_PATH}?");
    if let Some(q) = target.strip_prefix(callback_prefix.as_str()) {
        Ok(Some(q.to_string()))
    } else {
        Ok(None)
    }
}

pub(super) async fn read_request_line(
    stream: &mut tokio::net::TcpStream,
) -> Result<String, String> {
    let mut acc = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(pos) = acc.windows(2).position(|w| w == b"\r\n") {
            break Ok(String::from_utf8_lossy(&acc[..pos]).into_owned());
        }
        if acc.len() >= MAX_REQUEST_LINE_BYTES {
            break Ok(String::from_utf8_lossy(&acc).into_owned());
        }
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break Ok(String::from_utf8_lossy(&acc).into_owned());
        }
        acc.extend_from_slice(&chunk[..n]);
    }
}

fn parse_callback_query(query: &str, expected_state: &str) -> CallbackOutcome {
    let mut code = None;
    let mut state = None;
    let mut err = None;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => err = Some(v.into_owned()),
            _ => {}
        }
    }
    if state.as_deref() != Some(expected_state) {
        return CallbackOutcome::StateMismatch;
    }
    if let Some(e) = err {
        return CallbackOutcome::Denied {
            message: format!("authorization denied: {e}"),
            provider_error: Some(e),
        };
    }
    match code {
        Some(c) if !c.is_empty() => CallbackOutcome::Code(c),
        _ => CallbackOutcome::Denied {
            provider_error: None,
            message: "callback missing authorization code".to_string(),
        },
    }
}

fn parse_pasted_callback(input: &str, expected_state: &str) -> Result<CallbackOutcome, String> {
    callback_query_of(input)
        .map(|query| parse_callback_query(query, expected_state))
        .ok_or_else(|| NOT_A_CALLBACK_ADDRESS.to_string())
}

fn callback_query_of(input: &str) -> Option<&str> {
    let trimmed = input.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let (target, query) = match without_fragment.split_once('?') {
        Some((target, query)) => (target, query),
        None => ("", without_fragment),
    };
    let target_ok = target.is_empty() || callback_path_of(target) == CALLBACK_PATH;
    let has_pairs = query.contains('=');
    (target_ok && has_pairs).then_some(query)
}

fn callback_path_of(target: &str) -> &str {
    match target.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |slash| &rest[slash..]),
        None => target,
    }
}

pub(super) async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    body: &str,
) -> Result<(), String> {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream
        .write_all(resp.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "unwrap/expect are fine in test assertions"
)]
mod tests {
    use super::*;

    async fn wait(
        primary: &TcpListener,
        secondary: Option<&TcpListener>,
        state: &str,
        cancel: &CancellationToken,
    ) -> Result<String, CallbackFailure> {
        wait_for_callback(CallbackWait {
            primary: Some(primary),
            secondary,
            expected_state: state,
            cancel,
            paste: &mut None,
            on_rejected_paste: &|_| {},
        })
        .await
    }

    fn pasted(input: &str) -> Result<CallbackOutcome, String> {
        parse_pasted_callback(input, "good")
    }

    #[test]
    fn a_pasted_callback_address_yields_its_code_when_the_state_matches() {
        let code = |input| match pasted(input) {
            Ok(CallbackOutcome::Code(code)) => code,
            other => panic!("expected a code, got {other:?}"),
        };
        assert_eq!(
            code("http://localhost:41739/callback?code=abc&state=good"),
            "abc"
        );
        assert_eq!(
            code("  http://127.0.0.1:5000/callback?state=good&code=abc#frag\n"),
            "abc"
        );
        assert_eq!(code("/callback?code=abc&state=good"), "abc");
        assert_eq!(code("code=abc&state=good"), "abc");
        assert_eq!(
            code("http://localhost:1/callback?code=a%20b&state=good"),
            "a b"
        );
    }

    #[test]
    fn a_pasted_callback_address_with_another_state_is_a_mismatch() {
        assert_eq!(
            pasted("http://localhost:41739/callback?code=abc&state=forged").unwrap(),
            CallbackOutcome::StateMismatch
        );
        assert_eq!(
            pasted("http://localhost:41739/callback?code=abc").unwrap(),
            CallbackOutcome::StateMismatch
        );
    }

    #[test]
    fn text_that_is_not_a_callback_address_is_rejected() {
        for input in [
            "",
            "   ",
            "hello",
            "http://localhost:41739/other?code=abc&state=good",
            "localhost:41739/callback?code=abc&state=good",
            "http://localhost:41739/callback",
        ] {
            assert!(pasted(input).is_err(), "{input:?} was accepted");
        }
    }

    #[tokio::test]
    async fn waiting_without_a_listener_takes_the_pasted_address_and_reports_the_rejected_ones() {
        let (sender, receiver) = mpsc::channel(4);
        sender.send("nonsense".to_string()).await.unwrap();
        sender
            .send("http://localhost:1/callback?code=evil&state=forged".to_string())
            .await
            .unwrap();
        sender
            .send("http://localhost:1/callback?code=real&state=good".to_string())
            .await
            .unwrap();
        let rejected = std::sync::Mutex::new(Vec::new());
        let on_rejected = |reason: String| rejected.lock().unwrap().push(reason);
        let cancel = CancellationToken::new();
        let mut paste = Some(receiver);

        let code = wait_for_callback(CallbackWait {
            primary: None,
            secondary: None,
            expected_state: "good",
            cancel: &cancel,
            paste: &mut paste,
            on_rejected_paste: &on_rejected,
        })
        .await
        .unwrap();

        assert_eq!(code, "real");
        let rejected = rejected.lock().unwrap();
        assert_eq!(rejected.len(), 2);
        assert!(
            rejected[0].contains("not a callback address"),
            "{rejected:?}"
        );
        assert!(rejected[1].contains("state does not match"), "{rejected:?}");
    }

    #[tokio::test]
    async fn waiting_without_a_listener_fails_once_the_paste_channel_is_closed() {
        let (sender, receiver) = mpsc::channel::<String>(1);
        drop(sender);
        let cancel = CancellationToken::new();
        let mut paste = Some(receiver);

        let failure = wait_for_callback(CallbackWait {
            primary: None,
            secondary: None,
            expected_state: "good",
            cancel: &cancel,
            paste: &mut paste,
            on_rejected_paste: &|_| {},
        })
        .await
        .unwrap_err();

        assert!(
            failure.message().contains("no callback address was pasted"),
            "{}",
            failure.message()
        );
    }

    #[tokio::test]
    async fn the_listener_still_wins_while_a_paste_channel_stays_silent() {
        use tokio::io::AsyncWriteExt;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (_sender, receiver) = mpsc::channel::<String>(1);
        let cancel = CancellationToken::new();
        let mut paste = Some(receiver);
        let client = tokio::spawn(async move {
            let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
            c.write_all(b"GET /callback?code=abc&state=st HTTP/1.1\r\n\r\n")
                .await
                .unwrap();
        });

        let code = wait_for_callback(CallbackWait {
            primary: Some(&listener),
            secondary: None,
            expected_state: "st",
            cancel: &cancel,
            paste: &mut paste,
            on_rejected_paste: &|_| {},
        })
        .await
        .unwrap();

        assert_eq!(code, "abc");
        client.await.unwrap();
    }

    #[test]
    fn build_authorize_url_includes_pkce_and_state() {
        let url = build_authorize_url(
            "https://idp.example.com/authorize",
            "cid",
            "http://127.0.0.1:5000/callback",
            &["read".to_string()],
            "st",
            "ch",
            "scope",
        )
        .unwrap();
        assert!(url.contains("response_type=code"));
        assert!(url.contains("code_challenge=ch"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=st"));
        assert!(url.contains("scope=read"));
    }

    #[test]
    fn build_authorize_url_uses_custom_scope_param() {
        let url = build_authorize_url(
            "https://slack.com/oauth/v2/authorize",
            "cid",
            "http://localhost:41739/callback",
            &["chat:write".to_string(), "users:read".to_string()],
            "st",
            "ch",
            "user_scope",
        )
        .unwrap();
        assert!(url.contains("user_scope=chat%3Awrite+users%3Aread"));
        assert!(!url.contains("&scope="));
    }

    #[test]
    fn build_authorize_url_omits_scope_when_empty() {
        let url = build_authorize_url(
            "https://idp.example.com/authorize",
            "cid",
            "http://127.0.0.1:5000/callback",
            &[],
            "st",
            "ch",
            "scope",
        )
        .unwrap();
        assert!(!url.contains("scope="));
    }

    #[test]
    fn build_authorize_url_rejects_invalid_base() {
        assert!(build_authorize_url("not a url", "cid", "r", &[], "s", "c", "scope").is_err());
    }

    #[test]
    fn parse_callback_query_extracts_code_on_state_match() {
        assert_eq!(
            parse_callback_query("code=abc&state=xyz", "xyz"),
            CallbackOutcome::Code("abc".to_string())
        );
    }

    #[test]
    fn parse_callback_query_state_mismatch_is_not_terminal() {
        assert_eq!(
            parse_callback_query("code=abc&state=evil", "xyz"),
            CallbackOutcome::StateMismatch
        );
    }

    #[test]
    fn parse_callback_query_surfaces_provider_error() {
        match parse_callback_query("error=access_denied&state=xyz", "xyz") {
            CallbackOutcome::Denied {
                provider_error,
                message,
            } => {
                assert!(message.contains("access_denied"));
                assert_eq!(provider_error.as_deref(), Some("access_denied"));
            }
            other => panic!("expected Denied, got {other:?}"),
        }
    }

    #[test]
    fn parse_callback_query_rejects_missing_code() {
        match parse_callback_query("state=xyz", "xyz") {
            CallbackOutcome::Denied {
                provider_error,
                message,
            } => {
                assert!(message.contains("missing authorization code"));
                assert_eq!(provider_error, None);
            }
            other => panic!("expected Denied, got {other:?}"),
        }
    }

    #[test]
    fn parse_callback_query_checks_state_before_error() {
        assert_eq!(
            parse_callback_query("error=access_denied", "xyz"),
            CallbackOutcome::StateMismatch
        );
    }

    #[test]
    fn parse_callback_query_empty_code_with_valid_state_is_terminal() {
        match parse_callback_query("code=&state=xyz", "xyz") {
            CallbackOutcome::Denied {
                provider_error,
                message,
            } => {
                assert!(message.contains("missing authorization code"));
                assert_eq!(provider_error, None);
            }
            other => panic!("expected Denied, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn wait_for_callback_ignores_forged_state_then_accepts_real_code() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();

        let client = tokio::spawn(async move {
            let mut c1 = tokio::net::TcpStream::connect(addr).await.unwrap();
            c1.write_all(b"GET /callback?code=evil&state=wrong HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            let mut buf = [0u8; 64];
            use tokio::io::AsyncReadExt;
            let _ = c1.read(&mut buf).await;
            let mut c2 = tokio::net::TcpStream::connect(addr).await.unwrap();
            c2.write_all(b"GET /callback?code=real&state=good HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
        });

        let code = wait(&listener, None, "good", &cancel)
            .await
            .expect("legitimate callback must win despite the forged one");
        assert_eq!(code, "real");
        client.await.unwrap();
    }

    #[tokio::test]
    async fn redirect_uri_names_the_declared_host_and_bound_port() {
        for (host, name) in [
            (OAuthRedirectHost::Loopback, "127.0.0.1"),
            (OAuthRedirectHost::Localhost, "localhost"),
        ] {
            let bound = bind_callback_listeners(host, 0).await.unwrap();
            assert_eq!(
                bound.redirect_uri(),
                format!("http://{name}:{}/callback", bound.port)
            );
        }
    }

    #[test]
    fn ipv6_bind_error_that_may_mean_another_owner_is_port_taken() {
        for kind in [
            std::io::ErrorKind::AddrInUse,
            std::io::ErrorKind::PermissionDenied,
        ] {
            assert_eq!(
                classify_ipv6_bind_error(&std::io::Error::from(kind)),
                Ipv6BindFailure::PortTaken,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn ipv6_bind_error_without_ipv6_loopback_is_unavailable() {
        for kind in [
            std::io::ErrorKind::AddrNotAvailable,
            std::io::ErrorKind::Unsupported,
            std::io::ErrorKind::Other,
        ] {
            assert_eq!(
                classify_ipv6_bind_error(&std::io::Error::from(kind)),
                Ipv6BindFailure::Unavailable,
                "{kind:?}"
            );
        }
    }

    #[tokio::test]
    async fn loopback_host_binds_ipv4_only() {
        let bound = bind_callback_listeners(OAuthRedirectHost::Loopback, 0)
            .await
            .unwrap();
        assert!(bound.secondary.is_none());
        assert_ne!(bound.port, 0);
        assert_eq!(bound.primary.local_addr().unwrap().port(), bound.port);
        assert!(bound.primary.local_addr().unwrap().ip().is_loopback());
    }

    #[tokio::test]
    async fn localhost_host_serves_the_callback_on_both_loopbacks() {
        let bound = bind_callback_listeners(OAuthRedirectHost::Localhost, 0)
            .await
            .unwrap();
        let v6 = bound
            .secondary
            .as_ref()
            .expect("a localhost redirect must also listen on ::1");
        assert_eq!(v6.local_addr().unwrap().port(), bound.port);
        assert!(v6.local_addr().unwrap().is_ipv6());

        for addr in [
            std::net::SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], bound.port)),
            std::net::SocketAddr::from(([127, 0, 0, 1], bound.port)),
        ] {
            let cancel = CancellationToken::new();
            let client = tokio::spawn(async move {
                let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
                c.write_all(b"GET /callback?code=c1&state=s1 HTTP/1.1\r\nHost: x\r\n\r\n")
                    .await
                    .unwrap();
                let mut buf = [0u8; 64];
                let _ = c.read(&mut buf).await;
            });
            let code = wait(&bound.primary, bound.secondary.as_ref(), "s1", &cancel)
                .await
                .unwrap_or_else(|e| panic!("callback via {addr} failed: {}", e.message()));
            assert_eq!(code, "c1");
            client.await.unwrap();
        }
    }

    #[tokio::test]
    async fn localhost_fixed_port_fails_when_another_process_holds_ipv6() {
        let squatter = TcpListener::bind(("::1", 0)).await.unwrap();
        let port = squatter.local_addr().unwrap().port();
        let err = match bind_callback_listeners(OAuthRedirectHost::Localhost, port).await {
            Ok(_) => panic!("a taken ::1 port must not fall back to IPv4 only"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
        drop(squatter);
        assert!(TcpListener::bind(("127.0.0.1", port)).await.is_ok());
    }

    #[tokio::test]
    async fn fixed_port_taken_on_ipv4_fails_for_both_hosts() {
        let squatter = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = squatter.local_addr().unwrap().port();
        for host in [OAuthRedirectHost::Loopback, OAuthRedirectHost::Localhost] {
            let err = match bind_callback_listeners(host, port).await {
                Ok(_) => panic!("{} bind on a taken port must fail", host.as_str()),
                Err(e) => e,
            };
            assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
        }
    }

    #[tokio::test]
    async fn read_callback_request_handles_fragmented_request_line() {
        use std::time::Duration;
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let writer = tokio::spawn(async move {
            let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
            client.write_all(b"GET /callback?code=ab").await.unwrap();
            client.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            client
                .write_all(b"c&state=xyz HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            client.flush().await.unwrap();
        });

        let (mut server, _) = listener.accept().await.unwrap();
        let query = read_callback_request(&mut server).await.unwrap();
        assert_eq!(query.as_deref(), Some("code=abc&state=xyz"));
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn read_callback_request_returns_none_for_non_callback_path() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let writer = tokio::spawn(async move {
            let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
            client
                .write_all(b"GET /favicon.ico HTTP/1.1\r\n\r\n")
                .await
                .unwrap();
            client.flush().await.unwrap();
        });
        let (mut server, _) = listener.accept().await.unwrap();
        assert_eq!(read_callback_request(&mut server).await.unwrap(), None);
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn read_callback_request_caps_oversized_request_line() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let writer = tokio::spawn(async move {
            let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
            let _ = client.write_all(b"GET /not-callback").await;
            let _ = client
                .write_all(&vec![b'a'; MAX_REQUEST_LINE_BYTES * 2])
                .await;
            let _ = client.flush().await;
        });
        let (mut server, _) = listener.accept().await.unwrap();
        assert_eq!(read_callback_request(&mut server).await.unwrap(), None);
        drop(server);
        let _ = writer.await;
    }

    #[tokio::test]
    async fn wait_for_callback_cancellation_is_distinct_from_error() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = wait(&listener, None, "st", &cancel).await;
        assert!(
            matches!(result, Err(CallbackFailure::Cancelled)),
            "got: {result:?}"
        );
    }

    #[tokio::test]
    async fn wait_for_callback_accepts_on_secondary_listener() {
        use tokio::io::AsyncWriteExt;
        let primary = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let secondary = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let secondary_addr = secondary.local_addr().unwrap();
        let cancel = CancellationToken::new();

        let writer = tokio::spawn(async move {
            let mut client = tokio::net::TcpStream::connect(secondary_addr)
                .await
                .unwrap();
            client
                .write_all(b"GET /callback?code=abc&state=st HTTP/1.1\r\n\r\n")
                .await
                .unwrap();
            client.flush().await.unwrap();
            let mut out = Vec::new();
            let _ = client.read_to_end(&mut out).await;
        });

        let code = wait(&primary, Some(&secondary), "st", &cancel)
            .await
            .unwrap();
        assert_eq!(code, "abc");
        writer.await.unwrap();
    }
}
