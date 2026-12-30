use std::path::Path;

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "session_id_files",
    run: migrate,
};

fn migrate(data_dir: &Path, _messages: &mut Vec<String>) -> Result<(), String> {
    speedwave_runtime::api::session::remove_stale_session_id_files(data_dir);
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";

    fn write_aged(data_dir: &Path, name: &str, age: Duration) -> std::path::PathBuf {
        let dir = data_dir.join("claude-home/acme/.speedwave-session-ids");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, ID).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
        path
    }

    #[test]
    fn a_file_older_than_a_week_is_removed_and_a_fresh_one_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let old = write_aged(tmp.path(), "old", Duration::from_secs(8 * 24 * 3600));
        let fresh = write_aged(tmp.path(), "fresh", Duration::from_secs(3600));

        let mut messages = Vec::new();
        migrate(tmp.path(), &mut messages).unwrap();

        assert!(!old.exists());
        assert!(fresh.is_file());
        assert!(messages.is_empty());
    }

    #[test]
    fn a_data_dir_without_claude_homes_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();

        migrate(tmp.path(), &mut Vec::new()).unwrap();

        assert!(std::fs::read_dir(tmp.path()).unwrap().next().is_none());
    }
}
