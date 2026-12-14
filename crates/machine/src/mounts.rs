//! `/proc/mounts`, plus how full each filesystem is.

use serde::Serialize;

/// One mounted filesystem.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Mount {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    /// True when the kernel mounted it read-only. A filesystem that hit an I/O error
    /// remounts read-only, which is why writes fail while `df` still shows free space.
    pub read_only: bool,
    /// `None` when the kernel would not say how full it is.
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    /// Used as a share of total, as a percentage.
    pub used_pct: Option<f64>,
    /// Inodes total and free. A filesystem can run out of these with plenty of space
    /// left, which is the failure that looks like a lie. `None` when it reports none.
    pub inodes_total: Option<u64>,
    pub inodes_free: Option<u64>,
}

/// Filesystems that are not storage: they hold no data a person would miss.
const PSEUDO: &[&str] = &[
    "autofs",
    "bpf",
    "binfmt_misc",
    "cgroup",
    "cgroup2",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "efivarfs",
    "fuse.gvfsd-fuse",
    "fuse.portal",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "nsfs",
    "proc",
    "pstore",
    "ramfs",
    "rpc_pipefs",
    "securityfs",
    "sysfs",
    "tmpfs",
    "tracefs",
];

/// Whether a filesystem type holds real data.
pub fn is_pseudo(fs_type: &str) -> bool {
    PSEUDO.contains(&fs_type)
}

/// One line of `/proc/mounts`, before any question is asked of the filesystem itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMount {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    /// True when the kernel mounted it read-only. A filesystem that hit an I/O error
    /// remounts read-only, which is why writes fail while `df` still shows free space.
    pub read_only: bool,
}

/// Parse `/proc/mounts`. Fields are separated by single spaces and the paths are escaped.
pub fn parse(text: &str) -> Vec<RawMount> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let device = unescape(fields.next()?);
            let mount_point = unescape(fields.next()?);
            let fs_type = fields.next()?.to_string();
            let options = fields.next().unwrap_or_default();
            Some(RawMount {
                device,
                mount_point,
                fs_type,
                read_only: options.split(',').any(|option| option == "ro"),
            })
        })
        .collect()
}

/// Undo the escaping `/proc/mounts` applies to paths, where a space is written as three
/// octal digits.
pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && let Ok(code) = u8::from_str_radix(&text[i + 1..i + 4], 8)
        {
            out.push(code as char);
            i += 4;
            continue;
        }
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// How full a filesystem is, as the kernel reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub total_bytes: u64,
    pub available_bytes: u64,
    /// Inodes total and free. A filesystem can run out of these with plenty of space
    /// left, which is the failure that looks like a lie.
    pub inodes_total: u64,
    pub inodes_free: u64,
}

/// How full a filesystem is.
pub fn usage(mount_point: &str) -> Option<Usage> {
    let stat = rustix::fs::statvfs(mount_point).ok()?;
    let block = to_u64(stat.f_frsize);
    if block == 0 {
        return None;
    }
    Some(Usage {
        total_bytes: to_u64(stat.f_blocks).saturating_mul(block),
        available_bytes: to_u64(stat.f_bavail).saturating_mul(block),
        inodes_total: to_u64(stat.f_files),
        inodes_free: to_u64(stat.f_ffree),
    })
}

/// What share of a total is used, as a percentage.
fn used_pct(total: u64, free: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    100.0 * total.saturating_sub(free) as f64 / total as f64
}

/// One mount as the answer carries it, with how full the kernel says it is.
///
/// Every figure is optional, because a filesystem that will not answer must read as
/// unknown rather than as empty.
pub fn describe(raw: RawMount) -> Mount {
    let reported = usage(&raw.mount_point);
    // A filesystem that reports no inodes at all is not a filesystem with none left.
    let inodes = reported
        .filter(|usage| usage.inodes_total > 0)
        .map(|usage| (usage.inodes_total, usage.inodes_free));

    Mount {
        device: raw.device,
        mount_point: raw.mount_point,
        fs_type: raw.fs_type,
        read_only: raw.read_only,
        total_bytes: reported.map(|usage| usage.total_bytes),
        available_bytes: reported.map(|usage| usage.available_bytes),
        used_pct: reported.map(|usage| used_pct(usage.total_bytes, usage.available_bytes)),
        inodes_total: inodes.map(|(total, _)| total),
        inodes_free: inodes.map(|(_, free)| free),
    }
}

