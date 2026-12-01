//! The flash pipeline against a real block device — a loop device.
//!
//! Everything a regular-file target skips runs here: exclusive open of a
//! device node, the exact capacity from `BLKGETSIZE64`, unmounting a mounted
//! file system (through a mount point with a space in its name), the
//! partition-table re-read, dropping the page cache before the read-back.
//!
//! Needs root, `losetup`, `mkfs.vfat` and `mount`, so it is ignored by
//! default:
//!
//! ```sh
//! just test-loop     # sudo … cargo test -p flashkraft-core --test loop_device -- --ignored
//! ```
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, atomic::AtomicBool, mpsc};

use flashkraft_core::flash_helper::{FlashEvent, FlashStage, run_pipeline};

fn run(program: &str, args: &[&str]) -> String {
    let out = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {program}: {e}"));
    assert!(
        out.status.success(),
        "{program} {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A loop device over a temp file; detached (and unmounted) on drop.
struct LoopDevice {
    device: String,
    mount_point: Option<PathBuf>,
    _dir: tempfile::TempDir,
}

impl LoopDevice {
    fn new(size: u64) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let backing = dir.path().join("disk.bin");
        std::fs::File::create(&backing)
            .and_then(|f| f.set_len(size))
            .expect("backing file");
        let device = run(
            "losetup",
            &["--find", "--show", backing.to_str().expect("utf-8 path")],
        );
        Self {
            device,
            mount_point: None,
            _dir: dir,
        }
    }

    /// Put a FAT file system on the device and mount it at a directory whose
    /// name contains a space.
    fn format_and_mount(&mut self) {
        run("mkfs.vfat", &[&self.device]);
        let mount_point = self._dir.path().join("My Stick");
        std::fs::create_dir(&mount_point).expect("mount point");
        run(
            "mount",
            &[&self.device, mount_point.to_str().expect("utf-8 path")],
        );
        self.mount_point = Some(mount_point);
    }

    fn is_mounted(&self) -> bool {
        flashkraft_core::mounts::read()
            .iter()
            .any(|m| m.device == self.device)
    }
}

impl Drop for LoopDevice {
    fn drop(&mut self) {
        if let Some(mp) = &self.mount_point {
            let _ = Command::new("umount").arg(mp).output();
        }
        let _ = Command::new("losetup").args(["-d", &self.device]).output();
    }
}

fn flash(image: &Path, device: &str) -> Vec<FlashEvent> {
    let (tx, rx) = mpsc::channel();
    run_pipeline(
        image.to_str().expect("utf-8 path"),
        device,
        tx,
        Arc::new(AtomicBool::new(false)),
    );
    rx.into_iter().collect()
}

fn error_of(events: &[FlashEvent]) -> Option<&str> {
    events.iter().find_map(|e| match e {
        FlashEvent::Error(message) => Some(message.as_str()),
        _ => None,
    })
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

fn require_root() {
    assert!(
        flashkraft_core::flash_helper::started_by_root(),
        "this test needs root (see the header of this file)"
    );
}

#[test]
#[ignore = "needs root, losetup, mkfs.vfat and mount"]
fn a_mounted_device_is_unmounted_written_and_verified() {
    require_root();
    let mut disk = LoopDevice::new(64 * 1024 * 1024);
    disk.format_and_mount();
    assert!(disk.is_mounted());

    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("os.img");
    // Not a multiple of the block size, larger than one sync interval.
    let data = pattern(40 * 1024 * 1024 + 12_345);
    std::fs::write(&image, &data).unwrap();

    let events = flash(&image, &disk.device);

    assert_eq!(error_of(&events), None);
    assert!(matches!(events.last(), Some(FlashEvent::Done)));
    for stage in [
        FlashStage::Unmounting,
        FlashStage::Writing,
        FlashStage::Syncing,
        FlashStage::Rereading,
        FlashStage::Verifying,
    ] {
        assert!(
            events
                .iter()
                .any(|e| matches!(e, FlashEvent::Stage(s) if *s == stage)),
            "missing stage {stage:?}"
        );
    }
    assert!(!disk.is_mounted(), "the mounted partition was unmounted");
    disk.mount_point = None;

    // Read the device back ourselves: it holds the image, byte for byte.
    use std::io::Read;
    let mut written = vec![0u8; data.len()];
    std::fs::File::open(&disk.device)
        .and_then(|mut f| f.read_exact(&mut written))
        .expect("read the device back");
    assert!(written == data, "device content differs from the image");
}

#[test]
#[ignore = "needs root and losetup"]
fn an_image_larger_than_the_device_is_refused_before_writing() {
    require_root();
    let disk = LoopDevice::new(8 * 1024 * 1024);
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("big.img");
    std::fs::write(&image, pattern(9 * 1024 * 1024)).unwrap();

    let events = flash(&image, &disk.device);

    let error = error_of(&events).expect("must fail");
    assert!(error.contains("too large"), "{error}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, FlashEvent::Stage(FlashStage::Writing))),
        "nothing may be written"
    );
}

#[test]
#[ignore = "needs root and losetup"]
fn a_device_held_by_someone_else_is_reported_as_busy() {
    require_root();
    use std::os::unix::fs::OpenOptionsExt;
    let disk = LoopDevice::new(8 * 1024 * 1024);
    // Another program has the device open exclusively.
    let _holder = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_EXCL)
        .open(&disk.device)
        .expect("exclusive open");
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("os.img");
    std::fs::write(&image, pattern(1024 * 1024)).unwrap();

    let events = flash(&image, &disk.device);

    let error = error_of(&events).expect("must fail");
    assert!(error.contains("busy"), "{error}");
}

/// Clone: one drive copied onto another, device to device.
#[test]
#[ignore = "needs root and losetup"]
fn a_drive_is_cloned_onto_a_larger_one() {
    require_root();
    let source = LoopDevice::new(8 * 1024 * 1024);
    let target = LoopDevice::new(16 * 1024 * 1024);
    let data = pattern(8 * 1024 * 1024);
    std::fs::write(&source.device, &data).expect("fill the source drive");

    let events = flash(Path::new(&source.device), &target.device);

    assert_eq!(error_of(&events), None);
    assert!(matches!(events.last(), Some(FlashEvent::Done)));
    use std::io::Read;
    let mut copied = vec![0u8; data.len()];
    std::fs::File::open(&target.device)
        .and_then(|mut f| f.read_exact(&mut copied))
        .expect("read the target back");
    assert!(copied == data, "the target does not hold the source");
}

#[test]
#[ignore = "needs root and losetup"]
fn cloning_onto_a_smaller_drive_is_refused_before_writing() {
    require_root();
    let source = LoopDevice::new(16 * 1024 * 1024);
    let target = LoopDevice::new(8 * 1024 * 1024);
    let events = flash(Path::new(&source.device), &target.device);
    let error = error_of(&events).expect("must fail");
    assert!(error.contains("too large"), "{error}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, FlashEvent::Stage(FlashStage::Writing)))
    );
}

/// Backup: a drive read into a compressed image that unpacks to the drive.
#[test]
#[ignore = "needs root and losetup"]
fn a_drive_is_backed_up_and_the_image_unpacks_to_it() {
    require_root();
    let disk = LoopDevice::new(8 * 1024 * 1024);
    let data = pattern(8 * 1024 * 1024);
    std::fs::write(&disk.device, &data).expect("fill the drive");
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("backup.img.zst");

    let (tx, _rx) = mpsc::channel();
    let done =
        flashkraft_core::backup::backup(&disk.device, &dest, false, &AtomicBool::new(false), &tx)
            .expect("backup");
    assert!(matches!(
        done,
        flashkraft_core::backup::BackupUpdate::Done { bytes, .. } if bytes == data.len() as u64
    ));

    use std::io::Read;
    let mut unpacked = Vec::new();
    flashkraft_core::image_source::ImageSource::open(&dest)
        .expect("open the backup")
        .read_to_end(&mut unpacked)
        .expect("unpack the backup");
    assert!(unpacked == data);
}

/// Format: afterwards the kernel sees one FAT partition and can mount it.
#[test]
#[ignore = "needs root, losetup and mount"]
fn a_formatted_drive_is_mounted_by_the_kernel() {
    require_root();
    let mut disk = LoopDevice::new(64 * 1024 * 1024);
    let (tx, _rx) = mpsc::channel();
    let report = flashkraft_core::flash_helper::tools::format_drive(
        &disk.device,
        "kernel",
        &tx,
        &AtomicBool::new(false),
    )
    .expect("format");
    assert_eq!(report.label, "KERNEL");

    // Mount the partition by its offset (partition nodes of loop devices
    // need `losetup -P`; this works everywhere).
    let mount_point = disk._dir.path().join("mnt");
    std::fs::create_dir(&mount_point).expect("mount point");
    run(
        "mount",
        &[
            "-o",
            "loop,offset=1048576",
            &disk.device,
            mount_point.to_str().expect("utf-8 path"),
        ],
    );
    disk.mount_point = Some(mount_point.clone());
    std::fs::write(mount_point.join("hello.txt"), b"hi").expect("write a file");
    assert_eq!(
        std::fs::read(mount_point.join("hello.txt")).expect("read it back"),
        b"hi"
    );
}

/// Capacity check on a real block device: a genuine one passes.
#[test]
#[ignore = "needs root and losetup"]
fn a_genuine_block_device_passes_the_capacity_check() {
    require_root();
    let disk = LoopDevice::new(32 * 1024 * 1024);
    let (tx, _rx) = mpsc::channel();
    for full in [false, true] {
        let report = flashkraft_core::flash_helper::tools::check_capacity(
            &disk.device,
            full,
            &tx,
            &AtomicBool::new(false),
        )
        .expect("check");
        assert!(report.genuine(), "full={full}: {report:?}");
        assert_eq!(report.claimed_bytes, 32 * 1024 * 1024);
    }
}
