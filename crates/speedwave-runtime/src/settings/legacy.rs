use std::path::Path;

use super::error::SettingsError;
use super::types::{MachineSettings, ProjectSettings, RegisteredProject};
use crate::config::SpeedwaveUserConfig;

const LEGACY_FILE: &str = "config.json";

pub(super) fn read(data_dir: &Path) -> Result<Option<SpeedwaveUserConfig>, SettingsError> {
    let path = data_dir.join(LEGACY_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| SettingsError::corrupt(&path, &e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SettingsError::io(&path, e)),
    }
}

pub(super) fn split(
    legacy: &SpeedwaveUserConfig,
) -> (MachineSettings, Vec<(String, ProjectSettings)>) {
    let machine = MachineSettings {
        projects: legacy
            .projects
            .iter()
            .map(|entry| RegisteredProject {
                name: entry.name.clone(),
                dir: entry.dir.clone(),
            })
            .collect(),
        active_project: legacy.active_project.clone(),
        selected_ide: legacy.selected_ide.clone(),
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
                    integrations: entry.integrations.clone(),
                    plugin_settings: entry.plugin_settings.clone(),
                    policy: entry.policy.clone(),
                    effort_pin: entry.effort_pin.clone(),
                    read_only: entry.read_only,
                },
            )
        })
        .collect();
    (machine, projects)
}
