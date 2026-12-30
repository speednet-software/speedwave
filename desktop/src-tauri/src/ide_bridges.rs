use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::bridges::ide_bridge::IdeBridge;
use crate::health;
use crate::reconcile::SharedIdeBridge;
use crate::system_health::{BridgeHealth, IdeBridgeSnapshot};
use crate::types::check_project;
use speedwave_runtime::api::settings;
use tauri::Manager;

static APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();

static NEXT_START: AtomicU64 = AtomicU64::new(0);

pub(crate) enum BridgeSlot {
    Starting(u64),
    Running(Box<IdeBridge>),
    Failed(String),
}

struct StartClaim<'a> {
    ide_bridge: &'a SharedIdeBridge,
    project: &'a str,
    id: u64,
}

impl Drop for StartClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut bridges) = self.ide_bridge.lock() {
            if holds_claim(&bridges, self.project, self.id) {
                bridges.remove(self.project);
            }
        }
    }
}

pub(crate) fn remember_app_handle(app_handle: &tauri::AppHandle) {
    let _ = APP_HANDLE.set(app_handle.clone());
}

pub(crate) fn ensure_for_stack_start(project: &str) {
    match APP_HANDLE.get() {
        Some(app_handle) => {
            ensure_ide_bridge_running(&app_handle.state::<SharedIdeBridge>(), app_handle, project)
        }
        None => log::warn!("IDE Bridge of project '{project}' not started: no app handle"),
    }
}

pub(crate) fn ensure_ide_bridge_running(
    ide_bridge: &SharedIdeBridge,
    app_handle: &tauri::AppHandle,
    project: &str,
) {
    speedwave_runtime::api::firewall::ensure_firewall_rule();
    ensure_running_in(
        ide_bridge,
        project,
        |project| start_bridge(app_handle, project),
        |bridge| connect_selected_ide(bridge, project),
    );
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
    stop_project_with(ide_bridge, project, stop);
}

