use std::collections::hash_map::Entry;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::bridges::ide_bridge::IdeBridge;
use crate::health;
use crate::reconcile::SharedIdeBridge;
use crate::system_health::{BridgeHealth, IdeBridgeSnapshot};
use crate::types::check_project;
use speedwave_runtime::api::settings;

static START_FAILURES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

pub(crate) fn ensure_ide_bridge_running(
    ide_bridge: &SharedIdeBridge,
    app_handle: &tauri::AppHandle,
    project: &str,
) {
    speedwave_runtime::api::firewall::ensure_firewall_rule();
    ensure_running_in(ide_bridge, project, |project| {
        start_bridge(app_handle, project)
    });
}

fn ensure_running_in(
    ide_bridge: &SharedIdeBridge,
    project: &str,
    start: impl FnOnce(&str) -> anyhow::Result<IdeBridge>,
) {
    if let Err(e) = check_project(project) {
        log::error!("IDE Bridge not started for an invalid project name: {e}");
    } else {
        match ide_bridge.lock() {
            Ok(mut bridges) => {
                if let Entry::Vacant(slot) = bridges.entry(project.to_string()) {
                    match start(project) {
                        Ok(bridge) => {
                            slot.insert(bridge);
                            failures().remove(project);
                        }
                        Err(e) => {
                            log::error!("IDE Bridge start error for project={project}: {e:#}");
                            failures().insert(project.to_string(), format!("{e:#}"));
                        }
                    }
                }
            }
            Err(e) => log::error!("IDE Bridge mutex poisoned: {e}"),
        }
    }
}

pub(crate) fn set_upstream(
    ide_bridge: &SharedIdeBridge,
    project: &str,
    ide_name: String,
    port: u16,
) -> Result<(), String> {
    let bridges = ide_bridge
        .lock()
        .map_err(|e| format!("Bridge mutex poisoned: {e}"))?;
    match bridges.get(project) {
        Some(bridge) => bridge
            .set_upstream(ide_name, port)
            .map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

pub(crate) fn clear_upstream(ide_bridge: &SharedIdeBridge, project: &str) -> Result<(), String> {
    let bridges = ide_bridge
        .lock()
        .map_err(|e| format!("Bridge mutex poisoned: {e}"))?;
    if let Some(bridge) = bridges.get(project) {
        bridge.clear_upstream();
    }
    Ok(())
}

pub(crate) fn stop_project_ide_bridge(ide_bridge: &SharedIdeBridge, project: &str) {
    failures().remove(project);
    match ide_bridge.lock() {
        Ok(mut bridges) => {
            if let Some(mut bridge) = bridges.remove(project) {
                stop(&mut bridge, project);
            }
        }
        Err(e) => log::warn!("IDE Bridge cleanup skipped, mutex poisoned: {e}"),
    }
}

pub(crate) fn stop_all_ide_bridges(ide_bridge: &SharedIdeBridge) {
    failures().clear();
    match ide_bridge.lock() {
        Ok(mut bridges) => {
            for (project, mut bridge) in bridges.drain() {
                stop(&mut bridge, &project);
            }
        }
        Err(e) => log::warn!("IDE Bridge cleanup skipped, mutex poisoned: {e}"),
    }
}

pub(crate) fn ide_bridge_rows(ide_bridge: &SharedIdeBridge) -> Vec<BridgeHealth> {
    let snapshots = match ide_bridge.lock() {
        Ok(bridges) => bridges
            .iter()
            .map(|(project, bridge)| IdeBridgeSnapshot {
                project: project.clone(),
                port: bridge.port(),
                upstream_port: bridge.upstream_port(),
            })
            .collect(),
        Err(e) => {
            log::warn!("IDE Bridge health skipped, mutex poisoned: {e}");
            Vec::new()
        }
    };
    crate::system_health::ide_rows(snapshots, &failures(), health::is_ide_port_alive)
}

fn start_bridge(app_handle: &tauri::AppHandle, project: &str) -> anyhow::Result<IdeBridge> {
    let mut bridge = IdeBridge::new(project)?;
    let handle = app_handle.clone();
    let owner = project.to_string();
    bridge.set_event_callback(std::sync::Arc::new(move |kind, detail| {
        use tauri::Emitter;
        let _ = handle.emit(
            "ide_bridge_event",
            serde_json::json!({ "project": owner, "kind": kind, "detail": detail }),
        );
    }));
    bridge.start()?;
    log::info!("IDE Bridge started for project={project}");
    connect_selected_ide(&bridge, project);
    Ok(bridge)
}

fn connect_selected_ide(bridge: &IdeBridge, project: &str) {
    match settings::load_user(project) {
        Ok(stored) => {
            if let Some(selected) = stored.selected_ide {
                if let Err(e) = bridge.set_upstream(selected.ide_name, selected.port) {
                    log::warn!(
                        "IDE Bridge could not connect the selected IDE of project={project}: {e}"
                    );
                }
            }
        }
        Err(e) => log::warn!("IDE Bridge could not read the settings of project={project}: {e}"),
    }
}

fn stop(bridge: &mut IdeBridge, project: &str) {
    if let Err(e) = bridge.stop() {
        log::warn!("IDE Bridge stop error for project={project}: {e}");
    }
}

fn failures() -> MutexGuard<'static, BTreeMap<String, String>> {
    START_FAILURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_name_that_is_not_a_plain_name_starts_no_bridge_and_creates_no_directory() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let mut start_calls = 0;

        for name in ["../../code/repo", "a/b", "..", "", ".hidden/../x"] {
            ensure_running_in(&bridges, name, |project| {
                start_calls += 1;
                std::fs::create_dir_all(data_dir.path().join(project)).unwrap();
                anyhow::bail!("must not be reached")
            });
        }

        assert_eq!(start_calls, 0);
        assert!(bridges.lock().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(data_dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_valid_project_name_reaches_the_start() {
        let bridges = SharedIdeBridge::default();
        let mut started_for = None;

        ensure_running_in(&bridges, "resql", |project| {
            started_for = Some(project.to_string());
            anyhow::bail!("address in use")
        });

        assert_eq!(started_for.as_deref(), Some("resql"));
        assert!(failures().remove("resql").is_some());
    }
}
