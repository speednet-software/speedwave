use std::io::Read;
use std::path::Path;
use std::time::Duration;

use crate::consts::CLAUDE_HOME_SUBDIR;
use crate::pinned_dir::PinnedDir;

const SESSION_ID_DIR: &str = ".speedwave-session-ids";
const MAX_INSTANCE_ID_LEN: usize = 64;
const MAX_ID_FILE_LEN: usize = 64;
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
    let dir = open_instance_dir(data_dir, project, instance_id)?;
    let content = read_capped(&dir, instance_id)?;
    let id = content.trim_end_matches('\n');
    is_session_id(id).then(|| id.to_string())
}

/// Removes the session id file of a finished instance; a missing file is not an error.
pub fn remove_current_session_id(data_dir: &Path, project: &str, instance_id: &str) {
    if let Some(dir) = open_instance_dir(data_dir, project, instance_id) {
        remove_file_quietly(&dir, instance_id);
    }
}

/// Removes session id files of every project that are older than seven days.
pub fn remove_stale_session_id_files(data_dir: &Path) {
    remove_session_id_files_older_than(data_dir, STALE_AFTER);
}

fn open_instance_dir(data_dir: &Path, project: &str, instance_id: &str) -> Option<PinnedDir> {
    is_safe_instance_id(instance_id)
        .then(|| open_session_dir(data_dir, project))
        .flatten()
}

fn open_session_dir(data_dir: &Path, project: &str) -> Option<PinnedDir> {
    speedwave_fs::validate_project_name(project).ok()?;
    PinnedDir::open_existing_beneath(
        &crate::claude_home::claude_home_dir(data_dir, project),
        &[SESSION_ID_DIR],
    )
    .inspect_err(|_| log::debug!("session id directory not opened"))
    .ok()
}

fn is_safe_instance_id(instance_id: &str) -> bool {
    (1..=MAX_INSTANCE_ID_LEN).contains(&instance_id.len())
        && instance_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn read_capped(dir: &PinnedDir, name: &str) -> Option<String> {
    let file = dir.open_regular_file(name).ok().flatten()?;
    let mut bytes = Vec::new();
    file.take(MAX_ID_FILE_LEN as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (text.len() <= MAX_ID_FILE_LEN).then_some(text)
}

fn remove_session_id_files_older_than(data_dir: &Path, max_age: Duration) {
    let Ok(projects) = std::fs::read_dir(data_dir.join(CLAUDE_HOME_SUBDIR)) else {
        return;
    };
    for project in projects.flatten() {
        let name = project.file_name().to_string_lossy().into_owned();
        if let Some(dir) = open_session_dir(data_dir, &name) {
            remove_stale_in(&dir, max_age);
        }
    }
}

fn remove_stale_in(dir: &PinnedDir, max_age: Duration) {
    let Ok(names) = dir.file_names() else {
        return;
    };
    for name in names {
        if is_stale_file(dir, &name, max_age) {
            remove_file_quietly(dir, &name);
        }
    }
}

fn is_stale_file(dir: &PinnedDir, name: &str, max_age: Duration) -> bool {
    dir.open_regular_file(name)
        .ok()
        .flatten()
        .and_then(|file| file.metadata().ok())
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age > max_age)
}

fn remove_file_quietly(dir: &PinnedDir, name: &str) {
    if dir.remove_file(name).is_err() {
        log::debug!("session id file not removed");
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
    fn a_file_longer_than_an_id_gives_no_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut content = ID.as_bytes().to_vec();
        content.extend(std::iter::repeat_n(b'\n', 1_000_000));
        write_instance_file(dir.path(), "proj", INSTANCE, &content);

        assert_eq!(read(dir.path()), None);
    }

    #[cfg(unix)]
    fn plant_session_dir_symlink(data_dir: &Path, project: &str, target: &Path) {
        let home = crate::claude_home::claude_home_dir(data_dir, project);
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(target, home.join(SESSION_ID_DIR)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_session_id_directory_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join(INSTANCE), ID).unwrap();
        plant_session_dir_symlink(dir.path(), "proj", &outside);

        assert_eq!(read(dir.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_session_id_directory_is_not_removed_from() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join(INSTANCE), ID).unwrap();
        plant_session_dir_symlink(dir.path(), "proj", &outside);

        remove_current_session_id(dir.path(), "proj", INSTANCE);

        assert!(outside.join(INSTANCE).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn the_stale_sweep_does_not_follow_a_symlinked_session_id_directory() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("config.json"), "{}").unwrap();
        age(
            &outside.join("config.json"),
            STALE_AFTER + Duration::from_secs(60),
        );
        plant_session_dir_symlink(dir.path(), "proj", &outside);

        remove_stale_session_id_files(dir.path());

        assert!(outside.join("config.json").is_file());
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
