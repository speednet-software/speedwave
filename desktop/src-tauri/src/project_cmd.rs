use crate::chat_registry::{SharedChatSessions, TabEntry};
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

pub(crate) static PROJECT_TRANSITION_LOCK: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

pub(crate) const PROJECT_TRANSITION_BUSY_ERR: &str =
    "Another project operation is already in progress";

pub(crate) fn clear_chat_sessions(registry: &SharedChatSessions) {
    stop_sessions(registry.drain_all());
}

pub(crate) fn close_project_chat_sessions(registry: &SharedChatSessions, project: &str) {
    stop_sessions(registry.drain_project(project));
}

fn stop_sessions(entries: Vec<TabEntry>) {
    for entry in entries {
        let _serialize = entry
            .start_serialize
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match entry.session.lock() {
            Ok(mut session) => {
                if let Err(e) = session.stop() {
                    log::warn!("failed to stop a chat session while closing tabs: {e}");
                }
            }
            Err(poisoned) => {
                if let Err(e) = poisoned.into_inner().stop() {
                    log::warn!("failed to stop a poisoned chat session while closing tabs: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "unwrap/expect are fine in test assertions"
)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_second_project_operation_is_rejected_while_one_runs() {
        let guard = PROJECT_TRANSITION_LOCK.lock().await;
        assert!(PROJECT_TRANSITION_LOCK.try_lock().is_err());
        drop(guard);
        assert!(PROJECT_TRANSITION_LOCK.try_lock().is_ok());
    }

    const TAB_A: &str = "550e8400-e29b-41d4-a716-446655440000";
    const TAB_B: &str = "550e8400-e29b-41d4-a716-446655440001";
    const TAB_C: &str = "550e8400-e29b-41d4-a716-446655440002";

    #[test]
    fn clear_chat_sessions_empties_the_registry_and_leaves_it_usable() {
        let reg: SharedChatSessions =
            std::sync::Arc::new(crate::chat_registry::ChatSessions::default());
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "globex").unwrap();
        reg.prepare(TAB_C, "acme").unwrap();
        clear_chat_sessions(&reg);
        assert!(reg.entry(TAB_A).is_none());
        assert!(reg.entry(TAB_B).is_none());
        assert!(reg.entry(TAB_C).is_none());
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        assert_eq!(entry.project, "acme");
        assert!(reg.entry(TAB_A).is_some());
    }

    #[test]
    fn clear_chat_sessions_on_an_empty_registry_is_a_noop() {
        let reg: SharedChatSessions =
            std::sync::Arc::new(crate::chat_registry::ChatSessions::default());
        clear_chat_sessions(&reg);
        assert!(reg.entry(TAB_A).is_none());
    }

    #[test]
    fn clear_chat_sessions_survives_a_poisoned_session() {
        let reg: SharedChatSessions =
            std::sync::Arc::new(crate::chat_registry::ChatSessions::default());
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        let arc_clone = entry.session.clone();
        let _ = std::thread::spawn(move || {
            let _guard = arc_clone.lock().unwrap();
            panic!("poison the mutex");
        })
        .join();
        clear_chat_sessions(&reg);
        assert!(reg.entry(TAB_A).is_none());
    }

    #[test]
    fn close_project_chat_sessions_closes_only_the_tabs_of_that_project() {
        let reg: SharedChatSessions =
            std::sync::Arc::new(crate::chat_registry::ChatSessions::default());
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "globex").unwrap();
        reg.prepare(TAB_C, "acme").unwrap();
        close_project_chat_sessions(&reg, "acme");
        assert!(reg.entry(TAB_A).is_none());
        assert!(reg.entry(TAB_C).is_none());
        assert!(reg.entry(TAB_B).is_some());
    }

    #[test]
    fn closing_tabs_waits_out_a_tab_start_that_is_in_progress() {
        let reg: SharedChatSessions =
            std::sync::Arc::new(crate::chat_registry::ChatSessions::default());
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        let start_in_progress = entry.start_serialize.lock().unwrap();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closing = std::thread::spawn({
            let reg = reg.clone();
            let closed = closed.clone();
            move || {
                close_project_chat_sessions(&reg, "acme");
                closed.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(!closed.load(std::sync::atomic::Ordering::SeqCst));
        drop(start_in_progress);
        closing.join().expect("the closing thread finishes");
        assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
    }
}
