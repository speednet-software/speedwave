use crate::config::{
    ManagedAccessConfig, ManagedPiiPolicyConfig, ManagedSlackConfig, ManagedTelemetryConfig,
};
use crate::llm_egress::LlmEgress;
use serde::de::IgnoredAny;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum BuildFlavour {
    Debug,
    Release,
}

impl BuildFlavour {
    fn current() -> Self {
        if cfg!(debug_assertions) {
            Self::Debug
        } else {
            Self::Release
        }
    }

    fn allows_http(self) -> bool {
        matches!(self, Self::Debug)
    }

    fn policy_file_name(self) -> &'static str {
        match self {
            Self::Debug => crate::consts::MANAGED_CONFIG_DEV_FILE,
            Self::Release => crate::consts::MANAGED_CONFIG_FILE,
        }
    }
}

/// Root policy object read from the system-level managed-config file.
#[derive(serde::Deserialize, Debug, Default)]
pub struct ManagedConfig {
    /// MDM-forced OTLP telemetry policy (absent = user fully self-service).
    pub telemetry: Option<ManagedTelemetryConfig>,
    /// MDM-forced PII policy ids (absent = user fully self-service).
    pub pii_policy: Option<ManagedPiiPolicyConfig>,
    /// MDM-forced access policy.
    pub access: Option<ManagedAccessConfig>,
    /// MDM-forced Slack settings.
    pub slack: Option<ManagedSlackConfig>,
    /// MDM-forced gateway for the Anthropic route.
    pub llm_egress: Option<LlmEgress>,
}

#[derive(serde::Deserialize)]
struct ManagedConfigFile {
    #[serde(flatten)]
    config: ManagedConfig,
    #[serde(flatten)]
    ignored: BTreeMap<String, IgnoredAny>,
}

