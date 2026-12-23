use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, SecondsFormat, Utc};
use speedwave_browser_journal::{encode, Event, ProjectName, Record, Timestamp};

const JOURNAL_DIR: &str = "journal";
const AUDIT_DIR: &str = "audit";
const RESERVE_FILE: &str = ".reserve";
const RESERVE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AuditUnavailable;

pub(super) struct Journal {
    browser_dir: PathBuf,
    audit: Mutex<()>,
}

impl Journal {
    pub(super) fn new(browser_dir: PathBuf) -> Self {
        Self {
            browser_dir,
            audit: Mutex::new(()),
        }
    }

    pub(super) fn connection(&self, event: Event) {
        let now = Utc::now();
        let dir = self.browser_dir.join(JOURNAL_DIR);
        if let Err(stage) = self.append(&dir, None, event, now) {
            log::warn!("browser journal write failed at {stage}");
        }
    }

    pub(super) fn ready(&self, project: &str) -> Result<(), AuditUnavailable> {
        let name = audit_name(project)?;
        let dir = self.audit_dir(&name);
        let _audit = self.lock_audit();
        let checked = ensure_dir(&self.browser_dir, &dir)
            .and_then(|()| open_for_append(&day_file(&dir, Utc::now())).map(drop))
            .and_then(|()| ensure_reserve(&dir));
        checked.map_err(|stage| {
            log::error!("browser audit is unavailable at {stage}");
            AuditUnavailable
        })
    }

    pub(super) fn project(&self, project: &str, event: Event) -> Result<(), AuditUnavailable> {
        let name = audit_name(project)?;
        let dir = self.audit_dir(&name);
        let _audit = self.lock_audit();
        let first = self.append(&dir, Some(name.clone()), event.clone(), Utc::now());
        let Err(stage) = first else {
            return Ok(());
        };
        log::warn!("browser audit write failed at {stage}; freeing the reservation");
        free_reserve(&dir);
        self.append(&dir, Some(name), event, Utc::now())
            .map_err(|stage| {
                log::error!("browser audit write failed again at {stage}");
                AuditUnavailable
            })
    }

    fn lock_audit(&self) -> MutexGuard<'_, ()> {
        self.audit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn audit_dir(&self, name: &ProjectName) -> PathBuf {
        self.browser_dir.join(AUDIT_DIR).join(name.as_str())
    }

    fn append(
        &self,
        dir: &Path,
        project: Option<ProjectName>,
        event: Event,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let ts = Timestamp::new(now.to_rfc3339_opts(SecondsFormat::Millis, true))
            .map_err(|_| "the clock".to_string())?;
        let line = encode(&Record { ts, project, event });
        ensure_dir(&self.browser_dir, dir)?;
        let file = day_file(dir, now);
        let mut handle = open_for_append(&file)?;
        append_line(&file, &mut handle, &line, write_all)
    }
}

fn audit_name(project: &str) -> Result<ProjectName, AuditUnavailable> {
    ProjectName::new(project).map_err(|_| {
        log::warn!("browser audit refused: the project name is invalid");
        AuditUnavailable
    })
}

fn day_file(dir: &Path, now: DateTime<Utc>) -> PathBuf {
    dir.join(format!("{}.jsonl", now.format("%Y-%m-%d")))
}

fn ensure_dir(browser_dir: &Path, dir: &Path) -> Result<(), String> {
    let owned: Vec<&Path> = dir
        .ancestors()
        .take_while(|d| d.starts_with(browser_dir))
        .collect();
    for owned in owned.into_iter().rev() {
        if !owned.is_dir() {
            speedwave_fs::ensure_owner_only_dir(owned)
                .map_err(|_| "creating the directory".to_string())?;
        }
    }
    speedwave_fs::set_owner_only_dir(dir).map_err(|_| "restricting the directory".to_string())
}

fn open_for_append(file: &Path) -> Result<File, String> {
    let created = !file.exists();
    let handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| format!("open ({:?})", e.kind()))?;
    if created {
        speedwave_fs::set_owner_only(file).map_err(|_| "restricting the file".to_string())?;
    }
    Ok(handle)
}

fn append_line(
    file: &Path,
    handle: &mut File,
    line: &str,
    write: impl FnOnce(&mut File, &[u8]) -> std::io::Result<()>,
) -> Result<(), String> {
    let before = handle
        .metadata()
        .map_err(|e| format!("stat ({:?})", e.kind()))?
        .len();
    write(handle, format!("{line}\n").as_bytes()).map_err(|e| {
        if let Err(cut) = cut_to(file, before) {
            log::error!(
                "cutting a partial browser journal line failed ({:?})",
                cut.kind()
            );
        }
        format!("write ({:?})", e.kind())
    })
}

