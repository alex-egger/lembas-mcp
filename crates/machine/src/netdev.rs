//! Per-interface network counters, as a rate over the window since the last call.
//!
//! `/proc/net/dev` counts since boot. The tool keeps the previous reading so a second
//! call answers with what moved in between, which is what "is this link busy" means.
//!
//! Loopback is left out. It is traffic the machine had with itself, and on a busy service
//! it drowns the interfaces that answer the question. The exclusion is stated rather than
//! silent: the tool description says so and the interface is named here.

use std::collections::HashMap;
use std::fs;
use std::time::Instant;

use serde::Serialize;

/// How many counters `/proc/net/dev` writes after an interface's name.
const FIELDS: usize = 16;

/// The interface that carries traffic the machine has with itself.
const LOOPBACK: &str = "lo";

/// One interface's counters at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub rx_dropped: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub tx_dropped: u64,
}

/// One reading of every interface.
#[derive(Debug, Clone)]
pub struct Sample {
    pub at: Instant,
    pub interfaces: HashMap<String, Counters>,
}

/// One interface's counters over the window.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct InterfaceIo {
    pub interface: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
}

/// The answer to `netdev`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct NetIo {
    /// Seconds since the previous call. Null on the first call.
    pub window_seconds: Option<f64>,
    /// Busiest interface first.
    pub interfaces: Vec<InterfaceIo>,
    /// How many interfaces were left out to keep the answer small.
    pub omitted: usize,
}

/// Parse `/proc/net/dev`.
///
/// The two header lines carry no colon and are skipped, along with any line the kernel
/// wrote with fewer counters than this reads: that would otherwise read as an interface
/// that has never moved a byte.
pub fn parse(text: &str) -> HashMap<String, Counters> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let fields: Vec<&str> = rest.split_whitespace().collect();
            if fields.len() < FIELDS {
                return None;
            }
            let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
            Some((
                name.trim().to_string(),
                Counters {
                    rx_bytes: number(0)?,
                    rx_packets: number(1)?,
                    rx_errors: number(2)?,
                    rx_dropped: number(3)?,
                    tx_bytes: number(8)?,
                    tx_packets: number(9)?,
                    tx_errors: number(10)?,
                    tx_dropped: number(11)?,
                },
            ))
        })
        .collect()
}

/// Read every interface the kernel reports.
pub fn read() -> Option<Sample> {
    let text = fs::read_to_string("/proc/net/dev").ok()?;
    Some(Sample {
        at: Instant::now(),
        interfaces: parse(&text),
    })
}

/// What each interface moved between two readings, busiest first.
///
/// With no earlier reading the counters are since boot, which the answer says through a
/// null window rather than by pretending they are a rate. An interface with no earlier
/// reading reports what it has carried since it appeared, which is a floor for the window
/// rather than a rate over it.
pub fn rows(now: &Sample, previous: Option<&Sample>) -> Vec<InterfaceIo> {
    let mut rows: Vec<InterfaceIo> = now
        .interfaces
        .iter()
        .filter(|(interface, _)| interface.as_str() != LOOPBACK)
        .map(|(interface, counters)| {
            let before = previous
                .and_then(|sample| sample.interfaces.get(interface))
                .copied()
                .unwrap_or_default();
            InterfaceIo {
                interface: interface.clone(),
                rx_bytes: counters.rx_bytes.saturating_sub(before.rx_bytes),
                tx_bytes: counters.tx_bytes.saturating_sub(before.tx_bytes),
                rx_packets: counters.rx_packets.saturating_sub(before.rx_packets),
                tx_packets: counters.tx_packets.saturating_sub(before.tx_packets),
                rx_errors: counters.rx_errors.saturating_sub(before.rx_errors),
                tx_errors: counters.tx_errors.saturating_sub(before.tx_errors),
                rx_dropped: counters.rx_dropped.saturating_sub(before.rx_dropped),
                tx_dropped: counters.tx_dropped.saturating_sub(before.tx_dropped),
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        b.rx_bytes
            .saturating_add(b.tx_bytes)
            .cmp(&a.rx_bytes.saturating_add(a.tx_bytes))
            .then(a.interface.cmp(&b.interface))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 310355106  722659    0    0    0     0          0         0 310355106  722659    0    0    0     0       0          0
 wlan0: 9989432968 9014201    0 28709    0     0          0         0 4516322594 5484436    0   12    0     0       0          0
proton0: 9602409764 8858746    0    0    0     0          0         0 4285368068 5474173    0    0    0     0       0          0
";

    fn sample(text: &str) -> Sample {
        Sample {
            at: Instant::now(),
            interfaces: parse(text),
        }
    }

    #[test]
    fn reads_the_counters_of_an_interface() {
        let interfaces = parse(SAMPLE);
        assert_eq!(interfaces.len(), 3, "the header lines are not interfaces");
        let wlan = interfaces.get("wlan0").expect("the interface is there");
        assert_eq!(wlan.rx_bytes, 9_989_432_968);
        assert_eq!(wlan.rx_packets, 9_014_201);
        assert_eq!(wlan.rx_errors, 0);
        assert_eq!(wlan.rx_dropped, 28_709);
        assert_eq!(wlan.tx_bytes, 4_516_322_594);
        assert_eq!(wlan.tx_packets, 5_484_436);
        assert_eq!(wlan.tx_dropped, 12);
    }

    #[test]
    fn leaves_out_a_line_with_too_few_counters() {
        assert!(parse("  wlan0: 1 2 3\n").is_empty());
    }

    #[test]
    fn leaves_loopback_out_of_the_answer() {
        let rows = rows(&sample(SAMPLE), None);
        assert!(rows.iter().all(|row| row.interface != "lo"));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn lists_the_busiest_interface_first() {
        let rows = rows(&sample(SAMPLE), None);
        assert_eq!(rows[0].interface, "wlan0");
        assert_eq!(rows[1].interface, "proton0");
    }

    #[test]
    fn subtracts_an_earlier_reading() {
        let before = sample(SAMPLE);
        let mut after = sample(SAMPLE);
        let counters = after
            .interfaces
            .get_mut("wlan0")
            .expect("the interface is there");
        counters.rx_bytes += 1_000;
        counters.tx_dropped += 3;

        let rows = rows(&after, Some(&before));
        let wlan = rows
            .iter()
            .find(|row| row.interface == "wlan0")
            .expect("the interface is there");
        assert_eq!(wlan.rx_bytes, 1_000);
        assert_eq!(wlan.tx_dropped, 3);
        assert_eq!(wlan.rx_packets, 0);
    }

    #[test]
    fn reads_this_machine() {
        let sample = read().expect("this machine reports network interfaces");
        assert!(!sample.interfaces.is_empty());
    }
}
