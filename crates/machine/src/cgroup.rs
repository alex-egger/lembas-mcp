//! What the control group a process is in allows it to do.
//!
//! In a container the machine can look idle while the workload is slow, because the
//! cgroup is holding it back: the CPU quota is spent for this period, or memory is at
//! its ceiling. None of that shows in the load average or in a process list, and it is
//! the usual answer to "why is this container slow".

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Where the kernel mounts the cgroup hierarchies.
const ROOT: &str = "/sys/fs/cgroup";

/// What one process's control group allows, and what it has already used.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Cgroup {
    pub pid: u32,
    /// 2 or 1, as `/proc/<pid>/cgroup` reports. 0 when it could not be told.
    pub version: u8,
    /// The path inside the hierarchy, such as `/user.slice/user-1000.slice`.
    pub path: String,
    /// How many processors the group may use at once, from its quota over its period.
    /// Null when nothing limits it.
    pub cpu_quota_cpus: Option<f64>,
    /// Periods the kernel has run for this group, and how many of them it throttled.
    pub nr_periods: Option<u64>,
    pub nr_throttled: Option<u64>,
    /// Throttled periods as a share of all periods, as a percentage.
    pub throttled_pct: Option<f64>,
    /// The memory ceiling. Null means nothing limits it, which is not the same as zero.
    pub memory_max_bytes: Option<u64>,
    pub memory_current_bytes: Option<u64>,
    /// Memory used as a share of the ceiling, as a percentage. Null without a ceiling.
    pub memory_pct: Option<f64>,
    /// How many times the out-of-memory killer has killed a task in this group. This is
    /// the answer to "why did my process disappear" that no process list can give.
    pub oom_kills: Option<u64>,
}

/// Which hierarchies a process belongs to, as `/proc/<pid>/cgroup` reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub version: u8,
    /// The unified hierarchy's path, or the first controller's path on version 1.
    pub path: String,
    /// Controller name to path, for version 1 where each controller has its own.
    pub controllers: Vec<(String, String)>,
}

/// Parse `/proc/<pid>/cgroup`, whose lines are `id:controllers:path`.
///
/// The unified hierarchy writes an empty controller list, which is how version 2 is told
/// from version 1 without asking the kernel anything else.
pub fn parse_membership(text: &str) -> Option<Membership> {
    let mut version = 0u8;
    let mut path = String::new();
    let mut controllers = Vec::new();
    let mut seen = false;

    for line in text.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(_id), Some(names), Some(where_)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        seen = true;
        if names.is_empty() {
            version = 2;
            path = where_.to_string();
        } else {
            if version == 0 {
                version = 1;
            }
            for name in names.split(',') {
                controllers.push((name.to_string(), where_.to_string()));
            }
            if path.is_empty() {
                path = where_.to_string();
            }
        }
    }

    seen.then_some(Membership {
        version,
        path,
        controllers,
    })
}

/// The lines of a `key value` file, as the kernel writes `cpu.stat` and its siblings.
fn numbers(text: &str) -> HashMap<String, u64> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let key = fields.next()?;
            let value = fields.next()?.parse::<u64>().ok()?;
            Some((key.to_string(), value))
        })
        .collect()
}

/// `cpu.max`, which is `quota period` in microseconds, or `max` when unlimited.
pub fn parse_cpu_max(text: &str) -> Option<f64> {
    let mut fields = text.split_whitespace();
    let quota = fields.next()?;
    let period: f64 = fields.next()?.parse().ok()?;
    if period <= 0.0 || quota == "max" {
        return None;
    }
    Some(quota.parse::<f64>().ok()? / period)
}

/// A ceiling the kernel writes as `max` when there is none.
pub fn parse_limit(text: &str) -> Option<u64> {
    let text = text.trim();
    if text == "max" {
        return None;
    }
    text.parse().ok()
}

/// `part` as a share of `whole`, as a percentage. Absent rather than zero when either
/// figure is missing or the whole is zero.
fn share(part: Option<u64>, whole: Option<u64>) -> Option<f64> {
    let (Some(part), Some(whole)) = (part, whole) else {
        return None;
    };
    (whole > 0).then(|| 100.0 * part as f64 / whole as f64)
}

fn read_trimmed(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name))
        .ok()
        .map(|text| text.trim().to_string())
}

/// The directory a hierarchy's files live in.
///
/// A container sees its own cgroup namespace, where the path in `/proc` is relative to a
/// mount that is already the group's root, so the joined path does not exist and the
/// mount itself is the answer.
fn locate(path: &str) -> Option<PathBuf> {
    let joined = Path::new(ROOT).join(path.trim_start_matches('/'));
    if joined.is_dir() {
        return Some(joined);
    }
    let root = PathBuf::from(ROOT);
    root.is_dir().then_some(root)
}

