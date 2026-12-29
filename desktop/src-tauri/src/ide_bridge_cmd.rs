use crate::health;
use crate::ide_bridges;
use crate::reconcile::SharedIdeBridge;
use crate::types::check_project;
use speedwave_runtime::api::config::SelectedIde;
use speedwave_runtime::api::settings;

#[tauri::command]
pub(crate) fn list_available_ides(project: String) -> Result<Vec<health::DetectedIde>, String> {
    check_project(&project)?;
    let (dir, others) = project_dir_and_other_selections(&project)?;
    Ok(health::list_ides_for_project(&dir, &others))
}

#[tauri::command]
pub(crate) fn select_ide(
    project: String,
    ide_name: String,
    port: u16,
    take_over: bool,
    state: tauri::State<SharedIdeBridge>,
) -> Result<(), String> {
    check_project(&project)?;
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
    let (_, others) = project_dir_and_other_selections(&project)?;
    if let Some(previous) = project_to_release(&others, port, take_over)? {
        log::info!(target: "ide_bridge", "select_ide: moving the IDE on port {port} away from project={previous}");
        settings::update(&previous, |stored| stored.selected_ide = None)
            .map_err(|e| e.to_string())?;
        ide_bridges::clear_upstream(&state, &previous)?;
    }
    log::info!(target: "ide_bridge", "select_ide: connecting project={project} to {ide_name} on port {port}");
    settings::update(&project, |stored| {
        stored.selected_ide = Some(SelectedIde {
            ide_name: ide_name.clone(),
            port,
        });
    })
    .map_err(|e| e.to_string())?;
    ide_bridges::set_upstream(&state, &project, ide_name, port)
}

#[tauri::command]
pub(crate) fn get_selected_ide(project: String) -> Result<Option<SelectedIde>, String> {
    check_project(&project)?;
    let stored = settings::load_user(&project).map_err(|e| e.to_string())?;
    Ok(stored.selected_ide)
}

#[tauri::command]
pub(crate) fn disconnect_ide(
    project: String,
    state: tauri::State<SharedIdeBridge>,
) -> Result<(), String> {
    check_project(&project)?;
    log::info!(target: "ide_bridge", "disconnect_ide: clearing upstream of project={project}");
    settings::update(&project, |stored| stored.selected_ide = None).map_err(|e| e.to_string())?;
    ide_bridges::clear_upstream(&state, &project)
}

fn project_dir_and_other_selections(
    project: &str,
) -> Result<(String, Vec<(String, SelectedIde)>), String> {
    let machine = settings::load_machine().map_err(|e| e.to_string())?;
    let dir = machine
        .settings
        .require_project(project)
        .map_err(|e| e.to_string())?
        .dir
        .clone();
    let others = machine
        .settings
        .projects
        .iter()
        .filter(|other| other.name != project)
        .filter_map(|other| match settings::load_user(&other.name) {
            Ok(stored) => stored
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
        .collect();
    Ok((dir, others))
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
}
