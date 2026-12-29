use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ServiceState {
    Running,
    Exited,
    Stopped,
    NotCreated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ServiceMemory {
    pub(super) used: u64,
    pub(super) limit: u64,
}

/// A pending restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartNeeded {
    reason: String,
}

/// One service of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceReport {
    pub(super) name: String,
    pub(super) state: ServiceState,
    pub(super) exit_code: Option<i64>,
    pub(super) started_at: Option<String>,
    pub(super) finished_at: Option<String>,
    pub(super) restart_needed: Option<RestartNeeded>,
    pub(super) memory: Option<ServiceMemory>,
}

/// One project stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackProject {
    /// Project name.
    pub name: String,
    /// Whether the config lists it.
    pub in_config: bool,
    /// Session instance ids, if read.
    pub instances: Option<BTreeSet<String>>,
    /// Its services.
    pub services: Vec<ServiceReport>,
}

/// Memory of the VM, in bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VmMemory {
    /// Memory the VM is configured with.
    pub allocated: Option<u64>,
    /// Memory in use inside the VM.
    pub used: Option<u64>,
    /// Memory the VM process holds on the host.
    pub host_resident: Option<u64>,
    /// Why the container or VM memory could not be read.
    pub read_error: Option<String>,
}

/// Every project stack and the VM memory read with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackSnapshot {
    /// The project stacks.
    pub projects: Vec<StackProject>,
    /// The VM memory.
    pub memory: VmMemory,
}

impl ServiceReport {
    /// The same report with its memory unknown.
    pub fn without_memory(self) -> Self {
        Self {
            memory: None,
            ..self
        }
    }
}

impl StackProject {
    pub(super) fn claude_runs(&self) -> bool {
        self.services
            .iter()
            .any(|service| runs_as_claude(&service.name, service.state))
    }
}

pub(super) fn runs_as_claude(service: &str, state: ServiceState) -> bool {
    service == crate::consts::CLAUDE_COMPOSE_SERVICE && state == ServiceState::Running
}
