use crate::compose::{llm_route, LlmRoute, PROXY_BASE_URL};
use crate::config::{LlmProviderKind, ResolvedClaudeConfig};
use crate::consts::{ANTHROPIC_BASE_URL_ENV, MANAGED_SETTINGS_FILE, PROXY_ADDRESS_FILE};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProxyAddress {
    Environment,
    ManagedSettings,
    NotUsed,
}

pub(crate) struct ManagedSettings {
    pub(crate) host_path: PathBuf,
    env: HashMap<String, String>,
}

pub(crate) fn write_managed_settings(
    data_dir: &Path,
    project: &str,
    resolved: &ResolvedClaudeConfig,
) -> anyhow::Result<()> {
    if let Some(settings) = managed_settings(data_dir, project, resolved) {
        create_owner_only_dir_chain(&claude_managed_dir(data_dir, project))?;
        let content = serde_json::to_string_pretty(&serde_json::json!({ "env": settings.env }))?;
        speedwave_fs::write_restricted_file_atomic_if_changed(&settings.host_path, &content)?;
    }
    Ok(())
}

pub(crate) fn managed_settings(
    data_dir: &Path,
    project: &str,
    resolved: &ResolvedClaudeConfig,
) -> Option<ManagedSettings> {
    let address = proxy_address(resolved);
    let env = if resolved.telemetry.any_locked {
        Some(crate::telemetry_env::locked_env_map(&resolved.telemetry))
    } else {
        (address == ProxyAddress::ManagedSettings).then(|| {
            HashMap::from([(
                ANTHROPIC_BASE_URL_ENV.to_string(),
                PROXY_BASE_URL.to_string(),
            )])
        })
    };
    env.map(|env| ManagedSettings {
        host_path: managed_settings_path(data_dir, project, address),
        env,
    })
}

pub(crate) fn file_sets_proxy_address(data_dir: &Path, project: &str) -> bool {
    let path = managed_settings_path(data_dir, project, ProxyAddress::ManagedSettings);
    std::fs::read(path)
        .ok()
        .and_then(|content| serde_json::from_slice::<serde_json::Value>(&content).ok())
        .is_some_and(|settings| settings["env"][ANTHROPIC_BASE_URL_ENV] == PROXY_BASE_URL)
}

pub(crate) fn managed_settings_path(
    data_dir: &Path,
    project: &str,
    address: ProxyAddress,
) -> PathBuf {
    let file = match address {
        ProxyAddress::ManagedSettings => PROXY_ADDRESS_FILE,
        ProxyAddress::Environment | ProxyAddress::NotUsed => MANAGED_SETTINGS_FILE,
    };
    claude_managed_dir(data_dir, project).join(file)
}

pub(crate) fn managed_settings_target() -> String {
    format!("/etc/claude-code/{MANAGED_SETTINGS_FILE}")
}

pub(crate) fn proxy_address(resolved: &ResolvedClaudeConfig) -> ProxyAddress {
    match llm_route(&resolved.llm) {
        Ok(LlmRoute::Direct) => ProxyAddress::NotUsed,
        Ok(LlmRoute::Proxy) if accepts_organization_settings(resolved) => {
            ProxyAddress::ManagedSettings
        }
        Ok(LlmRoute::Proxy | LlmRoute::NoProvider) | Err(_) => ProxyAddress::Environment,
    }
}

fn create_owner_only_dir_chain(dir: &Path) -> anyhow::Result<()> {
    let mut to_create = Vec::new();
    let mut cursor = Some(dir);
    while let Some(p) = cursor {
        if p.exists() {
            break;
        }
        to_create.push(p);
        cursor = p.parent();
    }
    for p in to_create.into_iter().rev() {
        if let Err(e) = std::fs::create_dir(p) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
        }
        speedwave_fs::set_owner_only_dir(p).map_err(|e| {
            anyhow::anyhow!("failed to restrict permissions on {}: {e}", p.display())
        })?;
    }
    speedwave_fs::set_owner_only_dir(dir)
        .map_err(|e| anyhow::anyhow!("failed to restrict permissions on {}: {e}", dir.display()))
}

fn claude_managed_dir(data_dir: &Path, project: &str) -> PathBuf {
    data_dir
        .join(crate::consts::CLAUDE_MANAGED_SUBDIR)
        .join(project)
}