fn cut_to(file: &Path, len: u64) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(file)?
        .set_len(len)
}

fn write_all(handle: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    handle.write_all(bytes)?;
    handle.flush()
}

fn ensure_reserve(dir: &Path) -> Result<(), String> {
    let path = dir.join(RESERVE_FILE);
    let whole = std::fs::symlink_metadata(&path)
        .is_ok_and(|m| m.is_file() && m.len() == RESERVE_BYTES as u64);
    if whole {
        return Ok(());
    }
    free_reserve(dir);
    write_reserve(&path).inspect_err(|_| free_reserve(dir))
}

fn write_reserve(path: &Path) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("reserve open ({:?})", e.kind()))?;
    speedwave_fs::set_owner_only(path).map_err(|_| "restricting the reservation".to_string())?;
    file.write_all(&vec![0u8; RESERVE_BYTES])
        .map_err(|e| format!("reserve write ({:?})", e.kind()))?;
    file.sync_all()
        .map_err(|e| format!("reserve sync ({:?})", e.kind()))
}

fn free_reserve(dir: &Path) {
    match std::fs::remove_file(dir.join(RESERVE_FILE)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!(
            "freeing the browser audit reservation failed ({:?})",
            e.kind()
        ),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
pub(super) mod test_support {
    use std::path::Path;

    use super::AUDIT_DIR;

    pub(in crate::browser) fn audit_text(browser_dir: &Path, project: &str) -> String {
        std::fs::read_dir(browser_dir.join(AUDIT_DIR).join(project))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    pub(in crate::browser) fn block_audit(browser_dir: &Path, project: &str) {
        let audit = browser_dir.join(AUDIT_DIR);
        std::fs::create_dir_all(&audit).unwrap();
        let dir = audit.join(project);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::write(dir, "a file where the project's audit directory belongs").unwrap();
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::test_support::block_audit;
    use super::*;
    use chrono::TimeZone;
    use speedwave_browser_journal::{decode, BindMode};
    use speedwave_browser_protocol::TabRef;

    fn lines(path: &Path) -> Vec<Record> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| decode(l).unwrap())
            .collect()
    }

    fn removed() -> Event {
        Event::TabRemoved {
            tab: TabRef::new("t1").unwrap(),
        }
    }

    #[test]
    fn connection_events_go_to_the_daily_journal_and_project_events_to_the_audit() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        let day = Utc.with_ymd_and_hms(2026, 12, 10, 23, 59, 59).unwrap();
        journal
            .append(
                &browser.join(JOURNAL_DIR),
                None,
                Event::BridgeListening {
                    mode: BindMode::Ipv6,
                },
                day,
            )
            .unwrap();
        journal
            .append(
                &browser.join("audit/demo"),
                Some(ProjectName::new("demo").unwrap()),
                removed(),
                day,
            )
            .unwrap();
        journal
            .append(
                &browser.join(JOURNAL_DIR),
                None,
                Event::BridgeListening {
                    mode: BindMode::Ipv4Fallback,
                },
                day,
            )
            .unwrap();

        let connection = lines(&browser.join("journal/2026-12-10.jsonl"));
        assert_eq!(connection.len(), 2);
        assert_eq!(connection[0].project, None);
        assert_eq!(connection[0].ts.as_str(), "2026-12-10T23:59:59.000Z");
        let audit = lines(&browser.join("audit/demo/2026-12-10.jsonl"));
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].project.as_ref().unwrap().as_str(), "demo");
    }

    #[test]
    fn an_invalid_project_name_writes_nothing_and_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let journal = Journal::new(tmp.path().join("browser"));
        assert_eq!(
            journal.project("../escape", removed()),
            Err(AuditUnavailable)
        );
        assert_eq!(journal.ready("../escape"), Err(AuditUnavailable));
        assert!(!tmp.path().join("browser").exists());
    }

    #[test]
    fn a_connection_write_failure_leaves_the_caller_running() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        std::fs::write(&browser, "a file where the directory belongs").unwrap();
        Journal::new(browser).connection(Event::BridgeListening {
            mode: BindMode::Ipv6,
        });
    }

    #[test]
    fn ready_creates_the_directory_the_day_file_and_a_full_reservation() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        journal.ready("demo").unwrap();
        let dir = browser.join("audit/demo");
        let reserve = std::fs::metadata(dir.join(RESERVE_FILE)).unwrap();
        assert_eq!(reserve.len(), RESERVE_BYTES as u64);
        assert!(day_file(&dir, Utc::now()).is_file());

        std::fs::write(dir.join(RESERVE_FILE), "short").unwrap();
        journal.ready("demo").unwrap();
        assert_eq!(
            std::fs::metadata(dir.join(RESERVE_FILE)).unwrap().len(),
            RESERVE_BYTES as u64,
            "a cut reservation is written again"
        );
        let bytes = std::fs::read(dir.join(RESERVE_FILE)).unwrap();
        assert!(bytes.iter().all(|b| *b == 0));
    }

    #[test]
    fn a_file_where_the_audit_directory_belongs_makes_the_audit_unavailable() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        block_audit(&browser, "demo");
        assert_eq!(journal.ready("demo"), Err(AuditUnavailable));
        assert_eq!(journal.project("demo", removed()), Err(AuditUnavailable));
        journal.ready("other").unwrap();
    }

    #[test]
    fn a_reservation_that_cannot_be_written_makes_the_audit_unavailable() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        let dir = browser.join("audit/demo");
        std::fs::create_dir_all(dir.join(RESERVE_FILE)).unwrap();
        assert_eq!(journal.ready("demo"), Err(AuditUnavailable));
        journal.project("demo", removed()).unwrap();
    }

    #[test]
    fn a_failed_append_frees_the_reservation_and_retries_once() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        journal.ready("demo").unwrap();
        let dir = browser.join("audit/demo");
        let day = day_file(&dir, Utc::now());
        std::fs::remove_file(&day).unwrap();
        std::fs::create_dir(&day).unwrap();
        assert_eq!(journal.project("demo", removed()), Err(AuditUnavailable));
        assert!(
            !dir.join(RESERVE_FILE).exists(),
            "the reservation is freed for the retry"
        );
    }

    #[test]
    fn concurrent_checks_never_refuse_over_the_reservation() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = std::sync::Arc::new(Journal::new(browser.clone()));
        journal.ready("demo").unwrap();
        let reserve = browser.join("audit/demo").join(RESERVE_FILE);
        for _ in 0..20 {
            std::fs::write(&reserve, "short").unwrap();
            let checks: Vec<_> = (0..8)
                .map(|_| {
                    let journal = std::sync::Arc::clone(&journal);
                    std::thread::spawn(move || journal.ready("demo"))
                })
                .collect();
            for check in checks {
                assert_eq!(check.join().unwrap(), Ok(()));
            }
            assert_eq!(
                std::fs::metadata(&reserve).unwrap().len(),
                RESERVE_BYTES as u64
            );
        }
    }

    #[test]
    fn a_failed_write_leaves_no_partial_line() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("day.jsonl");
        let line = |n: u8| {
            encode(&Record {
                ts: Timestamp::new(format!("2026-12-10T00:00:0{n}.000Z")).unwrap(),
                project: Some(ProjectName::new("demo").unwrap()),
                event: removed(),
            })
        };
        let mut file = open_for_append(&path).unwrap();
        append_line(&path, &mut file, &line(1), write_all).unwrap();
        let half = |file: &mut File, bytes: &[u8]| {
            file.write_all(&bytes[..bytes.len() / 2])?;
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull))
        };
        assert!(append_line(&path, &mut file, &line(2), half).is_err());
        append_line(&path, &mut file, &line(3), write_all).unwrap();
        let records = lines(&path);
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].ts.as_str(), "2026-12-10T00:00:03.000Z");
    }

    #[cfg(unix)]
    #[test]
    fn files_and_directories_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        journal.ready("demo").unwrap();
        journal.project("demo", removed()).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&browser), 0o700);
        assert_eq!(mode(&browser.join("audit")), 0o700);
        assert_eq!(mode(&browser.join("audit/demo")), 0o700);
        for entry in std::fs::read_dir(browser.join("audit/demo")).unwrap() {
            assert_eq!(mode(&entry.unwrap().path()), 0o600);
        }
        std::fs::set_permissions(
            browser.join("audit/demo"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        journal.ready("demo").unwrap();
        assert_eq!(mode(&browser.join("audit/demo")), 0o700);
    }
}
