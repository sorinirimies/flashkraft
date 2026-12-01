//! Flash Pipeline
//!
//! Implements the entire privileged flash pipeline in-process.
//!
//! ## Privilege model
//!
//! Three ways the pipeline gets to open a raw device (module `privilege`):
//!
//! 1. **setuid-root install** — at startup `main` calls
//!    [`initialize_privileges`], which drops the effective UID to the
//!    invoking user and keeps root only as the saved UID.
//! 2. **Transparent escalation (TUI and web)** — a binary that is not
//!    setuid re-execs itself once through `sudo`/`pkexec`, then applies the
//!    same drop.
//! 3. **Privileged helper (GUI)** — the GUI stays unprivileged and starts a
//!    headless child through `pkexec` that runs only this pipeline
//!    ([`initialize_helper_privileges`]).
//!
//! In all three the process runs as the user and becomes root only for
//! single calls — opening a **device node**, `umount2`, two ioctls — under a
//! process-wide lock. Privilege restoration is verified; failure aborts
//! rather than returning control to a UI that may still be root.
//!
//! The target is opened once with exclusive read/write access and retained
//! through capacity validation, writing, syncing, partition refresh, and
//! verification, so a path that is reused meanwhile cannot redirect a stage.
//!
//! ## Pipeline stages
//!
//! 1. Validate inputs: image exists, is not empty and is not a container
//!    that cannot be unpacked; target exists and is not a partition. If a
//!    checksum file lies next to the image, the image must match it
//! 2. Unmount every mounted partition of the target
//! 3. Write the image in 4 MiB blocks — unpacking it on the fly when it is
//!    compressed ([`crate::image_source`]) — hashing it (SHA-256) on the way and
//!    forcing the data to the device every 32 MiB so progress is real
//! 4. `fsync` the device (hard error on failure)
//! 5. Ask the kernel to re-read the partition table
//! 6. Drop the cached pages, read the device back and compare its SHA-256
//!
//! ## Module layout
//!
//! - `privilege` — startup drop and the root window
//! - `windows` — Win32 volume lock, dismount and drive ioctls
//! - this file — the pipeline and its event types

#[cfg(unix)]
use nix::libc;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::bmap::{Bmap, Extent};
use crate::domain::ImageFormat;
use crate::image_source::ImageSource;

mod privilege;
pub mod tools;
#[cfg(target_os = "linux")]
use privilege::which_exists;
#[cfg(unix)]
use privilege::with_effective_root;
pub use privilege::{
    can_escalate_in_process, initialize_helper_privileges, initialize_privileges, set_real_uid,
    started_by_root,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Write / read-back buffer: 4 MiB is a sweet spot for USB throughput.
const BLOCK_SIZE: usize = 4 * 1024 * 1024;

/// Written data is forced to the device this often (see `write_image_files`).
const SYNC_INTERVAL: u64 = 32 * 1024 * 1024;

/// How often, and how long apart, a busy target is tried again after the
/// unmount (2 s in total).
const BUSY_RETRIES: u32 = 10;
const BUSY_RETRY_DELAY: Duration = Duration::from_millis(200);

/// Minimum interval between `FlashEvent::Progress` emissions.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(400);

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Compute transfer speed in MB/s from bytes transferred and elapsed time.
fn compute_speed_mb_s(bytes: u64, elapsed: Duration) -> f32 {
    let s = elapsed.as_secs_f32();
    if s > 0.001 {
        (bytes as f32 / (1024.0 * 1024.0)) / s
    } else {
        0.0
    }
}

/// Extract the basename of a device path (e.g. "/dev/sdb" → "sdb").
#[cfg(target_os = "linux")]
fn device_basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Returns `Some(speed_mb_s)` if enough time has passed since `last_report`
/// for a progress update, otherwise `None`.  Updates `last_report` in place.
fn should_report_progress(
    bytes: u64,
    start: Instant,
    last_report: &mut Instant,
    force: bool,
) -> Option<f32> {
    let now = Instant::now();
    if now.duration_since(*last_report) >= PROGRESS_INTERVAL || force {
        *last_report = now;
        Some(compute_speed_mb_s(bytes, now.duration_since(start)))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// A stage of the flash pipeline.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FlashStage {
    /// Initial state before the pipeline starts.
    Starting,
    /// The image file is compared with its published checksum.
    Checking,
    /// All partitions of the target device are being lazily unmounted.
    Unmounting,
    /// The image is being written to the block device in 4 MiB chunks.
    Writing,
    /// Kernel write-back caches are being flushed (`fsync` / `sync`).
    Syncing,
    /// The kernel is asked to re-read the partition table (`BLKRRPART`).
    Rereading,
    /// SHA-256 of the source image is compared against a read-back of the device.
    Verifying,
    /// The entire pipeline completed successfully.
    Done,
    /// The pipeline terminated with an error.
    Failed(String),
}

impl std::fmt::Display for FlashStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlashStage::Starting => write!(f, "Starting…"),
            FlashStage::Checking => write!(f, "Checking the image's checksum…"),
            FlashStage::Unmounting => write!(f, "Unmounting partitions…"),
            FlashStage::Writing => write!(f, "Writing image to device…"),
            FlashStage::Syncing => write!(f, "Flushing write buffers…"),
            FlashStage::Rereading => write!(f, "Refreshing partition table…"),
            FlashStage::Verifying => write!(f, "Verifying written data…"),
            FlashStage::Done => write!(f, "Flash complete!"),
            FlashStage::Failed(m) => write!(f, "Failed: {m}"),
        }
    }
}

/// Share of the overall progress bar taken by writing; reading the device
/// back for verification takes about as long and gets the rest.
pub const WRITE_SHARE: f32 = 0.5;

/// One `0.0–1.0` figure for a flash from its write and verify fractions —
/// the same in every front-end and for single and multi-drive flashes.
pub fn overall_progress(write: f32, verify: f32) -> f32 {
    (write.clamp(0.0, 1.0) * WRITE_SHARE + verify.clamp(0.0, 1.0) * (1.0 - WRITE_SHARE))
        .clamp(0.0, 1.0)
}

