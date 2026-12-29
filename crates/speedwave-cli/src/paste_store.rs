use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use speedwave_fs::open_regular_file_no_follow;
use speedwave_runtime::api::pastes::{container_paste_path, open_pastes_dir, UPLOAD_PART_SUFFIX};
use speedwave_runtime::api::pinned_dir::PinnedDir;

use crate::paste_filter::{DropStore, Imported};

const TEMP_SUFFIX: &str = ".tmp";
const MAX_NAME_CHARS: usize = 120;
const FALLBACK_NAME: &str = "file";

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
}

impl DropStore for PastesStore {
    fn holds_file(&self, path: &Path) -> bool {
        path.is_absolute() && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
    }

    fn import(&mut self, source: &Path) -> Option<Imported> {
        let seq = self.seq;
        self.seq += 1;
        copy_into_pastes(&self.project_dir, seq, source).ok()
    }
}

fn copy_into_pastes(project_dir: &Path, seq: u64, source: &Path) -> Result<Imported, String> {
    let dir = open_pastes_dir(project_dir)?;
    let name = drop_name(unix_millis(), seq, &file_name_of(source));
    let temp = format!("{name}{TEMP_SUFFIX}");
    write_copy(&dir, source, &temp, &name).map(|bytes| Imported {
        container_path: container_paste_path(&name),
        bytes,
    })
}

fn write_copy(dir: &PinnedDir, source: &Path, temp: &str, name: &str) -> Result<u64, String> {
    let mut reader: File = open_regular_file_no_follow(source).map_err(|e| e.to_string())?;
    let mut file = dir.create_new_file(temp)?;
    let copied = std::io::copy(&mut reader, &mut file)
        .map_err(|e| e.to_string())
        .and_then(|bytes| dir.persist(file, temp, name).map(|()| bytes));
    if copied.is_err() {
        let _ = dir.remove_file(temp);
    }
    copied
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

fn drop_name(millis: u128, seq: u64, original: &str) -> String {
    format!("{millis}-{seq}-{}", clean_name(original))
}

fn clean_name(original: &str) -> String {
    let replaced: String = original
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut kept = replaced[replaced.len().saturating_sub(MAX_NAME_CHARS)..].to_string();
    if kept.is_empty() {
        kept.push_str(FALLBACK_NAME);
    }
    if kept.ends_with(UPLOAD_PART_SUFFIX) {
        kept.push('_');
    }
    kept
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

    #[cfg(unix)]
    fn pasted_names(project: &Path) -> Vec<String> {
        let mut names: Vec<String> = project
            .join(DATA_DIR)
            .join(PASTES_DIR)
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_is_copied_into_the_pastes_directory_under_its_container_path() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let source = tmp.path().join("My File.txt");
        std::fs::write(&source, "hello").unwrap();
        let mut store = PastesStore::new(project.clone());

        let imported = store.import(&source).unwrap();

        let name = imported
            .container_path
            .strip_prefix("/workspace/.speedwave/pastes/")
            .unwrap();
        assert!(name.ends_with("-My_File.txt"));
        let copied = project.join(DATA_DIR).join(PASTES_DIR).join(name);
        assert_eq!(std::fs::read_to_string(copied).unwrap(), "hello");
        assert_eq!(imported.bytes, 5);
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

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_a_file_to_copy_and_is_not_followed_by_a_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("secret.txt");
        std::fs::write(&target, "secret").unwrap();
        let link = tmp.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut store = PastesStore::new(tmp.path().to_path_buf());

        assert!(!store.holds_file(&link));
        assert!(store.import(&link).is_none());
        assert_eq!(pasted_names(tmp.path()), vec![".gitignore".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_neither_a_file_to_copy_nor_a_reason_to_block() {
        let tmp = tempfile::tempdir().unwrap();
        let fifo = tmp.path().join("pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let mut store = PastesStore::new(tmp.path().to_path_buf());

        assert!(!store.holds_file(&fifo));
        assert!(store.import(&fifo).is_none());
    }

    #[test]
    fn a_name_keeps_letters_digits_dot_dash_and_underscore_only() {
        assert_eq!(
            drop_name(5, 2, "Zrzut ekranu (1).png"),
            "5-2-Zrzut_ekranu__1_.png"
        );
        assert_eq!(drop_name(5, 2, "a/b\\c.txt"), "5-2-a_b_c.txt");
    }

    #[test]
    fn a_name_never_equals_the_clipboard_file_or_ends_with_the_upload_suffix() {
        assert_ne!(drop_name(1, 0, "clip.png"), "clip.png");
        assert!(drop_name(1, 0, "x.part").ends_with("x.part_"));
        assert!(!drop_name(1, 0, ".part").ends_with(".part"));
    }

    #[test]
    fn an_empty_name_gets_a_fallback_and_a_long_one_keeps_its_extension() {
        assert_eq!(drop_name(1, 0, ""), "1-0-file");
        let long = format!("{}.png", "a".repeat(400));

        let name = drop_name(1, 0, &long);

        assert!(name.ends_with("a.png"));
        assert_eq!(name.len(), "1-0-".len() + MAX_NAME_CHARS);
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
