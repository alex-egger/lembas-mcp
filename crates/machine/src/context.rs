//! What this process is running inside, and what would stop a fix from working.
//!
//! A container, a seccomp filter, a read-only root and a namespace all change what an
//! answer means and whether a fix can be applied at all. This says which of them are
//! here, from what the kernel reports about this process rather than from a guess.

use std::fs;
use std::os::unix::fs::MetadataExt;

use serde::Serialize;

use crate::mounts;

/// Namespace kinds worth comparing. The kernel also exposes `pid_for_children` and
/// `time_for_children`, which say what a child would get rather than what this process is
/// in, so they are left out.
const NAMESPACES: &[&str] = &["cgroup", "ipc", "mnt", "net", "pid", "time", "user", "uts"];

/// Paths a container runtime leaves behind, and the name each is reported under.
const MARKERS: &[(&str, &str)] = &[
    ("/.dockerenv", "dockerenv"),
    ("/run/.containerenv", "containerenv"),
];

/// Words in a control group path that mean a runtime put the process there.
const CGROUP_RUNTIMES: &[&str] = &["docker", "kubepods", "containerd", "libpod", "lxc"];

/// The answer to `context`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Context {
    /// What the first process is, which is the fastest way to tell a container from a
    /// real machine: a container's is usually a shell or a supervisor.
    pub init: Option<String>,
    /// Evidence that this is a container, one entry per marker found. Empty means none
    /// was found, which is not the same as this being a real machine.
    pub container_markers: Vec<String>,
    /// How many pid namespaces deep this process is. One is the root namespace; more
    /// means something put a namespace around it.
    pub pid_namespace_depth: Option<usize>,
    /// Namespace kinds this process is in that the first process is not. Empty when none
    /// differed, and also when the first process's could not be read.
    pub namespaces_own: Vec<String>,
    /// How many namespace kinds could be compared with the first process's. Zero means
    /// the comparison could not be made, which is what an unprivileged look at another
    /// user's process gives.
    pub namespaces_checked: usize,
    /// What the kernel's seccomp filter allows: 0 none, 1 strict, 2 filter.
    pub seccomp: Option<u8>,
    /// True when the kernel refuses to let this process gain privileges, which is what
    /// makes a privilege escalation fail for a reason no permission explains.
    pub no_new_privs: Option<bool>,
    /// The security label the kernel gives this process, where it has one. Absent on a
    /// kernel with no label to give.
    pub label: Option<String>,
    /// The filesystem the root is, such as `btrfs` or `overlay`. An overlay root is what
    /// a container looks like from the inside.
    pub root_fs: Option<String>,
    /// True when the root is mounted read-only, which is the usual reason a fix cannot
    /// be applied to a machine that is otherwise fine.
    pub root_read_only: Option<bool>,
}

/// The first process's name.
fn init_name() -> Option<String> {
    let text = fs::read_to_string("/proc/1/comm").ok()?;
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// How many pid namespaces deep a process is, from the `NSpid` line of its status.
fn pid_namespace_depth(status: &str) -> Option<usize> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("NSpid:"))?;
    let depth = line.split_whitespace().count();
    (depth > 0).then_some(depth)
}

/// The seccomp mode and whether privileges can be gained, from a process's status.
fn confinement(status: &str) -> (Option<u8>, Option<bool>) {
    let field = |key: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    (
        field("Seccomp:").map(|mode| mode as u8),
        field("NoNewPrivs:").map(|value| value != 0),
    )
}

/// The security label the kernel gives this process, where it has one.
fn label() -> Option<String> {
    // A kernel with no label to give answers this read with an error rather than with an
    // empty string, so a failure here is an answer rather than a problem.
    let text = fs::read_to_string("/proc/self/attr/current").ok()?;
    let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!text.is_empty()).then(|| text.to_string())
}

/// Which container runtime, if any, a control group path names.
fn cgroup_runtime(text: &str) -> Option<&'static str> {
    CGROUP_RUNTIMES
        .iter()
        .copied()
        .find(|runtime| text.contains(runtime))
}

