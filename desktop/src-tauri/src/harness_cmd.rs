use serde::Serialize;
use speedwave_runtime::api::harness::{self, HarnessCapabilities};

#[derive(Serialize, Debug, Clone)]
pub(crate) struct HarnessInfo {
    name: String,
    capabilities: HarnessCapabilities,
}

#[tauri::command]
pub(crate) fn get_harness_info() -> HarnessInfo {
    let manifest = harness::claude_code().manifest();
    HarnessInfo {
        name: manifest.name.clone(),
        capabilities: manifest.capabilities.clone(),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    #[test]
    fn the_front_gets_the_display_name_and_the_capabilities_of_the_manifest() {
        let info = serde_json::to_value(get_harness_info()).unwrap();

        assert_eq!(info["name"], harness::claude_code().manifest().name);
        assert_eq!(info["capabilities"]["plan_limits"], true);
        assert_eq!(info["capabilities"]["control_channel"], true);
    }

    #[test]
    fn harness_capabilities_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/harness.ts");
        let info = serde_json::to_value(get_harness_info()).unwrap();

        let capabilities = crate::ts_mirror::rust_fields(&info["capabilities"]);

        assert_eq!(
            capabilities,
            crate::ts_mirror::ts_interface_fields(ts, "HarnessCapabilities")
        );
        assert_eq!(
            crate::ts_mirror::rust_fields(&info),
            crate::ts_mirror::ts_interface_fields(ts, "HarnessInfo")
        );
    }
}
