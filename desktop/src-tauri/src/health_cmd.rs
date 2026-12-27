use crate::health::{self, HealthMonitor};
use crate::types::check_project;
use speedwave_runtime::api::config;

#[tauri::command]
pub(crate) async fn get_health(project: String) -> Result<health::HealthReport, String> {
    tokio::task::spawn_blocking(move || {
        check_project(&project)?;
        let any_os_enabled = cfg!(target_os = "macos")
            && config::resolve_integrations(&project)
                .map(|resolved| resolved.any_os_enabled())
                .unwrap_or_else(|e| {
                    log::warn!("Health check: failed to resolve integrations, using defaults: {e}");
                    false
                });
        Ok(HealthMonitor::check_all(&project, any_os_enabled))
    })
    .await
    .map_err(|e| e.to_string())?
}
