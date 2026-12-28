use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ServiceState {
    Running,
    Exited,
    Stopped,
    NotCreated,
}

/// A pending restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestartNeeded {
    reason: String,
}

/// One service of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceReport {
    pub(super) name: String,
    pub(super) state: ServiceState,
    pub(super) exit_code: Option<i64>,
    pub(super) started_at: Option<String>,
    pub(super) finished_at: Option<String>,
    pub(super) restart_needed: Option<RestartNeeded>,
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
