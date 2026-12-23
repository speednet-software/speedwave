#[cfg(target_os = "windows")]
pub use windows_impl::ensure_firewall_rule;

/// Ensures the Windows firewall rules.
#[cfg(not(target_os = "windows"))]
pub fn ensure_firewall_rule() {}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{classify_ensure_exit, collect_listener_programs, EnsureOutcome};
    use crate::binary::system_powershell_path;
    use crate::bundle::resolve_bundled_windows_script;
    use std::sync::Once;

    static FIREWALL_RULE_ONCE: Once = Once::new();

    /// Ensures the Windows firewall rules.
    pub fn ensure_firewall_rule() {
        FIREWALL_RULE_ONCE.call_once(ensure_firewall_rule_inner);
    }

    fn ensure_firewall_rule_inner() {
        let Some(script) = resolve_bundled_windows_script("firewall.ps1") else {
            log::warn!("firewall.ps1 not found in bundle — skipping (WDF prompts may appear)");
            return;
        };
        let programs = host_listener_programs();

        match run_firewall_mode(&script, "ensure", &programs) {
            EnsureOutcome::Ready => log::info!("firewall rules present"),
            EnsureOutcome::Failed => {
                log::warn!("firewall ensure failed (non-fatal) — will retry next launch")
            }
            EnsureOutcome::Skipped => {
                log::warn!("firewall ensure could not run (non-fatal) — will retry next launch")
            }
            EnsureOutcome::NeedsElevation => elevate_when_interactive(&script, &programs),
        }
    }

    fn host_listener_programs() -> Vec<String> {
        let exe = std::env::current_exe().ok();
        let installed_cli = crate::consts::cli_install_path().map(std::path::PathBuf::from);
        let programs =
            collect_listener_programs(exe.as_deref(), installed_cli.as_deref(), |p| p.is_file());
        for missing in &programs.missing {
            log::warn!("{} not found — skipping its allow rule", missing.display());
        }
        programs.listed
    }

    fn elevate_when_interactive(script: &std::path::Path, programs: &[String]) {
        if is_interactive_session() {
            attempt_elevated_install(script, programs);
        } else {
            log::warn!("firewall rules missing and session non-interactive — skipping elevation");
        }
    }

    fn attempt_elevated_install(script: &std::path::Path, programs: &[String]) {
        let powershell = system_powershell_path();
        let mut args = vec![
            "'-NoProfile'".to_string(),
            "'-NonInteractive'".to_string(),
            "'-ExecutionPolicy'".to_string(),
            "'Bypass'".to_string(),
            "'-File'".to_string(),
            ps_quote(&script.to_string_lossy()),
            "'-Mode'".to_string(),
            "'install-elevated'".to_string(),
        ];
        if !programs.is_empty() {
            args.push("'-Programs'".to_string());
            args.push(ps_quote(&programs.join(";")));
        }
        let inner = format!(
            "try {{ Start-Process -FilePath {ps} -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ErrorAction Stop -ArgumentList @({argv}) | Out-Null; exit 0 }} catch {{ exit 10 }}",
            ps = ps_quote(&powershell.to_string_lossy()),
            argv = args.join(","),
        );
        let result = crate::binary::system_command(&powershell.to_string_lossy())
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"])
            .arg(&inner)
            .status();
        match result.map(|s| s.code()) {
            Ok(Some(0)) => {
                if matches!(
                    run_firewall_mode(script, "ensure", programs),
                    EnsureOutcome::Ready
                ) {
                    log::info!("firewall rules created via elevation");
                } else {
                    log::warn!(
                        "firewall elevation ran but rules still missing — will retry next launch"
                    );
                }
            }
            Ok(Some(10)) => {
                log::warn!("firewall UAC declined — WDF prompts may appear until granted")
            }
            Ok(other) => {
                log::warn!("firewall elevation launcher exited {other:?} (non-fatal) — will retry next launch")
            }
            Err(e) => log::warn!("firewall elevation spawn failed (non-fatal): {e}"),
        }
    }

    fn run_firewall_mode(
        script: &std::path::Path,
        mode: &str,
        programs: &[String],
    ) -> EnsureOutcome {
        let powershell = system_powershell_path();
        let mut cmd = crate::binary::system_command(&powershell.to_string_lossy());
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .args(["-Mode", mode]);
        if !programs.is_empty() {
            cmd.arg("-Programs").arg(programs.join(";"));
        }
        match cmd.status() {
            Ok(status) => classify_ensure_exit(status.code()),
            Err(e) => {
                log::warn!("firewall spawn failed (non-fatal): {e}");
                EnsureOutcome::Skipped
            }
        }
    }

    fn ps_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "''"))
    }

    fn is_interactive_session() -> bool {
        std::env::var_os("SESSIONNAME").is_some()
    }
}

#[cfg(any(target_os = "windows", test))]
struct ListenerPrograms {
    listed: Vec<String>,
    missing: Vec<std::path::PathBuf>,
}

