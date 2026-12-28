use super::credentials::save_secret_credential;
use super::device_code::{
    done, failed, run_device_code_poll, DeviceCodeProvider, DevicePoll, PollAction, PollStep,
    DEVICE_CODE_EXPIRED_MSG,
};
use super::{DeviceCode, LoginEnd};
use crate::consts::{GITHUB_OAUTH_CLIENT_ID, GITHUB_OAUTH_SCOPES};
use crate::http_client::read_body_limited;
use serde::Deserialize;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";

#[derive(Deserialize)]
struct GhDeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
struct GhTokenResponse {
    access_token: String,
    #[serde(rename = "token_type")]
    _token_type: String,
    #[serde(default, rename = "scope")]
    _scope: String,
}

#[derive(Deserialize)]
struct GhTokenErrorResponse {
    error: String,
    error_description: Option<String>,
}

fn classify_github_response(status: u16, bytes: &[u8]) -> Result<(), PollAction> {
    if serde_json::from_slice::<GhTokenResponse>(bytes).is_ok() {
        return Ok(());
    }
    if let Ok(err) = serde_json::from_slice::<GhTokenErrorResponse>(bytes) {
        return match map_github_error(err.error.as_str()) {
            None if err.error == "slow_down" => Err(PollAction::SlowDown),
            None => Err(PollAction::KeepPolling),
            Some(msg) => {
                let full = err
                    .error_description
                    .map(|d| format!("{msg} ({d})"))
                    .unwrap_or_else(|| msg.to_string());
                if err.error == "expired_token" {
                    Err(PollAction::Expired(full))
                } else {
                    Err(PollAction::Failed(full))
                }
            }
        };
    }
    let preview = String::from_utf8_lossy(bytes);
    let truncated = preview.chars().take(200).collect::<String>();
    Err(PollAction::Failed(format!(
        "Unexpected response from GitHub (HTTP {status}): {truncated}"
    )))
}

fn map_github_error(code: &str) -> Option<&'static str> {
    match code {
        "authorization_pending" | "slow_down" => None,
        "expired_token" => Some(DEVICE_CODE_EXPIRED_MSG),
        "access_denied" => Some("Authorization was denied."),
        "incorrect_device_code" => Some("Internal error: device code rejected by GitHub."),
        "incorrect_client_credentials" => {
            Some("Speedwave GitHub OAuth App is misconfigured. Contact support.")
        }
        "device_flow_disabled" => {
            Some("Device flow is not enabled on the Speedwave GitHub OAuth App. Contact support.")
        }
        "unsupported_grant_type" => Some("Internal error: unsupported grant type."),
        _ => Some("GitHub returned an unexpected error."),
    }
}

struct GithubProvider {
    project: String,
    device_code: String,
    data_dir: std::path::PathBuf,
}

impl DeviceCodeProvider for GithubProvider {
    fn token_request(&self, client: &reqwest::Client) -> reqwest::RequestBuilder {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", GITHUB_OAUTH_CLIENT_ID)
            .append_pair("device_code", &self.device_code)
            .append_pair("grant_type", "urn:ietf:params:oauth:grant-type:device_code")
            .finish();
        client
            .post(TOKEN_URL)
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
    }

    fn handle_token_response(
        &self,
        http_status: reqwest::StatusCode,
        body_bytes: &[u8],
    ) -> PollStep {
        match classify_github_response(http_status.as_u16(), body_bytes) {
            Ok(()) => {
                let tokens: GhTokenResponse = match serde_json::from_slice(body_bytes) {
                    Ok(t) => t,
                    Err(e) => return failed(format!("Failed to parse token response: {e}")),
                };
                if let Err(e) = save_secret_credential(
                    &self.data_dir,
                    &self.project,
                    "github",
                    "token",
                    &tokens.access_token,
                ) {
                    return failed(format!("Failed to save token: {e}"));
                }
                done()
            }
            Err(action) => action.into_step(),
        }
    }
}

/// A GitHub sign-in that has its device code and waits for the person to approve it.
pub struct GithubLogin {
    device_code: DeviceCode,
    http_client: reqwest::Client,
    interval: u64,
    provider: GithubProvider,
}

impl GithubLogin {
    /// Asks GitHub for a device code.
    pub async fn begin(http_client: reqwest::Client, project: &str) -> Result<Self, String> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", GITHUB_OAUTH_CLIENT_ID)
            .append_pair("scope", GITHUB_OAUTH_SCOPES)
            .finish();
        let resp = http_client
            .post(DEVICE_CODE_URL)
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Failed to contact GitHub: {e}"))?;

