//! Per-session services layered on the state-tree types (ADR-042). [`queue`] provides
//! `QueuedMessageService`, a one-slot queued message store per session (ADR-045).

pub(crate) mod cli_lock;
pub(crate) mod instance;
pub(crate) mod queue;

pub use cli_lock::{any_cli_session_active, CliSessionGuard};
pub use instance::{
    instance_env_argv, kill_by_instance_command, new_instance_id, reap_instance, reap_unconfirmed,
    SESSION_INSTANCE_ENV,
};
pub use queue::QueuedMessageService;
