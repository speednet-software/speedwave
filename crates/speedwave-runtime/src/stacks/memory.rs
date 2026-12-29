use super::report::ServiceMemory;
use serde::Deserialize;
use std::collections::HashMap;

const SIZE_UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MemInfo {
    pub(super) total: u64,
    pub(super) available: u64,
}

#[derive(Deserialize)]
struct StatsRow {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "MemUsage")]
    mem_usage: String,
}

pub(super) fn parse_stats(output: &str) -> anyhow::Result<HashMap<String, ServiceMemory>> {
    let mut memory = HashMap::new();
    for line in output.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let row: StatsRow = serde_json::from_str(line)
            .map_err(|e| anyhow::anyhow!("unreadable container stats line: {e}"))?;
        if let Some(reading) = row.memory().filter(|_| !row.id.is_empty()) {
            memory.insert(row.id, reading);
        }
    }
    Ok(memory)
}

pub(super) fn parse_meminfo(text: &str) -> anyhow::Result<MemInfo> {
    Ok(MemInfo {
        total: meminfo_bytes(text, "MemTotal")?,
        available: meminfo_bytes(text, "MemAvailable")?,
    })
}

impl MemInfo {
    pub(super) fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
}

impl StatsRow {
    fn memory(&self) -> Option<ServiceMemory> {
        let (used, limit) = self.mem_usage.split_once(" / ")?;
        let (used, limit) = (parse_size(used)?, parse_size(limit)?);
        (limit > 0).then_some(ServiceMemory { used, limit })
    }
}

fn meminfo_bytes(text: &str, key: &str) -> anyhow::Result<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kib| kib * 1024)
        .ok_or_else(|| anyhow::anyhow!("{key} is missing or unreadable in /proc/meminfo"))
}

fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let (number, unit) = text.split_at(text.find(|c: char| c.is_ascii_alphabetic())?);
    let exponent = SIZE_UNITS.iter().position(|known| *known == unit)?;
    let value: f64 = number.parse().ok()?;
    (value.is_finite() && value >= 0.0)
        .then(|| (value * 1024f64.powi(exponent as i32)).round() as u64)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    fn row(id: &str, mem_usage: &str) -> String {
        serde_json::json!({
            "Name": format!("speedwave_acme_{id}"),
            "ID": id,
            "CPUPerc": "0.50%",
            "MemUsage": mem_usage,
            "MemPerc": "8.93%",
            "NetIO": "1.2kB / 3.4kB",
            "BlockIO": "0B / 0B",
            "PIDs": "3",
        })
        .to_string()
    }

    #[test]
    fn a_stats_row_gives_the_bytes_in_use_and_the_limit_of_its_container() {
        let output = [
            row("a1", "192MiB / 512MiB"),
            row("b2", "1.5GiB / 14GiB"),
            row("c3", "0B / 128MiB"),
        ]
        .join("\n");

        let memory = parse_stats(&output).unwrap();

        assert_eq!(
            memory["a1"],
            ServiceMemory {
                used: 192 * MIB,
                limit: 512 * MIB
            }
        );
        assert_eq!(
            memory["b2"],
            ServiceMemory {
                used: 1536 * MIB,
                limit: 14 * 1024 * MIB
            }
        );
        assert_eq!(memory["c3"].used, 0);
    }

    #[test]
    fn a_size_printed_with_four_digits_is_rounded_to_the_nearest_byte() {
        let memory = parse_stats(&row("a1", "11.43MiB / 128MiB")).unwrap();

        assert_eq!(memory["a1"].used, (11.43 * MIB as f64).round() as u64);
    }

    #[test]
    fn a_row_without_a_limit_or_an_id_gives_no_entry() {
        let output = [row("a1", "0B / 0B"), row("", "10MiB / 128MiB")].join("\n");

        let memory = parse_stats(&output).unwrap();

        assert!(memory.is_empty());
    }

    #[test]
    fn a_row_with_a_size_that_is_not_one_gives_no_entry_and_keeps_the_others() {
        let output = [row("a1", "n/a"), row("b2", "10MiB / 128MiB")].join("\n");

        let memory = parse_stats(&output).unwrap();

        assert!(!memory.contains_key("a1"));
        assert_eq!(memory["b2"].used, 10 * MIB);
    }

    #[test]
    fn no_output_is_no_entries() {
        assert!(parse_stats("\n  \n").unwrap().is_empty());
    }

    #[test]
    fn a_line_that_is_not_json_makes_the_whole_output_unreadable() {
        let output = format!(
            "{}\nunable to get stat entry: boom",
            row("a1", "1MiB / 2MiB")
        );

        let err = parse_stats(&output).unwrap_err();

        assert!(err.to_string().contains("unreadable container stats line"));
    }

    #[test]
    fn meminfo_gives_the_total_and_the_available_memory_in_bytes() {
        let text = "MemTotal:       16384000 kB\nMemFree:         1000 kB\nMemAvailable:    8192000 kB\nBuffers: 5 kB\n";

        let info = parse_meminfo(text).unwrap();

        assert_eq!(info.total, 16_384_000 * 1024);
        assert_eq!(info.available, 8_192_000 * 1024);
        assert_eq!(info.used(), 8_192_000 * 1024);
    }

    #[test]
    fn meminfo_where_more_is_available_than_total_uses_nothing() {
        let info = parse_meminfo("MemTotal: 10 kB\nMemAvailable: 20 kB\n").unwrap();

        assert_eq!(info.used(), 0);
    }

    #[test]
    fn meminfo_without_a_needed_line_names_it() {
        let missing = parse_meminfo("MemTotal: 10 kB\nMemFree: 5 kB\n").unwrap_err();
        let garbled = parse_meminfo("MemTotal: lots kB\nMemAvailable: 5 kB\n").unwrap_err();

        assert!(missing.to_string().contains("MemAvailable"), "{missing}");
        assert!(garbled.to_string().contains("MemTotal"), "{garbled}");
    }
}
