use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use speedwave_browser_journal::{encode, Event, ProjectName, Record, Timestamp};

const JOURNAL_DIR: &str = "journal";
const AUDIT_DIR: &str = "audit";

pub(super) struct Journal {
    browser_dir: PathBuf,
}

impl Journal {
    pub(super) fn new(browser_dir: PathBuf) -> Self {
        Self { browser_dir }
    }

    pub(super) fn connection(&self, event: Event) {
        self.append(None, event, Utc::now());
    }

    pub(super) fn project(&self, project: &str, event: Event) {
        match ProjectName::new(project) {
            Ok(name) => self.append(Some(name), event, Utc::now()),
            Err(_) => log::warn!("browser journal record skipped: the project name is invalid"),
        }
    }

    fn append(&self, project: Option<ProjectName>, event: Event, now: DateTime<Utc>) {
        let Ok(ts) = Timestamp::new(now.to_rfc3339_opts(SecondsFormat::Millis, true)) else {
            log::warn!("browser journal record skipped: the clock gave no valid timestamp");
            return;
        };
        let dir = match &project {
            None => self.browser_dir.join(JOURNAL_DIR),
            Some(name) => self.browser_dir.join(AUDIT_DIR).join(name.as_str()),
        };
        let file = dir.join(format!("{}.jsonl", now.format("%Y-%m-%d")));
        let line = encode(&Record { ts, project, event });
        if let Err(stage) = append_line(&self.browser_dir, &dir, &file, &line) {
            log::warn!("browser journal write failed at {stage}");
        }
    }
}

fn append_line(browser_dir: &Path, dir: &Path, file: &Path, line: &str) -> Result<(), String> {
    let owned_dirs: Vec<&Path> = dir
        .ancestors()
        .take_while(|d| d.starts_with(browser_dir))
        .collect();
    for owned in owned_dirs.into_iter().rev() {
        if !owned.is_dir() {
            speedwave_fs::ensure_owner_only_dir(owned)
                .map_err(|_| "creating the directory".to_string())?;
        }
    }
    let created = !file.exists();
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| format!("open ({:?})", e.kind()))?;
    if created {
        speedwave_fs::set_owner_only(file).map_err(|_| "restricting the file".to_string())?;
    }
    writeln!(handle, "{line}").map_err(|e| format!("write ({:?})", e.kind()))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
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

    #[test]
    fn connection_events_go_to_the_daily_journal_and_project_events_to_the_audit() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        let journal = Journal::new(browser.clone());
        let day = Utc.with_ymd_and_hms(2026, 12, 10, 23, 59, 59).unwrap();
        journal.append(
            None,
            Event::BridgeListening {
                mode: BindMode::Ipv6,
            },
            day,
        );
        journal.append(
            Some(ProjectName::new("demo").unwrap()),
            Event::TabRemoved {
                tab: TabRef::new("t1").unwrap(),
            },
            day,
        );
        journal.append(
            None,
            Event::BridgeListening {
                mode: BindMode::Ipv4Fallback,
            },
            day,
        );

        let connection = lines(&browser.join("journal/2026-12-10.jsonl"));
        assert_eq!(connection.len(), 2);
        assert_eq!(connection[0].project, None);
        assert_eq!(connection[0].ts.as_str(), "2026-12-10T23:59:59.000Z");
        let audit = lines(&browser.join("audit/demo/2026-12-10.jsonl"));
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].project.as_ref().unwrap().as_str(), "demo");
    }

    #[test]
    fn an_invalid_project_name_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let journal = Journal::new(tmp.path().join("browser"));
        journal.project(
            "../escape",
            Event::TabRemoved {
                tab: TabRef::new("t1").unwrap(),
            },
        );
        assert!(!tmp.path().join("browser").exists());
    }

    #[test]
    fn a_write_failure_leaves_the_caller_running() {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        std::fs::write(&browser, "a file where the directory belongs").unwrap();
        Journal::new(browser).connection(Event::BridgeListening {
            mode: BindMode::Ipv6,
        });
    }

    #[cfg(unix)]
    #[test]
    fn files_and_directories_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("browser");
        Journal::new(browser.clone()).project(
            "demo",
            Event::TabRemoved {
                tab: TabRef::new("t1").unwrap(),
            },
        );
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&browser), 0o700);
        assert_eq!(mode(&browser.join("audit")), 0o700);
        assert_eq!(mode(&browser.join("audit/demo")), 0o700);
        let file = std::fs::read_dir(browser.join("audit/demo"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(mode(&file), 0o600);
    }
}
