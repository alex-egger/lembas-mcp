//! One answer to "is this machine all right", against what it is usually like.
//!
//! Every other tool here answers one question. The question people actually ask is
//! whether something is wrong, which means joining load, CPU, memory, disk, pressure and
//! the limits of the control group, and comparing them with what this machine normally
//! does. This does that in one call, and answers "nothing is wrong" in a few dozen bytes
//! when that is the answer.
//!
//! A figure on its own is not an answer. Eighty percent of memory used is fine on a
//! machine that always sits there and a warning on one that usually idles at twenty, so
//! every finding carries the baseline it was judged against where there is one.

use std::collections::VecDeque;
use std::fs;
use std::time::Instant;

use serde::Serialize;

use crate::cpustat::CpuTimes;
use crate::{cgroup, loadavg, meminfo, mounts, pressure, process};

/// How many earlier samples a baseline is drawn from.
const BASELINE_LEN: usize = 32;
/// Below this many earlier samples there is no baseline worth comparing against.
const MIN_BASELINE: usize = 3;
/// Most findings one answer may carry.
pub const MAX_FINDINGS: usize = 20;

/// Where a figure starts to matter.
///
/// Past `warn` it is worth saying out loud and past `critical` it is the reason the
/// machine is slow. Under `floor` it is too small for a change against the baseline to
/// mean anything, which is what keeps a quiet machine from reporting noise.
struct Threshold {
    warn: f64,
    critical: f64,
    floor: f64,
}

const CPU_BUSY: Threshold = Threshold {
    warn: 85.0,
    critical: 95.0,
    floor: 50.0,
};
const LOAD: Threshold = Threshold {
    warn: 1.0,
    critical: 2.0,
    floor: 1.0,
};
const MEMORY: Threshold = Threshold {
    warn: 85.0,
    critical: 95.0,
    floor: 80.0,
};
/// A filesystem does not get unusually full, it just fills, so the floor is set above
/// any figure a percentage can reach and the baseline never raises this one on its own.
const DISK: Threshold = Threshold {
    warn: 85.0,
    critical: 95.0,
    floor: 101.0,
};
const STALL: Threshold = Threshold {
    warn: 5.0,
    critical: 20.0,
    floor: 2.0,
};
const CPU_STALL: Threshold = Threshold {
    warn: 10.0,
    critical: 40.0,
    floor: 5.0,
};
const THROTTLED: Threshold = Threshold {
    warn: 5.0,
    critical: 25.0,
    floor: 5.0,
};
const CGROUP_MEMORY: Threshold = Threshold {
    warn: 85.0,
    critical: 95.0,
    floor: 80.0,
};

/// One thing that is worth saying about this machine.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Finding {
    /// `cpu`, `memory`, `disk`, `io` or `cgroup`.
    pub area: String,
    /// `ok`, `warn` or `critical`.
    pub level: String,
    /// One line, such as `memory 91% used`.
    pub detail: String,
    pub value: Option<f64>,
    /// The median of the recent samples, where there are enough of them to draw one.
    pub baseline: Option<f64>,
}

/// The answer to `health`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Health {
    /// The worst level across every finding.
    pub status: String,
    /// Worst first. Empty when nothing is wrong, which is the point of the tool.
    pub findings: Vec<Finding>,
    /// How many areas were checked, so an empty list reads as "all clear" rather than as
    /// "nothing was looked at".
    pub checked: usize,
    /// How many earlier samples the baseline is drawn from.
    pub baseline_samples: usize,
    /// How far back the oldest of those samples goes, in seconds.
    pub baseline_age_seconds: Option<f64>,
    /// How many findings were left out to keep the answer small.
    pub omitted: usize,
}

/// One moment's vital signs. Every figure is optional, because a machine that cannot
/// answer one of them should say so rather than report a zero that reads as "fine".
#[derive(Debug, Clone)]
pub struct Sample {
    pub at: Instant,
    /// The aggregate CPU counters, kept so the next sample can be a rate over the gap.
    pub times: Option<CpuTimes>,
    pub cpu_busy_pct: Option<f64>,
    pub load_per_cpu: Option<f64>,
    pub mem_used_pct: Option<f64>,
    pub disk_used_pct: Option<f64>,
    pub disk_mount: Option<String>,
    pub cpu_stall: Option<f64>,
    pub mem_stall: Option<f64>,
    pub io_stall: Option<f64>,
    pub throttled_pct: Option<f64>,
    pub cgroup_memory_pct: Option<f64>,
}

