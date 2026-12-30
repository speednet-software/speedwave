//! The one entry point for migrations of the data directory. The CLI and Desktop call [`run_all`]
//! first on every start, before anything reads the config or a secret.

mod default_project;
mod ide_selection_per_project;
mod legacy_files;
mod machine;
mod secrets_at_rest;
mod session_id_files;
mod settings_files;

use std::path::Path;

use speedwave_fs::with_file_lock_in;

const LOCK_FILE: &str = "migrations.lock";

const MIGRATIONS: &[Migration] = &[
    secrets_at_rest::MIGRATION,
    settings_files::MIGRATION,
    default_project::MIGRATION,
    ide_selection_per_project::MIGRATION,
    legacy_files::MIGRATION,
    session_id_files::MIGRATION,
];

struct Migration {
    name: &'static str,
    run: fn(&Path, &mut Vec<String>) -> Result<(), String>,
}

/// Names and error texts, never values, of the migrations one [`run_all`] call ran.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Migrations that finished without an error, in the order they ran.
    pub executed: Vec<&'static str>,
    /// Name and error text of every failed migration.
    pub failures: Vec<(&'static str, String)>,
    /// Messages the migrations wrote while they ran.
    pub messages: Vec<String>,
}

impl MigrationReport {
    fn failed(&self) -> Vec<&'static str> {
        self.failures.iter().map(|(name, _)| *name).collect()
    }
}

impl std::fmt::Display for MigrationReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "executed {:?}, failed {:?}",
            self.executed,
            self.failed()
        )
    }
}

/// The whole run could not start.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MigrationError {
    /// The exclusive lock `<data_dir>/migrations.lock` could not be taken.
    #[error("cannot take the migrations lock: {0}")]
    Lock(String),
}

/// Runs every migration under an exclusive lock on `<data_dir>/migrations.lock`. A caller that
/// finds the lock taken waits for it and then runs every migration again; each migration
/// recognises finished work by the state of the files.
pub fn run_all(data_dir: &Path) -> Result<MigrationReport, MigrationError> {
    if !data_dir.is_dir() {
        return Ok(MigrationReport::default());
    }
    with_file_lock_in(&data_dir.join(LOCK_FILE), || {
        Ok(run_steps(data_dir, MIGRATIONS))
    })
    .map_err(|e| MigrationError::Lock(format!("{e:#}")))
}

