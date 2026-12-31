mod auth;
mod claude_code_history;
mod claude_code_rules;
mod interactive;
mod manifest;
mod plugin;
mod trust;

pub(crate) use auth::check_signed_in_on;
pub use auth::{check_signed_in, needs_login, probe_signed_in};
pub use claude_code_history::{
    claude_code_conversation, claude_code_sessions_dir, summarize_transcript_head, TranscriptHead,
    TranscriptTail,
};
pub use interactive::Interactive;
pub use manifest::{HarnessCapabilities, HarnessManifest};
pub(crate) use plugin::{
    cannot_start_sessions, registered_descriptions, registered_plugin, registered_plugins,
    subscription_owner,
};
pub use plugin::{claude_code, claude_code_version, HarnessPlugin};

#[cfg(test)]
pub(crate) use plugin::test_support;
