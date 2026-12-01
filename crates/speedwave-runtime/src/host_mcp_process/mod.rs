//! Shared SSOT infrastructure for host-side Node MCP worker process
//! managers (spawn, port handshake, stdio drain, `lock.json`).

pub(crate) mod drain;
pub(crate) mod env_policy;
pub(crate) mod job_object;
pub(crate) mod lock;
pub(crate) mod probe;
pub(crate) mod process;
pub(crate) mod stale;

pub(crate) use drain::drain_and_read_port;
pub use probe::is_pid_alive;
pub use process::{HostMcpProcess, WorkerSpec};
pub(crate) use process::{LivenessProbe, SpawnContext};
pub(crate) use stale::{is_node_process, kill_process};

/// Timeout shared by every drain reader when waiting for the worker's
/// initial `{"port": N}` handshake line.
pub(crate) const PORT_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
