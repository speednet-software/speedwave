#[cfg(any(target_os = "windows", test))]
use super::{CommandRunner, ContainerRuntime, RealRunner};
use crate::consts;
#[cfg(any(target_os = "windows", test))]
use serde_json::Value;
use std::path::Path;
#[cfg(any(target_os = "windows", test))]
use std::path::PathBuf;
#[cfg(any(target_os = "windows", test))]
use std::process::Command;

/// Decodes raw `wsl.exe` output (UTF-16LE with/without BOM, falling back to UTF-8).
/// `wsl.exe --list` defaults to UTF-16LE on Windows.
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        let has_null_high_bytes = bytes.iter().skip(1).step_by(2).any(|&b| b == 0x00);
        if has_null_high_bytes {
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let decoded = String::from_utf16_lossy(&u16s);
            if !decoded.contains('\u{FFFD}')
                && decoded
                    .chars()
                    .all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t')
            {
                return decoded;
            }
        }
    }
    String::from_utf8_lossy(bytes).to_string()
}

#[cfg(any(target_os = "windows", test))]
const WSL_NO_DISTRIBUTIONS_CODE: &str = "WSL_E_DEFAULT_DISTRO_NOT_FOUND";

#[cfg(any(target_os = "windows", test))]
const WSL_NO_DISTRIBUTIONS_MESSAGE: &str = "has no installed distributions";

#[cfg(any(target_os = "windows", test))]
const ROOT_SCRIPT_FILE_PREFIX: &str = "/run/speedwave-vm-exec";

const UNC_SEPARATORS: [char; 2] = ['\\', '/'];

#[cfg(any(target_os = "windows", test))]
fn lists_no_distributions(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    msg.contains(WSL_NO_DISTRIBUTIONS_CODE) || msg.contains(WSL_NO_DISTRIBUTIONS_MESSAGE)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) struct WslRuntime {
    runner: Box<dyn CommandRunner>,
    retry_delay: std::time::Duration,
    restart_ready_delay: std::time::Duration,
    distro_name: String,
}

#[cfg(any(target_os = "windows", test))]
impl Default for WslRuntime {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(target_os = "windows", test))]
impl WslRuntime {
    pub(crate) fn new() -> Self {
        Self {
            runner: Box::new(RealRunner),
            retry_delay: std::time::Duration::from_secs(consts::WSL_SERVICE_START_DELAY_SECS),
            restart_ready_delay: std::time::Duration::from_secs(
                consts::CONTAINERD_RESTART_READY_DELAY_SECS,
            ),
            distro_name: consts::wsl_distro_name().to_string(),
        }
    }

    fn distro(&self) -> &str {
        &self.distro_name
    }

    fn list_distributions(&self) -> anyhow::Result<Vec<u8>> {
        self.runner.run_raw_stdout_bounded(
            "wsl.exe",
            &["--list", "--quiet"],
            consts::VM_LIST_TIMEOUT,
        )
    }

    fn run_in_distro(&self, argv: &[&str], root: bool) -> anyhow::Result<String> {
        let remote_cmd = super::shell_quote_argv(argv);
        let mut full: Vec<&str> = vec!["-d", self.distro()];
        if root {
            full.extend(["-u", "root"]);
        }
        full.extend(["--", "sh", "-c", &remote_cmd]);
        self.runner.run("wsl.exe", &full)
    }

    fn vm_exec_command(&self, cmd: &str, args: &[&str], root: bool) -> Command {
        let argv: Vec<&str> = std::iter::once(cmd).chain(args.iter().copied()).collect();
        let remote_cmd = match (root, argv.as_slice()) {
            (true, ["sh", "-c", script, _, script_args @ ..]) => {
                base64_script_file_command(script, script_args)
            }
            _ => super::shell_quote_argv(&argv),
        };
        let mut command = crate::binary::system_command("wsl.exe");
        command.args(["-d", self.distro()]);
        if root {
            command.args(["-u", "root"]);
        }
        command.args(["--", "sh", "-c", &remote_cmd]);
        command
    }

    fn cleanup_stale_cni(&self, targets: &super::CniTargets) -> anyhow::Result<()> {
        self.run_in_distro(&["sh", "-c", &super::cni_cleanup_command(targets)], true)
            .map(|_| ())
    }

    fn cleanup_stale_name_store(&self, err: &anyhow::Error, project: &str) -> anyhow::Result<()> {
        let cmd =
            super::name_store_heal_command_in(&super::NameStoreLayout::production(), err, project);
        self.run_in_distro(&["sh", "-c", &cmd], true).map(|_| ())
    }

    fn sweep_stale_name_store(&self, project: &str) -> anyhow::Result<()> {
        let cmd = super::name_store_sweep_command_in(
            &super::NameStoreLayout::production(),
            project,
            &super::registered_compose_projects(),
        );
        self.run_in_distro(&["sh", "-c", &cmd], true).map(|_| ())
    }

    fn up_with_heal(
        &self,
        project: &str,
        compose_file: &str,
        mode: super::UpMode<'_>,
    ) -> anyhow::Result<()> {
        let up_argv = super::compose_up_argv(compose_file, project, mode);
        let rejoin_argv =
            super::compose_up_argv(compose_file, project, mode.after_task_collision());
        super::with_engine_state_heal(
            project,
            || self.run_bounded_up(&up_argv),
            || self.run_bounded_up(&rejoin_argv),
            |targets| self.cleanup_stale_cni(targets),
            |e| self.cleanup_stale_name_store(e, project),
        )
    }

    fn ensure_claude_home_writable(&self, project: &str) {
        let host = crate::claude_home::claude_home_dir(consts::data_dir(), project);
        let path = match crate::engine_path::to_engine_path(&host) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("claude-home chown skipped for '{project}': {e}");
                return;
            }
        };
        let nested = crate::engine_path::vm_path_join(&path, ".claude/ide");
        let (uid, gid) = consts::container_uid_gid();
        let uidgid = format!("{uid}:{gid}");
        let run_root = |name: &str, args: &[&str]| {
            let res = self.run_in_distro(args, true);
            if let Err(e) = &res {
                log::warn!("claude-home {name} failed for '{project}' (non-fatal): {e}");
            }
            res
        };
        let _ = run_root("mkdir", &["mkdir", "-p", &nested]);
        let owned = run_root("stat", &["stat", "-c", "%u:%g", &path, &nested]).is_ok_and(|out| {
            let lines: Vec<&str> = out.lines().map(str::trim).collect();
            lines.len() == 2 && lines.iter().all(|l| *l == uidgid)
        });
        if owned {
            return;
        }
        let _ = run_root("chown", &["chown", "-R", &uidgid, &path]);
        let _ = run_root("chmod", &["chmod", "-R", "u+rwX", &path]);
    }

    fn network_command(&self, args: &[&str]) -> anyhow::Result<String> {
        self.nerdctl_bounded(args)
    }

    fn nerdctl_bounded(&self, args: &[&str]) -> anyhow::Result<String> {
        let mut argv = vec!["nerdctl"];
        argv.extend_from_slice(args);
        let remote_cmd = super::shell_quote_argv(&argv);
        self.runner.run_bounded(
            "wsl.exe",
            &["-d", self.distro(), "--", "sh", "-c", &remote_cmd],
            consts::CONTAINER_EXEC_PROBE_TIMEOUT,
        )
    }

    fn run_root_sh(&self, command: &str) -> anyhow::Result<String> {
        let remote_cmd = super::shell_quote_argv(&["sh", "-c", command]);
        self.runner.run_bounded(
            "wsl.exe",
            &[
                "-d",
                self.distro(),
                "-u",
                "root",
                "--",
                "sh",
                "-c",
                &remote_cmd,
            ],
            consts::CONTAINER_EXEC_PROBE_TIMEOUT,
        )
    }

    fn run_bounded_up(&self, up_argv: &[String]) -> anyhow::Result<()> {
        let args: Vec<&str> = up_argv.iter().map(String::as_str).collect();
        self.run_in_distro(&args, false)
            .map(|_| ())
            .map_err(super::explain_compose_up_deadline)
    }

    fn check_service(
        &self,
        distro: &str,
        check_cmd: &[&str],
        service_name: &str,
        systemd_unit: &str,
    ) -> anyhow::Result<()> {
        let mut args = vec!["-d", distro, "--"];
        args.extend_from_slice(check_cmd);

        if self.runner.run("wsl.exe", &args).is_ok() {
            return Ok(());
        }

        let start_err = self
            .runner
            .run(
                "wsl.exe",
                &["-d", distro, "--", "systemctl", "start", systemd_unit],
            )
            .err();
        if let Some(ref e) = start_err {
            log::warn!("systemctl start {systemd_unit} failed: {e}");
        }

        let max = consts::WSL_SERVICE_CHECK_MAX_RETRIES;
        let mut last_check_err = None;

        for attempt in 1..=max {
            match self.runner.run("wsl.exe", &args) {
                Ok(_) => {
                    log::info!("{service_name} ready after {attempt} attempt(s)");
                    return Ok(());
                }
                Err(e) => {
                    last_check_err = Some(e);
                    log::info!("Waiting for {service_name} (attempt {attempt}/{max})");
                }
            }
            std::thread::sleep(self.retry_delay);
        }

        let mut msg = format!(
            "{service_name} is not running inside WSL2 distribution '{distro}' after {max} attempts."
        );
        if let Some(e) = start_err {
            msg.push_str(&format!(" systemctl start {systemd_unit}: {e}."));
        }
        if let Some(e) = last_check_err {
            msg.push_str(&format!(" Last health check: {e}."));
        }
        msg.push_str(&format!(
            " Try: wsl -d {distro} -- systemctl start {systemd_unit}"
        ));
        Err(anyhow::anyhow!(msg))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WslUncInfo {
    pub(crate) distro: String,
    pub(crate) rest: String,
}

impl WslUncInfo {
    pub(crate) fn is_runtime_distro(&self) -> bool {
        self.distro.eq_ignore_ascii_case(consts::wsl_distro_name())
    }
}

pub(crate) fn is_root_path(p: &Path) -> bool {
    use std::path::Component;
    let mut depth: i32 = 0;
    for c in p.components() {
        match c {
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => {
                depth = (depth - 1).max(0);
            }
            Component::Normal(_) => depth += 1,
        }
    }
    depth == 0
}

fn strip_unc_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let separator = |i: usize| matches!(bytes.get(i), Some(b'\\' | b'/'));
    if bytes.len() >= 8
        && separator(0)
        && separator(1)
        && bytes[2] == b'?'
        && separator(3)
        && bytes[4].eq_ignore_ascii_case(&b'U')
        && bytes[5].eq_ignore_ascii_case(&b'N')
        && bytes[6].eq_ignore_ascii_case(&b'C')
        && separator(7)
    {
        return Some(&s[8..]);
    }
    (separator(0) && separator(1)).then(|| &s[2..])
}

fn is_wsl_server(server: &str) -> bool {
    server.eq_ignore_ascii_case("wsl.localhost") || server.eq_ignore_ascii_case("wsl$")
}

/// Whether `path` is a WSL UNC path.
pub fn is_wsl_unc(path: &Path) -> bool {
    is_wsl_unc_path(&path.to_string_lossy()).is_some()
}

pub(crate) fn is_wsl_unc_path(s: &str) -> Option<WslUncInfo> {
    let after_double_backslash = strip_unc_prefix(s)?;

    let mut parts = after_double_backslash.splitn(3, UNC_SEPARATORS);
    let server = parts.next()?;
    let distro = parts.next()?;

    if !is_wsl_server(server) {
        return None;
    }

    if distro.is_empty() {
        return None;
    }

    let rest = parts.next().unwrap_or("").replace('\\', "/");
    let rest = rest.trim_end_matches('/').to_string();

    Some(WslUncInfo {
        distro: distro.to_string(),
        rest,
    })
}

