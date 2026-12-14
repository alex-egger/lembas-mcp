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
}

/// Parse `/proc/meminfo`. Returns `None` when the total is missing, which means the
/// file was not what it claims to be rather than that the machine has no memory.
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
    fn ignores_lines_it_cannot_read() {
        let text = "nonsense\nMemTotal: 2048 kB\nMemFree: not a number\n";
        let m = parse(text).expect("parses");
        assert_eq!(m.total_bytes, 2048 * 1024);
        assert_eq!(m.free_bytes, 0);
    }
}