/// A typed event emitted by the flash pipeline.
///
/// Sent over [`std::sync::mpsc`] to the flash worker — no text parsing.
#[derive(Debug, Clone)]
pub enum FlashEvent {
    /// A pipeline stage transition.
    Stage(FlashStage),
    /// Write-progress update.
    Progress {
        bytes_written: u64,
        total_bytes: u64,
        speed_mb_s: f32,
    },
    /// Verification read-back progress (bytes of the device read so far).
    VerifyProgress {
        bytes_read: u64,
        total_bytes: u64,
        speed_mb_s: f32,
    },
    /// Informational log message (not an error).
    Log(String),
    /// The pipeline finished successfully.
    Done,
    /// The pipeline failed; the string is a human-readable error.
    Error(String),
}

// ---------------------------------------------------------------------------
// Unified frontend event type
// ---------------------------------------------------------------------------

/// A normalised progress event suitable for consumption by any frontend
/// (Iced GUI, Ratatui TUI, web dashboard).
///
/// Differences from the raw [`FlashEvent`]:
/// - `Progress` and `VerifyProgress` carry a ready `0.0–1.0` fraction.
/// - `Log` becomes `Message`.
/// - `Done` / `Error` become `Completed` / `Failed`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FlashUpdate {
    /// The pipeline entered a new stage. Match on the stage; use its
    /// `Display` for the label.
    Stage(FlashStage),
    /// Write progress.
    ///
    /// `progress` is `bytes_written / total_bytes` clamped to `[0.0, 1.0]`.
    Progress {
        progress: f32,
        bytes_written: u64,
        speed_mb_s: f32,
    },
    /// Verification read-back progress; `overall` is in `[0.0, 1.0]`.
    VerifyProgress {
        overall: f32,
        bytes_read: u64,
        total_bytes: u64,
        speed_mb_s: f32,
    },
    /// A human-readable log line.
    Message(String),
    /// The flash pipeline finished successfully.
    Completed,
    /// The flash pipeline failed; the string is a human-readable error.
    Failed(String),
}

