//! Per-device block I/O, as a rate over the window since the last call.
//!
//! `/proc/diskstats` counts since boot, which is not what "is this disk busy" means. The
//! tool keeps the previous reading so a second call answers with what happened in
//! between, which is the same shape `top_processes` uses.

use std::collections::HashMap;
use std::fs;
use std::time::Instant;

use serde::Serialize;

/// Sectors in `/proc/diskstats` are always 512 bytes, whatever the device's own block size.
const SECTOR_BYTES: u64 = 512;

/// One device's counters at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub reads: u64,
    pub writes: u64,
    pub sectors_read: u64,
    pub sectors_written: u64,
    /// Milliseconds the device has spent doing I/O.
    pub ms_io: u64,
}

/// One reading of every device.
#[derive(Debug, Clone)]
pub struct Sample {
    pub at: Instant,
    pub devices: HashMap<String, Counters>,
}

/// One device's counters over the window.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DeviceIo {
    pub device: String,
    pub reads: u64,
    pub writes: u64,
    pub read_bytes: u64,
    pub written_bytes: u64,
    /// Milliseconds this device spent doing I/O.
    pub io_ms: u64,
}

/// The answer to `disk_io`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DiskIo {
    /// Seconds since the previous call. Null on the first call.
    pub window_seconds: Option<f64>,
    /// Busiest device first.
    pub devices: Vec<DeviceIo>,
    /// How many devices were left out to keep the answer small.
    pub omitted: usize,
}

/// Parse `/proc/diskstats`.
///
/// A line the kernel wrote before these counters existed is left out rather than read as
/// zero, which would look like a device that has never been touched.
pub fn parse(text: &str) -> HashMap<String, Counters> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // Major, minor and name, then the counters. Every figure read here is one
            // the kernel has written since 2.6, so a line without them is not a device.
            let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
            Some((
                fields.get(2)?.to_string(),
                Counters {
                    reads: number(3)?,
                    sectors_read: number(5)?,
                    writes: number(7)?,
                    sectors_written: number(9)?,
                    ms_io: number(12)?,
                },
            ))
        })
        .collect()
}

/// Read every device the kernel reports.
pub fn read() -> Option<Sample> {
    let text = fs::read_to_string("/proc/diskstats").ok()?;
    Some(Sample {
        at: Instant::now(),
        devices: parse(&text),
    })
}

/// Whether a device is a partition of another device in the same reading.
///
/// The whole device's counters already include its partitions' I/O, so counting both
/// would count every byte twice.
fn is_partition_of(device: &str, all: &HashMap<String, Counters>) -> bool {
    let stem = device.trim_end_matches(|c: char| c.is_ascii_digit());
    if stem.len() == device.len() {
        return false;
    }
    // `nvme0n1p1` and `sda1` both name their parent by dropping the digits and, where the
    // parent's own name already ends in one, the `p` that joins them.
    let parent = stem.strip_suffix('p').unwrap_or(stem);
    parent != device && all.contains_key(parent)
}

