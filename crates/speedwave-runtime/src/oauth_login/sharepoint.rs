use super::device_code::{
    done, failed, run_device_code_poll, DeviceCodeProvider, DevicePoll, PollAction, PollStep,
    DEVICE_CODE_EXPIRED_MSG,
};
use super::{DeviceCode, LoginEnd, MICROSOFT_PROVIDER_ID};
use crate::consts::{MAX_CREDENTIAL_BYTES, SHAREPOINT_OAUTH_SCOPES};
use crate::http_client::read_body_limited;
use serde::Deserialize;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const CLIENT_ID_KEY: &str = "clientId";
const TENANT_ID_KEY: &str = "tenantId";

#[derive(Deserialize)]
struct MsDeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
    #[serde(rename = "message")]
    _message: String,
}

#[derive(Deserialize)]
struct MsTokenResponse {
    access_token: String,
    refresh_token: String,
    #[serde(rename = "token_type")]
    _token_type: String,
    expires_in: u64,
}

impl MsTokenResponse {
    fn expires_in(&self) -> u64 {
        self.expires_in
    }
}

#[derive(Deserialize)]
struct MsTokenErrorResponse {
    error: String,
    error_description: Option<String>,
}

struct SpOAuthState<'a> {
    client_id: &'a str,
    tenant_id: &'a str,
    refresh_token: &'a str,
    access_token: &'a str,
    scopes: &'a str,
    expires_in: u64,
}

struct SharepointProvider {
    project: String,
    client_id: String,
    tenant_id: String,
    device_code: String,
    token_url: String,
    data_dir: std::path::PathBuf,
}

/// A SharePoint sign-in request that passed the checks.
pub struct PreparedSharepointLogin {
    project: String,
    client_id: String,
    tenant_id: String,
}

/// A SharePoint device code sign-in.
pub struct SharepointLogin {
    device_code: DeviceCode,
    http_client: reqwest::Client,
    interval: u64,
    provider: SharepointProvider,
}

/// Stored SharePoint application and tenant ids of the last sign-in.
pub fn stored_app_ids(project: &str) -> (Option<String>, Option<String>) {
    stored_app_ids_in(crate::consts::data_dir(), project)
}

impl SharepointLogin {
    /// Checks the application and tenant ids.
    pub fn prepare(
        project: &str,
        client_id: &str,
        tenant_id: &str,
    ) -> Result<PreparedSharepointLogin, String> {
        uuid::Uuid::parse_str(client_id)
            .map_err(|_| "client_id must be a valid UUID".to_string())?;
        validate_tenant_id(tenant_id)?;
        Ok(PreparedSharepointLogin {
            project: project.to_string(),
            client_id: client_id.to_string(),
            tenant_id: tenant_id.to_string(),
        })
    }
}

impl PreparedSharepointLogin {
    /// Asks Microsoft for a device code.
    pub async fn begin(self, http_client: reqwest::Client) -> Result<SharepointLogin, String> {
        let devicecode_url = format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/devicecode",
            self.tenant_id
        );
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.client_id)
            .append_pair("scope", SHAREPOINT_OAUTH_SCOPES)
            .finish();
        let resp = http_client
            .post(&devicecode_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Failed to contact Microsoft: {e}"))?;

        let status = resp.status();
        let body_bytes = read_body_limited(resp, "device code").await?;
        if !status.is_success() {
            let preview = String::from_utf8_lossy(&body_bytes);
            return Err(format!(
                "Microsoft device code request failed (HTTP {status}): {preview}"
            ));
        }
        let dc_resp: MsDeviceCodeResponse = serde_json::from_slice(&body_bytes)
            .map_err(|e| format!("Failed to parse device code response: {e}"))?;

        let token_url = format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
            self.tenant_id
        );
        Ok(SharepointLogin {
            device_code: DeviceCode {
                user_code: dc_resp.user_code,
                verification_uri: dc_resp.verification_uri,
                expires_in: dc_resp.expires_in,
            },
            http_client,
            interval: dc_resp.interval,
            provider: SharepointProvider {
                project: self.project,
                client_id: self.client_id,
                tenant_id: self.tenant_id,
                device_code: dc_resp.device_code,
                token_url,
                data_dir: crate::consts::data_dir().to_path_buf(),
            },
        })
    }
}

