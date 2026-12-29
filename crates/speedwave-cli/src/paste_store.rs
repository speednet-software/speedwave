use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use speedwave_runtime::api::pastes::{container_paste_path, open_pastes_dir};
use speedwave_runtime::api::pinned_dir::PinnedDir;

use crate::paste_filter::{drop_name, DropStore, Imported};

const TEMP_SUFFIX: &str = ".tmp";

pub(crate) struct PastesStore {
    project_dir: PathBuf,
    seq: u64,
}

impl PastesStore {
    pub(crate) fn new(project_dir: PathBuf) -> Self {
        Self {
            project_dir,
            seq: 0,
        }
    }

    fn copy(&mut self, source: &Path) -> Result<Imported, String> {
        let dir = open_pastes_dir(&self.project_dir)?;
        let name = drop_name(unix_millis(), self.seq, &file_name_of(source));
        self.seq += 1;
        let temp = format!("{name}{TEMP_SUFFIX}");
        let written = write_copy(&dir, source, &temp, &name);
        if written.is_err() {
            let _ = dir.remove_file(&temp);
        }
        written.map(|bytes| Imported {
            container_path: container_paste_path(&name),
            bytes,
        })
    }
}

fn write_copy(dir: &PinnedDir, source: &Path, temp: &str, name: &str) -> Result<u64, String> {
    let mut reader = File::open(source).map_err(|e| e.to_string())?;
    let mut file = dir.create_new_file(temp)?;
    let bytes = std::io::copy(&mut reader, &mut file).map_err(|e| e.to_string())?;
    dir.persist(file, temp, name)?;
    Ok(bytes)
}

impl DropStore for PastesStore {
    fn holds_file(&self, path: &Path) -> bool {
        path.is_absolute() && path.is_file()
    }

    fn import(&mut self, source: &Path) -> Option<Imported> {
        self.copy(source).ok()
    }
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis())
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::paste_filter::{Dialect, InputFilter};
    use speedwave_runtime::api::consts::DATA_DIR;
    use speedwave_runtime::api::pastes::PASTES_DIR;

    const SENTINEL: &str = "SENTINEL-997-paste";

    fn paste_of(path: &Path) -> Vec<u8> {
        let quote = if cfg!(windows) { '"' } else { '\'' };
        format!("\x1b[200~{quote}{}{quote} \x1b[201~", path.display()).into_bytes()
    }

    #[test]
    fn a_dropped_file_is_copied_into_the_pastes_directory_and_replaced_by_its_container_path() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let source = tmp.path().join("My File.txt");
        std::fs::write(&source, "hello").unwrap();
        let mut filter = InputFilter::new(Dialect::NATIVE);
        let mut store = PastesStore::new(project.clone());

        let fed = filter.feed(&paste_of(&source), &mut store);

        let text = String::from_utf8(fed.output).unwrap();
        let container_path = text
            .strip_prefix("\x1b[200~")
            .and_then(|rest| rest.strip_suffix(" \x1b[201~"))
            .unwrap();
        let name = container_path
            .strip_prefix("/workspace/.speedwave/pastes/")
            .unwrap();
        assert!(name.ends_with("-My_File.txt"));
        let copied = project.join(DATA_DIR).join(PASTES_DIR).join(name);
        assert_eq!(std::fs::read_to_string(copied).unwrap(), "hello");
        assert_eq!(fed.events.len(), 1);
        assert_eq!(fed.events[0].line(), "pasted files copied: count=1 bytes=5");
    }

    #[test]
    fn a_directory_or_a_missing_path_is_not_a_file_to_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PastesStore::new(tmp.path().to_path_buf());

        assert!(!store.holds_file(tmp.path()));
        assert!(!store.holds_file(&tmp.path().join("missing")));
        assert!(!store.holds_file(Path::new("relative.txt")));
    }

    #[test]
    fn two_copies_of_one_file_get_different_names() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("a.txt");
        std::fs::write(&source, "x").unwrap();
        let mut store = PastesStore::new(tmp.path().to_path_buf());

        let first = store.import(&source).unwrap();
        let second = store.import(&source).unwrap();

        assert_ne!(first.container_path, second.container_path);
    }

    #[test]
    fn the_log_lines_of_a_copy_carry_no_name_path_or_content() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join(SENTINEL);
        std::fs::create_dir(&project).unwrap();
        let source = tmp.path().join(format!("{SENTINEL}.txt"));
        std::fs::write(&source, SENTINEL).unwrap();
        let mut filter = InputFilter::new(Dialect::NATIVE);
        let mut copied = PastesStore::new(project);
        let mut failing = PastesStore::new(source.clone());

        let ok = filter.feed(&paste_of(&source), &mut copied);
        let failed = filter.feed(&paste_of(&source), &mut failing);

        let lines: Vec<String> = ok
            .events
            .iter()
            .chain(&failed.events)
            .map(|event| event.line())
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("pasted files copied"));
        assert_eq!(lines[1], "pasted file copy failed");
        assert!(lines.iter().all(|line| !line.contains("SENTINEL-997")));
    }
}
