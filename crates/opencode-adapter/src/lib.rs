//! OpenCode adapter: the OpenCode facts shared by the image build, the core and the adapter process.

mod server_env;
mod session_id;
mod system_config;

pub use server_env::{server_environment, GLOBAL_CONFIG_DIR_NAME};
pub use session_id::{check_session_id, SessionIdError};
pub use system_config::{system_config, PROVIDER_PREFIX, SYSTEM_CONFIG_PATH};