impl SharepointLogin {
    /// The code to show.
    pub fn device_code(&self) -> &DeviceCode {
        &self.device_code
    }

    /// Waits for the approval and stores the tokens.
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

impl DeviceCodeProvider for SharepointProvider {
    fn token_request(&self, client: &reqwest::Client) -> reqwest::RequestBuilder {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "urn:ietf:params:oauth:grant-type:device_code")
            .append_pair("client_id", &self.client_id)
            .append_pair("device_code", &self.device_code)
            .finish();
        client
            .post(&self.token_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
    }

    fn handle_token_response(
        &self,
        http_status: reqwest::StatusCode,
        body_bytes: &[u8],
    ) -> PollStep {
        match classify_sharepoint_response(http_status.as_u16(), body_bytes) {
            Ok(()) => {
                let tokens: MsTokenResponse = match serde_json::from_slice(body_bytes) {
                    Ok(t) => t,
                    Err(e) => return failed(format!("Failed to parse token response: {e}")),
                };
                if let Err(e) = save_tokens_in(
                    &self.data_dir,
                    &self.project,
                    &self.client_id,
                    &self.tenant_id,
                    &tokens,
                ) {
                    return failed(format!("Failed to save tokens: {e}"));
                }
                done()
            }
            Err(action) => action.into_step(),
        }
    }
}

fn stored_app_ids_in(
    data_dir: &std::path::Path,
    project: &str,
) -> (Option<String>, Option<String>) {
    let raw = std::fs::read_to_string(crate::plugin::oauth_state_file_in(
        data_dir,
        project,
        "sharepoint",
    ))
    .unwrap_or_default();
    let state: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    let field = |key: &str| {
        state["providerData"][key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    (field(CLIENT_ID_KEY), field(TENANT_ID_KEY))
}

fn validate_tenant_id(tenant_id: &str) -> Result<(), String> {
    if tenant_id.is_empty() {
        return Err("tenant_id is required".to_string());
    }
    if tenant_id.contains('\0') {
        return Err("tenant_id contains null byte".to_string());
    }
    if tenant_id.len() > 253 {
        return Err("tenant_id exceeds 253 characters".to_string());
    }

    if matches!(tenant_id, "common" | "organizations" | "consumers") {
        return Ok(());
    }

    let stripped = tenant_id.replace('-', "");
    if stripped.len() == 32 && stripped.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(());
    }

    let bytes = tenant_id.as_bytes();
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if !first.is_ascii_alphanumeric() || !last.is_ascii_alphanumeric() {
        return Err(format!("invalid tenant_id: {tenant_id}"));
    }
    if tenant_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Ok(());
    }

    Err(format!("invalid tenant_id: {tenant_id}"))
}

fn save_tokens_in(
    data_dir: &std::path::Path,
    project: &str,
    client_id: &str,
    tenant_id: &str,
    tokens: &MsTokenResponse,
) -> Result<(), String> {
    save_oauth_state_in(
        data_dir,
        project,
        "sharepoint",
        &SpOAuthState {
            client_id,
            tenant_id,
            refresh_token: &tokens.refresh_token,
            access_token: &tokens.access_token,
            scopes: SHAREPOINT_OAUTH_SCOPES,
            expires_in: tokens.expires_in(),
        },
    )
}

fn save_oauth_state_in(
    data_dir: &std::path::Path,
    project: &str,
    service: &str,
    st: &SpOAuthState<'_>,
) -> Result<(), String> {
    let max = MAX_CREDENTIAL_BYTES;
    if st.refresh_token.len() > max {
        return Err(format!("refresh_token exceeds {max} bytes"));
    }
    if st.access_token.len() > max {
        return Err(format!("access_token exceeds {max} bytes"));
    }
    let scopes_vec: Vec<String> = st.scopes.split_whitespace().map(String::from).collect();
    let mut provider_data = std::collections::BTreeMap::new();
    provider_data.insert(CLIENT_ID_KEY.to_string(), st.client_id.to_string());
    provider_data.insert(TENANT_ID_KEY.to_string(), st.tenant_id.to_string());

    crate::oauth_persist::write_oauth_state(
        data_dir,
        project,
        service,
        &crate::oauth_persist::OAuthStateParams {
            provider: MICROSOFT_PROVIDER_ID,
            grant_type: None,
            provider_data,
            scopes: scopes_vec.clone(),
            granted_scopes: scopes_vec,
            refresh_token: st.refresh_token,
            access_token: Some(st.access_token),
            expires_in: st.expires_in,
        },
    )
}

fn classify_sharepoint_response(status: u16, bytes: &[u8]) -> Result<(), PollAction> {
    if serde_json::from_slice::<MsTokenResponse>(bytes).is_ok() {
        return Ok(());
    }
    if let Ok(err) = serde_json::from_slice::<MsTokenErrorResponse>(bytes) {
        return Err(match err.error.as_str() {
            "authorization_pending" => PollAction::KeepPolling,
            "slow_down" => PollAction::SlowDown,
            "expired_token" => PollAction::Expired(DEVICE_CODE_EXPIRED_MSG.to_string()),
            "authorization_declined" => {
                PollAction::Failed("Authorization was declined".to_string())
            }
            "bad_verification_code" => PollAction::Failed("Invalid verification code".to_string()),
            other => {
                let msg = err
                    .error_description
                    .as_deref()
                    .map(redact_ms_error_description)
                    .unwrap_or_else(|| other.to_string());
                PollAction::Failed(msg)
            }
        });
    }
    let preview = String::from_utf8_lossy(bytes);
    let truncated = preview.chars().take(200).collect::<String>();
    Err(PollAction::Failed(format!(
        "Unexpected response from Microsoft (HTTP {status}): {truncated}"
    )))
}

fn redact_ms_error_description(raw: &str) -> String {
    if raw.is_empty() {
        return "no description".to_string();
    }
    let bytes = raw.as_bytes();
    if let Some(start) = raw.find("AADSTS") {
        let mut end = start + "AADSTS".len();
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end > start + "AADSTS".len() {
            return raw[start..end].to_string();
        }
    }
    "redacted".to_string()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "unwrap is fine in test assertions")]