fn run_steps(data_dir: &Path, steps: &[Migration]) -> MigrationReport {
    let mut report = MigrationReport::default();
    for step in steps {
        match (step.run)(data_dir, &mut report.messages) {
            Ok(()) => report.executed.push(step.name),
            Err(reason) => {
                log::warn!("migration {} failed: {reason}", step.name);
                report.failures.push((step.name, reason));
            }
        }
    }
    report
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    fn succeeds(_: &Path, _: &mut Vec<String>) -> Result<(), String> {
        Ok(())
    }

    fn says_something(_: &Path, messages: &mut Vec<String>) -> Result<(), String> {
        messages.push("a note".to_string());
        Ok(())
    }

    fn fails(_: &Path, _: &mut Vec<String>) -> Result<(), String> {
        Err("2 paths could not be removed".to_string())
    }

    #[test]
    fn run_all_removes_a_legacy_file_and_reports_the_step_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("mcp-os-port");
        std::fs::write(&legacy, "SECRET-VALUE").unwrap();

        let report = run_all(tmp.path()).unwrap();

        assert_eq!(
            report.executed,
            vec![
                "secrets_at_rest",
                "settings_files",
                "default_project",
                "ide_selection_per_project",
                "legacy_files",
                "session_id_files"
            ]
        );
        assert!(report.failed().is_empty());
        assert!(report.failures.is_empty());
        assert!(!legacy.exists());
        assert!(!format!("{report:?}").contains("SECRET-VALUE"));
    }

    #[test]
    fn the_report_displays_step_names_only() {
        let report = MigrationReport {
            executed: vec!["first"],
            failures: vec![
                ("second", "reason".to_string()),
                ("third", "other".to_string()),
            ],
            messages: vec!["not shown".to_string()],
        };

        assert_eq!(
            report.to_string(),
            r#"executed ["first"], failed ["second", "third"]"#
        );
    }

    #[test]
    fn run_all_returns_the_messages_of_the_steps() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("mcp-os-port"), "SECRET-VALUE").unwrap();

        let report = run_all(tmp.path()).unwrap();

        assert_eq!(
            report.messages,
            vec![
                "removed 1 legacy path(s) matching mcp-os-port (mcp-os port file from before the \
                 lock file, listed since v0.23.0)"
                    .to_string()
            ]
        );
        assert!(!format!("{report:?}").contains("SECRET-VALUE"));
    }

    #[test]
    fn messages_of_every_step_are_kept_in_order_even_when_a_step_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let steps = [
            Migration {
                name: "first",
                run: says_something,
            },
            Migration {
                name: "second",
                run: fails,
            },
            Migration {
                name: "third",
                run: says_something,
            },
        ];

        let report = run_steps(tmp.path(), &steps);

        assert_eq!(report.messages, vec!["a note", "a note"]);
        assert_eq!(report.failed(), vec!["second"]);
    }

    #[test]
    fn run_all_takes_its_lock_at_the_root_of_the_data_dir() {
        let tmp = tempfile::tempdir().unwrap();

        run_all(tmp.path()).unwrap();

        assert!(tmp.path().join("migrations.lock").is_file());
    }

    #[test]
    fn run_all_runs_again_after_a_finished_run() {
        let tmp = tempfile::tempdir().unwrap();
        run_all(tmp.path()).unwrap();
        std::fs::write(tmp.path().join("mcp-os-pid"), "1").unwrap();

        let report = run_all(tmp.path()).unwrap();

        assert_eq!(
            report.executed,
            vec![
                "secrets_at_rest",
                "settings_files",
                "default_project",
                "ide_selection_per_project",
                "legacy_files",
                "session_id_files"
            ]
        );
        assert!(!tmp.path().join("mcp-os-pid").exists());
    }

    #[test]
    fn run_all_leaves_files_outside_the_list_alone() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("notes.txt"), "{}").unwrap();

        run_all(tmp.path()).unwrap();

        assert_eq!(
            std::fs::read_to_string(tmp.path().join("notes.txt")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn run_all_reads_config_json_into_settings_files_before_the_cleanup_removes_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.json"),
            r#"{"projects": [{"name": "acme", "dir": "/work/acme"}], "active_project": "acme"}"#,
        )
        .unwrap();

        let report = run_all(tmp.path()).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert!(tmp.path().join("settings.json").exists());
        assert!(tmp.path().join("projects/acme/settings.json").exists());
        assert!(!tmp.path().join("config.json").exists());
    }

    #[test]
    fn run_all_keeps_a_config_json_that_could_not_be_moved() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("config.json"), "{ not json").unwrap();

        let report = run_all(tmp.path()).unwrap();

        assert_eq!(report.failed(), vec!["settings_files"]);
        assert!(!tmp.path().join("settings.json").exists());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("config.json")).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn run_all_does_nothing_when_the_data_dir_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("absent");

        let report = run_all(&missing).unwrap();

        assert_eq!(report, MigrationReport::default());
        assert!(!missing.exists());
    }

    #[test]
    fn run_all_fails_when_the_lock_cannot_be_taken() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("migrations.lock")).unwrap();
        let legacy = tmp.path().join("mcp-os-port");
        std::fs::write(&legacy, "1").unwrap();

        let err = run_all(tmp.path()).unwrap_err();

        assert!(matches!(err, MigrationError::Lock(_)));
        assert!(err
            .to_string()
            .starts_with("cannot take the migrations lock"));
        assert!(legacy.exists(), "no migration may run without the lock");
    }

    #[test]
    fn a_failed_step_is_reported_and_the_steps_after_it_still_run() {
        let tmp = tempfile::tempdir().unwrap();
        let steps = [
            Migration {
                name: "first",
                run: succeeds,
            },
            Migration {
                name: "second",
                run: fails,
            },
            Migration {
                name: "third",
                run: succeeds,
            },
        ];

        let report = run_steps(tmp.path(), &steps);

        assert_eq!(report.executed, vec!["first", "third"]);
        assert_eq!(report.failed(), vec!["second"]);
        assert_eq!(
            report.failures,
            vec![("second", "2 paths could not be removed".to_string())]
        );
    }

    #[test]
    fn a_report_without_a_failure_has_no_failure_texts() {
        let tmp = tempfile::tempdir().unwrap();
        let steps = [Migration {
            name: "first",
            run: succeeds,
        }];

        let report = run_steps(tmp.path(), &steps);

        assert!(report.failed().is_empty());
        assert!(report.failures.is_empty());
    }

    #[test]
    fn a_second_caller_waits_for_the_lock_and_then_runs_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let legacy = data_dir.join("mcp-os-port");
        std::fs::write(&legacy, "1").unwrap();
        let released = Arc::new(AtomicBool::new(false));
        let (locked_tx, locked_rx) = mpsc::channel();
        let holder = {
            let lock_path = data_dir.join(LOCK_FILE);
            let released = Arc::clone(&released);
            std::thread::spawn(move || {
                with_file_lock_in(&lock_path, || {
                    locked_tx.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                    released.store(true, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap();
            })
        };
        locked_rx.recv().unwrap();

        let report = run_all(&data_dir).unwrap();

        assert!(
            released.load(Ordering::SeqCst),
            "run_all returned while another holder still owned the lock"
        );
        assert_eq!(
            report.executed,
            vec![
                "secrets_at_rest",
                "settings_files",
                "default_project",
                "ide_selection_per_project",
                "legacy_files",
                "session_id_files"
            ]
        );
        assert!(!legacy.exists());
        holder.join().unwrap();
    }

    #[test]
    fn concurrent_callers_all_finish_without_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        for project in ["alpha", "beta", "gamma"] {
            let dir = data_dir.join("tokens").join(project).join("sharepoint");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("refresh_token"), "old").unwrap();
        }
        let barrier = Arc::new(std::sync::Barrier::new(4));

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let data_dir = data_dir.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    run_all(&data_dir)
                })
            })
            .collect();

        for handle in handles {
            let report = handle.join().unwrap().unwrap();
            assert_eq!(
                report.executed,
                vec![
                    "secrets_at_rest",
                    "settings_files",
                    "default_project",
                    "ide_selection_per_project",
                    "legacy_files",
                    "session_id_files"
                ]
            );
            assert!(report.failed().is_empty());
        }
        for project in ["alpha", "beta", "gamma"] {
            let token = data_dir.join("tokens").join(project).join("sharepoint");
            assert!(!token.join("refresh_token").exists());
        }
    }
}