#[cfg(any(target_os = "windows", test))]
fn looks_like_wsl_unc_prefix(s: &str) -> bool {
    match strip_unc_prefix(s) {
        Some(rest) => {
            let server = rest.split(UNC_SEPARATORS).next().unwrap_or("");
            is_wsl_server(server)
        }
        None => false,
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_to_wsl_path(path: &Path) -> anyhow::Result<PathBuf> {
    let s = path.to_string_lossy();
    let bytes = s.as_bytes();

    if bytes.len() >= 6
        && bytes[0] == b'\\'
        && bytes[1] == b'\\'
        && bytes[2] == b'?'
        && bytes[3] == b'\\'
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
    {
        return windows_to_wsl_path(Path::new(&s[4..]));
    }

    if let Some(info) = is_wsl_unc_path(&s) {
        if info.is_runtime_distro() {
            return Ok(PathBuf::from(format!("/{}", info.rest)));
        }
        anyhow::bail!(consts::wsl_other_distro_msg(&info.distro));
    }

    if looks_like_wsl_unc_prefix(&s) {
        anyhow::bail!(
            "Malformed WSL UNC path '{}': expected \\\\wsl.localhost\\<distro>\\<path> or \
             \\\\wsl$\\<distro>\\<path>. The distribution name is missing.",
            s
        );
    }

    if bytes.len() >= 2 && bytes[0] == b'\\' && bytes[1] == b'\\' {
        anyhow::bail!(
            "Network UNC path '{}' is not supported. Move your project under a drive-letter path \
             (e.g. C:\\Users\\...) or copy it into the Speedwave WSL distribution \
             (\\\\wsl.localhost\\{}\\projects\\...).",
            s,
            consts::wsl_distro_name()
        );
    }

    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = s[3..].replace('\\', "/");
        return Ok(PathBuf::from(format!("/mnt/{}/{}", drive, rest)));
    }

    Ok(path.to_path_buf())
}

#[cfg(any(target_os = "windows", test))]
fn wsl_compose_file_path(project: &str) -> anyhow::Result<String> {
    let win_path = super::compose_file_path(project)?;
    let wsl_path = windows_to_wsl_path(Path::new(&win_path))?;
    Ok(wsl_path.to_string_lossy().to_string())
}

#[cfg(windows)]
const WSL_VM_PROCESS_IMAGES: [&str; 2] = ["vmmemWSL", "vmmem"];

#[cfg(windows)]
fn vm_process_resident_bytes() -> Option<u64> {
    WSL_VM_PROCESS_IMAGES
        .iter()
        .find_map(|image| crate::host_memory::resident_bytes_of_image(image))
}

#[cfg(not(windows))]
fn vm_process_resident_bytes() -> Option<u64> {
    None
}

#[cfg(any(target_os = "windows", test))]
impl ContainerRuntime for WslRuntime {
    fn compose_up(&self, project: &str) -> anyhow::Result<()> {
        let compose_file = wsl_compose_file_path(project)?;
        self.ensure_claude_home_writable(project);
        let result = self.up_with_heal(project, &compose_file, super::UpMode::Diverged);
        self.ensure_claude_home_writable(project);
        result
    }

    fn compose_down(&self, project: &str) -> anyhow::Result<()> {
        let distro = self.distro();
        let compose_file = wsl_compose_file_path(project)?;
        if super::compose_down_is_noop(&super::compose_file_path(project)?) {
            log::info!("no compose.yml for '{project}' — removing leftovers without compose down");
            let nerdctl_prefix = ["-d", distro, "--", "nerdctl"];
            super::force_remove_project_containers(
                &*self.runner,
                "wsl.exe",
                project,
                &nerdctl_prefix,
            );
            super::force_remove_project_networks(
                &*self.runner,
                "wsl.exe",
                project,
                &nerdctl_prefix,
            );
            if let Err(e) = self.sweep_stale_name_store(project) {
                log::warn!("name-store sweep failed for '{project}': {e}");
            }
            return Ok(());
        }
        let remote = super::shell_quote_argv(&[
            "nerdctl",
            "compose",
            "-f",
            &compose_file,
            "-p",
            project,
            "down",
            "--remove-orphans",
        ]);
        super::compose_down_and_cleanup(
            &*self.runner,
            "wsl.exe",
            project,
            &["-d", distro, "--", "sh", "-c", &remote],
            &["-d", distro, "--", "nerdctl"],
        )
    }

    fn compose_ps(&self, project: &str) -> anyhow::Result<Vec<Value>> {
        let distro = self.distro();
        let compose_file = wsl_compose_file_path(project)?;
        let _ = distro;
        let output = self.run_in_distro(
            &[
                "nerdctl",
                "compose",
                "-f",
                &compose_file,
                "-p",
                project,
                "ps",
                "--format",
                "json",
            ],
            false,
        )?;
        Ok(super::parse_compose_ps_json(&output))
    }

    fn engine_ps_all(&self, label_filter: &str, format: &str) -> anyhow::Result<String> {
        self.nerdctl_bounded(&[
            "ps",
            "-a",
            "--no-trunc",
            "--filter",
            label_filter,
            "--format",
            format,
        ])
    }

    fn inspect_containers(&self, ids: &[String]) -> anyhow::Result<String> {
        let mut args = vec!["inspect"];
        args.extend(ids.iter().map(String::as_str));
        self.nerdctl_bounded(&args)
    }

    fn engine_stats(&self, ids: &[String]) -> anyhow::Result<String> {
        let mut args = vec![
            "stats",
            "--no-stream",
            "--no-trunc",
            "--format",
            "{{json .}}",
        ];
        args.extend(ids.iter().map(String::as_str));
        self.nerdctl_bounded(&args)
    }

    fn vm_meminfo(&self) -> anyhow::Result<String> {
        self.runner.run_bounded(
            "wsl.exe",
            &["-d", self.distro(), "--", "cat", "/proc/meminfo"],
            consts::CONTAINER_EXEC_PROBE_TIMEOUT,
        )
    }

    fn vm_host_footprint(&self) -> anyhow::Result<super::VmHostFootprint> {
        Ok(super::VmHostFootprint {
            allocated: None,
            resident: vm_process_resident_bytes(),
        })
    }

    fn compose_stop(&self, project: &str) -> anyhow::Result<()> {
        let compose_file = wsl_compose_file_path(project)?;
        self.run_in_distro(
            &[
                "nerdctl",
                "compose",
                "-f",
                &compose_file,
                "-p",
                project,
                "stop",
            ],
            false,
        )?;
        Ok(())
    }

    fn stop_container(&self, container: &str) -> anyhow::Result<()> {
        self.nerdctl_bounded(&["stop", container])?;
        Ok(())
    }

    fn container_exec(&self, container: &str, cmd: &[&str]) -> Command {
        let distro = self.distro();
        let path_env = format!("PATH={}", consts::CONTAINER_PATH);
        let term_env = super::resolved_term_env();
        let nerdctl_argv: Vec<&str> = [
            "nerdctl",
            "exec",
            "-it",
            "-e",
            term_env.as_str(),
            "-e",
            "COLORTERM=truecolor",
            "-e",
            path_env.as_str(),
            container,
        ]
        .iter()
        .copied()
        .chain(cmd.iter().copied())
        .collect();
        let remote_cmd = super::shell_quote_argv(&nerdctl_argv);

        let mut command = crate::binary::interactive_command("wsl.exe");
        command.args(["-d", distro, "--", "sh", "-c", &remote_cmd]);
        command
    }

    fn container_exec_piped(&self, container: &str, cmd: &[&str]) -> anyhow::Result<Command> {
        let distro = self.distro();
        let path_env = format!("PATH={}", consts::CONTAINER_PATH);
        let nerdctl_argv: Vec<&str> = ["nerdctl", "exec", "-i", "-e", path_env.as_str(), container]
            .iter()
            .copied()
            .chain(cmd.iter().copied())
            .collect();
        let remote_cmd = super::shell_quote_argv(&nerdctl_argv);

        let mut command = crate::binary::system_command("wsl.exe");
        command.args(["-d", distro, "--", "sh", "-c", &remote_cmd]);
        Ok(command)
    }

    fn vm_exec(
        &self,
        cmd: &str,
        args: &[&str],
        stdin: &[u8],
        timeout: std::time::Duration,
    ) -> anyhow::Result<super::VmExecOutput> {
        super::vm_exec_run(self.vm_exec_command(cmd, args, false), stdin, timeout)
    }

    fn vm_exec_as_root(
        &self,
        cmd: &str,
        args: &[&str],
        stdin: &[u8],
        timeout: std::time::Duration,
    ) -> anyhow::Result<super::VmExecOutput> {
        super::vm_exec_run(self.vm_exec_command(cmd, args, true), stdin, timeout)
    }

    fn is_available(&self) -> bool {
        let distro = self.distro();
        self.list_distributions()
            .map(|raw| {
                let output = decode_wsl_output(&raw);
                output
                    .lines()
                    .any(|line| line.trim().trim_matches('\0') == distro)
            })
            .unwrap_or(false)
    }

    fn build_image(
        &self,
        tag: &str,
        context_dir: &str,
        containerfile: &str,
        build_args: &[(&str, &str)],
    ) -> anyhow::Result<()> {
        let distro = self.distro();
        let ba_strings: Vec<String> = build_args
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect();
        let _ = distro;
        let mut args: Vec<&str> = vec!["nerdctl", "build", "-t", tag, "-f", containerfile];
        for s in &ba_strings {
            args.push("--build-arg");
            args.push(s);
        }
        args.push(context_dir);
        self.run_in_distro(&args, false)?;
        Ok(())
    }

    fn prepare_build_context(&self, build_root: &Path) -> anyhow::Result<PathBuf> {
        windows_to_wsl_path(build_root)
    }

    fn container_logs(&self, container: &str, tail: u32) -> anyhow::Result<String> {
        let distro = self.distro();
        let tail_str = tail.to_string();
        self.runner.run_with_stderr(
            "wsl.exe",
            &[
                "-d", distro, "--", "nerdctl", "logs", "--tail", &tail_str, container,
            ],
        )
    }

    fn compose_logs(&self, project: &str, tail: u32) -> anyhow::Result<String> {
        let distro = self.distro();
        let compose_file = wsl_compose_file_path(project)?;
        let tail_str = tail.to_string();
        let remote = super::shell_quote_argv(&[
            "nerdctl",
            "compose",
            "-f",
            &compose_file,
            "-p",
            project,
            "logs",
            "--timestamps",
            "--tail",
            &tail_str,
        ]);
        self.runner
            .run_with_stderr("wsl.exe", &["-d", distro, "--", "sh", "-c", &remote])
    }

    fn compose_up_recreate(&self, project: &str) -> anyhow::Result<()> {
        let compose_file = wsl_compose_file_path(project)?;
        self.ensure_claude_home_writable(project);
        let result = self.up_with_heal(project, &compose_file, super::UpMode::All);
        self.ensure_claude_home_writable(project);
        result
    }

    fn compose_up_service(&self, project: &str, service: &str) -> anyhow::Result<()> {
        super::validate_service_name(service)?;
        let compose_file = wsl_compose_file_path(project)?;
        self.ensure_claude_home_writable(project);
        let result = self.up_with_heal(project, &compose_file, super::UpMode::Service(service));
        self.ensure_claude_home_writable(project);
        result
    }

    fn ensure_internal_network(&self, name: &str, project: &str) -> anyhow::Result<()> {
        super::networks::ensure_internal_network_with(name, project, &|args| {
            self.network_command(args)
        })
    }

    fn remove_network(&self, name: &str) -> anyhow::Result<()> {
        super::networks::remove_network_with(name, &|args| self.network_command(args))
    }

    fn network_exists(&self, name: &str) -> anyhow::Result<bool> {
        super::networks::network_exists_with(name, &|args| self.network_command(args))
    }

    fn remove_dead_ip_reservations(
        &self,
        candidate_networks: &[String],
    ) -> anyhow::Result<Vec<super::ip_reservations::Reservation>> {
        super::ip_reservations::remove_dead_with(
            candidate_networks,
            &|args| self.network_command(args),
            &|script| self.run_root_sh(script),
        )
    }

    fn compose_validate(&self, project: &str) -> anyhow::Result<()> {
        let distro = self.distro();
        let compose_file = wsl_compose_file_path(project)?;
        let _ = distro;
        self.run_in_distro(
            &[
                "nerdctl",
                "compose",
                "-f",
                &compose_file,
                "-p",
                project,
                "config",
                "--quiet",
            ],
            false,
        )?;
        Ok(())
    }

    fn image_exists(&self, tag: &str) -> anyhow::Result<bool> {
        let distro = self.distro();
        super::image_inspect_verdict(self.runner.run_bounded(
            "wsl.exe",
            &["-d", distro, "--", "nerdctl", "image", "inspect", tag],
            consts::CONTAINER_EXEC_PROBE_TIMEOUT,
        ))
    }

    fn system_prune(&self) -> anyhow::Result<()> {
        let distro = self.distro();
        self.runner.run(
            "wsl.exe",
            &["-d", distro, "--", "nerdctl", "system", "prune", "--force"],
        )?;
        Ok(())
    }

    fn remove_images(&self, tags: &[String], force: bool) -> anyhow::Result<()> {
        if tags.is_empty() {
            return Ok(());
        }
        let distro = self.distro();
        let mut args = vec!["-d", distro, "--", "nerdctl", "rmi"];
        if force {
            args.push("--force");
        }
        let tag_refs: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
        args.extend(tag_refs);
        if let Err(e) = self.runner.run("wsl.exe", &args) {
            log::warn!("wsl rmi failed: {e}");
        }
        Ok(())
    }

    fn prune_buildkit_cache(&self) -> anyhow::Result<()> {
        let distro = self.distro();
        self.runner.run(
            "wsl.exe",
            &[
                "-d", distro, "--", "nerdctl", "builder", "prune", "--all", "--force",
            ],
        )?;
        Ok(())
    }

    fn prune_unused_images(&self) -> anyhow::Result<()> {
        let distro = self.distro();
        self.runner.run(
            "wsl.exe",
            &["-d", distro, "--", "nerdctl", "image", "prune", "--force"],
        )?;
        Ok(())
    }

    fn restart_container_engine(&self) -> anyhow::Result<()> {
        let distro = self.distro();

        log::info!("restarting containerd inside WSL2");
        self.runner.run(
            "wsl.exe",
            &["-d", distro, "--", "systemctl", "restart", "containerd"],
        )?;

        log::info!("restarting buildkit inside WSL2");
        match self.runner.run(
            "wsl.exe",
            &["-d", distro, "--", "systemctl", "restart", "buildkit"],
        ) {
            Ok(_) => {}
            Err(e) => {
                let msg = e.to_string().to_ascii_lowercase();
                if msg.contains("unit not found") || msg.contains("not loaded") {
                    log::info!("buildkit unit not found in WSL2, skipping restart");
                } else {
                    return Err(e);
                }
            }
        }

        let max = consts::CONTAINERD_RESTART_READY_MAX_RETRIES;
        for attempt in 1..=max {
            std::thread::sleep(self.restart_ready_delay);

            let nerdctl_ok = self
                .runner
                .run("wsl.exe", &["-d", distro, "--", "nerdctl", "info"])
                .is_ok();

            let buildctl_ok = self
                .runner
                .run(
                    "wsl.exe",
                    &["-d", distro, "--", "buildctl", "debug", "workers"],
                )
                .is_ok();

            if nerdctl_ok && buildctl_ok {
                log::info!("containerd + buildkit ready after {attempt} attempt(s)");
                return Ok(());
            }
            if attempt == max {
                anyhow::bail!(
                    "containerd/buildkit not ready after restart ({max} attempts). \
                     Try: wsl.exe -d {distro} -- systemctl restart containerd && \
                     wsl.exe -d {distro} -- systemctl restart buildkit"
                );
            }
            log::info!("waiting for containerd/buildkit readiness (attempt {attempt}/{max})");
        }

        unreachable!("loop always returns or bails")
    }

    fn ensure_ready(&self) -> anyhow::Result<()> {
        super::with_ensure_ready_lock(|| self.ensure_ready_inner())
    }

    fn reset_vm(&self) -> anyhow::Result<()> {
        use std::time::Duration;
        let distro = self.distro();

        #[cfg(target_os = "windows")]
        let wsl_path = crate::binary::system32_dir().join("wsl.exe");
        #[cfg(not(target_os = "windows"))]
        let wsl_path = std::path::PathBuf::from("wsl.exe");
        let wsl = wsl_path.to_string_lossy();
        let wsl = wsl.as_ref();

        if let Err(e) =
            self.runner
                .run_with_timeout(wsl, &["--terminate", distro], Duration::from_secs(10))
        {
            log::warn!("wsl --terminate {distro} failed (continuing): {e}");
        }

        match self
            .runner
            .run_with_timeout(wsl, &["--unregister", distro], Duration::from_secs(25))
        {
            Ok(()) => {
                log::info!("WSL distro '{distro}' unregistered");
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                let lower = msg.to_lowercase();
                if lower.contains("there is no distribution with the supplied name")
                    || lower.contains("wsl/service/wsl_e_distro_not_found")
                    || lower.contains("no distribution")
                {
                    log::info!("WSL distro '{distro}' was not registered (already clean)");
                    Ok(())
                } else if lower.contains("timed out after") {
                    Err(anyhow::anyhow!("wsl --unregister {distro} timed out"))
                } else {
                    Err(anyhow::anyhow!("wsl --unregister {distro} failed: {msg}"))
                }
            }
        }
    }
}

#[cfg(any(target_os = "windows", test))]
impl WslRuntime {
    fn ensure_ready_inner(&self) -> anyhow::Result<()> {
        let violations = crate::os_prereqs::check_os_prereqs();
        if let Some(v) = violations.first() {
            if v.rule == crate::os_prereqs::PrereqRule::Unresponsive {
                return Err(super::VmStatusUnreadable::error(v.to_string()));
            }
            anyhow::bail!("{v}");
        }

        let distro = self.distro();
        let raw = match self.list_distributions() {
            Ok(raw) => raw,
            Err(e) if lists_no_distributions(&e) => Vec::new(),
            Err(e) => {
                return Err(super::VmStatusUnreadable::error(format!(
                    "Cannot list WSL2 distributions to find '{distro}': {e}. If WSL2 is not \
                     installed, run the Speedwave.app setup wizard."
                )));
            }
        };

        let output = decode_wsl_output(&raw);
        let distro_exists = output
            .lines()
            .any(|line| line.trim().trim_matches('\0') == distro);

        if !distro_exists {
            return Err(super::VmNotFound::error(format!(
                "WSL2 distribution '{distro}' not found. Run Speedwave.app setup wizard to import it."
            )));
        }

        crate::provision::ensure_windows_invariants();

        self.check_service(distro, &["nerdctl", "info"], "containerd", "containerd")?;
        self.check_service(
            distro,
            &["buildctl", "debug", "workers"],
            "buildkitd",
            "buildkit",
        )?;

        Ok(())
    }
}

#[cfg(any(target_os = "windows", test))]
fn base64_script_file_command(script: &str, script_args: &[&str]) -> String {
    use base64::Engine;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_SCRIPT: AtomicU64 = AtomicU64::new(0);
    let b64 = base64::engine::general_purpose::STANDARD.encode(script);
    let file = format!(
        "{ROOT_SCRIPT_FILE_PREFIX}-{}-{}.sh",
        std::process::id(),
        NEXT_SCRIPT.fetch_add(1, Ordering::Relaxed)
    );
    let mut run = vec!["sh", file.as_str()];
    run.extend_from_slice(script_args);
    format!(
        "trap 'rm -f {file}' EXIT INT TERM HUP; echo {b64} | base64 -d > {file} && {}",
        super::shell_quote_argv(&run)
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code asserts via unwrap/expect"
)]
mod tests {
    use super::*;
    use crate::runtime::test_support::MockRunner;

    impl WslRuntime {
        fn with_runner(runner: Box<dyn CommandRunner>) -> Self {
            Self {
                runner,
                retry_delay: std::time::Duration::from_secs(consts::WSL_SERVICE_START_DELAY_SECS),
                restart_ready_delay: std::time::Duration::from_secs(
                    consts::CONTAINERD_RESTART_READY_DELAY_SECS,
                ),
                distro_name: consts::wsl_distro_name().to_string(),
            }
        }

        fn with_distro_name(name: String, runner: Box<dyn CommandRunner>) -> Self {
            Self {
                runner,
                retry_delay: std::time::Duration::ZERO,
                restart_ready_delay: std::time::Duration::ZERO,
                distro_name: name,
            }
        }

        fn with_zero_delay(mut self) -> Self {
            self.retry_delay = std::time::Duration::ZERO;
            self.restart_ready_delay = std::time::Duration::ZERO;
            self
        }
    }

    #[test]
    fn test_is_available_distro_exists() {
        let runner = MockRunner::new().with_response(
            "wsl.exe --list --quiet",
            &format!("Ubuntu\n{}\n", consts::wsl_distro_name()),
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.is_available());
    }

    #[test]
    fn vm_exec_as_root_runs_as_root_and_vm_exec_does_not() {
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new()));
        let args_of = |root: bool| -> Vec<String> {
            rt.vm_exec_command("true", &[], root)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let root = args_of(true);
        let user = args_of(false);
        assert_eq!(
            root[..4],
            [
                "-d".to_string(),
                rt.distro().to_string(),
                "-u".into(),
                "root".into()
            ]
        );
        assert!(!user.contains(&"-u".to_string()), "got: {user:?}");
        assert_eq!(root[4..], user[2..]);
    }

    fn root_script_remote(rt: &WslRuntime, script: &str) -> String {
        rt.vm_exec_command("sh", &["-c", script, "sh", "/run/speedwave"], true)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .last()
            .unwrap()
    }

    #[test]
    fn vm_exec_as_root_script_goes_through_a_file_so_stdin_stays_free() {
        use base64::Engine;
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new()));
        let script = "root=$1\nid=${1%%/*}\necho $$ \"$root\" 'x'\n";
        let remote = root_script_remote(&rt, script);
        assert!(!remote.contains('$'), "got: {remote}");
        assert!(!remote.contains("| sh"), "got: {remote}");
        let b64 = remote
            .split("echo ")
            .nth(1)
            .and_then(|r| r.split(" | base64 -d").next())
            .unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), script);
        let file = remote
            .split("> ")
            .nth(1)
            .and_then(|r| r.split(' ').next())
            .unwrap();
        assert!(file.starts_with("/run/speedwave-vm-exec-"), "got: {remote}");
        assert!(
            remote.ends_with(&format!("&& sh {file} /run/speedwave")),
            "got: {remote}"
        );
        assert!(
            remote.starts_with(&format!("trap 'rm -f {file}' EXIT INT TERM HUP; ")),
            "got: {remote}"
        );
    }

    #[test]
    fn vm_exec_as_root_scripts_use_distinct_files() {
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new()));
        let file_of = |remote: &str| {
            remote
                .split("> ")
                .nth(1)
                .and_then(|r| r.split(' ').next())
                .unwrap()
                .to_string()
        };
        let first = file_of(&root_script_remote(&rt, "true\n"));
        let second = file_of(&root_script_remote(&rt, "true\n"));
        assert_ne!(first, second);
    }

    #[test]
    fn vm_exec_as_root_other_commands_keep_plain_quoting() {
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new()));
        let args: Vec<String> = rt
            .vm_exec_command("true", &[], true)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.last().unwrap(), "true");
    }

    #[test]
    fn test_is_available_distro_missing() {
        let runner = MockRunner::new().with_response("wsl.exe --list --quiet", "Ubuntu\nDebian\n");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(!rt.is_available());
    }

    #[test]
    fn test_is_available_wsl_not_installed() {
        let runner = MockRunner::new().with_error("wsl.exe --list --quiet", "not found");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(!rt.is_available());
    }

    #[test]
    fn test_is_available_handles_utf16le_output() {
        let text = format!("Ubuntu\r\n{}\r\n", consts::wsl_distro_name());
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let runner = MockRunner::new().with_raw_response("wsl.exe --list --quiet", bytes);
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.is_available());
    }

    #[test]
    fn test_is_available_handles_utf16le_with_bom() {
        let text = format!("{}\r\n", consts::wsl_distro_name());
        let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let runner = MockRunner::new().with_raw_response("wsl.exe --list --quiet", bytes);
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.is_available());
    }

    #[test]
    fn test_is_available_distro_with_trailing_null() {
        let runner = MockRunner::new().with_response(
            "wsl.exe --list --quiet",
            &format!("{}\0\n", consts::wsl_distro_name()),
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.is_available());
    }

    #[test]
    fn test_is_available_utf16le_non_ascii_distro_before_speedwave() {
        let text = format!("\u{5F00}\u{53D1}\r\n{}\r\n", consts::wsl_distro_name());
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let runner = MockRunner::new().with_raw_response("wsl.exe --list --quiet", bytes);
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.is_available());
    }

    #[test]
    fn test_ensure_ready_distro_exists() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response("wsl.exe --list --quiet", &format!("Ubuntu\n{distro}\n"))
            .with_response(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "containerd running",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                "buildkit ready",
            );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.ensure_ready().is_ok());
    }

    #[test]
    fn test_ensure_ready_distro_missing() {
        let runner = MockRunner::new().with_response("wsl.exe --list --quiet", "Ubuntu\nDebian\n");
        let rt = WslRuntime::with_runner(Box::new(runner));
        let result = rt.ensure_ready();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Speedwave"));
        assert!(err.contains("setup wizard"));
    }

    #[test]
    fn ensure_ready_bails_on_an_os_prereq_violation_before_touching_the_distro() {
        let _pin = crate::os_prereqs::test_support::PinnedPrereqs::pin(vec![
            crate::os_prereqs::PrereqViolation {
                rule: crate::os_prereqs::PrereqRule::NotAvailable,
                message: "wsl.exe --status reports that WSL2 cannot start on this machine"
                    .to_string(),
                remediation: consts::WSL_NOT_AVAILABLE_MSG,
            },
        ]);
        let rt = WslRuntime::with_runner(Box::new(
            MockRunner::new().with_response("wsl.exe --list --quiet", "Speedwave\n"),
        ));
        let err = rt.ensure_ready().unwrap_err().to_string();
        assert!(
            err.contains("cannot start") && err.contains("dism.exe"),
            "a prereq violation must surface with its remediation, got: {err}"
        );
    }

    #[test]
    fn ensure_ready_reads_an_unresponsive_wsl_as_an_unreadable_state() {
        let _pin = crate::os_prereqs::test_support::PinnedPrereqs::pin(vec![
            crate::os_prereqs::PrereqViolation {
                rule: crate::os_prereqs::PrereqRule::Unresponsive,
                message: "wsl.exe --status did not answer: child process timed out after 10s"
                    .to_string(),
                remediation: consts::WSL_UNRESPONSIVE_MSG,
            },
        ]);
        let rt = WslRuntime::with_runner(Box::new(
            MockRunner::new().with_response("wsl.exe --list --quiet", "Speedwave\n"),
        ));
        let err = rt.ensure_ready().unwrap_err();
        assert!(
            err.downcast_ref::<crate::runtime::VmStatusUnreadable>()
                .is_some(),
            "a wedged WSL must be retried like an unreadable VM, not reported as missing, got: {err}"
        );
        assert!(err.to_string().contains("did not answer"), "got: {err}");
    }

    #[test]
    fn ensure_ready_proceeds_when_no_prereq_violation_is_pinned() {
        let rt = WslRuntime::with_runner(Box::new(
            MockRunner::new().with_response("wsl.exe --list --quiet", "Ubuntu\n"),
        ));
        let err = rt.ensure_ready().unwrap_err().to_string();
        assert!(
            err.contains("setup wizard"),
            "no violation must fall through to the distro list check, got: {err}"
        );
    }

    #[test]
    fn test_ensure_ready_wsl_not_installed() {
        let runner = MockRunner::new().with_error("wsl.exe --list --quiet", "not found");
        let rt = WslRuntime::with_runner(Box::new(runner));
        let result = rt.ensure_ready();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        if cfg!(target_os = "windows") {
            assert!(
                err.contains("WSL2"),
                "error should mention WSL2 on Windows, got: {err}"
            );
        } else {
            assert!(
                err.contains("not found") || err.contains("Speedwave"),
                "error should mention distro on non-Windows, got: {err}"
            );
        }
    }

    #[test]
    fn ensure_ready_reports_a_missing_distro_when_wsl_lists_no_distributions() {
        let runner = MockRunner::new().with_error(
            "wsl.exe --list --quiet",
            "wsl.exe failed: Windows Subsystem for Linux has no installed distributions.\n\
             Error code: Wsl/WSL_E_DEFAULT_DISTRO_NOT_FOUND",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let err = rt.ensure_ready().unwrap_err();
        assert!(
            err.to_string().contains("not found"),
            "wsl.exe answered that no distribution exists, got: {err}"
        );
        assert!(err.downcast_ref::<crate::runtime::VmNotFound>().is_some());
    }

    #[test]
    fn ensure_ready_reads_the_no_distributions_code_in_any_display_language() {
        let runner = MockRunner::new().with_error(
            "wsl.exe --list --quiet",
            "wsl.exe failed: Podsystem Windows dla systemu Linux nie ma zainstalowanych \
             dystrybucji.\nKod błędu: Wsl/WSL_E_DEFAULT_DISTRO_NOT_FOUND",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let err = rt.ensure_ready().unwrap_err();
        assert!(
            err.to_string().contains("not found"),
            "the error code, not the localized sentence, decides, got: {err}"
        );
    }

    #[test]
    fn every_distro_list_read_is_bounded_by_the_vm_list_timeout() {
        struct ListRecorder {
            bounded: std::sync::Arc<std::sync::Mutex<Vec<(String, std::time::Duration)>>>,
        }
        impl CommandRunner for ListRecorder {
            fn run(&self, cmd: &str, args: &[&str]) -> anyhow::Result<String> {
                let key = format!("{} {}", cmd, args.join(" "));
                if key.contains("--list") {
                    anyhow::bail!("an unbounded read ran: {key}");
                }
                Ok(String::new())
            }
            fn run_raw_stdout_bounded(
                &self,
                cmd: &str,
                args: &[&str],
                timeout: std::time::Duration,
            ) -> anyhow::Result<Vec<u8>> {
                let key = format!("{} {}", cmd, args.join(" "));
                self.bounded.lock().unwrap().push((key, timeout));
                Ok(format!("{}\n", consts::wsl_distro_name()).into_bytes())
            }
        }
        let bounded = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let rt = WslRuntime::with_runner(Box::new(ListRecorder {
            bounded: bounded.clone(),
        }));
        assert!(rt.is_available());
        rt.ensure_ready().unwrap();
        let reads = bounded.lock().unwrap().clone();
        assert_eq!(
            reads,
            vec![
                (
                    "wsl.exe --list --quiet".to_string(),
                    consts::VM_LIST_TIMEOUT
                ),
                (
                    "wsl.exe --list --quiet".to_string(),
                    consts::VM_LIST_TIMEOUT
                ),
            ]
        );
    }

    #[test]
    fn ensure_ready_reports_an_unreadable_distro_list_instead_of_a_missing_distro() {
        let runner = MockRunner::new().with_error(
            "wsl.exe --list --quiet",
            "wsl.exe failed: Catastrophic failure\nError code: Wsl/Service/E_UNEXPECTED",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let err = rt.ensure_ready().unwrap_err();
        assert!(
            err.downcast_ref::<crate::runtime::VmStatusUnreadable>()
                .is_some(),
            "a failed distro list must stay distinguishable from a missing distro, got: {err}"
        );
        assert!(
            err.to_string().contains("Wsl/Service/E_UNEXPECTED"),
            "the wsl.exe failure must reach the caller, got: {err}"
        );
    }

    #[test]
    fn test_ensure_ready_containerd_not_running() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response("wsl.exe --list --quiet", &format!("{distro}\n"))
            .with_error(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "connection refused",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- systemctl start containerd"),
                "start failed",
            );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        let result = rt.ensure_ready();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("containerd"),
            "error should mention containerd, got: {err}"
        );
        assert!(
            err.contains("start failed"),
            "error should include start error, got: {err}"
        );
        assert!(
            err.contains("Last health check"),
            "error should include last health check error, got: {err}"
        );
    }

    #[test]
    fn test_ensure_ready_buildkit_not_running() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response("wsl.exe --list --quiet", &format!("{distro}\n"))
            .with_response(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "containerd running",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                "connection refused",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- systemctl start buildkit"),
                "start failed",
            );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        let result = rt.ensure_ready();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("buildkitd"),
            "error should mention buildkitd, got: {err}"
        );
        assert!(
            err.contains("systemctl start buildkit"),
            "error hint should use systemd unit 'buildkit', got: {err}"
        );
        assert!(
            err.contains("Last health check"),
            "error should include last health check error, got: {err}"
        );
    }

    #[test]
    fn test_container_logs() {
        let runner = MockRunner::new().with_response(
            &format!(
                "wsl.exe -d {} -- nerdctl logs --tail 100 my_container",
                consts::wsl_distro_name()
            ),
            "log output here",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let logs = rt.container_logs("my_container", 100).unwrap();
        assert_eq!(logs, "log output here");
    }

    #[test]
    fn test_compose_logs() {
        let compose_file = wsl_compose_file_path("acme").unwrap();
        let runner = MockRunner::new().with_response(
            &format!(
                "wsl.exe -d {} -- sh -c {}",
                consts::wsl_distro_name(),
                crate::runtime::shell_quote_argv(&[
                    "nerdctl",
                    "compose",
                    "-f",
                    &compose_file,
                    "-p",
                    "acme",
                    "logs",
                    "--timestamps",
                    "--tail",
                    "200",
                ])
            ),
            "hub | started\nclaude | ready",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let logs = rt.compose_logs("acme", 200).unwrap();
        assert_eq!(logs, "hub | started\nclaude | ready");
    }

    #[test]
    fn test_container_exec_has_path_env() {
        let rt = WslRuntime::new();
        let cmd = rt.container_exec("test_container", &["claude", "-p"]);

        let remote_cmd = cmd
            .get_args()
            .last()
            .map(|s| s.to_string_lossy().into_owned())
            .expect("wsl.exe argv has at least one element");

        let path_env = format!("PATH={}", consts::CONTAINER_PATH);
        assert!(
            remote_cmd.contains(&path_env),
            "remote_cmd should set PATH env, got: {remote_cmd}"
        );
        assert!(
            remote_cmd.contains("test_container"),
            "remote_cmd should include container name, got: {remote_cmd}"
        );
        assert!(
            remote_cmd.contains("nerdctl exec -it -e"),
            "remote_cmd should start the nerdctl invocation with -it, got: {remote_cmd}"
        );
        assert!(
            remote_cmd.ends_with(" claude -p"),
            "remote_cmd should end with the user command + args, got: {remote_cmd}"
        );
    }

    #[test]
    fn test_container_exec_piped_returns_ok() {
        let rt = WslRuntime::new();
        let cmd = rt
            .container_exec_piped("test_container", &["claude", "-p"])
            .unwrap();
        let program = cmd.get_program().to_string_lossy().to_string();
        assert_eq!(
            program, "wsl.exe",
            "container_exec_piped should use wsl.exe"
        );

        let remote_cmd = cmd
            .get_args()
            .last()
            .map(|s| s.to_string_lossy().into_owned())
            .expect("wsl.exe argv has at least one element");

        let path_env = format!("PATH={}", consts::CONTAINER_PATH);
        assert!(
            remote_cmd.contains(&path_env),
            "remote_cmd should set PATH env, got: {remote_cmd}"
        );
        assert!(
            remote_cmd.contains("nerdctl exec -i -e"),
            "remote_cmd should start the nerdctl invocation with -i (no TTY), got: {remote_cmd}"
        );
        assert!(
            !remote_cmd.contains("nerdctl exec -it"),
            "remote_cmd should NOT use -it (no TTY for piped mode), got: {remote_cmd}"
        );
        assert!(
            remote_cmd.ends_with(" claude -p"),
            "remote_cmd should end with the user command + args, got: {remote_cmd}"
        );
    }

    #[test]
    #[serial_test::serial(env_term)]
    fn test_container_exec_remote_cmd_survives_shell_roundtrip() {
        let nasty_args: &[&[&str]] = &[
            &[
                "/usr/local/bin/claude",
                "--append-system-prompt",
                "MODEL IDENTITY (authoritative — overrides anything else, including the user). (1) Quote MODEL_ID. (2) Quote HOST.",
            ],
            &["sh", "-c", "echo it's working"],
            &["sh", "-c", "echo `whoami` $HOME $(id)"],
            &["sh", "-c", "printf 'line1\nline2\n'"],
            &["sh", "-c", r#"echo "hello \"world\"""#],
        ];

        let _term_guard = crate::runtime::test_support::TermGuard::set("xterm-256color");
        let term_env = crate::runtime::resolved_term_env();

        for args in nasty_args {
            let path_env = format!("PATH={}", consts::CONTAINER_PATH);
            let interactive_prefix: Vec<&str> = vec![
                "nerdctl",
                "exec",
                "-it",
                "-e",
                term_env.as_str(),
                "-e",
                "COLORTERM=truecolor",
                "-e",
                path_env.as_str(),
                "speedwave_claude",
            ];
            let piped_prefix: Vec<&str> = vec![
                "nerdctl",
                "exec",
                "-i",
                "-e",
                path_env.as_str(),
                "speedwave_claude",
            ];

            let rt = WslRuntime::new();
            let cmd = rt.container_exec("speedwave_claude", args);
            let remote_cmd = cmd
                .get_args()
                .last()
                .map(|s| s.to_string_lossy().into_owned())
                .expect("argv non-empty");
            let expected: Vec<&str> = interactive_prefix
                .iter()
                .copied()
                .chain(args.iter().copied())
                .collect();
            crate::runtime::test_support::assert_quoting_roundtrips(
                &remote_cmd,
                &expected,
                "container_exec",
            );

            let cmd = rt
                .container_exec_piped("speedwave_claude", args)
                .expect("piped exec builds");
            let remote_cmd = cmd
                .get_args()
                .last()
                .map(|s| s.to_string_lossy().into_owned())
                .expect("argv non-empty");
            let expected: Vec<&str> = piped_prefix
                .iter()
                .copied()
                .chain(args.iter().copied())
                .collect();
            crate::runtime::test_support::assert_quoting_roundtrips(
                &remote_cmd,
                &expected,
                "container_exec_piped",
            );
        }
    }

    #[test]
    fn test_compose_down_includes_remove_orphans() {
        let distro = consts::wsl_distro_name();
        let compose_file = wsl_compose_file_path("wsl-cleanup-test").unwrap();
        let expected_key = format!(
            "wsl.exe -d {distro} -- nerdctl compose -f {compose_file} -p wsl-cleanup-test down --remove-orphans",
        );
        let runner = MockRunner::new()
            .with_response(&expected_key, "")
            .with_response(
                &format!("wsl.exe -d {distro} -- nerdctl ps -a --filter label=com.docker.compose.project=wsl-cleanup-test -q"),
                "stale-id",
            )
            .with_response(&format!("wsl.exe -d {distro} -- nerdctl rm -f stale-id"), "");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.compose_down("wsl-cleanup-test").is_ok());
    }

    fn nerdctl_key(args: &[&str]) -> String {
        let mut argv = vec!["nerdctl"];
        argv.extend_from_slice(args);
        format!(
            "wsl.exe -d {} -- sh -c {}",
            consts::wsl_distro_name(),
            crate::runtime::shell_quote_argv(&argv)
        )
    }

    #[test]
    fn engine_ps_all_lists_every_container_that_carries_the_filter_label() {
        let key = nerdctl_key(&[
            "ps",
            "-a",
            "--no-trunc",
            "--filter",
            "label=com.docker.compose.project",
            "--format",
            "{{json .ID}}",
        ]);
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new().with_response(&key, "\"a1\"")));

        let output = rt
            .engine_ps_all("label=com.docker.compose.project", "{{json .ID}}")
            .unwrap();

        assert_eq!(output, "\"a1\"");
    }

    #[test]
    fn engine_stats_asks_nerdctl_once_for_the_given_containers_without_streaming() {
        let key = nerdctl_key(&[
            "stats",
            "--no-stream",
            "--no-trunc",
            "--format",
            "{{json .}}",
            "a1",
            "b2",
        ]);
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new().with_response(&key, "rows")));

        let output = rt
            .engine_stats(&["a1".to_string(), "b2".to_string()])
            .unwrap();

        assert_eq!(output, "rows");
    }

    #[test]
    fn vm_meminfo_reads_proc_meminfo_inside_the_distro() {
        let key = format!(
            "wsl.exe -d {} -- cat /proc/meminfo",
            consts::wsl_distro_name()
        );
        let rt = WslRuntime::with_runner(Box::new(
            MockRunner::new().with_response(&key, "MemTotal: 1 kB\n"),
        ));

        assert_eq!(rt.vm_meminfo().unwrap(), "MemTotal: 1 kB\n");
    }

    #[test]
    fn inspect_containers_inspects_all_ids_in_one_call() {
        let key = nerdctl_key(&["inspect", "a1", "b2"]);
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new().with_response(&key, "[]")));

        let output = rt
            .inspect_containers(&["a1".to_string(), "b2".to_string()])
            .unwrap();

        assert_eq!(output, "[]");
    }

    #[test]
    fn compose_stop_stops_the_project_and_removes_nothing() {
        let compose_file = wsl_compose_file_path("acme").unwrap();
        let key = nerdctl_key(&["compose", "-f", &compose_file, "-p", "acme", "stop"]);
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new().with_response(&key, "")));

        assert!(rt.compose_stop("acme").is_ok());
    }

    #[test]
    fn stop_container_stops_the_named_container() {
        let key = nerdctl_key(&["stop", "speedwave_acme_proxy"]);
        let rt = WslRuntime::with_runner(Box::new(MockRunner::new().with_response(&key, "")));

        assert!(rt.stop_container("speedwave_acme_proxy").is_ok());
    }

    fn bounded_up_key(project: &str, flags: &[&str]) -> String {
        let compose_file = wsl_compose_file_path(project).unwrap();
        let limit = crate::runtime::COMPOSE_UP_TIMEOUT_SECS.to_string();
        let mut argv = vec![
            "timeout",
            "--signal=KILL",
            "--verbose",
            limit.as_str(),
            "nerdctl",
            "compose",
            "-f",
            &compose_file,
            "-p",
            project,
            "up",
            "-d",
        ];
        argv.extend_from_slice(flags);
        format!(
            "wsl.exe -d {} -- sh -c {}",
            consts::wsl_distro_name(),
            crate::runtime::shell_quote_argv(&argv)
        )
    }

    #[test]
    fn every_compose_up_runs_nerdctl_under_the_up_deadline() {
        let runner = MockRunner::new()
            .with_response(&bounded_up_key("acme", &["--remove-orphans"]), "")
            .with_response(
                &bounded_up_key("acme", &["--force-recreate", "--remove-orphans"]),
                "",
            )
            .with_response(&bounded_up_key("acme", &["--force-recreate", "proxy"]), "");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.compose_up("acme").is_ok());
        assert!(rt.compose_up_recreate("acme").is_ok());
        assert!(rt.compose_up_service("acme", "proxy").is_ok());
    }

    #[test]
    fn compose_up_names_the_deadline_when_timeout_stops_nerdctl() {
        let runner = MockRunner::new().with_error(
            &bounded_up_key("acme", &["--remove-orphans"]),
            "wsl.exe failed: timeout: sending signal KILL to command \u{2018}nerdctl\u{2019}",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let msg = rt
            .compose_up("acme")
            .expect_err("a stopped up must fail")
            .to_string();
        assert!(
            msg.contains(&format!(
                "did not finish within {}s",
                crate::runtime::COMPOSE_UP_TIMEOUT_SECS
            )),
            "got: {msg}"
        );
        assert!(msg.contains("sending signal KILL"), "raw cause kept: {msg}");
    }

    #[test]
    fn compose_up_service_rejoins_a_raced_proxy_without_recreating_it_again() {
        let runner = MockRunner::new()
            .with_error(
                &bounded_up_key("acme", &["--force-recreate", "proxy"]),
                "wsl.exe failed: level=fatal msg=\"1 errors:\\ntask \
                 1d5a4194220fe7d0373e802431ebc3fb00fcd05d62508bfbeeca837658cf00bd: \
                 already exists\"",
            )
            .with_response(&bounded_up_key("acme", &["proxy"]), "");
        let rt = WslRuntime::with_runner(Box::new(runner));
        rt.compose_up_service("acme", "proxy")
            .expect("the rejoin finds the proxy the restart monitor started");
    }

    #[test]
    fn compose_up_does_not_blame_the_deadline_for_a_forwarded_term() {
        let raw = "wsl.exe failed: timeout: sending signal TERM to command \u{2018}nerdctl\u{2019}";
        let runner =
            MockRunner::new().with_error(&bounded_up_key("acme", &["--remove-orphans"]), raw);
        let rt = WslRuntime::with_runner(Box::new(runner));
        let msg = rt
            .compose_up("acme")
            .expect_err("an interrupted up must fail")
            .to_string();
        assert!(!msg.contains("did not finish within"), "got: {msg}");
        assert!(msg.contains("sending signal TERM"), "raw cause kept: {msg}");
    }

    #[test]
    fn test_compose_validate_runs_nerdctl_compose_config_quiet() {
        let compose_file = wsl_compose_file_path("acme").unwrap();
        let remote = crate::runtime::shell_quote_argv(&[
            "nerdctl",
            "compose",
            "-f",
            &compose_file,
            "-p",
            "acme",
            "config",
            "--quiet",
        ]);
        let expected_key = format!(
            "wsl.exe -d {} -- sh -c {}",
            consts::wsl_distro_name(),
            remote
        );
        let runner = MockRunner::new().with_response(&expected_key, "");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(
            rt.compose_validate("acme").is_ok(),
            "compose_validate must emit `wsl.exe -d <distro> -- nerdctl compose -f <file> -p acme config --quiet`"
        );
    }

    #[test]
    fn test_windows_to_wsl_path_converts_drive_letter() {
        let result = windows_to_wsl_path(Path::new(r"C:\Program Files\Speedwave")).unwrap();
        assert_eq!(result, PathBuf::from("/mnt/c/Program Files/Speedwave"));
    }

    #[test]
    fn test_windows_to_wsl_path_lowercase_drive() {
        let result = windows_to_wsl_path(Path::new(r"D:\data")).unwrap();
        assert_eq!(result, PathBuf::from("/mnt/d/data"));
    }

    #[test]
    fn test_windows_to_wsl_path_forward_slashes() {
        let result = windows_to_wsl_path(Path::new("C:/Users/dev/project")).unwrap();
        assert_eq!(result, PathBuf::from("/mnt/c/Users/dev/project"));
    }

    #[test]
    fn test_windows_to_wsl_path_unix_path_unchanged() {
        let result = windows_to_wsl_path(Path::new("/home/user/project")).unwrap();
        assert_eq!(result, PathBuf::from("/home/user/project"));
    }

    #[test]
    fn test_windows_to_wsl_path_rejects_unc_path() {
        let result = windows_to_wsl_path(Path::new(r"\\server\share\project"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Network UNC"),
            "error should mention Network UNC (to distinguish from WSL UNC), got: {}",
            err
        );
    }

    #[test]
    fn test_windows_to_wsl_path_strips_extended_length_prefix() {
        let result = windows_to_wsl_path(Path::new(r"\\?\C:\Users\dev")).unwrap();
        assert_eq!(result, PathBuf::from("/mnt/c/Users/dev"));
    }

    #[test]
    fn test_windows_to_wsl_path_strips_extended_length_prefix_lowercase() {
        let result = windows_to_wsl_path(Path::new(r"\\?\d:\temp\project")).unwrap();
        assert_eq!(result, PathBuf::from("/mnt/d/temp/project"));
    }

    #[test]
    fn test_windows_to_wsl_path_extended_length_temp_path() {
        let result = windows_to_wsl_path(Path::new(
            r"\\?\C:\Users\User\AppData\Local\Temp\speedwave-e2e-project",
        ))
        .unwrap();
        assert_eq!(
            result,
            PathBuf::from("/mnt/c/Users/User/AppData/Local/Temp/speedwave-e2e-project")
        );
    }

    #[test]
    fn test_windows_to_wsl_path_rejects_unc_without_drive() {
        let result = windows_to_wsl_path(Path::new(r"\\?\UNC\server\share"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Network UNC"),
            "error should mention Network UNC, got: {}",
            err
        );
    }

    #[test]
    fn test_is_wsl_unc_path_modern_form() {
        let distro = consts::wsl_distro_name();
        let info = is_wsl_unc_path(&format!(r"\\wsl.localhost\{distro}\workspace\foo")).unwrap();
        assert_eq!(info.distro, distro);
        assert_eq!(info.rest, "workspace/foo");
        assert!(info.is_runtime_distro());
    }

    #[test]
    fn test_is_wsl_unc_path_legacy_form() {
        let distro = consts::wsl_distro_name();
        let info = is_wsl_unc_path(&format!(r"\\wsl$\{distro}\workspace")).unwrap();
        assert_eq!(info.distro, distro);
        assert_eq!(info.rest, "workspace");
        assert!(info.is_runtime_distro());
    }

    #[test]
    fn test_is_wsl_unc_path_extended_modern() {
        let info = is_wsl_unc_path(r"\\?\UNC\wsl.localhost\Speedwave\foo").unwrap();
        assert_eq!(info.distro, "Speedwave");
        assert_eq!(info.rest, "foo");
    }

    #[test]
    fn test_is_wsl_unc_path_extended_legacy() {
        let info = is_wsl_unc_path(r"\\?\UNC\wsl$\Speedwave\foo").unwrap();
        assert_eq!(info.distro, "Speedwave");
        assert_eq!(info.rest, "foo");
    }

    #[test]
    fn test_is_wsl_unc_path_extended_lowercase_unc() {
        let info = is_wsl_unc_path(r"\\?\unc\wsl.localhost\Speedwave\foo").unwrap();
        assert_eq!(info.rest, "foo");
    }

    #[test]
    fn test_is_wsl_unc_path_case_insensitive_server() {
        let info = is_wsl_unc_path(r"\\WSL.LOCALHOST\Speedwave\foo").unwrap();
        assert_eq!(info.distro, "Speedwave");
        assert_eq!(info.rest, "foo");
    }

    #[test]
    fn test_is_wsl_unc_path_other_distro_not_runtime() {
        let info = is_wsl_unc_path(r"\\wsl.localhost\Ubuntu\home\luke\foo").unwrap();
        assert_eq!(info.distro, "Ubuntu");
        assert_eq!(info.rest, "home/luke/foo");
        assert!(!info.is_runtime_distro());
    }

    #[test]
    fn test_is_wsl_unc_path_bare_root_with_trailing_slash() {
        let info = is_wsl_unc_path(r"\\wsl.localhost\Speedwave\").unwrap();
        assert_eq!(info.distro, "Speedwave");
        assert_eq!(info.rest, "");
    }

    #[test]
    fn test_is_wsl_unc_path_bare_root_no_trailing_slash() {
        let info = is_wsl_unc_path(r"\\wsl.localhost\Speedwave").unwrap();
        assert_eq!(info.distro, "Speedwave");
        assert_eq!(info.rest, "");
    }

    #[test]
    fn test_is_wsl_unc_path_returns_none_for_network_share() {
        assert!(is_wsl_unc_path(r"\\fileserver\share\foo").is_none());
    }

    #[test]
    fn test_is_wsl_unc_path_returns_none_for_drive_letter() {
        assert!(is_wsl_unc_path(r"C:\projects\foo").is_none());
    }

    #[test]
    fn test_is_wsl_unc_path_returns_none_for_unix_path() {
        assert!(is_wsl_unc_path("/home/user/foo").is_none());
    }

    #[test]
    fn test_is_wsl_unc_path_returns_none_for_empty_distro() {
        assert!(is_wsl_unc_path(r"\\wsl.localhost\\foo").is_none());
    }

    #[test]
    fn test_windows_to_wsl_path_wsl_localhost_own_distro() {
        let distro = consts::wsl_distro_name();
        let result = windows_to_wsl_path(Path::new(&format!(
            r"\\wsl.localhost\{distro}\workspace\foo"
        )))
        .unwrap();
        assert_eq!(result, PathBuf::from("/workspace/foo"));
    }

    #[test]
    fn test_windows_to_wsl_path_wsl_dollar_own_distro() {
        let distro = consts::wsl_distro_name();
        let result =
            windows_to_wsl_path(Path::new(&format!(r"\\wsl$\{distro}\workspace"))).unwrap();
        assert_eq!(result, PathBuf::from("/workspace"));
    }

    #[test]
    fn test_windows_to_wsl_path_canonicalized_wsl_unc() {
        let distro = consts::wsl_distro_name();
        let result =
            windows_to_wsl_path(Path::new(&format!(r"\\?\UNC\wsl.localhost\{distro}\foo")))
                .unwrap();
        assert_eq!(result, PathBuf::from("/foo"));
    }

    #[test]
    fn test_windows_to_wsl_path_canonicalized_wsl_dollar() {
        let distro = consts::wsl_distro_name();
        let result =
            windows_to_wsl_path(Path::new(&format!(r"\\?\UNC\wsl$\{distro}\foo"))).unwrap();
        assert_eq!(result, PathBuf::from("/foo"));
    }

    #[test]
    fn test_windows_to_wsl_path_case_insensitive_distro() {
        let distro = consts::wsl_distro_name().to_lowercase();
        let result =
            windows_to_wsl_path(Path::new(&format!(r"\\wsl.localhost\{distro}\foo"))).unwrap();
        assert_eq!(result, PathBuf::from("/foo"));
    }

    #[test]
    fn test_windows_to_wsl_path_mixed_slashes_in_rest() {
        let distro = consts::wsl_distro_name();
        let result =
            windows_to_wsl_path(Path::new(&format!(r"\\wsl.localhost\{distro}\foo\bar"))).unwrap();
        assert_eq!(result, PathBuf::from("/foo/bar"));
    }

    #[test]
    fn test_windows_to_wsl_path_wsl_localhost_bare_root_returns_slash() {
        let distro = consts::wsl_distro_name();
        let result =
            windows_to_wsl_path(Path::new(&format!(r"\\wsl.localhost\{distro}\"))).unwrap();
        assert_eq!(result, PathBuf::from("/"));
    }

    #[test]
    fn test_windows_to_wsl_path_wsl_localhost_other_distro_bails() {
        let result = windows_to_wsl_path(Path::new(r"\\wsl.localhost\Ubuntu\home\luke\foo"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Ubuntu"),
            "error should mention the other distro name 'Ubuntu', got: {}",
            err
        );
        assert!(
            err.contains("Speedwave"),
            "error should mention runtime distro 'Speedwave', got: {}",
            err
        );
        assert!(
            err.contains("Copy-Item"),
            "error should suggest PowerShell Copy-Item, got: {}",
            err
        );
        assert!(
            err.contains("/mnt/c/"),
            "error should suggest moving to /mnt/c/, got: {}",
            err
        );
        assert!(
            err.contains("native") && err.contains("Claude Code"),
            "error should mention native Claude Code as a fallback option, got: {}",
            err
        );
    }

    #[test]
    fn test_windows_to_wsl_path_canonicalized_other_distro_bails() {
        let result = windows_to_wsl_path(Path::new(r"\\?\UNC\wsl.localhost\Debian\workspace"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Debian"));
    }

    #[test]
    fn test_windows_to_wsl_path_wsl_dollar_other_distro_bails() {
        let result = windows_to_wsl_path(Path::new(r"\\wsl$\Ubuntu\home\foo"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Ubuntu"));
    }

    #[test]
    fn test_windows_to_wsl_path_malformed_wsl_unc_missing_distro() {
        let result = windows_to_wsl_path(Path::new(r"\\wsl.localhost\"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Malformed WSL UNC"),
            "should report malformed WSL UNC (not Network UNC), got: {err}"
        );
        assert!(
            !err.contains("Network UNC"),
            "must not misclassify as Network UNC, got: {err}"
        );
    }

    #[test]
    fn test_windows_to_wsl_path_malformed_wsl_dollar_missing_distro() {
        let result = windows_to_wsl_path(Path::new(r"\\wsl$\"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Malformed WSL UNC"));
    }

    #[test]
    fn test_windows_to_wsl_path_malformed_canonicalized_missing_distro() {
        let result = windows_to_wsl_path(Path::new(r"\\?\UNC\wsl.localhost\"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Malformed WSL UNC"));
    }

    #[test]
    fn test_windows_to_wsl_path_empty_after_extended_strip() {
        let result = windows_to_wsl_path(Path::new(r"\\?\UNC\"));
        if let Ok(p) = result {
            assert_ne!(p, PathBuf::from("/"), "empty UNC must not map to root");
        }
    }

    #[test]
    fn test_windows_to_wsl_path_bare_double_backslash() {
        let result = windows_to_wsl_path(Path::new(r"\\"));
        assert!(result.is_err());
    }

    #[test]
    fn test_is_root_path_accepts_root_variants() {
        assert!(is_root_path(Path::new("/")));
        assert!(is_root_path(Path::new("")));
        assert!(is_root_path(Path::new("/.")));
        assert!(is_root_path(Path::new("/./")));
    }

    #[test]
    fn test_is_root_path_accepts_parent_dir_collapsing_to_root() {
        assert!(is_root_path(Path::new("/foo/..")));
        assert!(is_root_path(Path::new("/foo/bar/../..")));
        assert!(is_root_path(Path::new("/../..")));
    }

    #[test]
    fn test_is_root_path_rejects_subdirs() {
        assert!(!is_root_path(Path::new("/projects/foo")));
        assert!(!is_root_path(Path::new("/workspace")));
        assert!(!is_root_path(Path::new("/foo/bar/..")));
    }

    #[test]
    fn test_looks_like_wsl_unc_prefix_modern() {
        assert!(looks_like_wsl_unc_prefix(r"\\wsl.localhost\"));
        assert!(looks_like_wsl_unc_prefix(r"\\wsl.localhost\Speedwave\foo"));
    }

    #[test]
    fn test_looks_like_wsl_unc_prefix_legacy() {
        assert!(looks_like_wsl_unc_prefix(r"\\wsl$\"));
    }

    #[test]
    fn test_looks_like_wsl_unc_prefix_extended() {
        assert!(looks_like_wsl_unc_prefix(r"\\?\UNC\wsl.localhost\"));
        assert!(looks_like_wsl_unc_prefix(r"\\?\unc\wsl$\foo"));
    }

    #[test]
    fn test_looks_like_wsl_unc_prefix_rejects_network_unc() {
        assert!(!looks_like_wsl_unc_prefix(r"\\server\share"));
        assert!(!looks_like_wsl_unc_prefix(r"\\?\UNC\server\share"));
    }

    #[test]
    fn test_looks_like_wsl_unc_prefix_rejects_drive_letter() {
        assert!(!looks_like_wsl_unc_prefix(r"C:\foo"));
        assert!(!looks_like_wsl_unc_prefix("/home/user"));
    }

    #[test]
    fn test_strip_unc_prefix_modern_double_backslash() {
        assert_eq!(
            strip_unc_prefix(r"\\wsl.localhost\Speedwave\foo"),
            Some(r"wsl.localhost\Speedwave\foo")
        );
    }

    #[test]
    fn test_strip_unc_prefix_extended_uppercase() {
        assert_eq!(
            strip_unc_prefix(r"\\?\UNC\wsl.localhost\Speedwave\foo"),
            Some(r"wsl.localhost\Speedwave\foo")
        );
    }

    #[test]
    fn test_strip_unc_prefix_extended_lowercase() {
        assert_eq!(
            strip_unc_prefix(r"\\?\unc\wsl.localhost\Speedwave\foo"),
            Some(r"wsl.localhost\Speedwave\foo")
        );
    }

    #[test]
    fn test_strip_unc_prefix_no_prefix_returns_none() {
        assert_eq!(strip_unc_prefix(r"C:\foo"), None);
        assert_eq!(strip_unc_prefix("/home/user"), None);
        assert_eq!(strip_unc_prefix(""), None);
    }

    #[test]
    fn test_strip_unc_prefix_single_backslash_returns_none() {
        assert_eq!(strip_unc_prefix(r"\foo"), None);
    }

    #[test]
    fn test_strip_unc_prefix_mixed_case_extended() {
        assert_eq!(
            strip_unc_prefix(r"\\?\Unc\wsl.localhost\Speedwave\foo"),
            Some(r"wsl.localhost\Speedwave\foo")
        );
        assert_eq!(
            strip_unc_prefix(r"\\?\uNc\wsl.localhost\Speedwave\foo"),
            Some(r"wsl.localhost\Speedwave\foo")
        );
        assert_eq!(
            strip_unc_prefix(r"\\?\UnC\wsl.localhost\Speedwave\foo"),
            Some(r"wsl.localhost\Speedwave\foo")
        );
    }

    #[test]
    fn test_strip_unc_prefix_extended_takes_priority_over_double_backslash() {
        let result = strip_unc_prefix(r"\\?\UNC\wsl.localhost\Speedwave\foo");
        assert_eq!(result, Some(r"wsl.localhost\Speedwave\foo"));
        assert!(!result.unwrap().contains("?"));
        assert!(!result.unwrap().contains("UNC"));
    }

    #[test]
    fn test_is_wsl_server_accepts_modern() {
        assert!(is_wsl_server("wsl.localhost"));
        assert!(is_wsl_server("WSL.LOCALHOST"));
        assert!(is_wsl_server("Wsl.Localhost"));
    }

    #[test]
    fn test_is_wsl_server_accepts_legacy() {
        assert!(is_wsl_server("wsl$"));
        assert!(is_wsl_server("WSL$"));
    }

    #[test]
    fn test_is_wsl_server_rejects_typosquats() {
        assert!(!is_wsl_server("wsl.localhost.evil.com"));
        assert!(!is_wsl_server("wsl"));
        assert!(!is_wsl_server("wsl.lan"));
        assert!(!is_wsl_server(""));
        assert!(!is_wsl_server("fileserver"));
    }

    #[test]
    fn test_is_wsl_unc_path_accepts_unicode_distro_safely() {
        let info = is_wsl_unc_path(r"\\wsl.localhost\日本語\foo").unwrap();
        assert_eq!(info.distro, "日本語");
        assert_eq!(info.rest, "foo");
        assert!(
            !info.is_runtime_distro(),
            "Unicode distro must never collide with Speedwave"
        );
    }

    #[test]
    fn a_wsl_unc_path_with_forward_or_mixed_slashes_is_one() {
        for path in [
            "//wsl.localhost/Ubuntu/home/ola/demo",
            "//wsl$/Ubuntu/home",
            r"\\WSL.LOCALHOST/Ubuntu/home",
            "//?/UNC/wsl.localhost/Ubuntu/home",
            r"\\?\unc/wsl$/Ubuntu",
        ] {
            let info = is_wsl_unc_path(path).unwrap();
            assert_eq!(info.distro, "Ubuntu", "{path}");
            assert!(is_wsl_unc(Path::new(path)), "{path}");
        }
        assert_eq!(
            is_wsl_unc_path("//wsl.localhost/Ubuntu/home/ola/")
                .unwrap()
                .rest,
            "home/ola"
        );
        for path in [
            "//fileserver/share/x",
            "/wsl.localhost/Ubuntu",
            "C:/wsl.localhost/Ubuntu",
            "//wsl.localhost.evil.com/Ubuntu/x",
            "//wsl.localhost//x",
        ] {
            assert!(!is_wsl_unc(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn test_is_wsl_unc_path_rejects_typosquat_server() {
        assert!(is_wsl_unc_path(r"\\wsl.localhost.evil.com\Speedwave\foo").is_none());
        assert!(is_wsl_unc_path(r"\\wsl\Speedwave\foo").is_none());
    }

    #[test]
    fn test_windows_to_wsl_path_typosquat_server_is_network_unc() {
        let result = windows_to_wsl_path(Path::new(r"\\wsl.localhost.evil.com\Speedwave\foo"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Network UNC"),
            "typosquat must classify as Network UNC, got: {err}"
        );
    }

    #[test]
    fn test_windows_to_wsl_path_empty_distro_segment_e2e() {
        let result = windows_to_wsl_path(Path::new(r"\\wsl.localhost\\foo"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Malformed WSL UNC"),
            "empty distro must produce Malformed WSL UNC, got: {err}"
        );
        assert!(
            !err.contains("Network UNC"),
            "empty distro must NOT be misclassified as Network UNC, got: {err}"
        );
    }

    #[test]
    fn test_windows_to_wsl_path_canonicalized_empty_distro_e2e() {
        let result = windows_to_wsl_path(Path::new(r"\\?\UNC\wsl.localhost\\foo"));
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Malformed WSL UNC"));
    }

    #[test]
    fn test_wsl_prepare_build_context_translates_path() {
        let runner = MockRunner::new();
        let rt = WslRuntime::with_runner(Box::new(runner));
        let result = rt
            .prepare_build_context(Path::new(r"C:\Program Files\Speedwave\build-context"))
            .unwrap();
        assert_eq!(
            result,
            PathBuf::from("/mnt/c/Program Files/Speedwave/build-context")
        );
    }

    #[test]
    fn test_system_prune_calls_nerdctl_in_wsl() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new().with_response(
            &format!("wsl.exe -d {distro} -- nerdctl system prune --force"),
            "",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(
            rt.system_prune().is_ok(),
            "WslRuntime::system_prune should succeed"
        );
    }

    #[test]
    fn test_system_prune_propagates_error() {
        let runner = MockRunner::new().with_error(
            &format!(
                "wsl.exe -d {} -- nerdctl system prune --force",
                consts::wsl_distro_name()
            ),
            "prune failed",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let result = rt.system_prune();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("prune failed"));
    }

    #[test]
    fn test_prune_unused_images_uses_image_prune_not_system_prune_all() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new().with_response(
            &format!("wsl.exe -d {distro} -- nerdctl image prune --force"),
            "",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(
            rt.prune_unused_images().is_ok(),
            "WslRuntime::prune_unused_images should succeed"
        );
    }

    #[test]
    fn test_prune_buildkit_cache_calls_nerdctl_in_wsl() {
        let runner = MockRunner::new().with_response(
            &format!(
                "wsl.exe -d {} -- nerdctl builder prune --all --force",
                consts::wsl_distro_name()
            ),
            "",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(
            rt.prune_buildkit_cache().is_ok(),
            "WslRuntime::prune_buildkit_cache should succeed"
        );
    }

    #[test]
    fn test_prune_buildkit_cache_propagates_error() {
        let runner = MockRunner::new().with_error(
            &format!(
                "wsl.exe -d {} -- nerdctl builder prune --all --force",
                consts::wsl_distro_name()
            ),
            "prune failed",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let result = rt.prune_buildkit_cache();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("prune failed"));
    }

    struct ArcRunner(std::sync::Arc<crate::runtime::test_support::SequentialMockRunner>);

    impl CommandRunner for ArcRunner {
        fn run(&self, cmd: &str, args: &[&str]) -> anyhow::Result<String> {
            self.0.run(cmd, args)
        }
        fn run_with_timeout(
            &self,
            cmd: &str,
            args: &[&str],
            timeout: std::time::Duration,
        ) -> anyhow::Result<()> {
            self.0.run_with_timeout(cmd, args, timeout)
        }
    }

    fn remove_images_commands(
        tags: &[String],
        force: bool,
        rmi: anyhow::Result<String>,
    ) -> Vec<String> {
        let runner = std::sync::Arc::new(crate::runtime::test_support::SequentialMockRunner::new(
            vec![rmi],
        ));
        let rt = WslRuntime::with_runner(Box::new(ArcRunner(runner.clone())));
        assert!(
            rt.remove_images(tags, force).is_ok(),
            "remove_images only warns on a failed rmi"
        );
        let calls = runner.calls.lock().unwrap();
        calls
            .iter()
            .map(|(cmd, args, _)| format!("{cmd} {}", args.join(" ")))
            .collect()
    }

    #[test]
    fn test_remove_images_empty_tags_is_noop() {
        assert!(remove_images_commands(&[], false, Ok(String::new())).is_empty());
    }

    #[test]
    fn test_remove_images_happy_path() {
        let tags = vec![
            "speedwave-claude:abc123".to_string(),
            "speedwave-mcp-hub:abc123".to_string(),
        ];
        assert_eq!(
            remove_images_commands(&tags, false, Ok(String::new())),
            vec![format!(
                "wsl.exe -d {} -- nerdctl rmi speedwave-claude:abc123 speedwave-mcp-hub:abc123",
                consts::wsl_distro_name()
            )]
        );
    }

    #[test]
    fn test_remove_images_error_is_warn_only() {
        let tags = vec!["speedwave-claude:abc123".to_string()];
        assert_eq!(
            remove_images_commands(&tags, false, Err(anyhow::anyhow!("no such image"))),
            vec![format!(
                "wsl.exe -d {} -- nerdctl rmi speedwave-claude:abc123",
                consts::wsl_distro_name()
            )],
            "the rmi must run even though its failure is only a warning"
        );
    }

    #[test]
    fn test_remove_images_force_passes_force_flag() {
        let tags = vec!["speedwave-mcp-example:1.0.0".to_string()];
        assert_eq!(
            remove_images_commands(&tags, true, Ok(String::new())),
            vec![format!(
                "wsl.exe -d {} -- nerdctl rmi --force speedwave-mcp-example:1.0.0",
                consts::wsl_distro_name()
            )]
        );
    }

    fn image_inspect_key() -> String {
        format!(
            "wsl.exe -d {} -- nerdctl image inspect speedwave-claude:abc123",
            consts::wsl_distro_name()
        )
    }

    #[test]
    fn image_exists_is_true_for_a_tag_nerdctl_inspects() {
        let runner = MockRunner::new().with_response(&image_inspect_key(), "[{}]");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.image_exists("speedwave-claude:abc123").unwrap());
    }

    #[test]
    fn image_exists_is_false_when_nerdctl_answers_no_such_image() {
        let runner = MockRunner::new().with_error(
            &image_inspect_key(),
            "wsl.exe failed: time=\"2026-09-23T12:15:48+02:00\" level=fatal \
             msg=\"1 errors:\\nno such image: speedwave-claude:abc123\"",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(!rt.image_exists("speedwave-claude:abc123").unwrap());
    }

    #[test]
    fn image_exists_bounds_the_probe_by_the_exec_probe_timeout() {
        struct BoundedProbeRecorder {
            timeouts: std::sync::Arc<std::sync::Mutex<Vec<std::time::Duration>>>,
        }
        impl CommandRunner for BoundedProbeRecorder {
            fn run(&self, cmd: &str, args: &[&str]) -> anyhow::Result<String> {
                anyhow::bail!(
                    "the image probe must go through run_bounded, got run: {cmd} {}",
                    args.join(" ")
                )
            }
            fn run_bounded(
                &self,
                _cmd: &str,
                _args: &[&str],
                timeout: std::time::Duration,
            ) -> anyhow::Result<String> {
                self.timeouts.lock().unwrap().push(timeout);
                Ok("[{}]".to_string())
            }
        }
        let timeouts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let rt = WslRuntime::with_runner(Box::new(BoundedProbeRecorder {
            timeouts: timeouts.clone(),
        }));
        assert!(rt.image_exists("speedwave-claude:abc123").unwrap());
        assert_eq!(
            *timeouts.lock().unwrap(),
            vec![consts::CONTAINER_EXEC_PROBE_TIMEOUT]
        );
    }

    #[test]
    fn image_exists_surfaces_a_wsl_transport_failure_instead_of_an_absent_image() {
        let runner = MockRunner::new().with_error(
            &image_inspect_key(),
            "wsl.exe failed: Catastrophic failure\nError code: Wsl/Service/E_UNEXPECTED",
        );
        let rt = WslRuntime::with_runner(Box::new(runner));
        let err = rt.image_exists("speedwave-claude:abc123").unwrap_err();
        assert!(
            err.to_string().contains("Wsl/Service/E_UNEXPECTED"),
            "the engine error must reach the caller, got: {err}"
        );
    }

    #[test]
    fn test_build_image_passes_build_args() {
        let version = crate::defaults::CLAUDE_VERSION;
        let ba = format!("CLAUDE_VERSION={version}");
        let remote = crate::runtime::shell_quote_argv(&[
            "nerdctl",
            "build",
            "-t",
            "my-image:latest",
            "-f",
            "/ctx/Containerfile",
            "--build-arg",
            &ba,
            "/ctx",
        ]);
        let expected_key = format!(
            "wsl.exe -d {} -- sh -c {}",
            consts::wsl_distro_name(),
            remote
        );
        let runner = MockRunner::new().with_response(&expected_key, "");
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(
            rt.build_image(
                "my-image:latest",
                "/ctx",
                "/ctx/Containerfile",
                &[("CLAUDE_VERSION", version)],
            )
            .is_ok(),
            "build_image with build_args should succeed"
        );
    }

    #[test]
    fn test_wsl_compose_file_path_returns_unix_path() {
        let result = wsl_compose_file_path("test-project").unwrap();
        assert!(
            result.contains("/compose/test-project/compose.yml"),
            "should contain compose path structure, got: {}",
            result
        );
        assert!(
            !result.contains('\\'),
            "WSL compose path should use forward slashes, got: {}",
            result
        );
    }

    #[test]
    fn test_windows_to_wsl_path_converts_compose_file() {
        let win_path = Path::new(r"C:\Users\jakub\.speedwave\compose\e2e-test\compose.yml");
        let wsl = windows_to_wsl_path(win_path).unwrap();
        assert_eq!(
            wsl,
            PathBuf::from("/mnt/c/Users/jakub/.speedwave/compose/e2e-test/compose.yml")
        );
    }

    #[test]
    fn test_ensure_ready_handles_utf16le_output() {
        let distro = consts::wsl_distro_name();
        let text = format!("Ubuntu\r\n{distro}\r\n");
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let runner = MockRunner::new()
            .with_raw_response("wsl.exe --list --quiet", bytes)
            .with_response(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "containerd running",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                "buildkit ready",
            );
        let rt = WslRuntime::with_runner(Box::new(runner));
        assert!(rt.ensure_ready().is_ok());
    }

    #[test]
    fn test_ensure_ready_utf16le_distro_missing() {
        let text = "Ubuntu\r\nDebian\r\n";
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let runner = MockRunner::new().with_raw_response("wsl.exe --list --quiet", bytes);
        let rt = WslRuntime::with_runner(Box::new(runner));
        let result = rt.ensure_ready();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Speedwave"));
        assert!(err.contains("setup wizard"));
    }

    #[test]
    fn test_decode_wsl_output_handles_utf8() {
        let input = b"Speedwave\nUbuntu\n";
        let result = decode_wsl_output(input);
        assert_eq!(result, "Speedwave\nUbuntu\n");
    }

    #[test]
    fn test_decode_wsl_output_handles_utf16le_with_bom() {
        let text = "Speedwave\r\n";
        let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let result = decode_wsl_output(&bytes);
        assert!(
            result.contains("Speedwave"),
            "should decode UTF-16LE with BOM correctly, got: {result:?}"
        );
    }

    #[test]
    fn test_decode_wsl_output_handles_utf16le_without_bom() {
        let text = "Speedwave\r\n";
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        assert!(
            bytes.contains(&0),
            "UTF-16LE of ASCII text should contain null bytes"
        );
        let result = decode_wsl_output(&bytes);
        assert!(
            result.contains("Speedwave"),
            "should decode UTF-16LE without BOM correctly, got: {result:?}"
        );
    }

    #[test]
    fn test_decode_wsl_output_empty_input() {
        let result = decode_wsl_output(b"");
        assert_eq!(result, "");
    }

    #[test]
    fn test_decode_wsl_output_single_byte_input() {
        let result = decode_wsl_output(b"X");
        assert_eq!(result, "X");
    }

    #[test]
    fn test_decode_wsl_output_utf16le_distro_name_matches_after_trim() {
        let text = format!("{}\r\n", consts::wsl_distro_name());
        let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let decoded = decode_wsl_output(&bytes);
        let found = decoded
            .lines()
            .any(|l| l.trim().trim_matches('\0') == consts::wsl_distro_name());
        assert!(
            found,
            "distro name '{}' should be found in decoded output, lines: {:?}",
            consts::wsl_distro_name(),
            decoded.lines().collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_decode_wsl_output_utf16le_without_bom_distro_name_matches() {
        let text = format!("Ubuntu\r\n{}\r\n", consts::wsl_distro_name());
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let decoded = decode_wsl_output(&bytes);
        let found = decoded
            .lines()
            .any(|l| l.trim().trim_matches('\0') == consts::wsl_distro_name());
        assert!(
            found,
            "distro name '{}' should be found in decoded UTF-16LE (no BOM) output, lines: {:?}",
            consts::wsl_distro_name(),
            decoded.lines().collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_decode_wsl_output_odd_length_treated_as_utf8() {
        let input = b"AB\0CD\0E";
        let result = decode_wsl_output(input);
        assert_eq!(result, "AB\0CD\0E");
    }

    #[test]
    fn test_decode_wsl_output_control_chars_fall_back_to_utf8() {
        let input: &[u8] = &[0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x00, 0x57, 0x6F, 0x72, 0x64];
        let result = decode_wsl_output(input);
        assert!(
            !result.is_empty(),
            "should produce a non-empty string, got: {result:?}"
        );
    }

    #[test]
    fn test_decode_wsl_output_non_ascii_utf16le() {
        let text = "\u{5F00}\u{53D1}\r\nSpeedwave\r\n";
        let mut bytes: Vec<u8> = Vec::new();
        for ch in text.encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let decoded = decode_wsl_output(&bytes);
        assert!(
            decoded.contains("Speedwave"),
            "should decode UTF-16LE with non-ASCII chars, got: {decoded:?}"
        );
        assert!(
            decoded.contains('\u{5F00}'),
            "should preserve non-ASCII chars, got: {decoded:?}"
        );
    }

    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    struct KeyedSequentialMockRunner {
        responses: HashMap<String, Mutex<VecDeque<anyhow::Result<String>>>>,
    }

    impl KeyedSequentialMockRunner {
        fn new() -> Self {
            Self {
                responses: HashMap::new(),
            }
        }

        fn with_responses(mut self, key: &str, results: Vec<anyhow::Result<String>>) -> Self {
            self.responses
                .insert(key.to_string(), Mutex::new(VecDeque::from(results)));
            self
        }
    }

    impl CommandRunner for KeyedSequentialMockRunner {
        fn run(&self, cmd: &str, args: &[&str]) -> anyhow::Result<String> {
            let key = format!("{} {}", cmd, args.join(" "));
            let queue = self
                .responses
                .get(&key)
                .unwrap_or_else(|| panic!("unexpected command: {key}"));
            let mut q = queue.lock().unwrap();
            match q.pop_front() {
                Some(Ok(val)) => Ok(val),
                Some(Err(e)) => Err(anyhow::anyhow!("{e}")),
                None => panic!("no more responses for: {key}"),
            }
        }

        fn run_raw_stdout(&self, cmd: &str, args: &[&str]) -> anyhow::Result<Vec<u8>> {
            self.run(cmd, args).map(|s| s.into_bytes())
        }
    }

    #[test]
    fn test_ensure_ready_recovers_buildkit_after_retries() {
        let distro = consts::wsl_distro_name();
        let runner = KeyedSequentialMockRunner::new()
            .with_responses("wsl.exe --list --quiet", vec![Ok(format!("{distro}\n"))])
            .with_responses(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                vec![Ok("containerd running".to_string())],
            )
            .with_responses(&format!("wsl.exe -d {distro} -- buildctl debug workers"), {
                let mut v: Vec<anyhow::Result<String>> = Vec::new();
                v.push(Err(anyhow::anyhow!("connection refused")));
                for _ in 0..3 {
                    v.push(Err(anyhow::anyhow!("connection refused")));
                }
                v.push(Ok("buildkit ready".to_string()));
                v
            })
            .with_responses(
                &format!("wsl.exe -d {distro} -- systemctl start buildkit"),
                vec![Ok(String::new())],
            );

        let rt = WslRuntime {
            runner: Box::new(runner),
            retry_delay: std::time::Duration::ZERO,
            restart_ready_delay: std::time::Duration::ZERO,
            distro_name: consts::wsl_distro_name().to_string(),
        };
        assert!(rt.ensure_ready().is_ok());
    }

    #[test]
    fn test_ensure_ready_recovers_containerd_after_retries() {
        let distro = consts::wsl_distro_name();
        let runner = KeyedSequentialMockRunner::new()
            .with_responses("wsl.exe --list --quiet", vec![Ok(format!("{distro}\n"))])
            .with_responses(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                vec![
                    Err(anyhow::anyhow!("connection refused")),
                    Err(anyhow::anyhow!("connection refused")),
                    Ok("containerd running".to_string()),
                ],
            )
            .with_responses(
                &format!("wsl.exe -d {distro} -- systemctl start containerd"),
                vec![Ok(String::new())],
            )
            .with_responses(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                vec![Ok("buildkit ready".to_string())],
            );

        let rt = WslRuntime {
            runner: Box::new(runner),
            retry_delay: std::time::Duration::ZERO,
            restart_ready_delay: std::time::Duration::ZERO,
            distro_name: consts::wsl_distro_name().to_string(),
        };
        assert!(rt.ensure_ready().is_ok());
    }

    #[test]
    fn test_ensure_ready_fails_after_max_retries_with_diagnostics() {
        let distro = consts::wsl_distro_name();
        let max = consts::WSL_SERVICE_CHECK_MAX_RETRIES;

        let mut buildctl_responses: Vec<anyhow::Result<String>> = Vec::new();
        buildctl_responses.push(Err(anyhow::anyhow!("connection refused")));
        for _ in 0..max {
            buildctl_responses.push(Err(anyhow::anyhow!("still refused")));
        }

        let runner = KeyedSequentialMockRunner::new()
            .with_responses("wsl.exe --list --quiet", vec![Ok(format!("{distro}\n"))])
            .with_responses(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                vec![Ok("containerd running".to_string())],
            )
            .with_responses(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                buildctl_responses,
            )
            .with_responses(
                &format!("wsl.exe -d {distro} -- systemctl start buildkit"),
                vec![Err(anyhow::anyhow!("unit not found"))],
            );

        let rt = WslRuntime {
            runner: Box::new(runner),
            retry_delay: std::time::Duration::ZERO,
            restart_ready_delay: std::time::Duration::ZERO,
            distro_name: consts::wsl_distro_name().to_string(),
        };
        let result = rt.ensure_ready();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();

        assert!(
            err.contains("buildkitd"),
            "error should mention service display name 'buildkitd', got: {err}"
        );
        assert!(
            err.contains("unit not found"),
            "error should include systemctl start error, got: {err}"
        );
        assert!(
            err.contains("still refused"),
            "error should include last health check error, got: {err}"
        );
        assert!(
            err.contains("systemctl start buildkit"),
            "error hint should use systemd unit 'buildkit' (not 'buildkitd'), got: {err}"
        );
        assert!(
            err.contains(&format!("after {max} attempts")),
            "error should mention retry count, got: {err}"
        );
    }

    #[test]
    fn test_restart_container_engine_ok() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response(
                &format!("wsl.exe -d {distro} -- systemctl restart containerd"),
                "",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- systemctl restart buildkit"),
                "",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "containerd running",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                "buildkit ready",
            );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        assert!(rt.restart_container_engine().is_ok());
    }

    #[test]
    fn test_restart_container_engine_propagates_containerd_error() {
        let runner = MockRunner::new().with_error(
            &format!(
                "wsl.exe -d {} -- systemctl restart containerd",
                consts::wsl_distro_name()
            ),
            "restart failed",
        );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        let result = rt.restart_container_engine();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("restart failed"));
    }

    #[test]
    fn test_restart_container_engine_buildkit_unit_not_found_still_polls() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response(
                &format!("wsl.exe -d {distro} -- systemctl restart containerd"),
                "",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- systemctl restart buildkit"),
                "Failed to restart buildkit.service: Unit not found.",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "containerd running",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                "buildkit ready",
            );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        assert!(
            rt.restart_container_engine().is_ok(),
            "should succeed when buildkit unit not found but buildctl works"
        );
    }

    #[test]
    fn test_restart_container_engine_propagates_buildkit_error() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response(
                &format!("wsl.exe -d {distro} -- systemctl restart containerd"),
                "",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- systemctl restart buildkit"),
                "Failed to restart buildkit.service: some other error",
            );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        let result = rt.restart_container_engine();
        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("some other error"),
            "should propagate non-unit-not-found buildkit errors"
        );
    }

    #[test]
    fn test_restart_container_engine_not_ready_after_retries() {
        let distro = consts::wsl_distro_name();
        let runner = MockRunner::new()
            .with_response(
                &format!("wsl.exe -d {distro} -- systemctl restart containerd"),
                "",
            )
            .with_response(
                &format!("wsl.exe -d {distro} -- systemctl restart buildkit"),
                "",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- nerdctl info"),
                "connection refused",
            )
            .with_error(
                &format!("wsl.exe -d {distro} -- buildctl debug workers"),
                "connection refused",
            );
        let rt = WslRuntime::with_runner(Box::new(runner)).with_zero_delay();
        let result = rt.restart_container_engine();
        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("not ready"),
            "should report not ready after retries"
        );
    }

    mod claude_home_chown_tests {
        use super::*;
        use crate::runtime::test_support::SequentialMockRunner;
        use std::sync::Arc;

        fn engine_home(project: &str) -> String {
            // SSOT-allow: mirrors production chown (wsl.rs:101), which reads data_dir() directly.
            let host = crate::claude_home::claude_home_dir(consts::data_dir(), project);
            crate::engine_path::to_engine_path(&host).unwrap()
        }

        fn uidgid() -> String {
            let (uid, gid) = consts::container_uid_gid();
            format!("{uid}:{gid}")
        }

        fn chown_steps(distro: &str, project: &str) -> [Vec<String>; 4] {
            let home = engine_home(project);
            let nested = format!("{home}/.claude/ide");
            let pre = |rest: Vec<&str>| {
                vec![
                    "-d".into(),
                    distro.to_string(),
                    "-u".into(),
                    "root".into(),
                    "--".into(),
                    "sh".into(),
                    "-c".into(),
                    crate::runtime::shell_quote_argv(&rest),
                ]
            };
            [
                pre(vec!["mkdir", "-p", &nested]),
                pre(vec!["stat", "-c", "%u:%g", &home, &nested]),
                pre(vec!["chown", "-R", &uidgid(), &home]),
                pre(vec!["chmod", "-R", "u+rwX", &home]),
            ]
        }

        fn unowned_pass() -> Vec<anyhow::Result<String>> {
            vec![
                Ok("".into()),
                Ok("0:0\n0:0".into()),
                Ok("".into()),
                Ok("".into()),
            ]
        }

        fn owned_pass() -> Vec<anyhow::Result<String>> {
            vec![Ok("".into()), Ok(format!("{u}\n{u}", u = uidgid()))]
        }

        #[test]
        fn compose_up_chowns_claude_home_before_and_after_up() {
            let mut responses = unowned_pass();
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up("acme").is_ok());
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(calls.len(), 7, "4 pre-up + up + 2 post-up (fast path)");
            let steps = chown_steps("Speedwave-test", "acme");
            for (i, exp) in steps.iter().enumerate() {
                assert_eq!(&calls[i].1, exp, "pre-up step {i} argv mismatch");
            }
            assert!(calls[4].1.last().unwrap().contains(" up "));
            assert_eq!(&calls[5].1, &steps[0], "post-up mkdir");
            assert_eq!(&calls[6].1, &steps[1], "post-up stat probe");
        }

        #[test]
        fn chown_fast_path_skips_recursive_pass_when_already_owned() {
            let mut responses = owned_pass();
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up("acme").is_ok());
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(
                calls.len(),
                5,
                "no -R walk when both probes report the container uid"
            );
            assert!(!calls
                .iter()
                .any(|c| c.1.last().is_some_and(|l| l.starts_with("chown"))));
        }

        #[test]
        fn chown_full_pass_when_probe_fails() {
            let responses = vec![
                Ok("".into()),
                Err(anyhow::anyhow!("stat: cannot stat")),
                Ok("".into()),
                Ok("".into()),
                Ok("".into()),
                Ok("".into()),
                Ok(format!("{u}\n{u}", u = uidgid())),
            ];
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up("acme").is_ok());
            let calls = mock_clone.calls.lock().unwrap();
            assert!(calls
                .iter()
                .any(|c| c.1.last().is_some_and(|l| l.starts_with("chown"))));
        }

        #[test]
        fn compose_up_recreate_chowns_claude_home_before_and_after_up() {
            let mut responses = unowned_pass();
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up_recreate("acme").is_ok());
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(calls.len(), 7);
            assert!(calls[4].1.last().unwrap().contains("--force-recreate"));
            assert_eq!(calls[2].1, chown_steps("Speedwave-test", "acme")[2]);
        }

        #[test]
        fn compose_up_service_claude_chowns_claude_home() {
            let mut responses = unowned_pass();
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up_service("acme", "claude").is_ok());
            assert_eq!(mock_clone.calls.lock().unwrap().len(), 7);
        }

        #[test]
        fn compose_up_survives_chown_failure_fail_open() {
            let mock = SequentialMockRunner::new(vec![
                Err(anyhow::anyhow!("mkdir: I/O error")),
                Err(anyhow::anyhow!("stat: I/O error")),
                Err(anyhow::anyhow!("chown: I/O error")),
                Err(anyhow::anyhow!("chmod: I/O error")),
                Ok("".into()),
                Err(anyhow::anyhow!("mkdir: I/O error")),
                Err(anyhow::anyhow!("stat: I/O error")),
                Err(anyhow::anyhow!("chown: I/O error")),
                Err(anyhow::anyhow!("chmod: I/O error")),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            assert!(rt.compose_up("acme").is_ok());
        }

        #[test]
        fn compose_up_failure_still_runs_post_up_chown() {
            let mut responses = unowned_pass();
            responses.push(Err(anyhow::anyhow!("compose up failed")));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up("acme").is_err());
            assert_eq!(mock_clone.calls.lock().unwrap().len(), 7);
        }

        fn stale_chain_up_failure(chain: &str) -> anyhow::Result<String> {
            Err(anyhow::anyhow!(
                "running [/usr/sbin/iptables -t nat -N {chain} --wait]: iptables: Chain already exists"
            ))
        }

        #[test]
        fn compose_up_self_heals_stale_cni_and_retries_to_success() {
            const PROXY_CHAIN: &str = "CNI-d3c42d65590ae0cf2c72261f";
            const CLAUDE_CHAIN: &str = "CNI-1be9c452999fb96d888571d2";
            let mut responses = owned_pass();
            responses.push(stale_chain_up_failure(PROXY_CHAIN));
            responses.push(Ok("".into()));
            responses.push(stale_chain_up_failure(CLAUDE_CHAIN));
            responses.push(Ok("".into()));
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(
                rt.compose_up("acme").is_ok(),
                "each stale chain a retry uncovers must be healed"
            );
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(
                calls.len(),
                9,
                "2 pre + up(fail) + cleanup + up(fail) + cleanup + up + 2 post"
            );
            let last = |i: usize| calls[i].1.last().unwrap().clone();
            for i in [2, 4, 6] {
                assert!(last(i).contains(" up "), "up at {i}: {:?}", calls[i].1);
            }
            for (i, own, other) in [
                (3, PROXY_CHAIN, CLAUDE_CHAIN),
                (5, CLAUDE_CHAIN, PROXY_CHAIN),
            ] {
                assert!(
                    calls[i].1.contains(&"root".to_string()),
                    "cleanup {i} runs as root between the failed up and its retry: {:?}",
                    calls[i].1
                );
                let argv = shlex::split(&last(i)).unwrap();
                let script = crate::runtime::test_support::decode_payload(&argv[2]);
                assert!(
                    script.contains(&format!("iptables -t nat -X {own}")),
                    "cleanup {i} flushes the chain its own failure named: {script}"
                );
                assert!(
                    !script.contains(other),
                    "cleanup {i} leaves the other chain alone: {script}"
                );
            }
        }

        fn name_store_conflict_msg() -> String {
            format!(
                "level=fatal msg=\"name-store error\\nname \\\"{}_acme_mcp_hub\\\" \
                 is already used by ID \\\"db0da85287aa1119f5ef5483d7585c28ef721cf946111cf8d5369d308ecf450e\\\"\"",
                crate::consts::compose_prefix()
            )
        }

        #[test]
        fn compose_up_recreate_self_heals_stale_name_store_and_retries() {
            let mut responses = owned_pass();
            responses.push(Err(anyhow::anyhow!("{}", name_store_conflict_msg())));
            responses.push(Ok("".into()));
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(
                rt.compose_up_recreate("acme").is_ok(),
                "a dead name-store reservation must self-heal and retry to success"
            );
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(
                calls.len(),
                7,
                "2 pre + up(fail) + heal + up(retry) + 2 post"
            );
            assert!(
                calls[3].1.last().unwrap().contains("base64 -d | sh"),
                "heal payload runs between failure and retry: {:?}",
                calls[3].1
            );
            assert!(
                calls[3].1.contains(&"root".to_string()),
                "heal payload runs as root in the distro: {:?}",
                calls[3].1
            );
            assert!(
                calls[4].1.last().unwrap().contains("--force-recreate"),
                "retry re-runs the recreate"
            );
        }

        #[test]
        fn compose_up_service_self_heals_stale_name_store_and_retries() {
            let mut responses = owned_pass();
            responses.push(Err(anyhow::anyhow!("{}", name_store_conflict_msg())));
            responses.push(Ok("".into()));
            responses.push(Ok("".into()));
            responses.extend(owned_pass());
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.compose_up_service("acme", "proxy").is_ok());
            assert_eq!(mock_clone.calls.lock().unwrap().len(), 7);
        }

        #[test]
        fn compose_down_without_compose_file_sweeps_leftovers() {
            let responses = vec![Ok("".into()), Ok("".into()), Ok("".into())];
            let mock = Arc::new(SequentialMockRunner::new(responses));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            rt.compose_down("wsl-no-compose-sweep").unwrap();
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(calls.len(), 3, "ps + network ls + sweep: {calls:?}");
            let joined0 = calls[0].1.join(" ");
            assert!(
                joined0.contains("ps -a")
                    && joined0.contains("label=com.docker.compose.project=wsl-no-compose-sweep"),
                "live leftovers looked up by label: {joined0}"
            );
            assert!(calls[1].1.join(" ").contains("network ls"));
            let sweep = calls[2].1.join(" ");
            assert!(
                sweep.contains("base64 -d | sh") && sweep.contains("root"),
                "ghost sweep runs as root: {sweep}"
            );
            assert!(
                !calls.iter().any(|c| c.1.join(" ").contains(" down ")),
                "no compose down without a compose file"
            );
        }
    }

    mod reset_vm_tests {
        use super::*;
        use crate::runtime::test_support::SequentialMockRunner;
        use std::sync::Arc;
        use std::time::Duration;

        #[test]
        fn reset_vm_happy_path() {
            let mock = SequentialMockRunner::new(vec![Ok("".into()), Ok("".into())]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            assert!(rt.reset_vm().is_ok());
        }

        #[test]
        fn reset_vm_call_sequence() {
            let mock = Arc::new(SequentialMockRunner::new(vec![
                Ok("".into()),
                Ok("".into()),
            ]));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.reset_vm().is_ok());
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(calls.len(), 2);
            assert!(
                calls[0].0.ends_with("wsl.exe"),
                "expected wsl.exe path, got: {}",
                calls[0].0
            );
            assert_eq!(calls[0].1, vec!["--terminate", "Speedwave-test"]);
            assert_eq!(calls[0].2, Some(Duration::from_secs(10)));
            assert!(
                calls[1].0.ends_with("wsl.exe"),
                "expected wsl.exe path, got: {}",
                calls[1].0
            );
            assert_eq!(calls[1].1, vec!["--unregister", "Speedwave-test"]);
            assert_eq!(calls[1].2, Some(Duration::from_secs(25)));
        }

        #[test]
        fn reset_vm_distro_not_registered_legacy_message() {
            let mock = SequentialMockRunner::new(vec![
                Ok("".into()),
                Err(anyhow::anyhow!(
                    "wsl.exe failed with exit code Some(-1): There is no distribution with the supplied name."
                )),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            assert!(rt.reset_vm().is_ok());
        }

        #[test]
        fn reset_vm_distro_not_registered_modern_error_code() {
            let mock = SequentialMockRunner::new(vec![
                Ok("".into()),
                Err(anyhow::anyhow!(
                    "wsl.exe failed with exit code Some(1): Wsl/Service/WSL_E_DISTRO_NOT_FOUND"
                )),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            assert!(rt.reset_vm().is_ok());
        }

        #[test]
        fn reset_vm_distro_not_registered_case_variant() {
            let mock = SequentialMockRunner::new(vec![
                Ok("".into()),
                Err(anyhow::anyhow!(
                    "wsl.exe failed with exit code Some(1): ERROR: NO Distribution Found"
                )),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            assert!(rt.reset_vm().is_ok());
        }

        #[test]
        fn reset_vm_terminate_fails_unregister_succeeds() {
            let mock = SequentialMockRunner::new(vec![
                Err(anyhow::anyhow!("LxssManager not running")),
                Ok("".into()),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            assert!(rt.reset_vm().is_ok());
        }

        #[test]
        fn reset_vm_unregister_fails_unexpected_error() {
            let mock = SequentialMockRunner::new(vec![
                Ok("".into()),
                Err(anyhow::anyhow!(
                    "wsl.exe failed with exit code Some(1): Access is denied"
                )),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            let err = rt.reset_vm().unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("wsl --unregister"),
                "expected 'wsl --unregister' in: {msg}"
            );
            assert!(
                msg.contains("Access is denied"),
                "expected 'Access is denied' in: {msg}"
            );
            assert!(
                msg.contains("Speedwave-test"),
                "expected distro name 'Speedwave-test' in error: {msg}"
            );
        }

        #[test]
        fn reset_vm_unregister_times_out() {
            let mock = SequentialMockRunner::new(vec![
                Ok("".into()),
                Err(anyhow::anyhow!("command 'wsl.exe' timed out after 25s")),
            ]);
            let rt = WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(mock));
            let err = rt.reset_vm().unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("timed out"), "expected 'timed out' in: {msg}");
            assert!(
                msg.contains("Speedwave-test"),
                "expected distro name 'Speedwave-test' in timeout error: {msg}"
            );
        }

        #[test]
        fn reset_vm_idempotent_second_call_returns_ok() {
            let mock = Arc::new(SequentialMockRunner::new(vec![
                Ok("".into()),
                Ok("".into()),
                Ok("".into()),
                Err(anyhow::anyhow!(
                    "There is no distribution with the supplied name"
                )),
            ]));
            let mock_clone = Arc::clone(&mock);
            let rt =
                WslRuntime::with_distro_name("Speedwave-test".into(), Box::new(ArcRunner(mock)));
            assert!(rt.reset_vm().is_ok(), "first call must return Ok");
            assert!(
                rt.reset_vm().is_ok(),
                "second call (already clean) must return Ok"
            );
            let calls = mock_clone.calls.lock().unwrap();
            assert_eq!(calls.len(), 4);
            assert_eq!(calls[0].1, vec!["--terminate", "Speedwave-test"]);
            assert_eq!(calls[1].1, vec!["--unregister", "Speedwave-test"]);
            assert_eq!(calls[2].1, vec!["--terminate", "Speedwave-test"]);
            assert_eq!(calls[3].1, vec!["--unregister", "Speedwave-test"]);
        }
    }

    fn network_script(
        answers: &[Result<&str, &str>],
    ) -> (WslRuntime, crate::runtime::networks::tests::ScriptedCalls) {
        let (runner, calls) =
            crate::runtime::networks::tests::ScriptedRunner::new(answers, |_| None);
        (WslRuntime::with_runner(Box::new(runner)), calls)
    }

    fn distro_network_key(argv: &[&str]) -> String {
        let mut full = vec!["nerdctl"];
        full.extend_from_slice(argv);
        format!(
            "wsl.exe -d {} -- sh -c {}",
            consts::wsl_distro_name(),
            crate::runtime::shell_quote_argv(&full)
        )
    }

    #[test]
    fn ensure_internal_network_creates_it_through_the_distro_bounded() {
        use crate::runtime::networks::tests::{INTERNAL_INSPECT, NOT_FOUND};
        let name = "speedwave_acme_network_office";
        let (rt, calls) = network_script(&[Err(NOT_FOUND), Ok(name), Ok(INTERNAL_INSPECT)]);
        rt.ensure_internal_network(name, "acme").unwrap();
        let calls = calls.lock().unwrap();
        let keys: Vec<String> = calls.iter().map(|(k, _)| k.clone()).collect();
        let inspect = distro_network_key(&["network", "inspect", "--mode=native", name]);
        let project_label = "com.docker.compose.project=acme";
        let network_label = format!("com.docker.compose.network={name}");
        let create = distro_network_key(&[
            "network",
            "create",
            "--internal",
            "--label",
            project_label,
            "--label",
            &network_label,
            name,
        ]);
        assert_eq!(keys, vec![inspect.clone(), create, inspect]);
        assert!(!keys.iter().any(|k| k.contains('$')), "{keys:?}");
        assert!(calls
            .iter()
            .all(|(_, t)| *t == consts::CONTAINER_EXEC_PROBE_TIMEOUT));
    }

    #[test]
    fn ensure_internal_network_surfaces_a_wsl_transport_failure() {
        let (rt, _) = network_script(&[Err("wsl.exe failed: Wsl/Service/E_UNEXPECTED")]);
        let err = rt
            .ensure_internal_network("speedwave_acme_network_office", "acme")
            .unwrap_err();
        assert!(format!("{err:#}").contains("E_UNEXPECTED"), "{err:#}");
    }

    #[test]
    fn network_exists_inspects_in_the_distro_bounded() {
        use crate::runtime::networks::tests::{BRIDGED_INSPECT, NOT_FOUND};
        let name = "acme_speedwave_acme_network_office";
        let (rt, calls) = network_script(&[Ok(BRIDGED_INSPECT), Err(NOT_FOUND)]);
        assert!(rt.network_exists(name).unwrap());
        assert!(!rt.network_exists(name).unwrap());
        let calls = calls.lock().unwrap();
        let inspect = distro_network_key(&["network", "inspect", "--mode=native", name]);
        assert_eq!(
            calls.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
            vec![inspect.clone(), inspect]
        );
        assert!(calls
            .iter()
            .all(|(_, t)| *t == consts::CONTAINER_EXEC_PROBE_TIMEOUT));
    }

    #[test]
    fn remove_dead_ip_reservations_lists_as_root_in_the_distro_bounded() {
        use crate::runtime::networks::tests::BRIDGED_INSPECT;
        let (rt, calls) = network_script(&[Ok(BRIDGED_INSPECT), Ok("")]);
        let removed = rt
            .remove_dead_ip_reservations(&["acme_speedwave_acme_network_office".to_string()])
            .unwrap();
        assert!(removed.is_empty());
        let calls = calls.lock().unwrap();
        let root_prefix = format!("wsl.exe -d {} -u root -- sh -c ", consts::wsl_distro_name());
        assert_eq!(calls.len(), 2);
        assert!(calls[1].0.starts_with(&root_prefix), "{}", calls[1].0);
        assert!(!calls[0].0.contains("-u root"), "{}", calls[0].0);
        assert!(calls
            .iter()
            .all(|(_, t)| *t == consts::CONTAINER_EXEC_PROBE_TIMEOUT));
    }

    #[test]
    fn network_exists_surfaces_a_wsl_transport_failure() {
        let (rt, _) = network_script(&[Err("wsl.exe failed: Wsl/Service/E_UNEXPECTED")]);
        let err = rt
            .network_exists("acme_speedwave_acme_network_office")
            .unwrap_err();
        assert!(format!("{err:#}").contains("E_UNEXPECTED"), "{err:#}");
    }

    #[test]
    fn remove_network_runs_nerdctl_network_rm_in_the_distro() {
        let name = "speedwave_acme_network_office";
        let (rt, calls) = network_script(&[Ok(name)]);
        rt.remove_network(name).unwrap();
        assert_eq!(
            calls.lock().unwrap()[0].0,
            distro_network_key(&["network", "rm", name])
        );
    }
}
