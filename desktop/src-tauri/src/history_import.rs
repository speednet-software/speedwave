use crate::claude_history;
use speedwave_runtime::api::chat_history::{ChatHistory, LegacySession};
use speedwave_runtime::api::consts;
use speedwave_runtime::api::harness::claude_code;
use speedwave_runtime::api::harness_session::HarnessSession;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

static STARTED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub(crate) fn spawn(project: &str, session: HarnessSession, stopping: Arc<AtomicBool>) {
    if !claim(project) {
        return;
    }
    let project = project.to_string();
    std::thread::spawn(move || {
        let finished = import(&project, &session, &stopping);
        if !finished {
            release(&project);
        }
    });
}

fn import(project: &str, session: &HarnessSession, stopping: &AtomicBool) -> bool {
    match ChatHistory::open(consts::data_dir(), project) {
        Ok(history) => import_into(&history, project, session, stopping),
        Err(e) => {
            log::warn!("cannot open the chat history of project={project}: {e}");
            true
        }
    }
}

fn import_into(
    history: &ChatHistory,
    project: &str,
    session: &HarnessSession,
    stopping: &AtomicBool,
) -> bool {
    match claude_history::list_conversations(project) {
        Ok(listed) => {
            let sessions: Vec<LegacySession> = listed
                .into_iter()
                .map(|summary| LegacySession {
                    session_id: summary.session_id,
                    title: summary.title,
                })
                .collect();
            let report =
                history.import_legacy(&claude_code().manifest().slug, &sessions, session, &|| {
                    !stopping.load(Ordering::SeqCst)
                });
            log::info!(
                "chat history import for project={project}: {} imported, {} already there or empty, {} failed",
                report.imported,
                report.skipped,
                report.failed
            );
            !report.stopped_early
        }
        Err(e) => {
            log::warn!("cannot list the harness conversations of project={project}: {e}");
            false
        }
    }
}

fn claim(project: &str) -> bool {
    STARTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashSet::new)
        .insert(project.to_string())
}

fn release(project: &str) {
    if let Some(started) = STARTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        started.remove(project);
    }
}
