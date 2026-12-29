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