mod tests {
    use super::super::device_code::test_support::{expiry_of, failure_of, is_done, slow_down_of};
    use super::*;
    use speedwave_secret_store::{SecretName, SecretStore};

    const SENTINEL_RT: &str = "SENTINEL-997-sharepoint-refresh";
    const SENTINEL_AT: &str = "SENTINEL-997-sharepoint-access";

    fn read_secret(data_dir: &std::path::Path, field: &str) -> Option<String> {
        let name = SecretName::integration("test-project", "sharepoint", field).unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .read(&name)
            .unwrap()
            .map(|value| value.as_str().to_string())
    }

    #[test]
    fn validate_tenant_id_accepts_uuid_with_hyphens() {
        assert!(validate_tenant_id("550e8400-e29b-41d4-a716-446655440000").is_ok());
    }

    #[test]
    fn validate_tenant_id_accepts_uuid_without_hyphens() {
        assert!(validate_tenant_id("550e8400e29b41d4a716446655440000").is_ok());
    }

    #[test]
    fn validate_tenant_id_accepts_common() {
        assert!(validate_tenant_id("common").is_ok());
    }

    #[test]
    fn validate_tenant_id_accepts_organizations() {
        assert!(validate_tenant_id("organizations").is_ok());
    }

    #[test]
    fn validate_tenant_id_accepts_consumers() {
        assert!(validate_tenant_id("consumers").is_ok());
    }

    #[test]
    fn validate_tenant_id_accepts_fqdn() {
        assert!(validate_tenant_id("contoso.onmicrosoft.com").is_ok());
    }

