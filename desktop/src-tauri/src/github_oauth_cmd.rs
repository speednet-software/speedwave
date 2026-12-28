use crate::oauth_flow::{self, DeviceCodeInfo, FlowRegistry};
use crate::types::check_project;
use speedwave_runtime::api::oauth_login::GithubLogin;
use tokio_util::sync::CancellationToken;

const PROGRESS_EVENT: &str = "github_oauth_progress";

static FLOW_STATE: FlowRegistry = FlowRegistry::new(PROGRESS_EVENT);

#[tauri::command]
pub async fn start_github_oauth(
    project: String,
    app: tauri::AppHandle,
) -> Result<DeviceCodeInfo, String> {
    check_project(&project)?;
    let http_client = crate::http_util::build_hardened_client(None)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let cancel = CancellationToken::new();
    FLOW_STATE.install(request_id.clone(), cancel.clone());

    let login = GithubLogin::begin(http_client, &project)
        .await
        .inspect_err(|_| FLOW_STATE.clear_if_current(&request_id))?;
    if cancel.is_cancelled() {
        FLOW_STATE.clear_if_current(&request_id);
        return Err("OAuth flow was cancelled".to_string());
    }

    let info = DeviceCodeInfo::new(login.device_code(), request_id.clone());
    tokio::spawn(async move {
        oauth_flow::finish_device_login(
            app,
            &FLOW_STATE,
            request_id,
            project,
            login.complete(&cancel),
        )
        .await;
    });

    Ok(info)
}

#[tauri::command]
pub fn cancel_github_oauth() {
    FLOW_STATE.cancel();
}
