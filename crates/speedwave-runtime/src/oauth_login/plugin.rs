use super::loopback::{
    bind_callback_listeners, build_authorize_url, CallbackFailure, LoopbackSession,
};
use super::{LoginEnd, LoginProgress, LoginRun};
use crate::consts::MAX_CREDENTIAL_BYTES;
use crate::http_client::read_body_limited;
use crate::plugin::{OAuthAuthStyle, OAuthGrantType, OAuthRedirectHost, PluginOAuthSpec};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn default_expires_in() -> u64 {
    3600
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default = "default_expires_in")]
    expires_in: u64,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
struct TokenErrorResponse {
    error: String,
}

struct TokenRequest<'a> {
    oauth: &'a PluginOAuthSpec,
    token_url: &'a str,
    redirect_uri: &'a str,
    client_id: &'a str,
    client_secret: Option<&'a str>,
    verifier: &'a str,
}

struct PluginListeners {
    primary: Option<tokio::net::TcpListener>,
    secondary: Option<tokio::net::TcpListener>,
    redirect_uri: String,
}

/// A plugin sign-in request that passed the checks.
pub struct PreparedPluginLogin {
    project: String,
    slug: String,
    oauth: PluginOAuthSpec,
    token_url: String,
    authorize_url: String,
    client_id: String,
    client_secret: Option<String>,
    seed: HashMap<String, String>,
}

/// A plugin sign-in that waits for the browser.
pub struct PluginLogin {
    project: String,
    slug: String,
    oauth: PluginOAuthSpec,
    token_url: String,
    client_id: String,
    client_secret: Option<String>,
    seed: HashMap<String, String>,
    http_client: reqwest::Client,
    session: LoopbackSession,
}

impl PluginLogin {
    /// Checks the plugin and its saved settings.
    pub fn prepare(project: &str, slug: &str) -> Result<PreparedPluginLogin, String> {
        let manifest = crate::plugin::require_verified_manifest(slug)?;
        let oauth = authorization_code_spec(slug, manifest.oauth.as_ref())?;
        let seed = crate::plugin::read_oauth_seed_in(
            crate::consts::data_dir(),
            project,
            slug,
            &manifest.auth_fields,
        )
        .map_err(|e| e.to_string())?;
        let client_id = seed
            .get(&oauth.client_id_field)
            .cloned()
            .ok_or_else(|| format!("client id field '{}' not saved", oauth.client_id_field))?;
        let client_secret = oauth
            .client_secret_field
            .as_ref()
            .and_then(|k| seed.get(k).cloned());
        let (resolved_authorize, token_url) = resolve_endpoints(&oauth, &seed)?;
        let authorize_url =
            resolved_authorize.ok_or_else(|| "oauth.authorize_url missing".to_string())?;

        Ok(PreparedPluginLogin {
            project: project.to_string(),
            slug: slug.to_string(),
            oauth,
            token_url,
            authorize_url,
            client_id,
            client_secret,
            seed,
        })
    }
}

impl PreparedPluginLogin {
    /// Binds the redirect port.
    pub async fn begin(self, http_client: reqwest::Client) -> Result<PluginLogin, String> {
        let pkce = crate::pkce::generate_pkce();
        let state = crate::pkce::generate_state();
        let port = self.oauth.redirect_port.unwrap_or(0);
        let listening = bind_plugin_listeners(self.oauth.redirect_host, port).await?;
        let authorize_url = build_authorize_url(
            &self.authorize_url,
            &self.client_id,
            &listening.redirect_uri,
            &self.oauth.scopes,
            &state,
            &pkce.challenge,
            "scope",
        )?;

        Ok(PluginLogin {
            project: self.project,
            slug: self.slug,
            oauth: self.oauth,
            token_url: self.token_url,
            client_id: self.client_id,
            client_secret: self.client_secret,
            seed: self.seed,
            http_client,
            session: LoopbackSession {
                primary: listening.primary,
                secondary: listening.secondary,
                busy_port: None,
                redirect_uri: listening.redirect_uri,
                authorize_url,
                state,
                verifier: pkce.verifier,
            },
        })
    }
}

impl PluginLogin {
    /// Waits for the browser, stores the tokens and turns the plugin on.
    pub async fn complete(self, run: LoginRun<'_>) -> LoginEnd {
        let LoginRun {
            cancel,
            mut paste,
            progress,
        } = run;
        let callback = self.session.await_code(cancel, &mut paste, progress).await;
        match callback {
            Ok(code) => self.exchange_and_store(&code, cancel, progress).await,
            Err(CallbackFailure::Cancelled) => LoginEnd::Cancelled,
            Err(failure) => LoginEnd::Failed(failure.message().to_string()),
        }
    }