/// The samples a baseline is drawn from, oldest first.
#[derive(Debug, Clone, Default)]
pub struct History {
    samples: VecDeque<Sample>,
}

impl History {
    /// Add a sample, dropping the oldest once the baseline is as long as it gets.
    pub fn push(&mut self, sample: Sample) {
        if self.samples.len() == BASELINE_LEN {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The most recent sample, which is what the next one is measured against.
    pub fn last(&self) -> Option<&Sample> {
        self.samples.back()
    }

    /// The median of one figure across the baseline, or nothing when there is not enough
    /// history for a median to mean anything.
    pub fn median(&self, pick: impl Fn(&Sample) -> Option<f64>) -> Option<f64> {
        if self.samples.len() < MIN_BASELINE {
            return None;
        }
        let mut values: Vec<f64> = self.samples.iter().filter_map(pick).collect();
        if values.is_empty() {
            return None;
        }
        values.sort_by(|a, b| a.total_cmp(b));
        let middle = values.len() / 2;
        Some(if values.len() % 2 == 1 {
            values[middle]
        } else {
            (values[middle - 1] + values[middle]) / 2.0
        })
    }

    /// How far back the baseline reaches, in seconds.
    pub fn age_seconds(&self, now: Instant) -> Option<f64> {
        self.samples
            .front()
            .map(|oldest| now.saturating_duration_since(oldest.at).as_secs_f64())
    }
}

/// Take a sample, using the previous one to turn CPU counters into a rate.
pub fn sample(previous: Option<&Sample>) -> Sample {
    let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
    let times = crate::cpustat::parse(&stat)
        .into_iter()
        .find(|(name, _)| name == "cpu")
        .map(|(_, times)| times);
    let cpu_busy_pct = match (
        previous.and_then(|earlier| earlier.times.as_ref()),
        times.as_ref(),
    ) {
        (Some(before), Some(after)) => crate::cpustat::usage_between(before, after),
        _ => None,
    };

    let cpus = loadavg::count_cpus(&stat).max(1);
    let load_per_cpu = fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|text| loadavg::parse_loadavg(&text))
        .map(|averages| averages.load_1m / f64::from(cpus));

    let mem_used_pct = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| meminfo::parse(&text))
        .map(|memory| 100.0 - memory.available_pct);

    let fullest = fs::read_to_string("/proc/mounts")
        .ok()
        .and_then(|text| mounts::fullest(&text));

    let stalls = pressure::read_all().unwrap_or_default();
    let stall = |resource: &str| {
        stalls
            .iter()
            .find(|stall| stall.resource == resource)
            .and_then(|stall| stall.some_avg10)
    };

    let group = process::own_pid().and_then(cgroup::read);

    Sample {
        at: Instant::now(),
        times,
        cpu_busy_pct,
        load_per_cpu,
        mem_used_pct,
        disk_used_pct: fullest.as_ref().map(|(_, used)| *used),
        disk_mount: fullest.map(|(mount, _)| mount),
        cpu_stall: stall("cpu"),
        mem_stall: stall("memory"),
        io_stall: stall("io"),
        throttled_pct: group.as_ref().and_then(|group| group.throttled_pct),
        cgroup_memory_pct: group.and_then(|group| group.memory_pct),
    }
}

/// How a figure compares with its threshold and with what this machine usually does.
fn judge(value: f64, baseline: Option<f64>, threshold: &Threshold) -> Option<&'static str> {
    if value >= threshold.critical {
        return Some("critical");
    }
    if value >= threshold.warn {
        return Some("warn");
    }
    // Unusual for this machine, and large enough that the change means something.
    let unusual = baseline.is_some_and(|usual| usual > 0.0 && value >= 2.0 * usual);
    (unusual && value >= threshold.floor).then_some("warn")
}

fn rank(level: &str) -> u8 {
    match level {
        "critical" => 2,
        "warn" => 1,
        _ => 0,
    }
}

/// What one assessment found, before any ceiling is applied to it.
#[derive(Debug, Clone)]
pub struct Assessment {
    pub status: String,
    pub findings: Vec<Finding>,
    pub checked: usize,
}

/// What one assessment collects as it goes.
struct Findings {
    rows: Vec<Finding>,
    checked: usize,
    verbose: bool,
}

