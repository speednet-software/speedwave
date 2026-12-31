//! OpenCode adapter: runs `opencode serve` and translates its HTTP API into the Speedwave harness protocol.

mod client;
mod events;
mod history;
mod llm_file;
mod messages;
mod permission;
mod server;
mod server_config;
mod server_env;
mod session;
mod session_id;
mod sse;
mod stream;
mod system_config;
mod tools;
mod turn;

pub use llm_file::LLM_FILE_ENV;
pub use server_env::{server_environment, GLOBAL_CONFIG_DIR_NAME};
pub use session::{run, Config, DEFAULT_LOG_FILTER};
pub use session_id::{check_session_id, SessionIdError};
pub use stream::Reconnect;
pub use system_config::{system_config, PROVIDER_PREFIX, SYSTEM_CONFIG_PATH};
