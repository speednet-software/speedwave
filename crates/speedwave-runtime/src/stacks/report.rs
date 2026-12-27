use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ServiceState {
    Running,
    Exited,
    Stopped,
    NotCreated,
}

/// Why a service runs on settings older than the current ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestartNeeded {
    pub(crate) reason: String,
}

/// State of one service of a project, as the report shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceReport {
    pub(crate) name: String,
    pub(crate) state: ServiceState,
    pub(crate) exit_code: Option<i64>,
    pub(crate) started_at: Option<String>,
    pub(crate) finished_at: Option<String>,
    pub(crate) restart_needed: Option<RestartNeeded>,
}

/// One project's stack in the VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackProject {
    /// Project name.
    pub name: String,
    /// Whether the user config still lists the project.
    pub in_config: bool,
    /// Instance ids of the Claude Code processes in the running `claude` container.
    pub instances: Option<BTreeSet<String>>,
    /// Services of the project, expected ones first.
    pub services: Vec<ServiceReport>,
}

impl StackProject {
    pub(crate) fn claude_runs(&self) -> bool {
        self.services.iter().any(|service| {
            service.name == crate::consts::CLAUDE_COMPOSE_SERVICE
                && service.state == ServiceState::Running
        })
    }
}
