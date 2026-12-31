mod auth;
mod claude_code_history;
mod claude_code_rules;
mod interactive;
mod manifest;
mod plugin;
mod trust;

pub use auth::{check_signed_in, needs_login, probe_signed_in};
pub use claude_code_history::{
    claude_code_conversation, claude_code_sessions_dir, summarize_transcript_head, TranscriptHead,
    TranscriptTail,
};
pub use interactive::Interactive;
pub use manifest::{HarnessCapabilities, HarnessManifest};
pub use plugin::{claude_code, claude_code_version, HarnessPlugin};
pub(crate) use plugin::{
    registered_descriptions, registered_plugin, registered_plugins, subscription_owner,
};

#[cfg(test)]
pub(crate) use plugin::test_support;
