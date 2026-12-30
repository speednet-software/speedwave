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

#[tauri::command]
pub(crate) fn reorder_projects(names: Vec<String>) -> Result<(), String> {
    speedwave_runtime::api::project::reorder_projects(&names).map_err(|e| e.to_string())
}

static PROJECT_LIST_LOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

const PROJECT_CHANGE_REFUSED_ERR: &str =
    "A stack start or another project change is in progress. Try again when it has finished.";

const STACK_APPLY_REFUSED_ERR: &str =
    "A project change is in progress. Try again when it has finished.";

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

pub(crate) fn hold_project_for_apply(
    project: &str,
) -> Result<tokio::sync::RwLockReadGuard<'static, ()>, String> {
    hold_for_apply_in(&PROJECT_LIST_LOCK, project, check_registered_project)
}

pub(crate) async fn run_in_registered_project<T: Send + 'static>(
    project: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    run_registered_in(&PROJECT_LIST_LOCK, project, check_registered_project, work).await
}

pub(crate) fn check_registered_project(name: &str) -> Result<(), String> {
    speedwave_runtime::api::project::check_registered(name).map_err(|e| e.to_string())
}

pub(crate) fn begin_project_list_change(
) -> Result<tokio::sync::RwLockWriteGuard<'static, ()>, String> {
    begin_change_in(&PROJECT_LIST_LOCK)
}

async fn run_registered_in<T: Send + 'static>(
    lock: &tokio::sync::RwLock<()>,
    project: &str,
    check: impl FnOnce(&str) -> Result<(), String>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let _registered = hold_registered_in(lock, project, check).await?;
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())
}

async fn hold_registered_in<'a>(
    lock: &'a tokio::sync::RwLock<()>,
    project: &str,
    check: impl FnOnce(&str) -> Result<(), String>,
) -> Result<tokio::sync::RwLockReadGuard<'a, ()>, String> {
    let guard = lock.read().await;
    check(project).map(|()| guard)
}

fn hold_for_apply_in<'a>(
    lock: &'a tokio::sync::RwLock<()>,
    project: &str,
    check: impl FnOnce(&str) -> Result<(), String>,
) -> Result<tokio::sync::RwLockReadGuard<'a, ()>, String> {
    let guard = lock
        .try_read()
        .map_err(|_| STACK_APPLY_REFUSED_ERR.to_string())?;
    check(project).map(|()| guard)
}

fn begin_change_in(
    lock: &tokio::sync::RwLock<()>,
) -> Result<tokio::sync::RwLockWriteGuard<'_, ()>, String> {
    lock.try_write()
        .map_err(|_| PROJECT_CHANGE_REFUSED_ERR.to_string())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "unwrap is fine in test assertions")]
mod tests {
    use super::*;
    use std::time::Duration;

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

        assert_eq!(
            begin_change_in(&lock).unwrap_err(),
            PROJECT_CHANGE_REFUSED_ERR
        );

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

    #[test]
    fn an_apply_is_refused_while_a_project_list_change_runs() {
        let lock = tokio::sync::RwLock::new(());
        let change = begin_change_in(&lock).unwrap();

        let refused = hold_for_apply_in(&lock, "a", registered).unwrap_err();

        assert_eq!(refused, STACK_APPLY_REFUSED_ERR);
        drop(change);
        assert!(hold_for_apply_in(&lock, "a", registered).is_ok());
    }

    #[test]
    fn an_apply_of_an_unregistered_project_is_refused_and_holds_nothing() {
        let lock = tokio::sync::RwLock::new(());

        let refused =
            hold_for_apply_in(&lock, "ghost", |n| Err(format!("Project '{n}' not found")))
                .unwrap_err();

        assert_eq!(refused, "Project 'ghost' not found");
        assert!(begin_change_in(&lock).is_ok());
    }

    #[test]
    fn an_apply_holds_the_project_list_against_a_removal_until_it_ends() {
        let lock = tokio::sync::RwLock::new(());
        let apply = hold_for_apply_in(&lock, "a", registered).unwrap();

        assert_eq!(
            begin_change_in(&lock).unwrap_err(),
            PROJECT_CHANGE_REFUSED_ERR
        );

        drop(apply);
        assert!(begin_change_in(&lock).is_ok());
    }

    #[tokio::test]
    async fn a_session_start_holds_the_project_list_while_its_work_runs() {
        let lock = tokio::sync::RwLock::new(());
        let (running, running_rx) = std::sync::mpsc::channel::<()>();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();

        let start = run_registered_in(&lock, "a", registered, move || {
            running.send(()).unwrap();
            release_rx.recv().unwrap();
            7
        });
        let observe = async {
            while running_rx.try_recv().is_err() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let refused = begin_change_in(&lock).unwrap_err();
            release.send(()).unwrap();
            refused
        };
        let (started, refused) = tokio::join!(start, observe);

        assert_eq!(started.unwrap(), 7);
        assert_eq!(refused, PROJECT_CHANGE_REFUSED_ERR);
        assert!(begin_change_in(&lock).is_ok());
    }

    fn registered(_: &str) -> Result<(), String> {
        Ok(())
    }

    #[tokio::test]
    async fn a_session_start_of_an_unregistered_project_runs_no_work() {
        let lock = tokio::sync::RwLock::new(());

        let refused = run_registered_in(
            &lock,
            "ghost",
            |n| Err(format!("Project '{n}' not found")),
            || panic!("the work must not run"),
        )
        .await
        .unwrap_err();

        assert_eq!(refused, "Project 'ghost' not found");
    }
}
