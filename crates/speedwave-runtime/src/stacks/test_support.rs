#[cfg(test)]
use crate::settings::MachineSettings;

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test support")]
pub(super) fn config_with(data_dir: &std::path::Path, names: &[&str]) -> MachineSettings {
    for name in names {
        crate::settings::register_project_in(data_dir, name, "/tmp/stacks-test-project").unwrap();
    }
    crate::settings::load_machine_in(data_dir).unwrap().settings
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
