mod auth;
mod interactive;
mod manifest;
mod plugin;
mod trust;

pub use auth::{check_signed_in, needs_login, probe_signed_in};
pub use interactive::Interactive;
pub use manifest::{
    HarnessAdapter, HarnessAuthProbe, HarnessCapabilities, HarnessCredentials, HarnessImage,
    HarnessInteractive, HarnessLogin, HarnessManifest, ModelAccess, WireFormat,
};
pub use plugin::{claude_code, claude_code_version, HarnessPlugin};
