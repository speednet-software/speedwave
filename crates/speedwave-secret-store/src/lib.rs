//! Encrypted per-secret file store: one AES-SIV sealed file per secret under `<data_dir>/secrets`.

mod error;
mod format;
mod key_source;
mod layout;
mod name;
mod recovery;
mod state;
mod store;

const STALE_TEMP_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

pub use error::SecretStoreError;
pub use name::SecretName;
pub use recovery::{
    discard_secrets_without_key, encrypted_integrations, undiscardable_count, EncryptedIntegration,
};
pub use state::{secret_store_state, SecretStoreState};
pub use store::{
    permission_targets, remove_project_secrets, secret_exists_in, unreadable_integration_messages,
    PermissionTargets, ProjectSecrets, SecretStore,
};
