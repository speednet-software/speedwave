use crate::types::check_project;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::oauth_login::{feature_statuses_in, SlackFeatureStatus};

#[tauri::command]
pub fn get_slack_features(project: String) -> Result<Vec<SlackFeatureStatus>, String> {
    check_project(&project)?;
    Ok(feature_statuses_in(consts::data_dir(), &project))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions use unwrap")]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn slack_feature_status_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/integration.ts");
        let body = ts
            .split("export interface SlackFeatureStatus {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .unwrap();
        let ts_fields: BTreeSet<&str> = body
            .lines()
            .filter_map(|line| line.trim().split(':').next())
            .map(|name| name.trim_end_matches('?'))
            .filter(|name| !name.is_empty() && !name.starts_with("/**") && !name.starts_with('*'))
            .collect();
        let status = SlackFeatureStatus {
            id: "x".to_string(),
            label: "X".to_string(),
            enabled: false,
        };
        let json = serde_json::to_value(&status).unwrap();
        let rust_fields: BTreeSet<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(ts_fields, rust_fields);
    }
}