/// What each device did between two readings, busiest first.
///
/// With no earlier reading the counters are since boot, which the answer says through a
/// null window rather than by pretending they are a rate. A device with no earlier
/// reading reports what it has done since it appeared, which is a floor for the window
/// rather than a rate over it.
pub fn rows(now: &Sample, previous: Option<&Sample>) -> Vec<DeviceIo> {
    let mut rows: Vec<DeviceIo> = now
        .devices
        .iter()
        .filter(|(device, _)| !is_partition_of(device, &now.devices))
        .map(|(device, counters)| {
            let before = previous
                .and_then(|sample| sample.devices.get(device))
                .copied()
                .unwrap_or_default();
            DeviceIo {
                device: device.clone(),
                reads: counters.reads.saturating_sub(before.reads),
                writes: counters.writes.saturating_sub(before.writes),
                read_bytes: counters
                    .sectors_read
                    .saturating_sub(before.sectors_read)
                    .saturating_mul(SECTOR_BYTES),
                written_bytes: counters
                    .sectors_written
                    .saturating_sub(before.sectors_written)
                    .saturating_mul(SECTOR_BYTES),
                io_ms: counters.ms_io.saturating_sub(before.ms_io),
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        b.io_ms
            .cmp(&a.io_ms)
            .then(
                b.read_bytes
                    .saturating_add(b.written_bytes)
                    .cmp(&a.read_bytes.saturating_add(a.written_bytes)),
            )
            .then(a.device.cmp(&b.device))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = " 259       0 nvme0n1 1036033 250447 140348152 408221 16308432 88498 1090595440 4044994 0 801953 4510941 23244 20169 293227536 9993 386561 47731
 259       1 nvme0n1p1 1035982 250447 140342600 408216 16308432 88498 1090595440 4044994 0 566172 4463204 23244 20169 293227536 9993 0 0
 253       0 dm-0 968358 0 140341832 287641 15482147 0 1090595440 2988971 0 859389 3288264 43413 0 293227536 11652 0 0
";

    fn sample(text: &str) -> Sample {
        Sample {
            at: Instant::now(),
            devices: parse(text),
        }
    }

    #[test]
    fn reads_the_counters_of_a_device() {
        let devices = parse(WHOLE);
        assert_eq!(devices.len(), 3);
        let nvme = devices.get("nvme0n1").expect("the whole device is there");
        assert_eq!(nvme.reads, 1_036_033);
        assert_eq!(nvme.sectors_read, 140_348_152);
        assert_eq!(nvme.writes, 16_308_432);
        assert_eq!(nvme.sectors_written, 1_090_595_440);
        assert_eq!(nvme.ms_io, 801_953);
    }

    #[test]
    fn leaves_out_a_line_the_kernel_wrote_without_these_counters() {
        assert!(parse(" 259 0 nvme0n1 1 2 3\n").is_empty());
    }

    #[test]
    fn leaves_out_a_partition_whose_whole_device_is_listed() {
        let rows = rows(&sample(WHOLE), None);
        let names: Vec<&str> = rows.iter().map(|row| row.device.as_str()).collect();
        assert_eq!(names.len(), 2, "the partition is not counted twice");
        assert!(names.contains(&"nvme0n1"));
        assert!(names.contains(&"dm-0"));
        assert!(!names.contains(&"nvme0n1p1"));
    }

    #[test]
    fn keeps_a_partition_whose_whole_device_is_not_listed() {
        let rows = rows(
            &sample(" 259 1 nvme0n1p1 10 0 20 1 30 0 40 2 0 5 6\n"),
            None,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device, "nvme0n1p1");
    }

    #[test]
    fn keeps_a_device_whose_name_only_ends_in_a_digit() {
        // `nvme0n1` is a whole device, not a partition of `nvme0n`, and `dm-0` is not one
        // of `dm-`.
        let rows = rows(&sample(WHOLE), None);
        assert!(rows.iter().any(|row| row.device == "nvme0n1"));
        assert!(rows.iter().any(|row| row.device == "dm-0"));
    }

    #[test]
    fn reports_since_boot_when_there_is_no_earlier_reading() {
        let rows = rows(&sample(WHOLE), None);
        let nvme = rows
            .iter()
            .find(|row| row.device == "nvme0n1")
            .expect("the whole device is there");
        assert_eq!(nvme.reads, 1_036_033);
        assert_eq!(nvme.read_bytes, 140_348_152 * 512);
    }

    #[test]
    fn subtracts_an_earlier_reading() {
        let before = sample(WHOLE);
        let mut after = sample(WHOLE);
        let counters = after
            .devices
            .get_mut("nvme0n1")
            .expect("the device is there");
        counters.reads += 10;
        counters.sectors_read += 2;
        counters.ms_io += 7;

        let rows = rows(&after, Some(&before));
        let nvme = rows
            .iter()
            .find(|row| row.device == "nvme0n1")
            .expect("the whole device is there");
        assert_eq!(nvme.reads, 10);
        assert_eq!(nvme.read_bytes, 2 * 512);
        assert_eq!(nvme.io_ms, 7);
    }

    #[test]
    fn reports_a_counter_that_went_backwards_as_no_movement() {
        // A device that was removed and came back starts its counters again. The floor is
        // zero rather than a wrapped subtraction.
        let before = sample(WHOLE);
        let mut after = sample(WHOLE);
        after
            .devices
            .get_mut("nvme0n1")
            .expect("the device is there")
            .reads = 5;

        let rows = rows(&after, Some(&before));
        let nvme = rows
            .iter()
            .find(|row| row.device == "nvme0n1")
            .expect("the whole device is there");
        assert_eq!(nvme.reads, 0);
    }

    #[test]
    fn reads_this_machine() {
        let sample = read().expect("this machine reports block devices");
        assert!(!sample.devices.is_empty());
        assert!(sample.devices.keys().all(|device| !device.is_empty()));
    }
}
