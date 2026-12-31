use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

use super::error::SettingsError;
use super::types::{MachineSettings, ProjectSettings, RegisteredProject};
use crate::config::{
    ClaudeOverrides, IntegrationsConfig, PiiPolicyUserConfig, SelectedIde, TelemetryConfig,
    UiPrefsConfig,
};

/// The legacy config file name.
pub const LEGACY_CONFIG_FILE: &str = "config.json";

#[derive(Deserialize, Default)]
pub(super) struct LegacyConfig {
    #[serde(default)]
    projects: Vec<LegacyProject>,
    active_project: Option<String>,
    selected_ide: Option<SelectedIde>,
    ui: Option<UiPrefsConfig>,
    telemetry: Option<TelemetryConfig>,
}

#[derive(Deserialize)]
struct LegacyProject {
    name: String,
    dir: String,
    claude: Option<ClaudeOverrides>,
    integrations: Option<IntegrationsConfig>,
    #[serde(default)]
    plugin_settings: Option<HashMap<String, serde_json::Value>>,
    #[serde(default)]
    policy: Option<PiiPolicyUserConfig>,
    #[serde(default)]
    effort_pin: Option<String>,
    #[serde(default)]
    read_only: bool,
}

pub(super) fn read(data_dir: &Path) -> Result<Option<LegacyConfig>, SettingsError> {
    let path = data_dir.join(LEGACY_CONFIG_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| SettingsError::corrupt(&path, &e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SettingsError::io(&path, e)),
    }
}

pub(super) fn split(legacy: &LegacyConfig) -> (MachineSettings, Vec<(String, ProjectSettings)>) {
    let default_project = legacy
        .active_project
        .clone()
        .filter(|name| legacy.projects.iter().any(|entry| &entry.name == name));
    let machine = MachineSettings {
        projects: legacy
            .projects
            .iter()
            .map(|entry| RegisteredProject {
                name: entry.name.clone(),
                dir: entry.dir.clone(),
            })
            .collect(),
        default_project: default_project.clone(),
        ui: legacy.ui.clone(),
        telemetry: legacy.telemetry.clone(),
    };
    let projects = legacy
        .projects
        .iter()
        .map(|entry| {
            (
                entry.name.clone(),
                ProjectSettings {
                    claude: entry.claude.clone(),
                    llm: None,
                    integrations: entry.integrations.clone(),
                    plugin_settings: entry.plugin_settings.clone(),
                    policy: entry.policy.clone(),
                    effort_pin: entry.effort_pin.clone(),
                    read_only: entry.read_only,
                    selected_ide: legacy
                        .selected_ide
                        .clone()
                        .filter(|_| default_project.as_deref() == Some(entry.name.as_str())),
                },
            )
        })
        .collect();
    (machine, projects)
}