#[cfg(any(target_os = "windows", test))]
fn collect_listener_programs(
    exe: Option<&std::path::Path>,
    installed_cli: Option<&std::path::Path>,
    is_file: impl Fn(&std::path::Path) -> bool,
) -> ListenerPrograms {
    let mut programs = ListenerPrograms {
        listed: Vec::new(),
        missing: Vec::new(),
    };
    if let Some(exe) = exe {
        programs.listed.push(exe.to_string_lossy().into_owned());
        if let Some(dir) = exe.parent() {
            let node = dir.join(crate::consts::NODEJS_SUBDIR).join("node.exe");
            if is_file(&node) {
                programs.listed.push(node.to_string_lossy().into_owned());
            } else {
                programs.missing.push(node);
            }
        }
    }
    let unlisted_cli = installed_cli.filter(|cli| {
        let cli_text = cli.to_string_lossy();
        !programs
            .listed
            .iter()
            .any(|listed| listed.eq_ignore_ascii_case(&cli_text))
    });
    if let Some(cli) = unlisted_cli {
        if is_file(cli) {
            programs.listed.push(cli.to_string_lossy().into_owned());
        } else {
            programs.missing.push(cli.to_path_buf());
        }
    }
    programs
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnsureOutcome {
    Ready,
    NeedsElevation,
    Failed,
    Skipped,
}

#[cfg(any(target_os = "windows", test))]
fn classify_ensure_exit(code: Option<i32>) -> EnsureOutcome {
    match code {
        Some(0) => EnsureOutcome::Ready,
        Some(3) => EnsureOutcome::NeedsElevation,
        Some(_) => EnsureOutcome::Failed,
        None => EnsureOutcome::Skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[String]) -> Vec<&str> {
        list.iter().map(String::as_str).collect()
    }

    fn node_beside(dir: &str) -> String {
        std::path::Path::new(dir)
            .join(crate::consts::NODEJS_SUBDIR)
            .join("node.exe")
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn programs_list_the_exe_node_and_the_installed_cli_when_they_exist() {
        let exe = std::path::Path::new("/app/speedwave-desktop.exe");
        let cli = std::path::Path::new("/data/bin/speedwave.exe");

        let programs = collect_listener_programs(Some(exe), Some(cli), |_| true);

        let node = node_beside("/app");
        assert_eq!(
            paths(&programs.listed),
            [
                "/app/speedwave-desktop.exe",
                node.as_str(),
                "/data/bin/speedwave.exe"
            ]
        );
        assert!(programs.missing.is_empty());
    }

    #[test]
    fn a_missing_installed_cli_is_reported_not_listed() {
        let exe = std::path::Path::new("/app/speedwave-desktop.exe");
        let cli = std::path::Path::new("/data/bin/speedwave.exe");

        let programs = collect_listener_programs(Some(exe), Some(cli), |p| p != cli);

        let node = node_beside("/app");
        assert_eq!(
            paths(&programs.listed),
            ["/app/speedwave-desktop.exe", node.as_str()]
        );
        assert_eq!(programs.missing, [cli.to_path_buf()]);
    }

    #[test]
    fn the_installed_cli_is_not_listed_twice_when_it_is_the_current_exe() {
        let exe = std::path::Path::new("/data/bin/speedwave.exe");
        let same_in_other_case = std::path::Path::new("/DATA/bin/Speedwave.exe");

        let programs = collect_listener_programs(Some(exe), Some(same_in_other_case), |_| true);

        let node = node_beside("/data/bin");
        assert_eq!(
            paths(&programs.listed),
            ["/data/bin/speedwave.exe", node.as_str()]
        );
    }

    #[test]
    fn without_a_current_exe_only_the_installed_cli_is_listed() {
        let cli = std::path::Path::new("/data/bin/speedwave.exe");

        let programs = collect_listener_programs(None, Some(cli), |_| true);

        assert_eq!(paths(&programs.listed), ["/data/bin/speedwave.exe"]);
    }

    #[test]
    fn classify_exit_zero_is_ready() {
        assert_eq!(classify_ensure_exit(Some(0)), EnsureOutcome::Ready);
    }

    #[test]
    fn classify_exit_three_is_needs_elevation() {
        assert_eq!(classify_ensure_exit(Some(3)), EnsureOutcome::NeedsElevation);
    }

    #[test]
    fn classify_other_nonzero_is_failed() {
        assert_eq!(classify_ensure_exit(Some(2)), EnsureOutcome::Failed);
        assert_eq!(classify_ensure_exit(Some(1)), EnsureOutcome::Failed);
    }

    #[test]
    fn classify_no_code_is_skipped() {
        assert_eq!(classify_ensure_exit(None), EnsureOutcome::Skipped);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn ensure_firewall_rule_is_noop_off_windows() {
        ensure_firewall_rule();
    }
}
