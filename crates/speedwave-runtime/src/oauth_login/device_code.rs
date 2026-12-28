use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::LoginEnd;
use crate::http_client::read_body_limited;

pub(super) const DEVICE_CODE_EXPIRED_MSG: &str = "Device code expired — please try again.";

const SLOW_DOWN_STEP_SECS: u64 = 5;
const TOKEN_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) enum PollStep {
    Finish(LoginEnd),
    KeepPolling { slow_down: bool },
}

pub(super) fn done() -> PollStep {
    PollStep::Finish(LoginEnd::Done { warning: None })
}

pub(super) fn failed(message: String) -> PollStep {
    PollStep::Finish(LoginEnd::Failed(message))
}

pub(super) enum PollAction {
    KeepPolling,
    SlowDown,
    Expired(String),
    Failed(String),
}

impl PollAction {
    pub(super) fn into_step(self) -> PollStep {
        match self {
            PollAction::KeepPolling => PollStep::KeepPolling { slow_down: false },
            PollAction::SlowDown => PollStep::KeepPolling { slow_down: true },
            PollAction::Expired(message) => PollStep::Finish(LoginEnd::Expired(message)),
            PollAction::Failed(message) => PollStep::Finish(LoginEnd::Failed(message)),
        }
    }
}

pub(super) trait DeviceCodeProvider: Send + Sync + 'static {
    fn token_request(&self, client: &reqwest::Client) -> reqwest::RequestBuilder;

    fn handle_token_response(
        &self,
        http_status: reqwest::StatusCode,
        body_bytes: &[u8],
    ) -> PollStep;
}

pub(super) struct DevicePoll<'a> {
    pub(super) cancel: &'a CancellationToken,
    pub(super) http_client: reqwest::Client,
    pub(super) interval: u64,
    pub(super) expires_in: u64,
}

pub(super) async fn run_device_code_poll<P: DeviceCodeProvider>(
    poll: DevicePoll<'_>,
    provider: P,
) -> LoginEnd {
    let DevicePoll {
        cancel,
        http_client,
        mut interval,
        expires_in,
    } = poll;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(expires_in);

    loop {
        if tokio::time::Instant::now() >= deadline {
            return LoginEnd::Expired(DEVICE_CODE_EXPIRED_MSG.to_string());
        }

        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(interval)) => {}
            () = cancel.cancelled() => return LoginEnd::Cancelled,
        }

        let resp = provider
            .token_request(&http_client)
            .timeout(TOKEN_REQUEST_TIMEOUT)
            .send()
            .await;

        if cancel.is_cancelled() {
            return LoginEnd::Cancelled;
        }

        let r = match resp {
            Ok(r) => r,
            Err(e) => return LoginEnd::Failed(format!("Network error: {e}")),
        };

        let http_status = r.status();
        let body_bytes = match read_body_limited(r, "token").await {
            Ok(b) => b,
            Err(e) => return LoginEnd::Failed(e),
        };

        match provider.handle_token_response(http_status, &body_bytes) {
            PollStep::Finish(end) => return end,
            PollStep::KeepPolling { slow_down } => {
                if slow_down {
                    interval += SLOW_DOWN_STEP_SECS;
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    pub(in crate::oauth_login) fn slow_down_of(step: PollStep) -> bool {
        match step {
            PollStep::KeepPolling { slow_down } => slow_down,
            PollStep::Finish(_) => panic!("the poll must keep going"),
        }
    }

    pub(in crate::oauth_login) fn failure_of(step: PollStep) -> String {
        match step {
            PollStep::Finish(LoginEnd::Failed(message)) => message,
            _ => panic!("the poll must end as failed"),
        }
    }

    pub(in crate::oauth_login) fn expiry_of(step: PollStep) -> String {
        match step {
            PollStep::Finish(LoginEnd::Expired(message)) => message,
            _ => panic!("the poll must end as expired"),
        }
    }

    pub(in crate::oauth_login) fn is_done(step: &PollStep) -> bool {
        matches!(step, PollStep::Finish(LoginEnd::Done { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_action_keep_polling_maps_without_slow_down() {
        match PollAction::KeepPolling.into_step() {
            PollStep::KeepPolling { slow_down } => assert!(!slow_down),
            PollStep::Finish(_) => panic!("KeepPolling must not terminate"),
        }
    }

    #[test]
    fn poll_action_slow_down_maps_with_slow_down() {
        match PollAction::SlowDown.into_step() {
            PollStep::KeepPolling { slow_down } => assert!(slow_down),
            PollStep::Finish(_) => panic!("SlowDown must not terminate"),
        }
    }

    #[test]
    fn poll_action_expired_is_terminal() {
        match PollAction::Expired("gone".to_string()).into_step() {
            PollStep::Finish(LoginEnd::Expired(message)) => assert_eq!(message, "gone"),
            _ => panic!("Expired must end the login as expired"),
        }
    }

    #[test]
    fn poll_action_failed_is_terminal_error() {
        match PollAction::Failed("boom".to_string()).into_step() {
            PollStep::Finish(LoginEnd::Failed(message)) => assert_eq!(message, "boom"),
            _ => panic!("Failed must end the login as failed"),
        }
    }

    #[test]
    fn device_code_expired_msg_is_reconciled_single_wording() {
        assert_eq!(
            DEVICE_CODE_EXPIRED_MSG,
            "Device code expired — please try again."
        );
    }
}
