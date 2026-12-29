use super::loopback::{build_authorize_url, CallbackFailure, LoopbackSession};
use super::{slack_features, BusyPort, LoginEnd, LoginProgress, LoginRun, SLACK_PROVIDER_ID};
use crate::consts::{self, SlackFeature, MAX_CREDENTIAL_BYTES};
use crate::http_client::read_body_limited;
use serde::Deserialize;
use std::path::Path;
use std::time::Duration;
use tokio::net::TcpListener;

#[derive(Deserialize)]
struct SlackAuthedUser {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
}

#[derive(Deserialize)]
struct SlackTeam {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct SlackTokenResponse {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    authed_user: Option<SlackAuthedUser>,
    #[serde(default)]
    team: Option<SlackTeam>,
}

struct SlackUserToken {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    granted_scopes: Vec<String>,
    team_id: Option<String>,
    team_name: Option<String>,
    authed_user_id: Option<String>,
    authed_user_name: Option<String>,
}

#[derive(Deserialize)]
struct SlackUserInfoProfile {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    real_name: Option<String>,
}

#[derive(Deserialize)]
struct SlackUserInfoUser {
    #[serde(default)]
    real_name: Option<String>,
    #[serde(default)]
    profile: Option<SlackUserInfoProfile>,
}

#[derive(Deserialize)]
struct SlackUserInfoResponse {
    ok: bool,
    #[serde(default)]
    user: Option<SlackUserInfoUser>,
}

const FEATURE_REFUSAL_CODES: &[&str] = &["invalid_scope", "unapproved_scope", "access_denied"];

const ACCESS_DENIED_MESSAGE: &str = "Slack authorization was declined. If your workspace requires \
     app approval, ask a workspace admin to approve Speedwave and try again.";

struct SlackListeners {
    primary: Option<TcpListener>,
    secondary: Option<TcpListener>,
    busy_port: Option<u16>,
}

struct ExchangeRequest<'a> {
    client: &'a reqwest::Client,
    token_url: &'a str,
    redirect_uri: &'a str,
    verifier: &'a str,
}

struct Grant<'a> {
    data_dir: &'a Path,
    project: &'a str,
    exchange: &'a ExchangeRequest<'a>,
    requested_scopes: &'a [String],
}

/// A Slack sign-in request that passed the checks.
pub struct PreparedSlackLogin {
    project: String,
    scopes: Vec<String>,
}

/// A Slack sign-in that waits for the browser.
pub struct SlackLogin {
    project: String,
    scopes: Vec<String>,
    http_client: reqwest::Client,
    session: LoopbackSession,
}

impl SlackLogin {
    /// Checks the feature to enable and works out the scopes.
    pub fn prepare(
        project: &str,
        enable_feature: Option<&str>,
    ) -> Result<PreparedSlackLogin, String> {
        Self::prepare_in(consts::data_dir(), project, enable_feature)
    }

    fn prepare_in(
        data_dir: &Path,
        project: &str,
        enable_feature: Option<&str>,
    ) -> Result<PreparedSlackLogin, String> {
        let feature = enable_feature
            .map(|id| {
                consts::find_slack_feature(id).ok_or_else(|| "unknown Slack feature".to_string())
            })
            .transpose()?;
        let granted = slack_features::granted_scopes_in(data_dir, project).unwrap_or_default();
        Ok(PreparedSlackLogin {
            project: project.to_string(),
            scopes: slack_features::requested_scopes(&granted, feature),
        })
    }
}

impl PreparedSlackLogin {
    /// Binds the redirect port.
    pub async fn begin(
        self,
        http_client: reqwest::Client,
        busy_port: BusyPort,
    ) -> Result<SlackLogin, String> {
        let pkce = crate::pkce::generate_pkce();
        let state = crate::pkce::generate_state();
        let port = consts::SLACK_OAUTH_REDIRECT_PORT;
        let listening = bind_slack_listeners(port, busy_port).await?;
        let redirect_uri = format!("http://localhost:{port}/callback");
        let authorize_url = build_authorize_url(
            consts::SLACK_OAUTH_AUTHORIZE_URL,
            consts::SLACK_OAUTH_CLIENT_ID,
            &redirect_uri,
            &self.scopes,
            &state,
            &pkce.challenge,
            "user_scope",
        )?;

        Ok(SlackLogin {
            project: self.project,
            scopes: self.scopes,
            http_client,
            session: LoopbackSession {
                primary: listening.primary,
                secondary: listening.secondary,
                busy_port: listening.busy_port,
                redirect_uri,
                authorize_url,
                state,
                verifier: pkce.verifier,
            },
        })
    }
}