/// The filesystem furthest along one measure, as its mount point and the share used.
///
/// `usage_of` is a parameter rather than a call to the kernel so that the rule can be
/// tested against filesystems this machine does not have; the tools pass the kernel's
/// own answer.
fn fullest_with(
    text: &str,
    usage_of: impl Fn(&str) -> Option<Usage>,
    measure: impl Fn(&Usage) -> (u64, u64),
) -> Option<(String, f64)> {
    parse(text)
        .into_iter()
        .filter(|raw| !is_pseudo(&raw.fs_type))
        .filter_map(|raw| {
            let (total, free) = measure(&usage_of(&raw.mount_point)?);
            (total > 0).then(|| (raw.mount_point, used_pct(total, free)))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// The fullest filesystem that holds data, as its mount point and the share used.
///
/// `None` when no filesystem would say how full it is, which is a different answer from
/// every filesystem being empty.
pub fn fullest(text: &str) -> Option<(String, f64)> {
    fullest_with(text, usage, |used| (used.total_bytes, used.available_bytes))
}

/// The filesystem with the fewest inodes left, as its mount point and the share used.
///
/// This is the other way a filesystem fills up, and it is the one that looks like a lie:
/// writes fail with no space left while `df` shows plenty of it. A filesystem with no
/// fixed inode count, which is what btrfs is, reports none and is left out rather than
/// reported as having run out.
pub fn fullest_inodes(text: &str) -> Option<(String, f64)> {
    fullest_with(text, usage, |used| (used.inodes_total, used.inodes_free))
}

/// The field types differ across targets, so convert without assuming one.
fn to_u64<T: TryInto<u64>>(value: T) -> u64 {
    value.try_into().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "proc /proc proc rw,nosuid,nodev,noexec,relatime 0 0
sys /sys sysfs rw,nosuid,nodev,noexec,relatime 0 0
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
/dev/nvme0n1p1 /boot/efi vfat rw,relatime 0 0
";

    #[test]
    fn reads_device_point_and_type() {
        let mounts = parse(SAMPLE);
        assert_eq!(mounts.len(), 4);
        assert_eq!(mounts[2].device, "/dev/nvme0n1p2");
        assert_eq!(mounts[2].mount_point, "/");
        assert_eq!(mounts[2].fs_type, "ext4");
    }

    #[test]
    fn unescapes_a_space_in_a_path() {
        let mounts = parse("/dev/sdb1 /media/my\\040disk ext4 rw 0 0\n");
        assert_eq!(mounts[0].mount_point, "/media/my disk");
    }

    #[test]
    fn leaves_a_path_alone_when_there_is_nothing_to_undo() {
        assert_eq!(unescape("/var/lib"), "/var/lib");
    }

    #[test]
    fn knows_which_filesystems_hold_nothing() {
        assert!(is_pseudo("proc"));
        assert!(is_pseudo("tmpfs"));
        assert!(!is_pseudo("ext4"));
        assert!(!is_pseudo("btrfs"));
    }

    #[test]
    fn skips_lines_with_too_few_fields() {
        assert!(parse("/dev/sdb1 /\n").is_empty());
    }

    /// How full the filesystems in `SAMPLE` are, as a machine with an ext4 root and a
    /// filesystem that reports no inodes at all would say.
    fn sample_usage(mount_point: &str) -> Option<Usage> {
        match mount_point {
            "/" => Some(Usage {
                total_bytes: 1_000,
                available_bytes: 100,
                inodes_total: 1_000,
                inodes_free: 100,
            }),
            "/boot/efi" => Some(Usage {
                total_bytes: 500,
                available_bytes: 400,
                inodes_total: 0,
                inodes_free: 0,
            }),
            _ => None,
        }
    }

    #[test]
    fn finds_the_fullest_filesystem_that_holds_data() {
        let found = fullest_with(SAMPLE, sample_usage, |used| {
            (used.total_bytes, used.available_bytes)
        })
        .expect("a filesystem says how full it is");
        assert_eq!(found.0, "/");
        assert!((found.1 - 90.0).abs() < 1e-9);
    }

    #[test]
    fn ignores_filesystems_that_hold_nothing() {
        let text = "proc /proc proc rw 0 0\nsys /sys sysfs rw 0 0\n";
        assert!(fullest(text).is_none());
        assert!(fullest_inodes(text).is_none());
    }

    #[test]
    fn reads_a_read_only_mount() {
        let text = "proc /proc proc rw 0 0\n/dev/sdb1 /mnt/backup ext4 ro,relatime 0 0\n";
        let mounts = parse(text);
        assert!(!mounts[0].read_only);
        assert!(mounts[1].read_only);
    }

    #[test]
    fn describes_a_mount_with_what_the_kernel_says_about_it() {
        let raw = RawMount {
            device: "/dev/root".to_string(),
            mount_point: "/".to_string(),
            fs_type: "ext4".to_string(),
            read_only: true,
        };

        let mount = describe(raw);

        assert!(mount.read_only);
        assert!(mount.total_bytes.is_some(), "the root filesystem answers");
        assert!(
            mount
                .used_pct
                .is_some_and(|pct| (0.0..=100.0).contains(&pct))
        );
    }

    #[test]
    fn finds_the_filesystem_with_the_fewest_inodes_left() {
        let found = fullest_with(SAMPLE, sample_usage, |used| {
            (used.inodes_total, used.inodes_free)
        })
        .expect("one filesystem reports inodes");
        assert_eq!(found.0, "/");
        assert!((found.1 - 90.0).abs() < 1e-9);
    }

    #[test]
    fn leaves_out_a_filesystem_that_reports_no_inodes() {
        // btrfs has no fixed inode count and reports none. Reading that as no inodes
        // left would be the lie this figure exists to avoid, so such a filesystem is not
        // reported at all.
        let text = "proc /proc proc rw 0 0\n/dev/root / btrfs rw 0 0\n";
        let btrfs = |_: &str| {
            Some(Usage {
                total_bytes: 1_000,
                available_bytes: 500,
                inodes_total: 0,
                inodes_free: 0,
            })
        };

        assert!(fullest_with(text, btrfs, |used| (used.inodes_total, used.inodes_free)).is_none());
        // The same filesystem still answers how full it is in bytes.
        assert!(
            fullest_with(text, btrfs, |used| (used.total_bytes, used.available_bytes)).is_some()
        );
    }
}
