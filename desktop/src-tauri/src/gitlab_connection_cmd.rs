use crate::types::check_project;
use speedwave_runtime::api::gitlab_connection_test::GitLabTestResult;

#[tauri::command]
pub async fn test_gitlab_connection(
    project: String,
    host_url: String,
    token: Option<String>,
) -> Result<GitLabTestResult, String> {
    check_project(&project)?;
    speedwave_runtime::api::gitlab_connection_test::test_gitlab_connection(
        &project,
        &host_url,
        token.as_deref(),
    )
    .await
}
