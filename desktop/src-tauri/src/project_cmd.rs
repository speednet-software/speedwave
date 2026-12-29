use crate::types::{ProjectEntry, ProjectList};
use speedwave_runtime::api::settings;

#[tauri::command]
pub(crate) fn list_projects() -> Result<ProjectList, String> {
    let machine = settings::load_machine()
        .map_err(|e| e.to_string())?
        .settings;
    let projects = machine
        .projects
        .iter()
        .map(|p| ProjectEntry {
            name: p.name.clone(),
            dir: p.dir.clone(),
        })
        .collect();
    Ok(ProjectList {
        projects,
        default_project: machine.default_project,
    })
}

#[tauri::command]
pub(crate) fn set_default_project(name: String) -> Result<(), String> {
    speedwave_runtime::api::project::set_default_project(&name).map_err(|e| e.to_string())?;
    crate::browser::sync_with_default_project();
    Ok(())
}

static PROJECT_LIST_LOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

const PROJECT_LIST_BUSY_ERR: &str = "Another project operation is already in progress";

pub(crate) fn check_registered_project(name: &str) -> Result<(), String> {
    speedwave_runtime::api::project::check_registered(name).map_err(|e| e.to_string())
}

pub(crate) fn registered_project_names_or_empty() -> Vec<String> {
    speedwave_runtime::api::project::registered_project_names().unwrap_or_else(|_| {
        log::warn!("the registered projects could not be read, continuing with none");
        Vec::new()
    })
}

pub(crate) async fn hold_registered_project(
    project: &str,
) -> Result<tokio::sync::RwLockReadGuard<'static, ()>, String> {
    hold_registered_in(&PROJECT_LIST_LOCK, project, check_registered_project).await
}

pub(crate) fn begin_project_list_change(
) -> Result<tokio::sync::RwLockWriteGuard<'static, ()>, String> {
    begin_change_in(&PROJECT_LIST_LOCK)
}

async fn hold_registered_in<'a>(
    lock: &'a tokio::sync::RwLock<()>,
    project: &str,
    check: impl FnOnce(&str) -> Result<(), String>,
) -> Result<tokio::sync::RwLockReadGuard<'a, ()>, String> {
    let guard = lock.read().await;
    check(project).map(|()| guard)
}

fn begin_change_in(
    lock: &tokio::sync::RwLock<()>,
) -> Result<tokio::sync::RwLockWriteGuard<'_, ()>, String> {
    lock.try_write()
        .map_err(|_| PROJECT_LIST_BUSY_ERR.to_string())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "unwrap is fine in test assertions")]
mod tests {
    use super::*;
    use std::time::Duration;

    fn registered(_: &str) -> Result<(), String> {
        Ok(())
    }

    #[tokio::test]
    async fn a_start_waits_for_a_running_project_list_change() {
        let lock = tokio::sync::RwLock::new(());
        let change = begin_change_in(&lock).unwrap();

        let waiting = tokio::time::timeout(
            Duration::from_millis(50),
            hold_registered_in(&lock, "a", registered),
        )
        .await;
        assert!(waiting.is_err(), "the start must wait for the change");

        drop(change);
        let started = hold_registered_in(&lock, "a", registered).await;
        assert!(started.is_ok());
    }

    #[tokio::test]
    async fn a_project_list_change_is_refused_while_a_start_runs() {
        let lock = tokio::sync::RwLock::new(());
        let start = hold_registered_in(&lock, "a", registered).await.unwrap();

        assert_eq!(begin_change_in(&lock).unwrap_err(), PROJECT_LIST_BUSY_ERR);

        drop(start);
        assert!(begin_change_in(&lock).is_ok());
    }

    #[tokio::test]
    async fn a_start_of_an_unregistered_project_is_refused_and_holds_nothing() {
        let lock = tokio::sync::RwLock::new(());

        let refused =
            hold_registered_in(&lock, "ghost", |n| Err(format!("Project '{n}' not found")))
                .await
                .unwrap_err();

        assert_eq!(refused, "Project 'ghost' not found");
        assert!(begin_change_in(&lock).is_ok());
    }
}
