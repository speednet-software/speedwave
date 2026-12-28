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
        let step = poll_once(&provider, &http_client, cancel, interval, deadline).await;
        match step {
            PollStep::Finish(end) => break end,
            PollStep::KeepPolling { slow_down } => {
                if slow_down {
                    interval += SLOW_DOWN_STEP_SECS;
                }
            }
        }
    }
}

async fn poll_once<P: DeviceCodeProvider>(
    provider: &P,
    http_client: &reqwest::Client,
    cancel: &CancellationToken,
    interval: u64,
    deadline: tokio::time::Instant,
) -> PollStep {
    if tokio::time::Instant::now() >= deadline {
        PollStep::Finish(LoginEnd::Expired(DEVICE_CODE_EXPIRED_MSG.to_string()))
    } else if !waited_out(cancel, interval).await {
        PollStep::Finish(LoginEnd::Cancelled)
    } else {
        match request_token(provider, http_client, cancel).await {
            Ok((http_status, body_bytes)) => {
                provider.handle_token_response(http_status, &body_bytes)
            }
            Err(end) => PollStep::Finish(end),
        }
    }
}

async fn waited_out(cancel: &CancellationToken, interval: u64) -> bool {
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs(interval)) => true,
        () = cancel.cancelled() => false,
    }
}

async fn request_token<P: DeviceCodeProvider>(
    provider: &P,
    http_client: &reqwest::Client,
    cancel: &CancellationToken,
) -> Result<(reqwest::StatusCode, Vec<u8>), LoginEnd> {
    let sent = provider
        .token_request(http_client)
        .timeout(TOKEN_REQUEST_TIMEOUT)
        .send()
        .await;
    match sent {
        _ if cancel.is_cancelled() => Err(LoginEnd::Cancelled),
        Err(e) => Err(LoginEnd::Failed(format!("Network error: {e}"))),
        Ok(response) => {
            let http_status = response.status();
            read_body_limited(response, "token")
                .await
                .map(|body| (http_status, body))
                .map_err(LoginEnd::Failed)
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
}
