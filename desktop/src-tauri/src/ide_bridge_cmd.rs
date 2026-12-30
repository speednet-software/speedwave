use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::health;
use crate::ide_bridges;
use crate::reconcile::SharedIdeBridge;
use crate::types::check_project;
use speedwave_runtime::api::config::SelectedIde;
use speedwave_runtime::api::settings::{self, MachineSettings};

static SELECTION: Mutex<()> = Mutex::new(());

#[tauri::command]
pub(crate) fn list_available_ides(project: String) -> Result<Vec<health::DetectedIde>, String> {
    check_project(&project)?;
    let machine = settings::load_machine()
        .map_err(|e| e.to_string())?
        .settings;
    let dir = machine
        .require_project(&project)
        .map_err(|e| e.to_string())?
        .dir
        .clone();
    let others = other_selections_in(
        speedwave_runtime::api::consts::data_dir(),
        &machine,
        &project,
    );
    Ok(health::list_ides_for_project(&dir, &others))
}

#[tauri::command]
pub(crate) async fn select_ide(
    project: String,
    ide_name: String,
    port: u16,
    take_over: bool,
    state: tauri::State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    check_project(&project)?;
    let bridges = state.inner().clone();
    let owner = project.clone();
    crate::project_cmd::run_in_registered_project(&owner, move || {
        one_selection_at_a_time(|| select_ide_held(&bridges, &project, ide_name, port, take_over))
    })
    .await?
}

#[tauri::command]
pub(crate) fn get_selected_ide(project: String) -> Result<Option<SelectedIde>, String> {
    check_project(&project)?;
    let stored = settings::load_user(&project).map_err(|e| e.to_string())?;
    Ok(stored.selected_ide)
}

#[tauri::command]
pub(crate) async fn disconnect_ide(
    project: String,
    state: tauri::State<'_, SharedIdeBridge>,
) -> Result<(), String> {
    check_project(&project)?;
    let bridges = state.inner().clone();
    let owner = project.clone();
    crate::project_cmd::run_in_registered_project(&owner, move || {
        one_selection_at_a_time(|| disconnect_ide_held(&bridges, &project))
    })
    .await?
}

fn one_selection_at_a_time<T>(change: impl FnOnce() -> T) -> T {
    let _held = SELECTION.lock().unwrap_or_else(PoisonError::into_inner);
    change()
}

fn select_ide_held(
    state: &SharedIdeBridge,
    project: &str,
    ide_name: String,
    port: u16,
    take_over: bool,
) -> Result<(), String> {
    if !health::is_ide_port_alive(port) {
        log::warn!(
            target: "ide_bridge",
            "select_ide: port {port} is not a live IDE lock"
        );
        return Err(format!(
            "IDE on port {} is not in the detected IDEs list",
            port
        ));
    }
    log::info!(target: "ide_bridge", "select_ide: connecting project={project} to {ide_name} on port {port}");
    let machine = settings::load_machine()
        .map_err(|e| e.to_string())?
        .settings;
    let selected = SelectedIde {
        ide_name: ide_name.clone(),
        port,
    };
    let released = match select_ide_in(
        speedwave_runtime::api::consts::data_dir(),
        &machine,
        project,
        selected,
        take_over,
    ) {
        Ok(released) => released,
        Err(e) => {
            follow_stored_selection(state, project);
            return Err(e);
        }
    };
    if let Some(previous) = released {
        log::info!(target: "ide_bridge", "select_ide: the IDE on port {port} moved away from project={previous}");
        ide_bridges::clear_upstream(state, &previous)?;
    }
    ide_bridges::set_upstream(state, project, ide_name, port)
}

fn disconnect_ide_held(state: &SharedIdeBridge, project: &str) -> Result<(), String> {
    log::info!(target: "ide_bridge", "disconnect_ide: clearing upstream of project={project}");
    store_selection_in(speedwave_runtime::api::consts::data_dir(), project, None)?;
    ide_bridges::clear_upstream(state, project)
}

fn select_ide_in(
    data_dir: &Path,
    machine: &MachineSettings,
    project: &str,
    selected: SelectedIde,
    take_over: bool,
) -> Result<Option<String>, String> {
    machine
        .require_project(project)
        .map_err(|e| e.to_string())?;
    let others = other_selections_in(data_dir, machine, project);
    let released = project_to_release(&others, selected.port, take_over)?;
    let previous = store_selection_in(data_dir, project, Some(selected))?;
    let cleared = released.as_deref().map_or(Ok(None), |holder| {
        store_selection_in(data_dir, holder, None)
    });
    match cleared {
        Ok(_) => Ok(released),
        Err(e) => {
            if let Err(rollback) = store_selection_in(data_dir, project, previous) {
                log::warn!(target: "ide_bridge", "select_ide: restoring the previous selection of project={project} failed: {rollback}");
            }
            Err(e)
        }
    }
}

