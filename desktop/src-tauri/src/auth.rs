use speedwave_secret_store::{secret_exists_in, SecretName};
use std::path::Path;

pub(crate) fn has_api_key_in(data_dir: &Path, project: &str) -> bool {
    SecretName::anthropic_api_key(project)
        .map(|name| secret_exists_in(data_dir, &name))
        .unwrap_or(false)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test module uses unwrap() only, never expect()"
)]
mod tests {
    use super::*;
    use speedwave_secret_store::SecretStore;

    #[test]
    fn a_stored_key_is_reported_for_its_own_project() {
        let data_dir = tempfile::tempdir().unwrap();
        let name = SecretName::anthropic_api_key("with-key").unwrap();
        SecretStore::open(data_dir.path())
            .unwrap()
            .write(&name, "sk-ant-test")
            .unwrap();

        assert!(has_api_key_in(data_dir.path(), "with-key"));
        assert!(!has_api_key_in(data_dir.path(), "without-key"));
        assert!(!has_api_key_in(data_dir.path(), "../escape"));
    }

    #[test]
    fn has_api_key_returns_false_when_missing() {
        let data_dir = tempfile::tempdir().unwrap();
        assert!(!has_api_key_in(data_dir.path(), "nonexistent-auth-test"));
    }
}
