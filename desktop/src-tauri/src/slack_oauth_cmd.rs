use crate::oauth_flow::{self, FlowRegistry};
use crate::types::check_project;
use speedwave_runtime::api::oauth_login::{BusyPort, LoginRun, SlackLogin};
use tokio_util::sync::CancellationToken;

const PROGRESS_EVENT: &str = "slack_oauth_progress";

static FLOW_STATE: FlowRegistry = FlowRegistry::new(PROGRESS_EVENT);

#[derive(serde::Serialize, Clone)]
pub(crate) struct SlackOAuthResult {
    request_id: String,
}

#[tauri::command]
pub async fn start_slack_oauth(
    project: String,
    enable_feature: Option<String>,
    app: tauri::AppHandle,
) -> Result<SlackOAuthResult, String> {
    check_project(&project)?;
    let prepared = SlackLogin::prepare(&project, enable_feature.as_deref())?;
    let http_client = crate::http_util::build_hardened_client(None)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let cancel = CancellationToken::new();
    FLOW_STATE.install(request_id.clone(), cancel.clone());

    let login = prepared
        .begin(http_client, BusyPort::Fail)
        .await
        .inspect_err(|_| FLOW_STATE.clear_if_current(&request_id))?;

    let resp = SlackOAuthResult {
        request_id: request_id.clone(),
    };
    tokio::spawn(async move {
        let progress = oauth_flow::browser_progress(app.clone(), &FLOW_STATE, request_id.clone());
        let end = login
            .complete(LoginRun {
                cancel: &cancel,
                paste: None,
                progress: &progress,
            })
            .await;
        oauth_flow::emit_login_end(&app, &FLOW_STATE, &request_id, &project, end, "");
    });

    Ok(resp)
}

#[tauri::command]
pub fn cancel_slack_oauth() {
    FLOW_STATE.cancel();
}