impl SlackLogin {
    /// The redirect port when it is taken.
    pub fn busy_port(&self) -> Option<u16> {
        self.session.busy_port
    }

    /// Waits for the browser and stores the tokens.
    pub async fn complete(self, run: LoginRun<'_>) -> LoginEnd {
        let LoginRun {
            cancel,
            mut paste,
            progress,
        } = run;
        let callback = self.session.await_code(cancel, &mut paste, progress).await;
        let exchange = ExchangeRequest {
            client: &self.http_client,
            token_url: consts::SLACK_OAUTH_TOKEN_URL,
            redirect_uri: &self.session.redirect_uri,
            verifier: &self.session.verifier,
        };
        let grant = Grant {
            data_dir: consts::data_dir(),
            project: &self.project,
            exchange: &exchange,
            requested_scopes: &self.scopes,
        };
        complete_flow(
            &grant,
            callback,
            || cancel.is_cancelled(),
            || progress(LoginProgress::Exchanging),
        )
        .await
    }
}

async fn bind_slack_listeners(port: u16, busy_port: BusyPort) -> Result<SlackListeners, String> {
    // SSOT-allow: browser-side OAuth redirect listener, not a container-reach bind (see ADR-071; same rationale as the plugin login).
    let v4 = TcpListener::bind(("127.0.0.1", port)).await;
    let v6 = TcpListener::bind(("::1", port)).await;
    match (v4, v6, busy_port) {
        (Ok(a), Ok(b), _) => Ok(SlackListeners {
            primary: Some(a),
            secondary: Some(b),
            busy_port: None,
        }),
        (Ok(a), Err(_), _) | (Err(_), Ok(a), _) => Ok(SlackListeners {
            primary: Some(a),
            secondary: None,
            busy_port: None,
        }),
        (Err(_), Err(_), BusyPort::PasteOnly) => Ok(SlackListeners {
            primary: None,
            secondary: None,
            busy_port: Some(port),
        }),
        (Err(e4), Err(_), BusyPort::Fail) => Err(format!(
            "port {port} is already in use ({e4}), close the other application \
             (or Speedwave instance) using it and try again"
        )),
    }
}

async fn complete_flow(
    grant: &Grant<'_>,
    callback: Result<String, CallbackFailure>,
    cancelled: impl Fn() -> bool,
    on_exchanging: impl Fn(),
) -> LoginEnd {
    match callback {
        Ok(code) => exchange_and_store(grant, &code, cancelled, on_exchanging).await,
        Err(CallbackFailure::Cancelled) => LoginEnd::Cancelled,
        Err(failure) => {
            let features = slack_features::features_in(grant.requested_scopes);
            LoginEnd::Failed(callback_failure_message(&failure, &features))
        }
    }
}

async fn exchange_and_store(
    grant: &Grant<'_>,
    code: &str,
    cancelled: impl Fn() -> bool,
    on_exchanging: impl Fn(),
) -> LoginEnd {
    if cancelled() {
        return LoginEnd::Cancelled;
    }
    on_exchanging();
    let exchange = grant.exchange;
    let exchanged = exchange_slack_code(
        exchange.client,
        exchange.token_url,
        code,
        exchange.redirect_uri,
        exchange.verifier,
    )
    .await;
    match exchanged {
        Err(raw) => {
            let features = slack_features::features_in(grant.requested_scopes);
            LoginEnd::Failed(exchange_failure_message(&raw, &features))
        }
        Ok(_) if cancelled() => LoginEnd::Cancelled,
        Ok(token) => {
            match persist_slack_tokens_in(
                grant.data_dir,
                grant.project,
                &token,
                grant.requested_scopes,
            ) {
                Ok(()) => LoginEnd::Done { warning: None },
                Err(e) => LoginEnd::Failed(e),
            }
        }
    }
}

fn callback_failure_message(failure: &CallbackFailure, features: &[&SlackFeature]) -> String {
    let refused = match failure {
        CallbackFailure::TimedOut => true,
        CallbackFailure::Denied { provider_error, .. } => provider_error
            .as_deref()
            .is_some_and(|code| FEATURE_REFUSAL_CODES.contains(&code)),
        CallbackFailure::Cancelled | CallbackFailure::Error(_) => false,
    };
    if refused && !features.is_empty() {
        return slack_features::refusal_message(features);
    }
    if matches!(
        failure,
        CallbackFailure::Denied { provider_error: Some(code), .. } if code == "access_denied"
    ) {
        return ACCESS_DENIED_MESSAGE.to_string();
    }
    failure.message().to_string()
}

