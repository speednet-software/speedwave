/// Memory of the host and of the Speedwave processes on it, in bytes.
#[derive(Debug, Clone, Copy)]
pub struct HostMemory {
    /// Physical memory of the host.
    pub host_total: Option<u64>,
    /// Resident memory of this process.
    pub desktop_resident: Option<u64>,
    /// Resident memory of the mcp-os process.
    pub mcp_os_resident: Option<u64>,
}

/// Reads the memory of the host and of this process and the mcp-os process.
pub fn read_host_memory() -> HostMemory {
    HostMemory {
        host_total: host_total_bytes(),
        desktop_resident: resident_bytes(std::process::id()),
        mcp_os_resident: crate::mcp_os_process::mcp_os_pid().and_then(resident_bytes),
    }
}

#[cfg(unix)]
pub(crate) fn host_total_bytes() -> Option<u64> {
    let output = crate::binary::system_command("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    parse_number(&output)
}

#[cfg(windows)]
pub(crate) fn host_total_bytes() -> Option<u64> {
    installed_bytes().or_else(usable_physical_bytes)
}

#[cfg(windows)]
pub(crate) fn resident_bytes_of_image(image: &str) -> Option<u64> {
    tasklist_resident(&format!("IMAGENAME eq {image}"))
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "GetPhysicallyInstalledSystemMemory FFI boundary"
)]
fn installed_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
    let mut kilobytes: u64 = 0;
    // SAFETY: `kilobytes` is a valid, writable u64 for the call's output parameter.
    let succeeded = unsafe { GetPhysicallyInstalledSystemMemory(&mut kilobytes) } != 0;
    (succeeded && kilobytes > 0).then(|| kilobytes * 1024)
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "GlobalMemoryStatusEx FFI boundary")]
fn usable_physical_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `status` is a fully initialised MEMORYSTATUSEX whose dwLength is set, as the API requires.
    let succeeded = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    (succeeded && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

#[cfg(unix)]
fn resident_bytes(pid: u32) -> Option<u64> {
    let output = crate::binary::system_command("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    parse_number(&output).map(|kib| kib * 1024)
}

#[cfg(windows)]
fn resident_bytes(pid: u32) -> Option<u64> {
    tasklist_resident(&format!("PID eq {pid}"))
}

#[cfg(unix)]
fn parse_number(output: &std::process::Output) -> Option<u64> {
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .ok()
        .filter(|value| *value > 0)
}

#[cfg(windows)]
fn tasklist_resident(filter: &str) -> Option<u64> {
    let output = crate::binary::system_command(
        &crate::binary::system32_dir()
            .join("tasklist.exe")
            .to_string_lossy(),
    )
    .args(["/FI", filter, "/FO", "CSV", "/NH"])
    .output()
    .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_tasklist_resident(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(any(windows, test))]
fn parse_tasklist_resident(output: &str) -> Option<u64> {
    let sizes: Vec<u64> = output
        .lines()
        .filter(|line| line.starts_with('"'))
        .filter_map(|line| line.trim_end_matches('"').rsplit("\",\"").next())
        .filter_map(|memory| {
            let digits: String = memory.chars().filter(char::is_ascii_digit).collect();
            digits.parse::<u64>().ok().filter(|kib| *kib > 0)
        })
        .map(|kib| kib * 1024)
        .collect();
    (!sizes.is_empty()).then(|| sizes.iter().sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tasklist_row_gives_the_working_set_in_bytes_whatever_the_thousands_separator() {
        let spaced = "\"vmmemWSL\",\"9812\",\"Services\",\"0\",\"4 194 304 K\"\r\n";
        let comma = "\"vmmemWSL\",\"9812\",\"Services\",\"0\",\"1,024 K\"\r\n";
        let dotted = "\"vmmemWSL\",\"9812\",\"Services\",\"0\",\"2.048 K\"\r\n";

        assert_eq!(parse_tasklist_resident(spaced), Some(4_194_304 * 1024));
        assert_eq!(parse_tasklist_resident(comma), Some(1024 * 1024));
        assert_eq!(parse_tasklist_resident(dotted), Some(2048 * 1024));
    }

    #[test]
    fn several_tasklist_rows_add_up_and_a_message_instead_of_rows_gives_nothing() {
        let two = "\"vmmem\",\"1\",\"Services\",\"0\",\"100 K\"\r\n\"vmmem\",\"2\",\"Services\",\"0\",\"50 K\"\r\n";
        let none = "INFO: No tasks are running which match the specified criteria.\r\n";

        assert_eq!(parse_tasklist_resident(two), Some(150 * 1024));
        assert_eq!(parse_tasklist_resident(none), None);
        assert_eq!(parse_tasklist_resident(""), None);
        assert_eq!(
            parse_tasklist_resident("\"vmmem\",\"1\",\"Services\",\"0\",\"0 K\"\r\n"),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn this_process_has_resident_memory_and_a_dead_pid_has_none() {
        assert!(resident_bytes(std::process::id()).is_some_and(|bytes| bytes > 0));
        assert_eq!(resident_bytes(999_999_999), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_host_reports_its_physical_memory_and_this_process_its_working_set() {
        assert!(host_total_bytes().is_some_and(|bytes| bytes >= 1 << 30));
        assert!(resident_bytes(std::process::id()).is_some_and(|bytes| bytes > 0));
    }

    #[test]
    fn the_host_memory_read_knows_this_process() {
        assert!(read_host_memory().desktop_resident.is_some());
    }
}
