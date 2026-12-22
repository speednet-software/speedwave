#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnsureOutcome {
    Ready,
    NeedsElevation,
    Failed,
    Skipped,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn classify_ensure_exit(code: Option<i32>) -> EnsureOutcome {
    match code {
        Some(0) => EnsureOutcome::Ready,
        Some(3) => EnsureOutcome::NeedsElevation,
        Some(_) => EnsureOutcome::Failed,
        None => EnsureOutcome::Skipped,
    }
}

#[cfg(target_os = "windows")]
pub use windows_impl::ensure_firewall_rule;

/// Ensures the Windows firewall rules the host listeners need; a no-op elsewhere.
/// Ensures the Windows firewall rules the host listeners need; a no-op elsewhere.
#[cfg(not(target_os = "windows"))]
pub fn ensure_firewall_rule() {}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{classify_ensure_exit, EnsureOutcome};
    use crate::binary::system_powershell_path;
    use crate::bundle::resolve_bundled_windows_script;
    use std::sync::Once;

    static FIREWALL_RULE_ONCE: Once = Once::new();

    /// Ensures the Windows firewall rules the host listeners need.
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
            EnsureOutcome::NeedsElevation => {
                if !is_interactive_session() {
                    log::warn!(
                        "firewall rules missing and session non-interactive — skipping elevation"
                    );
                    return;
                }
                attempt_elevated_install(&script, &programs);
            }
        }
    }

    fn host_listener_programs() -> Vec<String> {
        let mut progs = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            progs.push(exe.to_string_lossy().into_owned());
            if let Some(dir) = exe.parent() {
                let node = dir.join(crate::consts::NODEJS_SUBDIR).join("node.exe");
                if node.is_file() {
                    progs.push(node.to_string_lossy().into_owned());
                } else {
                    log::warn!(
                        "bundled node.exe not found at {} — skipping its allow rule",
                        node.display()
                    );
                }
            }
        }
        progs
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

#[cfg(test)]
mod tests {
    use super::*;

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
