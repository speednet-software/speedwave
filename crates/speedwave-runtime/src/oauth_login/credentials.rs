use std::path::Path;

use crate::consts::MAX_CREDENTIAL_BYTES;

/// Stores one secret field of a service in the secret store.
pub fn save_secret_credential(
    data_dir: &Path,
    project: &str,
    service: &str,
    field: &str,
    value: &str,
) -> Result<(), String> {
    if value.len() > MAX_CREDENTIAL_BYTES {
        return Err(format!("{field} exceeds {MAX_CREDENTIAL_BYTES} bytes"));
    }
    let name = speedwave_secret_store::SecretName::integration(project, service, field)
        .map_err(|e| e.to_string())?;
    speedwave_secret_store::SecretStore::open(data_dir)
        .and_then(|store| store.write(&name, value))
        .map_err(|e| e.to_string())
}

/// Writes one plain credential file with restricted permissions.
pub fn save_credential_file(svc_dir: &Path, file_name: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_CREDENTIAL_BYTES {
        return Err(format!("{file_name} exceeds {MAX_CREDENTIAL_BYTES} bytes"));
    }
    std::fs::create_dir_all(svc_dir).map_err(|e| e.to_string())?;
    let path = svc_dir.join(file_name);
    speedwave_fs::write_restricted_file(&path, value).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions use unwrap")]
mod tests {
    use super::*;

    #[test]
    fn save_credential_file_writes_mode_0o600() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("svc");
        save_credential_file(&dir, "token", "value").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("token")).unwrap(), "value");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("token"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn save_secret_credential_seals_the_value_and_leaves_no_plaintext() {
        let tmp = tempfile::tempdir().unwrap();
        let sentinel = "SENTINEL-997-oauth-flow";
        save_secret_credential(tmp.path(), "proj", "github", "token", sentinel).unwrap();

        let name =
            speedwave_secret_store::SecretName::integration("proj", "github", "token").unwrap();
        assert!(speedwave_secret_store::secret_exists_in(tmp.path(), &name));
        let store = speedwave_secret_store::SecretStore::open(tmp.path()).unwrap();
        assert_eq!(store.read(&name).unwrap().unwrap().as_str(), sentinel);
        assert!(
            crate::oauth_persist::test_support::files_containing(tmp.path(), sentinel).is_empty()
        );
        assert!(!tmp.path().join("tokens").exists());
    }

    #[test]
    fn save_secret_credential_rejects_oversized() {
        let tmp = tempfile::tempdir().unwrap();
        let big = "x".repeat(MAX_CREDENTIAL_BYTES + 1);
        let err = save_secret_credential(tmp.path(), "proj", "github", "token", &big).unwrap_err();
        assert!(err.contains("exceeds"));
        assert!(!tmp.path().join("secrets").exists());
    }

    #[test]
    fn save_secret_credential_rejects_an_invalid_field_name() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(save_secret_credential(tmp.path(), "proj", "github", "../x", "v").is_err());
    }

    #[test]
    fn save_credential_file_rejects_oversized() {
        let tmp = tempfile::tempdir().unwrap();
        let big = "x".repeat(MAX_CREDENTIAL_BYTES + 1);
        let err = save_credential_file(tmp.path(), "token", &big).unwrap_err();
        assert!(err.contains("token"));
        assert!(err.contains("exceeds"));
    }

    #[test]
    fn save_credential_file_errors_on_unwritable_path() {
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("blocker");
        std::fs::write(&blocker, "file").unwrap();
        let err = save_credential_file(&blocker.join("svc"), "token", "v");
        assert!(err.is_err());
    }
}