impl Findings {
    /// Judge one figure, and keep it when it is worth keeping.
    ///
    /// An area with no figure is not counted as checked: a machine that could not answer
    /// must never read as a machine that was fine.
    fn consider(
        &mut self,
        area: &str,
        value: Option<f64>,
        baseline: Option<f64>,
        threshold: &Threshold,
        describe: impl FnOnce(f64) -> String,
    ) {
        let Some(value) = value else {
            return;
        };
        self.checked += 1;
        let level = judge(value, baseline, threshold);
        if level.is_some() || self.verbose {
            self.rows.push(Finding {
                area: area.to_string(),
                level: level.unwrap_or("ok").to_string(),
                detail: describe(value),
                value: Some(value),
                baseline,
            });
        }
    }
}

/// Judge a sample against its baseline.
///
/// Only what is wrong is reported unless `verbose` asks for every area, because "nothing
/// is wrong" is the answer a model needs far more often than a page of numbers that are
/// fine.
pub fn assess(current: &Sample, history: &History, verbose: bool) -> Assessment {
    let mut findings = Findings {
        rows: Vec::new(),
        checked: 0,
        verbose,
    };

    findings.consider(
        "cpu",
        current.cpu_busy_pct,
        history.median(|sample| sample.cpu_busy_pct),
        &CPU_BUSY,
        |value| format!("cpu {value:.0}% busy"),
    );
    findings.consider(
        "cpu",
        current.load_per_cpu,
        history.median(|sample| sample.load_per_cpu),
        &LOAD,
        |value| format!("load {value:.2} per cpu"),
    );
    findings.consider(
        "memory",
        current.mem_used_pct,
        history.median(|sample| sample.mem_used_pct),
        &MEMORY,
        |value| format!("memory {value:.0}% used"),
    );
    findings.consider(
        "memory",
        current.mem_stall,
        history.median(|sample| sample.mem_stall),
        &STALL,
        |value| format!("memory stalled {value:.1}% of the last 10s"),
    );
    findings.consider(
        "cpu",
        current.cpu_stall,
        history.median(|sample| sample.cpu_stall),
        &CPU_STALL,
        |value| format!("cpu stalled {value:.1}% of the last 10s"),
    );
    findings.consider(
        "io",
        current.io_stall,
        history.median(|sample| sample.io_stall),
        &STALL,
        |value| format!("io stalled {value:.1}% of the last 10s"),
    );
    findings.consider(
        "cgroup",
        current.throttled_pct,
        history.median(|sample| sample.throttled_pct),
        &THROTTLED,
        |value| format!("cpu throttled in {value:.0}% of periods"),
    );
    findings.consider(
        "cgroup",
        current.cgroup_memory_pct,
        history.median(|sample| sample.cgroup_memory_pct),
        &CGROUP_MEMORY,
        |value| format!("cgroup memory {value:.0}% of its limit"),
    );
    findings.consider("disk", current.disk_used_pct, None, &DISK, |value| {
        let mount = current.disk_mount.as_deref().unwrap_or("a filesystem");
        format!("{mount} {value:.0}% full")
    });

    let Findings {
        mut rows, checked, ..
    } = findings;

    rows.sort_by(|a, b| {
        rank(&b.level)
            .cmp(&rank(&a.level))
            .then(b.value.unwrap_or(0.0).total_cmp(&a.value.unwrap_or(0.0)))
    });

    let status = match rows.iter().map(|finding| rank(&finding.level)).max() {
        Some(2) => "critical",
        Some(1) => "warn",
        _ => "ok",
    };

    Assessment {
        status: status.to_string(),
        findings: rows,
        checked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm() -> Sample {
        Sample {
            at: Instant::now(),
            times: None,
            cpu_busy_pct: Some(4.0),
            load_per_cpu: Some(0.1),
            mem_used_pct: Some(20.0),
            disk_used_pct: Some(40.0),
            disk_mount: Some("/".to_string()),
            cpu_stall: Some(0.0),
            mem_stall: Some(0.0),
            io_stall: Some(0.0),
            throttled_pct: Some(0.0),
            cgroup_memory_pct: None,
        }
    }

    fn history_of(samples: &[Sample]) -> History {
        let mut history = History::default();
        for sample in samples {
            history.push(sample.clone());
        }
        history
    }

    #[test]
    fn says_nothing_is_wrong_when_nothing_is() {
        let assessment = assess(&calm(), &History::default(), false);
        assert_eq!(assessment.status, "ok");
        assert!(assessment.findings.is_empty());
        assert_eq!(
            assessment.checked, 8,
            "every area with a figure was checked"
        );
    }

    #[test]
    fn lists_every_area_when_asked_to() {
        let assessment = assess(&calm(), &History::default(), true);
        assert_eq!(assessment.findings.len(), 8);
        assert!(assessment.findings.iter().all(|f| f.level == "ok"));
    }

    #[test]
    fn reports_what_is_wrong_worst_first() {
        let mut current = calm();
        current.mem_used_pct = Some(97.0);
        current.disk_used_pct = Some(88.0);

        let assessment = assess(&current, &History::default(), false);

        assert_eq!(assessment.status, "critical");
        assert_eq!(assessment.findings.len(), 2);
        assert_eq!(assessment.findings[0].area, "memory");
        assert_eq!(assessment.findings[0].level, "critical");
        assert_eq!(assessment.findings[1].area, "disk");
        assert_eq!(assessment.findings[1].level, "warn");
    }

    #[test]
    fn names_the_filesystem_that_is_full() {
        let mut current = calm();
        current.disk_used_pct = Some(96.0);
        current.disk_mount = Some("/var".to_string());

        let assessment = assess(&current, &History::default(), false);

        assert_eq!(assessment.findings[0].detail, "/var 96% full");
    }

    #[test]
    fn a_figure_with_no_baseline_is_judged_on_its_own() {
        // Under the threshold and with no history, so nothing is said.
        assert_eq!(judge(40.0, None, &CPU_BUSY), None);
        assert_eq!(judge(90.0, None, &CPU_BUSY), Some("warn"));
    }

    #[test]
    fn a_figure_far_above_its_baseline_is_a_warning() {
        // Sixty percent busy is under the threshold, but four times what this machine
        // usually does and large enough to mean something.
        assert_eq!(judge(60.0, Some(15.0), &CPU_BUSY), Some("warn"));
    }

    #[test]
    fn a_small_change_against_the_baseline_is_not() {
        // Three times the usual figure, but both numbers are too small to be about
        // anything: a stall of 1.5% where this machine usually sees 0.5% is noise.
        assert_eq!(judge(8.0, Some(4.0), &CPU_BUSY), None);
        assert_eq!(judge(1.5, Some(0.5), &STALL), None);
    }

    #[test]
    fn a_change_past_the_floor_is_worth_saying() {
        // The same shape of change, but large enough that it means something.
        assert_eq!(judge(3.0, Some(1.0), &STALL), Some("warn"));
    }

    #[test]
    fn a_figure_already_past_its_threshold_is_not_downgraded() {
        assert_eq!(judge(96.0, Some(90.0), &MEMORY), Some("critical"));
    }

    #[test]
    fn a_filesystem_is_never_judged_against_a_baseline() {
        // Ninety percent full is a warning whatever it used to be, and a rise from ten
        // percent is not what makes it one.
        assert_eq!(judge(90.0, Some(10.0), &DISK), Some("warn"));
        assert_eq!(judge(50.0, Some(10.0), &DISK), None);
    }

    #[test]
    fn a_baseline_needs_enough_samples_to_mean_anything() {
        let history = history_of(&[calm(), calm()]);
        assert_eq!(history.median(|sample| sample.cpu_busy_pct), None);

        let history = history_of(&[calm(), calm(), calm()]);
        assert_eq!(history.median(|sample| sample.cpu_busy_pct), Some(4.0));
    }

    #[test]
    fn a_median_ignores_the_figures_a_sample_did_not_have() {
        let mut without = calm();
        without.cpu_busy_pct = None;
        let history = history_of(&[calm(), without, calm(), calm()]);
        assert_eq!(history.median(|sample| sample.cpu_busy_pct), Some(4.0));
    }

    #[test]
    fn a_baseline_forgets_its_oldest_sample() {
        let mut history = History::default();
        for _ in 0..(BASELINE_LEN + 4) {
            history.push(calm());
        }
        assert_eq!(history.len(), BASELINE_LEN);
    }

    #[test]
    fn an_area_with_no_figure_is_not_counted_as_checked() {
        let mut current = calm();
        current.cpu_busy_pct = None;
        current.io_stall = None;
        let assessment = assess(&current, &History::default(), true);
        assert_eq!(assessment.checked, 6);
        assert_eq!(assessment.findings.len(), 6);
    }
}
