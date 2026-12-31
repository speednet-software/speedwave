use crate::types::{check_project, ProviderReadiness, SignIn};

use super::setup_wizard;
use speedwave_runtime::api::settings;
use speedwave_runtime::api::{llm_configurations, llm_selection};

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
pub(crate) async fn get_provider_readiness(project: String) -> Result<ProviderReadiness, String> {
    check_project(&project)?;
    tokio::task::spawn_blocking(move || {
        crate::containers_cmd::ensure_images_ready()?;
        llm_selection::has_configuration(&project)
            .map(ProviderReadiness::of)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn get_sign_in(
    project: String,
    configuration_id: String,
) -> Result<SignIn, String> {
    check_project(&project)?;
    tokio::task::spawn_blocking(move || {
        crate::containers_cmd::ensure_images_ready()?;
        let configuration = llm_configurations::configuration(&project, &configuration_id)
            .map_err(|e| e.to_string())?;
        sign_in_of(configuration.can_sign_in, || {
            cached_sign_in_verdict(&project)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn cached_sign_in_verdict(project: &str) -> Result<Option<bool>, String> {
    cached_verdict_with(project, SIGN_IN_VERDICT_TTL, || {
        setup_wizard::claude_sign_in_verdict(project).map_err(|e| e.to_string())
    })
}

fn sign_in_of(
    signs_in: bool,
    verdict: impl FnOnce() -> Result<Option<bool>, String>,
) -> Result<SignIn, String> {
    if signs_in {
        verdict().map(|verdict| match verdict {
            Some(true) => SignIn::SignedIn,
            Some(false) => SignIn::SignedOut,
            None => SignIn::Unknown,
        })
    } else {
        Ok(SignIn::NotNeeded)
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
    fn the_sign_in_of_a_configuration_is_the_verdict_of_the_harness() {
        for (verdict, expected) in [
            (Some(true), SignIn::SignedIn),
            (Some(false), SignIn::SignedOut),
            (None, SignIn::Unknown),
        ] {
            assert_eq!(sign_in_of(true, || Ok(verdict)), Ok(expected));
        }
        assert_eq!(
            sign_in_of(true, || Err("no engine".to_string())),
            Err("no engine".to_string())
        );
    }

    #[test]
    fn a_configuration_nobody_signs_in_to_is_never_probed() {
        assert_eq!(
            sign_in_of(false, || panic!("probed")),
            Ok(SignIn::NotNeeded)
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
}
