use std::fs::DirEntry;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::consts::CLAUDE_HOME_SUBDIR;

const SESSION_ID_DIR: &str = ".speedwave-session-ids";
const MAX_INSTANCE_ID_LEN: usize = 64;
const STALE_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// True when `id` is a lowercase hyphenated UUID, the only form of a Claude Code session id.
pub fn is_session_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == id)
}

/// Reads the session id the container recorded for an instance; `None` unless it is a valid id.
pub fn read_current_session_id(
    data_dir: &Path,
    project: &str,
    instance_id: &str,
) -> Option<String> {
    let path = instance_file(data_dir, project, instance_id)?;
    let content = speedwave_fs::read_regular_file_no_follow(&path)
        .ok()
        .flatten()?;
    let id = content.trim_end_matches('\n');
    is_session_id(id).then(|| id.to_string())
}

/// Removes the session id file of a finished instance; a missing file is not an error.
pub fn remove_current_session_id(data_dir: &Path, project: &str, instance_id: &str) {
    if let Some(path) = instance_file(data_dir, project, instance_id) {
        remove_file_quietly(&path);
    }
}

/// Removes session id files of every project that are older than seven days.
pub fn remove_stale_session_id_files(data_dir: &Path) {
    remove_session_id_files_older_than(data_dir, STALE_AFTER);
}

fn instance_file(data_dir: &Path, project: &str, instance_id: &str) -> Option<PathBuf> {
    let safe =
        speedwave_fs::validate_project_name(project).is_ok() && is_safe_instance_id(instance_id);
    safe.then(|| {
        crate::claude_home::claude_home_dir(data_dir, project)
            .join(SESSION_ID_DIR)
            .join(instance_id)
    })
}

fn is_safe_instance_id(instance_id: &str) -> bool {
    (1..=MAX_INSTANCE_ID_LEN).contains(&instance_id.len())
        && instance_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn remove_session_id_files_older_than(data_dir: &Path, max_age: Duration) {
    let Ok(projects) = std::fs::read_dir(data_dir.join(CLAUDE_HOME_SUBDIR)) else {
        return;
    };
    for project in projects.flatten() {
        remove_stale_in(&project.path().join(SESSION_ID_DIR), max_age);
    }
}

fn remove_stale_in(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if is_stale_file(&entry, max_age) {
            remove_file_quietly(&entry.path());
        }
    }
}

fn is_stale_file(entry: &DirEntry, max_age: Duration) -> bool {
    entry
        .metadata()
        .ok()
        .filter(|meta| meta.is_file())
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age > max_age)
}