fn accepts_organization_settings(resolved: &ResolvedClaudeConfig) -> bool {
    let anthropic_login = resolved
        .llm
        .active_provider()
        .is_some_and(|provider| provider.kind == LlmProviderKind::AnthropicOauth);
    anthropic_login
        && !resolved.telemetry.any_locked
        && !crate::pii_policy::resolved_protection_active(
            resolved.pii_ner_enabled,
            &resolved.pii_policy,
        )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
pub(crate) mod test_support {
    use crate::config::{LlmConfig, PiiPolicyUserConfig, ResolvedClaudeConfig, ResolvedTelemetry};

    pub(crate) fn anthropic_login_without_policies() -> ResolvedClaudeConfig {
        let mut llm = LlmConfig::default();
        crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
        ResolvedClaudeConfig {
            llm,
            pii_policy: Ok(crate::pii_policy::resolve_pii_policy(None, false).unwrap()),
            ..Default::default()
        }
    }

    pub(crate) fn with_pii_policy(resolved: ResolvedClaudeConfig) -> ResolvedClaudeConfig {
        let user = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string()],
            ..Default::default()
        };
        ResolvedClaudeConfig {
            pii_policy: Ok(crate::pii_policy::resolve_pii_policy(Some(&user), false).unwrap()),
            ..resolved
        }
    }

    pub(crate) fn with_locked_telemetry(resolved: ResolvedClaudeConfig) -> ResolvedClaudeConfig {
        ResolvedClaudeConfig {
            telemetry: ResolvedTelemetry {
                enabled: true,
                endpoint: Some("https://c.example.com:4318".into()),
                locked_keys: ["OTEL_EXPORTER_OTLP_ENDPOINT".to_string()].into(),
                any_locked: true,
                ..Default::default()
            },
            ..resolved
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::test_support::{
        anthropic_login_without_policies, with_locked_telemetry, with_pii_policy,
    };
    use super::*;
    use crate::bundle::BundleManifest;
    use crate::compose::{
        render_in, HostBridgesInfo, RenderInputs, Rendered, SecurityCheck, SecurityExpectedPaths,
    };
    use crate::config::{LlmActive, LlmConfig, LlmProviderEntry, ResolvedIntegrationsConfig};
    use crate::engine_path::to_engine_path;
    use crate::host_mcp_process::lock::{self, LockFile, LockService};
    use std::collections::BTreeMap;
    use std::path::Path;

    const PROJECT: &str = "proj";

    struct Stack {
        data_dir: tempfile::TempDir,
        project_dir: tempfile::TempDir,
    }

    impl Stack {
        fn new() -> Self {
            Self {
                data_dir: tempfile::tempdir().unwrap(),
                project_dir: tempfile::tempdir().unwrap(),
            }
        }

        fn record_pii_detector(&self) {
            let lock = LockFile::new(LockService::PiiNer, std::process::id(), 50111, "t".into());
            let path = self.data_dir.path().join(crate::consts::PII_NER_LOCK_FILE);
            lock::write(&path, &lock).unwrap();
        }

        fn render(&self, resolved: &ResolvedClaudeConfig) -> Rendered {
            let bundle_manifest = BundleManifest {
                image_hashes: crate::build::IMAGES
                    .iter()
                    .map(|image| (image.name.to_string(), "hash".to_string()))
                    .collect(),
                ..BundleManifest::for_tests("bundle")
            };
            render_in(
                self.data_dir.path(),
                PROJECT,
                self.project_dir.path().to_str().unwrap(),
                resolved,
                &ResolvedIntegrationsConfig::default(),
                None,
                RenderInputs {
                    bridges: &HostBridgesInfo::default(),
                    bundle_manifest: &bundle_manifest,
                },
            )
            .unwrap()
        }

        fn security_violations(
            &self,
            resolved: &ResolvedClaudeConfig,
            rendered: &Rendered,
        ) -> Vec<String> {
            let project_dir = self.project_dir.path().to_str().unwrap();
            let expected = SecurityExpectedPaths::compute(project_dir, resolved).unwrap();
            SecurityCheck::run_with_data_dir(
                &rendered.yaml,
                PROJECT,
                &[],
                &expected,
                self.data_dir.path(),
            )
            .iter()
            .map(ToString::to_string)
            .collect()
        }

        fn managed_dir(&self) -> PathBuf {
            self.data_dir.path().join("claude-managed").join(PROJECT)
        }

        fn managed_files(&self) -> BTreeMap<String, serde_json::Value> {
            std::fs::read_dir(self.managed_dir())
                .into_iter()
                .flatten()
                .map(|entry| {
                    let entry = entry.unwrap();
                    let text = std::fs::read_to_string(entry.path()).unwrap();
                    (
                        entry.file_name().into_string().unwrap(),
                        serde_json::from_str(&text).unwrap(),
                    )
                })
                .collect()
        }

        fn read_only_mount_of(&self, file: &str) -> String {
            let source = to_engine_path(&self.managed_dir().join(file)).unwrap();
            format!("{source}:/etc/claude-code/managed-settings.json:ro")
        }
    }

    fn with_provider(kind: LlmProviderKind) -> ResolvedClaudeConfig {
        ResolvedClaudeConfig {
            llm: LlmConfig {
                schema_version: Some(crate::config::LLM_SCHEMA_VERSION),
                providers: vec![LlmProviderEntry {
                    id: "chosen".into(),
                    kind,
                    base_url: None,
                    model: Some("some/model".into()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                }],
                active: Some(LlmActive {
                    provider_id: "chosen".into(),
                    model: Some("some/model".into()),
                }),
                ..Default::default()
            },
            ..anthropic_login_without_policies()
        }
    }

    fn claude_entries(rendered: &Rendered, field: &str, marker: &str) -> Vec<String> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&rendered.yaml).unwrap();
        doc["services"]["claude"][field]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|entry| entry.as_str())
            .filter(|entry| entry.contains(marker))
            .map(str::to_string)
            .collect()
    }

    fn base_urls(rendered: &Rendered) -> Vec<String> {
        claude_entries(rendered, "environment", "ANTHROPIC_BASE_URL=")
    }

    fn managed_mounts(rendered: &Rendered) -> Vec<String> {
        claude_entries(
            rendered,
            "volumes",
            ":/etc/claude-code/managed-settings.json",
        )
    }

    fn address_file() -> (String, serde_json::Value) {
        (
            "proxy-address.json".to_string(),
            serde_json::json!({ "env": { "ANTHROPIC_BASE_URL": "http://proxy:4000" } }),
        )
    }

    fn locked_telemetry_file() -> (String, serde_json::Value) {
        (
            "managed-settings.json".to_string(),
            serde_json::json!({
                "env": { "OTEL_EXPORTER_OTLP_ENDPOINT": "https://c.example.com:4318" }
            }),
        )
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn an_anthropic_login_without_policies_renders_the_address_into_the_managed_file_only() {
        let stack = Stack::new();
        let login = anthropic_login_without_policies();
        let rendered = stack.render(&login);

        assert!(base_urls(&rendered).is_empty());
        assert_eq!(stack.managed_files(), [address_file()].into());
        assert_eq!(
            managed_mounts(&rendered),
            [stack.read_only_mount_of("proxy-address.json")]
        );
        assert_eq!(stack.security_violations(&login, &rendered), [""; 0]);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_pii_protected_login_renders_the_address_into_the_environment_only() {
        let detector_only = ResolvedClaudeConfig {
            pii_ner_enabled: true,
            ..anthropic_login_without_policies()
        };
        for resolved in [
            with_pii_policy(anthropic_login_without_policies()),
            detector_only,
        ] {
            let stack = Stack::new();
            stack.record_pii_detector();
            let rendered = stack.render(&resolved);

            assert_eq!(
                base_urls(&rendered),
                ["ANTHROPIC_BASE_URL=http://proxy:4000"]
            );
            assert!(managed_mounts(&rendered).is_empty());
            assert!(stack.managed_files().is_empty());
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn locked_telemetry_keeps_the_address_out_of_the_managed_file() {
        let stack = Stack::new();
        let rendered = stack.render(&with_locked_telemetry(anthropic_login_without_policies()));

        assert_eq!(
            base_urls(&rendered),
            ["ANTHROPIC_BASE_URL=http://proxy:4000"]
        );
        assert_eq!(
            managed_mounts(&rendered),
            [stack.read_only_mount_of("managed-settings.json")]
        );
        assert_eq!(stack.managed_files(), [locked_telemetry_file()].into());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_render_with_locked_telemetry_keeps_the_address_file_a_running_container_mounts() {
        let stack = Stack::new();
        let login = anthropic_login_without_policies();
        stack.render(&login);

        let locked = with_locked_telemetry(login);
        let rendered = stack.render(&locked);

        assert_eq!(
            stack.managed_files(),
            [address_file(), locked_telemetry_file()].into()
        );
        assert_eq!(
            managed_mounts(&rendered),
            [stack.read_only_mount_of("managed-settings.json")]
        );
        assert_eq!(stack.security_violations(&locked, &rendered), [""; 0]);
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_project_without_an_anthropic_login_through_the_proxy_gets_no_managed_file() {
        let proxied = "ANTHROPIC_BASE_URL=http://proxy:4000";
        let no_provider = ResolvedClaudeConfig {
            llm: LlmConfig::default(),
            ..anthropic_login_without_policies()
        };
        let mut direct = anthropic_login_without_policies();
        direct.llm.proxy_enabled = Some(false);
        for (resolved, expected) in [
            (
                with_provider(LlmProviderKind::AnthropicApiKey),
                vec![proxied],
            ),
            (with_provider(LlmProviderKind::Local), vec![proxied]),
            (with_provider(LlmProviderKind::OpenRouter), vec![proxied]),
            (no_provider, vec![proxied]),
            (direct, vec![]),
        ] {
            let stack = Stack::new();
            let rendered = stack.render(&resolved);

            assert_eq!(base_urls(&rendered), expected);
            assert!(managed_mounts(&rendered).is_empty());
            assert!(stack.managed_files().is_empty());
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn an_address_from_the_user_environment_reaches_no_proxied_session() {
        let proxied = "ANTHROPIC_BASE_URL=http://proxy:4000";
        for (resolved, expected) in [
            (anthropic_login_without_policies(), vec![]),
            (
                with_pii_policy(anthropic_login_without_policies()),
                vec![proxied],
            ),
            (
                with_provider(LlmProviderKind::AnthropicApiKey),
                vec![proxied],
            ),
        ] {
            let resolved = ResolvedClaudeConfig {
                env: [("ANTHROPIC_BASE_URL".into(), "http://elsewhere".into())].into(),
                ..resolved
            };

            assert_eq!(base_urls(&Stack::new().render(&resolved)), expected);
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn turning_on_a_pii_policy_restarts_claude_but_is_no_provider_change() {
        let stack = Stack::new();
        let before = stack.render(&anthropic_login_without_policies());
        let after = stack.render(&with_pii_policy(anthropic_login_without_policies()));

        let changed: Vec<&str> = after.fingerprints["claude"]
            .iter()
            .filter(|(input, hash)| before.fingerprints["claude"].get(*input) != Some(*hash))
            .map(|(input, _)| input.as_str())
            .collect();

        assert_eq!(changed, ["Claude organization settings"]);
    }

    #[test]
    fn an_unresolvable_pii_policy_keeps_the_address_in_the_environment() {
        let unresolvable = ResolvedClaudeConfig {
            pii_policy: Err("unknown PII policy id".into()),
            ..anthropic_login_without_policies()
        };
        assert_eq!(proxy_address(&unresolvable), ProxyAddress::Environment);
    }

    #[test]
    fn a_local_provider_with_custom_headers_uses_no_proxy_address() {
        let mut custom_headers = with_provider(LlmProviderKind::Local);
        custom_headers.llm.providers[0].has_custom_headers = true;
        assert_eq!(proxy_address(&custom_headers), ProxyAddress::NotUsed);
    }

    #[test]
    fn an_unroutable_provider_keeps_the_address_in_the_environment() {
        let mut openrouter = with_provider(LlmProviderKind::OpenRouter);
        openrouter.llm.proxy_enabled = Some(false);
        assert_eq!(proxy_address(&openrouter), ProxyAddress::Environment);
    }

    #[test]
    fn managed_dir_layout() {
        let p = claude_managed_dir(Path::new("/data"), "proj");
        assert_eq!(p, Path::new("/data/claude-managed/proj"));
    }

    #[test]
    fn intermediate_claude_managed_dir_is_owner_only_on_first_render() {
        let tmp = tempfile::tempdir().unwrap();
        write_managed_settings(tmp.path(), "proj", &anthropic_login_without_policies()).unwrap();
        let top = tmp.path().join(crate::consts::CLAUDE_MANAGED_SUBDIR);
        assert!(top.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&top).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "expected 0o700, got 0o{mode:o}");
        }
    }

    #[test]
    fn second_project_render_leaves_shared_parent_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        write_managed_settings(tmp.path(), "proj-a", &anthropic_login_without_policies()).unwrap();
        write_managed_settings(tmp.path(), "proj-b", &anthropic_login_without_policies()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let top = tmp.path().join(crate::consts::CLAUDE_MANAGED_SUBDIR);
            let mode = std::fs::metadata(&top).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "expected 0o700, got 0o{mode:o}");
        }
        assert!(file_sets_proxy_address(tmp.path(), "proj-a"));
        assert!(file_sets_proxy_address(tmp.path(), "proj-b"));
    }

    #[cfg(unix)]
    #[test]
    fn a_second_render_keeps_the_file_a_running_container_mounts() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let inode = || {
            write_managed_settings(tmp.path(), PROJECT, &anthropic_login_without_policies())
                .unwrap();
            std::fs::metadata(tmp.path().join("claude-managed/proj/proxy-address.json"))
                .unwrap()
                .ino()
        };

        assert_eq!(inode(), inode());
    }
}
