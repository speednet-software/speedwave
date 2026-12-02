#[cfg(unix)]
pub(crate) fn is_node_process(pid: u32) -> bool {
    let output = crate::binary::system_command("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output();
    match output {
        Ok(o) if o.status.success() => {
            let comm = String::from_utf8_lossy(&o.stdout);
            comm.trim().contains("node")
        }
        _ => false,
    }
}

#[cfg(windows)]
pub(crate) fn is_node_process(pid: u32) -> bool {
    let output = crate::binary::system_command("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output();
    match output {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            text.to_lowercase().contains("node")
        }
        _ => false,
    }
}

#[cfg(unix)]
pub(crate) fn kill_process(pid: u32) {
    let _ = crate::binary::system_command("kill")
        .args(["-TERM", &pid.to_string()])
        .status();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let _ = crate::binary::system_command("kill")
        .args(["-KILL", &pid.to_string()])
        .status();
}

#[cfg(windows)]
pub(crate) fn kill_process(pid: u32) {
    let _ = crate::binary::system_command("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_node_process_returns_false_for_pid_1() {
        assert!(!is_node_process(1));
    }

    #[cfg(unix)]
    #[test]
    fn is_node_process_returns_false_for_nonexistent_pid() {
        assert!(!is_node_process(u32::MAX - 1));
    }
}
