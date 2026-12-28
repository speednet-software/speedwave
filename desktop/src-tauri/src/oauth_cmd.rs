use crate::oauth_flow::{self, DeviceCodeInfo, FlowRegistry};
use crate::types::check_project;
use speedwave_runtime::api::oauth_login::SharepointLogin;
use tokio_util::sync::CancellationToken;

const PROGRESS_EVENT: &str = "sharepoint_oauth_progress";

static FLOW_STATE: FlowRegistry = FlowRegistry::new(PROGRESS_EVENT);

#[tauri::command]
pub async fn start_sharepoint_oauth(
    project: String,
    client_id: String,
    tenant_id: String,
    app: tauri::AppHandle,
) -> Result<DeviceCodeInfo, String> {
    check_project(&project)?;
    let prepared = SharepointLogin::prepare(&project, &client_id, &tenant_id)?;
    let http_client = crate::http_util::build_hardened_client(None)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let cancel = CancellationToken::new();
    FLOW_STATE.install(request_id.clone(), cancel.clone());

    let login = prepared
        .begin(http_client)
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
pub fn cancel_sharepoint_oauth() {
    FLOW_STATE.cancel();
}