fn fraction(done: u64, total: u64) -> f32 {
    if total > 0 {
        (done as f64 / total as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

impl From<FlashEvent> for FlashUpdate {
    fn from(event: FlashEvent) -> Self {
        match event {
            FlashEvent::Progress {
                bytes_written,
                total_bytes,
                speed_mb_s,
            } => FlashUpdate::Progress {
                progress: fraction(bytes_written, total_bytes),
                bytes_written,
                speed_mb_s,
            },
            FlashEvent::VerifyProgress {
                bytes_read,
                total_bytes,
                speed_mb_s,
            } => FlashUpdate::VerifyProgress {
                overall: fraction(bytes_read, total_bytes),
                bytes_read,
                total_bytes,
                speed_mb_s,
            },
            FlashEvent::Stage(stage) => FlashUpdate::Stage(stage),
            FlashEvent::Log(msg) => FlashUpdate::Message(msg),
            FlashEvent::Done => FlashUpdate::Completed,
            FlashEvent::Error(e) => FlashUpdate::Failed(e),
        }
    }
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Run the full flash pipeline in the **calling thread**.
///
/// This function is blocking and must be called from a dedicated
/// `std::thread::spawn` thread, not from an async executor.
///
/// # Arguments
///
/// * `image_path`  – path to the source image file
/// * `device_path` – path to the target block device (e.g. `/dev/sdb`)
/// * `tx`          – channel to send [`FlashEvent`] progress updates
/// * `cancel`      – set to `true` to abort the pipeline between blocks
pub fn run_pipeline(
    image_path: &str,
    device_path: &str,
    tx: mpsc::Sender<FlashEvent>,
    cancel: Arc<AtomicBool>,
) {
    if let Err(e) = flash_pipeline(image_path, device_path, &tx, cancel) {
        let _ = tx.send(FlashEvent::Error(e));
    }
}

// ---------------------------------------------------------------------------
// Top-level pipeline
// ---------------------------------------------------------------------------

fn send(tx: &mpsc::Sender<FlashEvent>, event: FlashEvent) {
    // If the receiver is gone the GUI has been closed — ignore silently.
    let _ = tx.send(event);
}

fn log(tx: &mpsc::Sender<FlashEvent>, message: impl Into<String>) {
    send(tx, FlashEvent::Log(message.into()));
}

fn flash_pipeline(
    image_path: &str,
    device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    // ── Validate inputs ──────────────────────────────────────────────────────
    // The source is an image file — or another drive, for a clone.
    let cloning = is_device_path(image_path);
    if !cloning && !Path::new(image_path).is_file() {
        return Err(format!("Image file not found: {image_path}"));
    }

    if !Path::new(device_path).exists() {
        return Err(format!("Target device not found: {device_path}"));
    }

    // Guard against partition nodes (e.g. /dev/sdb1 instead of /dev/sdb).
    #[cfg(target_os = "linux")]
    reject_partition_node(device_path)?;

    let (mut source, block_map) = if cloning {
        if same_device(image_path, device_path) {
            return Err(format!(
                "Source and target are the same drive ({device_path})"
            ));
        }
        let (device, len) = open_device_for_reading(image_path)?;
        log(tx, format!("Cloning {image_path} ({len} bytes)"));
        (ImageSource::from_device(device, len), None)
    } else {
        open_image(image_path, tx, &cancel)?
    };
    if source.is_empty() {
        return Err(if cloning {
            format!("Source drive {image_path} reports zero capacity")
        } else {
            "Image file is empty".to_string()
        });
    }

    // ── Step 1: Unmount ──────────────────────────────────────────────────────
    send(tx, FlashEvent::Stage(FlashStage::Unmounting));
    // Held to the end: on Windows it keeps the volumes locked while we write.
    let unmounted = unmount_device(device_path, tx);

    // Open the target exactly once after unmounting. The retained handle is
    // capacity-checked and used through write, sync, partition refresh, and
    // verification so a reused path can never redirect later stages.
    let image_len = block_map.as_ref().map(|m| m.image_size).or(source.len());
    let mut target = prepare_target(device_path, image_len)?;

    // ── Step 2: Write (hashing the image as it is read) ──────────────────────
    send(tx, FlashEvent::Stage(FlashStage::Writing));
    log(
        tx,
        match image_len {
            Some(len) => format!("Writing {len} bytes from {image_path} → {device_path}"),
            None => format!("Writing {image_path} → {device_path}"),
        },
    );
    // What was written, as stretches of the drive: the whole image, or —
    // with a block map — only the blocks that hold data.
    let (image_hash, written) = match &block_map {
        Some(map) => {
            let extents = map.extents();
            let hash = write_mapped(&mut source, &mut target, device_path, &extents, tx, &cancel)?;
            (hash, extents)
        }
        None => {
            let (hash, len) =
                write_image_files(&mut source, &mut target, device_path, tx, &cancel)?;
            (hash, vec![whole_image(len)])
        }
    };
    drop(source);

    ensure_not_cancelled(&cancel)?;

    // ── Step 3: Sync ─────────────────────────────────────────────────────────
    send(tx, FlashEvent::Stage(FlashStage::Syncing));
    sync_device(&target.file, device_path, tx)?;

    ensure_not_cancelled(&cancel)?;

    // ── Step 4: Re-read partition table ─────────────────────────────────────
    send(tx, FlashEvent::Stage(FlashStage::Rereading));
    reread_partition_table(&target.file, device_path, tx);

    ensure_not_cancelled(&cancel)?;

    // ── Step 5: Verify ───────────────────────────────────────────────────────
    send(tx, FlashEvent::Stage(FlashStage::Verifying));
    // Read the medium, not the copy of our own writes in the page cache.
    drop_cached_pages(&target, tx);
    verify_extents(&mut target, &image_hash, device_path, &written, tx, &cancel)?;

    // ── Done ─────────────────────────────────────────────────────────────────
    // Let go of the drive *before* saying so: "done" must mean that the next
    // reader — a program, the user's file manager — can open it. (On Windows
    // an exclusive open and the volume locks would otherwise still be held
    // when the front-end reports success.)
    drop(target);
    unmounted.release();
    send(tx, FlashEvent::Done);
    Ok(())
}

/// Open an image file as the pipeline's source: refuse what cannot be
/// unpacked, warn about what will not boot, and check the image against a
/// checksum published next to it — all before the drive is touched.
fn open_image(
    image_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<(ImageSource, Option<Bmap>), String> {
    let path = Path::new(image_path);
    // Containers we cannot unpack are refused: written byte for byte they
    // "verify" and never boot.
    let format = ImageFormat::of_file(path);
    if let Some(error) = format.error() {
        return Err(error);
    }
    if let Some(warning) = format.warning() {
        log(tx, format!("Warning — {warning}"));
    }

    let source = ImageSource::open(path)?;
    if source.probe().file_len == 0 {
        return Err("Image file is empty".to_string());
    }
    if let Some(kind) = source.probe().compression {
        log(
            tx,
            format!(
                "The image is {} compressed; unpacking while writing",
                kind.name()
            ),
        );
    }

    // A damaged download must not cost a drive.
    if crate::checksum::find_sidecar(path).is_some() {
        send(tx, FlashEvent::Stage(FlashStage::Checking));
        if let crate::checksum::Verdict::Matches(origin) =
            crate::checksum::verify_image(path, None, cancel, |_, _| {})?
        {
            log(
                tx,
                format!("The image matches its published checksum ({origin})"),
            );
        }
    }
    let block_map = find_block_map(path, &source, tx);
    Ok((source, block_map))
}

/// The block map next to the image, if there is one that fits it.
///
/// A map that cannot be read, or that describes an image of another size,
/// is not an error: the image is then written whole, which is always right.
fn find_block_map(
    image: &Path,
    source: &ImageSource,
    tx: &mpsc::Sender<FlashEvent>,
) -> Option<Bmap> {
    let path = crate::bmap::find(image)?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let map = match crate::bmap::load(&path) {
        Ok(map) => map,
        Err(error) => {
            log(tx, format!("Warning — ignoring {name}: {error}"));
            return None;
        }
    };
    if let Some(len) = source.len()
        && len != map.image_size
    {
        log(
            tx,
            format!(
                "Warning — ignoring {name}: it describes an image of {} bytes, this one has {len}",
                map.image_size
            ),
        );
        return None;
    }
    log(
        tx,
        format!(
            "Using the block map {name}: writing {} of {} bytes",
            map.mapped_bytes(),
            map.image_size
        ),
    );
    Some(map)
}

/// `true` when `path` names a drive rather than a file: a device node on
/// Unix, `\\.\PhysicalDriveN` on Windows.
pub fn is_device_path(path: &str) -> bool {
    #[cfg(unix)]
    {
        is_device_node(path)
    }
    #[cfg(windows)]
    {
        path.to_ascii_lowercase().starts_with(r"\\.\physicaldrive")
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

/// `true` when two paths name the same drive (also through symlinks such as
/// `/dev/disk/by-id/…`, and macOS's `rdiskN`/`diskN` pair).
pub fn same_device(a: &str, b: &str) -> bool {
    let resolve = |p: &str| {
        std::fs::canonicalize(p)
            .map(|c| c.to_string_lossy().into_owned())
            .unwrap_or_else(|_| p.to_string())
            .replace("/dev/rdisk", "/dev/disk")
            .to_ascii_lowercase()
    };
    resolve(a) == resolve(b)
}

/// Open a drive for reading — the source of a backup or a clone — and
/// return it with its size in bytes.
///
/// Like the target of a flash, a device node is opened through root when the
/// user may not read it; a regular file (tests) is opened as the user.
pub fn open_device_for_reading(device_path: &str) -> Result<(std::fs::File, u64), String> {
    let open = || std::fs::File::open(device_path);
    let result = match open() {
        #[cfg(unix)]
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied && is_device_node(device_path) =>
        {
            with_effective_root(|| Ok(open()))?
        }
        other => other,
    };
    let file = result.map_err(|error| describe_open_error(device_path, &error))?;
    let metadata = file
        .metadata()
        .map_err(|e| format!("Cannot inspect '{device_path}': {e}"))?;
    if metadata.is_file() {
        return Ok((file, metadata.len()));
    }

    #[cfg(target_os = "linux")]
    let len = linux_block_capacity(&file, device_path)?;
    #[cfg(target_os = "macos")]
    let len = macos_disk_capacity(&file, device_path)?;
    #[cfg(target_os = "windows")]
    let len = windows::disk_capacity(&file)?;
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let len = {
        return Err(format!(
            "Reading '{device_path}' is not supported on this platform"
        ));
    };
    Ok((file, len))
}

fn ensure_not_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        Err("Flash operation cancelled by user".to_string())
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Partition-node guard (Linux only)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn reject_partition_node(device_path: &str) -> Result<(), String> {
    let dev_name = device_basename(device_path);

    let is_partition = {
        let bytes = dev_name.as_bytes();
        if bytes.is_empty() || !bytes[bytes.len() - 1].is_ascii_digit() {
            false
        } else {
            let stem = dev_name.trim_end_matches(|c: char| c.is_ascii_digit());
            if stem.ends_with('p') && stem.len() > 1 {
                // "disk0p1" style: partition of a digit-indexed device
                // (mmcblk0p1, nvme0n1p1, loop0p1).  Confirm char before 'p'
                // is a digit so we don't false-positive on e.g. "sdp".
                stem[..stem.len() - 1].ends_with(|c: char| c.is_ascii_digit())
            } else {
                // "sda1" style: partition of a letter-indexed device.
                // The stem must be purely alphabetic AND start with a known
                // disk-type prefix.  This avoids false positives on whole
                // disks whose names happen to be all-alpha (mmcblk0, loop0).
                !stem.is_empty()
                    && stem.chars().all(|c| c.is_ascii_alphabetic())
                    && (stem.starts_with("sd")
                        || stem.starts_with("hd")
                        || stem.starts_with("vd")
                        || stem.starts_with("xvd"))
            }
        }
    };

    if is_partition {
        let whole = if dev_name
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .ends_with('p')
        {
            // mmcblk0p1 → mmcblk0: strip trailing digits then the 'p'
            let stem = dev_name.trim_end_matches(|c: char| c.is_ascii_digit());
            &stem[..stem.len() - 1]
        } else {
            // sda1 → sda: strip trailing digits
            dev_name.trim_end_matches(|c: char| c.is_ascii_digit())
        };
        return Err(format!(
            "Refusing to write to partition node '{device_path}'. \
             Select the whole-disk device (e.g. /dev/{whole}) instead."
        ));
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Opening the target
// ---------------------------------------------------------------------------

/// The opened flash target, kept for the whole pipeline.
#[derive(Debug)]
struct Target {
    file: std::fs::File,
    /// Exact size in bytes when the OS reports one (block devices).
    capacity: Option<u64>,
    /// A device node rather than a regular file.
    is_device: bool,
}

/// Why opening the target failed, in words a person can act on.
fn describe_open_error(device_path: &str, error: &io::Error) -> String {
    let busy = is_busy(error);
    // Windows: ERROR_WRITE_PROTECT (19), ERROR_NOT_READY (21).
    #[cfg(windows)]
    let (read_only, no_medium) = (
        error.raw_os_error() == Some(19),
        error.raw_os_error() == Some(21),
    );
    #[cfg(unix)]
    let (read_only, no_medium) = (
        error.raw_os_error() == Some(libc::EROFS),
        matches!(error.raw_os_error(), Some(libc::ENXIO | libc::ENODEV)) || {
            #[cfg(target_os = "linux")]
            {
                error.raw_os_error() == Some(libc::ENOMEDIUM)
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        },
    );
    #[cfg(not(any(unix, windows)))]
    let (read_only, no_medium) = (false, false);

    if busy {
        format!(
            "Device '{device_path}' is busy: a partition is still mounted or another program \
             (a second flash?) has it open"
        )
    } else if read_only {
        format!("Device '{device_path}' is write-protected (check the lock switch on the card)")
    } else if no_medium {
        format!("Device '{device_path}' has no medium or was removed")
    } else if error.kind() == io::ErrorKind::PermissionDenied {
        format!(
            "No permission to write to '{device_path}'. Raw devices need root: start FlashKraft \
             from a setuid-root install, or let it ask through sudo/pkexec."
        )
    } else {
        format!("Cannot open target '{device_path}' for exclusive read/write access: {error}")
    }
}

/// "Somebody else has it open" — `EBUSY`, or a sharing/lock violation on
/// Windows (errors 32 and 33).
fn is_busy(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::EBUSY)
    }
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(32 | 33))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = error;
        false
    }
}

/// `true` when `path` is a device node (never a regular file, pipe, …).
#[cfg(unix)]
fn is_device_node(path: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).is_ok_and(|m| {
        let t = m.file_type();
        t.is_block_device() || t.is_char_device()
    })
}

fn open_target_once(device_path: &str) -> Result<std::fs::File, String> {
    let open = || {
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true);

        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_EXCL);
        }

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }

        options.open(device_path)
    };

    let open_as_needed = || -> Result<io::Result<std::fs::File>, String> {
        match open() {
            // Root is only ever used to open a device node. A regular file the
            // caller cannot write stays unwritable, whatever the install.
            #[cfg(unix)]
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    && is_device_node(device_path) =>
            {
                with_effective_root(|| Ok(open()))
            }
            other => Ok(other),
        }
    };

    // Right after the unmount the device can stay busy for a moment: the
    // kernel releases it once the file system is torn down, and the desktop
    // probes a changed disk. Give it a little time before calling it busy.
    let mut result = open_as_needed()?;
    for _ in 0..BUSY_RETRIES {
        if !result.as_ref().is_err_and(is_busy) {
            break;
        }
        std::thread::sleep(BUSY_RETRY_DELAY);
        result = open_as_needed()?;
    }

    result.map_err(|error| describe_open_error(device_path, &error))
}

/// Open the target. `image_size` is the number of bytes that will be
/// written when it is known up front; the capacity is checked against it
/// here, and otherwise while writing.
fn prepare_target(device_path: &str, image_size: Option<u64>) -> Result<Target, String> {
    let file = open_target_once(device_path)?;
    let metadata = file
        .metadata()
        .map_err(|e| format!("Cannot inspect opened target '{device_path}': {e}"))?;
    let mut target = Target {
        file,
        capacity: None,
        is_device: !metadata.is_file(),
    };

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::FileTypeExt;
        if metadata.file_type().is_block_device() {
            target.capacity = Some(linux_block_capacity(&target.file, device_path)?);
        } else if target.is_device {
            return Err(format!(
                "Refusing target '{device_path}': it is neither a whole block device nor a regular test file"
            ));
        }
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::FileTypeExt;
        let file_type = metadata.file_type();
        if file_type.is_block_device() || file_type.is_char_device() {
            target.capacity = Some(macos_disk_capacity(&target.file, device_path)?);
        } else if target.is_device {
            return Err(format!(
                "Refusing target '{device_path}': unsupported device type"
            ));
        }
    }

    #[cfg(target_os = "windows")]
    if device_path
        .to_ascii_lowercase()
        .starts_with(r"\\.\physicaldrive")
    {
        target.is_device = true;
        target.capacity = Some(windows::disk_capacity(&target.file)?);
    }

    if let Some(capacity) = target.capacity {
        validate_target_capacity(image_size.unwrap_or(0), capacity)?;
    }
    Ok(target)
}