/// Evidence that this is a container, one entry per marker found.
fn container_markers() -> Vec<String> {
    let mut found = Vec::new();
    for (path, name) in MARKERS {
        if fs::metadata(path).is_ok() {
            found.push((*name).to_string());
        }
    }
    // The first process's control group is the container's own; this process's is the
    // fallback for a machine that will not let an unprivileged reader see it.
    let text = fs::read_to_string("/proc/1/cgroup")
        .or_else(|_| fs::read_to_string("/proc/self/cgroup"))
        .unwrap_or_default();
    if let Some(runtime) = cgroup_runtime(&text) {
        found.push(format!("cgroup:{runtime}"));
    }
    found
}

/// Which namespace kinds this process is in that the first process is not, and how many
/// could be compared at all.
fn namespaces_own() -> (Vec<String>, usize) {
    let mut own = Vec::new();
    let mut checked = 0;
    for kind in NAMESPACES {
        let (Ok(here), Ok(there)) = (
            fs::metadata(format!("/proc/self/ns/{kind}")),
            fs::metadata(format!("/proc/1/ns/{kind}")),
        ) else {
            continue;
        };
        checked += 1;
        // Two namespaces are the same when they are the same inode, whatever the link
        // text says.
        if here.ino() != there.ino() || here.dev() != there.dev() {
            own.push((*kind).to_string());
        }
    }
    (own, checked)
}

/// The filesystem the root is, and whether it is mounted read-only.
fn root() -> (Option<String>, Option<bool>) {
    let Some(text) = fs::read_to_string("/proc/mounts").ok() else {
        return (None, None);
    };
    let Some(raw) = mounts::parse(&text)
        .into_iter()
        .find(|raw| raw.mount_point == "/")
    else {
        return (None, None);
    };
    (Some(raw.fs_type), Some(raw.read_only))
}

/// What this process is running inside.
pub fn read() -> Context {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let (seccomp, no_new_privs) = confinement(&status);
    let (namespaces_own, namespaces_checked) = namespaces_own();
    let (root_fs, root_read_only) = root();

    Context {
        init: init_name(),
        container_markers: container_markers(),
        pid_namespace_depth: pid_namespace_depth(&status),
        namespaces_own,
        namespaces_checked,
        seccomp,
        no_new_privs,
        label: label(),
        root_fs,
        root_read_only,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "Name:\tlembas-machine
Seccomp:\t2
Seccomp_filters:\t1
NoNewPrivs:\t1
NSpid:\t4242\t7
";

    #[test]
    fn reads_confinement_from_a_status() {
        let (seccomp, no_new_privs) = confinement(STATUS);
        assert_eq!(seccomp, Some(2));
        assert_eq!(no_new_privs, Some(true));
    }

    #[test]
    fn reads_an_unconfined_status_as_unconfined() {
        let (seccomp, no_new_privs) = confinement("Seccomp:\t0\nNoNewPrivs:\t0\n");
        assert_eq!(seccomp, Some(0));
        assert_eq!(no_new_privs, Some(false));
    }

    #[test]
    fn reads_no_confinement_from_a_status_that_has_none() {
        let (seccomp, no_new_privs) = confinement("Name:\tinit\n");
        assert_eq!(seccomp, None);
        assert_eq!(no_new_privs, None);
    }

    #[test]
    fn counts_the_pid_namespaces_a_process_is_nested_in() {
        assert_eq!(pid_namespace_depth(STATUS), Some(2));
        assert_eq!(pid_namespace_depth("NSpid:\t4242\n"), Some(1));
        assert_eq!(pid_namespace_depth("Name:\tinit\n"), None);
    }

    #[test]
    fn names_a_runtime_only_when_a_control_group_path_does() {
        assert_eq!(cgroup_runtime("0::/init.scope"), None);
        assert_eq!(
            cgroup_runtime("1:name=systemd:/docker/abc123"),
            Some("docker")
        );
        assert_eq!(
            cgroup_runtime("0::/kubepods.slice/kubepods-burstable.slice"),
            Some("kubepods")
        );
    }

    #[test]
    fn describes_this_process() {
        let context = read();
        assert!(context.seccomp.is_some(), "the kernel says what it filters");
        assert!(context.pid_namespace_depth.is_some());
        assert!(context.root_fs.is_some(), "there is a root filesystem");
        assert!(context.root_read_only.is_some());
        assert!(context.namespaces_checked <= NAMESPACES.len());
        assert!(
            context.namespaces_own.len() <= context.namespaces_checked,
            "a namespace cannot differ without having been compared"
        );
    }
}
