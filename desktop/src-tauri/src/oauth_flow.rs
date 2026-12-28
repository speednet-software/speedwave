use serde::Serialize;
use speedwave_runtime::api::oauth_login::{DeviceCode, LoginEnd, LoginProgress};
use std::sync::Mutex;
use tauri::Emitter;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Clone)]
pub(crate) struct DeviceCodeInfo {
    pub(crate) user_code: String,
    pub(crate) verification_uri: String,
    pub(crate) expires_in: u64,
    pub(crate) request_id: String,
}

impl DeviceCodeInfo {
    pub(crate) fn new(code: &DeviceCode, request_id: String) -> Self {
        Self {
            user_code: code.user_code.clone(),
            verification_uri: code.verification_uri.clone(),
            expires_in: code.expires_in,
            request_id,
        }
    }
}

#[derive(Serialize, Clone)]
struct OAuthProgressEvent {
    status: String,
    message: String,
    request_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProgressStatus {
    AwaitingRedirect,
    Exchanging,
    Success,
    Error,
    Cancelled,
    Expired,
}

impl ProgressStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ProgressStatus::AwaitingRedirect => "awaiting_redirect",
            ProgressStatus::Exchanging => "exchanging",
            ProgressStatus::Success => "success",
            ProgressStatus::Error => "error",
            ProgressStatus::Cancelled => "cancelled",
            ProgressStatus::Expired => "expired",
        }
    }
}

pub(crate) struct ActiveFlow {
    request_id: String,
    pub(crate) cancel: CancellationToken,
}

pub(crate) struct FlowState {
    current: Option<ActiveFlow>,
}

pub(crate) struct FlowRegistry {
    state: Mutex<FlowState>,
    event_name: &'static str,
}

impl FlowRegistry {
    pub(crate) const fn new(event_name: &'static str) -> Self {
        Self {
            state: Mutex::new(FlowState { current: None }),
            event_name,
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, FlowState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn install(&self, request_id: String, cancel: CancellationToken) {
        let mut state = self.lock_state();
        if let Some(prev) = state.current.take() {
            prev.cancel.cancel();
        }
        state.current = Some(ActiveFlow { request_id, cancel });
    }

    pub(crate) fn clear_if_current(&self, request_id: &str) {
        let mut state = self.lock_state();
        if state.current.as_ref().map(|f| f.request_id.as_str()) == Some(request_id) {
            state.current = None;
        }
    }

    pub(crate) fn cancel(&self) {
        let mut state = self.lock_state();
        if let Some(active) = state.current.take() {
            active.cancel.cancel();
        }
    }
}

pub(crate) fn emit_progress(
    app: &tauri::AppHandle,
    registry: &FlowRegistry,
    status: ProgressStatus,
    message: &str,
    request_id: &str,
) {
    let event = OAuthProgressEvent {
        status: status.as_str().to_string(),
        message: message.to_string(),
        request_id: request_id.to_string(),
    };
    if let Err(e) = app.emit(registry.event_name, &event) {
        log::warn!("failed to emit {}: {e}", registry.event_name);
    }
}

pub(crate) fn emit_terminal(
    app: &tauri::AppHandle,
    registry: &FlowRegistry,
    status: ProgressStatus,
    message: &str,
    request_id: &str,
) {
    emit_progress(app, registry, status, message, request_id);
    registry.clear_if_current(request_id);
}

pub(crate) fn not_cancelled<T>(cancel: &CancellationToken, value: T) -> Result<T, String> {
    if cancel.is_cancelled() {
        Err("OAuth flow was cancelled".to_string())
    } else {
        Ok(value)
    }
}

pub(crate) fn emit_login_end(
    app: &tauri::AppHandle,
    registry: &FlowRegistry,
    request_id: &str,
    project: &str,
    end: LoginEnd,
    success_message: &str,
) {
    match end {
        LoginEnd::Cancelled => emit_terminal(
            app,
            registry,
            ProgressStatus::Cancelled,
            "OAuth flow cancelled",
            request_id,
        ),
        LoginEnd::Expired(message) => {
            emit_terminal(app, registry, ProgressStatus::Expired, &message, request_id)
        }
        LoginEnd::Failed(message) => {
            emit_terminal(app, registry, ProgressStatus::Error, &message, request_id)
        }
        LoginEnd::Done { warning } => {
            if let Some(warning) = warning {
                log::warn!("oauth: {warning}");
            }
            crate::integrations_cmd::restage_container_secrets(project);
            registry.clear_if_current(request_id);
            emit_progress(
                app,
                registry,
                ProgressStatus::Success,
                success_message,
                request_id,
            );
        }
    }
}

pub(crate) fn browser_progress(
    app: tauri::AppHandle,
    registry: &'static FlowRegistry,
    request_id: String,
) -> impl Fn(LoginProgress) + Send + Sync {
    move |progress| match progress {
        LoginProgress::AwaitingRedirect {
            authorize_url,
            redirect_uri,
        } => {
            emit_progress(
                &app,
                registry,
                ProgressStatus::AwaitingRedirect,
                &redirect_uri,
                &request_id,
            );
            if let Err(e) = open::that(&authorize_url) {
                log::warn!("could not open browser automatically: {e}");
            }
        }
        LoginProgress::Exchanging => {
            emit_progress(&app, registry, ProgressStatus::Exchanging, "", &request_id)
        }
        LoginProgress::PastedAddressRejected(_) => {}
    }
}

pub(crate) async fn finish_device_login(
    app: tauri::AppHandle,
    registry: &'static FlowRegistry,
    request_id: String,
    project: String,
    poll: impl std::future::Future<Output = LoginEnd>,
) {
    let end = poll.await;
    emit_login_end(
        &app,
        registry,
        &request_id,
        &project,
        end,
        "Authentication successful",
    );
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "unwrap/expect are fine in test assertions"
)]
mod tests {
    use super::*;
    use serial_test::serial;