fn validate_target_capacity(image_size: u64, capacity: u64) -> Result<(), String> {
    if capacity == 0 {
        return Err("Target device reports zero capacity".to_string());
    }
    if image_size > capacity {
        return Err(format!(
            "Image is too large for target: image is {image_size} bytes, target capacity is {capacity} bytes"
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code, reason = "BLKGETSIZE64 ioctl on an open block device")]
fn linux_block_capacity(file: &std::fs::File, device_path: &str) -> Result<u64, String> {
    use nix::ioctl_read;
    use std::os::unix::io::AsRawFd;

    ioctl_read!(blkgetsize64, 0x12, 114, u64);
    let mut capacity = 0u64;
    unsafe { blkgetsize64(file.as_raw_fd(), &mut capacity) }
        .map_err(|e| format!("Cannot determine exact capacity of '{device_path}': {e}"))?;
    Ok(capacity)
}

/// Block size × block count of an opened `/dev/diskN` or `/dev/rdiskN`.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "DKIOCGETBLOCK* ioctls on an open disk device")]
fn macos_disk_capacity(file: &std::fs::File, device_path: &str) -> Result<u64, String> {
    use nix::ioctl_read;
    use std::os::unix::io::AsRawFd;

    ioctl_read!(dkiocgetblocksize, b'd', 24, u32);
    ioctl_read!(dkiocgetblockcount, b'd', 25, u64);
    let (mut size, mut count) = (0u32, 0u64);
    let fd = file.as_raw_fd();
    unsafe { dkiocgetblocksize(fd, &mut size) }
        .and_then(|_| unsafe { dkiocgetblockcount(fd, &mut count) })
        .map_err(|e| format!("Cannot determine exact capacity of '{device_path}': {e}"))?;
    Ok(u64::from(size).saturating_mul(count))
}

// ---------------------------------------------------------------------------
// Step 1 – Unmount
// ---------------------------------------------------------------------------

/// What unmounting left to hold on to. On Windows the volume locks: closing
/// them would let the system mount the volumes again in the middle of the
/// write. Elsewhere there is nothing to keep.
#[derive(Debug, Default)]
struct Unmounted {
    #[cfg(target_os = "windows")]
    _volumes: Vec<windows::VolumeLock>,
}

impl Unmounted {
    /// Give back what unmounting kept (the Windows volume locks); nothing
    /// elsewhere. A method, so the intent reads the same on every platform.
    fn release(self) {}
}

#[cfg(target_os = "linux")]
fn unmount_device(device_path: &str, tx: &mpsc::Sender<FlashEvent>) -> Unmounted {
    let table = crate::mounts::read();
    let mounted = crate::mounts::for_device(&table, device_path);
    if mounted.is_empty() {
        log(tx, "No mounted partitions found");
    }
    for entry in mounted {
        log(
            tx,
            format!("Unmounting {} ({})", entry.mount_point, entry.device),
        );
        if let Err(error) = unmount_entry(entry) {
            log(
                tx,
                format!("Warning — could not unmount {}: {error}", entry.mount_point),
            );
        }
    }
    Unmounted::default()
}

/// Unmount one mounted partition: through udisks when it is there (so the
/// desktop's automounter knows and does not mount it again), else `umount2`.
#[cfg(target_os = "linux")]
#[allow(unsafe_code, reason = "umount2 from libc")]
fn unmount_entry(entry: &crate::mounts::MountEntry) -> Result<(), String> {
    use std::ffi::CString;

    if which_exists("udisksctl") && udisks_unmount(&entry.device) {
        return Ok(());
    }

    // A vanished mount point is already detached; avoid entering a
    // privilege scope for it (and keep this race harmless).
    if !Path::new(&entry.mount_point).exists() {
        return Ok(());
    }

    let c_path = CString::new(entry.mount_point.as_str())
        .map_err(|_| "mount point contains an embedded NUL".to_string())?;
    with_effective_root(|| {
        if unsafe { libc::umount2(c_path.as_ptr(), libc::MNT_DETACH) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            // Not mounted (any more): nothing left to do.
            Some(libc::EINVAL) | Some(libc::ENOENT) => Ok(()),
            _ => Err(error.to_string()),
        }
    })
}

/// `udisksctl unmount -b <block device>`, given at most five seconds.
#[cfg(target_os = "linux")]
fn udisks_unmount(block_device: &str) -> bool {
    let Ok(mut child) = std::process::Command::new("udisksctl")
        .args(["unmount", "--no-user-interaction", "-b", block_device])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// macOS has no mount table to read; `diskutil unmountDisk` unmounts every
/// volume of the disk in one call.
#[cfg(target_os = "macos")]
fn unmount_device(device_path: &str, tx: &mpsc::Sender<FlashEvent>) -> Unmounted {
    // `/dev/rdisk4` and `/dev/disk4` are the same disk to diskutil.
    let disk = device_path.replace("/dev/rdisk", "/dev/disk");
    match std::process::Command::new("diskutil")
        .args(["unmountDisk", &disk])
        .output()
    {
        Ok(out) if out.status.success() => log(tx, format!("Unmounted all volumes of {disk}")),
        Ok(out) => log(
            tx,
            format!(
                "Warning — diskutil unmountDisk {disk} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ),
        Err(e) => log(tx, format!("Warning — cannot run diskutil: {e}")),
    }
    Unmounted::default()
}

/// Lock and dismount every volume on the physical drive; the locks are
/// returned so they last as long as the flash.
#[cfg(target_os = "windows")]
fn unmount_device(device_path: &str, tx: &mpsc::Sender<FlashEvent>) -> Unmounted {
    let mut volumes = Vec::new();
    for volume in windows::find_volumes_on_physical_drive(device_path) {
        match windows::lock_and_dismount_volume(&volume) {
            Ok((lock, note)) => {
                log(tx, format!("Dismounted volume {volume}"));
                if let Some(note) = note {
                    log(tx, format!("Warning — {note}"));
                }
                volumes.push(lock);
            }
            Err(e) => log(tx, format!("Warning — could not dismount {volume}: {e}")),
        }
    }
    if volumes.is_empty() {
        log(tx, "No mounted volumes found");
    }
    Unmounted { _volumes: volumes }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn unmount_device(_device_path: &str, tx: &mpsc::Sender<FlashEvent>) -> Unmounted {
    log(tx, "Unmounting is not supported on this platform");
    Unmounted::default()
}

// ---------------------------------------------------------------------------
// Step 2 – Write image
// ---------------------------------------------------------------------------

/// Read until `buf` is full or the reader ends; returns the bytes read.
fn read_full(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Length to transfer for a chunk of `len` bytes when the target is a raw
/// device that only takes whole sectors: `len` rounded up to 4096, or to 512
/// when 4096 would run past the `room` left on the device, or `len` itself
/// when neither fits.
fn sector_aligned_len(len: usize, room: u64) -> usize {
    [4096usize, 512]
        .iter()
        .map(|sector| len.div_ceil(*sector) * sector)
        .find(|padded| *padded as u64 <= room)
        .unwrap_or(len)
}

/// Raw disk devices outside Linux (`/dev/rdiskN`, `\\.\PhysicalDriveN`)
/// reject I/O that is not a whole number of sectors.
fn needs_sector_alignment(target: &Target) -> bool {
    target.is_device && !cfg!(target_os = "linux")
}

/// `true` for "this file descriptor cannot be synced", as opposed to an I/O
/// error: a periodic flush that is not supported is skipped, not fatal.
fn sync_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(
            error.raw_os_error(),
            Some(libc::EINVAL | libc::ENOTTY | libc::ENOTSUP)
        )
    }
    #[cfg(not(unix))]
    {
        error.kind() == io::ErrorKind::Unsupported
    }
}

/// Copy the image to the target; returns the SHA-256 of what was written
/// (lower-case hex) and its length.
///
/// Every [`SYNC_INTERVAL`] the written data is forced to the device. Without
/// that the kernel accepts the whole image into its page cache in seconds,
/// the bar jumps to 100 % and the real write then happens during an
/// unreportable, uncancellable `fsync` that can last minutes.
fn write_image_files(
    source: &mut ImageSource,
    target: &mut Target,
    device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<(String, u64), String> {
    use sha2::{Digest, Sha256};

    target
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("Cannot seek target '{device_path}': {e}"))?;

    let align = needs_sector_alignment(target);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BLOCK_SIZE];

    let mut bytes_written: u64 = 0;
    let mut unsynced: u64 = 0;
    let start = Instant::now();
    let mut last_report = Instant::now();

    loop {
        // Honour cancellation requests between blocks.
        ensure_not_cancelled(cancel)?;

        // A full block, or less at the end of the image.
        let n = read_full(source, &mut buf).map_err(|e| format!("Read error on image: {e}"))?;
        if n == 0 {
            break;
        }
        // For an image whose length was not known up front, this is where
        // a drive that is too small is found out.
        if let Some(capacity) = target.capacity
            && bytes_written + n as u64 > capacity
        {
            return Err(format!(
                "Image is too large for target: it unpacks to more than the drive's {capacity} bytes"
            ));
        }
        hasher.update(&buf[..n]);

        // The last chunk of an image that is not a whole number of sectors
        // is padded with zeros (the buffer is 4 MiB, so the pad always fits).
        let out = if align {
            let room = target
                .capacity
                .map_or(u64::MAX, |c| c.saturating_sub(bytes_written));
            let padded = sector_aligned_len(n, room).min(buf.len());
            buf[n..padded].fill(0);
            padded
        } else {
            n
        };
        target
            .file
            .write_all(&buf[..out])
            .map_err(|e| format!("Write error on device: {e}"))?;

        bytes_written += n as u64;
        unsynced += n as u64;

        if unsynced >= SYNC_INTERVAL {
            unsynced = 0;
            if let Err(e) = target.file.sync_data()
                && !sync_unsupported(&e)
            {
                return Err(format!("Write error on device (flush): {e}"));
            }
        }

        if let Some(speed_mb_s) =
            should_report_progress(bytes_written, start, &mut last_report, false)
        {
            send(
                tx,
                FlashEvent::Progress {
                    bytes_written,
                    // An estimate while the unpacked length is unknown.
                    total_bytes: source.estimated_total(bytes_written).max(bytes_written + 1),
                    speed_mb_s,
                },
            );
        }
    }

    if let Some(expected) = source.len()
        && expected != bytes_written
    {
        return Err(format!(
            "Image ended early: expected {expected} bytes, read {bytes_written}"
        ));
    }
    if bytes_written == 0 {
        return Err("Image file is empty".to_string());
    }

    // The last word on progress is always "all of it".
    let speed_mb_s =
        should_report_progress(bytes_written, start, &mut last_report, true).unwrap_or(0.0);
    send(
        tx,
        FlashEvent::Progress {
            bytes_written,
            total_bytes: bytes_written,
            speed_mb_s,
        },
    );

    log(tx, format!("Image write complete ({bytes_written} bytes)"));
    Ok((hex(&hasher.finalize()), bytes_written))
}

/// Write only the given stretches of the image (a block map's mapped
/// ranges); returns the SHA-256 of what was written, in order.
///
/// The image is a stream, so what lies between the stretches is read and
/// dropped; on the drive it is skipped and stays as it was. Each stretch is
/// checked against its checksum from the map as it goes by.
fn write_mapped(
    source: &mut ImageSource,
    target: &mut Target,
    device_path: &str,
    extents: &[Extent],
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let total: u64 = extents.iter().map(|e| e.len).sum();
    let align = needs_sector_alignment(target);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BLOCK_SIZE];

    let mut position: u64 = 0; // in the image stream
    let mut bytes_written: u64 = 0;
    let mut unsynced: u64 = 0;
    let start = Instant::now();
    let mut last_report = Instant::now();
    let ended_early =
        |at: u64| format!("Image ended early: its block map expects more than {at} bytes");

    for extent in extents {
        // Unmapped blocks before this stretch: read past them.
        let mut gap = extent.offset.saturating_sub(position);
        while gap > 0 {
            ensure_not_cancelled(cancel)?;
            let wanted = gap.min(buf.len() as u64) as usize;
            let n = read_full(source, &mut buf[..wanted])
                .map_err(|e| format!("Read error on image: {e}"))?;
            if n < wanted {
                return Err(ended_early(position + n as u64));
            }
            gap -= n as u64;
            position += n as u64;
        }

        target
            .file
            .seek(SeekFrom::Start(extent.offset))
            .map_err(|e| format!("Cannot seek target '{device_path}': {e}"))?;
        let mut range_hasher = extent.sha256.as_ref().map(|_| Sha256::new());
        let mut remaining = extent.len;
        while remaining > 0 {
            ensure_not_cancelled(cancel)?;
            let wanted = remaining.min(buf.len() as u64) as usize;
            let n = read_full(source, &mut buf[..wanted])
                .map_err(|e| format!("Read error on image: {e}"))?;
            if n < wanted {
                return Err(ended_early(position + n as u64));
            }
            hasher.update(&buf[..n]);
            if let Some(range_hasher) = range_hasher.as_mut() {
                range_hasher.update(&buf[..n]);
            }

            // Only the image's last block can be short of a sector.
            let out = if align {
                let room = target
                    .capacity
                    .map_or(u64::MAX, |c| c.saturating_sub(position));
                let padded = sector_aligned_len(n, room).min(buf.len());
                buf[n..padded].fill(0);
                padded
            } else {
                n
            };
            target
                .file
                .write_all(&buf[..out])
                .map_err(|e| format!("Write error on device: {e}"))?;

            remaining -= n as u64;
            position += n as u64;
            bytes_written += n as u64;
            unsynced += n as u64;
            if unsynced >= SYNC_INTERVAL {
                unsynced = 0;
                if let Err(e) = target.file.sync_data()
                    && !sync_unsupported(&e)
                {
                    return Err(format!("Write error on device (flush): {e}"));
                }
            }
            if let Some(speed_mb_s) = should_report_progress(
                bytes_written,
                start,
                &mut last_report,
                bytes_written >= total,
            ) {
                send(
                    tx,
                    FlashEvent::Progress {
                        bytes_written,
                        total_bytes: total,
                        speed_mb_s,
                    },
                );
            }
        }

        if let (Some(expected), Some(range_hasher)) = (&extent.sha256, range_hasher)
            && hex(&range_hasher.finalize()) != *expected
        {
            return Err(format!(
                "The image does not match its block map at bytes {}–{}: the image is damaged, \
                 or the map belongs to another image",
                extent.offset,
                extent.offset + extent.len
            ));
        }
    }

    log(
        tx,
        format!(
            "Image write complete ({bytes_written} bytes in {} ranges)",
            extents.len()
        ),
    );
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Step 3 – Sync
// ---------------------------------------------------------------------------

/// Flush what the last partial [`SYNC_INTERVAL`] left in the page cache.
///
/// Only this device is flushed: a global `sync()` would also wait for every
/// other disk — including the other drives of a parallel flash.
fn sync_device(
    target: &std::fs::File,
    device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
) -> Result<(), String> {
    target.sync_all().map_err(|e| {
        format!(
            "Failed to flush write-back caches for '{device_path}': {e}; data may not have reached the device"
        )
    })?;

    log(tx, "Write-back caches flushed");
    Ok(())
}

// ---------------------------------------------------------------------------
// Step 4 – Re-read partition table
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
#[allow(unsafe_code, reason = "BLKRRPART ioctl on the target device")]
fn reread_partition_table(
    target: &std::fs::File,
    _device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
) {
    use nix::ioctl_none;
    use std::os::unix::io::AsRawFd;

    if target
        .metadata()
        .is_ok_and(|metadata| metadata.file_type().is_file())
    {
        log(
            tx,
            "Partition table refresh skipped for regular-file target",
        );
        return;
    }

    ioctl_none!(blkrrpart, 0x12, 95);
    std::thread::sleep(Duration::from_millis(500));

    let result =
        with_effective_root(|| unsafe { blkrrpart(target.as_raw_fd()) }.map_err(|e| e.to_string()));
    match result {
        Ok(_) => log(tx, "Kernel partition table refreshed"),
        Err(e) => log(
            tx,
            format!("Warning — BLKRRPART ioctl failed (device may not be partitioned): {e}"),
        ),
    }
}

/// macOS probes the partition table itself once the last open handle on the
/// disk is closed; there is no call to ask for it while we still verify.
#[cfg(target_os = "macos")]
fn reread_partition_table(
    _target: &std::fs::File,
    _device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
) {
    log(
        tx,
        "Partition table is re-read by macOS when the disk is released",
    );
}

// Windows: IOCTL_DISK_UPDATE_PROPERTIES asks the partition manager to
// re-enumerate the partition table from the on-disk data.
#[cfg(target_os = "windows")]
fn reread_partition_table(
    target: &std::fs::File,
    _device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
) {
    // Brief pause so the OS flushes before we poke the partition manager.
    std::thread::sleep(Duration::from_millis(500));

    match windows::update_disk_properties(target) {
        Ok(()) => log(
            tx,
            "Partition table refreshed (IOCTL_DISK_UPDATE_PROPERTIES)",
        ),
        Err(e) => log(
            tx,
            format!("Warning — IOCTL_DISK_UPDATE_PROPERTIES failed: {e}"),
        ),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn reread_partition_table(
    _target: &std::fs::File,
    _device_path: &str,
    tx: &mpsc::Sender<FlashEvent>,
) {
    log(tx, "Partition table refresh not supported on this platform");
}

// ---------------------------------------------------------------------------
// Step 5 – Verify
// ---------------------------------------------------------------------------

/// Throw away the kernel's cached copy of the target so the read-back comes
/// from the medium. Best effort: a failure is logged, and the verification
/// still runs.
#[cfg(target_os = "linux")]
#[allow(unsafe_code, reason = "posix_fadvise and the BLKFLSBUF ioctl")]
fn drop_cached_pages(target: &Target, tx: &mpsc::Sender<FlashEvent>) {
    use nix::ioctl_none;
    use std::os::unix::io::AsRawFd;

    let fd = target.file.as_raw_fd();
    // Clean pages only — everything was synced in the step before.
    let advised = unsafe { libc::posix_fadvise(fd, 0, 0, libc::POSIX_FADV_DONTNEED) };

    let flushed = if target.is_device {
        ioctl_none!(blkflsbuf, 0x12, 97);
        with_effective_root(|| unsafe { blkflsbuf(fd) }.map_err(|e| e.to_string())).is_ok()
    } else {
        true
    };

    if advised != 0 && !flushed {
        log(
            tx,
            "Warning — could not drop cached pages; the read-back may be served from memory",
        );
    }
}

/// Raw devices on macOS and unbuffered physical drives on Windows are not
/// read through a cache that holds our writes.
#[cfg(not(target_os = "linux"))]
fn drop_cached_pages(_target: &Target, _tx: &mpsc::Sender<FlashEvent>) {}

/// Read `image_size` bytes back from the target and compare their SHA-256
/// with `image_hash` (computed from the image while it was written).
#[cfg(test)]
fn verify_target(
    target: &mut Target,
    image_hash: &str,
    device_path: &str,
    image_size: u64,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    verify_extents(
        target,
        image_hash,
        device_path,
        &[whole_image(image_size)],
        tx,
        cancel,
    )
}

/// The one extent of an image written from its first byte to its last.
fn whole_image(len: u64) -> Extent {
    Extent {
        offset: 0,
        len,
        sha256: None,
    }
}

/// Read the written stretches back from the target and compare their
/// SHA-256 with `image_hash` (computed from the image while it was written).
fn verify_extents(
    target: &mut Target,
    image_hash: &str,
    device_path: &str,
    extents: &[Extent],
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let total: u64 = extents.iter().map(|e| e.len).sum();
    log(
        tx,
        format!("Reading back {total} bytes from device for verification"),
    );
    let align = needs_sector_alignment(target);
    let room = target.capacity.unwrap_or(u64::MAX);
    let device_hash = sha256_of_extents(
        &mut target.file,
        device_path,
        extents,
        align.then_some(room),
        tx,
        cancel,
    )?;

    if image_hash != device_hash {
        return Err(format!(
            "Verification failed — data mismatch \
             (image={image_hash} device={device_hash})"
        ));
    }

    log(tx, format!("Verification passed ({image_hash})"));
    Ok(())
}

/// SHA-256 (lower-case hex) of the given stretches of `reader`, in order,
/// emitting [`FlashEvent::VerifyProgress`] at [`PROGRESS_INTERVAL`].
///
/// `sector_room` is `Some(capacity)` for a raw device that must be read in
/// whole sectors: a read that ends inside a sector is rounded up and only
/// the wanted bytes are hashed.
fn sha256_of_extents(
    reader: &mut (impl Read + Seek),
    path: &str,
    extents: &[Extent],
    sector_room: Option<u64>,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let total: u64 = extents.iter().map(|e| e.len).sum();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BLOCK_SIZE];
    let mut bytes_read: u64 = 0;

    let start = Instant::now();
    let mut last_report = Instant::now();

    for extent in extents {
        reader
            .seek(SeekFrom::Start(extent.offset))
            .map_err(|e| format!("Cannot seek {path}: {e}"))?;
        let mut done = 0u64;
        while done < extent.len {
            ensure_not_cancelled(cancel)?;

            let wanted = (extent.len - done).min(buf.len() as u64) as usize;
            let request = match sector_room {
                Some(capacity) => {
                    let room = capacity.saturating_sub(extent.offset + done);
                    sector_aligned_len(wanted, room).min(buf.len())
                }
                None => wanted,
            };
            let n = read_full(reader, &mut buf[..request])
                .map_err(|e| format!("Read error while hashing {path}: {e}"))?;
            if n < wanted {
                return Err(format!(
                    "Unexpected end of {path}: expected {total} bytes, read {}",
                    bytes_read + n as u64
                ));
            }
            hasher.update(&buf[..wanted]);
            done += wanted as u64;
            bytes_read += wanted as u64;

            if let Some(speed_mb_s) =
                should_report_progress(bytes_read, start, &mut last_report, bytes_read >= total)
            {
                send(
                    tx,
                    FlashEvent::VerifyProgress {
                        bytes_read,
                        total_bytes: total,
                        speed_mb_s,
                    },
                );
            }
        }
    }

    Ok(hex(&hasher.finalize()))
}

#[cfg(target_os = "windows")]
mod windows;

#[cfg(test)]
mod tests;