fn managed_config_dir() -> anyhow::Result<Option<PathBuf>> {
    let vendor = crate::consts::MANAGED_CONFIG_VENDOR_DIR;
    #[cfg(target_os = "macos")]
    {
        Ok(Some(
            PathBuf::from("/Library/Application Support").join(vendor),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        Ok(Some(program_data_dir()?.join(vendor)))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = vendor;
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
    load_managed_config_in(managed_config_dir()?.as_deref(), BuildFlavour::current())
}

fn load_managed_config_in(
    dir: Option<&Path>,
    flavour: BuildFlavour,
) -> anyhow::Result<Option<ManagedConfig>> {
    match dir {
        Some(dir) => load_managed_config_from(&dir.join(flavour.policy_file_name()), flavour),
        None => Ok(None),
    }
}

pub(crate) fn load_managed_config_from(
    path: &Path,
    flavour: BuildFlavour,
) -> anyhow::Result<Option<ManagedConfig>> {
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("reading managed config {}: {e}", path.display()))?;
    let file: ManagedConfigFile = serde_json::from_str(&content)
        .map_err(|e| anyhow::anyhow!("managed config {} is invalid: {e}", path.display()))?;
    let cfg = file.config;
    if cfg.access.as_ref().is_some_and(|a| !a.read_only) {
        anyhow::bail!(
            "managed config {} is invalid: access.read_only can only force the mode on, \
             omit the access key to leave it user-editable",
            path.display()
        );
    }
    if let Some(egress) = &cfg.llm_egress {
        egress
            .require_https_unless(flavour.allows_http())
            .map_err(|e| anyhow::anyhow!("managed config {} is invalid: {e}", path.display()))?;
        for field in egress.ignored_fields() {
            log::warn!("ignoring unknown field {field:?} in llm_egress of the managed config");
        }
    }
    for key in file.ignored.keys() {
        log::warn!("ignoring unknown key {key:?} in the managed config");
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
        assert!(load_managed_config_from(&p, BuildFlavour::Release)
            .unwrap()
            .is_none());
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
        let c = load_managed_config_from(&p, BuildFlavour::Release)
            .unwrap()
            .unwrap();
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
            load_managed_config_from(&p, BuildFlavour::Release).is_err(),
            "malformed MDM config must fail-closed"
        );
    }

    #[test]
    fn unknown_telemetry_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"telemetry":{"endpont":"https://corp:4318"}}"#).unwrap();
        assert!(
            load_managed_config_from(&p, BuildFlavour::Release).is_err(),
            "an unknown telemetry key must fail-closed, not leave the field user-editable"
        );
    }

    #[test]
    fn valid_file_parses_forced_pii_policies() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"pii_policy":{"forced_policies":["gdpr-art32"]}}"#).unwrap();
        let c = load_managed_config_from(&p, BuildFlavour::Release)
            .unwrap()
            .unwrap();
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
        let c = load_managed_config_from(&p, BuildFlavour::Release)
            .unwrap()
            .unwrap();
        assert_eq!(c.access, Some(ManagedAccessConfig { read_only: true }));
    }

    fn slack_policy(body: &str) -> anyhow::Result<Option<ManagedConfig>> {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, body).unwrap();
        load_managed_config_from(&p, BuildFlavour::Release)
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
        assert!(load_managed_config_from(&p, BuildFlavour::Release)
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
            load_managed_config_from(&p, BuildFlavour::Release).is_err(),
            "presence is the lock: a false value must not parse as a forced off"
        );
    }

    #[test]
    fn unknown_access_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"access":{"readonly":true}}"#).unwrap();
        assert!(
            load_managed_config_from(&p, BuildFlavour::Release).is_err(),
            "an unknown access key must fail-closed, not leave the mode user-editable"
        );
    }

    #[test]
    fn unknown_pii_policy_key_is_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("managed-config.json");
        std::fs::write(&p, r#"{"pii_policy":{"forcedPolicie":["x"]}}"#).unwrap();
        assert!(
            load_managed_config_from(&p, BuildFlavour::Release).is_err(),
            "an unknown pii_policy key must fail-closed, not leave the field user-editable"
        );
    }

    const AUDITOR_EXAMPLE: &str = r#"{
        "llm_egress": {
            "anthropic_base_url": "https://test.auditor.int.speednet.pl/api/ai-egress/anthropic",
            "headers": { "X-Auditor-Host-Token": "TOKEN_HOSTA" },
            "project_header": "X-Auditor-Project",
            "claude_env": {}
        },
        "telemetry": { "enabled": true, "endpoint": "https://test.auditor.int.speednet.pl/api/otel", "protocol": "http/protobuf", "export_metrics": true, "export_logs": true, "headers": "Authorization=Bearer TOKEN_HOSTA", "log_user_prompts": false, "log_tool_details": false }
    }"#;

    fn policy_in(flavour: BuildFlavour, body: &str) -> anyhow::Result<Option<ManagedConfig>> {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(flavour.policy_file_name()), body).unwrap();
        load_managed_config_in(Some(tmp.path()), flavour)
    }

    fn egress_url(c: &ManagedConfig) -> String {
        c.llm_egress.as_ref().unwrap().base_url().to_string()
    }

    struct CapturedLogs(std::sync::Mutex<Vec<String>>);

    impl log::Log for CapturedLogs {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            self.0.lock().unwrap().push(format!("{}", record.args()));
        }

        fn flush(&self) {}
    }

    static LOGS: CapturedLogs = CapturedLogs(std::sync::Mutex::new(Vec::new()));

    fn install_logger() {
        let _ = log::set_logger(&LOGS);
        log::set_max_level(log::LevelFilter::Trace);
    }

    fn logged() -> String {
        LOGS.0.lock().unwrap().join("\n")
    }

    #[test]
    fn the_auditor_example_parses_with_its_telemetry_block() {
        let c = slack_policy(AUDITOR_EXAMPLE).unwrap().unwrap();
        assert_eq!(
            egress_url(&c),
            "https://test.auditor.int.speednet.pl/api/ai-egress/anthropic"
        );
        assert_eq!(c.telemetry.unwrap().enabled, Some(true));
    }

    #[test]
    fn llm_egress_without_a_base_url_is_a_hard_error() {
        assert!(slack_policy(r#"{"llm_egress":{"headers":{}}}"#).is_err());
    }

    #[test]
    fn http_gateway_is_refused_in_release_and_accepted_in_debug() {
        let body = r#"{"llm_egress":{"anthropic_base_url":"http://localhost:8080/api/ai-egress/anthropic"}}"#;
        assert!(policy_in(BuildFlavour::Release, body).is_err());
        let c = policy_in(BuildFlavour::Debug, body).unwrap().unwrap();
        assert_eq!(
            egress_url(&c),
            "http://localhost:8080/api/ai-egress/anthropic"
        );
    }

    #[test]
    fn a_foreign_scheme_or_a_non_url_is_refused_in_both_builds() {
        for url in ["ftp://x", "not a url"] {
            let body = format!(r#"{{"llm_egress":{{"anthropic_base_url":"{url}"}}}}"#);
            for flavour in [BuildFlavour::Debug, BuildFlavour::Release] {
                assert!(policy_in(flavour, &body).is_err(), "{url}");
            }
        }
    }

    #[test]
    fn a_reserved_header_in_llm_egress_is_a_hard_error() {
        for name in ["Authorization", "x-api-key", "Host"] {
            let body = format!(
                r#"{{"llm_egress":{{"anthropic_base_url":"https://gw.example/a","headers":{{"{name}":"v"}}}}}}"#
            );
            assert!(slack_policy(&body).is_err(), "{name}");
        }
    }

    #[test]
    fn a_header_value_with_a_line_break_is_a_hard_error() {
        for value in ["a\\rb", "a\\nb"] {
            let body = format!(
                r#"{{"llm_egress":{{"anthropic_base_url":"https://gw.example/a","headers":{{"X-T":"{value}"}}}}}}"#
            );
            assert!(slack_policy(&body).is_err(), "{value}");
        }
    }

    #[test]
    fn claude_env_in_llm_egress_starts_and_logs_the_field_name_only() {
        install_logger();
        let c = slack_policy(
            r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a","claude_env":{"ANTHROPIC_MODEL":"claude-sentinel-model-1"}}}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(egress_url(&c), "https://gw.example/a");
        let out = logged();
        assert!(out.contains("\"claude_env\""), "{out}");
        assert!(!out.contains("claude-sentinel-model-1"), "{out}");
    }

    #[test]
    fn an_unknown_top_level_key_is_ignored_with_a_warning_naming_it() {
        install_logger();
        let c = slack_policy(
            r#"{"foo_sentinel_key":1,"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(egress_url(&c), "https://gw.example/a");
        assert!(logged().contains("\"foo_sentinel_key\""));
    }

    #[test]
    fn an_unknown_field_inside_telemetry_is_still_a_hard_error() {
        assert!(slack_policy(r#"{"telemetry":{"enabled":true,"bogus":1}}"#).is_err());
    }

    #[test]
    fn debug_build_reads_only_the_dev_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(crate::consts::MANAGED_CONFIG_FILE),
            r#"{"slack":{"message_footer":true}}"#,
        )
        .unwrap();
        assert!(
            load_managed_config_in(Some(tmp.path()), BuildFlavour::Debug)
                .unwrap()
                .is_none()
        );
        std::fs::write(
            tmp.path().join(crate::consts::MANAGED_CONFIG_DEV_FILE),
            r#"{"slack":{"message_footer":false}}"#,
        )
        .unwrap();
        let c = load_managed_config_in(Some(tmp.path()), BuildFlavour::Debug)
            .unwrap()
            .unwrap();
        assert_eq!(c.slack.unwrap().message_footer, Some(false));
    }

    #[test]
    fn release_build_reads_only_the_regular_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(crate::consts::MANAGED_CONFIG_DEV_FILE),
            r#"{"slack":{"message_footer":false}}"#,
        )
        .unwrap();
        assert!(
            load_managed_config_in(Some(tmp.path()), BuildFlavour::Release)
                .unwrap()
                .is_none()
        );
        std::fs::write(
            tmp.path().join(crate::consts::MANAGED_CONFIG_FILE),
            r#"{"slack":{"message_footer":true}}"#,
        )
        .unwrap();
        let c = load_managed_config_in(Some(tmp.path()), BuildFlavour::Release)
            .unwrap()
            .unwrap();
        assert_eq!(c.slack.unwrap().message_footer, Some(true));
    }
}
