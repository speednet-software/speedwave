use crate::types::{check_project, AuthStatusResponse, OauthSignIn};

use super::{auth, setup_wizard};
use speedwave_runtime::api::settings::{self, ProjectSettings};

const SIGN_IN_VERDICT_TTL: std::time::Duration = std::time::Duration::from_secs(2);

type SignInVerdictEntry = (std::time::Instant, Option<bool>);

static SIGN_IN_VERDICTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, SignInVerdictEntry>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

static SIGN_IN_PROBE_LOCKS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn sign_in_probe_lock_for(project: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    let mut locks = SIGN_IN_PROBE_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks
        .entry(project.to_string())
        .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(())))
        .clone()
}

fn cached_verdict_with(
    project: &str,
    ttl: std::time::Duration,
    probe: impl FnOnce() -> Result<Option<bool>, String>,
) -> Result<Option<bool>, String> {
    let project_lock = sign_in_probe_lock_for(project);
    let _project_guard = project_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    {
        let verdicts = SIGN_IN_VERDICTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((fetched_at, verdict)) = verdicts.get(project) {
            if fetched_at.elapsed() < ttl {
                return Ok(*verdict);
            }
        }
    }

    let verdict = probe()?;
    SIGN_IN_VERDICTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(project.to_string(), (std::time::Instant::now(), verdict));
    Ok(verdict)
}

pub(crate) fn invalidate_sign_in_verdict(project: &str) {
    SIGN_IN_VERDICTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(project);
}

