//! `/proc/meminfo`, which reports every figure in kibibytes.

use std::collections::HashMap;

use serde::Serialize;

/// What memory this machine has and what is left of it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Memory {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
    pub buffers_bytes: u64,
    pub cached_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
    /// What the kernel holds in slab, and how much of that it can give back. A machine
    /// out of memory with a large slab is not leaking, it is caching.
    pub slab_bytes: u64,
    pub slab_reclaimable_bytes: u64,
    /// Pages waiting to be written to disk, which is what an I/O stall looks like from
    /// the memory side.
    pub dirty_bytes: u64,
    pub writeback_bytes: u64,
    /// Available as a share of total, as a percentage.
    pub available_pct: f64,
    /// How many processes the out-of-memory killer has ended since boot, across the
    /// whole machine. Null when the kernel does not count them, which is an older
    /// kernel rather than a machine that has never run out of memory.
    pub oom_kills: Option<u64>,
}

/// Parse `/proc/meminfo`. Returns `None` when the total is missing, which means the
/// file was not what it claims to be rather than that the machine has no memory.
///
/// The out-of-memory count is not in this file, so [`oom_kills`] leaves it `None` and
/// the caller fills it in from `/proc/vmstat`.
pub fn parse(text: &str) -> Option<Memory> {
    let mut fields: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(value) = rest.split_whitespace().next() else {
            continue;
        };
        let Ok(kib) = value.parse::<u64>() else {
            continue;
        };
        fields.insert(key.trim(), kib);
    }

    let bytes = |key: &str| fields.get(key).copied().unwrap_or(0) * 1024;
    let total = fields.get("MemTotal").copied()? * 1024;
    let available = bytes("MemAvailable");

    Some(Memory {
        total_bytes: total,
        available_bytes: available,
        free_bytes: bytes("MemFree"),
        buffers_bytes: bytes("Buffers"),
        cached_bytes: bytes("Cached"),
        swap_total_bytes: bytes("SwapTotal"),
        swap_free_bytes: bytes("SwapFree"),
        slab_bytes: bytes("Slab"),
        slab_reclaimable_bytes: bytes("SReclaimable"),
        dirty_bytes: bytes("Dirty"),
        writeback_bytes: bytes("Writeback"),
        available_pct: if total == 0 {
            0.0
        } else {
            100.0 * available as f64 / total as f64
        },
        oom_kills: None,
    })
}

/// How many processes the out-of-memory killer has ended, from `/proc/vmstat`.
///
/// `None` when the file carries no `oom_kill` line, which is a kernel that does not
/// count them rather than a machine that has never run out of memory.
pub fn oom_kills(vmstat: &str) -> Option<u64> {
    vmstat.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        (fields.next()? == "oom_kill")
            .then(|| fields.next()?.parse::<u64>().ok())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "MemTotal:       65612660 kB
MemFree:         3827136 kB
MemAvailable:   51060724 kB
Buffers:             372 kB
Cached:         47843880 kB
SwapTotal:      16777212 kB
SwapFree:       16777212 kB
";

    #[test]
    fn reads_kibibytes_as_bytes() {
        let m = parse(SAMPLE).expect("parses");
        assert_eq!(m.total_bytes, 65_612_660 * 1024);
        assert_eq!(m.available_bytes, 51_060_724 * 1024);
        assert_eq!(m.swap_total_bytes, 16_777_212 * 1024);
    }

    #[test]
    fn computes_the_available_share() {
        let m = parse(SAMPLE).expect("parses");
        let expected = 100.0 * 51_060_724.0 / 65_612_660.0;
        assert!((m.available_pct - expected).abs() < 1e-9);
    }

    #[test]
    fn missing_fields_read_as_zero() {
        let m = parse("MemTotal: 1024 kB\n").expect("parses");
        assert_eq!(m.free_bytes, 0);
        assert_eq!(m.swap_total_bytes, 0);
    }

    #[test]
    fn refuses_a_file_without_a_total() {
        assert!(parse("MemFree: 1024 kB\n").is_none());
    }

    #[test]
    fn leaves_the_out_of_memory_count_to_vmstat() {
        assert_eq!(parse(SAMPLE).expect("parses").oom_kills, None);
    }

    const VMSTAT: &str = "nr_free_pages 956784
nr_zone_inactive_anon 0
oom_kill 3
nr_tlb_remote_flush 12
";

    #[test]
    fn counts_the_processes_the_out_of_memory_killer_ended() {
        assert_eq!(oom_kills(VMSTAT), Some(3));
        assert_eq!(oom_kills("oom_kill 0\n"), Some(0));
    }

    #[test]
    fn reads_no_count_from_a_kernel_that_keeps_none() {
        assert_eq!(oom_kills("nr_free_pages 956784\n"), None);
        assert_eq!(oom_kills(""), None);
    }

    #[test]
    fn reads_no_count_from_a_line_it_cannot_parse() {
        assert_eq!(oom_kills("oom_kill\n"), None);
        assert_eq!(oom_kills("oom_kill lots\n"), None);
    }

    #[test]
    fn ignores_lines_it_cannot_read() {
        let text = "nonsense\nMemTotal: 2048 kB\nMemFree: not a number\n";
        let m = parse(text).expect("parses");
        assert_eq!(m.total_bytes, 2048 * 1024);
        assert_eq!(m.free_bytes, 0);
    }
}
