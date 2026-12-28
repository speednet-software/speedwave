use crate::health::{self, HealthMonitor};
use crate::types::check_project;
use speedwave_runtime::api::config;
use speedwave_runtime::api::runtime::detect_runtime;
use speedwave_runtime::api::settings::apply_managed_change;

fn apply_managed_change_now(project: &str) -> Vec<String> {
    let bridges = crate::reconcile::current_bridges_info();
    apply_managed_change(&detect_runtime(), project, Some(&bridges))
        .map(|applied| applied.fields)
        .unwrap_or_else(|e| {
            log::debug!("Health check: the change from the organization could not be applied: {e}");
            Vec::new()
        })
}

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
        let mut report = HealthMonitor::check_all(&project, any_os_enabled);
        report.mdm_applied = apply_managed_change_now(&project);
        Ok(report)
    })
    .await
    .map_err(|e| e.to_string())?
}
