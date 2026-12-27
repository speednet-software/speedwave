use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use speedwave_browser_policy::OrganizationLimits;

use super::error::SettingsError;
use super::merge;
use crate::config::{
    ClaudeOverrides, IntegrationsConfig, ManagedTelemetryConfig, PiiPolicyUserConfig, SelectedIde,
    TelemetryConfig, UiPrefsConfig,
};
use crate::llm_egress::LlmEgress;

/// A project registered on this machine.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct RegisteredProject {
    /// Project name (validated for filesystem and container safety).
    pub name: String,
    /// Absolute project directory on the host.
    pub dir: String,
}

/// Settings of the machine: `~/.speedwave/settings.json`.
#[derive(Serialize, Deserialize, Default, Clone, Debug, JsonSchema)]
pub struct MachineSettings {
    /// All registered projects.
    #[serde(default)]
    pub projects: Vec<RegisteredProject>,
    /// Name of the project Desktop has open.
    pub active_project: Option<String>,
    /// IDE selected for the bridge.
    pub selected_ide: Option<SelectedIde>,
    /// UI preferences.
    pub ui: Option<UiPrefsConfig>,
    /// OTLP telemetry.
    pub telemetry: Option<TelemetryConfig>,
}

/// Settings of one project: `~/.speedwave/projects/<project>/settings.json`.
#[derive(Serialize, Deserialize, Default, Clone, Debug, JsonSchema)]
pub struct ProjectSettings {
    /// Claude container overrides.
    pub claude: Option<ClaudeOverrides>,
    /// Integration toggles.
    pub integrations: Option<IntegrationsConfig>,
    /// Per-plugin settings values keyed by slug.
    #[serde(default)]
    pub plugin_settings: Option<HashMap<String, serde_json::Value>>,
    /// PII policy selection (`None` = compiled-in default).
    #[serde(default)]
    pub policy: Option<PiiPolicyUserConfig>,
    /// Persistent effort pin, one of the Claude Code effort levels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_pin: Option<String>,
    /// Project-wide read-only mode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

/// What an edit changed on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    /// The file differs from before the edit.
    pub changed: bool,
}

/// Settings after the merge, with the fields the organization locks.
#[derive(Debug, Clone)]
pub struct Effective<T> {
    /// The merged settings.
    pub settings: T,
    /// The fields the organization sets.
    pub locks: Locks,
}

/// The fields of a settings file that the organization sets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Locks(BTreeSet<String>);

impl Locks {
    pub(super) fn new(paths: BTreeSet<String>) -> Self {
        Self(paths)
    }

    /// Whether the organization sets `field`, a dotted path such as `telemetry.endpoint`, or a
    /// field inside it or around it.
    pub fn is_locked(&self, field: &str) -> bool {
        merge::first_overlap(field, &self.0).is_some()
    }
}

/// Constraints of the organization that are not values of a settings field.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct Limits {
    /// Limits of the browser integration.
    pub browser: Option<OrganizationLimits>,
    /// Gateway for the Anthropic route.
    pub(crate) llm_egress: Option<LlmEgress>,
}

impl MachineSettings {
    /// Looks up a registered project by name.
    pub fn find_project(&self, name: &str) -> Option<&RegisteredProject> {
        self.projects.iter().find(|project| project.name == name)
    }

    /// Looks up a registered project by name, or fails when it is not registered.
    pub fn require_project(&self, name: &str) -> anyhow::Result<&RegisteredProject> {
        self.find_project(name)
            .ok_or_else(|| anyhow::anyhow!("project '{name}' not found in config"))
    }

    /// The registered project Desktop has open, if it is still registered.
    pub fn active_project_entry(&self) -> Option<&RegisteredProject> {
        self.active_project
            .as_deref()
            .and_then(|name| self.find_project(name))
    }
}

impl Limits {
    /// Whether the organization limits the LLM providers to Anthropic.
    pub fn restricts_llm_to_anthropic(&self) -> bool {
        self.llm_egress.is_some()
    }
}

impl Effective<MachineSettings> {
    /// The telemetry fields the organization sets.
    pub fn managed_telemetry(&self) -> Result<Option<ManagedTelemetryConfig>, SettingsError> {
        let invalid = |e: serde_json::Error| SettingsError::invalid(Path::new("telemetry"), e);
        let Some(telemetry) = &self.settings.telemetry else {
            return Ok(None);
        };
        let merged = serde_json::to_value(telemetry).map_err(invalid)?;
        let locked: serde_json::Map<String, serde_json::Value> = merged
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, value)| {
                !value.is_null() && self.locks.is_locked(&format!("telemetry.{key}"))
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if locked.is_empty() {
            Ok(None)
        } else {
            serde_json::from_value(serde_json::Value::Object(locked))
                .map(Some)
                .map_err(invalid)
        }
    }
}

impl Effective<ProjectSettings> {
    pub(crate) fn read_only_locked(&self) -> bool {
        self.locks.is_locked("read_only")
    }

    /// Whether the organization sets the list of PII policies.
    pub fn pii_policies_locked(&self) -> bool {
        self.locks.is_locked("policy.policies")
    }

    pub(crate) fn slack_message_footer_locked(&self) -> bool {
        self.locks.is_locked("integrations.slack_message_footer")
    }
}