    async fn exchange_and_store(
        &self,
        code: &str,
        cancel: &CancellationToken,
        progress: &(dyn Fn(LoginProgress) + Send + Sync),
    ) -> LoginEnd {
        if cancel.is_cancelled() {
            return LoginEnd::Cancelled;
        }
        progress(LoginProgress::Exchanging);
        let exchanged = exchange_code(
            &self.http_client,
            &TokenRequest {
                oauth: &self.oauth,
                token_url: &self.token_url,
                redirect_uri: &self.session.redirect_uri,
                client_id: &self.client_id,
                client_secret: self.client_secret.as_deref(),
                verifier: &self.session.verifier,
            },
            code,
        )
        .await;
        match exchanged {
            Err(e) => LoginEnd::Failed(e),
            Ok(_) if cancel.is_cancelled() => LoginEnd::Cancelled,
            Ok(token) => self.store_and_enable(crate::consts::data_dir(), &token),
        }
    }

    fn store_and_enable(&self, data_dir: &std::path::Path, token: &TokenResponse) -> LoginEnd {
        let provider_data = build_provider_data(
            &self.oauth,
            &self.token_url,
            &self.client_id,
            self.client_secret.as_deref(),
        );
        let stored = persist_state(
            data_dir,
            &self.project,
            &self.slug,
            &self.oauth,
            provider_data,
            token,
        )
        .and_then(|()| {
            project_base_url_to_mount(data_dir, &self.project, &self.slug, &self.oauth, &self.seed)
        });
        match stored {
            Ok(()) => LoginEnd::Done {
                warning: self.enable_plugin(data_dir),
            },
            Err(e) => LoginEnd::Failed(e),
        }
    }

    fn enable_plugin(&self, data_dir: &std::path::Path) -> Option<String> {
        crate::plugin::set_plugin_enabled_in(data_dir, &self.project, &self.slug, true)
            .err()
            .map(|e| {
                log::warn!(
                    "oauth[{}]: authorized but auto-enable failed: {e}",
                    self.slug
                );
                format!("signed in, but the plugin could not be turned on: {e}")
            })
    }
}

fn authorization_code_spec(
    slug: &str,
    oauth: Option<&PluginOAuthSpec>,
) -> Result<PluginOAuthSpec, String> {
    let spec = oauth.ok_or_else(|| format!("plugin '{slug}' has no oauth block"))?;
    if spec.grant_type == OAuthGrantType::AuthorizationCode {
        Ok(spec.clone())
    } else {
        Err(format!(
            "plugin '{slug}' uses the {} grant, which this sign-in does not support",
            spec.grant_type.as_str()
        ))
    }
}

async fn bind_plugin_listeners(
    host: OAuthRedirectHost,
    port: u16,
) -> Result<PluginListeners, String> {
    match bind_callback_listeners(host, port).await {
        Ok(listeners) => Ok(PluginListeners {
            redirect_uri: listeners.redirect_uri(),
            primary: Some(listeners.primary),
            secondary: listeners.secondary,
        }),
        Err(e) if port != 0 => Err(format!(
            "port {port} is already in use ({e}), close the program that uses it and try again"
        )),
        Err(e) => Err(format!("failed to bind loopback callback server: {e}")),
    }
}

fn resolve_endpoints(
    oauth: &PluginOAuthSpec,
    seed: &HashMap<String, String>,
) -> Result<(Option<String>, String), String> {
    if oauth.base_url_field.is_some() {
        return crate::plugin::resolve_oauth_endpoints(oauth, seed).map_err(|e| e.to_string());
    }
    let token_url = oauth
        .token_url
        .clone()
        .ok_or_else(|| "oauth.token_url missing".to_string())?;
    Ok((oauth.authorize_url.clone(), token_url))
}

fn project_base_url_to_mount(
    data_dir: &std::path::Path,
    project: &str,
    slug: &str,
    oauth: &PluginOAuthSpec,
    seed: &HashMap<String, String>,
) -> Result<(), String> {
    let Some(field) = oauth.base_url_field.as_deref() else {
        return Ok(());
    };
    let Some(value) = seed.get(field) else {
        return Ok(());
    };
    let dir = crate::plugin::token_dir_in(data_dir, project, slug);
    crate::oauth_login::save_credential_file(&dir, field, value)
}