    #[test]
    fn validate_tenant_id_rejects_empty() {
        assert!(validate_tenant_id("").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_path_traversal() {
        assert!(validate_tenant_id("../evil").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_query_injection() {
        assert!(validate_tenant_id("tenant?inject=1").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_fragment() {
        assert!(validate_tenant_id("tenant#fragment").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_spaces() {
        assert!(validate_tenant_id("tenant with spaces").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_percent() {
        assert!(validate_tenant_id("tenant%20encoded").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_null_byte() {
        assert!(validate_tenant_id("tenant\0evil").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_backslash() {
        assert!(validate_tenant_id("tenant\\evil").is_err());
    }

    #[test]
    fn validate_tenant_id_rejects_over_253_chars() {
        let long = "a".repeat(254);
        assert!(validate_tenant_id(&long).is_err());
    }

    #[test]
    fn validate_tenant_id_accepts_253_chars() {
        let long = "a".repeat(253);
        assert!(validate_tenant_id(&long).is_ok());
    }

    #[test]
    fn client_id_accepts_valid_uuid() {
        assert!(uuid::Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").is_ok());
    }

    #[test]
    fn client_id_rejects_non_uuid() {
        assert!(uuid::Uuid::parse_str("not-a-uuid").is_err());
    }

    #[test]
    fn ms_device_code_response_deserializes() {
        let json = r#"{
            "device_code": "dc123",
            "user_code": "ABCD1234",
            "verification_uri": "https://microsoft.com/devicelogin",
            "expires_in": 900,
            "interval": 5,
            "message": "Enter code ABCD1234"
        }"#;
        let resp: MsDeviceCodeResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.device_code, "dc123");
        assert_eq!(resp.user_code, "ABCD1234");
        assert_eq!(resp.verification_uri, "https://microsoft.com/devicelogin");
        assert_eq!(resp.expires_in, 900);
        assert_eq!(resp.interval, 5);
    }

    #[test]
    fn ms_token_response_deserializes() {
        let json = r#"{
            "access_token": "eyJ...",
            "refresh_token": "0.AR...",
            "token_type": "Bearer",
            "expires_in": 3600
        }"#;
        let resp: MsTokenResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.access_token, "eyJ...");
        assert_eq!(resp.refresh_token, "0.AR...");
    }

    #[test]
    fn ms_token_error_response_deserializes_expired() {
        let json = r#"{
            "error": "expired_token",
            "error_description": "The device code has expired"
        }"#;
        let resp: MsTokenErrorResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.error, "expired_token");
        assert_eq!(
            resp.error_description.unwrap(),
            "The device code has expired"
        );
    }

    #[test]
    fn ms_token_error_response_deserializes_declined() {
        let json = r#"{"error": "authorization_declined"}"#;
        let resp: MsTokenErrorResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.error, "authorization_declined");
        assert!(resp.error_description.is_none());
    }

    #[test]
    fn ms_token_error_response_deserializes_bad_code() {
        let json = r#"{"error": "bad_verification_code", "error_description": "Bad code"}"#;
        let resp: MsTokenErrorResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.error, "bad_verification_code");
    }

    #[test]
    fn redact_keeps_aadsts_code_and_drops_free_text() {
        let raw = "AADSTS50158: External challenge; UPN=alice@contoso.com; tenant=11111111-2222-3333-4444-555555555555; policy=\"Require Compliant Device\"";
        let out = redact_ms_error_description(raw);
        assert_eq!(out, "AADSTS50158");
        assert!(!out.contains("alice@contoso.com"));
        assert!(!out.contains("contoso"));
        assert!(!out.contains("Require Compliant Device"));
    }

    #[test]
    fn redact_returns_placeholder_for_non_aadsts() {
        assert_eq!(
            redact_ms_error_description("unexpected free-form leak"),
            "redacted"
        );
    }

    #[test]
    fn redact_returns_no_description_for_empty() {
        assert_eq!(redact_ms_error_description(""), "no description");
    }

    #[test]
    fn save_oauth_state_writes_json_with_required_fields() {
        let tmp = tempfile::tempdir().unwrap();
        save_oauth_state_in(
            tmp.path(),
            "test-project",
            "sharepoint",
            &SpOAuthState {
                client_id: "11111111-1111-1111-1111-111111111111",
                tenant_id: "common",
                refresh_token: SENTINEL_RT,
                access_token: SENTINEL_AT,
                scopes: crate::consts::SHAREPOINT_OAUTH_SCOPES,
                expires_in: 3600,
            },
        )
        .unwrap();

        let path = crate::plugin::oauth_state_file_in(tmp.path(), "test-project", "sharepoint");
        let content = std::fs::read_to_string(&path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(json["provider"], "microsoft");
        assert_eq!(
            json["providerData"]["clientId"],
            "11111111-1111-1111-1111-111111111111"
        );
        assert_eq!(json["providerData"]["tenantId"], "common");
        assert!(json.get("clientId").is_none());
        assert!(json.get("tenantId").is_none());
        assert!(json.get("refreshToken").is_none());
        assert_eq!(
            read_secret(tmp.path(), "refresh_token").as_deref(),
            Some(SENTINEL_RT)
        );
        assert_eq!(
            read_secret(tmp.path(), "access_token").as_deref(),
            Some(SENTINEL_AT)
        );
        assert!(
            crate::oauth_persist::test_support::files_containing(tmp.path(), "SENTINEL-997")
                .is_empty()
        );
        assert!(json["scopes"].as_array().unwrap().len() >= 2);
        assert!(json["grantedScopes"].as_array().unwrap().len() >= 2);
        assert!(json["expiresAt"].as_str().unwrap().ends_with('Z'));
        assert!(json["lastRefreshAt"].as_str().unwrap().ends_with('Z'));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "oauth.json must be chmod 600");
            let parent_mode = std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(parent_mode, 0o700, "oauth/<project> dir must be 0o700");
        }
    }

    #[test]
    fn save_oauth_state_key_set_matches_documented_ts_schema() {
        const EXPECTED_TOP_LEVEL: &[&str] = &[
            "provider",
            "providerData",
            "scopes",
            "grantedScopes",
            "expiresAt",
            "lastRefreshAt",
        ];
        const EXPECTED_PROVIDER_DATA: &[&str] = &["clientId", "tenantId"];

        let tmp = tempfile::tempdir().unwrap();
        save_oauth_state_in(
            tmp.path(),
            "test-project",
            "sharepoint",
            &SpOAuthState {
                client_id: "11111111-1111-1111-1111-111111111111",
                tenant_id: "common",
                refresh_token: SENTINEL_RT,
                access_token: SENTINEL_AT,
                scopes: crate::consts::SHAREPOINT_OAUTH_SCOPES,
                expires_in: 3600,
            },
        )
        .unwrap();

        let path = crate::plugin::oauth_state_file_in(tmp.path(), "test-project", "sharepoint");
        let content = std::fs::read_to_string(&path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&content).unwrap();

        let top_keys: std::collections::BTreeSet<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let expected_top: std::collections::BTreeSet<&str> =
            EXPECTED_TOP_LEVEL.iter().copied().collect();
        assert_eq!(
            top_keys, expected_top,
            "oauth.json top-level keys drifted from assertOAuthState schema"
        );

        let pd_keys: std::collections::BTreeSet<&str> = json["providerData"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let expected_pd: std::collections::BTreeSet<&str> =
            EXPECTED_PROVIDER_DATA.iter().copied().collect();
        assert_eq!(
            pd_keys, expected_pd,
            "oauth.json providerData keys drifted from the Microsoft schema"
        );
    }

    #[test]
    fn save_oauth_state_rejects_oversized_refresh_token() {
        let tmp = tempfile::tempdir().unwrap();
        let big = "x".repeat(MAX_CREDENTIAL_BYTES + 1);
        let result = save_oauth_state_in(
            tmp.path(),
            "test-project",
            "sharepoint",
            &SpOAuthState {
                client_id: "11111111-1111-1111-1111-111111111111",
                tenant_id: "common",
                refresh_token: &big,
                access_token: "at",
                scopes: crate::consts::SHAREPOINT_OAUTH_SCOPES,
                expires_in: 3600,
            },
        );
        assert!(result.unwrap_err().contains("refresh_token"));
    }

    #[test]
    fn save_oauth_state_rejects_oversized_access_token() {
        let tmp = tempfile::tempdir().unwrap();
        let big = "x".repeat(MAX_CREDENTIAL_BYTES + 1);
        let result = save_oauth_state_in(
            tmp.path(),
            "test-project",
            "sharepoint",
            &SpOAuthState {
                client_id: "11111111-1111-1111-1111-111111111111",
                tenant_id: "common",
                refresh_token: "rt",
                access_token: &big,
                scopes: crate::consts::SHAREPOINT_OAUTH_SCOPES,
                expires_in: 3600,
            },
        );
        assert!(result.unwrap_err().contains("access_token"));
        assert!(!tmp.path().join("secrets").exists());
    }

    #[test]
    fn the_stored_app_ids_are_the_ones_of_the_last_saved_sign_in() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(stored_app_ids_in(tmp.path(), "test-project"), (None, None));
        let tokens = MsTokenResponse {
            access_token: "at".to_string(),
            refresh_token: "rt".to_string(),
            _token_type: "Bearer".to_string(),
            expires_in: 3600,
        };
        save_tokens_in(tmp.path(), "test-project", "cid", "tid", &tokens).unwrap();
        assert_eq!(
            stored_app_ids_in(tmp.path(), "test-project"),
            (Some("cid".to_string()), Some("tid".to_string()))
        );
    }

    #[test]
    fn prepare_rejects_bad_ids_before_any_request() {
        assert!(SharepointLogin::prepare("p", "not-a-uuid", "common").is_err());
        assert!(SharepointLogin::prepare("p", "11111111-1111-1111-1111-111111111111", "").is_err());
        assert!(
            SharepointLogin::prepare("p", "11111111-1111-1111-1111-111111111111", "common").is_ok()
        );
    }

    #[test]
    fn save_tokens_stores_secrets_and_keeps_metadata_in_the_state_file() {
        let tmp = tempfile::tempdir().unwrap();
        let tokens = MsTokenResponse {
            access_token: SENTINEL_AT.to_string(),
            refresh_token: SENTINEL_RT.to_string(),
            _token_type: "Bearer".to_string(),
            expires_in: 3600,
        };
        save_tokens_in(
            tmp.path(),
            "test-project",
            "11111111-1111-1111-1111-111111111111",
            "common",
            &tokens,
        )
        .unwrap();

        let svc_dir = crate::plugin::token_dir_in(tmp.path(), "test-project", "sharepoint");
        assert!(!svc_dir.join("access_token").exists());
        assert!(
            !svc_dir.join("refresh_token").exists(),
            "refresh_token must NOT be in the worker-mounted dir"
        );
        assert_eq!(
            read_secret(tmp.path(), "access_token").as_deref(),
            Some(SENTINEL_AT)
        );
        assert_eq!(
            read_secret(tmp.path(), "refresh_token").as_deref(),
            Some(SENTINEL_RT)
        );
        assert!(
            crate::oauth_persist::test_support::files_containing(tmp.path(), "SENTINEL-997")
                .is_empty()
        );
        let state_path =
            crate::plugin::oauth_state_file_in(tmp.path(), "test-project", "sharepoint");
        let content = std::fs::read_to_string(&state_path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(json.get("refreshToken").is_none());
        assert_eq!(
            json["providerData"]["clientId"],
            "11111111-1111-1111-1111-111111111111"
        );
        assert_eq!(json["providerData"]["tenantId"], "common");
    }

    #[test]
    fn save_tokens_fails_without_writing_the_state_when_the_install_key_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let other = SecretName::integration("test-project", "gitlab", "token").unwrap();
        SecretStore::open(tmp.path())
            .unwrap()
            .write(&other, "x")
            .unwrap();
        std::fs::remove_file(tmp.path().join("secret-store.key")).unwrap();
        let tokens = MsTokenResponse {
            access_token: SENTINEL_AT.to_string(),
            refresh_token: SENTINEL_RT.to_string(),
            _token_type: "Bearer".to_string(),
            expires_in: 3600,
        };

        let err = save_tokens_in(tmp.path(), "test-project", "cid", "common", &tokens).unwrap_err();

        assert!(!err.contains("SENTINEL-997"));
        assert!(
            !crate::plugin::oauth_state_file_in(tmp.path(), "test-project", "sharepoint").exists()
        );
    }

    #[test]
    fn classify_sp_accepts_success_body() {
        let body =
            br#"{"access_token":"a","refresh_token":"r","token_type":"Bearer","expires_in":3600}"#;
        assert!(classify_sharepoint_response(200, body).is_ok());
    }

    #[test]
    fn classify_sp_pending_keeps_polling() {
        let body = br#"{"error":"authorization_pending"}"#;
        assert!(matches!(
            classify_sharepoint_response(400, body),
            Err(PollAction::KeepPolling)
        ));
    }

    #[test]
    fn classify_sp_slow_down_backs_off() {
        let body = br#"{"error":"slow_down"}"#;
        assert!(matches!(
            classify_sharepoint_response(400, body),
            Err(PollAction::SlowDown)
        ));
    }

    #[test]
    fn classify_sp_expired_token_is_expired() {
        let body = br#"{"error":"expired_token"}"#;
        assert!(matches!(
            classify_sharepoint_response(400, body),
            Err(PollAction::Expired(_))
        ));
    }

    #[test]
    fn classify_sp_declined_is_failed() {
        let body = br#"{"error":"authorization_declined"}"#;
        assert!(matches!(
            classify_sharepoint_response(400, body),
            Err(PollAction::Failed(_))
        ));
    }

    #[test]
    fn classify_sp_other_error_redacts_description() {
        let body =
            br#"{"error":"invalid_grant","error_description":"AADSTS9000 secret tenant detail"}"#;
        match classify_sharepoint_response(400, body) {
            Err(PollAction::Failed(msg)) => {
                assert!(!msg.contains("secret tenant detail"), "leaked: {msg}");
            }
            _ => panic!("expected Failed"),
        }
    }

    #[test]
    fn classify_sp_garbage_is_failed_with_http_status() {
        match classify_sharepoint_response(503, b"not json") {
            Err(PollAction::Failed(msg)) => {
                assert!(msg.contains("HTTP 503"), "status must surface: {msg}");
            }
            _ => panic!("expected Failed with HTTP status"),
        }
    }

    fn provider() -> SharepointProvider {
        provider_in(std::env::temp_dir())
    }

    fn provider_in(data_dir: std::path::PathBuf) -> SharepointProvider {
        SharepointProvider {
            project: "test-project".to_string(),
            client_id: "11111111-1111-1111-1111-111111111111".to_string(),
            tenant_id: "common".to_string(),
            device_code: "dc".to_string(),
            token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token".to_string(),
            data_dir,
        }
    }

    fn ok_status() -> reqwest::StatusCode {
        reqwest::StatusCode::OK
    }

    #[test]
    fn provider_authorization_pending_keeps_polling() {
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
    fn provider_expired_token_ends_with_the_canonical_expired_message() {
        let body = br#"{"error":"expired_token"}"#;
        let message = expiry_of(provider().handle_token_response(ok_status(), body));
        assert_eq!(message, DEVICE_CODE_EXPIRED_MSG);
    }

    #[test]
    fn provider_declined_fails() {
        let body = br#"{"error":"authorization_declined"}"#;
        let message = failure_of(provider().handle_token_response(ok_status(), body));
        assert!(message.contains("declined"));
    }

    #[test]
    fn provider_unknown_error_redacts_description() {
        let body =
            br#"{"error":"interaction_required","error_description":"AADSTS50079: leak here"}"#;
        let message = failure_of(provider().handle_token_response(ok_status(), body));
        assert_eq!(message, "AADSTS50079");
        assert!(!message.contains("leak"));
    }

    #[test]
    fn provider_unparseable_body_fails_with_an_unexpected_response_error() {
        let body = b"<html>nonsense</html>";
        let message = failure_of(provider().handle_token_response(ok_status(), body));
        assert!(message.contains("Unexpected response from Microsoft"));
    }

    #[test]
    fn provider_success_saves_tokens_and_finishes() {
        let tmp = tempfile::tempdir().unwrap();

        let body = br#"{"access_token":"at-secret","refresh_token":"rt-secret","token_type":"Bearer","expires_in":3600}"#;
        let step = provider_in(tmp.path().to_path_buf()).handle_token_response(ok_status(), body);
        assert!(is_done(&step));
        assert_eq!(
            read_secret(tmp.path(), "access_token").as_deref(),
            Some("at-secret")
        );
        assert_eq!(
            read_secret(tmp.path(), "refresh_token").as_deref(),
            Some("rt-secret")
        );
    }
}
