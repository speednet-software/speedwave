use crate::config::{
    ManagedAccessConfig, ManagedPiiPolicyConfig, ManagedSlackConfig, ManagedTelemetryConfig,
};
use crate::llm_egress::LlmEgress;
use serde::de::IgnoredAny;
use speedwave_browser_policy::OrganizationLimits;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
enum BuildFlavour {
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

    fn policy_file_name(self, data_dir: &Path) -> String {
        match self {
            Self::Debug => crate::consts::managed_config_file_name(Some(data_dir)),
            Self::Release => crate::consts::managed_config_file_name(None),
        }
    }
}

pub(crate) struct PolicySource {
    pub(crate) path: PathBuf,
    pub(crate) allows_http: bool,
}

pub(crate) fn policy_source(data_dir: &Path) -> anyhow::Result<Option<PolicySource>> {
    let flavour = BuildFlavour::current();
    Ok(managed_config_dir()?.map(|dir| PolicySource {
        path: dir.join(flavour.policy_file_name(data_dir)),
        allows_http: flavour.allows_http(),
    }))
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
    /// MDM limits of the browser integration.
    pub browser: Option<OrganizationLimits>,
    pub(crate) llm_egress: Option<LlmEgress>,
}

#[derive(serde::Deserialize)]
struct ManagedConfigFile {
    #[serde(flatten)]
    config: ManagedConfig,
    #[serde(flatten)]
    ignored: BTreeMap<String, IgnoredAny>,
}

impl ManagedConfig {
    pub(crate) fn restricts_llm_to_anthropic(&self) -> bool {
        self.llm_egress.is_some()
    }
}

