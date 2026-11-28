use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rand::TryRng;
use speedwave_crypto::Key;
use zeroize::Zeroizing;

use super::error::{io_failure, operation_failure, SecretStoreError};

const KEY_LEN: usize = 32;
const STALE_TEMP_AGE: Duration = Duration::from_secs(3600);

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Where the install key lives.
pub trait KeySource: Send + Sync {
    /// Returns the key, or `None` when none was created yet; a malformed key is an error.
    fn load(&self) -> Result<Option<Key>, SecretStoreError>;

    /// Creates a fresh key; when another creator wins the race, returns the winner's key.
    fn create(&self) -> Result<Key, SecretStoreError>;
}

/// Key stored as 64 hex characters in an owner-only file.
pub struct FileKeySource {
    path: PathBuf,
}

impl FileKeySource {
    /// Key source backed by the file at `path`.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn temp_path(&self) -> PathBuf {
        let file_name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.path.with_file_name(format!(
            ".{file_name}.tmp.{}.{sequence}",
            std::process::id()
        ))
    }

    fn remove_stale_temp_keys(&self, min_age: Duration) {
        let (Some(parent), Some(file_name)) = (
            self.path.parent(),
            self.path.file_name().and_then(|name| name.to_str()),
        ) else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(parent) else {
            return;
        };
        let now = std::time::SystemTime::now();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_stale = name
                .to_str()
                .is_some_and(|name| is_temp_key(name, file_name))
                && entry.metadata().is_ok_and(|meta| {
                    meta.is_file()
                        && meta
                            .modified()
                            .ok()
                            .and_then(|modified| now.duration_since(modified).ok())
                            .is_some_and(|age| age >= min_age)
                });
            if is_stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

fn is_temp_key(name: &str, key_file_name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix('.')
        .and_then(|rest| rest.strip_prefix(key_file_name))
        .and_then(|rest| rest.strip_prefix(".tmp."))
    else {
        return false;
    };
    match rest.split_once('.') {
        Some((pid, sequence)) => is_number(pid) && is_number(sequence),
        None => false,
    }
}

fn is_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn create_key_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

impl KeySource for FileKeySource {
    fn load(&self) -> Result<Option<Key>, SecretStoreError> {
        let content = match std::fs::read(&self.path) {
            Ok(content) => Zeroizing::new(content),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_failure("read key file", &e)),
        };
        let text = std::str::from_utf8(&content).map_err(|_| SecretStoreError::KeyUnreadable)?;
        let key = Key::from_hex(text).map_err(|_| SecretStoreError::KeyUnreadable)?;
        self.remove_stale_temp_keys(STALE_TEMP_AGE);
        Ok(Some(key))
    }

    fn create(&self) -> Result<Key, SecretStoreError> {
        let parent = self.path.parent();
        if let Some(parent) = parent {
            create_key_dir(parent).map_err(|e| io_failure("create key directory", &e))?;
        }
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        rand::rngs::SysRng
            .try_fill_bytes(&mut *bytes)
            .map_err(|_| operation_failure("read OS entropy"))?;

        let temp = self.temp_path();
        let published =
            write_temp_key(&temp, &bytes).map(|()| std::fs::hard_link(&temp, &self.path));
        let _ = std::fs::remove_file(&temp);
        match published? {
            Ok(()) => {
                if let Some(parent) = parent {
                    crate::fs_perms::fsync_parent_dir(parent);
                }
                Ok(Key::from_bytes(*bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.load()?.ok_or(SecretStoreError::KeyUnreadable)
            }
            Err(e) => Err(io_failure("publish key file", &e)),
        }
    }
}

fn write_temp_key(temp: &Path, bytes: &[u8; KEY_LEN]) -> Result<(), SecretStoreError> {
    let _ = std::fs::remove_file(temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(temp)
        .map_err(|e| io_failure("create key file", &e))?;
    crate::fs_perms::set_owner_only(temp).map_err(|_| operation_failure("restrict key file"))?;
    let hex = Zeroizing::new(crate::bundle::bytes_to_hex(bytes));
    file.write_all(hex.as_bytes())
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(|e| io_failure("write key file", &e))?;
    crate::fs_perms::fsync_file_durable(&file).map_err(|e| io_failure("sync key file", &e))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    fn source(dir: &Path) -> FileKeySource {
        FileKeySource::new(dir.join("secret-store.key"))
    }

    #[test]
    fn load_returns_none_when_the_file_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(source(tmp.path()).load().unwrap().is_none());
    }

    #[test]
    fn create_writes_64_lowercase_hex_chars_and_load_returns_the_same_key() {
        let tmp = tempfile::tempdir().unwrap();
        let src = source(tmp.path());
        let created = src.create().unwrap();

        let content = std::fs::read_to_string(tmp.path().join("secret-store.key")).unwrap();
        assert_eq!(content.len(), 64);
        assert!(content
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(src.load().unwrap().unwrap().id(), created.id());
        assert_eq!(Key::from_hex(&content).unwrap().id(), created.id());
    }

    #[test]
    fn create_makes_a_missing_parent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let src = FileKeySource::new(tmp.path().join("nested").join("secret-store.key"));
        src.create().unwrap();
        assert!(src.load().unwrap().is_some());
    }

    #[test]
    fn create_never_replaces_an_existing_key() {
        let tmp = tempfile::tempdir().unwrap();
        let src = source(tmp.path());
        let first = src.create().unwrap();
        let before = std::fs::read(tmp.path().join("secret-store.key")).unwrap();

        let second = src.create().unwrap();

        assert_eq!(second.id(), first.id());
        assert_eq!(
            std::fs::read(tmp.path().join("secret-store.key")).unwrap(),
            before
        );
    }

    #[test]
    fn two_sources_create_different_keys_in_different_dirs() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        assert_ne!(
            source(a.path()).create().unwrap().id(),
            source(b.path()).create().unwrap().id()
        );
    }

    #[test]
    fn load_rejects_a_malformed_key_without_echoing_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret-store.key");
        let bogus = "SENTINEL-997-key-material";
        for content in [bogus.as_bytes(), b"", &[0xffu8, 0xfe][..]] {
            std::fs::write(&path, content).unwrap();
            let err = source(tmp.path()).load().err().unwrap();
            assert!(matches!(err, SecretStoreError::KeyUnreadable));
            assert!(!format!("{err} {err:?}").contains(bogus));
            assert_eq!(std::fs::read(&path).unwrap(), content);
        }
    }

    #[test]
    fn load_accepts_a_trailing_newline() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret-store.key");
        std::fs::write(&path, format!("{}\n", "ab".repeat(32))).unwrap();
        assert_eq!(
            source(tmp.path()).load().unwrap().unwrap().id(),
            Key::from_bytes([0xab; 32]).id()
        );
    }

    #[test]
    fn create_on_a_malformed_existing_file_fails_and_leaves_it_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret-store.key");
        std::fs::write(&path, "not a key").unwrap();

        let err = source(tmp.path()).create().err().unwrap();

        assert!(matches!(err, SecretStoreError::KeyUnreadable));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a key");
    }

    #[test]
    fn load_reports_an_io_error_for_an_unreadable_path() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("secret-store.key")).unwrap();
        let err = source(tmp.path()).load().err().unwrap();
        assert!(matches!(err, SecretStoreError::Io(_)));
    }

    #[test]
    fn create_leaves_no_temp_file_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let src = source(tmp.path());
        src.create().unwrap();
        src.create().unwrap();

        let names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["secret-store.key".to_owned()]);
    }

    #[test]
    fn a_stale_temp_file_does_not_block_writing_the_temp_key() {
        let tmp = tempfile::tempdir().unwrap();
        let temp = tmp.path().join(".secret-store.key.tmp.1.0");
        std::fs::write(&temp, "stale").unwrap();

        write_temp_key(&temp, &[0x11; KEY_LEN]).unwrap();

        assert_eq!(std::fs::read_to_string(&temp).unwrap(), "11".repeat(32));
    }

    #[test]
    fn create_keeps_a_complete_existing_key_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret-store.key");
        let existing = "cd".repeat(32);
        std::fs::write(&path, &existing).unwrap();

        let key = source(tmp.path()).create().unwrap();

        assert_eq!(key.id(), Key::from_bytes([0xcd; 32]).id());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), existing);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn concurrent_creates_agree_on_one_key() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret-store.key");
        let ids: Vec<String> = (0..8)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || FileKeySource::new(path).create().unwrap().id())
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert!(ids.windows(2).all(|pair| pair[0] == pair[1]));
        assert_eq!(source(tmp.path()).load().unwrap().unwrap().id(), ids[0]);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn created_key_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        source(tmp.path()).create().unwrap();
        let mode = std::fs::metadata(tmp.path().join("secret-store.key"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_created_parent_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("a").join("b");
        FileKeySource::new(nested.join("secret-store.key"))
            .create()
            .unwrap();
        for dir in [tmp.path().join("a"), nested] {
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{dir:?}");
        }
    }

    #[test]
    fn load_removes_old_temp_keys_and_keeps_fresh_and_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let src = source(tmp.path());
        src.create().unwrap();
        let old = tmp.path().join(".secret-store.key.tmp.1.0");
        let fresh = tmp.path().join(".secret-store.key.tmp.2.0");
        let unrelated = tmp.path().join(".other.key.tmp.1.0");
        for path in [&old, &fresh, &unrelated] {
            std::fs::write(path, "x").unwrap();
        }
        let two_hours_ago = std::time::SystemTime::now() - Duration::from_secs(7200);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(two_hours_ago)
            .unwrap();

        src.load().unwrap().unwrap();

        assert!(!old.exists());
        assert!(fresh.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn temp_key_names_are_matched_strictly() {
        assert!(is_temp_key(
            ".secret-store.key.tmp.4242.17",
            "secret-store.key"
        ));
        for name in [
            "secret-store.key",
            ".secret-store.key.tmp.1",
            ".secret-store.key.tmp.x.0",
            ".secret-store.key.tmp.1.",
            "secret-store.key.tmp.1.0",
            ".secret-store.key.tmp.1.0.bak",
        ] {
            assert!(!is_temp_key(name, "secret-store.key"), "{name:?}");
        }
    }
}
