use std::collections::{BTreeMap, HashMap};

use crate::bridges::ide_bridge::IdeBridge;
use crate::health;
use crate::reconcile::SharedIdeBridge;
use crate::system_health::{BridgeHealth, IdeBridgeSnapshot};
use crate::types::check_project;
use speedwave_runtime::api::settings;

pub(crate) enum BridgeSlot {
    Running(Box<IdeBridge>),
    Failed(String),
}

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
        Some(BridgeSlot::Running(bridge)) => bridge
            .set_upstream(ide_name, port)
            .map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}

pub(crate) fn clear_upstream(ide_bridge: &SharedIdeBridge, project: &str) -> Result<(), String> {
    let bridges = ide_bridge
        .lock()
        .map_err(|e| format!("Bridge mutex poisoned: {e}"))?;
    if let Some(BridgeSlot::Running(bridge)) = bridges.get(project) {
        bridge.clear_upstream();
    }
    Ok(())
}

pub(crate) fn stop_project_ide_bridge(ide_bridge: &SharedIdeBridge, project: &str) {
    match ide_bridge.lock() {
        Ok(mut bridges) => {
            if let Some(BridgeSlot::Running(mut bridge)) = bridges.remove(project) {
                stop(&mut bridge, project);
            }
        }
        Err(e) => log::warn!("IDE Bridge cleanup skipped, mutex poisoned: {e}"),
    }
}

pub(crate) fn stop_all_ide_bridges(ide_bridge: &SharedIdeBridge) {
    match ide_bridge.lock() {
        Ok(mut bridges) => {
            for (project, slot) in bridges.drain() {
                if let BridgeSlot::Running(mut bridge) = slot {
                    stop(&mut bridge, &project);
                }
            }
        }
        Err(e) => log::warn!("IDE Bridge cleanup skipped, mutex poisoned: {e}"),
    }
}

pub(crate) fn ide_bridge_rows(ide_bridge: &SharedIdeBridge) -> Vec<BridgeHealth> {
    let (running, failures) = match ide_bridge.lock() {
        Ok(bridges) => snapshots_of(&bridges),
        Err(e) => {
            log::warn!("IDE Bridge health skipped, mutex poisoned: {e}");
            (Vec::new(), BTreeMap::new())
        }
    };
    crate::system_health::ide_rows(running, &failures, health::is_ide_port_alive)
}

fn ensure_running_in(
    ide_bridge: &SharedIdeBridge,
    project: &str,
    start: impl FnOnce(&str) -> anyhow::Result<IdeBridge>,
) {
    if let Err(e) = check_project(project) {
        log::error!("IDE Bridge not started for an invalid project name: {e}");
    } else if !is_running(ide_bridge, project) {
        let started = start(project).map_err(|e| format!("{e:#}"));
        if let Err(error) = &started {
            log::error!("IDE Bridge start error for project={project}: {error}");
        }
        match ide_bridge.lock() {
            Ok(mut bridges) => {
                if let Some(mut surplus) = place(&mut bridges, project, started) {
                    drop(bridges);
                    stop(&mut surplus, project);
                }
            }
            Err(e) => log::error!("IDE Bridge mutex poisoned: {e}"),
        }
    }
}

fn is_running(ide_bridge: &SharedIdeBridge, project: &str) -> bool {
    match ide_bridge.lock() {
        Ok(bridges) => matches!(bridges.get(project), Some(BridgeSlot::Running(_))),
        Err(e) => {
            log::error!("IDE Bridge mutex poisoned: {e}");
            true
        }
    }
}

fn place(
    bridges: &mut HashMap<String, BridgeSlot>,
    project: &str,
    started: Result<IdeBridge, String>,
) -> Option<IdeBridge> {
    let running = matches!(bridges.get(project), Some(BridgeSlot::Running(_)));
    match started {
        Ok(bridge) if running => Some(bridge),
        Ok(bridge) => {
            bridges.insert(project.to_string(), BridgeSlot::Running(Box::new(bridge)));
            None
        }
        Err(_) if running => None,
        Err(error) => {
            bridges.insert(project.to_string(), BridgeSlot::Failed(error));
            None
        }
    }
}

