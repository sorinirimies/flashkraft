//! Two things to do with a drive besides flashing it.
//!
//! - [`format_drive`] — make it an ordinary stick again: a fresh partition
//!   table with one FAT partition. What a drive needs after it held a Linux
//!   image and "shrank" to a few megabytes in the file manager.
//! - [`check_capacity`] — find out whether it holds what it claims. Fake
//!   flash drives report a large size and silently lose or overwrite what
//!   is written beyond their real one.
//!
//! Both erase the drive, open it the way a flash does (unmounted, once,
//! exclusively, as root only for the open) and report through the same
//! events.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

use super::{
    FlashEvent, FlashStage, Target, drop_cached_pages, ensure_not_cancelled, log, prepare_target,
    read_full, reread_partition_table, send, sync_device, unmount_device,
};

const SECTOR: u64 = 512;
const MIB: u64 = 1024 * 1024;

/// Where the partition starts: 1 MiB, the alignment every tool uses.
const PARTITION_START: u64 = MIB;

/// Smallest drive worth a file system.
const MIN_FORMAT_BYTES: u64 = 8 * MIB;

// ── format ───────────────────────────────────────────────────────────────────

/// What [`format_drive`] made.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FormatReport {
    /// `FAT32`; `FAT16` or `FAT12` on drives under about half a gigabyte.
    pub file_system: String,
    /// The volume label as written (upper case, at most 11 characters).
    pub label: String,
    /// Size of the partition in bytes.
    pub partition_bytes: u64,
}

/// A FAT volume label from what the user typed: upper-case ASCII letters,
/// digits, space, `_` and `-`; at most 11 characters. Anything else is
/// dropped; an empty result becomes `FLASHKRAFT`.
pub fn fat_label(wanted: &str) -> String {
    let label: String = wanted
        .trim()
        .chars()
        .map(|c| c.to_ascii_uppercase())
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, ' ' | '_' | '-'))
        .take(11)
        .collect();
    let label = label.trim().to_string();
    if label.is_empty() {
        "FLASHKRAFT".to_string()
    } else {
        label
    }
}

/// The size of the one partition on a drive of `capacity` bytes: from 1 MiB
/// to the end, a whole number of sectors, at most what an MBR can describe.
pub fn partition_len(capacity: u64) -> Option<u64> {
    if capacity < MIN_FORMAT_BYTES {
        return None;
    }
    let sectors = ((capacity - PARTITION_START) / SECTOR).min(u64::from(u32::MAX));
    Some(sectors * SECTOR)
}

/// An MBR with one partition of `partition_bytes` at 1 MiB.
/// `kind` is the partition type (`0x0c` FAT32, `0x0e` FAT16, `0x01` FAT12).
pub fn mbr(partition_bytes: u64, kind: u8, disk_id: u32) -> [u8; 512] {
    let mut sector = [0u8; 512];
    sector[440..444].copy_from_slice(&disk_id.to_le_bytes());
    let entry = &mut sector[446..462];
    // CHS fields say "use the LBA fields" (0xfe 0xff 0xff), as every modern
    // partitioner writes them.
    entry[1..4].copy_from_slice(&[0xfe, 0xff, 0xff]);
    entry[4] = kind;
    entry[5..8].copy_from_slice(&[0xfe, 0xff, 0xff]);
    entry[8..12].copy_from_slice(&((PARTITION_START / SECTOR) as u32).to_le_bytes());
    entry[12..16].copy_from_slice(&((partition_bytes / SECTOR) as u32).to_le_bytes());
    sector[510] = 0x55;
    sector[511] = 0xaa;
    sector
}

/// A window onto part of a drive: the partition, as the formatter sees it.
struct Slice<'a, D> {
    device: &'a mut D,
    start: u64,
    len: u64,
    position: u64,
}

impl<D: Seek> Slice<'_, D> {
    fn place(&mut self) -> io::Result<u64> {
        self.device
            .seek(SeekFrom::Start(self.start + self.position))?;
        Ok(self.len - self.position.min(self.len))
    }
}

