use crate::health;
use crate::reconcile::SharedIdeBridge;
use speedwave_runtime::api::settings;

#[tauri::command]
pub(crate) fn list_available_ides() -> Result<Vec<health::DetectedIde>, String> {
    Ok(health::list_available_ides())
}

#[tauri::command]
pub(crate) fn select_ide(
    ide_name: String,
    port: u16,
    state: tauri::State<SharedIdeBridge>,
    app: tauri::AppHandle,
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
    log::info!(target: "ide_bridge", "select_ide: connecting to {ide_name} on port {port}");

    settings::update_machine(|machine| {
        machine.selected_ide = Some(speedwave_runtime::api::config::SelectedIde {
            ide_name: ide_name.clone(),
            port,
        });
    })
    .map_err(|e| e.to_string())?;

    crate::ensure_ide_bridge_running(&state, &app);

    let guard = state
        .lock()
        .map_err(|e| format!("Bridge mutex poisoned: {e}"))?;
    if let Some(bridge) = guard.as_ref() {
        bridge
            .set_upstream(ide_name, port)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn get_selected_ide(
) -> Result<Option<speedwave_runtime::api::config::SelectedIde>, String> {
    let loaded = settings::load_machine().map_err(|e| e.to_string())?;
    Ok(loaded.settings.selected_ide)
}

#[tauri::command]
pub(crate) fn disconnect_ide(state: tauri::State<SharedIdeBridge>) -> Result<(), String> {
    log::info!(target: "ide_bridge", "disconnect_ide: clearing upstream");
    settings::update_machine(|machine| machine.selected_ide = None).map_err(|e| e.to_string())?;
    let guard = state
        .lock()
        .map_err(|e| format!("Bridge mutex poisoned: {e}"))?;
    if let Some(bridge) = guard.as_ref() {
        bridge.clear_upstream();
    }
    Ok(())
}
