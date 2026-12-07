use crate::config::{
    ManagedAccessConfig, ManagedPiiPolicyConfig, ManagedSlackConfig, ManagedTelemetryConfig,
};
use std::path::{Path, PathBuf};

/// Root policy object read from the system-level managed-config file. Rejects
/// unknown keys so an admin typo fails closed instead of silently dropping.
#[derive(serde::Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct ManagedConfig {
    /// MDM-forced OTLP telemetry policy (absent = user fully self-service).
    pub telemetry: Option<ManagedTelemetryConfig>,
    /// MDM-forced PII policy ids (absent = user fully self-service).
    pub pii_policy: Option<ManagedPiiPolicyConfig>,
    /// MDM-forced access policy.
    pub access: Option<ManagedAccessConfig>,
    /// MDM-forced Slack settings.
    pub slack: Option<ManagedSlackConfig>,
}

fn managed_config_path() -> anyhow::Result<Option<PathBuf>> {
    let vendor = crate::consts::MANAGED_CONFIG_VENDOR_DIR;
    let file = crate::consts::MANAGED_CONFIG_FILE;
    #[cfg(target_os = "macos")]
    {
        Ok(Some(
            PathBuf::from("/Library/Application Support")
                .join(vendor)
                .join(file),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        Ok(Some(program_data_dir()?.join(vendor).join(file)))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (vendor, file);
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "Win32 FFI boundary: SHGetKnownFolderPath, SAFETY documented inline"
)]
fn program_data_dir() -> anyhow::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Globalization::lstrlenW;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};

    // SAFETY: FOLDERID_ProgramData is a valid known-folder id; on S_OK `raw` points
    unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut raw);
        if hr < 0 || raw.is_null() {
            return Err(anyhow::anyhow!(
                "SHGetKnownFolderPath(ProgramData) failed: 0x{hr:08x}"
            ));
        }
        let len = lstrlenW(raw as *const u16) as usize;
        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw as *const _);
        Ok(PathBuf::from(path))
    }
}

/// Loads the MDM policy from the system path; `Ok(None)` if absent, `Err` if the
/// path cannot be resolved or the file is malformed (fail-closed).
pub fn load_managed_config() -> anyhow::Result<Option<ManagedConfig>> {
    match managed_config_path()? {
        Some(p) => load_managed_config_from(&p),
        None => Ok(None),
    }
}

pub(crate) fn load_managed_config_from(path: &Path) -> anyhow::Result<Option<ManagedConfig>> {
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("reading managed config {}: {e}", path.display()))?;
    let cfg: ManagedConfig = serde_json::from_str(&content)
        .map_err(|e| anyhow::anyhow!("managed config {} is invalid: {e}", path.display()))?;
    if cfg.access.as_ref().is_some_and(|a| !a.read_only) {
        anyhow::bail!(
            "managed config {} is invalid: access.read_only can only force the mode on, \
             omit the access key to leave it user-editable",
            path.display()
        );
    }
    Ok(Some(cfg))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    #[test]
    fn absent_file_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        assert!(load_managed_config_from(&p).unwrap().is_none());
    }

    #[test]
    fn valid_file_parses_telemetry() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(
            &p,
            r#"{"telemetry":{"enabled":false,"endpoint":"https://corp:4318"}}"#,
        )
        .unwrap();
        let c = load_managed_config_from(&p).unwrap().unwrap();
        let t = c.telemetry.unwrap();
        assert_eq!(t.enabled, Some(false));
        assert_eq!(t.endpoint.as_deref(), Some("https://corp:4318"));
    }

    #[test]
    fn malformed_json_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, "{ not json").unwrap();
        assert!(
            load_managed_config_from(&p).is_err(),
            "malformed MDM config must fail-closed"
        );
    }

    #[test]
    fn unknown_root_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"telemetery":{"enabled":false}}"#).unwrap();
        assert!(
            load_managed_config_from(&p).is_err(),
            "an unknown MDM root key must fail-closed, not parse-and-drop"
        );
    }

    #[test]
    fn unknown_telemetry_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"telemetry":{"endpont":"https://corp:4318"}}"#).unwrap();
        assert!(
            load_managed_config_from(&p).is_err(),
            "an unknown telemetry key must fail-closed, not leave the field user-editable"
        );
    }

    #[test]
    fn valid_file_parses_forced_pii_policies() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"pii_policy":{"forced_policies":["gdpr-art32"]}}"#).unwrap();
        let c = load_managed_config_from(&p).unwrap().unwrap();
        assert_eq!(
            c.pii_policy.unwrap().forced_policies,
            vec!["gdpr-art32".to_string()]
        );
    }

    #[test]
    fn valid_file_parses_forced_read_only_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"access":{"read_only":true}}"#).unwrap();
        let c = load_managed_config_from(&p).unwrap().unwrap();
        assert_eq!(c.access, Some(ManagedAccessConfig { read_only: true }));
    }

    fn slack_policy(body: &str) -> anyhow::Result<Option<ManagedConfig>> {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, body).unwrap();
        load_managed_config_from(&p)
    }

    #[test]
    fn slack_message_footer_true_is_parsed() {
        let c = slack_policy(r#"{"slack":{"message_footer":true}}"#)
            .unwrap()
            .unwrap();
        assert_eq!(c.slack.unwrap().message_footer, Some(true));
    }

    #[test]
    fn slack_message_footer_false_is_parsed_as_a_forced_off() {
        let c = slack_policy(r#"{"slack":{"message_footer":false}}"#)
            .unwrap()
            .unwrap();
        assert_eq!(c.slack.unwrap().message_footer, Some(false));
    }

    #[test]
    fn slack_key_is_absent_by_default() {
        let c = slack_policy(r#"{"telemetry":{"enabled":false}}"#)
            .unwrap()
            .unwrap();
        assert!(c.slack.is_none());
    }

    #[test]
    fn empty_slack_object_forces_nothing() {
        let c = slack_policy(r#"{"slack":{}}"#).unwrap().unwrap();
        assert_eq!(c.slack.unwrap().message_footer, None);
    }

    #[test]
    fn unknown_slack_key_is_hard_error() {
        assert!(
            slack_policy(r#"{"slack":{"message_fotter":true}}"#).is_err(),
            "an unknown slack key must fail-closed, not leave the footer user-editable"
        );
    }

    #[test]
    fn access_key_is_absent_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"telemetry":{"enabled":false}}"#).unwrap();
        assert!(load_managed_config_from(&p)
            .unwrap()
            .unwrap()
            .access
            .is_none());
    }

    #[test]
    fn managed_read_only_false_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"access":{"read_only":false}}"#).unwrap();
        assert!(
            load_managed_config_from(&p).is_err(),
            "presence is the lock: a false value must not parse as a forced off"
        );
    }

    #[test]
    fn unknown_access_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"access":{"readonly":true}}"#).unwrap();
        assert!(
            load_managed_config_from(&p).is_err(),
            "an unknown access key must fail-closed, not leave the mode user-editable"
        );
    }

    #[test]
    fn unknown_pii_policy_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"pii_policy":{"forcedPolicie":["x"]}}"#).unwrap();
        assert!(
            load_managed_config_from(&p).is_err(),
            "an unknown pii_policy key must fail-closed, not leave the field user-editable"
        );
    }
}