pub(crate) fn stop_all_ide_bridges(ide_bridge: &SharedIdeBridge) {
    stop_all_with(ide_bridge, stop);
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

fn stop_project_with(
    ide_bridge: &SharedIdeBridge,
    project: &str,
    stop: impl FnOnce(&mut IdeBridge, &str),
) {
    let removed = match ide_bridge.lock() {
        Ok(mut bridges) => bridges.remove(project),
        Err(e) => {
            log::warn!("IDE Bridge cleanup skipped, mutex poisoned: {e}");
            None
        }
    };
    if let Some(BridgeSlot::Running(mut bridge)) = removed {
        stop(&mut bridge, project);
    }
}

fn stop_all_with(ide_bridge: &SharedIdeBridge, stop: impl Fn(&mut IdeBridge, &str)) {
    let removed: Vec<(String, BridgeSlot)> = match ide_bridge.lock() {
        Ok(mut bridges) => bridges.drain().collect(),
        Err(e) => {
            log::warn!("IDE Bridge cleanup skipped, mutex poisoned: {e}");
            Vec::new()
        }
    };
    for (project, slot) in removed {
        if let BridgeSlot::Running(mut bridge) = slot {
            stop(&mut bridge, &project);
        }
    }
}

fn ensure_running_in(
    ide_bridge: &SharedIdeBridge,
    project: &str,
    start: impl FnOnce(&str) -> anyhow::Result<IdeBridge>,
    connect: impl FnOnce(&IdeBridge),
) {
    if let Err(e) = check_project(project) {
        log::error!("IDE Bridge not started for an invalid project name: {e}");
    } else if let Some(claim) = claim_start(ide_bridge, project) {
        let started = start(project).map_err(|e| format!("{e:#}"));
        if let Err(error) = &started {
            log::error!("IDE Bridge start error for project={project}: {error}");
        }
        match ide_bridge.lock() {
            Ok(mut bridges) => {
                if let Some(mut stopped) = place(&mut bridges, project, claim.id, started, connect)
                {
                    drop(bridges);
                    stop(&mut stopped, project);
                }
            }
            Err(e) => log::error!("IDE Bridge mutex poisoned: {e}"),
        }
    }
}

fn claim_start<'a>(ide_bridge: &'a SharedIdeBridge, project: &'a str) -> Option<StartClaim<'a>> {
    match ide_bridge.lock() {
        Ok(mut bridges) => match bridges.get(project) {
            Some(BridgeSlot::Running(_) | BridgeSlot::Starting(_)) => None,
            Some(BridgeSlot::Failed(_)) | None => {
                let id = NEXT_START.fetch_add(1, Ordering::Relaxed);
                bridges.insert(project.to_string(), BridgeSlot::Starting(id));
                Some(StartClaim {
                    ide_bridge,
                    project,
                    id,
                })
            }
        },
        Err(e) => {
            log::error!("IDE Bridge mutex poisoned: {e}");
            None
        }
    }
}

fn place(
    bridges: &mut HashMap<String, BridgeSlot>,
    project: &str,
    claim: u64,
    started: Result<IdeBridge, String>,
    connect: impl FnOnce(&IdeBridge),
) -> Option<IdeBridge> {
    let claimed = holds_claim(bridges, project, claim);
    match started {
        Ok(bridge) if claimed => {
            connect(&bridge);
            bridges.insert(project.to_string(), BridgeSlot::Running(Box::new(bridge)));
            None
        }
        Ok(bridge) => Some(bridge),
        Err(error) if claimed => {
            bridges.insert(project.to_string(), BridgeSlot::Failed(error));
            None
        }
        Err(_) => None,
    }
}

fn holds_claim(bridges: &HashMap<String, BridgeSlot>, project: &str, claim: u64) -> bool {
    matches!(bridges.get(project), Some(BridgeSlot::Starting(id)) if *id == claim)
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
            BridgeSlot::Starting(_) => {}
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

    fn start_without_selection(
        bridges: &SharedIdeBridge,
        project: &str,
        start: impl FnOnce(&str) -> anyhow::Result<IdeBridge>,
    ) {
        ensure_running_in(bridges, project, start, |_| {});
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
            start_without_selection(&bridges, name, |project| {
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

        start_without_selection(&bridges, "resql", |_| anyhow::bail!("address in use"));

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
        start_without_selection(&bridges, "resql", |_| anyhow::bail!("address in use"));

        start_without_selection(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });

        assert!(running_port(&bridges, "resql").is_some());
        assert!(snapshots_of(&bridges.lock().unwrap()).1.is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_second_start_during_a_start_starts_no_bridge_and_writes_no_lock_file() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let mut second_starts = 0;
        let mut locks_during_the_start = Vec::new();

        start_without_selection(&bridges, "resql", |project| {
            let first = started_bridge(project, data_dir.path());
            start_without_selection(&bridges, project, |project| {
                second_starts += 1;
                Ok(started_bridge(project, data_dir.path()))
            });
            locks_during_the_start = lock_files(data_dir.path(), project);
            Ok(first)
        });

        let running = running_port(&bridges, "resql").unwrap();
        assert_eq!(second_starts, 0);
        assert_eq!(locks_during_the_start, vec![format!("{running}.lock")]);
        assert_eq!(
            lock_files(data_dir.path(), "resql"),
            vec![format!("{running}.lock")]
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_stop_during_a_start_discards_the_started_bridge() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let connects = std::cell::Cell::new(0);

        ensure_running_in(
            &bridges,
            "resql",
            |project| {
                let late = started_bridge(project, data_dir.path());
                stop_project_ide_bridge(&bridges, project);
                Ok(late)
            },
            |_| connects.set(connects.get() + 1),
        );

        assert!(bridges.lock().unwrap().is_empty());
        assert!(lock_files(data_dir.path(), "resql").is_empty());
        assert_eq!(connects.get(), 0);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_stop_of_every_bridge_during_a_start_discards_the_started_bridge() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();

        start_without_selection(&bridges, "resql", |project| {
            let late = started_bridge(project, data_dir.path());
            stop_all_ide_bridges(&bridges);
            Ok(late)
        });

        assert!(bridges.lock().unwrap().is_empty());
        assert!(lock_files(data_dir.path(), "resql").is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_start_stopped_midway_leaves_the_bridge_of_the_start_that_followed_the_stop() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let mut follower = None;

        start_without_selection(&bridges, "resql", |project| {
            let late = started_bridge(project, data_dir.path());
            stop_project_ide_bridge(&bridges, project);
            start_without_selection(&bridges, project, |project| {
                Ok(started_bridge(project, data_dir.path()))
            });
            follower = running_port(&bridges, project);
            Ok(late)
        });

        assert!(follower.is_some());
        assert_eq!(running_port(&bridges, "resql"), follower);
        assert_eq!(
            lock_files(data_dir.path(), "resql"),
            vec![format!("{}.lock", follower.unwrap())]
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_project_bridge_is_stopped_after_the_registry_lock_is_released() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        for project in ["resql", "acme"] {
            start_without_selection(&bridges, project, |project| {
                Ok(started_bridge(project, data_dir.path()))
            });
        }
        let mut registry_free = false;

        stop_project_with(&bridges, "resql", |bridge, project| {
            registry_free = bridges.try_lock().is_ok();
            stop(bridge, project);
        });

        assert!(registry_free);
        assert!(running_port(&bridges, "resql").is_none());
        assert!(running_port(&bridges, "acme").is_some());
        assert!(lock_files(data_dir.path(), "resql").is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn every_bridge_is_stopped_after_the_registry_lock_is_released() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        for project in ["resql", "acme"] {
            start_without_selection(&bridges, project, |project| {
                Ok(started_bridge(project, data_dir.path()))
            });
        }
        let stops_with_a_free_registry = std::cell::Cell::new(0);

        stop_all_with(&bridges, |bridge, project| {
            if bridges.try_lock().is_ok() {
                stops_with_a_free_registry.set(stops_with_a_free_registry.get() + 1);
            }
            stop(bridge, project);
        });

        assert_eq!(stops_with_a_free_registry.get(), 2);
        assert!(bridges.lock().unwrap().is_empty());
        for project in ["resql", "acme"] {
            assert!(lock_files(data_dir.path(), project).is_empty());
        }
    }

    #[test]
    fn a_failed_start_stopped_midway_leaves_no_failure() {
        let bridges = SharedIdeBridge::default();

        start_without_selection(&bridges, "resql", |project| {
            stop_project_ide_bridge(&bridges, project);
            anyhow::bail!("address in use")
        });

        assert!(bridges.lock().unwrap().is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_start_that_panics_does_not_block_the_next_start() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            start_without_selection(&bridges, "resql", |_| panic!("start panicked"));
        }));

        start_without_selection(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });

        assert!(panicked.is_err());
        assert!(running_port(&bridges, "resql").is_some());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_bridge_that_is_starting_is_no_row_of_system_health() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let mut rows_during_the_start = (1, 1);

        start_without_selection(&bridges, "resql", |project| {
            let (running, failures) = snapshots_of(&bridges.lock().unwrap());
            rows_during_the_start = (running.len(), failures.len());
            Ok(started_bridge(project, data_dir.path()))
        });

        assert_eq!(rows_during_the_start, (0, 0));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_running_bridge_is_not_started_again() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        start_without_selection(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });
        let first = running_port(&bridges, "resql");
        let mut start_calls = 0;

        start_without_selection(&bridges, "resql", |_| {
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
        start_without_selection(&bridges, "resql", |project| {
            Ok(started_bridge(project, data_dir.path()))
        });
        start_without_selection(&bridges, "beta", |_| anyhow::bail!("address in use"));

        stop_project_ide_bridge(&bridges, "resql");
        stop_project_ide_bridge(&bridges, "beta");

        assert!(bridges.lock().unwrap().is_empty());
        assert!(lock_files(data_dir.path(), "resql").is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn the_selection_is_read_after_the_start_and_while_the_map_is_locked() {
        let data_dir = tempfile::tempdir().unwrap();
        let bridges = SharedIdeBridge::default();
        let selection = std::cell::Cell::new("old");
        let seen = std::cell::RefCell::new(Vec::new());

        ensure_running_in(
            &bridges,
            "resql",
            |project| {
                let bridge = started_bridge(project, data_dir.path());
                selection.set("new");
                Ok(bridge)
            },
            |_| {
                seen.borrow_mut()
                    .push((selection.get(), bridges.try_lock().is_err()));
            },
        );

        assert_eq!(*seen.borrow(), vec![("new", true)]);
        assert!(running_port(&bridges, "resql").is_some());
    }

    #[test]
    fn a_failed_start_connects_no_upstream() {
        let bridges = SharedIdeBridge::default();
        let connects = std::cell::Cell::new(0);

        ensure_running_in(
            &bridges,
            "resql",
            |_| anyhow::bail!("address in use"),
            |_| connects.set(connects.get() + 1),
        );

        assert_eq!(connects.get(), 0);
    }
}