        let status = resp.status();
        let body_bytes = read_body_limited(resp, "device code").await?;
        if !status.is_success() {
            let preview = String::from_utf8_lossy(&body_bytes);
            return Err(format!(
                "GitHub device code request failed (HTTP {status}): {preview}"
            ));
        }
        let dc_resp: GhDeviceCodeResponse = serde_json::from_slice(&body_bytes)
            .map_err(|e| format!("Failed to parse device code response: {e}"))?;

        Ok(Self {
            device_code: DeviceCode {
                user_code: dc_resp.user_code,
                verification_uri: dc_resp.verification_uri,
                expires_in: dc_resp.expires_in,
            },
            http_client,
            interval: dc_resp.interval,
            provider: GithubProvider {
                project: project.to_string(),
                device_code: dc_resp.device_code,
                data_dir: crate::consts::data_dir().to_path_buf(),
            },
        })
    }

    /// The code and address the person has to use.
    pub fn device_code(&self) -> &DeviceCode {
        &self.device_code
    }

    /// Polls GitHub until the sign-in is approved, refused, expired or cancelled, and stores the token.
    pub async fn complete(self, cancel: &CancellationToken) -> LoginEnd {
        run_device_code_poll(
            DevicePoll {
                cancel,
                http_client: self.http_client,
                interval: self.interval,
                expires_in: self.device_code.expires_in,
            },
            self.provider,
        )
        .await
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code asserts via unwrap/expect"
)]
mod tests {
    use super::super::device_code::test_support::{expiry_of, failure_of, is_done, slow_down_of};
    use super::*;