impl<D: Read + Seek> Read for Slice<'_, D> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let room = self.place()?;
        let wanted = (buf.len() as u64).min(room) as usize;
        let n = self.device.read(&mut buf[..wanted])?;
        self.position += n as u64;
        Ok(n)
    }
}

impl<D: Write + Seek> Write for Slice<'_, D> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let room = self.place()?;
        let wanted = (buf.len() as u64).min(room) as usize;
        if wanted == 0 && !buf.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "write past the end of the partition",
            ));
        }
        let n = self.device.write(&buf[..wanted])?;
        self.position += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.device.flush()
    }
}

impl<D: Seek> Seek for Slice<'_, D> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
        };
        match target {
            Some(position) => {
                self.position = position;
                Ok(position)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the partition",
            )),
        }
    }
}

/// Write the partition table and the file system onto `device`.
///
/// The first and the last megabyte are cleared first: that is where an old
/// GPT (and its backup at the end) would otherwise survive and confuse the
/// next system that looks at the drive.
pub fn write_fat_layout<D: Read + Write + Seek>(
    device: &mut D,
    capacity: u64,
    label: &str,
    disk_id: u32,
) -> Result<FormatReport, String> {
    let partition_bytes = partition_len(capacity).ok_or_else(|| {
        format!(
            "The drive is too small to format ({capacity} bytes; at least {MIN_FORMAT_BYTES} are needed)"
        )
    })?;
    let failed = |e: io::Error| format!("Cannot write the file system: {e}");

    let zeros = vec![0u8; MIB as usize];
    device.seek(SeekFrom::Start(0)).map_err(failed)?;
    device.write_all(&zeros).map_err(failed)?;
    device
        .seek(SeekFrom::Start(capacity - MIB))
        .map_err(failed)?;
    device.write_all(&zeros).map_err(failed)?;

    let label = fat_label(label);
    let mut label_bytes = [b' '; 11];
    label_bytes[..label.len()].copy_from_slice(label.as_bytes());
    let mut partition = Slice {
        device,
        start: PARTITION_START,
        len: partition_bytes,
        position: 0,
    };
    fatfs::format_volume(
        &mut partition,
        fatfs::FormatVolumeOptions::new().volume_label(label_bytes),
    )
    .map_err(failed)?;

    // What did the formatter choose? (FAT32 from about half a gigabyte up,
    // FAT16 below — what every system expects on drives that small.)
    partition.seek(SeekFrom::Start(0)).map_err(failed)?;
    let fat_type = fatfs::FileSystem::new(&mut partition, fatfs::FsOptions::new())
        .map(|fs| fs.fat_type())
        .map_err(failed)?;
    let (file_system, kind) = match fat_type {
        fatfs::FatType::Fat32 => ("FAT32", 0x0c),
        fatfs::FatType::Fat16 => ("FAT16", 0x0e),
        fatfs::FatType::Fat12 => ("FAT12", 0x01),
    };

    let device = partition.device;
    device.seek(SeekFrom::Start(0)).map_err(failed)?;
    device
        .write_all(&mbr(partition_bytes, kind, disk_id))
        .map_err(failed)?;
    device.flush().map_err(failed)?;

    Ok(FormatReport {
        file_system: file_system.to_string(),
        label,
        partition_bytes,
    })
}

/// Bytes the opened target holds: the device's capacity, or a file's length.
fn target_len(target: &Target, device_path: &str) -> Result<u64, String> {
    match target.capacity {
        Some(capacity) => Ok(capacity),
        None => target
            .file
            .metadata()
            .map(|m| m.len())
            .map_err(|e| format!("Cannot inspect '{device_path}': {e}")),
    }
}

/// A number that differs from run to run (disk id, probe pattern).
fn nonce() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
        ^ u64::from(std::process::id()).rotate_left(32)
}