/// Loads the MDM policy from the system path; `Ok(None)` if absent, `Err` if the
/// path cannot be resolved or the file is malformed (fail-closed).
pub fn load_managed_config() -> anyhow::Result<Option<ManagedConfig>> {
    load_managed_config_in(
        managed_config_dir()?.as_deref(),
        crate::consts::data_dir(),
        BuildFlavour::current(),
    )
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

fn load_managed_config_in(
    dir: Option<&Path>,
    data_dir: &Path,
    flavour: BuildFlavour,
) -> anyhow::Result<Option<ManagedConfig>> {
    match dir {
        Some(dir) => {
            load_managed_config_from(&dir.join(flavour.policy_file_name(data_dir)), flavour)
        }
        None => Ok(None),
    }
}

fn load_managed_config_from(
    path: &Path,
    flavour: BuildFlavour,
) -> anyhow::Result<Option<ManagedConfig>> {
    let Some((cfg, warnings)) = read_policy(path, flavour)? else {
        return Ok(None);
    };
    for warning in &warnings {
        log::warn!("{warning}");
    }
    Ok(Some(cfg))
}

fn read_policy(
    path: &Path,
    flavour: BuildFlavour,
) -> anyhow::Result<Option<(ManagedConfig, Vec<String>)>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut warnings = Vec::new();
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
            warnings.push(format!(
                "ignoring unknown field {field:?} in llm_egress of the managed config"
            ));
        }
    }
    for key in file.ignored.keys() {
        warnings.push(format!(
            "ignoring unknown key {key:?} in the managed config"
        ));
    }
    Ok(Some((cfg, warnings)))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use speedwave_browser_policy::BrowserLevel;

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

    fn policy_from_release_file(body: &str) -> anyhow::Result<(ManagedConfig, Vec<String>)> {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp
            .path()
            .join(crate::consts::managed_config_file_name(None));
        std::fs::write(&p, body).unwrap();
        read_policy(&p, BuildFlavour::Release).map(|policy| policy.unwrap())
    }

    #[test]
    fn slack_message_footer_true_is_parsed() {
        let (c, _) = policy_from_release_file(r#"{"slack":{"message_footer":true}}"#).unwrap();
        assert_eq!(c.slack.unwrap().message_footer, Some(true));
    }

    #[test]
    fn slack_message_footer_false_is_parsed_as_a_forced_off() {
        let (c, _) = policy_from_release_file(r#"{"slack":{"message_footer":false}}"#).unwrap();
        assert_eq!(c.slack.unwrap().message_footer, Some(false));
    }

    #[test]
    fn slack_key_is_absent_by_default() {
        let (c, _) = policy_from_release_file(r#"{"telemetry":{"enabled":false}}"#).unwrap();
        assert!(c.slack.is_none());
    }

    #[test]
    fn empty_slack_object_forces_nothing() {
        let (c, _) = policy_from_release_file(r#"{"slack":{}}"#).unwrap();
        assert_eq!(c.slack.unwrap().message_footer, None);
    }

    #[test]
    fn unknown_slack_key_is_hard_error() {
        assert!(
            policy_from_release_file(r#"{"slack":{"message_fotter":true}}"#).is_err(),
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
        let data_dir = Path::new("/home/u/.speedwave");
        std::fs::write(tmp.path().join(flavour.policy_file_name(data_dir)), body).unwrap();
        load_managed_config_in(Some(tmp.path()), data_dir, flavour)
    }

    fn egress_url(c: &ManagedConfig) -> String {
        c.llm_egress.as_ref().unwrap().base_url().to_string()
    }

    #[test]
    fn the_auditor_example_parses_with_its_telemetry_block() {
        let (c, _) = policy_from_release_file(AUDITOR_EXAMPLE).unwrap();
        assert_eq!(
            egress_url(&c),
            "https://test.auditor.int.speednet.pl/api/ai-egress/anthropic"
        );
        assert_eq!(c.telemetry.unwrap().enabled, Some(true));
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
    fn claude_env_in_llm_egress_starts_and_warns_with_the_field_name_only() {
        let body = r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a","claude_env":{"ANTHROPIC_MODEL":"SENTINEL-997-claude-env"}}}"#;
        let (c, warnings) = policy_from_release_file(body).unwrap();
        assert!(c.llm_egress.is_some());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("\"claude_env\""), "{warnings:?}");
        assert!(!warnings[0].contains("SENTINEL-997"), "{warnings:?}");
    }

    #[test]
    fn a_repeated_key_inside_llm_egress_fails_without_naming_a_value() {
        let text = policy_from_release_file(
            r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a","headers":{"X-A":"SENTINEL-997-first"},"headers":{"X-A":"SENTINEL-997-second"}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(text.contains("llm_egress"), "{text}");
        assert!(!text.contains("SENTINEL-997"), "{text}");
    }

    #[test]
    fn a_malformed_llm_egress_error_names_the_block_and_never_a_value() {
        for field in [
            r#""headers":"X-Auditor-Host-Token=SENTINEL-997-token""#,
            r#""headers":{"X-Auditor-Host-Token":424242}"#,
            r#""project_header":987654"#,
        ] {
            let body = format!(
                r#"{{"llm_egress":{{"anthropic_base_url":"https://gw.example/a",{field}}}}}"#
            );
            let text = policy_from_release_file(&body).unwrap_err().to_string();
            assert!(text.contains("llm_egress"), "{text}");
            for value in ["SENTINEL-997", "424242", "987654"] {
                assert!(!text.contains(value), "{text}");
            }
        }
        let text = policy_from_release_file(r#"{"llm_egress":{"anthropic_base_url":424242}}"#)
            .unwrap_err()
            .to_string();
        assert!(
            text.contains("llm_egress") && !text.contains("424242"),
            "{text}"
        );
    }

    #[test]
    fn an_unknown_top_level_key_is_ignored_with_a_warning_naming_it() {
        let body =
            r#"{"foo_sentinel_key":1,"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#;
        let (c, warnings) = policy_from_release_file(body).unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("\"foo_sentinel_key\""), "{warnings:?}");
        assert_eq!(egress_url(&c), "https://gw.example/a");
    }

    #[test]
    fn the_browser_key_is_read_and_only_tightens() {
        let (c, warnings) = policy_from_release_file(
            r#"{"browser":{"max_level":"browse","relaxed":false,"trusted_sites":false,"sensitive_pages":["*.bank.example/admin/*"]}}"#,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let limits = c.browser.unwrap();
        assert_eq!(limits.max_level, BrowserLevel::Browse);
        assert!(!limits.relaxed);
        assert!(!limits.trusted_sites);
        assert_eq!(limits.sensitive_pages.len(), 1);
        let (c, _) = policy_from_release_file(r#"{"telemetry":{"enabled":false}}"#).unwrap();
        assert!(c.browser.is_none());
        for body in [
            r#"{"browser":{"relaxed":true}}"#,
            r#"{"browser":{"trusted_sites":true}}"#,
            r#"{"browser":{"max_levl":"view"}}"#,
            r#"{"browser":{"sensitive_pages":["https://a.example/x"]}}"#,
        ] {
            let err = policy_from_release_file(body).err().unwrap().to_string();
            assert!(err.contains("is invalid"), "{body}: {err}");
        }
    }

    const ALL_POLICY_FILES: [&str; 3] = [
        "managed-config.json",
        "managed-config-dev.json",
        "managed-config-test1.json",
    ];

    fn forced_policies_read_from(
        flavour: BuildFlavour,
        data_dir: &str,
        present_files: &[&str],
    ) -> Option<Vec<String>> {
        let tmp = tempfile::tempdir().unwrap();
        for file in present_files {
            let body = format!(r#"{{"pii_policy":{{"forced_policies":["{file}"]}}}}"#);
            std::fs::write(tmp.path().join(file), body).unwrap();
        }
        load_managed_config_in(Some(tmp.path()), Path::new(data_dir), flavour)
            .unwrap()
            .map(|c| c.pii_policy.unwrap().forced_policies)
    }

    #[test]
    fn release_build_reads_only_the_regular_file_whatever_the_instance() {
        for data_dir in [
            "/home/u/.speedwave",
            "/home/u/.speedwave-dev",
            "/opt/sw-test",
        ] {
            assert_eq!(
                forced_policies_read_from(BuildFlavour::Release, data_dir, &ALL_POLICY_FILES),
                Some(vec!["managed-config.json".to_string()]),
                "{data_dir}"
            );
            assert_eq!(
                forced_policies_read_from(
                    BuildFlavour::Release,
                    data_dir,
                    &["managed-config-dev.json", "managed-config-test1.json"]
                ),
                None,
                "{data_dir}"
            );
        }
    }

    #[test]
    fn debug_build_without_an_instance_reads_the_regular_file() {
        assert_eq!(
            forced_policies_read_from(BuildFlavour::Debug, "/home/u/.speedwave", &ALL_POLICY_FILES),
            Some(vec!["managed-config.json".to_string()])
        );
    }

    #[test]
    fn debug_build_of_the_dev_instance_reads_only_the_dev_file() {
        assert_eq!(
            forced_policies_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-dev",
                &ALL_POLICY_FILES
            ),
            Some(vec!["managed-config-dev.json".to_string()])
        );
    }

    #[test]
    fn debug_build_of_a_named_instance_reads_only_its_own_file() {
        assert_eq!(
            forced_policies_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-test1",
                &ALL_POLICY_FILES
            ),
            Some(vec!["managed-config-test1.json".to_string()])
        );
    }

    #[test]
    fn debug_build_of_a_custom_data_dir_reads_the_file_of_its_basename() {
        assert_eq!(
            forced_policies_read_from(
                BuildFlavour::Debug,
                "/opt/sw-test",
                &["managed-config.json", "managed-config-sw-test.json"]
            ),
            Some(vec!["managed-config-sw-test.json".to_string()])
        );
    }

    #[test]
    fn debug_build_of_an_instance_without_its_own_file_has_no_policy() {
        assert_eq!(
            forced_policies_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-test1",
                &["managed-config.json", "managed-config-dev.json"]
            ),
            None
        );
        assert_eq!(
            forced_policies_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-dev",
                &["managed-config.json", "managed-config-test1.json"]
            ),
            None
        );
    }
}