#[tauri::command]
pub async fn get_auth_status(project: String) -> Result<AuthStatusResponse, String> {
    check_project(&project)?;
    tokio::task::spawn_blocking(move || {
        crate::containers_cmd::ensure_images_ready()?;
        log::info!("resolving auth status for project {project}");
        let api_key_configured =
            auth::has_api_key_in(speedwave_runtime::api::consts::data_dir(), &project);
        let oauth_saved = speedwave_runtime::api::claude_home::has_anthropic_oauth_credentials(
            speedwave_runtime::api::consts::data_dir().as_path(),
            &project,
        );
        let mut project_settings = settings::load_user(&project).unwrap_or_default();
        crate::llm_cmd::restrict_to_llm_policy(&mut project_settings)?;
        let needs_anthropic_auth = speedwave_runtime::api::harness::needs_login(
            speedwave_runtime::api::harness::claude_code(),
            &project_settings,
        );
        let verdict = if needs_anthropic_auth {
            cached_sign_in_verdict(&project)?
        } else {
            None
        };
        let oauth_sign_in = oauth_sign_in_from(needs_anthropic_auth, verdict, oauth_saved);
        let evidence = if api_key_configured {
            speedwave_runtime::api::config::AnthropicEvidence::ApiKey
        } else if oauth_saved {
            speedwave_runtime::api::config::AnthropicEvidence::Oauth
        } else {
            speedwave_runtime::api::config::AnthropicEvidence::None
        };
        let migrated = migrated_llm_for(&project_settings, evidence);
        let provider_configured = !migrated.is_unconfigured();
        Ok(AuthStatusResponse::from_flags(
            api_key_configured,
            oauth_sign_in,
            needs_anthropic_auth,
            provider_configured,
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn cached_sign_in_verdict(project: &str) -> Result<Option<bool>, String> {
    cached_verdict_with(project, SIGN_IN_VERDICT_TTL, || {
        setup_wizard::claude_sign_in_verdict(project).map_err(|e| e.to_string())
    })
}

fn migrated_llm_for(
    project_settings: &ProjectSettings,
    evidence: speedwave_runtime::api::config::AnthropicEvidence,
) -> speedwave_runtime::api::config::LlmConfig {
    let mut llm = project_settings.llm_view().unwrap_or_default();
    speedwave_runtime::api::config::migrate_llm(&mut llm, evidence);
    llm
}

pub(crate) fn oauth_sign_in_from(
    needs_anthropic_auth: bool,
    verdict: Option<bool>,
    saved: bool,
) -> OauthSignIn {
    match (needs_anthropic_auth, verdict, saved) {
        (true, Some(true), _) => OauthSignIn::Verified,
        (true, Some(false), _) => OauthSignIn::None,
        (true, None, true) => OauthSignIn::SavedUnverified,
        (true, None, false) => OauthSignIn::None,
        (false, _, true) => OauthSignIn::SavedUnverified,
        (false, _, false) => OauthSignIn::None,
    }
}

pub(crate) fn shell_escape_single_quoted(s: &str) -> String {
    s.replace('\'', "'\\''")
}

pub(crate) use speedwave_runtime::api::engine_path::strip_extended_length_prefix as strip_windows_extended_length_prefix;

pub(crate) fn ps_escape_single_quoted(s: &str) -> String {
    s.replace('\'', "''")
}

pub(crate) fn build_auth_command_for_platform(
    project: &str,
    home: &std::path::Path,
    data_dir: &std::path::Path,
    is_windows: bool,
) -> String {
    let cli_path = speedwave_runtime::api::consts::cli_install_path_for(is_windows, home, data_dir);

    if is_windows {
        format!(
            "& '{}' login --project '{}'",
            ps_escape_single_quoted(strip_windows_extended_length_prefix(&cli_path)),
            ps_escape_single_quoted(project),
        )
    } else {
        format!(
            "'{}' login --project '{}'",
            shell_escape_single_quoted(&cli_path),
            shell_escape_single_quoted(project),
        )
    }
}

fn build_auth_command(project: &str, home: &std::path::Path, data_dir: &std::path::Path) -> String {
    build_auth_command_for_platform(project, home, data_dir, cfg!(target_os = "windows"))
}

pub(crate) fn resolve_login_dirs(
    project: &str,
) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let machine = settings::load_machine().map_err(|e| format!("Failed to load settings: {e}"))?;
    machine
        .settings
        .require_project(project)
        .map_err(|e| e.to_string())?;
    let home = dirs::home_dir().ok_or_else(|| "cannot determine home directory".to_string())?;
    let data_dir = speedwave_runtime::api::consts::data_dir().clone();
    Ok((home, data_dir))
}

pub(crate) fn ensure_cli_installed() -> Result<(), String> {
    let install = speedwave_runtime::api::consts::cli_install_path()
        .ok_or_else(|| "cannot determine home directory".to_string())?;
    ensure_cli_installed_at(std::path::Path::new(&install))
}

fn ensure_cli_installed_at(install: &std::path::Path) -> Result<(), String> {
    if install.exists() {
        Ok(())
    } else {
        Err(format!(
            "CLI not installed at {} — reopen the Speedwave app to finish setup",
            install.display()
        ))
    }
}

#[tauri::command]
pub async fn get_auth_command(project: String) -> Result<String, String> {
    check_project(&project)?;
    tokio::task::spawn_blocking(move || {
        log::info!("building auth command for project {project}");
        let (home, data_dir) = resolve_login_dirs(&project)?;
        ensure_cli_installed()?;
        Ok(build_auth_command(&project, &home, &data_dir))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;

    #[test]
    fn cached_verdict_probes_once_within_the_ttl() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let project = "cached_verdict_probes_once_within_the_ttl";
        let ttl = std::time::Duration::from_secs(10);

        let first = cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();
        let second = cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(first, Some(true));
        assert_eq!(second, Some(true));
    }

    #[test]
    fn cached_verdict_probes_again_after_the_ttl() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let project = "cached_verdict_probes_again_after_the_ttl";
        let ttl = std::time::Duration::from_millis(50);

        cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(80));
        cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn cached_verdict_does_not_cache_errors() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let project = "cached_verdict_does_not_cache_errors";
        let ttl = std::time::Duration::from_secs(10);

        let first = cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("boom".to_string())
        });
        let second = cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(false))
        })
        .unwrap();

        assert!(first.is_err());
        assert_eq!(second, Some(false));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn invalidating_a_project_forces_the_next_probe() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let project = "invalidating_a_project_forces_the_next_probe";
        let ttl = std::time::Duration::from_secs(10);

        cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();
        invalidate_sign_in_verdict(project);
        cached_verdict_with(project, ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_callers_share_one_probe() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let project = "concurrent_callers_share_one_probe";
        let ttl = std::time::Duration::from_secs(10);

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let calls = std::sync::Arc::clone(&calls);
                std::thread::spawn(move || {
                    cached_verdict_with(project, ttl, || {
                        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        Ok(Some(true))
                    })
                    .unwrap()
                })
            })
            .collect();

        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(results.iter().all(|r| *r == Some(true)));
    }

    #[test]
    fn projects_have_independent_cache_entries() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let ttl = std::time::Duration::from_secs(10);

        cached_verdict_with("projects_have_independent_cache_entries_a", ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(true))
        })
        .unwrap();
        cached_verdict_with("projects_have_independent_cache_entries_b", ttl, || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(false))
        })
        .unwrap();

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn get_auth_status_waits_for_image_readiness() {
        let source = include_str!("auth_commands.rs");
        let fn_start = source
            .find("pub async fn get_auth_status(")
            .expect("get_auth_status Tauri command must exist");
        let fn_tail = &source[fn_start + 1..];
        let fn_end = fn_tail
            .find("\npub(crate) fn shell_escape_single_quoted(")
            .map(|i| fn_start + 1 + i)
            .expect("shell_escape_single_quoted must exist after get_auth_status");
        let fn_body = &source[fn_start..fn_end];

        let ensure_pos = fn_body
            .find("ensure_images_ready")
            .expect("get_auth_status must call ensure_images_ready");
        let verdict_pos = fn_body
            .find("cached_sign_in_verdict")
            .expect("get_auth_status must resolve the container sign-in verdict");
        assert!(
            ensure_pos < verdict_pos,
            "ensure_images_ready must come BEFORE the container sign-in verdict"
        );
    }

    #[test]
    fn get_auth_status_takes_the_container_verdict_not_the_provider_gated_probe() {
        let source = include_str!("auth_commands.rs");
        let fn_start = source.find("pub async fn get_auth_status(").unwrap();
        let fn_end = source[fn_start..]
            .find("#[cfg(test)]")
            .map(|i| fn_start + i)
            .unwrap_or(source.len());
        let fn_body = &source[fn_start..fn_end];
        assert!(
            fn_body.contains("cached_sign_in_verdict"),
            "oauth_sign_in must be resolved from the container sign-in verdict"
        );
        assert!(
            !fn_body.contains("check_claude_auth"),
            "oauth_sign_in must not come from the provider-gated check_claude_auth"
        );
    }

    #[test]
    fn get_auth_status_takes_the_verdict_through_the_coalescing_cache() {
        let source = include_str!("auth_commands.rs");
        let fn_start = source.find("pub async fn get_auth_status(").unwrap();
        let fn_end = source[fn_start..]
            .find("\npub(crate) fn cached_sign_in_verdict(")
            .map(|i| fn_start + i)
            .expect("cached_sign_in_verdict must exist after get_auth_status");
        let fn_body = &source[fn_start..fn_end];
        assert!(
            fn_body.contains("cached_sign_in_verdict("),
            "get_auth_status must resolve the verdict through the coalescing cache"
        );
        assert!(
            !fn_body.contains("claude_sign_in_verdict("),
            "get_auth_status must not call the raw container probe directly"
        );
    }

    #[test]
    fn get_auth_status_derives_provider_configured_from_is_unconfigured() {
        let source = include_str!("auth_commands.rs");
        let fn_start = source
            .find("pub async fn get_auth_status(")
            .expect("get_auth_status Tauri command must exist");
        let fn_tail = &source[fn_start + 1..];
        let fn_end = fn_tail
            .find("\npub(crate) fn shell_escape_single_quoted(")
            .map(|i| fn_start + 1 + i)
            .expect("shell_escape_single_quoted must exist after get_auth_status");
        let fn_body = &source[fn_start..fn_end];
        assert!(
            fn_body.contains("!migrated.is_unconfigured()"),
            "get_auth_status must derive provider_configured from the SSOT is_unconfigured gate"
        );
        assert!(
            fn_body.contains("migrated_llm_for"),
            "provider_configured must evaluate a migrated shape, not the raw stored config"
        );
        assert!(
            fn_body.contains("provider_configured,"),
            "get_auth_status must return the provider_configured field"
        );
    }

    #[test]
    fn get_auth_status_feeds_from_flags_via_oauth_sign_in_from() {
        let source = include_str!("auth_commands.rs");
        let fn_start = source
            .find("pub async fn get_auth_status(")
            .expect("get_auth_status Tauri command must exist");
        let fn_tail = &source[fn_start + 1..];
        let fn_end = fn_tail
            .find("// ── CLI auth command generation")
            .map(|i| fn_start + 1 + i)
            .unwrap_or(source.len());
        let fn_body = &source[fn_start..fn_end];
        assert!(
            fn_body.contains("oauth_sign_in_from("),
            "get_auth_status must derive oauth_sign_in via oauth_sign_in_from"
        );
    }

    #[test]
    fn get_auth_status_never_parses_the_credentials_file() {
        let source = include_str!("auth_commands.rs");
        let fn_start = source
            .find("pub async fn get_auth_status(")
            .expect("get_auth_status Tauri command must exist");
        let fn_tail = &source[fn_start + 1..];
        let fn_end = fn_tail
            .find("// ── CLI auth command generation")
            .map(|i| fn_start + 1 + i)
            .unwrap_or(source.len());
        let fn_body = &source[fn_start..fn_end];
        assert!(
            fn_body.contains("has_anthropic_oauth_credentials"),
            "get_auth_status must read the credentials-file evidence via the SSOT helper"
        );
        assert!(
            !fn_body.contains(".credentials.json"),
            "get_auth_status must never hand-parse the credentials file"
        );
        assert!(
            !fn_body.contains("serde_json"),
            "get_auth_status must never read the credentials file's contents"
        );
    }

    #[test]
    fn oauth_sign_in_from_covers_every_table_row() {
        assert_eq!(
            oauth_sign_in_from(true, Some(true), false),
            OauthSignIn::Verified
        );
        assert_eq!(
            oauth_sign_in_from(true, Some(true), true),
            OauthSignIn::Verified
        );
        assert_eq!(
            oauth_sign_in_from(true, Some(false), false),
            OauthSignIn::None
        );
        assert_eq!(
            oauth_sign_in_from(true, Some(false), true),
            OauthSignIn::None
        );
        assert_eq!(
            oauth_sign_in_from(true, None, true),
            OauthSignIn::SavedUnverified
        );
        assert_eq!(oauth_sign_in_from(true, None, false), OauthSignIn::None);

        for verdict in [Some(true), Some(false), None] {
            assert_eq!(
                oauth_sign_in_from(false, verdict, true),
                OauthSignIn::SavedUnverified,
                "verdict={verdict:?}"
            );
            assert_eq!(
                oauth_sign_in_from(false, verdict, false),
                OauthSignIn::None,
                "verdict={verdict:?}"
            );
        }
    }

    #[test]
    fn provider_configured_is_false_for_fresh_llm_default() {
        let user_config = speedwave_runtime::api::settings::ProjectSettings {
            claude: Some(speedwave_runtime::api::config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(speedwave_runtime::api::config::LlmConfig::default()),
            }),
            ..Default::default()
        };
        let migrated = migrated_llm_for(
            &user_config,
            speedwave_runtime::api::config::AnthropicEvidence::None,
        );
        let provider_configured = !migrated.is_unconfigured();
        assert!(
            !provider_configured,
            "a never-touched LlmConfig::default() must read as not configured"
        );
    }

    #[test]
    fn provider_configured_is_true_once_active_provider_resolves() {
        let mut llm = speedwave_runtime::api::config::LlmConfig::default();
        assert!(llm.set_active_to_anthropic());
        let user_config = speedwave_runtime::api::settings::ProjectSettings {
            claude: Some(speedwave_runtime::api::config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(llm),
            }),
            ..Default::default()
        };
        let migrated = migrated_llm_for(
            &user_config,
            speedwave_runtime::api::config::AnthropicEvidence::None,
        );
        let provider_configured = !migrated.is_unconfigured();
        assert!(provider_configured);
    }

    #[test]
    fn provider_configured_is_false_when_claude_override_absent() {
        let user_config = speedwave_runtime::api::settings::ProjectSettings {
            claude: None,
            ..Default::default()
        };
        let migrated = migrated_llm_for(
            &user_config,
            speedwave_runtime::api::config::AnthropicEvidence::None,
        );
        let provider_configured = !migrated.is_unconfigured();
        assert!(!provider_configured);
    }

    #[test]
    fn under_the_llm_policy_a_stored_openrouter_project_has_no_configured_provider() {
        use speedwave_runtime::api::config::{
            ClaudeOverrides, LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind,
            LLM_SCHEMA_VERSION,
        };
        use speedwave_runtime::api::settings::ProjectSettings;
        let llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "openrouter".to_string(),
                kind: LlmProviderKind::OpenRouter,
                base_url: None,
                model: Some("vendor/model".to_string()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "openrouter".to_string(),
                model: None,
            }),
            ..Default::default()
        };
        let mut user_config = ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(llm),
            }),
            ..Default::default()
        };
        let data_dir = tempfile::tempdir().unwrap();
        let evidence =
            speedwave_runtime::api::config::AnthropicEvidence::detect_in(data_dir.path(), "proj");
        assert!(!migrated_llm_for(&user_config, evidence).is_unconfigured());
        let policy = crate::llm_cmd::test_support::llm_egress_policy();

        speedwave_runtime::api::llm_policy::restrict_settings(&mut user_config, &policy);

        let evidence =
            speedwave_runtime::api::config::AnthropicEvidence::detect_in(data_dir.path(), "proj");
        assert!(migrated_llm_for(&user_config, evidence).is_unconfigured());
    }

    #[test]
    fn migrated_llm_for_reads_configured_for_legacy_v1_with_api_key() {
        let user_config = speedwave_runtime::api::settings::ProjectSettings {
            claude: Some(speedwave_runtime::api::config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(speedwave_runtime::api::config::LlmConfig {
                    provider: Some("anthropic".to_string()),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let migrated = migrated_llm_for(
            &user_config,
            speedwave_runtime::api::config::AnthropicEvidence::ApiKey,
        );
        let provider_configured = !migrated.is_unconfigured();
        assert!(provider_configured);
    }

    #[test]
    fn blockless_project_with_oauth_evidence_reads_configured() {
        let user_config = speedwave_runtime::api::settings::ProjectSettings {
            claude: None,
            ..Default::default()
        };
        let migrated = migrated_llm_for(
            &user_config,
            speedwave_runtime::api::config::AnthropicEvidence::Oauth,
        );
        assert!(!migrated.is_unconfigured());
        let entry = migrated.active_provider().expect("active entry");
        assert_eq!(entry.id, "anthropic");
        assert!(!entry.has_api_key);
    }

    #[test]
    fn migrated_llm_for_reconciles_legacy_v1_raw_contradiction() {
        let user_config = speedwave_runtime::api::settings::ProjectSettings {
            claude: Some(speedwave_runtime::api::config::ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(speedwave_runtime::api::config::LlmConfig {
                    provider: Some("anthropic".to_string()),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };

        let needs_anthropic_auth = speedwave_runtime::api::harness::needs_login(
            speedwave_runtime::api::harness::claude_code(),
            &user_config,
        );
        assert!(needs_anthropic_auth, "legacy v1 anthropic needs OAuth");

        let migrated = migrated_llm_for(
            &user_config,
            speedwave_runtime::api::config::AnthropicEvidence::None,
        );
        let provider_configured = !migrated.is_unconfigured();
        assert!(
            provider_configured,
            "a legacy v1 anthropic config must read as configured once migrated, \
             matching needs_anthropic_auth's already-correct 'true'"
        );
    }

    #[test]
    fn shell_escape_no_quotes() {
        assert_eq!(shell_escape_single_quoted("hello"), "hello");
    }

    #[test]
    fn shell_escape_with_single_quote() {
        assert_eq!(shell_escape_single_quoted("it's"), "it'\\''s");
    }

    #[test]
    fn shell_escape_multiple_quotes() {
        assert_eq!(shell_escape_single_quoted("a'b'c"), "a'\\''b'\\''c");
    }

    #[test]
    fn shell_escape_empty_string() {
        assert_eq!(shell_escape_single_quoted(""), "");
    }

    #[test]
    fn login_command_runs_the_instance_cli_without_env_or_cd() {
        let home = std::path::Path::new("/Users/test");
        for (dir, cli) in [
            (".speedwave", "speedwave"),
            (".speedwave-dev", "speedwave-dev"),
        ] {
            let cmd = build_auth_command_for_platform("myproj", home, &home.join(dir), false);
            assert_eq!(
                cmd,
                format!("'/Users/test/.local/bin/{cli}' login --project 'myproj'")
            );
        }
    }

    #[test]
    fn login_command_cli_resolves_its_own_data_dir() {
        let home = std::path::Path::new("/Users/test");
        for dir in [".speedwave", ".speedwave-dev", ".speedwave-ss989"] {
            let data_dir = home.join(dir);
            let cmd = build_auth_command_for_platform("p", home, &data_dir, false);
            let cli = cmd
                .strip_prefix('\'')
                .and_then(|rest| rest.split_once('\''))
                .map(|(cli, _)| cli)
                .expect("command starts with a quoted CLI path");
            assert_eq!(
                speedwave_runtime::api::consts::data_dir_from_cli_exe(
                    false,
                    std::path::Path::new(cli),
                    home
                ),
                Some(data_dir),
                "the CLI in {cmd} must pick its data dir without SPEEDWAVE_DATA_DIR"
            );
        }
    }

    #[test]
    fn login_command_escapes_single_quotes() {
        let home = std::path::Path::new("/Users/O'Brien");
        let cmd =
            build_auth_command_for_platform("weird'name", home, &home.join(".speedwave"), false);
        assert_eq!(
            cmd,
            r"'/Users/O'\''Brien/.local/bin/speedwave' login --project 'weird'\''name'"
        );
    }

    #[test]
    fn login_command_windows_runs_the_instance_cli_without_env_or_location() {
        let home = std::path::Path::new(r"C:\Users\test");
        let cmd = build_auth_command_for_platform(
            "myproj",
            home,
            std::path::Path::new(r"C:\Users\test\.speedwave-dev"),
            true,
        );
        assert_eq!(
            cmd,
            r"& 'C:\Users\test\.speedwave-dev\bin\speedwave-dev.exe' login --project 'myproj'"
        );
    }

    #[test]
    fn login_command_windows_strips_extended_length_prefix_issue_612() {
        let cmd = build_auth_command_for_platform(
            "p",
            std::path::Path::new(r"C:\Users\test"),
            std::path::Path::new(r"\\?\C:\Users\test\.speedwave"),
            true,
        );
        assert_eq!(
            cmd,
            r"& 'C:\Users\test\.speedwave\bin\speedwave.exe' login --project 'p'"
        );
    }

    #[test]
    fn login_command_windows_escapes_single_quotes() {
        let cmd = build_auth_command_for_platform(
            "weird'name",
            std::path::Path::new(r"C:\Users\O'Brien"),
            std::path::Path::new(r"C:\Users\O'Brien\.speedwave"),
            true,
        );
        assert_eq!(
            cmd,
            r"& 'C:\Users\O''Brien\.speedwave\bin\speedwave.exe' login --project 'weird''name'"
        );
    }

    #[test]
    fn strip_prefix_uppercase_drive() {
        assert_eq!(
            strip_windows_extended_length_prefix(r"\\?\C:\Users\dev"),
            r"C:\Users\dev"
        );
    }

    #[test]
    fn strip_prefix_lowercase_drive() {
        assert_eq!(
            strip_windows_extended_length_prefix(r"\\?\d:\temp\proj"),
            r"d:\temp\proj"
        );
    }

    #[test]
    fn strip_prefix_forward_slash_separator() {
        assert_eq!(
            strip_windows_extended_length_prefix(r"\\?\C:/Users/dev"),
            r"C:/Users/dev"
        );
    }

    #[test]
    fn strip_prefix_already_stripped() {
        assert_eq!(
            strip_windows_extended_length_prefix(r"C:\Users\dev"),
            r"C:\Users\dev"
        );
    }

    #[test]
    fn strip_prefix_unc_path() {
        assert_eq!(
            strip_windows_extended_length_prefix(r"\\server\share"),
            r"\\server\share"
        );
    }

    #[test]
    fn strip_prefix_unc_extended_length() {
        assert_eq!(
            strip_windows_extended_length_prefix(r"\\?\UNC\server\share"),
            r"\\?\UNC\server\share"
        );
    }

    #[test]
    fn strip_prefix_posix_path() {
        assert_eq!(
            strip_windows_extended_length_prefix("/Users/dev"),
            "/Users/dev"
        );
    }

    #[test]
    fn strip_prefix_empty_string() {
        assert_eq!(strip_windows_extended_length_prefix(""), "");
    }

    #[test]
    fn strip_prefix_too_short() {
        assert_eq!(strip_windows_extended_length_prefix(r"\\?\"), r"\\?\");
    }

    #[test]
    fn strip_prefix_bare_drive_no_separator() {
        assert_eq!(strip_windows_extended_length_prefix(r"\\?\C:"), r"\\?\C:");
    }

    #[test]
    fn strip_prefix_unicode_no_crash() {
        let s = "プロジェクト";
        assert_eq!(strip_windows_extended_length_prefix(s), s);
    }

    #[test]
    fn ps_escape_no_quotes() {
        assert_eq!(ps_escape_single_quoted("hello"), "hello");
    }

    #[test]
    fn ps_escape_single_quote() {
        assert_eq!(ps_escape_single_quoted("it's"), "it''s");
    }

    #[test]
    fn ps_escape_multiple_quotes() {
        assert_eq!(ps_escape_single_quoted("a'b'c"), "a''b''c");
    }

    #[test]
    fn ps_escape_empty_string() {
        assert_eq!(ps_escape_single_quoted(""), "");
    }

    #[test]
    fn ps_escape_unicode_preserved() {
        assert_eq!(ps_escape_single_quoted("プロジェクト"), "プロジェクト");
    }

    #[test]
    fn cli_presence_gate_rejects_missing_and_accepts_existing() {
        let tmp = tempfile::tempdir().expect("tempdir");

        let missing = tmp.path().join("nope").join("speedwave");
        let err = super::ensure_cli_installed_at(&missing).expect_err("missing path must reject");
        assert!(err.contains("CLI not installed at"));
        assert!(err.contains(&missing.display().to_string()));
        assert!(err.contains("reopen the Speedwave app"));

        let present = tmp.path().join("speedwave");
        std::fs::write(&present, b"bin").expect("write");
        assert!(super::ensure_cli_installed_at(&present).is_ok());
    }

    #[test]
    fn auth_status_response_serializes_all_fields() {
        let resp = crate::types::AuthStatusResponse::from_flags(
            true, // api_key_configured
            crate::types::OauthSignIn::None,
            true,  // needs_anthropic_auth
            false, // provider_configured
        );
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["api_key_configured"], true);
        assert_eq!(json["oauth_authenticated"], false);
        assert_eq!(json["oauth_sign_in"], "none");
        assert_eq!(json["needs_anthropic_auth"], true);
        assert_eq!(json["provider_configured"], false);
        assert_eq!(json["status"], "no_provider");
    }

    #[test]
    fn auth_status_response_status_ready_wire_string() {
        let resp = crate::types::AuthStatusResponse::from_flags(
            true,
            crate::types::OauthSignIn::None,
            true,
            true,
        );
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["status"], "ready");
    }

    #[test]
    fn auth_status_response_status_auth_required_wire_string() {
        let resp = crate::types::AuthStatusResponse::from_flags(
            false,
            crate::types::OauthSignIn::None,
            true,
            true,
        );
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["status"], "auth_required");
    }
}
