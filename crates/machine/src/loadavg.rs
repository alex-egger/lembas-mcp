//! `/proc/loadavg` and `/proc/uptime`, and how many CPUs the load is spread across.

use serde::Serialize;

/// How busy this machine is.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Load {
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub running_tasks: u32,
    pub total_tasks: u32,
    pub uptime_seconds: f64,
    /// How many CPUs the averages are spread across: a load of 1.0 on one CPU is saturated.
    pub cpus: u32,
}

/// The five numbers `/proc/loadavg` carries, before uptime and CPUs are added.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoadAverages {
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub running_tasks: u32,
    pub total_tasks: u32,
}

/// Parse `/proc/loadavg`, whose shape is `1m 5m 15m running/total lastpid`.
pub fn parse_loadavg(text: &str) -> Option<LoadAverages> {
    let mut fields = text.split_whitespace();
    let load_1m = fields.next()?.parse().ok()?;
    let load_5m = fields.next()?.parse().ok()?;
    let load_15m = fields.next()?.parse().ok()?;
    let (running, total) = fields.next()?.split_once('/')?;
    Some(LoadAverages {
        load_1m,
        load_5m,
        load_15m,
        running_tasks: running.parse().ok()?,
        total_tasks: total.parse().ok()?,
    })
}

/// Parse `/proc/uptime`, whose first field is seconds since boot.
pub fn parse_uptime(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}

/// Count the per-CPU lines in `/proc/stat`, which are `cpu0`, `cpu1` and so on.
pub fn count_cpus(stat: &str) -> u32 {
    stat.lines()
        .filter_map(|line| line.strip_prefix("cpu"))
        .filter(|rest| !rest.is_empty() && rest.starts_with(|c: char| c.is_ascii_digit()))
        .count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_load_and_tasks() {
        let l = parse_loadavg("14.62 11.22 9.59 13/1690 123848").expect("parses");
        assert_eq!(l.load_1m, 14.62);
        assert_eq!(l.load_5m, 11.22);
        assert_eq!(l.load_15m, 9.59);
        assert_eq!(l.running_tasks, 13);
        assert_eq!(l.total_tasks, 1690);
    }

    #[test]
    fn refuses_a_short_line() {
        assert!(parse_loadavg("1.0 2.0").is_none());
    }

    #[test]
    fn reads_uptime() {
        assert_eq!(parse_uptime("40099.81 73526.97").expect("parses"), 40099.81);
    }

    #[test]
    fn counts_only_per_cpu_lines() {
        let stat = "cpu  100 0 50 900 0 0 0 0 0 0\ncpu0 50 0 25 450 0 0 0 0 0 0\ncpu1 50 0 25 450 0 0 0 0 0 0\nintr 12345\n";
        assert_eq!(count_cpus(stat), 2);
    }

    #[test]
    fn counts_no_cpus_in_an_empty_file() {
        assert_eq!(count_cpus(""), 0);
    }
}
