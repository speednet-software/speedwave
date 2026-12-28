#[cfg(test)]
use crate::config::{ProjectUserEntry, SpeedwaveUserConfig};

#[cfg(test)]
pub(super) fn config_with(names: &[&str], read_only: bool) -> SpeedwaveUserConfig {
    SpeedwaveUserConfig {
        projects: names
            .iter()
            .map(|name| ProjectUserEntry {
                name: name.to_string(),
                dir: "/tmp/stacks-test-project".to_string(),
                claude: None,
                integrations: None,
                plugin_settings: None,
                policy: None,
                effort_pin: None,
                read_only,
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test support")]
pub(super) fn write_compose(data_dir: &std::path::Path, project: &str, services: &[&str]) {
    let dir = data_dir.join("compose").join(project);
    std::fs::create_dir_all(&dir).unwrap();
    let body: String = services
        .iter()
        .map(|s| format!("  {s}:\n    image: x\n"))
        .collect();
    std::fs::write(dir.join("compose.yml"), format!("services:\n{body}")).unwrap();
}

pub(crate) fn ps_row_json(
    id: &str,
    project: &str,
    service: &str,
    stopped: &str,
    status: &str,
    created: &str,
) -> String {
    serde_json::json!({
        "id": id,
        "name": format!("speedwave_{project}_{service}"),
        "project": project,
        "service": service,
        "stopped": stopped,
        "status": status,
        "created": created,
    })
    .to_string()
}
