use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use speedwave_runtime::api::runtime::LockedRuntime;
use speedwave_runtime::api::settings::{self, Applied, ApplyError, Plan, PlanId};

use crate::containers_cmd::prepare_error;
use crate::types::check_project;

static LAST_APPLY_ERRORS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

#[derive(Debug, Serialize)]
pub(crate) struct PendingChanges {
    plan: Plan,
    last_apply_error: Option<String>,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ApplyStatus {
    Applied,
    Stale,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(crate) struct ApplyOutcome {
    status: ApplyStatus,
    applied: Vec<String>,
    note: Option<String>,
}

#[tauri::command]
pub async fn get_pending_changes(project: String) -> Result<PendingChanges, String> {
    tokio::task::spawn_blocking(move || read_pending(&project))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn apply_pending_changes(
    project: String,
    expected: Option<PlanId>,
) -> Result<ApplyOutcome, String> {
    tokio::task::spawn_blocking(move || apply_and_remember(&project, expected))
        .await
        .map_err(|e| e.to_string())?
}

fn read_pending(project: &str) -> Result<PendingChanges, String> {
    check_project(project)?;
    let plan = settings::plan_with(project, &crate::reconcile::current_bridges_info(project))
        .map_err(|e| e.to_string())?;
    Ok(PendingChanges {
        plan,
        last_apply_error: last_apply_error(project),
    })
}

fn apply_and_remember(project: &str, expected: Option<PlanId>) -> Result<ApplyOutcome, String> {
    let outcome = outcome_of(prepare_and_apply(project, expected));
    remember(project, &outcome);
    outcome.map_err(|e| e.to_string())
}

fn prepare_and_apply(project: &str, expected: Option<PlanId>) -> Result<Applied, ApplyError> {
    let rt = ready_runtime(project)?;
    build_images(&rt, project)?;
    let applied = apply_in_transaction(&rt, project, expected)?;
    prune_unused_worker_images(&rt, project);
    Ok(applied)
}

fn outcome_of(result: Result<Applied, ApplyError>) -> Result<ApplyOutcome, ApplyError> {
    match result {
        Ok(applied) => Ok(ApplyOutcome {
            status: ApplyStatus::Applied,
            applied: applied.applied,
            note: applied.note,
        }),
        Err(ApplyError::PlanChanged | ApplyError::PlanChangedByBuild) => Ok(ApplyOutcome {
            status: ApplyStatus::Stale,
            applied: Vec::new(),
            note: None,
        }),
        Err(error) => Err(error),
    }
}

fn last_apply_error(project: &str) -> Option<String> {
    LAST_APPLY_ERRORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(project)
        .cloned()
}

fn remember(project: &str, outcome: &Result<ApplyOutcome, ApplyError>) {
    if let Err(error) = outcome {
        LAST_APPLY_ERRORS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(project.to_string(), error.to_string());
    }
}

pub(crate) fn clear_last_apply_error(project: &str) {
    LAST_APPLY_ERRORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(project);
}

fn ready_runtime(project: &str) -> Result<LockedRuntime, ApplyError> {
    check_project(project).map_err(prepare_error)?;
    crate::secret_store_cmd::ensure_ready_for_start().map_err(prepare_error)?;
    crate::containers_cmd::ensure_images_ready().map_err(prepare_error)?;
    crate::containers_cmd::ensure_project_dir_readable(project).map_err(prepare_error)?;
    let rt = speedwave_runtime::api::runtime::detect_runtime();
    rt.ensure_ready()
        .map_err(|e| prepare_error(e.to_string()))?;
    Ok(rt)
}

fn build_images(rt: &LockedRuntime, project: &str) -> Result<(), ApplyError> {
    crate::integrations_cmd::ensure_project_images_built(rt, project).map_err(|sanitized| {
        log::error!("image build failed while applying pending changes: {sanitized}");
        prepare_error(format!(
            "Image build failed: {sanitized}. Containers are still running with the previous configuration."
        ))
    })
}

fn apply_in_transaction(
    rt: &LockedRuntime,
    project: &str,
    expected: Option<PlanId>,
) -> Result<Applied, ApplyError> {
    log::info!("applying pending changes project={project}");
    rt.transaction(project, |rt| {
        apply_or_roll_back(rt, project, expected).map_err(anyhow::Error::new)
    })
    .map_err(|error| match error.downcast::<ApplyError>() {
        Ok(error) => error,
        Err(error) => ApplyError::Prepare(error),
    })
}

fn apply_or_roll_back(
    rt: &LockedRuntime,
    project: &str,
    expected: Option<PlanId>,
) -> Result<Applied, ApplyError> {
    speedwave_runtime::api::update::save_snapshot(project).map_err(|e| {
        prepare_error(format!(
            "Cannot safely apply: failed to write rollback snapshot ({e})"
        ))
    })?;
    crate::containers_cmd::apply_converging(rt, project, expected)
        .map_err(|error| recover(rt, project, error))
}

fn recover(rt: &LockedRuntime, project: &str, error: ApplyError) -> ApplyError {
    log::error!("applying pending changes failed: {error}");
    if !touched_the_stack(&error) {
        return error;
    }
    match speedwave_runtime::api::update::rollback_containers(rt, project) {
        Err(rollback_error) => {
            log::error!("rollback also failed after apply failure: {rollback_error}");
            prepare_error(format!(
                "Apply failed: {error}. Rollback also failed: {rollback_error}. Containers may be in an inconsistent state. Run speedwave to restart manually."
            ))
        }
        Ok(()) => {
            log::warn!("apply for '{project}' failed and its containers were rolled back to the previous configuration");
            prepare_error(format!(
                "Apply failed: {error}. Rolled back to previous configuration."
            ))
        }
    }
}

fn touched_the_stack(error: &ApplyError) -> bool {
    matches!(error, ApplyError::Up { .. } | ApplyError::TornDown(_))
}

fn prune_unused_worker_images(rt: &LockedRuntime, project: &str) {
    if let Err(e) = try_prune_unused_worker_images(rt, project) {
        log::warn!("failed to prune unused worker images: {e:#}");
    }
}

fn try_prune_unused_worker_images(rt: &LockedRuntime, project: &str) -> anyhow::Result<()> {
    let integrations = speedwave_runtime::api::config::resolve_integrations(project)?;
    let keep = speedwave_runtime::api::build::enabled_images(&integrations);
    let manifest = speedwave_runtime::api::bundle::load_current_bundle_manifest()?;
    speedwave_runtime::api::build::prune_orphan_current_bundle_images_locked(rt, &manifest, &keep)?;
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test-only assertions")]
mod tests {
    use super::*;
    use speedwave_runtime::api::settings::{Change, RestartNeeded, ServicePlan};

    fn applied(services: &[&str], note: Option<&str>) -> Applied {
        Applied {
            applied: services.iter().map(|s| s.to_string()).collect(),
            note: note.map(str::to_string),
            images_built: 0,
        }
    }

    fn id(text: &str) -> PlanId {
        serde_json::from_value(serde_json::json!(text)).unwrap()
    }

    #[test]
    fn an_applied_plan_reports_its_services_and_note() {
        let outcome = outcome_of(Ok(applied(&["proxy"], Some("note")))).unwrap();

        assert_eq!(
            outcome,
            ApplyOutcome {
                status: ApplyStatus::Applied,
                applied: vec!["proxy".to_string()],
                note: Some("note".to_string()),
            }
        );
    }

    #[test]
    fn a_plan_that_changed_since_it_was_shown_is_stale_not_an_error() {
        for error in [ApplyError::PlanChanged, ApplyError::PlanChangedByBuild] {
            let outcome = outcome_of(Err(error)).unwrap();

            assert_eq!(outcome.status, ApplyStatus::Stale);
            assert!(outcome.applied.is_empty());
        }
    }

    #[test]
    fn any_other_apply_error_stays_an_error() {
        let error = outcome_of(Err(ApplyError::Prepare(anyhow::anyhow!("no disk")))).unwrap_err();

        assert_eq!(error.to_string(), "no disk");
    }

    #[test]
    fn clearing_removes_a_remembered_apply_error() {
        let project = "remember-failure";

        remember(
            project,
            &outcome_of(Err(ApplyError::Prepare(anyhow::anyhow!("no disk")))),
        );
        assert_eq!(last_apply_error(project), Some("no disk".to_string()));

        clear_last_apply_error(project);
        assert_eq!(last_apply_error(project), None);
    }

    #[test]
    fn a_stale_result_keeps_the_last_error() {
        let project = "remember-stale";
        remember(
            project,
            &outcome_of(Err(ApplyError::Prepare(anyhow::anyhow!("no disk")))),
        );

        remember(project, &outcome_of(Err(ApplyError::PlanChanged)));

        assert_eq!(last_apply_error(project), Some("no disk".to_string()));
    }

    #[test]
    fn errors_are_kept_per_project() {
        remember(
            "remember-one",
            &outcome_of(Err(ApplyError::Prepare(anyhow::anyhow!("one")))),
        );

        assert_eq!(last_apply_error("remember-two"), None);
    }

    #[test]
    fn containers_are_rolled_back_only_after_the_stack_was_touched() {
        assert!(!touched_the_stack(&ApplyError::Prepare(anyhow::anyhow!(
            "x"
        ))));
        assert!(!touched_the_stack(&ApplyError::Build(anyhow::anyhow!("x"))));
        assert!(!touched_the_stack(&ApplyError::PlanChanged));
        assert!(touched_the_stack(&ApplyError::TornDown(anyhow::anyhow!(
            "x"
        ))));
        assert!(touched_the_stack(&ApplyError::Up {
            applied: Vec::new(),
            failed: vec!["proxy".to_string()],
            source: anyhow::anyhow!("x"),
        }));
    }

    #[test]
    fn payloads_match_ts_mirror() {
        use crate::ts_mirror::{rust_fields, serde_names, ts_interface_fields, ts_union_members};
        let ts = include_str!("../../src/src/app/models/pending-changes.ts");
        let service = ServicePlan {
            service: "proxy".to_string(),
            restart_needed: Some(RestartNeeded {
                reason: "changed: model".to_string(),
            }),
        };
        let change = Change {
            service: "proxy".to_string(),
            input: "model".to_string(),
        };
        let plan = Plan {
            id: id("abc"),
            stack_running: true,
            note: None,
            services: vec![service.clone()],
            changes: vec![change.clone()],
            provider_pending: false,
        };
        let pending = PendingChanges {
            plan: plan.clone(),
            last_apply_error: None,
        };
        let plan_json = serde_json::to_value(&plan).unwrap();
        let outcome = ApplyOutcome {
            status: ApplyStatus::Stale,
            applied: Vec::new(),
            note: None,
        };

        assert_eq!(
            rust_fields(&pending),
            ts_interface_fields(ts, "PendingChanges")
        );
        assert_eq!(
            rust_fields(&plan_json),
            ts_interface_fields(ts, "PendingPlan")
        );
        assert_eq!(
            rust_fields(&service),
            ts_interface_fields(ts, "ServicePlan")
        );
        assert_eq!(rust_fields(&change), ts_interface_fields(ts, "PlanChange"));
        assert_eq!(
            rust_fields(&outcome),
            ts_interface_fields(ts, "ApplyOutcome")
        );
        assert_eq!(
            serde_names(&[ApplyStatus::Applied, ApplyStatus::Stale]),
            ts_union_members(ts, "ApplyStatus")
        );
    }
}