/// Where one version 1 controller's files live, which is a subdirectory of its own.
fn controller_dir(membership: &Membership, controller: &str) -> Option<PathBuf> {
    if membership.version == 2 {
        return locate(&membership.path);
    }
    let entry = membership
        .controllers
        .iter()
        .find(|(name, _)| name == controller)?;
    let relative = entry.1.trim_start_matches('/');
    for prefix in [controller.to_string(), format!("{controller},cpuacct")] {
        let candidate = Path::new(ROOT).join(&prefix).join(relative);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// Read what the group allows and what it has used.
///
/// `None` when `/proc/<pid>/cgroup` cannot be read, which means there is no such
/// process rather than that it is unconstrained.
pub fn read(pid: u32) -> Option<Cgroup> {
    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let membership = parse_membership(&text)?;
    let unified = locate(&membership.path);

    let cpu_dir = controller_dir(&membership, "cpu");
    let memory_dir = controller_dir(&membership, "memory");

    let cpu_quota_cpus = cpu_dir.as_deref().and_then(|dir| {
        read_trimmed(dir, "cpu.max")
            .as_deref()
            .and_then(parse_cpu_max)
            .or_else(|| {
                // Version 1 writes the same limit as two files.
                let quota = read_trimmed(dir, "cpu.cfs_quota_us")?.parse::<f64>().ok()?;
                let period = read_trimmed(dir, "cpu.cfs_period_us")?
                    .parse::<f64>()
                    .ok()?;
                (quota > 0.0 && period > 0.0).then(|| quota / period)
            })
    });

    let cpu_stat = cpu_dir
        .as_deref()
        .and_then(|dir| read_trimmed(dir, "cpu.stat"))
        .map(|text| numbers(&text))
        .unwrap_or_default();
    let nr_periods = cpu_stat.get("nr_periods").copied();
    let nr_throttled = cpu_stat.get("nr_throttled").copied();

    let memory_max_bytes = memory_dir.as_deref().and_then(|dir| {
        read_trimmed(dir, "memory.max")
            .as_deref()
            .and_then(parse_limit)
            .or_else(|| {
                read_trimmed(dir, "memory.limit_in_bytes")
                    .as_deref()
                    .and_then(parse_limit)
            })
    });
    let memory_current_bytes = memory_dir.as_deref().and_then(|dir| {
        read_trimmed(dir, "memory.current")
            .or_else(|| read_trimmed(dir, "memory.usage_in_bytes"))
            .and_then(|text| text.parse::<u64>().ok())
    });

    let oom_kills = memory_dir.as_deref().and_then(|dir| {
        read_trimmed(dir, "memory.events")
            .map(|text| numbers(&text))
            .and_then(|events| events.get("oom_kill").copied())
            .or_else(|| {
                read_trimmed(dir, "memory.oom_control")
                    .map(|text| numbers(&text))
                    .and_then(|control| control.get("oom_kill").copied())
            })
    });

    // The unified hierarchy is the one that exists when the process is in a namespace
    // that reports no path at all, so fall back to it for the version.
    let version = if membership.version == 0 {
        unified.as_ref().map_or(0, |_| 2)
    } else {
        membership.version
    };

    Some(Cgroup {
        pid,
        version,
        path: membership.path,
        cpu_quota_cpus,
        nr_periods,
        nr_throttled,
        throttled_pct: share(nr_throttled, nr_periods),
        memory_max_bytes,
        memory_current_bytes,
        memory_pct: share(memory_current_bytes, memory_max_bytes),
        oom_kills,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2: &str = "0::/user.slice/user-1000.slice/session-3.scope\n";
    const V1: &str = "12:cpu,cpuacct:/docker/abc\n11:memory:/docker/abc\n0::/\n";

    #[test]
    fn reads_a_unified_membership() {
        let membership = parse_membership(V2).expect("parses");
        assert_eq!(membership.version, 2);
        assert_eq!(
            membership.path,
            "/user.slice/user-1000.slice/session-3.scope"
        );
        assert!(membership.controllers.is_empty());
    }

    #[test]
    fn reads_a_version_one_membership() {
        let membership = parse_membership(V1).expect("parses");
        assert_eq!(
            membership.version, 2,
            "an empty controller list is the unified hierarchy"
        );
        assert_eq!(membership.path, "/");
        assert_eq!(membership.controllers.len(), 3);
    }

    #[test]
    fn reads_a_pure_version_one_membership() {
        let membership = parse_membership("12:cpu,cpuacct:/docker/abc\n11:memory:/docker/abc\n")
            .expect("parses");
        assert_eq!(membership.version, 1);
        assert_eq!(membership.path, "/docker/abc");
    }

    #[test]
    fn refuses_a_file_with_no_lines_in_it() {
        assert!(parse_membership("").is_none());
        assert!(parse_membership("nonsense\n").is_none());
    }

    #[test]
    fn reads_a_quota_as_processors() {
        assert_eq!(parse_cpu_max("50000 100000"), Some(0.5));
        assert_eq!(parse_cpu_max("200000 100000"), Some(2.0));
    }

    #[test]
    fn reads_no_quota_as_absent() {
        assert_eq!(parse_cpu_max("max 100000"), None);
        assert_eq!(parse_cpu_max("50000 0"), None);
        assert_eq!(parse_cpu_max(""), None);
    }

    #[test]
    fn reads_a_ceiling_and_an_absent_one() {
        assert_eq!(parse_limit("2147483648"), Some(2_147_483_648));
        assert_eq!(parse_limit("max"), None);
        assert_eq!(parse_limit("not a number"), None);
    }

    #[test]
    fn reads_the_counters_it_is_given() {
        let counters = numbers("usage_usec 96500661289\nnr_periods 1200\nnr_throttled 300\n");
        assert_eq!(counters.get("nr_periods"), Some(&1200));
        assert_eq!(counters.get("nr_throttled"), Some(&300));
        assert_eq!(counters.get("missing"), None);
    }

    #[test]
    fn shares_are_absent_without_both_figures() {
        assert_eq!(share(Some(300), Some(1200)), Some(25.0));
        assert_eq!(share(Some(300), None), None);
        assert_eq!(share(None, Some(1200)), None);
        assert_eq!(share(Some(0), Some(0)), None);
    }
}
