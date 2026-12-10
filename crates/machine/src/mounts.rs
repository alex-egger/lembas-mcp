//! `/proc/mounts`, plus how full each filesystem is.

use serde::Serialize;

/// One mounted filesystem.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Mount {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    /// `None` when the kernel would not say how full it is.
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    /// Used as a share of total, as a percentage.
    pub used_pct: Option<f64>,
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
}

/// Parse `/proc/mounts`. Fields are separated by single spaces and the paths are escaped.
pub fn parse(text: &str) -> Vec<RawMount> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let device = unescape(fields.next()?);
            let mount_point = unescape(fields.next()?);
            let fs_type = fields.next()?.to_string();
            Some(RawMount {
                device,
                mount_point,
                fs_type,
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

/// How full a filesystem is, as `(total, available)` in bytes.
pub fn usage(mount_point: &str) -> Option<(u64, u64)> {
    let stat = rustix::fs::statvfs(mount_point).ok()?;
    let block = to_u64(stat.f_frsize);
    if block == 0 {
        return None;
    }
    Some((
        to_u64(stat.f_blocks).saturating_mul(block),
        to_u64(stat.f_bavail).saturating_mul(block),
    ))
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
}
