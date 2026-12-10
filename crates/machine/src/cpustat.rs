//! `/proc/stat`: how much time each processor has spent, and on what.

use serde::Serialize;

/// One processor's time counters, in the kernel's own units, which are clock ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    pub fn total(&self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }

    /// Everything that is not idle or waiting on input.
    pub fn busy(&self) -> u64 {
        self.total() - self.idle - self.iowait
    }
}

/// Parse `/proc/stat`, returning the aggregate line and one entry per processor.
///
/// Only lines named `cpu` or `cpuN` are kept; the rest of the file is interrupts and
/// context switches, which no tool here needs.
pub fn parse(text: &str) -> Vec<(String, CpuTimes)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        if name != "cpu"
            && !(name.starts_with("cpu") && name[3..].chars().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        let mut times = CpuTimes::default();
        let mut values = fields.filter_map(|field| field.parse::<u64>().ok());
        times.user = values.next().unwrap_or(0);
        times.nice = values.next().unwrap_or(0);
        times.system = values.next().unwrap_or(0);
        times.idle = values.next().unwrap_or(0);
        times.iowait = values.next().unwrap_or(0);
        times.irq = values.next().unwrap_or(0);
        times.softirq = values.next().unwrap_or(0);
        times.steal = values.next().unwrap_or(0);
        out.push((name.to_string(), times));
    }
    out
}

/// How busy a processor was between two samples, as a percentage.
///
/// `None` when no time passed, which is the honest answer rather than a zero.
pub fn usage_between(before: &CpuTimes, after: &CpuTimes) -> Option<f64> {
    let total = after.total().saturating_sub(before.total());
    if total == 0 {
        return None;
    }
    let busy = after.busy().saturating_sub(before.busy());
    Some(100.0 * busy as f64 / total as f64)
}

/// One processor's share of the window.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CpuRow {
    pub cpu: u32,
    pub busy_pct: f64,
}

/// The answer to `cpu_usage`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CpuUsage {
    pub window_ms: u64,
    /// Across every processor.
    pub overall_pct: f64,
    pub cpus: Vec<CpuRow>,
    /// How many processors were left out to keep the answer small.
    pub omitted: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "cpu  100 0 50 900 0 0 0 0 0 0
cpu0 50 0 25 450 0 0 0 0 0 0
cpu1 50 0 25 450 0 0 0 0 0 0
intr 12345 0 0
ctxt 987654
";

    #[test]
    fn keeps_only_cpu_lines() {
        let rows = parse(SAMPLE);
        let names: Vec<&str> = rows.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["cpu", "cpu0", "cpu1"]);
    }

    #[test]
    fn reads_the_time_fields_in_order() {
        let rows = parse(SAMPLE);
        let (_, times) = &rows[0];
        assert_eq!(times.user, 100);
        assert_eq!(times.nice, 0);
        assert_eq!(times.system, 50);
        assert_eq!(times.idle, 900);
    }

    #[test]
    fn totals_and_busy_exclude_waiting() {
        let times = CpuTimes {
            user: 100,
            system: 50,
            idle: 900,
            iowait: 40,
            ..Default::default()
        };
        assert_eq!(times.total(), 1090);
        assert_eq!(times.busy(), 150);
    }

    #[test]
    fn computes_usage_over_a_window() {
        let before = CpuTimes {
            user: 100,
            idle: 900,
            ..Default::default()
        };
        let after = CpuTimes {
            user: 200,
            idle: 900,
            ..Default::default()
        };
        // A hundred ticks of work in a hundred ticks of time.
        let usage = usage_between(&before, &after).expect("time passed");
        assert!((usage - 100.0).abs() < 1e-9);
    }

    #[test]
    fn refuses_a_window_with_no_time_in_it() {
        let same = CpuTimes {
            user: 5,
            idle: 5,
            ..Default::default()
        };
        assert!(usage_between(&same, &same).is_none());
    }

    #[test]
    fn survives_an_empty_file() {
        assert!(parse("").is_empty());
    }
}
