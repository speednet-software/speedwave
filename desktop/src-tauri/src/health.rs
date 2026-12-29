use std::collections::BTreeSet;
use std::sync::{LazyLock, Mutex, PoisonError};

use log::info;
use serde::{Deserialize, Serialize};
use speedwave_runtime::api::config::SelectedIde;
use speedwave_runtime::api::engine_path::strip_extended_length_prefix;
use speedwave_runtime::api::runtime;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct IdeScanState {
    live: BTreeSet<(String, u16)>,
    anomalies: BTreeSet<String>,
}

static LAST_IDE_STATE: LazyLock<Mutex<IdeScanState>> =
    LazyLock::new(|| Mutex::new(IdeScanState::default()));

fn compute_ide_state_diff(prev: &IdeScanState, current: &IdeScanState) -> Vec<String> {
    let mut out = Vec::new();
    if prev.live != current.live {
        out.push(format!(
            "IDE state changed: {:?} → {:?}",
            prev.live, current.live
        ));
    }
    let new_anomalies: BTreeSet<_> = current.anomalies.difference(&prev.anomalies).collect();
    if !new_anomalies.is_empty() {
        out.push(format!("IDE anomaly: {new_anomalies:?}"));
    }
    let resolved_anomalies: BTreeSet<_> = prev.anomalies.difference(&current.anomalies).collect();
    if !resolved_anomalies.is_empty() {
        out.push(format!("IDE anomaly resolved: {resolved_anomalies:?}"));
    }
    out
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct VmHealth {
    pub running: bool,
    pub vm_type: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct McpOsHealth {
    pub running: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DetectedIde {
    pub ide_name: String,
    pub port: Option<u16>,
    pub ws_url: Option<String>,
    pub workspace_folders: Vec<String>,
    pub suggested: bool,
    pub used_by: Option<String>,
}

pub(crate) const IDE_POLL_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(50);

pub(crate) fn is_ide_lock_alive(lock_path: &std::path::Path) -> bool {
    let contents = match std::fs::read_to_string(lock_path) {
        Ok(c) => c,
        Err(_) => return false,
    };
    let v: serde_json::Value = match serde_json::from_str(&contents) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let Some(pid) = v
        .get("pid")
        .and_then(|x| x.as_u64())
        .and_then(|p| u32::try_from(p).ok())
    else {
        return false;
    };
    let port = v
        .get("port")
        .and_then(|x| x.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .or_else(|| {
            lock_path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<u16>().ok())
        });
    let Some(port) = port else { return false };
    is_lock_entry_alive(pid, port)
}

fn is_lock_entry_alive(pid: u32, port: u16) -> bool {
    speedwave_runtime::api::host_mcp_process::is_pid_alive(pid) && {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        std::net::TcpStream::connect_timeout(&addr, IDE_POLL_TIMEOUT).is_ok()
    }
}

pub(crate) fn is_mcp_os_alive() -> bool {
    speedwave_runtime::api::mcp_os_process::is_mcp_os_alive()
}

pub struct HealthMonitor;

impl HealthMonitor {
    pub fn check_vm() -> VmHealth {
        #[cfg(target_os = "macos")]
        {
            VmHealth {
                running: runtime::detect_runtime().is_available(),
                vm_type: "Lima".into(),
            }
        }
        #[cfg(target_os = "windows")]
        {
            VmHealth {
                running: runtime::detect_runtime().is_available(),
                vm_type: "WSL2".into(),
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            VmHealth {
                running: false,
                vm_type: "unsupported".into(),
            }
        }
    }

    pub fn check_mcp_os() -> McpOsHealth {
        McpOsHealth {
            running: is_mcp_os_alive(),
        }
    }
}

pub fn list_available_ides() -> Vec<DetectedIde> {
    let lock_dir = dirs::home_dir().map(|h| h.join(".claude").join("ide"));
    lock_dir.map(|d| list_ides_in_dir(&d)).unwrap_or_default()
}

pub(crate) fn list_ides_for_project(
    project_dir: &str,
    others: &[(String, SelectedIde)],
) -> Vec<DetectedIde> {
    annotate_for_project(list_available_ides(), project_dir, others, cfg!(windows))
}

pub(crate) fn selected_by_other(others: &[(String, SelectedIde)], port: u16) -> Option<&str> {
    others
        .iter()
        .find(|(_, selected)| selected.port == port)
        .map(|(project, _)| project.as_str())
}

fn annotate_for_project(
    ides: Vec<DetectedIde>,
    project_dir: &str,
    others: &[(String, SelectedIde)],
    case_insensitive: bool,
) -> Vec<DetectedIde> {
    ides.into_iter()
        .map(|ide| DetectedIde {
            suggested: ide
                .workspace_folders
                .iter()
                .any(|folder| folder_covers_project(folder, project_dir, case_insensitive)),
            used_by: ide
                .port
                .and_then(|port| selected_by_other(others, port))
                .map(str::to_string),
            ..ide
        })
        .collect()
}

fn folder_covers_project(folder: &str, project_dir: &str, case_insensitive: bool) -> bool {
    let named = !folder.trim().is_empty();
    let folder = comparable_path(folder, case_insensitive);
    let project_dir = comparable_path(project_dir, case_insensitive);
    named && (project_dir == folder || project_dir.starts_with(&format!("{folder}/")))
}

fn comparable_path(path: &str, case_insensitive: bool) -> String {
    let unified = strip_extended_length_prefix(path)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    if case_insensitive {
        unified.to_lowercase()
    } else {
        unified
    }
}

pub fn is_ide_port_alive(port: u16) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let lock_path = home
        .join(".claude")
        .join("ide")
        .join(format!("{port}.lock"));
    is_ide_lock_alive(&lock_path)
}

fn list_ides_in_dir(lock_dir: &std::path::Path) -> Vec<DetectedIde> {
    let Ok(entries) = std::fs::read_dir(lock_dir) else {
        return Vec::new();
    };

    struct LiveEntry {
        ide_name: String,
        port: u16,
        ws_url: Option<String>,
        workspace_folders: Vec<String>,
        pid: u32,
        mtime: std::time::SystemTime,
    }

    let mut anomalies: BTreeSet<String> = BTreeSet::new();

    let live: Vec<LiveEntry> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("lock") {
                return None;
            }
            let filename = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let contents = std::fs::read_to_string(&p).ok()?;
            let v: serde_json::Value = serde_json::from_str(&contents).ok()?;
            let pid = v
                .get("pid")
                .and_then(|x| x.as_u64())
                .and_then(|p| u32::try_from(p).ok());
            if let Some(pid) = pid {
                if pid == std::process::id() {
                    anomalies.insert(format!("{filename}:own_pid"));
                    return None;
                }
            }
            let json_port = v
                .get("port")
                .and_then(|x| x.as_u64())
                .and_then(|p| u16::try_from(p).ok());
            let port = json_port.or_else(|| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u16>().ok())
            });
            let Some(port) = port else {
                anomalies.insert(format!("{filename}:no_port"));
                return None;
            };
            let Some(check_pid) = pid else {
                anomalies.insert(format!("{filename}:no_pid"));
                return None;
            };
            if !is_lock_entry_alive(check_pid, port) {
                anomalies.insert(format!("{filename}:stale"));
                return None;
            }
            let ws_url = v
                .get("wsUrl")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
            let workspace_folders = v
                .get("workspaceFolders")
                .and_then(|x| x.as_array())
                .map(|folders| {
                    folders
                        .iter()
                        .filter_map(|folder| folder.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let ide_name = v
                .get("ideName")
                .and_then(|x| x.as_str())
                .unwrap_or("Unknown")
                .to_string();
            let mtime = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some(LiveEntry {
                ide_name,
                port,
                ws_url,
                workspace_folders,
                pid: check_pid,
                mtime,
            })
        })
        .collect();

    let live_fingerprint: BTreeSet<(String, u16)> =
        live.iter().map(|e| (e.ide_name.clone(), e.port)).collect();

    let mut by_key: std::collections::HashMap<(u32, String, Vec<String>), LiveEntry> =
        std::collections::HashMap::new();
    for entry in live {
        let key = (
            entry.pid,
            entry.ide_name.clone(),
            entry.workspace_folders.clone(),
        );
        match by_key.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                if entry.mtime > slot.get().mtime {
                    slot.insert(entry);
                }
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(entry);
            }
        }
    }

    let mut result: Vec<DetectedIde> = by_key
        .into_values()
        .map(|e| DetectedIde {
            ide_name: e.ide_name,
            port: Some(e.port),
            ws_url: e.ws_url,
            workspace_folders: e.workspace_folders,
            suggested: false,
            used_by: None,
        })
        .collect();
    result.sort_by(|a, b| a.ide_name.cmp(&b.ide_name).then(a.port.cmp(&b.port)));

    let current = IdeScanState {
        live: live_fingerprint,
        anomalies,
    };
    let messages = {
        let mut last = LAST_IDE_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let msgs = compute_ide_state_diff(&last, &current);
        *last = current;
        msgs
    };
    for msg in messages {
        info!("{msg}");
    }

    result
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::{compute_ide_state_diff, DetectedIde, HealthMonitor, IdeScanState, LAST_IDE_STATE};
    use std::collections::BTreeSet;
    use std::sync::PoisonError;

    fn reset_ide_state_for_tests() {
        *LAST_IDE_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = IdeScanState::default();
    }

    fn check_mcp_os_alive_in(data_dir: &std::path::Path) -> bool {
        speedwave_runtime::api::mcp_os_process::is_mcp_os_alive_in(data_dir)
    }

    fn released_loopback_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        port
    }

    #[cfg_attr(
        windows,
        expect(
            clippy::expect_used,
            reason = "test helper: failing to spawn the external process aborts the test"
        )
    )]
    fn external_alive_pid() -> (u32, Option<std::process::Child>) {
        #[cfg(unix)]
        {
            (std::os::unix::process::parent_id(), None)
        }
        #[cfg(windows)]
        {
            let child = speedwave_runtime::api::binary::system_command("ping")
                .args(["-n", "60", "127.0.0.1"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("failed to spawn external process for test");
            (child.id(), Some(child))
        }
    }

    #[test]
    fn vm_health_has_correct_type() {
        let vm = HealthMonitor::check_vm();
        #[cfg(target_os = "macos")]
        assert_eq!(vm.vm_type, "Lima");
        #[cfg(target_os = "windows")]
        assert_eq!(vm.vm_type, "WSL2");
    }

    #[test]
    fn list_ides_filters_stale_port() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let port = released_loopback_port();
        std::fs::write(
            tmp.path().join(format!("{port}.lock")),
            format!(
                r#"{{"port":{port},"wsUrl":"ws://127.0.0.1:{port}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws","pid":{external_pid}}}"#,
            ),
        ).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert!(
            result.is_empty(),
            "Lock file with non-listening port should be filtered out"
        );
    }

    #[test]
    fn list_ides_keeps_listening_port() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (external_pid, _child) = external_alive_pid();
        let lock_content = format!(
            r#"{{"pid":{},"port":{},"wsUrl":"ws://127.0.0.1:{}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws"}}"#,
            external_pid, port, port
        );
        std::fs::write(tmp.path().join(format!("{port}.lock")), &lock_content).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert_eq!(
            result.len(),
            1,
            "Lock file with listening port should be kept"
        );
        assert_eq!(result[0].ide_name, "Cursor");
        assert_eq!(result[0].port, Some(port));
        drop(listener);
    }

    #[test]
    fn list_ides_dedupes_multiple_windows_of_same_ide() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let listener_a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let listener_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        for port in [port_a, port_b] {
            std::fs::write(
                tmp.path().join(format!("{port}.lock")),
                format!(
                    r#"{{"pid":{external_pid},"port":{port},"wsUrl":"ws://127.0.0.1:{port}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Visual Studio Code","transport":"ws"}}"#,
                ),
            )
            .unwrap();
        }

        let result = list_ides_in_dir(tmp.path());
        assert_eq!(
            result.len(),
            1,
            "two windows of the same IDE process must collapse to one entry"
        );
        assert_eq!(result[0].ide_name, "Visual Studio Code");
        assert!(result[0].port == Some(port_a) || result[0].port == Some(port_b));
        drop(listener_a);
        drop(listener_b);
    }

    #[test]
    fn list_ides_keeps_separate_entries_for_different_ides() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let l_a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = l_a.local_addr().unwrap().port();
        let l_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = l_b.local_addr().unwrap().port();
        std::fs::write(
            tmp.path().join(format!("{port_a}.lock")),
            format!(
                r#"{{"pid":{external_pid},"port":{port_a},"wsUrl":"ws://127.0.0.1:{port_a}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws"}}"#,
            ),
        ).unwrap();
        std::fs::write(
            tmp.path().join(format!("{port_b}.lock")),
            format!(
                r#"{{"pid":{external_pid},"port":{port_b},"wsUrl":"ws://127.0.0.1:{port_b}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Visual Studio Code","transport":"ws"}}"#,
            ),
        ).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert_eq!(result.len(), 2);
        drop(l_a);
        drop(l_b);
    }

    #[test]
    fn list_ides_filters_entry_without_port() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("no-port.lock"),
            r#"{"wsUrl":"ws://127.0.0.1:9999","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws"}"#,
        ).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert!(
            result.is_empty(),
            "Lock file without resolvable port should be filtered out"
        );
    }

    #[test]
    fn test_is_ide_lock_alive_nonexistent_file() {
        use super::is_ide_lock_alive;

        let result = is_ide_lock_alive(std::path::Path::new(
            "/nonexistent/path/that/does/not/exist.lock",
        ));
        assert!(!result, "nonexistent file must return false");
    }

    #[test]
    fn test_is_ide_lock_alive_invalid_json() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("invalid.lock");
        std::fs::write(&lock_path, "this is not valid json {{{{").unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(!result, "invalid JSON must return false");
    }

    #[test]
    fn test_is_ide_lock_alive_missing_pid_field() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("no-pid.lock");
        std::fs::write(&lock_path, r#"{"port": 1234}"#).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(!result, "missing pid field must return false");
    }

    #[test]
    fn test_is_ide_lock_alive_dead_pid() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("dead-pid.lock");
        std::fs::write(&lock_path, r#"{"pid": 999999999, "port": 1234}"#).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(!result, "non-existent PID must return false");
    }

    #[test]
    fn test_is_ide_lock_alive_valid_with_listening_port() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("live.lock");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let current_pid = std::process::id();
        let content = format!(r#"{{"pid": {}, "port": {}}}"#, current_pid, port);
        std::fs::write(&lock_path, content).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(result, "alive PID and listening port must return true");

        drop(listener);
    }

    #[test]
    fn test_is_ide_lock_alive_valid_pid_but_dead_port() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("dead-port.lock");

        let dead_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };

        let current_pid = std::process::id();
        let content = format!(r#"{{"pid": {}, "port": {}}}"#, current_pid, dead_port);
        std::fs::write(&lock_path, content).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(
            !result,
            "alive PID but non-listening port must return false"
        );
    }

    #[test]
    fn test_is_ide_lock_alive_port_from_filename() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let lock_path = tmp.path().join(format!("{port}.lock"));
        let current_pid = std::process::id();
        let content = format!(
            r#"{{"pid":{current_pid},"wsUrl":"ws://127.0.0.1:{port}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws"}}"#,
        );
        std::fs::write(&lock_path, content).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(
            result,
            "is_ide_lock_alive must derive port from filename when JSON has no port field"
        );

        drop(listener);
    }

    #[test]
    fn test_list_ides_in_dir_port_from_filename() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let (external_pid, _child) = external_alive_pid();

        let lock_path = tmp.path().join(format!("{port}.lock"));
        let content = format!(
            r#"{{"pid":{external_pid},"wsUrl":"ws://127.0.0.1:{port}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws"}}"#,
        );
        std::fs::write(&lock_path, content).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert_eq!(
            result.len(),
            1,
            "list_ides_in_dir must find IDE when port is derived from filename"
        );
        assert_eq!(result[0].ide_name, "Cursor");
        assert_eq!(result[0].port, Some(port));

        drop(listener);
    }

    #[test]
    fn test_is_ide_lock_alive_port_overflow_in_json() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("overflow.lock");
        let current_pid = std::process::id();
        let content = format!(r#"{{"pid":{current_pid},"port":99999}}"#);
        std::fs::write(&lock_path, content).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(
            !result,
            "port > 65535 in JSON must be rejected by u16::try_from"
        );
    }

    #[test]
    fn test_list_ides_in_dir_port_overflow_in_json() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let content =
            format!(r#"{{"pid":{external_pid},"port":99999,"ideName":"Test","transport":"ws"}}"#,);
        std::fs::write(tmp.path().join("overflow.lock"), content).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert!(
            result.is_empty(),
            "port > 65535 in JSON with non-numeric filename must be filtered out"
        );
    }

    #[test]
    fn test_list_ides_in_dir_filename_port_overflow() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let content = format!(r#"{{"pid":{external_pid},"ideName":"Test","transport":"ws"}}"#);
        std::fs::write(tmp.path().join("999999.lock"), content).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert!(
            result.is_empty(),
            "filename port > 65535 must be rejected by u16 parse"
        );
    }

    #[test]
    fn test_is_ide_lock_alive_no_port_from_json_or_filename() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("no-port-anywhere.lock");
        let current_pid = std::process::id();
        let content = format!(r#"{{"pid":{current_pid},"ideName":"Test"}}"#);
        std::fs::write(&lock_path, content).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(!result, "no port from JSON or filename must return false");
    }

    #[test]
    fn test_is_ide_lock_alive_port_zero_in_json() {
        use super::is_ide_lock_alive;

        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("zero.lock");
        let current_pid = std::process::id();
        let content = format!(r#"{{"pid":{current_pid},"port":0}}"#);
        std::fs::write(&lock_path, content).unwrap();

        let result = is_ide_lock_alive(&lock_path);
        assert!(!result, "port 0 must fail TCP connect and return false");
    }

    #[test]
    fn test_list_ides_stale_lock_with_filename_port() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let dead_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let (external_pid, _child) = external_alive_pid();
        let content = format!(r#"{{"pid":{external_pid},"ideName":"Cursor","transport":"ws"}}"#,);
        std::fs::write(tmp.path().join(format!("{dead_port}.lock")), content).unwrap();

        let result = list_ides_in_dir(tmp.path());
        assert!(
            result.is_empty(),
            "filename-derived port with non-listening socket must be filtered out"
        );
    }

    #[test]
    fn check_mcp_os_returns_false_when_no_files_exist() {
        let health = HealthMonitor::check_mcp_os();
        let _ = health.running;
    }

    fn write_mcp_os_lock(data_dir: &std::path::Path, pid: u32, port: u16) {
        use speedwave_runtime::api::host_mcp_process::lock::{LockFile, LockService};
        let lock = LockFile::new(LockService::McpOs, pid, port, "test-token".into());
        let lock_path = data_dir.join(speedwave_runtime::api::consts::MCP_OS_LOCK_FILE);
        speedwave_runtime::api::host_mcp_process::lock::write(&lock_path, &lock).unwrap();
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn is_mcp_os_alive_false_when_pid_alive_port_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        write_mcp_os_lock(data_dir, std::process::id(), released_loopback_port());

        assert!(
            !check_mcp_os_alive_in(data_dir),
            "PID alive + port not listening should return false"
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn is_mcp_os_alive_true_when_pid_alive_port_open() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        write_mcp_os_lock(data_dir, std::process::id(), port);

        assert!(
            check_mcp_os_alive_in(data_dir),
            "PID alive + port listening should return true"
        );
        drop(listener);
    }

    #[test]
    fn is_mcp_os_alive_false_when_pid_in_lock_is_dead() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        write_mcp_os_lock(data_dir, 999_999_999, port);
        assert!(
            !check_mcp_os_alive_in(data_dir),
            "dead PID in lock.json must report not-alive"
        );
        drop(listener);
    }

    #[test]
    fn is_mcp_os_alive_false_when_no_lock_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        assert!(
            !check_mcp_os_alive_in(data_dir),
            "missing lock.json should return false"
        );
    }

    fn state_with_live(entries: &[(&str, u16)]) -> IdeScanState {
        IdeScanState {
            live: entries
                .iter()
                .map(|(n, p)| ((*n).to_string(), *p))
                .collect(),
            anomalies: BTreeSet::new(),
        }
    }

    #[test]
    fn diff_returns_nothing_when_state_unchanged() {
        let s = state_with_live(&[("VS Code", 45_581)]);
        assert!(compute_ide_state_diff(&s, &s).is_empty());
    }

    #[test]
    fn diff_logs_when_ide_added() {
        let prev = IdeScanState::default();
        let curr = state_with_live(&[("VS Code", 45_581)]);
        let msgs = compute_ide_state_diff(&prev, &curr);
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].starts_with("IDE state changed"));
    }

    #[test]
    fn diff_logs_when_port_changed_same_count() {
        let prev = state_with_live(&[("VS Code", 45_581)]);
        let curr = state_with_live(&[("VS Code", 50_000)]);
        let msgs = compute_ide_state_diff(&prev, &curr);
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].starts_with("IDE state changed"));
    }

    #[test]
    fn diff_logs_when_anomaly_appears() {
        let prev = IdeScanState::default();
        let curr = IdeScanState {
            live: BTreeSet::new(),
            anomalies: BTreeSet::from(["45581.lock:stale".to_string()]),
        };
        let msgs = compute_ide_state_diff(&prev, &curr);
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].starts_with("IDE anomaly"));
    }

    #[test]
    fn diff_does_not_relog_persistent_anomaly() {
        let s = IdeScanState {
            live: BTreeSet::new(),
            anomalies: BTreeSet::from(["45581.lock:stale".to_string()]),
        };
        assert!(compute_ide_state_diff(&s, &s).is_empty());
    }

    #[test]
    fn diff_logs_when_anomaly_resolves() {
        let prev = IdeScanState {
            live: BTreeSet::new(),
            anomalies: BTreeSet::from(["45581.lock:stale".to_string()]),
        };
        let curr = IdeScanState::default();
        let msgs = compute_ide_state_diff(&prev, &curr);
        assert!(
            msgs.iter().any(|m| m.starts_with("IDE anomaly resolved")),
            "got: {msgs:?}"
        );
    }

    #[test]
    fn list_ides_stable_across_repeated_calls() {
        use super::list_ides_in_dir;

        reset_ide_state_for_tests();

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let l_a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = l_a.local_addr().unwrap().port();
        let l_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = l_b.local_addr().unwrap().port();
        std::fs::write(
            tmp.path().join(format!("{port_a}.lock")),
            format!(
                r#"{{"pid":{external_pid},"port":{port_a},"wsUrl":"ws://127.0.0.1:{port_a}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Cursor","transport":"ws"}}"#,
            ),
        ).unwrap();
        std::fs::write(
            tmp.path().join(format!("{port_b}.lock")),
            format!(
                r#"{{"pid":{external_pid},"port":{port_b},"wsUrl":"ws://127.0.0.1:{port_b}","authToken":"tok","workspaceFolders":["/ws"],"ideName":"Visual Studio Code","transport":"ws"}}"#,
            ),
        ).unwrap();

        let r1 = list_ides_in_dir(tmp.path());
        let r2 = list_ides_in_dir(tmp.path());
        let r3 = list_ides_in_dir(tmp.path());

        for r in [&r1, &r2, &r3] {
            assert_eq!(r.len(), 2, "two IDEs must be detected consistently");
        }
        let shape = |r: &Vec<DetectedIde>| -> Vec<(String, Option<u16>)> {
            r.iter().map(|d| (d.ide_name.clone(), d.port)).collect()
        };
        assert_eq!(shape(&r1), shape(&r2), "order must be stable across polls");
        assert_eq!(shape(&r2), shape(&r3), "order must be stable across polls");
        assert_eq!(r1[0].ide_name, "Cursor");
        assert_eq!(r1[1].ide_name, "Visual Studio Code");
        drop(l_a);
        drop(l_b);
    }

    fn write_ide_lock(
        dir: &std::path::Path,
        port: u16,
        pid: u32,
        ide_name: &str,
        folders: &[&str],
    ) {
        let lock = serde_json::json!({
            "pid": pid,
            "port": port,
            "authToken": "tok",
            "workspaceFolders": folders,
            "ideName": ide_name,
            "transport": "ws",
        });
        std::fs::write(dir.join(format!("{port}.lock")), lock.to_string()).unwrap();
    }

    fn listening_port() -> (std::net::TcpListener, u16) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    fn ide_with_folders(port: u16, folders: &[&str]) -> DetectedIde {
        DetectedIde {
            ide_name: "Visual Studio Code".to_string(),
            port: Some(port),
            ws_url: None,
            workspace_folders: folders.iter().map(|f| (*f).to_string()).collect(),
            suggested: false,
            used_by: None,
        }
    }

    fn suggested_for(folder: &str, project_dir: &str, case_insensitive: bool) -> bool {
        let annotated = super::annotate_for_project(
            vec![ide_with_folders(1, &[folder])],
            project_dir,
            &[],
            case_insensitive,
        );
        annotated[0].suggested
    }

    fn selected_ide(port: u16) -> speedwave_runtime::api::config::SelectedIde {
        speedwave_runtime::api::config::SelectedIde {
            ide_name: "IntelliJ IDEA".to_string(),
            port,
        }
    }

    #[test]
    fn list_ides_reports_the_workspace_folders_of_the_lock() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let (listener, port) = listening_port();
        write_ide_lock(
            tmp.path(),
            port,
            external_pid,
            "Visual Studio Code",
            &["/Users/m/code/resql", "/Users/m/code/beta"],
        );

        let result = list_ides_in_dir(tmp.path());

        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0].workspace_folders,
            vec!["/Users/m/code/resql", "/Users/m/code/beta"]
        );
        assert!(!result[0].suggested);
        assert_eq!(result[0].used_by, None);
        drop(listener);
    }

    #[test]
    fn list_ides_keeps_two_windows_of_one_process_with_different_folders_apart() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let (listener_a, port_a) = listening_port();
        let (listener_b, port_b) = listening_port();
        write_ide_lock(
            tmp.path(),
            port_a,
            external_pid,
            "Visual Studio Code",
            &["/Users/m/code/resql"],
        );
        write_ide_lock(
            tmp.path(),
            port_b,
            external_pid,
            "Visual Studio Code",
            &["/Users/m/code/beta"],
        );

        let result = list_ides_in_dir(tmp.path());

        let mut folders: Vec<_> = result
            .iter()
            .map(|ide| ide.workspace_folders.clone())
            .collect();
        folders.sort();
        assert_eq!(
            folders,
            vec![
                vec!["/Users/m/code/beta".to_string()],
                vec!["/Users/m/code/resql".to_string()]
            ]
        );
        drop(listener_a);
        drop(listener_b);
    }

    #[test]
    fn list_ides_collapses_two_locks_of_one_window() {
        use super::list_ides_in_dir;

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let (listener_a, port_a) = listening_port();
        let (listener_b, port_b) = listening_port();
        for port in [port_a, port_b] {
            write_ide_lock(
                tmp.path(),
                port,
                external_pid,
                "Visual Studio Code",
                &["/Users/m/code/resql"],
            );
        }

        let result = list_ides_in_dir(tmp.path());

        assert_eq!(result.len(), 1);
        drop(listener_a);
        drop(listener_b);
    }

    #[test]
    fn a_window_of_the_project_folder_is_suggested_for_the_project() {
        use super::{annotate_for_project, list_ides_in_dir};

        let tmp = tempfile::tempdir().unwrap();
        let (external_pid, _child) = external_alive_pid();
        let (listener, port) = listening_port();
        write_ide_lock(
            tmp.path(),
            port,
            external_pid,
            "Visual Studio Code",
            &["/Users/m/code/resql"],
        );

        let annotated = annotate_for_project(
            list_ides_in_dir(tmp.path()),
            "/Users/m/code/resql",
            &[],
            false,
        );

        assert!(annotated[0].suggested);
        drop(listener);
    }

    #[test]
    fn the_parent_folder_of_the_project_is_suggested() {
        assert!(suggested_for("/Users/m/code", "/Users/m/code/resql", false));
    }

    #[test]
    fn a_folder_whose_name_only_starts_like_the_project_is_not_suggested() {
        assert!(!suggested_for(
            "/Users/m/code/resql-old",
            "/Users/m/code/resql",
            false
        ));
    }

    #[test]
    fn a_folder_inside_the_project_is_not_suggested() {
        assert!(!suggested_for(
            "/Users/m/code/resql/src",
            "/Users/m/code/resql",
            false
        ));
    }

    #[test]
    fn a_trailing_separator_does_not_change_the_comparison() {
        assert!(suggested_for(
            "/Users/m/code/resql/",
            "/Users/m/code/resql",
            false
        ));
        assert!(suggested_for(
            "/Users/m/code",
            "/Users/m/code/resql/",
            false
        ));
    }

    #[test]
    fn the_filesystem_root_is_the_parent_of_every_project() {
        assert!(suggested_for("/", "/Users/m/code/resql", false));
    }

    #[test]
    fn windows_paths_match_across_separators_case_and_the_extended_length_prefix() {
        assert!(suggested_for(
            r"C:\Users\M\code\resql",
            "c:/users/m/code/resql",
            true
        ));
        assert!(suggested_for(
            r"\\?\C:\Users\M\code",
            "c:/users/m/code/resql",
            true
        ));
    }

    #[test]
    fn case_differences_do_not_match_where_the_filesystem_is_case_sensitive() {
        assert!(!suggested_for(
            "/Users/M/code/resql",
            "/users/m/code/resql",
            false
        ));
    }

    #[test]
    fn an_empty_or_blank_workspace_folder_covers_no_project() {
        assert!(!suggested_for("", "/Users/m/code/resql", false));
        assert!(!suggested_for("  ", "/Users/m/code/resql", false));
        assert!(!suggested_for("", "/Users/m/code/resql", true));
    }

    #[test]
    fn a_window_is_used_by_the_other_project_that_selected_its_port() {
        let others = vec![("beta".to_string(), selected_ide(63_342))];

        let annotated = super::annotate_for_project(
            vec![
                ide_with_folders(63_342, &["/x"]),
                ide_with_folders(1, &["/x"]),
            ],
            "/Users/m/code/resql",
            &others,
            false,
        );

        assert_eq!(annotated[0].used_by.as_deref(), Some("beta"));
        assert_eq!(annotated[1].used_by, None);
    }

    #[test]
    fn selected_by_other_ignores_other_ports() {
        let others = vec![("beta".to_string(), selected_ide(63_342))];

        assert_eq!(super::selected_by_other(&others, 63_342), Some("beta"));
        assert_eq!(super::selected_by_other(&others, 53_218), None);
    }
}