async fn exchange_code(
    client: &reqwest::Client,
    request: &TokenRequest<'_>,
    code: &str,
) -> Result<TokenResponse, String> {
    let TokenRequest {
        oauth,
        token_url,
        redirect_uri,
        client_id,
        client_secret,
        verifier,
    } = *request;
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", verifier),
    ];
    let mut req = client.post(token_url).timeout(Duration::from_secs(30));
    match oauth.auth_style {
        OAuthAuthStyle::Basic => {
            req = req.basic_auth(client_id, client_secret);
        }
        OAuthAuthStyle::Body => {
            form.push(("client_id", client_id));
            if let Some(secret) = client_secret {
                form.push(("client_secret", secret));
            }
        }
    }
    let resp = req
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("token endpoint unreachable: {e}"))?;
    let status = resp.status();
    let bytes = read_body_limited(resp, "token").await?;
    if !status.is_success() {
        let code = serde_json::from_slice::<TokenErrorResponse>(&bytes)
            .map(|e| e.error)
            .unwrap_or_else(|_| "http_error".to_string());
        return Err(format!("token exchange failed: {code}"));
    }
    serde_json::from_slice::<TokenResponse>(&bytes)
        .map_err(|e| format!("malformed token response: {e}"))
}

fn persist_state(
    data_dir: &std::path::Path,
    project: &str,
    slug: &str,
    oauth: &PluginOAuthSpec,
    provider_data: std::collections::BTreeMap<String, String>,
    token: &TokenResponse,
) -> Result<(), String> {
    let refresh_token = token.refresh_token.clone().ok_or_else(|| {
        "IdP returned no refresh_token: Speedwave's authorization_code flow requires one \
         (use a confidential client or an IdP that issues refresh tokens with PKCE)"
            .to_string()
    })?;
    let granted: Vec<String> = token
        .scope
        .as_deref()
        .map(|s| s.split_whitespace().map(String::from).collect())
        .unwrap_or_default();

    let max = MAX_CREDENTIAL_BYTES;
    if token.access_token.len() > max {
        return Err(format!("access_token exceeds {max} bytes"));
    }

    crate::oauth_persist::write_oauth_state(
        data_dir,
        project,
        slug,
        &crate::oauth_persist::OAuthStateParams {
            provider: "generic",
            grant_type: Some("refresh_token"),
            provider_data,
            scopes: oauth.scopes.clone(),
            granted_scopes: granted,
            refresh_token: &refresh_token,
            access_token: Some(&token.access_token),
            expires_in: token.expires_in,
        },
    )
}

