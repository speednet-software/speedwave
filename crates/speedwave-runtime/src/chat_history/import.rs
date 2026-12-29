use super::store::{Change, Store};

use super::{ExportError, HistoryExport, ImportReport, LegacySession};

use speedwave_harness_protocol::{HistoryMessage, HistoryRole};

use std::sync::mpsc;

use std::time::Duration;

const PAUSE_BETWEEN_EXPORTS: Duration = Duration::from_millis(100);

pub(super) enum Imported {
    Written,
    Present,
    Empty,
}

pub(super) fn export_within(
    exporter: Box<dyn HistoryExport + Send>,
    id: &str,
    limit: Duration,
) -> Option<Result<Vec<HistoryMessage>, ExportError>> {
    let (sender, receiver) = mpsc::channel();
    let id = id.to_string();
    std::thread::spawn(move || {
        let _ = sender.send(exporter.export_history(&id));
    });
    receiver.recv_timeout(limit).ok()
}

pub(super) fn import_all(
    store: &Store,
    harness: &str,
    sessions: &[LegacySession],
    exporter: &dyn HistoryExport,
    keep_going: &dyn Fn() -> bool,
) -> ImportReport {
    let mut report = ImportReport::default();
    let mut exported_before = false;
    for session in sessions {
        if !keep_going() {
            report.stopped_early = true;
            break;
        }
        if store.contains(&session.session_id) {
            report.skipped += 1;
        } else {
            if exported_before {
                std::thread::sleep(PAUSE_BETWEEN_EXPORTS);
            }
            exported_before = true;
            let exported = exporter.export_history(&session.session_id);
            match exported {
                Ok(messages) => match import_session(
                    store,
                    harness,
                    &session.session_id,
                    session.title.as_deref(),
                    messages,
                ) {
                    Ok(Imported::Written) => report.imported += 1,
                    Ok(Imported::Present | Imported::Empty) => report.skipped += 1,
                    Err(e) => {
                        log::warn!("could not store an imported conversation: {e}");
                        report.failed += 1;
                    }
                },
                Err(e @ ExportError::Unavailable(_)) => {
                    log::warn!("the history import stopped: {}", export_failure_text(&e));
                    report.stopped_early = true;
                    break;
                }
                Err(e @ ExportError::Failed(_)) => {
                    log::warn!(
                        "a conversation could not be exported: {}",
                        export_failure_text(&e)
                    );
                    report.failed += 1;
                }
            }
        }
    }
    report
}

pub(super) fn export_failure_text(error: &ExportError) -> &'static str {
    match error {
        ExportError::Unavailable(_) => "the harness cannot export now",
        ExportError::Failed(_) => "the harness could not export the conversation",
    }
}

pub(super) fn import_session(
    store: &Store,
    harness: &str,
    id: &str,
    title: Option<&str>,
    messages: Vec<HistoryMessage>,
) -> Result<Imported, super::HistoryError> {
    if messages.is_empty() {
        return Ok(Imported::Empty);
    }
    store.update(id, |stored| {
        if stored.exists {
            (Change::Keep, Imported::Present)
        } else {
            stored.meta.harness = Some(harness.to_string());
            stored.meta.title = title.map(super::store::clip);
            stored.meta.model = messages
                .iter()
                .rev()
                .filter(|m| m.role == HistoryRole::Assistant)
                .find_map(|m| m.model.clone());
            stored.messages = messages;
            (Change::Save, Imported::Written)
        }
    })
}
