use std::path::Path;

use speedwave_secret_store::{SecretName, SecretStore};

use crate::config::IntegrationConfig;
use crate::consts::{self, find_mcp_service};
use crate::plugin;
use crate::secret_store::builtin_secret_fields;
use crate::settings::{self, SettingsError};

/// Deletes the stored credentials of a built-in service of a project.
pub fn disconnect_service(project: &str, service: &str) -> Result<(), String> {
    disconnect_service_in(consts::data_dir(), project, service)
}

/// Turns a disconnected built-in service off unless every one of its credentials is optional.
pub fn disable_disconnected_service(project: &str, service: &str) -> Result<(), SettingsError> {
    let all_optional = find_mcp_service(service)
        .map(|d| !d.auth_fields.is_empty() && d.auth_fields.iter().all(|f| f.optional))
        .unwrap_or(false);
    if all_optional {
        return Ok(());
    }
    settings::update(project, |stored| {
        stored
            .integrations
            .get_or_insert_with(Default::default)
            .set_service(
                service,
                IntegrationConfig {
                    enabled: Some(false),
                    ..Default::default()
                },
            );
    })
    .map(|_| ())
}

/// Deletes the stored credentials of an installed plugin and returns the plugin service id.
pub fn disconnect_plugin(project: &str, plugin_id: &str) -> Result<String, String> {
    let entries = plugin::list_for_ui();
    let entry = entries.iter().find(|e| {
        e.slug == plugin_id
            || e.manifest
                .as_ref()
                .is_some_and(|m| m.service_id.as_deref() == Some(plugin_id))
    });
    let manifest = entry.and_then(|e| e.manifest.as_ref());
    let service_id = manifest
        .and_then(|m| m.service_id.as_deref())
        .unwrap_or(plugin_id);
    let field_keys = manifest.map(|m| m.auth_fields.iter().map(|f| f.key.clone()).collect());
    disconnect_plugin_in(consts::data_dir(), project, service_id, field_keys)?;
    Ok(service_id.to_string())
}

