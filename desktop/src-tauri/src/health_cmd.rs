use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::health::{self, HealthMonitor};
use crate::types::check_project;
use speedwave_runtime::api::config;
use speedwave_runtime::api::runtime::detect_runtime;
use speedwave_runtime::api::settings::apply_managed_change;

static LAST_FAILURES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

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

fn apply_managed_change_now(project: &str) -> Vec<String> {
    let bridges = crate::reconcile::current_bridges_info();
    let result = apply_managed_change(&detect_runtime(), project, Some(&bridges));
    let failure = result.as_ref().err().map(ToString::to_string);
    if is_new_failure(&LAST_FAILURES, project, failure.as_deref()) {
        log::warn!(
            "the change from the organization could not be applied: {}",
            failure.as_deref().unwrap_or_default()
        );
    }
    result.map(|applied| applied.fields).unwrap_or_default()
}

fn is_new_failure(
    memory: &Mutex<BTreeMap<String, String>>,
    project: &str,
    failure: Option<&str>,
) -> bool {
    let mut seen = memory
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match failure {
        None => {
            seen.remove(project);
            false
        }
        Some(text) => {
            seen.insert(project.to_string(), text.to_string())
                .as_deref()
                != Some(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_new_once_and_again_after_a_success_or_a_different_failure() {
        let memory = Mutex::new(BTreeMap::new());

        assert!(is_new_failure(&memory, "acme", Some("one")));
        assert!(!is_new_failure(&memory, "acme", Some("one")));
        assert!(is_new_failure(&memory, "acme", Some("two")));
        assert!(!is_new_failure(&memory, "acme", None));
        assert!(is_new_failure(&memory, "acme", Some("two")));
    }

    #[test]
    fn the_failures_of_two_projects_are_remembered_apart() {
        let memory = Mutex::new(BTreeMap::new());

        assert!(is_new_failure(&memory, "acme", Some("one")));
        assert!(is_new_failure(&memory, "other", Some("one")));
        assert!(!is_new_failure(&memory, "acme", Some("one")));
    }
}