    #[test]
    fn parse_device_code_response() {
        let json = r#"{
            "device_code": "abc",
            "user_code": "WDJB-MJHT",
            "verification_uri": "https://github.com/login/device",
            "expires_in": 900,
            "interval": 5
        }"#;
        let r: GhDeviceCodeResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.device_code, "abc");
        assert_eq!(r.user_code, "WDJB-MJHT");
        assert_eq!(r.verification_uri, "https://github.com/login/device");
        assert_eq!(r.expires_in, 900);
        assert_eq!(r.interval, 5);
    }

    #[test]
    fn parse_token_success_response() {
        let json = r#"{
            "access_token": "gho_abc123",
            "token_type": "bearer",
            "scope": "repo,read:user"
        }"#;
        let r: GhTokenResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.access_token, "gho_abc123");
    }

    #[test]
    fn parse_token_success_without_scope_field() {
        let json = r#"{"access_token": "gho_x", "token_type": "bearer"}"#;
        let r: GhTokenResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.access_token, "gho_x");
    }

    #[test]
    fn parse_authorization_pending_error() {
        let json = r#"{"error": "authorization_pending", "error_description": "The authorization request is still pending."}"#;
        let r: GhTokenErrorResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.error, "authorization_pending");
    }

    #[test]
    fn parse_slow_down_error() {
        let json = r#"{"error": "slow_down"}"#;
        let r: GhTokenErrorResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.error, "slow_down");
        assert!(r.error_description.is_none());
    }

    #[test]
    fn map_authorization_pending_returns_none() {
        assert!(map_github_error("authorization_pending").is_none());
    }

    #[test]
    fn map_slow_down_returns_none() {
        assert!(map_github_error("slow_down").is_none());
    }

    #[test]
    fn map_expired_token_returns_message() {
        let m = map_github_error("expired_token").expect("expired_token should map");
        assert!(m.contains("expired"));
    }

    #[test]
    fn map_access_denied_returns_message() {
        let m = map_github_error("access_denied").expect("access_denied should map");
        assert!(m.contains("denied"));
    }

    #[test]
    fn map_incorrect_client_credentials_blames_speedwave_config() {
        let m = map_github_error("incorrect_client_credentials")
            .expect("incorrect_client_credentials should map");
        assert!(m.contains("Speedwave"));
        assert!(m.contains("misconfigured"));
    }

    #[test]
    fn map_device_flow_disabled_blames_speedwave_config() {
        let m = map_github_error("device_flow_disabled").expect("device_flow_disabled should map");
        assert!(m.contains("Speedwave"));
        assert!(m.contains("not enabled"));
    }

    #[test]
    fn map_incorrect_device_code_is_internal_error() {
        let m =
            map_github_error("incorrect_device_code").expect("incorrect_device_code should map");
        assert!(m.to_lowercase().contains("internal"));
    }

    #[test]
    fn map_unsupported_grant_type_is_internal_error() {
        let m =
            map_github_error("unsupported_grant_type").expect("unsupported_grant_type should map");
        assert!(m.to_lowercase().contains("internal"));
    }

    #[test]
    fn map_unknown_error_returns_generic_message() {
        let m = map_github_error("some_future_error").expect("unknown code should still map");
        assert!(m.to_lowercase().contains("unexpected"));
    }

    fn provider() -> GithubProvider {
        provider_in(std::env::temp_dir())
    }

    fn provider_in(data_dir: std::path::PathBuf) -> GithubProvider {
        GithubProvider {
            project: "p".to_string(),
            device_code: "dc".to_string(),
            data_dir,
        }
    }

    fn ok_status() -> reqwest::StatusCode {
        reqwest::StatusCode::OK
    }

    #[test]
    fn provider_pending_keeps_polling_without_slow_down() {
        let body = br#"{"error":"authorization_pending"}"#;
        assert!(!slow_down_of(
            provider().handle_token_response(ok_status(), body)
        ));
    }

    #[test]
    fn provider_slow_down_keeps_polling_with_slow_down() {
        let body = br#"{"error":"slow_down"}"#;
        assert!(slow_down_of(
            provider().handle_token_response(ok_status(), body)
        ));
    }

    #[test]
    fn provider_expired_token_ends_as_expired() {
        let body = br#"{"error":"expired_token"}"#;
        let message = expiry_of(provider().handle_token_response(ok_status(), body));
        assert!(message.contains(DEVICE_CODE_EXPIRED_MSG));
    }

    #[test]
    fn provider_access_denied_fails() {
        let body = br#"{"error":"access_denied"}"#;
        let message = failure_of(provider().handle_token_response(ok_status(), body));
        assert!(message.contains("denied"));
    }

    #[test]
    fn provider_unparseable_body_fails_with_an_unexpected_response_error() {
        let body = b"<html>nonsense</html>";
        let message = failure_of(provider().handle_token_response(ok_status(), body));
        assert!(message.contains("Unexpected response from GitHub"));
    }

    #[test]
    fn provider_success_saves_token_and_finishes() {
        let tmp = tempfile::tempdir().unwrap();

        let body = br#"{"access_token":"SENTINEL-997-github","token_type":"bearer"}"#;
        let step = provider_in(tmp.path().to_path_buf()).handle_token_response(ok_status(), body);
        assert!(is_done(&step));
        let name = speedwave_secret_store::SecretName::integration("p", "github", "token").unwrap();
        let stored = speedwave_secret_store::SecretStore::open(tmp.path())
            .unwrap()
            .read(&name)
            .unwrap();
        assert_eq!(
            stored.as_deref().map(String::as_str),
            Some("SENTINEL-997-github")
        );
        assert!(!crate::plugin::token_dir_in(tmp.path(), "p", "github")
            .join("token")
            .exists());
        assert!(
            crate::oauth_persist::test_support::files_containing(tmp.path(), "SENTINEL-997")
                .is_empty()
        );
    }

    #[test]
    fn provider_save_failure_fails_without_the_token() {
        let tmp = tempfile::tempdir().unwrap();
        let big = "x".repeat(crate::consts::MAX_CREDENTIAL_BYTES + 1);
        let body = format!(r#"{{"access_token":"{big}","token_type":"bearer"}}"#);
        let message = failure_of(
            provider_in(tmp.path().to_path_buf())
                .handle_token_response(ok_status(), body.as_bytes()),
        );
        assert!(message.starts_with("Failed to save token"));
        assert!(!message.contains(&big));
        assert!(!tmp.path().join("secrets").exists());
    }

    #[test]
    fn classify_accepts_success_body() {
        let body = br#"{"access_token":"a","token_type":"bearer","scope":"repo"}"#;
        assert!(classify_github_response(200, body).is_ok());
    }

    #[test]
    fn classify_pending_keeps_polling() {
        let body = br#"{"error":"authorization_pending"}"#;
        assert!(matches!(
            classify_github_response(200, body),
            Err(PollAction::KeepPolling)
        ));
    }

    #[test]
    fn classify_slow_down_backs_off() {
        let body = br#"{"error":"slow_down"}"#;
        assert!(matches!(
            classify_github_response(200, body),
            Err(PollAction::SlowDown)
        ));
    }

    #[test]
    fn classify_expired_token_is_expired() {
        let body = br#"{"error":"expired_token"}"#;
        assert!(matches!(
            classify_github_response(200, body),
            Err(PollAction::Expired(_))
        ));
    }

    #[test]
    fn classify_access_denied_is_failed() {
        let body = br#"{"error":"access_denied"}"#;
        assert!(matches!(
            classify_github_response(200, body),
            Err(PollAction::Failed(_))
        ));
    }

    #[test]
    fn classify_garbage_is_failed_with_http_status() {
        match classify_github_response(502, b"not json") {
            Err(PollAction::Failed(msg)) => {
                assert!(msg.contains("HTTP 502"), "status must surface: {msg}");
            }
            _ => panic!("expected Failed with HTTP status"),
        }
    }
}
