//! Unit tests of [`super`] (`tools.rs`).

use super::*;
use std::io::Cursor;

// ── format ───────────────────────────────────────────────────────────────────

#[test]
fn labels_are_made_fit_for_fat() {
    assert_eq!(fat_label("my stick"), "MY STICK");
    assert_eq!(fat_label("  Ünïcödé_usb-1 "), "NCD_USB-1");
    assert_eq!(fat_label("a-very-long-volume-label"), "A-VERY-LONG");
    assert_eq!(fat_label(""), "FLASHKRAFT");
    assert_eq!(fat_label("../*?<>|"), "FLASHKRAFT");
    assert!(fat_label("x".repeat(100).as_str()).len() <= 11);
}

#[test]
fn the_partition_runs_from_one_mebibyte_to_the_end() {
    assert_eq!(partition_len(7 * MIB), None, "too small");
    assert_eq!(partition_len(64 * MIB), Some(63 * MIB));
    // Not a whole number of sectors: rounded down.
    assert_eq!(partition_len(64 * MIB + 700), Some(63 * MIB + 512));
    // Beyond 2 TiB an MBR cannot say more.
    let huge = partition_len(8 * 1024 * 1024 * MIB).unwrap();
    assert_eq!(huge, u64::from(u32::MAX) * 512);
}

#[test]
fn the_mbr_describes_one_partition() {
    let sector = mbr(63 * MIB, 0x0c, 0xdead_beef);
    assert_eq!(&sector[510..], &[0x55, 0xaa]);
    assert_eq!(&sector[440..444], &0xdead_beefu32.to_le_bytes());
    let entry = &sector[446..462];
    assert_eq!(entry[0], 0, "not marked bootable");
    assert_eq!(entry[4], 0x0c);
    assert_eq!(u32::from_le_bytes(entry[8..12].try_into().unwrap()), 2048);
    assert_eq!(
        u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap())) * 512,
        63 * MIB
    );
    // The other three entries are empty.
    assert!(sector[462..510].iter().all(|b| *b == 0));
}

/// Format an in-memory drive and use the file system through the same
/// partition offset a kernel would read from the MBR.
fn format_and_open(capacity: u64, label: &str) -> (FormatReport, Vec<u8>) {
    let mut drive = Cursor::new(vec![0xEEu8; capacity as usize]);
    let report = write_fat_layout(&mut drive, capacity, label, 7).unwrap();
    (report, drive.into_inner())
}

#[test]
fn a_formatted_drive_holds_a_usable_file_system() {
    let capacity = 96 * MIB;
    let (report, bytes) = format_and_open(capacity, "my stick");
    assert_eq!(report.file_system, "FAT16", "what a 96 MiB drive gets");
    assert_eq!(report.label, "MY STICK");
    assert_eq!(report.partition_bytes, capacity - MIB);

    // The MBR points at the partition…
    let entry = &bytes[446..462];
    assert_eq!(entry[4], 0x0e);
    let start = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap())) * 512;
    let len = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap())) * 512;
    assert_eq!((start, len), (MIB, report.partition_bytes));

    // …and there a file system lives that files can be put on.
    let mut drive = Cursor::new(bytes);
    let partition = Slice {
        device: &mut drive,
        start,
        len,
        position: 0,
    };
    let fs = fatfs::FileSystem::new(partition, fatfs::FsOptions::new()).unwrap();
    assert_eq!(fs.volume_label(), "MY STICK");
    {
        let mut file = fs.root_dir().create_file("hello.txt").unwrap();
        file.write_all(b"written through the new file system")
            .unwrap();
    }
    let mut text = String::new();
    fs.root_dir()
        .open_file("hello.txt")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "written through the new file system");
    assert!(fs.stats().unwrap().free_clusters() > 0);
}

#[test]
fn old_partition_tables_at_both_ends_are_wiped() {
    let capacity = 40 * MIB;
    let (_, bytes) = format_and_open(capacity, "");
    // Between the MBR and the partition nothing of the old content is left
    // (a GPT header would sit in sector 1)…
    assert!(bytes[512..MIB as usize].iter().all(|b| *b == 0));
    // …and the backup GPT at the very end is gone too. (The tail belongs to
    // the partition, so the formatter may have used it — but not kept 0xEE.)
    assert!(
        bytes[(capacity - 512) as usize..]
            .iter()
            .all(|b| *b != 0xEE)
    );
}

