//! Encrypted per-secret file store: one AES-SIV sealed file per secret under `<data_dir>/secrets`.

mod error;
mod format;
mod key_source;
mod layout;
mod name;
mod permissions;
mod recovery;
mod state;
mod store;

pub use error::SecretStoreError;
pub use name::SecretName;
pub use permissions::{
    check_store_permissions, ensure_store_permissions, PermissionReport, PermissionViolation,
};
pub use recovery::{
    discard_secrets_without_key, encrypted_integrations, undiscardable_count, EncryptedIntegration,
};
pub use state::{secret_store_state, SecretStoreState};
pub use store::{
    remove_project_secrets, secret_exists_in, unreadable_integration_messages, ProjectSecrets,
    SecretStore,
};