fn follow_stored_selection(state: &SharedIdeBridge, project: &str) {
    let applied = match settings::load_user(project) {
        Ok(stored) => match stored.selected_ide {
            Some(selected) => {
                ide_bridges::set_upstream(state, project, selected.ide_name, selected.port)
            }
            None => ide_bridges::clear_upstream(state, project),
        },
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = applied {
        log::warn!(target: "ide_bridge", "select_ide: restoring the upstream of project={project} failed: {e}");
    }
}

fn store_selection_in(
    data_dir: &Path,
    project: &str,
    selected: Option<SelectedIde>,
) -> Result<Option<SelectedIde>, String> {
    let mut previous = None;
    settings::update_in(data_dir, project, |stored| {
        previous = std::mem::replace(&mut stored.selected_ide, selected);
    })
    .map_err(|e| e.to_string())?;
    Ok(previous)
}

fn other_selections_in(
    data_dir: &Path,
    machine: &MachineSettings,
    project: &str,
) -> Vec<(String, SelectedIde)> {
    machine
        .projects
        .iter()
        .filter(|other| other.name != project)
        .filter_map(|other| match settings::load_in(data_dir, &other.name) {
            Ok(loaded) => loaded
                .settings
                .selected_ide
                .map(|selected| (other.name.clone(), selected)),
            Err(e) => {
                log::warn!(
                    target: "ide_bridge",
                    "reading the IDE selection of project={} failed: {e}",
                    other.name
                );
                None
            }
        })
        .collect()
}

fn project_to_release(
    others: &[(String, SelectedIde)],
    port: u16,
    take_over: bool,
) -> Result<Option<String>, String> {
    match health::selected_by_other(others, port) {
        Some(holder) if take_over => Ok(Some(holder.to_string())),
        Some(holder) => Err(format!("IDE on port {port} is used by project '{holder}'")),
        None => Ok(None),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;

    fn others() -> Vec<(String, SelectedIde)> {
        vec![(
            "beta".to_string(),
            SelectedIde {
                ide_name: "IntelliJ IDEA".to_string(),
                port: 63342,
            },
        )]
    }

    #[test]
    fn a_port_used_by_another_project_is_refused_without_take_over() {
        assert_eq!(
            project_to_release(&others(), 63342, false),
            Err("IDE on port 63342 is used by project 'beta'".to_string())
        );
    }

    #[test]
    fn take_over_releases_the_project_that_holds_the_port() {
        assert_eq!(
            project_to_release(&others(), 63342, true),
            Ok(Some("beta".to_string()))
        );
    }

    #[test]
    fn a_free_port_releases_nobody_with_or_without_take_over() {
        assert_eq!(project_to_release(&others(), 53218, false), Ok(None));
        assert_eq!(project_to_release(&others(), 53218, true), Ok(None));
    }

    fn ide(port: u16) -> SelectedIde {
        SelectedIde {
            ide_name: "IntelliJ IDEA".to_string(),
            port,
        }
    }

    fn two_projects() -> (tempfile::TempDir, MachineSettings) {
        let tmp = tempfile::tempdir().unwrap();
        let mut machine = MachineSettings::default();
        for name in ["resql", "beta"] {
            settings::register_project_in(tmp.path(), name, &format!("/tmp/{name}")).unwrap();
            machine.projects.push(settings::RegisteredProject {
                name: name.to_string(),
                dir: format!("/tmp/{name}"),
            });
        }
        (tmp, machine)
    }

    fn stored(data_dir: &Path, project: &str) -> Option<SelectedIde> {
        settings::load_in(data_dir, project)
            .unwrap()
            .settings
            .selected_ide
    }

    #[test]
    fn selecting_a_port_used_by_another_project_is_refused_and_changes_no_settings() {
        let (tmp, machine) = two_projects();
        store_selection_in(tmp.path(), "beta", Some(ide(63342))).unwrap();

        let refused = select_ide_in(tmp.path(), &machine, "resql", ide(63342), false);

        assert_eq!(
            refused,
            Err("IDE on port 63342 is used by project 'beta'".to_string())
        );
        assert_eq!(stored(tmp.path(), "resql"), None);
        assert_eq!(stored(tmp.path(), "beta"), Some(ide(63342)));
    }

    #[test]
    fn take_over_saves_the_selection_and_removes_it_from_the_other_project() {
        let (tmp, machine) = two_projects();
        store_selection_in(tmp.path(), "beta", Some(ide(63342))).unwrap();

        let released = select_ide_in(tmp.path(), &machine, "resql", ide(63342), true);

        assert_eq!(released, Ok(Some("beta".to_string())));
        assert_eq!(stored(tmp.path(), "resql"), Some(ide(63342)));
        assert_eq!(stored(tmp.path(), "beta"), None);
    }

    #[test]
    fn selecting_a_free_port_releases_nobody() {
        let (tmp, machine) = two_projects();
        store_selection_in(tmp.path(), "beta", Some(ide(63342))).unwrap();

        let released = select_ide_in(tmp.path(), &machine, "resql", ide(53218), false);

        assert_eq!(released, Ok(None));
        assert_eq!(stored(tmp.path(), "resql"), Some(ide(53218)));
        assert_eq!(stored(tmp.path(), "beta"), Some(ide(63342)));
    }

    #[test]
    fn two_projects_selecting_the_same_free_port_at_once_leave_it_with_one_of_them() {
        let (tmp, machine) = two_projects();

        for _ in 0..40 {
            for project in ["resql", "beta"] {
                store_selection_in(tmp.path(), project, None).unwrap();
            }
            let barrier = std::sync::Barrier::new(2);
            let results = std::thread::scope(|scope| {
                let attempts = ["resql", "beta"].map(|project| {
                    let (barrier, machine, data_dir) = (&barrier, &machine, tmp.path());
                    scope.spawn(move || {
                        barrier.wait();
                        one_selection_at_a_time(|| {
                            select_ide_in(data_dir, machine, project, ide(63342), false)
                        })
                    })
                });
                attempts.map(|attempt| attempt.join().unwrap())
            });

            let holders = ["resql", "beta"]
                .iter()
                .filter(|project| stored(tmp.path(), project) == Some(ide(63342)))
                .count();
            assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
            assert_eq!(holders, 1);
        }
    }

    #[test]
    fn a_selection_follows_one_that_panicked() {
        let panicked = std::panic::catch_unwind(|| {
            one_selection_at_a_time(|| panic!("selection panicked"));
        });

        assert!(panicked.is_err());
        assert_eq!(one_selection_at_a_time(|| 7), 7);
    }

    #[test]
    fn selecting_for_an_unregistered_project_is_refused() {
        let (tmp, machine) = two_projects();

        let refused = select_ide_in(tmp.path(), &machine, "nope", ide(63342), false);

        assert!(refused.unwrap_err().contains("nope"));
        assert_eq!(stored(tmp.path(), "resql"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_release_restores_the_previous_selection_of_the_taking_project() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, machine) = two_projects();
        store_selection_in(tmp.path(), "resql", Some(ide(53218))).unwrap();
        store_selection_in(tmp.path(), "beta", Some(ide(63342))).unwrap();
        let beta_dir = tmp.path().join("projects").join("beta");
        std::fs::set_permissions(&beta_dir, std::fs::Permissions::from_mode(0o500)).unwrap();

        let result = select_ide_in(tmp.path(), &machine, "resql", ide(63342), true);

        std::fs::set_permissions(&beta_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert_eq!(stored(tmp.path(), "resql"), Some(ide(53218)));
        assert_eq!(stored(tmp.path(), "beta"), Some(ide(63342)));
    }

    #[test]
    fn a_read_only_project_can_still_select_and_disconnect_an_ide() {
        let (tmp, machine) = two_projects();
        settings::update_in(tmp.path(), "resql", |stored| stored.read_only = true).unwrap();

        let released = select_ide_in(tmp.path(), &machine, "resql", ide(63342), false);
        let selected = stored(tmp.path(), "resql");
        let cleared = store_selection_in(tmp.path(), "resql", None);

        assert_eq!(released, Ok(None));
        assert_eq!(selected, Some(ide(63342)));
        assert_eq!(cleared, Ok(Some(ide(63342))));
        assert_eq!(stored(tmp.path(), "resql"), None);
        assert!(
            settings::load_in(tmp.path(), "resql")
                .unwrap()
                .settings
                .read_only
        );
    }
}
