use std::path::Path;

use crate::consts;
use crate::host_mcp_process::lock::{self, LockService};

/// How far the detector has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectorRun {
    /// No process serves it.
    Stopped,
    /// Another process serves it; its model state is not visible here.
    Running,
    /// This process serves it and the model is loading.
    Loading,
    /// This process serves it and the model answers.
    Ready,
    /// This process serves it and the model failed to load.
    Failed,
}

/// The process that holds the detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectorHolder {
    /// The process that asked.
    ThisProcess,
    /// Another process, by PID.
    Process(u32),
}

/// The detector as one process sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectorStatus {
    /// Model state when this process holds the detector, else whether the holder answers.
    pub run: DetectorRun,
    /// Port of the detector, when a lock or this process names one.
    pub port: Option<u16>,
    /// Holder named by the lock, or this process.
    pub holder: Option<DetectorHolder>,
}

pub(super) fn detector_status_in(
    data_dir: &Path,
    held_here: Option<(u16, DetectorRun)>,
    answers: &dyn Fn(u32, u16) -> bool,
) -> DetectorStatus {
    match held_here {
        Some((port, run)) => DetectorStatus {
            run,
            port: Some(port),
            holder: Some(DetectorHolder::ThisProcess),
        },
        None => recorded_status(data_dir, answers),
    }
}

fn recorded_status(data_dir: &Path, answers: &dyn Fn(u32, u16) -> bool) -> DetectorStatus {
    match lock::read(
        &data_dir.join(consts::PII_NER_LOCK_FILE),
        LockService::PiiNer,
    ) {
        Some(lock) => DetectorStatus {
            run: if answers(lock.pid, lock.port) {
                DetectorRun::Running
            } else {
                DetectorRun::Stopped
            },
            port: Some(lock.port),
            holder: Some(if lock.pid == std::process::id() {
                DetectorHolder::ThisProcess
            } else {
                DetectorHolder::Process(lock.pid)
            }),
        },
        None => DetectorStatus {
            run: DetectorRun::Stopped,
            port: None,
            holder: None,
        },
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;
    use crate::host_mcp_process::lock::LockFile;

    fn write_lock(data_dir: &Path, pid: u32, port: u16) {
        let lock = LockFile::new(LockService::PiiNer, pid, port, "secret-token".to_string());
        lock::write(&data_dir.join(consts::PII_NER_LOCK_FILE), &lock).unwrap();
    }

    #[test]
    fn a_detector_held_here_reports_its_model_state() {
        let dir = tempfile::tempdir().unwrap();

        for run in [
            DetectorRun::Loading,
            DetectorRun::Ready,
            DetectorRun::Failed,
        ] {
            let status = detector_status_in(dir.path(), Some((51734, run)), &|_, _| false);

            assert_eq!(
                status,
                DetectorStatus {
                    run,
                    port: Some(51734),
                    holder: Some(DetectorHolder::ThisProcess),
                }
            );
        }
    }

    #[test]
    fn a_detector_of_another_process_is_running_while_it_answers() {
        let dir = tempfile::tempdir().unwrap();
        write_lock(dir.path(), 4812, 51734);

        let status =
            detector_status_in(dir.path(), None, &|pid, port| pid == 4812 && port == 51734);

        assert_eq!(
            status,
            DetectorStatus {
                run: DetectorRun::Running,
                port: Some(51734),
                holder: Some(DetectorHolder::Process(4812)),
            }
        );
    }

    #[test]
    fn a_lock_whose_holder_does_not_answer_is_stopped_but_names_the_holder() {
        let dir = tempfile::tempdir().unwrap();
        write_lock(dir.path(), 4812, 51734);

        let status = detector_status_in(dir.path(), None, &|_, _| false);

        assert_eq!(status.run, DetectorRun::Stopped);
        assert_eq!(status.holder, Some(DetectorHolder::Process(4812)));
    }

    #[test]
    fn a_lock_of_this_process_names_this_process() {
        let dir = tempfile::tempdir().unwrap();
        write_lock(dir.path(), std::process::id(), 51734);

        let status = detector_status_in(dir.path(), None, &|_, _| true);

        assert_eq!(status.holder, Some(DetectorHolder::ThisProcess));
    }

    #[test]
    fn without_a_lock_the_detector_is_stopped_and_has_no_holder() {
        let dir = tempfile::tempdir().unwrap();

        let status = detector_status_in(dir.path(), None, &|_, _| true);

        assert_eq!(
            status,
            DetectorStatus {
                run: DetectorRun::Stopped,
                port: None,
                holder: None,
            }
        );
    }
}
