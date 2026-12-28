use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use speedwave_browser_policy::OrganizationLimits;

use super::error::SettingsError;
use super::merge;
use crate::config::{
    ClaudeOverrides, IntegrationsConfig, ManagedTelemetryConfig, NotificationPrefs,
    NotificationPrefsConfig, PiiPolicyUserConfig, SelectedIde, TelemetryConfig, UiPrefsConfig,
};
use crate::feature_flags::Feature;
use crate::llm_egress::LlmEgress;
use crate::transcript_prompts::{
    validated as validated_transcript_prompts, TranscriptPrompt, TranscriptPromptsError,
};

/// A project registered on this machine.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct RegisteredProject {
    /// Project name.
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

impl MachineSettings {
    /// Finds a registered project.
    pub fn find_project(&self, name: &str) -> Option<&RegisteredProject> {
        self.projects.iter().find(|project| project.name == name)
    }

    /// Finds a registered project or fails.
    pub fn require_project(&self, name: &str) -> anyhow::Result<&RegisteredProject> {
        self.find_project(name)
            .ok_or_else(|| anyhow::anyhow!("project '{name}' is not registered"))
    }

    /// Whether the feature is on.
    pub fn feature_enabled(&self, feature: Feature) -> bool {
        self.ui
            .as_ref()
            .and_then(|u| u.features.as_ref())
            .is_some_and(|f| f.enabled(feature))
    }

    /// Sets the feature flag.
    pub fn set_feature_enabled(&mut self, feature: Feature, enabled: bool) {
        self.ui
            .get_or_insert_with(Default::default)
            .features
            .get_or_insert_with(Default::default)
            .set(feature, enabled);
    }

    /// Every feature with its state.
    pub fn feature_flags(&self) -> BTreeMap<&'static str, bool> {
        Feature::ALL
            .into_iter()
            .map(|f| (f.key(), self.feature_enabled(f)))
            .collect()
    }

    /// The notification switches.
    pub fn notification_prefs(&self) -> NotificationPrefs {
        self.ui
            .as_ref()
            .and_then(|u| u.notifications.as_ref())
            .map(NotificationPrefs::from)
            .unwrap_or_else(|| NotificationPrefs::from(&NotificationPrefsConfig::default()))
    }

    /// Sets the notification switches.
    pub fn set_notification_prefs(&mut self, prefs: NotificationPrefs) {
        self.ui.get_or_insert_with(Default::default).notifications = Some(prefs.into());
    }

    /// Whether keep-awake is on.
    pub fn keep_awake_enabled(&self) -> bool {
        self.ui.as_ref().and_then(|u| u.keep_awake).unwrap_or(true)
    }

    /// Sets keep-awake.
    pub fn set_keep_awake(&mut self, enabled: bool) {
        self.ui.get_or_insert_with(Default::default).keep_awake = Some(enabled);
    }

    /// The transcript prompts.
    pub fn transcript_prompts(&self) -> Vec<TranscriptPrompt> {
        self.ui
            .as_ref()
            .and_then(|u| u.transcript_prompts.clone())
            .unwrap_or_default()
    }

    /// Sets the transcript prompts.
    pub fn set_transcript_prompts(
        &mut self,
        prompts: Vec<TranscriptPrompt>,
    ) -> Result<(), TranscriptPromptsError> {
        let prompts = validated_transcript_prompts(prompts)?;
        self.ui
            .get_or_insert_with(Default::default)
            .transcript_prompts = Some(prompts);
        Ok(())
    }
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
    /// PII policy selection.
    #[serde(default)]
    pub policy: Option<PiiPolicyUserConfig>,
    /// Persistent effort pin, one of the Claude Code effort levels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_pin: Option<String>,
    /// Project-wide read-only mode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

/// The result of an edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    /// Whether the file changed.
    pub changed: bool,
}

/// Merged settings with their locks.
#[derive(Debug, Clone)]
pub struct Effective<T> {
    /// The merged settings.
    pub settings: T,
    /// The locks.
    pub locks: Locks,
}

/// The locked fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Locks(BTreeSet<String>);

impl Locks {
    pub(super) fn new(paths: BTreeSet<String>) -> Self {
        Self(paths)
    }

    /// Whether `field` is locked.
    pub fn is_locked(&self, field: &str) -> bool {
        merge::first_overlap(field, &self.0).is_some()
    }
}

/// Constraints of the organization that are not values of a settings field.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Limits of the browser integration.
    pub browser: Option<OrganizationLimits>,
    #[schemars(description = "Gateway for the Anthropic route.")]
    pub(crate) llm_egress: Option<LlmEgress>,
}

impl Limits {
    pub(crate) fn restricts_llm_to_anthropic(&self) -> bool {
        self.llm_egress.is_some()
    }
}

impl Effective<MachineSettings> {
    pub(super) fn managed_telemetry(
        &self,
    ) -> Result<Option<ManagedTelemetryConfig>, SettingsError> {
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

/// The telemetry layers of the machine.
#[derive(Debug, Clone, Default)]
pub struct TelemetryLayers {
    user: Option<TelemetryConfig>,
    managed: Option<ManagedTelemetryConfig>,
}

impl TelemetryLayers {
    pub(crate) fn new(
        user: Option<TelemetryConfig>,
        managed: Option<ManagedTelemetryConfig>,
    ) -> Self {
        Self { user, managed }
    }

    /// The user's telemetry.
    pub fn user(&self) -> Option<&TelemetryConfig> {
        self.user.as_ref()
    }

    /// The organization's telemetry.
    pub fn managed(&self) -> Option<&ManagedTelemetryConfig> {
        self.managed.as_ref()
    }
}

impl Effective<ProjectSettings> {
    pub(crate) fn read_only_locked(&self) -> bool {
        self.locks.is_locked("read_only")
    }

    /// Whether the PII policies are locked.
    pub fn pii_policies_locked(&self) -> bool {
        self.locks.is_locked("policy.policies")
    }

    pub(crate) fn slack_message_footer_locked(&self) -> bool {
        self.locks.is_locked("integrations.slack_message_footer")
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    fn registered(name: &str, dir: &str) -> RegisteredProject {
        RegisteredProject {
            name: name.to_string(),
            dir: dir.to_string(),
        }
    }

    fn machine_with_projects() -> MachineSettings {
        MachineSettings {
            projects: vec![
                registered("alpha", "/tmp/alpha"),
                registered("beta", "/tmp/beta"),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn a_registered_project_is_found_by_name() {
        let machine = machine_with_projects();
        assert_eq!(machine.find_project("alpha").unwrap().dir, "/tmp/alpha");
    }

    #[test]
    fn an_unregistered_or_empty_name_finds_nothing() {
        let machine = machine_with_projects();
        assert!(machine.find_project("missing").is_none());
        assert!(machine.find_project("").is_none());
    }

    #[test]
    fn requiring_a_registered_project_returns_it() {
        let machine = machine_with_projects();
        assert_eq!(machine.require_project("beta").unwrap().dir, "/tmp/beta");
    }

    #[test]
    fn requiring_an_unregistered_project_fails_with_its_name() {
        let machine = machine_with_projects();
        let error = machine.require_project("missing").unwrap_err().to_string();
        assert_eq!(error, "project 'missing' is not registered");
    }
}