fn exchange_failure_message(raw: &str, features: &[&SlackFeature]) -> String {
    let refused = FEATURE_REFUSAL_CODES.iter().any(|code| raw.contains(code));
    if refused && !features.is_empty() {
        return slack_features::refusal_message(features);
    }
    raw.to_string()
}

fn pick_display_name(user: SlackUserInfoUser) -> Option<String> {
    let from_profile = user.profile.and_then(|p| {
        p.display_name
            .filter(|s| !s.is_empty())
            .or(p.real_name.filter(|s| !s.is_empty()))
    });
    from_profile.or(user.real_name.filter(|s| !s.is_empty()))
}

async fn fetch_slack_display_name(
    client: &reqwest::Client,
    users_info_url: &str,
    access_token: &str,
    user_id: &str,
) -> Option<String> {
    let resp = client
        .get(users_info_url)
        .query(&[("user", user_id)])
        .bearer_auth(access_token)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    let bytes = read_body_limited(resp, "users.info").await.ok()?;
    let body = serde_json::from_slice::<SlackUserInfoResponse>(&bytes).ok()?;
    if !body.ok {
        return None;
    }
    body.user.and_then(pick_display_name)
}

fn users_info_url_from(token_url: &str) -> String {
    match token_url.rsplit_once('/') {
        Some((base, _)) => format!("{base}/users.info"),
        None => token_url.to_string(),
    }
}

async fn exchange_slack_code(
    client: &reqwest::Client,
    token_url: &str,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<SlackUserToken, String> {
    let form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", verifier),
        ("client_id", consts::SLACK_OAUTH_CLIENT_ID),
    ];
    let resp = client
        .post(token_url)
        .timeout(Duration::from_secs(30))
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("token endpoint unreachable: {e}"))?;
    let status = resp.status();
    let bytes = read_body_limited(resp, "token").await?;

    let body = serde_json::from_slice::<SlackTokenResponse>(&bytes)
        .map_err(|e| format!("malformed token response: {e}"))?;
    if !body.ok || !status.is_success() {
        let code = body.error.unwrap_or_else(|| format!("http_{status}"));
        return Err(format!("token exchange failed: {code}"));
    }

    let user = body.authed_user.ok_or_else(|| {
        "Slack returned no authed_user: check the app's user_scope configuration".to_string()
    })?;
    if let Some(tt) = user.token_type.as_deref() {
        if tt != "user" {
            return Err(format!("expected a user token, got token_type '{tt}'"));
        }
    }
    let access_token = user.access_token.filter(|t| !t.is_empty()).ok_or_else(|| {
        "Slack returned no user access token: check the app's user_scope configuration".to_string()
    })?;
    let refresh_token = user
        .refresh_token
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            "Slack returned no refresh_token: token rotation is not enabled on the Slack app"
                .to_string()
        })?;
    let expires_in = user.expires_in.filter(|&e| e > 0).ok_or_else(|| {
        "Slack returned no expires_in: token rotation is not enabled on the Slack app".to_string()
    })?;
    let granted_scopes: Vec<String> = user
        .scope
        .as_deref()
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();

    let authed_user_id = user.id;
    let authed_user_name = match &authed_user_id {
        Some(uid) => {
            fetch_slack_display_name(client, &users_info_url_from(token_url), &access_token, uid)
                .await
        }
        None => None,
    };

    Ok(SlackUserToken {
        access_token,
        refresh_token,
        expires_in,
        granted_scopes,
        team_id: body.team.as_ref().and_then(|t| t.id.clone()),
        team_name: body.team.as_ref().and_then(|t| t.name.clone()),
        authed_user_id,
        authed_user_name,
    })
}

