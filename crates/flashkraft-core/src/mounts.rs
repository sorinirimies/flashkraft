//! The mount table, parsed once for everybody.
//!
//! `/proc/mounts` separates its fields with whitespace, so the kernel writes
//! a space, tab, newline or backslash inside a field as a three-digit octal
//! escape (`\040` for a space). A mount point such as
//! `/media/me/Ubuntu 24.04 LTS` therefore appears as
//! `/media/me/Ubuntu\04024.04\040LTS` and has to be decoded before it is
//! handed to `umount2` or shown to a person.

use std::path::Path;

/// One line of the mount table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    /// What is mounted: `/dev/sdb1`, `/dev/mapper/root`, `tmpfs`, …
    pub device: String,
    /// Where it is mounted, decoded (may contain spaces).
    pub mount_point: String,
}

/// Decode the octal escapes (`\040`, `\011`, `\012`, `\134`) of one field.
///
/// Anything that is not a complete `\ooo` escape is kept as written.
pub fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = (bytes[i] == b'\\')
            .then(|| bytes.get(i + 1..i + 4))
            .flatten()
            .filter(|d| d.iter().all(|b| (b'0'..=b'7').contains(b)))
            .map(|d| d.iter().fold(0u32, |n, b| n * 8 + u32::from(b - b'0')))
            .and_then(|n| u8::try_from(n).ok());
        match octal {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse the text of `/proc/mounts` (or `/etc/mtab`).
pub fn parse(content: &str) -> Vec<MountEntry> {
    content
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            Some(MountEntry {
                device: unescape(fields.next()?),
                mount_point: unescape(fields.next()?),
            })
        })
        .collect()
}

/// The current mount table; empty where the OS has none readable
/// (macOS, Windows).
pub fn read() -> Vec<MountEntry> {
    ["/proc/self/mounts", "/proc/mounts", "/etc/mtab"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .map(|s| parse(&s))
        .unwrap_or_default()
}

/// `true` when the device node `dev` is a partition of the whole disk named
/// `disk` (`sdb1` of `sdb`, `mmcblk0p1` of `mmcblk0`, `nvme0n1p2` of
/// `nvme0n1`). Both may be given with or without their `/dev/` directory.
pub fn is_partition_of(dev: &str, disk: &str) -> bool {
    let base = |s: &str| {
        Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let (dev, disk) = (base(dev), base(disk));
    if disk.is_empty() {
        return false;
    }
    let Some(suffix) = dev.strip_prefix(disk.as_str()) else {
        return false;
    };
    // A disk whose name ends in a digit separates the partition with `p`.
    let digits = if disk.ends_with(|c: char| c.is_ascii_digit()) {
        suffix.strip_prefix('p')
    } else {
        Some(suffix)
    };
    digits.is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Entries of `table` that are the disk `device_path` itself or one of its
/// partitions.
pub fn for_device<'a>(table: &'a [MountEntry], device_path: &str) -> Vec<&'a MountEntry> {
    table
        .iter()
        .filter(|m| m.device == device_path || is_partition_of(&m.device, device_path))
        .collect()
}

/// First mount point of `device_path` or one of its partitions.
pub fn mount_point_of(table: &[MountEntry], device_path: &str) -> Option<String> {
    for_device(table, device_path)
        .first()
        .map(|m| m.mount_point.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_decodes_kernel_escapes() {
        assert_eq!(
            unescape(r"/media/me/Ubuntu\04024.04\040LTS"),
            "/media/me/Ubuntu 24.04 LTS"
        );
        assert_eq!(unescape(r"a\011b\012c\134d"), "a\tb\nc\\d");
    }

    #[test]
    fn unescape_keeps_what_is_not_an_escape() {
        for s in ["/plain/path", r"\", r"\04", r"\9zz", r"tail\", "", r"\x41"] {
            assert_eq!(unescape(s), s);
        }
    }

    #[test]
    fn unescape_handles_utf8_and_invalid_bytes() {
        assert_eq!(unescape("/media/télé"), "/media/télé");
        // \377 alone is not valid UTF-8: replaced, never a panic.
        assert_eq!(unescape(r"\377"), "\u{fffd}");
    }

    const TABLE: &str = "\
/dev/nvme0n1p2 / ext4 rw 0 0
/dev/sdb1 /media/me/My\\040Stick vfat rw 0 0
/dev/sdb2 /media/me/data ext4 rw 0 0
/dev/sdbc1 /mnt/other ext4 rw 0 0
/dev/mmcblk0p1 /boot vfat rw 0 0
tmpfs /tmp tmpfs rw 0 0
broken-line
";

    #[test]
    fn parse_reads_device_and_decoded_mount_point() {
        let t = parse(TABLE);
        assert_eq!(t.len(), 6, "the one-field line is skipped");
        assert_eq!(t[1].device, "/dev/sdb1");
        assert_eq!(t[1].mount_point, "/media/me/My Stick");
    }

    #[test]
    fn partitions_are_matched_exactly() {
        assert!(is_partition_of("/dev/sdb1", "/dev/sdb"));
        assert!(is_partition_of("sdb12", "sdb"));
        assert!(is_partition_of("/dev/mmcblk0p1", "/dev/mmcblk0"));
        assert!(is_partition_of("/dev/nvme0n1p2", "nvme0n1"));
        assert!(is_partition_of("/dev/loop0p1", "/dev/loop0"));
        // not partitions of that disk
        assert!(!is_partition_of("/dev/sdb", "/dev/sdb"));
        assert!(!is_partition_of("/dev/sdbc1", "/dev/sdb"));
        assert!(!is_partition_of("/dev/sdc1", "/dev/sdb"));
        assert!(!is_partition_of("/dev/mmcblk01", "/dev/mmcblk0"));
        assert!(!is_partition_of("/dev/mmcblk0p", "/dev/mmcblk0"));
        assert!(!is_partition_of("/dev/nvme0n10", "/dev/nvme0n1"));
        assert!(!is_partition_of("/dev/sdb1", ""));
    }

    #[test]
    fn for_device_finds_only_that_disk() {
        let t = parse(TABLE);
        let found: Vec<_> = for_device(&t, "/dev/sdb")
            .iter()
            .map(|m| m.mount_point.as_str())
            .collect();
        assert_eq!(found, ["/media/me/My Stick", "/media/me/data"]);
        assert!(for_device(&t, "/dev/sdz").is_empty());
        assert_eq!(mount_point_of(&t, "/dev/mmcblk0").as_deref(), Some("/boot"));
        assert_eq!(mount_point_of(&t, "/dev/sdz"), None);
    }

    #[test]
    fn read_never_panics() {
        let _ = read();
    }
}