/// Erase `device_path` and give it one FAT partition labelled `label`.
pub fn format_drive(
    device_path: &str,
    label: &str,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<FormatReport, String> {
    // The formatter writes in small pieces, which the raw devices of macOS
    // and Windows do not take; until that is buffered, Linux only.
    if !cfg!(target_os = "linux") {
        return Err("Formatting is only available on Linux so far".to_string());
    }
    #[cfg(target_os = "linux")]
    super::reject_partition_node(device_path)?;
    send(tx, FlashEvent::Stage(FlashStage::Unmounting));
    let _unmounted = unmount_device(device_path, tx);
    let mut target = prepare_target(device_path, None)?;
    let capacity = target_len(&target, device_path)?;
    ensure_not_cancelled(cancel)?;

    send(tx, FlashEvent::Stage(FlashStage::Writing));
    let report = write_fat_layout(&mut target.file, capacity, label, nonce() as u32)?;
    log(
        tx,
        format!(
            "Created a {} partition \"{}\" of {} bytes",
            report.file_system, report.label, report.partition_bytes
        ),
    );

    send(tx, FlashEvent::Stage(FlashStage::Syncing));
    sync_device(&target.file, device_path, tx)?;
    send(tx, FlashEvent::Stage(FlashStage::Rereading));
    reread_partition_table(&target.file, device_path, tx);
    send(tx, FlashEvent::Done);
    Ok(report)
}

// ── capacity check ───────────────────────────────────────────────────────────

/// What [`check_capacity`] found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CapacityReport {
    /// What the drive says it holds.
    pub claimed_bytes: u64,
    /// Up to where what was written came back. Equal to `claimed_bytes`
    /// for a genuine drive.
    pub usable_bytes: u64,
    /// Every byte of the drive was written and read (`--full`), rather than
    /// samples spread over it.
    pub full: bool,
    /// Places tested, and how many of them came back wrong.
    pub probes: usize,
    pub bad_probes: usize,
}

impl CapacityReport {
    /// The drive returned everything that was written to it.
    pub fn genuine(&self) -> bool {
        self.bad_probes == 0
    }
}

/// A place on the drive that is written and read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    pub offset: u64,
    pub len: usize,
}

/// Size of a sample in a quick check.
const SAMPLE: usize = 4096;
/// Samples in a quick check (plus the drive's last block).
const SAMPLES: u64 = 2048;
/// Block size of a full check.
const FULL_BLOCK: usize = MIB as usize;

/// The places to test on a drive of `capacity` bytes.
///
/// Quick: samples of 4 KiB spread evenly over the drive, and its very last
/// block — a few megabytes in all, done in seconds. Full: the whole drive
/// in 1 MiB blocks.
pub fn probes(capacity: u64, full: bool) -> Vec<Probe> {
    if full {
        return (0..capacity.div_ceil(FULL_BLOCK as u64))
            .map(|i| {
                let offset = i * FULL_BLOCK as u64;
                Probe {
                    offset,
                    len: (capacity - offset).min(FULL_BLOCK as u64) as usize,
                }
            })
            .collect();
    }
    let blocks = capacity / SAMPLE as u64;
    if blocks == 0 {
        return Vec::new();
    }
    let count = blocks.min(SAMPLES);
    let mut offsets: Vec<u64> = (0..count)
        .map(|i| (i * blocks / count) * SAMPLE as u64)
        .collect();
    offsets.push((blocks - 1) * SAMPLE as u64);
    offsets.dedup();
    offsets
        .into_iter()
        .map(|offset| Probe {
            offset,
            len: SAMPLE,
        })
        .collect()
}

/// Fill `buf` with bytes that depend on where on the drive they belong
/// (and on this run): a block read back from another place, from an earlier
/// run, or never written is recognised.
pub fn pattern(buf: &mut [u8], offset: u64, nonce: u64) {
    // SplitMix64.
    let mut state = offset ^ nonce.rotate_left(17) ^ 0x9e37_79b9_7f4a_7c15;
    for chunk in buf.chunks_mut(8) {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
    }
}