/// A drive of ordinary size gets FAT32. (A sparse file: only the tables
/// the formatter writes take space.)
#[test]
fn a_gigabyte_drive_gets_fat32() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.bin");
    let capacity = 1024 * MIB;
    let mut drive = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    drive.set_len(capacity).unwrap();

    let report = write_fat_layout(&mut drive, capacity, "big", 9).unwrap();
    assert_eq!(report.file_system, "FAT32");

    let mut sector = [0u8; 512];
    drive.seek(SeekFrom::Start(0)).unwrap();
    drive.read_exact(&mut sector).unwrap();
    assert_eq!(sector[446 + 4], 0x0c, "the partition type says FAT32 too");
    let partition = Slice {
        device: &mut drive,
        start: MIB,
        len: report.partition_bytes,
        position: 0,
    };
    let fs = fatfs::FileSystem::new(partition, fatfs::FsOptions::new()).unwrap();
    assert_eq!(fs.fat_type(), fatfs::FatType::Fat32);
    assert_eq!(fs.volume_label(), "BIG");
}

#[test]
fn small_drives_get_an_older_fat_and_tiny_ones_are_refused() {
    let (report, bytes) = format_and_open(16 * MIB, "x");
    assert_ne!(report.file_system, "FAT32", "too few clusters for FAT32");
    assert_eq!(
        bytes[446 + 4],
        if report.file_system == "FAT16" {
            0x0e
        } else {
            0x01
        }
    );

    let mut tiny = Cursor::new(vec![0u8; MIB as usize]);
    let error = write_fat_layout(&mut tiny, MIB, "x", 1).unwrap_err();
    assert!(error.contains("too small"), "{error}");
}

#[test]
fn the_partition_window_keeps_to_its_bounds() {
    let mut drive = Cursor::new(vec![0u8; 100]);
    let mut slice = Slice {
        device: &mut drive,
        start: 10,
        len: 20,
        position: 0,
    };
    assert_eq!(slice.write(&[1u8; 50]).unwrap(), 20, "cut at the end");
    assert!(slice.write(&[1u8; 1]).is_err(), "nothing fits any more");
    assert_eq!(slice.seek(SeekFrom::End(-5)).unwrap(), 15);
    let mut buf = [0u8; 50];
    assert_eq!(slice.read(&mut buf).unwrap(), 5);
    assert_eq!(slice.read(&mut buf).unwrap(), 0, "the end of the partition");
    assert!(slice.seek(SeekFrom::Current(-100)).is_err());
    assert_eq!(slice.seek(SeekFrom::Start(3)).unwrap(), 3);
    slice.flush().unwrap();

    let bytes = drive.into_inner();
    assert!(bytes[..10].iter().all(|b| *b == 0), "before the partition");
    assert!(bytes[10..30].iter().all(|b| *b == 1));
    assert!(bytes[30..].iter().all(|b| *b == 0), "after the partition");
}

#[cfg(target_os = "linux")]
#[test]
fn format_drive_formats_a_file_standing_in_for_a_drive() {
    let dir = tempfile::tempdir().unwrap();
    let drive = dir.path().join("drive.bin");
    std::fs::write(&drive, vec![0xEEu8; 64 * MIB as usize]).unwrap();
    let (tx, rx) = mpsc::channel();
    let report =
        format_drive(drive.to_str().unwrap(), "usb", &tx, &AtomicBool::new(false)).unwrap();
    drop(tx);
    assert_eq!(
        (report.file_system.as_str(), report.label.as_str()),
        ("FAT16", "USB")
    );
    let events: Vec<FlashEvent> = rx.into_iter().collect();
    assert!(matches!(events.last(), Some(FlashEvent::Done)));
    let bytes = std::fs::read(&drive).unwrap();
    assert_eq!(&bytes[510..512], &[0x55, 0xaa]);

    // A partition is not a drive.
    let (tx, _rx) = mpsc::channel();
    let error = format_drive("/dev/sdz1", "x", &tx, &AtomicBool::new(false)).unwrap_err();
    assert!(error.contains("partition"), "{error}");
    // Cancelled before anything is written.
    std::fs::write(&drive, vec![0xEEu8; 16 * MIB as usize]).unwrap();
    let (tx, _rx) = mpsc::channel();
    let error =
        format_drive(drive.to_str().unwrap(), "x", &tx, &AtomicBool::new(true)).unwrap_err();
    assert!(error.contains("cancelled"));
    assert!(std::fs::read(&drive).unwrap().iter().all(|b| *b == 0xEE));
}