fn remove_file_quietly(path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::debug!("session id file not removed: {:?}", e.kind());
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;

    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    const INSTANCE: &str = "0b9e3c1a-7f64-4d2e-9a51-3c8d2f6e1b70";

    fn write_instance_file(data_dir: &Path, project: &str, instance: &str, content: &[u8]) {
        let dir = crate::claude_home::claude_home_dir(data_dir, project).join(SESSION_ID_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(instance), content).unwrap();
    }

    fn read(data_dir: &Path) -> Option<String> {
        read_current_session_id(data_dir, "proj", INSTANCE)
    }

    fn age(path: &Path, by: Duration) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - by)
            .unwrap();
    }

    #[test]
    fn a_lowercase_hyphenated_uuid_is_a_session_id() {
        assert!(is_session_id(ID));
        assert!(is_session_id("abcdef01-2345-6789-abcd-ef0123456789"));
    }

    #[test]
    fn anything_else_is_not_a_session_id() {
        for candidate in [
            "",
            "550E8400-E29B-41D4-A716-446655440000",
            "550e8400e29b41d4a716446655440000",
            "{550e8400-e29b-41d4-a716-446655440000}",
            "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
            "550e8400-e29b-41d4-a716-446655440000\n",
            " 550e8400-e29b-41d4-a716-446655440000",
            "../../../etc/passwd",
            "550e8400-e29b-41d4-a716-44665544000g",
            "550e8400-e29b-41d4-a716-4466554400",
            "\u{1b}]52;c;aGk=\u{7}",
        ] {
            assert!(!is_session_id(candidate), "{candidate:?}");
        }
    }

    #[test]
    fn a_recorded_session_id_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        write_instance_file(dir.path(), "proj", INSTANCE, format!("{ID}\n").as_bytes());

        assert_eq!(read(dir.path()), Some(ID.to_string()));
    }

    #[test]
    fn a_missing_file_gives_no_session_id() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(read(dir.path()), None);
    }

    #[test]
    fn an_empty_or_non_uuid_file_gives_no_session_id() {
        let dir = tempfile::tempdir().unwrap();
        for content in [
            &b""[..],
            b"\n",
            b"not-a-uuid\n",
            b"550e8400-e29b-41d4-a716-446655440000 extra\n",
            b"550e8400-e29b-41d4-a716-446655440000\nsecond line\n",
            &[0xff, 0xfe, 0x00],
        ] {
            write_instance_file(dir.path(), "proj", INSTANCE, content);

            assert_eq!(read(dir.path()), None, "{content:?}");
        }
    }

    #[test]
    fn a_terminal_control_sequence_in_the_file_gives_no_session_id() {
        let dir = tempfile::tempdir().unwrap();
        write_instance_file(
            dir.path(),
            "proj",
            INSTANCE,
            b"\x1b]0;owned\x07\x1b[2J550e8400-e29b-41d4-a716-446655440000\n",
        );

        assert_eq!(read(dir.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_place_of_the_file_gives_no_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, format!("{ID}\n")).unwrap();
        let session_dir =
            crate::claude_home::claude_home_dir(dir.path(), "proj").join(SESSION_ID_DIR);
        std::fs::create_dir_all(&session_dir).unwrap();
        std::os::unix::fs::symlink(&target, session_dir.join(INSTANCE)).unwrap();

        assert_eq!(read(dir.path()), None);
    }

    #[test]
    fn an_unsafe_instance_id_or_project_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        write_instance_file(dir.path(), "proj", INSTANCE, ID.as_bytes());
        std::fs::write(dir.path().join("secret"), ID).unwrap();

        for instance in ["", "../../../secret", "a/b", "a\\b", "a.b", &"x".repeat(65)] {
            assert_eq!(read_current_session_id(dir.path(), "proj", instance), None);
        }
        assert_eq!(read_current_session_id(dir.path(), "../..", INSTANCE), None);
        assert_eq!(read_current_session_id(dir.path(), "", INSTANCE), None);
    }

    #[test]
    fn removing_the_current_session_id_deletes_only_that_instance_file() {
        let dir = tempfile::tempdir().unwrap();
        let other = "other-instance";
        write_instance_file(dir.path(), "proj", INSTANCE, ID.as_bytes());
        write_instance_file(dir.path(), "proj", other, ID.as_bytes());

        remove_current_session_id(dir.path(), "proj", INSTANCE);
        remove_current_session_id(dir.path(), "proj", INSTANCE);

        assert_eq!(read(dir.path()), None);
        assert_eq!(
            read_current_session_id(dir.path(), "proj", other),
            Some(ID.to_string())
        );
    }

    #[test]
    fn stale_files_are_removed_in_every_project_and_fresh_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        for project in ["one", "two"] {
            write_instance_file(dir.path(), project, "old", ID.as_bytes());
            write_instance_file(dir.path(), project, "fresh", ID.as_bytes());
            let session_dir =
                crate::claude_home::claude_home_dir(dir.path(), project).join(SESSION_ID_DIR);
            age(
                &session_dir.join("old"),
                STALE_AFTER + Duration::from_secs(60),
            );
            age(
                &session_dir.join("fresh"),
                STALE_AFTER - Duration::from_secs(3600),
            );
        }

        remove_stale_session_id_files(dir.path());

        for project in ["one", "two"] {
            assert_eq!(read_current_session_id(dir.path(), project, "old"), None);
            assert_eq!(
                read_current_session_id(dir.path(), project, "fresh"),
                Some(ID.to_string())
            );
        }
    }

    #[test]
    fn the_stale_sweep_without_any_claude_home_does_nothing() {
        let dir = tempfile::tempdir().unwrap();

        remove_stale_session_id_files(dir.path());

        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}