/// Write a pattern to the probes of `device`, call `settle` (flush, forget
/// cached copies), read everything back.
///
/// `progress` gets `(done, total)` bytes over both passes.
pub fn probe_device<D: Read + Write + Seek>(
    device: &mut D,
    capacity: u64,
    full: bool,
    nonce: u64,
    mut settle: impl FnMut(&mut D) -> Result<(), String>,
    mut progress: impl FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<CapacityReport, String> {
    let probes = probes(capacity, full);
    let total: u64 = probes.iter().map(|p| p.len as u64).sum::<u64>() * 2;
    let mut done = 0u64;
    let mut expected = vec![0u8; if full { FULL_BLOCK } else { SAMPLE }];
    let mut found = expected.clone();

    // Pass 1: write. A drive that refuses a write has ended there.
    let mut written = probes.len();
    for (index, probe) in probes.iter().enumerate() {
        ensure_not_cancelled(cancel)?;
        pattern(&mut expected[..probe.len], probe.offset, nonce);
        let wrote = device
            .seek(SeekFrom::Start(probe.offset))
            .and_then(|_| device.write_all(&expected[..probe.len]));
        if wrote.is_err() {
            written = index;
            break;
        }
        done += probe.len as u64;
        progress(done, total);
    }
    settle(device)?;

    // Pass 2: read back.
    let mut first_bad = (written < probes.len()).then_some(written);
    let mut bad_probes = probes.len() - written;
    for (index, probe) in probes.iter().enumerate().take(written) {
        ensure_not_cancelled(cancel)?;
        pattern(&mut expected[..probe.len], probe.offset, nonce);
        let read = device
            .seek(SeekFrom::Start(probe.offset))
            .and_then(|_| read_full(device, &mut found[..probe.len]));
        let good =
            matches!(read, Ok(n) if n == probe.len) && found[..probe.len] == expected[..probe.len];
        if !good {
            bad_probes += 1;
            first_bad = Some(first_bad.map_or(index, |f| f.min(index)));
        }
        done += probe.len as u64;
        progress(done, total);
    }

    Ok(CapacityReport {
        claimed_bytes: capacity,
        usable_bytes: first_bad.map_or(capacity, |index| probes[index].offset),
        full,
        probes: probes.len(),
        bad_probes,
    })
}

/// Test whether `device_path` holds what it claims. **Erases the drive.**
pub fn check_capacity(
    device_path: &str,
    full: bool,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<CapacityReport, String> {
    #[cfg(target_os = "linux")]
    super::reject_partition_node(device_path)?;
    send(tx, FlashEvent::Stage(FlashStage::Unmounting));
    let _unmounted = unmount_device(device_path, tx);
    let target = prepare_target(device_path, None)?;
    let capacity = target_len(&target, device_path)?;
    if capacity == 0 {
        return Err(format!("Drive {device_path} reports zero capacity"));
    }

    send(tx, FlashEvent::Stage(FlashStage::Verifying));
    log(
        tx,
        if full {
            format!("Writing and reading back all {capacity} bytes")
        } else {
            format!("Writing and reading back samples across {capacity} bytes")
        },
    );
    let mut file = target
        .file
        .try_clone()
        .map_err(|e| format!("Cannot use '{device_path}': {e}"))?;
    let report = probe_device(
        &mut file,
        capacity,
        full,
        nonce(),
        |file| {
            file.sync_all()
                .map_err(|e| format!("Cannot flush '{device_path}': {e}"))?;
            // Read the medium, not the kernel's copy of what was written.
            drop_cached_pages(&target, tx);
            Ok(())
        },
        |done, total| {
            send(
                tx,
                FlashEvent::VerifyProgress {
                    bytes_read: done,
                    total_bytes: total,
                    speed_mb_s: 0.0,
                },
            );
        },
        cancel,
    )?;
    send(tx, FlashEvent::Done);
    Ok(report)
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