fn snapshots_of(
    bridges: &HashMap<String, BridgeSlot>,
) -> (Vec<IdeBridgeSnapshot>, BTreeMap<String, String>) {
    let mut running = Vec::new();
    let mut failures = BTreeMap::new();
    for (project, slot) in bridges {
        match slot {
            BridgeSlot::Running(bridge) => running.push(IdeBridgeSnapshot {
                project: project.clone(),
                port: bridge.port(),
                upstream_port: bridge.upstream_port(),
            }),
            BridgeSlot::Failed(error) => {
                failures.insert(project.clone(), error.clone());
            }
        }
    }
    (running, failures)
}

fn start_bridge(app_handle: &tauri::AppHandle, project: &str) -> anyhow::Result<IdeBridge> {
    let mut bridge = IdeBridge::new(project, speedwave_runtime::api::consts::data_dir())?;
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

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;

    fn started_bridge(project: &str, data_dir: &std::path::Path) -> IdeBridge {
        let mut bridge = IdeBridge::new(project, data_dir).unwrap();
        bridge.start().unwrap();
        bridge
    }

    fn running_port(bridges: &SharedIdeBridge, project: &str) -> Option<u16> {
        match bridges.lock().unwrap().get(project) {
            Some(BridgeSlot::Running(bridge)) => Some(bridge.port()),
            _ => None,
        }
    }

    fn lock_files(data_dir: &std::path::Path, project: &str) -> Vec<String> {
        std::fs::read_dir(data_dir.join("ide-bridge").join(project))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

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
    fn a_start_error_is_kept_as_the_failed_slot_of_the_project() {
        let bridges = SharedIdeBridge::default();

        ensure_running_in(&bridges, "resql", |_| anyhow::bail!("address in use"));

        let slots = bridges.lock().unwrap();
        let (running, failures) = snapshots_of(&slots);
        assert!(running.is_empty());
        assert_eq!(
            failures.get("resql").map(String::as_str),
            Some("address in use")
        );
    }

    #[test]
    fn a_failed_slot_is_replaced_by_a_running_bridge_on_the_next_start() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        ensure_running_in(&bridges, "resql", |_| anyhow::bail!("address in use"));

        ensure_running_in(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });

        assert!(running_port(&bridges, "resql").is_some());
        assert!(snapshots_of(&bridges.lock().unwrap()).1.is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_start_that_loses_the_race_for_a_project_is_stopped_and_leaves_the_winner() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();

        ensure_running_in(&bridges, "resql", |project| {
            let late = started_bridge(project, data_dir.path());
            ensure_running_in(&bridges, project, |project| {
                Ok(started_bridge(project, data_dir.path()))
            });
            Ok(late)
        });

        let winner = running_port(&bridges, "resql").unwrap();
        assert_eq!(
            lock_files(data_dir.path(), "resql"),
            vec![format!("{winner}.lock")]
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_running_bridge_is_not_started_again() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        ensure_running_in(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });
        let first = running_port(&bridges, "resql");
        let mut start_calls = 0;

        ensure_running_in(&bridges, "resql", |_| {
            start_calls += 1;
            anyhow::bail!("must not be reached")
        });

        assert_eq!(start_calls, 0);
        assert_eq!(running_port(&bridges, "resql"), first);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn stopping_a_project_removes_its_bridge_and_its_failure() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        ensure_running_in(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });
        ensure_running_in(&bridges, "beta", |_| anyhow::bail!("address in use"));

        stop_project_ide_bridge(&bridges, "resql");
        stop_project_ide_bridge(&bridges, "beta");

        assert!(bridges.lock().unwrap().is_empty());
        assert!(lock_files(data_dir.path(), "resql").is_empty());
    }
}