// ── capacity check ───────────────────────────────────────────────────────────

/// How a fake drive misbehaves beyond its real size.
#[derive(Clone, Copy, PartialEq)]
enum Fake {
    /// Writes wrap around and land at the start (the common kind).
    Wraps,
    /// Writes are accepted and lost; reads return zeros.
    Drops,
    /// Writes fail.
    Refuses,
}

/// A drive that claims `claimed` bytes and has `real.len()`.
struct FakeDrive {
    real: Vec<u8>,
    claimed: u64,
    kind: Fake,
    position: u64,
}

impl FakeDrive {
    fn new(real: u64, claimed: u64, kind: Fake) -> Self {
        Self {
            real: vec![0; real as usize],
            claimed,
            kind,
            position: 0,
        }
    }
}

impl Seek for FakeDrive {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if let SeekFrom::Start(offset) = to {
            self.position = offset;
        }
        Ok(self.position)
    }
}

impl Write for FakeDrive {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let real = self.real.len() as u64;
        for (i, byte) in buf.iter().enumerate() {
            let at = self.position + i as u64;
            if at >= self.claimed {
                return Err(io::Error::other("past the claimed size"));
            }
            match (at < real, self.kind) {
                (true, _) => self.real[at as usize] = *byte,
                (false, Fake::Wraps) => self.real[(at % real) as usize] = *byte,
                (false, Fake::Drops) => {}
                (false, Fake::Refuses) => return Err(io::Error::other("I/O error")),
            }
        }
        self.position += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for FakeDrive {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let real = self.real.len() as u64;
        for (i, byte) in buf.iter_mut().enumerate() {
            let at = self.position + i as u64;
            *byte = match (at < real, self.kind) {
                (true, _) => self.real[at as usize],
                (false, Fake::Wraps) => self.real[(at % real) as usize],
                (false, _) => 0,
            };
        }
        self.position += buf.len() as u64;
        Ok(buf.len())
    }
}