fn disconnect_service_in(data_dir: &Path, project: &str, service: &str) -> Result<(), String> {
    let svc = find_mcp_service(service).ok_or_else(|| format!("unknown service: {service}"))?;
    let has_oauth_state = svc.oauth_state_fields.is_some();
    remove_service_secrets_in(data_dir, project, service, has_oauth_state)?;
    remove_credential_files(
        &plugin::token_dir_in(data_dir, project, service),
        svc.credential_files,
    )?;
    let oauth_path = plugin::oauth_state_file_in(data_dir, project, service);
    if has_oauth_state && oauth_path.exists() {
        std::fs::remove_file(&oauth_path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn remove_credential_files(svc_dir: &Path, files: &[&str]) -> Result<(), String> {
    for &file in files {
        let path = svc_dir.join(file);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn remove_service_secrets_in(
    data_dir: &Path,
    project: &str,
    service: &str,
    has_oauth_state: bool,
) -> Result<(), String> {
    let mut names = Vec::new();
    for field in builtin_secret_fields(service) {
        names.push(SecretName::integration(project, service, field));
    }
    if has_oauth_state {
        names.push(SecretName::oauth_client_secret(project, service));
    }
    if names.is_empty() {
        return Ok(());
    }
    let store = SecretStore::open(data_dir).map_err(|e| e.to_string())?;
    for name in names {
        let name = name.map_err(|e| e.to_string())?;
        store.delete(&name).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn disconnect_plugin_in(
    data_dir: &Path,
    project: &str,
    service_id: &str,
    field_keys: Option<Vec<String>>,
) -> Result<(), String> {
    let svc_dir = plugin::token_dir_in(data_dir, project, service_id);
    if svc_dir.exists() {
        let keys: Vec<String> = match field_keys {
            Some(keys) => keys,
            None => std::fs::read_dir(&svc_dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect(),
        };
        for key in &keys {
            remove_credential_file_guarded(&svc_dir, key)?;
        }
    }
    plugin::remove_plugin_oauth_data_in(data_dir, project, service_id)
}

/// Deletes one credential file of a service, refusing a symlink; a missing file is fine.
pub fn remove_credential_file_guarded(svc_dir: &Path, key: &str) -> Result<(), String> {
    let path = svc_dir.join(key);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "refusing to delete '{}': credential entry is a symlink (defence-in-depth, credentials are written via fs::write, never as symlinks)",
            path.display()
        )),
        Ok(_) => std::fs::remove_file(&path).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("could not stat credential entry '{key}': {e}")),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions use unwrap")]
mod tests {
    use super::*;
    use speedwave_secret_store::secret_exists_in;

    const SENTINEL: &str = "SENTINEL-997-disconnect";

    fn plant_secret(data_dir: &Path, project: &str, service: &str, field: &str, value: &str) {
        let name = SecretName::integration(project, service, field).unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(&name, value)
            .unwrap();
    }

    fn secret_present(data_dir: &Path, project: &str, service: &str, field: &str) -> bool {
        secret_exists_in(
            data_dir,
            &SecretName::integration(project, service, field).unwrap(),
        )
    }

    fn plant_secret_without_install_key(
        data_dir: &Path,
        project: &str,
        service: &str,
        field: &str,
    ) {
        plant_secret(data_dir, project, service, field, SENTINEL);
        std::fs::remove_file(data_dir.join("secret-store.key")).unwrap();
    }

    #[test]
    fn disconnecting_slack_removes_the_features_file_with_the_access_token() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "slack");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("features.json"), "{}").unwrap();
        plant_secret(data_dir, "proj", "slack", "access_token", SENTINEL);
        plant_secret(data_dir, "proj", "slack", "refresh_token", SENTINEL);
        let client = SecretName::oauth_client_secret("proj", "slack").unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(&client, SENTINEL)
            .unwrap();
        let state = plugin::oauth_state_file_in(data_dir, "proj", "slack");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, "{}").unwrap();
        plant_secret(data_dir, "proj", "sharepoint", "access_token", "other");

        disconnect_service_in(data_dir, "proj", "slack").unwrap();

        assert!(!svc_dir.join("features.json").exists());
        assert!(!state.exists());
        assert!(!secret_present(data_dir, "proj", "slack", "access_token"));
        assert!(!secret_present(data_dir, "proj", "slack", "refresh_token"));
        assert!(!secret_exists_in(data_dir, &client));
        assert!(
            secret_present(data_dir, "proj", "sharepoint", "access_token"),
            "another service keeps its secrets"
        );
    }

    #[test]
    fn disconnecting_is_idempotent_and_needs_no_store_when_nothing_is_stored() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        for _ in 0..2 {
            disconnect_service_in(data_dir, "proj", "github").unwrap();
        }
        assert!(!data_dir.join("secrets").exists());
    }

    #[test]
    fn disconnecting_with_a_missing_install_key_reports_the_error_and_keeps_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        plant_secret_without_install_key(data_dir, "proj", "github", "token");
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "github");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("token"), "legacy").unwrap();

        let err = disconnect_service_in(data_dir, "proj", "github").unwrap_err();

        assert!(!err.contains(SENTINEL));
        assert!(secret_present(data_dir, "proj", "github", "token"));
        assert!(svc_dir.join("token").exists());
    }

    #[test]
    fn disconnecting_an_unknown_service_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let err = disconnect_service_in(tmp.path(), "proj", "nope").unwrap_err();
        assert_eq!(err, "unknown service: nope");
    }

    #[test]
    fn disconnecting_a_plugin_removes_the_named_files_secrets_state_and_seed() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let svc_dir = plugin::token_dir_in(data_dir, "proj", "svc");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("host_url"), "https://x.test").unwrap();
        std::fs::write(svc_dir.join("kept"), "x").unwrap();
        for field in ["access_token", "refresh_token"] {
            plant_secret(data_dir, "proj", "svc", field, SENTINEL);
        }
        plant_secret(data_dir, "proj", "other", "access_token", "other");
        let state = plugin::oauth_state_file_in(data_dir, "proj", "svc");
        let seed = plugin::oauth_seed_file_in(data_dir, "proj", "svc");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, "{}").unwrap();
        std::fs::write(&seed, "{}").unwrap();

        disconnect_plugin_in(data_dir, "proj", "svc", Some(vec!["host_url".to_string()])).unwrap();

        assert!(!svc_dir.join("host_url").exists());
        assert!(svc_dir.join("kept").exists());
        assert!(!secret_present(data_dir, "proj", "svc", "access_token"));
        assert!(!secret_present(data_dir, "proj", "svc", "refresh_token"));
        assert!(secret_present(data_dir, "proj", "other", "access_token"));
        assert!(!state.exists());
        assert!(!seed.exists());
        disconnect_plugin_in(data_dir, "proj", "svc", None).unwrap();
    }

    #[test]
    fn disconnecting_a_plugin_without_a_manifest_removes_every_file_of_its_token_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let svc_dir = plugin::token_dir_in(tmp.path(), "proj", "svc");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join("a"), "1").unwrap();
        std::fs::write(svc_dir.join("b"), "2").unwrap();

        disconnect_plugin_in(tmp.path(), "proj", "svc", None).unwrap();

        assert!(!svc_dir.join("a").exists());
        assert!(!svc_dir.join("b").exists());
    }

    #[test]
    fn disconnecting_a_plugin_with_a_missing_install_key_reports_the_error() {
        let tmp = tempfile::tempdir().unwrap();
        plant_secret_without_install_key(tmp.path(), "proj", "svc", "api_key");

        let err = disconnect_plugin_in(tmp.path(), "proj", "svc", None).unwrap_err();

        assert!(!err.contains(SENTINEL));
        assert!(secret_present(tmp.path(), "proj", "svc", "api_key"));
    }

    #[test]
    fn remove_credential_file_guarded_deletes_within_dir() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("api_key");
        std::fs::write(&f, "secret").unwrap();
        assert!(remove_credential_file_guarded(dir.path(), "api_key").is_ok());
        assert!(!f.exists(), "file inside the token dir must be deleted");
    }

    #[test]
    fn remove_credential_file_guarded_idempotent_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            remove_credential_file_guarded(dir.path(), "never_existed").is_ok(),
            "deleting a missing file must be an idempotent success"
        );
    }

    #[cfg(unix)]
    #[test]
    fn remove_credential_file_guarded_refuses_symlink_escape() {
        let svc = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, "must NOT be deleted").unwrap();
        std::os::unix::fs::symlink(&victim, svc.path().join("evil")).unwrap();

        let err = remove_credential_file_guarded(svc.path(), "evil").unwrap_err();
        assert!(err.contains("symlink"), "got: {err}");
        assert!(
            victim.exists(),
            "a file outside the token dir must never be deleted via a symlink"
        );
    }

    #[cfg(unix)]
    #[test]
    fn remove_credential_file_guarded_refuses_intra_dir_symlink() {
        let svc = tempfile::tempdir().unwrap();
        let target = svc.path().join("real");
        std::fs::write(&target, "real credential").unwrap();
        std::os::unix::fs::symlink(&target, svc.path().join("alias")).unwrap();

        let err = remove_credential_file_guarded(svc.path(), "alias").unwrap_err();
        assert!(err.contains("symlink"), "got: {err}");
        assert!(
            target.exists(),
            "an intra-dir symlink target must NOT be unlinked when deleting the alias"
        );
    }

    #[cfg(unix)]
    #[test]
    fn remove_credential_file_guarded_refuses_dangling_symlink() {
        let svc = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/no/such/thing", svc.path().join("ghost")).unwrap();

        let err = remove_credential_file_guarded(svc.path(), "ghost").unwrap_err();
        assert!(err.contains("symlink"), "got: {err}");
    }
}