fn persist_slack_tokens_in(
    data_dir: &Path,
    project: &str,
    token: &SlackUserToken,
    requested_scopes: &[String],
) -> Result<(), String> {
    let max = MAX_CREDENTIAL_BYTES;
    if token.access_token.len() > max {
        return Err(format!("access_token exceeds {max} bytes"));
    }
    let mut provider_data = std::collections::BTreeMap::new();
    provider_data.insert(
        "clientId".to_string(),
        consts::SLACK_OAUTH_CLIENT_ID.to_string(),
    );
    if let Some(team_id) = &token.team_id {
        provider_data.insert("teamId".to_string(), team_id.clone());
    }
    if let Some(team_name) = &token.team_name {
        provider_data.insert("teamName".to_string(), team_name.clone());
    }
    if let Some(user_id) = &token.authed_user_id {
        provider_data.insert("authedUserId".to_string(), user_id.clone());
    }
    if let Some(user_name) = &token.authed_user_name {
        provider_data.insert("authedUserName".to_string(), user_name.clone());
    }

    let svc_dir = crate::plugin::token_dir_in(data_dir, project, "slack");
    slack_features::write_features_file_in(&svc_dir, &token.granted_scopes)?;
    crate::message_footer::write_effective_file_for_sign_in(data_dir, project)?;

    crate::oauth_persist::write_oauth_state(
        data_dir,
        project,
        "slack",
        &crate::oauth_persist::OAuthStateParams {
            provider: SLACK_PROVIDER_ID,
            grant_type: Some("refresh_token"),
            provider_data,
            scopes: requested_scopes.to_vec(),
            granted_scopes: token.granted_scopes.clone(),
            refresh_token: &token.refresh_token,
            access_token: Some(&token.access_token),
            expires_in: token.expires_in,
        },
    )
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions use unwrap")]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn client() -> reqwest::Client {
        crate::http_client::build_hardened_client("test", None).unwrap()
    }

    async fn stub_token_endpoint(
        status: u16,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!(
            "http://{}/api/oauth.v2.access",
            listener.local_addr().unwrap()
        );
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                if header_end.is_none() {
                    if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&req[..pos]).to_string();
                        content_len = headers
                            .lines()
                            .find_map(|l| {
                                let lower = l.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                    }
                }
                if let Some(he) = header_end {
                    if req.len() >= he + content_len {
                        break;
                    }
                }
            }
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
            let _ = stream.shutdown().await;
            String::from_utf8_lossy(&req).into_owned()
        });
        (url, handle)
    }

    const HAPPY_BODY: &str = r#"{
        "ok": true,
        "app_id": "A123",
        "access_token": "xoxb-bot-must-be-ignored",
        "token_type": "bot",
        "team": {"id": "T123", "name": "Speednet"},
        "authed_user": {
            "id": "U123",
            "access_token": "xoxe.xoxp-user",
            "refresh_token": "xoxe-1-refresh",
            "expires_in": 43200,
            "token_type": "user",
            "scope": "chat:write,users:read"
        }
    }"#;

    #[tokio::test]
    async fn exchange_extracts_user_token_from_authed_user_only() {
        let (url, handle) = stub_token_endpoint(200, HAPPY_BODY).await;
        let token = exchange_slack_code(
            &client(),
            &url,
            "code1",
            "http://localhost:41739/callback",
            "ver",
        )
        .await
        .unwrap();
        assert_eq!(token.access_token, "xoxe.xoxp-user");
        assert_eq!(token.refresh_token, "xoxe-1-refresh");
        assert_eq!(token.expires_in, 43200);
        assert_eq!(token.granted_scopes, vec!["chat:write", "users:read"]);
        assert_eq!(token.team_id.as_deref(), Some("T123"));
        assert_eq!(token.team_name.as_deref(), Some("Speednet"));
        assert_eq!(token.authed_user_id.as_deref(), Some("U123"));

        let req = handle.await.unwrap();
        let form = req.split("\r\n\r\n").nth(1).unwrap_or("");
        assert!(form.contains("grant_type=authorization_code"));
        assert!(form.contains("code=code1"));
        assert!(form.contains("code_verifier=ver"));
        assert!(form.contains(&format!("client_id={}", consts::SLACK_OAUTH_CLIENT_ID)));
        assert!(!form.contains("client_secret"));
        assert!(!req.to_ascii_lowercase().contains("authorization:"));
    }

    #[tokio::test]
    async fn exchange_surfaces_ok_false_error_despite_http_200() {
        let (url, handle) =
            stub_token_endpoint(200, r#"{"ok": false, "error": "invalid_code"}"#).await;
        let err = exchange_slack_code(&client(), &url, "c", "http://localhost:41739/callback", "v")
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(
            err.contains("token exchange failed: invalid_code"),
            "got: {err}"
        );
        let _ = handle.await;
    }

    #[tokio::test]
    async fn exchange_rejects_response_without_authed_user() {
        let (url, handle) = stub_token_endpoint(
            200,
            r#"{"ok": true, "access_token": "xoxb-bot", "token_type": "bot"}"#,
        )
        .await;
        let err = exchange_slack_code(&client(), &url, "c", "http://localhost:41739/callback", "v")
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("no authed_user"), "got: {err}");
        let _ = handle.await;
    }

    #[tokio::test]
    async fn exchange_rejects_non_user_token_type() {
        let (url, handle) = stub_token_endpoint(
            200,
            r#"{"ok": true, "authed_user": {"access_token": "x", "token_type": "bot"}}"#,
        )
        .await;
        let err = exchange_slack_code(&client(), &url, "c", "http://localhost:41739/callback", "v")
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("token_type"), "got: {err}");
        let _ = handle.await;
    }

    #[tokio::test]
    async fn exchange_requires_rotation_fields() {
        let (url, handle) = stub_token_endpoint(
            200,
            r#"{"ok": true, "authed_user": {"access_token": "xoxp-x", "token_type": "user"}}"#,
        )
        .await;
        let err = exchange_slack_code(&client(), &url, "c", "http://localhost:41739/callback", "v")
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("rotation"), "got: {err}");
        let _ = handle.await;

        let (url2, handle2) = stub_token_endpoint(
            200,
            r#"{"ok": true, "authed_user": {"access_token": "xoxp-x", "refresh_token": "r", "token_type": "user"}}"#,
        )
        .await;
        let err2 = exchange_slack_code(
            &client(),
            &url2,
            "c",
            "http://localhost:41739/callback",
            "v",
        )
        .await
        .map(|_| ())
        .unwrap_err();
        assert!(err2.contains("rotation"), "got: {err2}");
        let _ = handle2.await;
    }

    #[tokio::test]
    async fn exchange_rejects_malformed_body() {
        let (url, handle) = stub_token_endpoint(200, "{not json").await;
        let err = exchange_slack_code(&client(), &url, "c", "http://localhost:41739/callback", "v")
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("malformed token response"), "got: {err}");
        let _ = handle.await;
    }

    #[tokio::test]
    async fn exchange_maps_http_error_without_slack_error_field() {
        let (url, handle) = stub_token_endpoint(500, r#"{"ok": false}"#).await;
        let err = exchange_slack_code(&client(), &url, "c", "http://localhost:41739/callback", "v")
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("http_500"), "got: {err}");
        let _ = handle.await;
    }

    fn denied(provider_error: &str) -> CallbackFailure {
        CallbackFailure::Denied {
            provider_error: Some(provider_error.to_string()),
            message: format!("authorization denied: {provider_error}"),
        }
    }

    fn file_upload_features() -> Vec<&'static SlackFeature> {
        vec![consts::find_slack_feature("file_upload").unwrap()]
    }

    #[test]
    fn callback_failure_without_features_explains_access_denied_and_keeps_the_rest() {
        let msg = callback_failure_message(&denied("access_denied"), &[]);
        assert!(msg.contains("workspace admin"), "got: {msg}");
        assert_eq!(
            callback_failure_message(&CallbackFailure::TimedOut, &[]),
            "OAuth flow timed out"
        );
        assert_eq!(
            callback_failure_message(&denied("invalid_scope"), &[]),
            "authorization denied: invalid_scope"
        );
    }

    #[test]
    fn callback_failure_with_features_names_them_on_refusal_or_timeout() {
        let features = file_upload_features();
        let expected = slack_features::refusal_message(&features);
        for failure in [
            denied("invalid_scope"),
            denied("unapproved_scope"),
            denied("access_denied"),
            CallbackFailure::TimedOut,
        ] {
            assert_eq!(
                callback_failure_message(&failure, &features),
                expected,
                "failure: {failure:?}"
            );
        }
        for failure in [
            CallbackFailure::Denied {
                provider_error: None,
                message: "callback missing authorization code".to_string(),
            },
            CallbackFailure::Error("callback accept failed: x".to_string()),
        ] {
            assert_eq!(
                callback_failure_message(&failure, &features),
                failure.message()
            );
        }
    }

    #[test]
    fn exchange_failure_names_the_features_only_for_a_refusal_code() {
        let features = file_upload_features();
        assert_eq!(
            exchange_failure_message("token exchange failed: invalid_scope", &features),
            slack_features::refusal_message(&features)
        );
        assert_eq!(
            exchange_failure_message("token exchange failed: invalid_scope", &[]),
            "token exchange failed: invalid_scope"
        );
        assert_eq!(
            exchange_failure_message("token exchange failed: invalid_code", &features),
            "token exchange failed: invalid_code"
        );
    }

    fn requested() -> Vec<String> {
        slack_features::requested_scopes(&[], None)
    }

    const SENTINEL_AT: &str = "SENTINEL-997-slack-access";
    const SENTINEL_RT: &str = "SENTINEL-997-slack-refresh";

    fn read_secret(data_dir: &Path, field: &str) -> Option<String> {
        let name = speedwave_secret_store::SecretName::integration("proj", "slack", field).unwrap();
        speedwave_secret_store::SecretStore::open(data_dir)
            .unwrap()
            .read(&name)
            .unwrap()
            .map(|value| value.as_str().to_string())
    }

    fn registered_data_dir() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(tmp.path(), "proj", "/tmp/proj").unwrap();
        tmp
    }

    fn sample_token() -> SlackUserToken {
        SlackUserToken {
            access_token: SENTINEL_AT.to_string(),
            refresh_token: SENTINEL_RT.to_string(),
            expires_in: 43200,
            granted_scopes: vec!["chat:write".to_string()],
            team_id: Some("T123".to_string()),
            team_name: Some("Speednet".to_string()),
            authed_user_id: Some("U123".to_string()),
            authed_user_name: Some("Jan Kowalski".to_string()),
        }
    }

    #[test]
    fn persist_writes_state_and_access_token() {
        let tmp = registered_data_dir();
        persist_slack_tokens_in(tmp.path(), "proj", &sample_token(), &requested()).unwrap();

        let state_raw = std::fs::read_to_string(crate::plugin::oauth_state_file_in(
            tmp.path(),
            "proj",
            "slack",
        ))
        .unwrap();
        let state: serde_json::Value = serde_json::from_str(&state_raw).unwrap();
        assert_eq!(state["provider"], "slack");
        assert_eq!(state["grantType"], "refresh_token");
        assert!(state.get("refreshToken").is_none());
        assert_eq!(
            read_secret(tmp.path(), "refresh_token").as_deref(),
            Some(SENTINEL_RT)
        );
        assert_eq!(
            state["providerData"]["clientId"],
            consts::SLACK_OAUTH_CLIENT_ID
        );
        assert_eq!(state["providerData"]["teamName"], "Speednet");
        assert_eq!(state["providerData"]["authedUserId"], "U123");
        assert_eq!(state["providerData"]["authedUserName"], "Jan Kowalski");
        assert_eq!(state["grantedScopes"][0], "chat:write");
        assert_eq!(
            state["scopes"].as_array().unwrap().len(),
            consts::SLACK_OAUTH_BASE_SCOPES.len()
        );

        let features = std::fs::read_to_string(
            crate::plugin::token_dir_in(tmp.path(), "proj", "slack")
                .join(consts::SLACK_FEATURES_FILE),
        )
        .unwrap();
        assert_eq!(features, r#"{"enabled":[]}"#);

        assert_eq!(
            read_secret(tmp.path(), "access_token").as_deref(),
            Some(SENTINEL_AT)
        );
        assert!(!crate::plugin::token_dir_in(tmp.path(), "proj", "slack")
            .join("access_token")
            .exists());
        assert!(
            crate::oauth_persist::test_support::files_containing(tmp.path(), "SENTINEL-997")
                .is_empty()
        );
    }

    #[test]
    fn pick_display_name_prefers_profile_display_then_real() {
        let with_display = SlackUserInfoUser {
            real_name: Some("Top Real".into()),
            profile: Some(SlackUserInfoProfile {
                display_name: Some("Janek".into()),
                real_name: Some("Jan Kowalski".into()),
            }),
        };
        assert_eq!(pick_display_name(with_display).as_deref(), Some("Janek"));

        let display_empty = SlackUserInfoUser {
            real_name: Some("Top Real".into()),
            profile: Some(SlackUserInfoProfile {
                display_name: Some(String::new()),
                real_name: Some("Profile Real".into()),
            }),
        };
        assert_eq!(
            pick_display_name(display_empty).as_deref(),
            Some("Profile Real")
        );

        let no_profile = SlackUserInfoUser {
            real_name: Some("Top Real".into()),
            profile: None,
        };
        assert_eq!(pick_display_name(no_profile).as_deref(), Some("Top Real"));

        let nothing = SlackUserInfoUser {
            real_name: None,
            profile: Some(SlackUserInfoProfile {
                display_name: None,
                real_name: None,
            }),
        };
        assert_eq!(pick_display_name(nothing), None);
    }

    #[test]
    fn users_info_url_is_derived_from_token_url() {
        assert_eq!(
            users_info_url_from("https://slack.com/api/oauth.v2.access"),
            "https://slack.com/api/users.info"
        );
        assert_eq!(users_info_url_from("noslash"), "noslash");
    }

    #[tokio::test]
    async fn fetch_display_name_returns_none_on_unreachable_endpoint() {
        let name = fetch_slack_display_name(
            &client(),
            "http://127.0.0.1:1/api/users.info",
            "xoxe.xoxp-at",
            "U123",
        )
        .await;
        assert_eq!(name, None);
    }

    #[test]
    fn persist_omits_absent_identity_fields() {
        let tmp = registered_data_dir();
        let mut token = sample_token();
        token.team_id = None;
        token.team_name = None;
        token.authed_user_id = None;
        persist_slack_tokens_in(tmp.path(), "proj", &token, &requested()).unwrap();
        let state_raw = std::fs::read_to_string(crate::plugin::oauth_state_file_in(
            tmp.path(),
            "proj",
            "slack",
        ))
        .unwrap();
        let state: serde_json::Value = serde_json::from_str(&state_raw).unwrap();
        assert!(state["providerData"].get("teamName").is_none());
        assert!(state["providerData"].get("authedUserId").is_none());
    }

    #[test]
    fn persist_writes_the_features_file_before_the_state_and_the_tokens() {
        let tmp = registered_data_dir();
        let mut token = sample_token();
        token.expires_in = 0;
        let svc_dir = crate::plugin::token_dir_in(tmp.path(), "proj", "slack");

        let result = persist_slack_tokens_in(tmp.path(), "proj", &token, &requested());

        assert!(result.is_err());
        assert!(svc_dir.join(consts::SLACK_FEATURES_FILE).exists());
        assert!(!crate::plugin::oauth_state_file_in(tmp.path(), "proj", "slack").exists());
    }

    #[test]
    fn persist_writes_the_message_footer_file_with_the_stored_choice() {
        let tmp = registered_data_dir();
        let svc_dir = crate::plugin::token_dir_in(tmp.path(), "proj", "slack");

        persist_slack_tokens_in(tmp.path(), "proj", &sample_token(), &requested()).unwrap();

        assert_eq!(
            std::fs::read_to_string(svc_dir.join(consts::SLACK_MESSAGE_FOOTER_FILE)).unwrap(),
            r#"{"enabled":true}"#
        );
    }

    #[test]
    fn persist_rejects_an_oversized_access_token_before_writing_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let mut token = sample_token();
        token.access_token = "x".repeat(MAX_CREDENTIAL_BYTES + 1);

        let err = persist_slack_tokens_in(tmp.path(), "proj", &token, &requested()).unwrap_err();

        assert!(err.contains("access_token"));
        assert!(!tmp.path().join("tokens").exists());
        assert!(!tmp.path().join("oauth").exists());
        assert!(!tmp.path().join("secrets").exists());
    }

    struct Stored {
        state: String,
        access_token: String,
        features: String,
    }

    fn stored(data_dir: &Path) -> Stored {
        let svc_dir = crate::plugin::token_dir_in(data_dir, "proj", "slack");
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
        Stored {
            state: read(crate::plugin::oauth_state_file_in(
                data_dir, "proj", "slack",
            )),
            access_token: read_secret(data_dir, "access_token").unwrap(),
            features: read(svc_dir.join(consts::SLACK_FEATURES_FILE)),
        }
    }

    fn seeded_data_dir() -> (tempfile::TempDir, Stored) {
        let tmp = registered_data_dir();
        persist_slack_tokens_in(tmp.path(), "proj", &sample_token(), &requested()).unwrap();
        let before = stored(tmp.path());
        (tmp, before)
    }

    fn assert_unchanged(data_dir: &Path, before: &Stored) {
        let after = stored(data_dir);
        assert_eq!(after.state, before.state);
        assert_eq!(after.access_token, before.access_token);
        assert_eq!(after.features, before.features);
    }

    fn enable_file_upload_scopes() -> Vec<String> {
        slack_features::requested_scopes(&[], consts::find_slack_feature("file_upload"))
    }

    async fn run_flow(
        data_dir: &Path,
        callback: Result<String, CallbackFailure>,
        token_url: &str,
        scopes: &[String],
    ) -> LoginEnd {
        let client = client();
        let exchange = ExchangeRequest {
            client: &client,
            token_url,
            redirect_uri: "http://localhost:41739/callback",
            verifier: "ver",
        };
        let grant = Grant {
            data_dir,
            project: "proj",
            exchange: &exchange,
            requested_scopes: scopes,
        };
        complete_flow(&grant, callback, || false, || {}).await
    }

    #[tokio::test]
    async fn failed_callbacks_persist_nothing() {
        let (tmp, before) = seeded_data_dir();
        let scopes = enable_file_upload_scopes();
        let refusal = slack_features::refusal_message(&file_upload_features());
        for failure in [denied("invalid_scope"), CallbackFailure::TimedOut] {
            let end = run_flow(tmp.path(), Err(failure), "http://127.0.0.1:1/x", &scopes).await;
            assert_eq!(end, LoginEnd::Failed(refusal.clone()));
            assert_unchanged(tmp.path(), &before);
        }
        let end = run_flow(
            tmp.path(),
            Err(CallbackFailure::Cancelled),
            "http://127.0.0.1:1/x",
            &scopes,
        )
        .await;
        assert_eq!(end, LoginEnd::Cancelled);
        assert_unchanged(tmp.path(), &before);
    }

    #[tokio::test]
    async fn a_refused_token_exchange_persists_nothing() {
        let (tmp, before) = seeded_data_dir();
        let (url, handle) =
            stub_token_endpoint(200, r#"{"ok": false, "error": "invalid_scope"}"#).await;

        let end = run_flow(
            tmp.path(),
            Ok("code".to_string()),
            &url,
            &enable_file_upload_scopes(),
        )
        .await;

        assert_eq!(
            end,
            LoginEnd::Failed(slack_features::refusal_message(&file_upload_features()))
        );
        assert_unchanged(tmp.path(), &before);
        let _ = handle.await;
    }

    #[tokio::test]
    async fn a_successful_exchange_replaces_the_stored_grant() {
        let (tmp, before) = seeded_data_dir();
        let (url, handle) = stub_token_endpoint(200, HAPPY_BODY).await;

        let end = run_flow(tmp.path(), Ok("code".to_string()), &url, &requested()).await;

        assert_eq!(end, LoginEnd::Done { warning: None });
        let after = stored(tmp.path());
        assert_ne!(after.access_token, before.access_token);
        assert_ne!(after.state, before.state);
        let _ = handle.await;
    }

    #[test]
    fn persist_records_requested_scopes_and_enabled_features() {
        let tmp = registered_data_dir();
        let mut token = sample_token();
        token.granted_scopes = vec!["chat:write".to_string(), "files:write".to_string()];
        let feature = consts::find_slack_feature("file_upload");
        let requested = slack_features::requested_scopes(&[], feature);
        persist_slack_tokens_in(tmp.path(), "proj", &token, &requested).unwrap();

        let state_raw = std::fs::read_to_string(crate::plugin::oauth_state_file_in(
            tmp.path(),
            "proj",
            "slack",
        ))
        .unwrap();
        let state: serde_json::Value = serde_json::from_str(&state_raw).unwrap();
        let persisted: Vec<String> = state["scopes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect();
        assert_eq!(persisted, requested);
        assert!(persisted.contains(&"files:write".to_string()));

        let features = std::fs::read_to_string(
            crate::plugin::token_dir_in(tmp.path(), "proj", "slack")
                .join(consts::SLACK_FEATURES_FILE),
        )
        .unwrap();
        assert_eq!(features, r#"{"enabled":["file_upload"]}"#);
    }

    async fn squat() -> (Vec<TcpListener>, u16) {
        let v4 = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = v4.local_addr().unwrap().port();
        let mut held = vec![v4];
        if let Ok(v6) = TcpListener::bind(("::1", port)).await {
            held.push(v6);
        }
        (held, port)
    }

    #[tokio::test]
    async fn a_taken_redirect_port_fails_the_sign_in_with_the_port_named() {
        let (_held, port) = squat().await;

        let error = bind_slack_listeners(port, BusyPort::Fail)
            .await
            .err()
            .unwrap();

        assert!(
            error.contains(&format!("port {port} is already in use")),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_taken_redirect_port_leaves_a_paste_only_sign_in_without_listeners() {
        let (_held, port) = squat().await;

        let listening = bind_slack_listeners(port, BusyPort::PasteOnly)
            .await
            .unwrap();

        assert!(listening.primary.is_none());
        assert!(listening.secondary.is_none());
        assert_eq!(listening.busy_port, Some(port));
    }

    #[tokio::test]
    async fn a_free_redirect_port_is_listened_on_whatever_the_busy_port_policy() {
        for policy in [BusyPort::Fail, BusyPort::PasteOnly] {
            let listening = bind_slack_listeners(0, policy).await.unwrap();

            assert!(listening.primary.is_some());
            assert_eq!(listening.busy_port, None);
        }
    }

    #[test]
    fn an_unknown_feature_is_refused_when_the_sign_in_is_prepared() {
        let tmp = tempfile::tempdir().unwrap();
        let error = SlackLogin::prepare_in(tmp.path(), "proj", Some("no-such-feature"))
            .err()
            .unwrap();
        assert_eq!(error, "unknown Slack feature");
        assert!(SlackLogin::prepare_in(tmp.path(), "proj", None).is_ok());
    }
}