    impl ProgressStatus {
        const ALL: &'static [ProgressStatus] = &[
            ProgressStatus::AwaitingRedirect,
            ProgressStatus::Exchanging,
            ProgressStatus::Success,
            ProgressStatus::Error,
            ProgressStatus::Cancelled,
            ProgressStatus::Expired,
        ];
    }

    #[test]
    #[serial]
    fn install_cancels_previous() {
        let reg = FlowRegistry::new("test_oauth_progress");
        let old = CancellationToken::new();
        reg.install("rid-1".to_string(), old.clone());

        let new = CancellationToken::new();
        reg.install("rid-2".to_string(), new.clone());

        assert!(old.is_cancelled(), "previous token must be cancelled");
        assert!(!new.is_cancelled(), "new token must be live");
    }

    #[test]
    #[serial]
    fn clear_if_current_only_clears_matching_id() {
        let reg = FlowRegistry::new("test_oauth_progress");
        reg.install("keep-me".to_string(), CancellationToken::new());

        reg.clear_if_current("other-id");
        assert!(reg.state.lock().unwrap().current.is_some());

        reg.clear_if_current("keep-me");
        assert!(reg.state.lock().unwrap().current.is_none());
    }

    #[test]
    #[serial]
    fn cancel_clears_active() {
        let reg = FlowRegistry::new("test_oauth_progress");
        let token = CancellationToken::new();
        reg.install("rid".to_string(), token.clone());

        reg.cancel();

        assert!(token.is_cancelled());
        assert!(reg.state.lock().unwrap().current.is_none());
    }

    #[test]
    #[serial]
    fn registry_methods_survive_poisoned_lock() {
        static REG: FlowRegistry = FlowRegistry::new("test_oauth_progress");
        let token = CancellationToken::new();
        REG.install("rid".to_string(), token.clone());

        let _ = std::thread::spawn(|| {
            let _guard = REG.state.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(REG.state.lock().is_err(), "lock must be poisoned");

        REG.cancel();
        assert!(token.is_cancelled(), "cancel must work on a poisoned lock");
        REG.install("rid-2".to_string(), CancellationToken::new());
        REG.cancel();
    }

    #[test]
    fn progress_statuses_match_ts_union() {
        let src = include_str!("../../src/src/app/models/integration.ts");
        let start = src
            .find("export interface OAuthProgressEvent")
            .expect("integration.ts must declare OAuthProgressEvent");
        let status_pos = src[start..].find("status:").expect("status field") + start;
        let end = src[status_pos..].find(';').expect("union terminator") + status_pos;
        let mut ts: Vec<String> = src[status_pos + "status:".len()..end]
            .split('|')
            .map(|s| s.trim().trim_matches('\'').to_string())
            .filter(|s| !s.is_empty())
            .collect();
        ts.sort();

        let mut rust: Vec<String> = ProgressStatus::ALL
            .iter()
            .map(|s| s.as_str().to_string())
            .chain(["starting".to_string(), "polling".to_string()])
            .collect();
        rust.sort();

        assert_eq!(
            ts, rust,
            "integration.ts status union drifted from ProgressStatus"
        );
    }
}