fn build_provider_data(
    oauth: &PluginOAuthSpec,
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> std::collections::BTreeMap<String, String> {
    let mut provider_data = std::collections::BTreeMap::new();
    provider_data.insert("tokenUrl".to_string(), token_url.to_string());
    provider_data.insert("clientId".to_string(), client_id.to_string());
    if let Some(secret) = client_secret {
        provider_data.insert("clientSecret".to_string(), secret.to_string());
    }
    provider_data.insert(
        "authStyle".to_string(),
        match oauth.auth_style {
            OAuthAuthStyle::Basic => "basic",
            OAuthAuthStyle::Body => "body",
        }
        .to_string(),
    );
    provider_data
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "unwrap is fine in test assertions")]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn client() -> reqwest::Client {
        crate::http_client::build_hardened_client("test", None).unwrap()
    }

    fn spec() -> PluginOAuthSpec {
        PluginOAuthSpec {
            grant_type: OAuthGrantType::AuthorizationCode,
            token_url: Some("https://idp.example.com/token".to_string()),
            authorize_url: Some("https://idp.example.com/authorize".to_string()),
            device_authorization_url: None,
            base_url_field: None,
            authorize_suffix: None,
            token_suffix: None,
            scopes: vec!["read".to_string(), "write".to_string()],
            auth_style: OAuthAuthStyle::Basic,
            client_id_field: "client_id".to_string(),
            client_secret_field: Some("client_secret".to_string()),
            redirect_port: None,
            redirect_host: crate::plugin::OAuthRedirectHost::Loopback,
        }
    }

    #[test]
    fn resolve_endpoints_static_returns_manifest_urls() {
        let (authorize, token) = resolve_endpoints(&spec(), &HashMap::new()).unwrap();
        assert_eq!(token, "https://idp.example.com/token");
        assert_eq!(
            authorize.as_deref(),
            Some("https://idp.example.com/authorize")
        );
    }

    #[test]
    fn resolve_endpoints_derived_joins_seed_base() {
        let mut s = spec();
        s.token_url = None;
        s.authorize_url = None;
        s.base_url_field = Some("base".to_string());
        s.authorize_suffix = Some("/authorize".to_string());
        s.token_suffix = Some("/token".to_string());
        let mut seed = HashMap::new();
        seed.insert(
            "base".to_string(),
            "https://glpi.example.com/api.php".to_string(),
        );
        let (authorize, token) = resolve_endpoints(&s, &seed).unwrap();
        assert_eq!(token, "https://glpi.example.com/api.php/token");
        assert_eq!(
            authorize.as_deref(),
            Some("https://glpi.example.com/api.php/authorize")
        );
    }

    #[test]
    fn spec_round_trips_grant() {
        assert_eq!(spec().grant_type, OAuthGrantType::AuthorizationCode);
    }

    async fn stub_token_endpoint(
        status: u16,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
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

    #[tokio::test]
    async fn exchange_code_basic_style_uses_authorization_header() {
        let (url, handle) = stub_token_endpoint(
            200,
            r#"{"access_token":"at","refresh_token":"rt","expires_in":900}"#,
        )
        .await;
        let token = exchange_code(
            &client(),
            &TokenRequest {
                oauth: &spec(),
                token_url: &url,
                redirect_uri: "http://127.0.0.1:1/callback",
                client_id: "cid",
                client_secret: Some("sec"),
                verifier: "ver",
            },
            "code1",
        )
        .await
        .unwrap();
        assert_eq!(token.access_token, "at");
        assert_eq!(token.refresh_token.as_deref(), Some("rt"));
        assert_eq!(token.expires_in, 900);

        let req = handle.await.unwrap();
        assert!(
            req.contains("Y2lkOnNlYw=="),
            "missing Basic credential: {req}"
        );
        let form = req.split("\r\n\r\n").nth(1).unwrap_or("");
        assert!(form.contains("grant_type=authorization_code"));
        assert!(form.contains("code=code1"));
        assert!(form.contains("code_verifier=ver"));
        assert!(
            !form.contains("client_id="),
            "Basic style must not put client_id in the form"
        );
        assert!(!form.contains("client_secret="));
    }

    #[tokio::test]
    async fn exchange_code_body_style_puts_credentials_in_form() {
        let mut s = spec();
        s.auth_style = OAuthAuthStyle::Body;
        let (url, handle) =
            stub_token_endpoint(200, r#"{"access_token":"at","expires_in":60}"#).await;
        let token = exchange_code(
            &client(),
            &TokenRequest {
                oauth: &s,
                token_url: &url,
                redirect_uri: "http://127.0.0.1:1/callback",
                client_id: "cid",
                client_secret: Some("sec"),
                verifier: "ver",
            },
            "code1",
        )
        .await
        .unwrap();
        assert_eq!(token.refresh_token, None);

        let req = handle.await.unwrap();
        assert!(!req.to_ascii_lowercase().contains("authorization:"));
        let form = req.split("\r\n\r\n").nth(1).unwrap_or("");
        assert!(form.contains("client_id=cid"));
        assert!(form.contains("client_secret=sec"));
    }

    #[tokio::test]
    async fn exchange_code_surfaces_rfc6749_error_code() {
        let (url, handle) = stub_token_endpoint(400, r#"{"error":"invalid_grant"}"#).await;
        let err = exchange_code(
            &client(),
            &TokenRequest {
                oauth: &spec(),
                token_url: &url,
                redirect_uri: "http://127.0.0.1:1/callback",
                client_id: "cid",
                client_secret: None,
                verifier: "v",
            },
            "c",
        )
        .await
        .map(|_| ())
        .unwrap_err();
        assert!(
            err.contains("token exchange failed: invalid_grant"),
            "got: {err}"
        );
        let _ = handle.await;
    }

    #[tokio::test]
    async fn exchange_code_maps_unparseable_error_body_to_http_error() {
        let (url, handle) = stub_token_endpoint(500, "not json at all").await;
        let err = exchange_code(
            &client(),
            &TokenRequest {
                oauth: &spec(),
                token_url: &url,
                redirect_uri: "http://127.0.0.1:1/callback",
                client_id: "cid",
                client_secret: None,
                verifier: "v",
            },
            "c",
        )
        .await
        .map(|_| ())
        .unwrap_err();
        assert!(
            err.contains("token exchange failed: http_error"),
            "got: {err}"
        );
        let _ = handle.await;
    }

    #[tokio::test]
    async fn exchange_code_rejects_malformed_success_body() {
        let (url, handle) = stub_token_endpoint(200, "{not valid json").await;
        let err = exchange_code(
            &client(),
            &TokenRequest {
                oauth: &spec(),
                token_url: &url,
                redirect_uri: "http://127.0.0.1:1/callback",
                client_id: "cid",
                client_secret: None,
                verifier: "v",
            },
            "c",
        )
        .await
        .map(|_| ())
        .unwrap_err();
        assert!(err.contains("malformed token response"), "got: {err}");
        let _ = handle.await;
    }

    #[test]
    fn persist_state_rejects_missing_refresh_token() {
        let token = TokenResponse {
            access_token: "at".to_string(),
            refresh_token: None,
            expires_in: 3600,
            scope: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        let provider_data =
            build_provider_data(&spec(), "https://idp.example.com/token", "cid", None);
        let err =
            persist_state(tmp.path(), "proj", "plug", &spec(), provider_data, &token).unwrap_err();
        assert!(err.contains("no refresh_token"), "got: {err}");
        assert!(!tmp.path().join("secrets").exists());
    }

    const SENTINEL_AT: &str = "SENTINEL-997-plugin-access";
    const SENTINEL_RT: &str = "SENTINEL-997-plugin-refresh";
    const SENTINEL_CS: &str = "SENTINEL-997-plugin-client";

    fn sample_token() -> TokenResponse {
        TokenResponse {
            access_token: SENTINEL_AT.to_string(),
            refresh_token: Some(SENTINEL_RT.to_string()),
            expires_in: 3600,
            scope: Some("read write".to_string()),
        }
    }

    fn read_secret(data_dir: &std::path::Path, field: &str) -> Option<String> {
        let name = speedwave_secret_store::SecretName::integration("proj", "plug", field).unwrap();
        speedwave_secret_store::SecretStore::open(data_dir)
            .unwrap()
            .read(&name)
            .unwrap()
            .map(|value| value.as_str().to_string())
    }

    #[test]
    fn persist_state_moves_every_secret_to_the_store() {
        let tmp = tempfile::tempdir().unwrap();
        let provider_data = build_provider_data(
            &spec(),
            "https://idp.example.com/token",
            "cid",
            Some(SENTINEL_CS),
        );

        persist_state(
            tmp.path(),
            "proj",
            "plug",
            &spec(),
            provider_data,
            &sample_token(),
        )
        .unwrap();

        assert_eq!(
            read_secret(tmp.path(), "access_token").as_deref(),
            Some(SENTINEL_AT)
        );
        assert_eq!(
            read_secret(tmp.path(), "refresh_token").as_deref(),
            Some(SENTINEL_RT)
        );
        assert_eq!(
            read_secret(tmp.path(), "client_secret").as_deref(),
            Some(SENTINEL_CS)
        );
        assert!(!crate::plugin::token_dir_in(tmp.path(), "proj", "plug")
            .join("access_token")
            .exists());

        let state: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(crate::plugin::oauth_state_file_in(
                tmp.path(),
                "proj",
                "plug",
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(state["providerData"]["clientId"], "cid");
        assert!(state["providerData"].get("clientSecret").is_none());
        assert!(state.get("refreshToken").is_none());
        assert!(
            crate::oauth_persist::test_support::files_containing(tmp.path(), "SENTINEL-997")
                .is_empty()
        );
    }

    #[test]
    fn persist_state_rejects_an_oversized_access_token_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut token = sample_token();
        token.access_token = "x".repeat(MAX_CREDENTIAL_BYTES + 1);
        let provider_data =
            build_provider_data(&spec(), "https://idp.example.com/token", "cid", None);

        let err =
            persist_state(tmp.path(), "proj", "plug", &spec(), provider_data, &token).unwrap_err();

        assert!(err.contains("access_token"));
        assert!(!tmp.path().join("secrets").exists());
        assert!(!tmp.path().join("oauth").exists());
    }

    #[test]
    fn project_base_url_to_mount_writes_the_non_secret_base_url_as_a_plain_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = spec();
        s.base_url_field = Some("base".to_string());
        let seed: HashMap<String, String> = [(
            "base".to_string(),
            "https://glpi.example.com/api.php".to_string(),
        )]
        .into_iter()
        .collect();

        project_base_url_to_mount(tmp.path(), "proj", "plug", &s, &seed).unwrap();

        let file = crate::plugin::token_dir_in(tmp.path(), "proj", "plug").join("base");
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "https://glpi.example.com/api.php"
        );
    }

    #[test]
    fn project_base_url_to_mount_is_a_no_op_without_a_base_url_field() {
        let tmp = tempfile::tempdir().unwrap();
        project_base_url_to_mount(tmp.path(), "proj", "plug", &spec(), &HashMap::new()).unwrap();
        assert!(!tmp.path().join("tokens").exists());
    }

    #[test]
    fn build_provider_data_carries_worker_contract_keys() {
        let data =
            build_provider_data(&spec(), "https://idp.example.com/token", "cid", Some("sec"));
        let keys: Vec<&str> = data.keys().map(String::as_str).collect();
        assert_eq!(keys, ["authStyle", "clientId", "clientSecret", "tokenUrl"]);
        assert_eq!(data["authStyle"], "basic");
        assert_eq!(data["tokenUrl"], "https://idp.example.com/token");
        assert_eq!(data["clientId"], "cid");
        assert_eq!(data["clientSecret"], "sec");
    }

    #[test]
    fn build_provider_data_body_style_omits_absent_secret() {
        let mut s = spec();
        s.auth_style = OAuthAuthStyle::Body;
        let data = build_provider_data(&s, "https://idp.example.com/token", "cid", None);
        assert_eq!(data["authStyle"], "body");
        assert!(!data.contains_key("clientSecret"));
    }

    fn login_without_listeners(project: &str) -> PluginLogin {
        PluginLogin {
            project: project.to_string(),
            slug: "plug".to_string(),
            oauth: spec(),
            token_url: "https://idp.example.com/token".to_string(),
            client_id: "cid".to_string(),
            client_secret: None,
            seed: HashMap::new(),
            http_client: reqwest::Client::new(),
            session: LoopbackSession {
                primary: None,
                secondary: None,
                busy_port: None,
                redirect_uri: "http://127.0.0.1:1/callback".to_string(),
                authorize_url: "https://idp.example.com/authorize".to_string(),
                state: "s".to_string(),
                verifier: "v".to_string(),
            },
        }
    }

    #[test]
    fn a_stored_login_turns_the_plugin_on_in_the_project_settings() {
        let tmp = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(tmp.path(), "proj", "/tmp/proj").unwrap();

        let end = login_without_listeners("proj").store_and_enable(tmp.path(), &sample_token());

        assert_eq!(end, LoginEnd::Done { warning: None });
        let enabled = crate::settings::load_in(tmp.path(), "proj")
            .unwrap()
            .settings
            .integrations
            .and_then(|i| i.plugins)
            .and_then(|plugins| plugins.get("plug").and_then(|cfg| cfg.enabled));
        assert_eq!(enabled, Some(true));
    }

    #[test]
    fn a_login_whose_plugin_cannot_be_turned_on_is_done_with_a_warning() {
        let tmp = tempfile::tempdir().unwrap();

        let end =
            login_without_listeners("unregistered").store_and_enable(tmp.path(), &sample_token());

        match end {
            LoginEnd::Done {
                warning: Some(warning),
            } => {
                assert!(warning.contains("could not be turned on"), "{warning}")
            }
            other => panic!("expected a warning, got {other:?}"),
        }
    }

    #[test]
    fn only_the_authorization_code_grant_is_signed_in() {
        assert!(authorization_code_spec("plug", Some(&spec())).is_ok());
        let none = authorization_code_spec("plug", None).unwrap_err();
        assert!(none.contains("no oauth block"), "{none}");
        let mut other = spec();
        other.grant_type = OAuthGrantType::DeviceCode;
        let error = authorization_code_spec("plug", Some(&other)).unwrap_err();
        assert_eq!(
            error,
            "plugin 'plug' uses the device_code grant, which this sign-in does not support"
        );
    }

    #[tokio::test]
    async fn a_taken_redirect_port_fails_the_sign_in_with_the_port_named() {
        let squatter = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = squatter.local_addr().unwrap().port();

        let error = bind_plugin_listeners(OAuthRedirectHost::Loopback, port)
            .await
            .err()
            .unwrap();

        assert!(
            error.contains(&format!("port {port} is already in use")),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_free_redirect_port_gets_listeners_and_the_redirect_address() {
        let listening = bind_plugin_listeners(OAuthRedirectHost::Loopback, 0)
            .await
            .unwrap();

        assert!(listening.primary.is_some());
        assert!(listening.redirect_uri.starts_with("http://127.0.0.1:"));
    }
}