fn check(drive: &mut FakeDrive, full: bool) -> CapacityReport {
    let claimed = drive.claimed;
    probe_device(
        drive,
        claimed,
        full,
        42,
        |_| Ok(()),
        |_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[test]
fn a_genuine_drive_returns_everything() {
    for full in [false, true] {
        let mut drive = FakeDrive::new(8 * MIB, 8 * MIB, Fake::Wraps);
        let report = check(&mut drive, full);
        assert!(report.genuine(), "full={full}: {report:?}");
        assert_eq!(report.usable_bytes, 8 * MIB);
        assert_eq!((report.claimed_bytes, report.full), (8 * MIB, full));
        assert!(report.probes > 0 && report.bad_probes == 0);
    }
}

/// The point of the check: every kind of fake is found, in both modes, and
/// the size reported is close to the real one — never more.
#[test]
fn a_fake_drive_is_found_out_and_its_real_size_estimated() {
    let (real, claimed) = (8 * MIB, 64 * MIB);
    for kind in [Fake::Wraps, Fake::Drops, Fake::Refuses] {
        for full in [false, true] {
            let mut drive = FakeDrive::new(real, claimed, kind);
            let report = check(&mut drive, full);
            assert!(!report.genuine());
            assert!(report.bad_probes > 0);
            assert!(report.usable_bytes <= real, "never more than is there");
            // Within one sample spacing (quick) or exact (full).
            let spacing = if full { 0 } else { claimed / 2048 + 4096 };
            assert!(
                real - report.usable_bytes <= spacing || kind == Fake::Wraps,
                "estimate {} for real {real}",
                report.usable_bytes
            );
        }
    }
}

#[test]
fn a_wrapping_fake_is_caught_even_when_its_low_blocks_are_overwritten() {
    // Full mode on a wrapping drive: later writes land on earlier blocks, so
    // the damage shows from the very beginning.
    let mut drive = FakeDrive::new(4 * MIB, 16 * MIB, Fake::Wraps);
    let report = check(&mut drive, true);
    assert!(!report.genuine());
    assert!(report.usable_bytes < 4 * MIB);
}

#[test]
fn probes_cover_the_drive() {
    let quick = probes(64 * MIB, false);
    assert_eq!(quick.first().unwrap().offset, 0);
    assert_eq!(
        quick.last().unwrap().offset,
        64 * MIB - 4096,
        "the last block"
    );
    assert!(quick.len() <= 2049);
    assert!(
        quick.windows(2).all(|w| w[0].offset < w[1].offset),
        "ascending, no repeats"
    );
    assert!(quick.iter().all(|p| p.len == 4096 && p.offset % 4096 == 0));

    // A drive smaller than the sample count: every block once.
    let tiny = probes(3 * 4096, false);
    assert_eq!(
        tiny.iter().map(|p| p.offset).collect::<Vec<_>>(),
        [0, 4096, 8192]
    );
    assert!(probes(100, false).is_empty());

    let full = probes(3 * MIB + 5, true);
    assert_eq!(full.len(), 4);
    assert_eq!(full.last().unwrap().len, 5, "the last block is short");
    assert_eq!(full.iter().map(|p| p.len as u64).sum::<u64>(), 3 * MIB + 5);
}

#[test]
fn the_pattern_depends_on_place_and_run() {
    let fill = |offset, nonce| {
        let mut buf = [0u8; 100];
        pattern(&mut buf, offset, nonce);
        buf
    };
    assert_eq!(fill(4096, 1), fill(4096, 1), "reproducible");
    assert_ne!(fill(4096, 1), fill(8192, 1), "another place");
    assert_ne!(fill(4096, 1), fill(4096, 2), "another run");
    assert_ne!(fill(0, 0), [0u8; 100], "never all zeros");
}

#[test]
fn a_check_reports_progress_and_can_be_cancelled() {
    let mut drive = FakeDrive::new(MIB, MIB, Fake::Wraps);
    let mut seen = Vec::new();
    probe_device(
        &mut drive,
        MIB,
        false,
        1,
        |_| Ok(()),
        |d, t| seen.push((d, t)),
        &AtomicBool::new(false),
    )
    .unwrap();
    let (done, total) = *seen.last().unwrap();
    assert_eq!(done, total, "both passes are counted");
    assert!(seen.windows(2).all(|w| w[0].0 < w[1].0));

    let mut drive = FakeDrive::new(MIB, MIB, Fake::Wraps);
    let error = probe_device(
        &mut drive,
        MIB,
        false,
        1,
        |_| Ok(()),
        |_, _| {},
        &AtomicBool::new(true),
    );
    assert!(error.unwrap_err().contains("cancelled"));
    assert!(drive.real.iter().all(|b| *b == 0), "nothing was written");

    // A drive that cannot be flushed is an error, not a verdict.
    let mut drive = FakeDrive::new(MIB, MIB, Fake::Wraps);
    let error = probe_device(
        &mut drive,
        MIB,
        false,
        1,
        |_| Err("cannot flush".to_string()),
        |_, _| {},
        &AtomicBool::new(false),
    );
    assert_eq!(error.unwrap_err(), "cannot flush");
}

#[test]
fn check_capacity_runs_on_a_file_standing_in_for_a_drive() {
    let dir = tempfile::tempdir().unwrap();
    let drive = dir.path().join("drive.bin");
    std::fs::write(&drive, vec![0u8; 2 * MIB as usize]).unwrap();
    let (tx, rx) = mpsc::channel();
    let report =
        check_capacity(drive.to_str().unwrap(), false, &tx, &AtomicBool::new(false)).unwrap();
    drop(tx);
    assert!(report.genuine());
    assert_eq!(report.claimed_bytes, 2 * MIB);
    let events: Vec<FlashEvent> = rx.into_iter().collect();
    assert!(matches!(events.last(), Some(FlashEvent::Done)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, FlashEvent::VerifyProgress { .. }))
    );

    let empty = dir.path().join("empty.bin");
    std::fs::write(&empty, b"").unwrap();
    let (tx, _rx) = mpsc::channel();
    let error = check_capacity(empty.to_str().unwrap(), false, &tx, &AtomicBool::new(false));
    assert!(error.unwrap_err().contains("zero capacity"));
}
