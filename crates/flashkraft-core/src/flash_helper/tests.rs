use super::*;
use crate::image_source::ImageSource;
use std::io::Write;
use std::sync::mpsc;

fn make_channel() -> (mpsc::Sender<FlashEvent>, mpsc::Receiver<FlashEvent>) {
    mpsc::channel()
}

fn drain(rx: &mpsc::Receiver<FlashEvent>) -> Vec<FlashEvent> {
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    events
}

fn has_stage(events: &[FlashEvent], stage: &FlashStage) -> bool {
    events
        .iter()
        .any(|e| matches!(e, FlashEvent::Stage(s) if s == stage))
}

fn find_error(events: &[FlashEvent]) -> Option<&str> {
    events.iter().find_map(|e| {
        if let FlashEvent::Error(msg) = e {
            Some(msg.as_str())
        } else {
            None
        }
    })
}

/// SHA-256 of the first `max_bytes` of a file, through the pipeline's reader.
fn sha256_first_n_bytes(path: &str, max_bytes: u64) -> Result<String, String> {
    let (tx, _rx) = mpsc::channel();
    let mut file = std::fs::File::open(path).map_err(|e| format!("Cannot open {path}: {e}"))?;
    sha256_of_extents(
        &mut file,
        path,
        &[whole_image(max_bytes)],
        None,
        &tx,
        &AtomicBool::new(false),
    )
}

/// Open the target as the pipeline does and write the image to it.
fn write_image(
    image_path: &str,
    device_path: &str,
    image_size: u64,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let mut source = ImageSource::open(Path::new(image_path))?;
    let mut target = prepare_target(device_path, Some(image_size))?;
    write_image_files(&mut source, &mut target, device_path, tx, cancel).map(|(hash, _)| hash)
}

/// Hash the image, then verify the target against it as the pipeline does.
fn verify(
    image_path: &str,
    device_path: &str,
    image_size: u64,
    tx: &mpsc::Sender<FlashEvent>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let hash = sha256_first_n_bytes(image_path, image_size)?;
    let mut target = prepare_target(device_path, Some(image_size))?;
    verify_target(&mut target, &hash, device_path, image_size, tx, cancel)
}

// ── set_real_uid ────────────────────────────────────────────────────────

#[test]
fn test_set_real_uid_stores_value() {
    #[cfg(unix)]
    set_real_uid(nix::unistd::getuid().as_raw());
    #[cfg(not(unix))]
    set_real_uid(1000);
}

// ── can_escalate_in_process ──────────────────────────────────────────────

#[test]
fn test_can_escalate_in_process_does_not_panic() {
    // Under a normal (non-root, non-setuid) test runner this should be
    // `false`; under CI running as root it may be `true`. Either way it
    // must never panic and must leave the effective UID unchanged.
    #[cfg(unix)]
    let before = nix::unistd::geteuid();
    let _ = can_escalate_in_process();
    #[cfg(unix)]
    assert_eq!(nix::unistd::geteuid(), before);
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_sda1() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_reject_img.bin");
    std::fs::write(&img, vec![0u8; 1024]).unwrap();

    let result = reject_partition_node("/dev/sda1");
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Refusing"));

    let _ = std::fs::remove_file(img);
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_nvme() {
    let result = reject_partition_node("/dev/nvme0n1p1");
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Refusing"));
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_accepts_whole_disk() {
    // /dev/sdb does not exist in CI — the function only checks the name
    // pattern, not whether the path exists.
    let result = reject_partition_node("/dev/sdb");
    assert!(result.is_ok(), "whole-disk node should not be rejected");
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_mmcblk0p1() {
    let result = reject_partition_node("/dev/mmcblk0p1");
    assert!(
        result.is_err(),
        "mmcblk0p1 should be rejected as a partition"
    );
    assert!(result.unwrap_err().contains("partition"));
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_mmcblk0_whole_disk() {
    let result = reject_partition_node("/dev/mmcblk0");
    assert!(result.is_ok(), "mmcblk0 should be accepted as whole disk");
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_nvme0n1p1() {
    let result = reject_partition_node("/dev/nvme0n1p1");
    assert!(
        result.is_err(),
        "nvme0n1p1 should be rejected as a partition"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn test_reject_partition_node_nvme0n1_whole_disk() {
    let result = reject_partition_node("/dev/nvme0n1");
    assert!(result.is_ok(), "nvme0n1 should be accepted as whole disk");
}

#[test]
fn test_sha256_full_file() {
    use sha2::{Digest, Sha256};

    let dir = std::env::temp_dir();
    let path = dir.join("fk_sha256_full.bin");
    let data: Vec<u8> = (0u8..=255u8).cycle().take(4096).collect();
    std::fs::write(&path, &data).unwrap();

    let result = sha256_first_n_bytes(path.to_str().unwrap(), data.len() as u64).unwrap();
    let expected: String = Sha256::digest(&data)
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    assert_eq!(result, expected);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_sha256_partial() {
    use sha2::{Digest, Sha256};

    let dir = std::env::temp_dir();
    let path = dir.join("fk_sha256_partial.bin");
    let data: Vec<u8> = (0u8..=255u8).cycle().take(8192).collect();
    std::fs::write(&path, &data).unwrap();

    let n = 4096u64;
    let result = sha256_first_n_bytes(path.to_str().unwrap(), n).unwrap();
    let expected: String = Sha256::digest(&data[..n as usize])
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    assert_eq!(result, expected);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_sha256_rejects_premature_eof() {
    let dir = std::env::temp_dir();
    let path = dir.join("fk_sha256_short.bin");
    std::fs::write(&path, b"short").unwrap();

    let result = sha256_first_n_bytes(path.to_str().unwrap(), 6);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Unexpected end"));

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_sha256_empty_read_is_hash_of_empty() {
    use sha2::{Digest, Sha256};

    let dir = std::env::temp_dir();
    let path = dir.join("fk_sha256_empty.bin");
    std::fs::write(&path, b"hello world extended data").unwrap();

    // max_bytes = 0 → nothing is read → hash of empty input
    let result = sha256_first_n_bytes(path.to_str().unwrap(), 0).unwrap();
    let expected: String = Sha256::digest(b"")
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    assert_eq!(result, expected);

    let _ = std::fs::remove_file(path);
}

// ── target capacity validation ───────────────────────────────────────────

#[test]
fn test_target_capacity_accepts_smaller_or_equal_image() {
    assert!(validate_target_capacity(9, 10).is_ok());
    assert!(validate_target_capacity(10, 10).is_ok());
}

#[test]
fn test_target_capacity_rejects_oversized_image() {
    let error = validate_target_capacity(11, 10).unwrap_err();
    assert!(error.contains("too large"));
    assert!(error.contains("11"));
    assert!(error.contains("10"));
}

#[test]
fn test_target_capacity_rejects_zero_capacity() {
    assert!(validate_target_capacity(1, 0).is_err());
}

// ── write_image (via temp files) ─────────────────────────────────────────

#[test]
fn test_write_image_to_temp_file() {
    let dir = std::env::temp_dir();
    let img_path = dir.join("fk_write_img.bin");
    let dev_path = dir.join("fk_write_dev.bin");

    let image_size: u64 = 2 * 1024 * 1024; // 2 MiB
    {
        let mut f = std::fs::File::create(&img_path).unwrap();
        let block: Vec<u8> = (0u8..=255u8).cycle().take(BLOCK_SIZE).collect();
        let mut rem = image_size;
        while rem > 0 {
            let n = rem.min(BLOCK_SIZE as u64) as usize;
            f.write_all(&block[..n]).unwrap();
            rem -= n as u64;
        }
    }
    std::fs::File::create(&dev_path).unwrap();

    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));

    let result = write_image(
        img_path.to_str().unwrap(),
        dev_path.to_str().unwrap(),
        image_size,
        &tx,
        &cancel,
    );

    assert!(result.is_ok(), "write_image failed: {result:?}");

    let written = std::fs::read(&dev_path).unwrap();
    let original = std::fs::read(&img_path).unwrap();
    assert_eq!(written, original, "written data must match image exactly");

    let events = drain(&rx);
    let has_progress = events
        .iter()
        .any(|e| matches!(e, FlashEvent::Progress { .. }));
    assert!(has_progress, "must emit at least one Progress event");

    let _ = std::fs::remove_file(img_path);
    let _ = std::fs::remove_file(dev_path);
}

/// Write through a source that was opened before `change` touched the file.
fn write_after(change: impl FnOnce(&std::path::Path)) -> (Result<(String, u64), String>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join("img.bin"), dir.path().join("dev.bin"));
    std::fs::write(&img, b"expected").unwrap();
    std::fs::File::create(&dev).unwrap();
    let mut source = ImageSource::open(&img).unwrap();
    change(&img);
    let mut target = prepare_target(dev.to_str().unwrap(), source.len()).unwrap();
    let (tx, _rx) = make_channel();
    let result = write_image_files(
        &mut source,
        &mut target,
        "dev",
        &tx,
        &AtomicBool::new(false),
    );
    // The target is held exclusively (on Windows nobody else may even read
    // it): let go before looking at what was written.
    drop(target);
    (result, std::fs::read(&dev).unwrap())
}

/// An image that grows while it is flashed is written as it was when the
/// flash started.
#[test]
fn test_write_image_stops_at_snapshotted_size() {
    let (result, written) = write_after(|img| {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(img).unwrap();
        f.write_all(b"-extra-data").unwrap();
    });
    assert_eq!(result.map(|(_, len)| len), Ok(8));
    assert_eq!(written, b"expected");
}

#[test]
fn test_write_image_rejects_premature_eof() {
    let (result, _) = write_after(|img| std::fs::write(img, b"short").unwrap());
    assert!(result.unwrap_err().contains("ended early"));
}

#[test]
fn test_write_image_cancelled_mid_write() {
    let dir = std::env::temp_dir();
    let img_path = dir.join("fk_cancel_img.bin");
    let dev_path = dir.join("fk_cancel_dev.bin");

    // Large enough that we definitely hit the cancel check.
    let image_size: u64 = 8 * 1024 * 1024; // 8 MiB
    {
        let mut f = std::fs::File::create(&img_path).unwrap();
        let block = vec![0xAAu8; BLOCK_SIZE];
        let mut rem = image_size;
        while rem > 0 {
            let n = rem.min(BLOCK_SIZE as u64) as usize;
            f.write_all(&block[..n]).unwrap();
            rem -= n as u64;
        }
    }
    std::fs::File::create(&dev_path).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(true)); // pre-cancelled

    let result = write_image(
        img_path.to_str().unwrap(),
        dev_path.to_str().unwrap(),
        image_size,
        &tx,
        &cancel,
    );

    assert!(result.is_err());
    assert!(
        result.unwrap_err().contains("cancelled"),
        "error should mention cancellation"
    );

    let _ = std::fs::remove_file(img_path);
    let _ = std::fs::remove_file(dev_path);
}

#[test]
fn test_write_image_missing_image_returns_error() {
    let dir = std::env::temp_dir();
    let dev_path = dir.join("fk_noimg_dev.bin");
    std::fs::File::create(&dev_path).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));

    let result = write_image(
        "/nonexistent/image.img",
        dev_path.to_str().unwrap(),
        1024,
        &tx,
        &cancel,
    );

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Cannot open image"));

    let _ = std::fs::remove_file(dev_path);
}

// ── verify ───────────────────────────────────────────────────────────────

#[test]
fn test_verify_matching_files() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_verify_img.bin");
    let dev = dir.join("fk_verify_dev.bin");
    let data = vec![0xBBu8; 64 * 1024];
    std::fs::write(&img, &data).unwrap();
    std::fs::write(&dev, &data).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = AtomicBool::new(false);
    let result = verify(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        data.len() as u64,
        &tx,
        &cancel,
    );
    assert!(result.is_ok());

    let _ = std::fs::remove_file(img);
    let _ = std::fs::remove_file(dev);
}

#[test]
fn test_verify_mismatch_returns_error() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_mismatch_img.bin");
    let dev = dir.join("fk_mismatch_dev.bin");
    std::fs::write(&img, vec![0x00u8; 64 * 1024]).unwrap();
    std::fs::write(&dev, vec![0xFFu8; 64 * 1024]).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = AtomicBool::new(false);
    let result = verify(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        64 * 1024,
        &tx,
        &cancel,
    );
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Verification failed"));

    let _ = std::fs::remove_file(img);
    let _ = std::fs::remove_file(dev);
}

#[test]
fn test_verify_only_checks_image_size_bytes() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_trunc_img.bin");
    let dev = dir.join("fk_trunc_dev.bin");
    let image_data = vec![0xCCu8; 32 * 1024];
    let mut device_data = image_data.clone();
    device_data.extend_from_slice(&[0xDDu8; 32 * 1024]);
    std::fs::write(&img, &image_data).unwrap();
    std::fs::write(&dev, &device_data).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = AtomicBool::new(false);
    let result = verify(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        image_data.len() as u64,
        &tx,
        &cancel,
    );
    assert!(
        result.is_ok(),
        "should pass when first N bytes match: {result:?}"
    );

    let _ = std::fs::remove_file(img);
    let _ = std::fs::remove_file(dev);
}

// ── flash_pipeline validation ────────────────────────────────────────────

#[test]
fn test_pipeline_rejects_missing_image() {
    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline("/nonexistent/image.iso", "/dev/null", tx, cancel);
    let events = drain(&rx);
    let err = find_error(&events);
    assert!(err.is_some(), "must emit an Error event");
    assert!(err.unwrap().contains("Image file not found"), "err={err:?}");
}

#[test]
fn test_pipeline_rejects_empty_image() {
    let dir = std::env::temp_dir();
    let empty = dir.join("fk_empty.img");
    std::fs::write(&empty, b"").unwrap();
    // Portable stand-in for a device node: `/dev/null` does not exist on
    // Windows, which would trip the "device not found" check first.
    let device = dir.join("fk_empty_target.bin");
    std::fs::write(&device, b"").unwrap();

    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline(
        empty.to_str().unwrap(),
        device.to_str().unwrap(),
        tx,
        cancel,
    );

    let events = drain(&rx);
    let err = find_error(&events);
    assert!(err.is_some());
    assert!(err.unwrap().contains("empty"), "err={err:?}");

    let _ = std::fs::remove_file(empty);
    let _ = std::fs::remove_file(device);
}

#[test]
fn test_pipeline_rejects_missing_device() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_nodev_img.bin");
    std::fs::write(&img, vec![0u8; 1024]).unwrap();

    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline(img.to_str().unwrap(), "/nonexistent/device", tx, cancel);

    let events = drain(&rx);
    let err = find_error(&events);
    assert!(err.is_some());
    assert!(
        err.unwrap().contains("Target device not found"),
        "err={err:?}"
    );

    let _ = std::fs::remove_file(img);
}

/// End-to-end pipeline test using only temp files (no real hardware).
#[test]
fn test_pipeline_end_to_end_temp_files() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_e2e_img.bin");
    let dev = dir.join("fk_e2e_dev.bin");

    let image_data: Vec<u8> = (0u8..=255u8).cycle().take(1024 * 1024).collect();
    std::fs::write(&img, &image_data).unwrap();
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline(img.to_str().unwrap(), dev.to_str().unwrap(), tx, cancel);

    let events = drain(&rx);

    // Must have seen at least one Progress event.
    let has_progress = events
        .iter()
        .any(|e| matches!(e, FlashEvent::Progress { .. }));
    assert!(has_progress, "must emit Progress events");

    // Must have passed through the core pipeline stages.
    assert!(
        has_stage(&events, &FlashStage::Unmounting),
        "must emit Unmounting stage"
    );
    assert!(
        has_stage(&events, &FlashStage::Writing),
        "must emit Writing stage"
    );
    assert!(
        has_stage(&events, &FlashStage::Syncing),
        "must emit Syncing stage"
    );

    // On temp files the pipeline either completes (Done) or fails after
    // the write/verify stage (e.g. BLKRRPART on a regular file).
    let has_done = events.iter().any(|e| matches!(e, FlashEvent::Done));
    let has_error = events.iter().any(|e| matches!(e, FlashEvent::Error(_)));
    assert!(
        has_done || has_error,
        "pipeline must end with Done or Error"
    );

    if has_done {
        let written = std::fs::read(&dev).unwrap();
        assert_eq!(written, image_data, "written data must match image");
    } else if let Some(err_msg) = find_error(&events) {
        // Error must NOT be from write or verify.
        assert!(
            !err_msg.contains("Cannot open")
                && !err_msg.contains("Verification failed")
                && !err_msg.contains("Write error"),
            "unexpected error: {err_msg}"
        );
    }

    let _ = std::fs::remove_file(img);
    let _ = std::fs::remove_file(dev);
}

// ── FlashStage Display ───────────────────────────────────────────────────

#[test]
fn test_flash_stage_display() {
    assert!(FlashStage::Writing.to_string().contains("Writing"));
    assert!(FlashStage::Syncing.to_string().contains("Flushing"));
    assert!(FlashStage::Done.to_string().contains("complete"));
    assert!(
        FlashStage::Failed("oops".into())
            .to_string()
            .contains("oops")
    );
}

// ── FlashStage equality ──────────────────────────────────────────────────

#[test]
fn test_flash_stage_eq() {
    assert_eq!(FlashStage::Writing, FlashStage::Writing);
    assert_ne!(FlashStage::Writing, FlashStage::Syncing);
    assert_eq!(
        FlashStage::Failed("x".into()),
        FlashStage::Failed("x".into())
    );
    assert_ne!(
        FlashStage::Failed("x".into()),
        FlashStage::Failed("y".into())
    );
}

// ── FlashEvent Clone ─────────────────────────────────────────────────────

#[test]
fn test_flash_event_clone() {
    let events = vec![
        FlashEvent::Stage(FlashStage::Writing),
        FlashEvent::Progress {
            bytes_written: 1024,
            total_bytes: 4096,
            speed_mb_s: 12.5,
        },
        FlashEvent::Log("hello".into()),
        FlashEvent::Done,
        FlashEvent::Error("boom".into()),
    ];
    for e in &events {
        let _ = e.clone(); // must not panic
    }
}

macro_rules! pipeline_test_events {
    ($img_name:literal, $dev_name:literal, $data:expr_2021) => {{
        let dir = std::env::temp_dir();
        let img = dir.join($img_name);
        let dev = dir.join($dev_name);
        std::fs::write(&img, $data).unwrap();
        std::fs::File::create(&dev).unwrap();
        let (tx, rx) = make_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        run_pipeline(img.to_str().unwrap(), dev.to_str().unwrap(), tx, cancel);
        let events = drain(&rx);
        let _ = std::fs::remove_file(&img);
        let _ = std::fs::remove_file(&dev);
        events
    }};
}

/// Generate a test asserting the pipeline emits a specific stage.
macro_rules! assert_pipeline_emits_stage {
    ($name:ident, $img:literal, $dev:literal, $stage:expr_2021) => {
        #[test]
        fn $name() {
            let data: Vec<u8> = (0u8..=255).cycle().take(256 * 1024).collect();
            let events = pipeline_test_events!($img, $dev, &data);
            assert!(
                has_stage(&events, &$stage),
                "{} stage must be emitted on every platform",
                stringify!($stage)
            );
        }
    };
}

assert_pipeline_emits_stage!(
    test_pipeline_emits_syncing_stage,
    "fk_sync_stage_img.bin",
    "fk_sync_stage_dev.bin",
    FlashStage::Syncing
);

assert_pipeline_emits_stage!(
    test_pipeline_emits_rereading_stage,
    "fk_reread_stage_img.bin",
    "fk_reread_stage_dev.bin",
    FlashStage::Rereading
);

assert_pipeline_emits_stage!(
    test_pipeline_emits_verifying_stage,
    "fk_verify_stage_img.bin",
    "fk_verify_stage_dev.bin",
    FlashStage::Verifying
);

// ── open_device_for_writing error messages ───────────────────────────────

/// Opening a path that does not exist must produce an error that mentions
/// the device path — verified on all platforms.
#[test]
fn test_open_device_for_writing_nonexistent_mentions_path() {
    let bad = if cfg!(target_os = "windows") {
        r"\\.\PhysicalDrive999".to_string()
    } else {
        "/nonexistent/fk_bad_device".to_string()
    };

    // open_device_for_writing is private; exercise it via write_image.
    let dir = std::env::temp_dir();
    let img = dir.join("fk_open_err_img.bin");
    std::fs::write(&img, vec![1u8; 512]).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let result = write_image(img.to_str().unwrap(), &bad, 512, &tx, &cancel);

    assert!(result.is_err(), "must fail for nonexistent device");
    // The error string should mention the device path.
    assert!(
        result.as_ref().unwrap_err().contains("PhysicalDrive999")
            || result.as_ref().unwrap_err().contains("fk_bad_device")
            || result.as_ref().unwrap_err().contains("Cannot open"),
        "error should reference the bad path: {:?}",
        result
    );

    let _ = std::fs::remove_file(&img);
}

// ── sync_device emits a log message ─────────────────────────────────────

/// sync_device must emit at least one FlashEvent::Log containing the
/// word "flushed" or "flush" on every platform.
#[test]
fn test_sync_device_emits_log() {
    let dir = std::env::temp_dir();
    let dev = dir.join("fk_sync_log_dev.bin");
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dev)
        .unwrap();
    sync_device(&file, dev.to_str().unwrap(), &tx).unwrap();

    let events = drain(&rx);
    let has_flush_log = events.iter().any(|e| {
        if let FlashEvent::Log(msg) = e {
            let lower = msg.to_lowercase();
            lower.contains("flush") || lower.contains("cache")
        } else {
            false
        }
    });
    assert!(
        has_flush_log,
        "sync_device must emit a flush/cache log event"
    );

    let _ = std::fs::remove_file(&dev);
}

// ── reread_partition_table emits a log message ───────────────────────────

/// reread_partition_table must emit at least one FlashEvent::Log on every
/// platform — either a success message or a warning.
#[test]
fn test_reread_partition_table_emits_log() {
    let dir = std::env::temp_dir();
    let dev = dir.join("fk_reread_log_dev.bin");
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dev)
        .unwrap();
    reread_partition_table(&file, dev.to_str().unwrap(), &tx);

    let events = drain(&rx);
    let has_log = events.iter().any(|e| matches!(e, FlashEvent::Log(_)));
    assert!(
        has_log,
        "reread_partition_table must emit at least one Log event"
    );

    let _ = std::fs::remove_file(&dev);
}

// ── unmount_device emits a log message ───────────────────────────────────

/// unmount_device on a temp-file path (which is never mounted) must emit
/// the "no mounted partitions" log without panicking on any platform.
#[test]
fn test_unmount_device_no_partitions_emits_log() {
    let dir = std::env::temp_dir();
    let dev = dir.join("fk_unmount_log_dev.bin");
    std::fs::File::create(&dev).unwrap();

    let path_str = dev.to_str().unwrap();
    let (tx, rx) = make_channel();
    unmount_device(path_str, &tx);

    let events = drain(&rx);
    // Must emit at least one Log event (either "no partitions" or a warning).
    let has_log = events.iter().any(|e| matches!(e, FlashEvent::Log(_)));
    assert!(has_log, "unmount_device must emit at least one Log event");

    let _ = std::fs::remove_file(&dev);
}

// ── Pipeline all-stages ordering ─────────────────────────────────────────

/// The pipeline must emit stages in the documented order:
/// Unmounting → Writing → Syncing → Rereading → Verifying.
#[test]
fn test_pipeline_stage_ordering() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_order_img.bin");
    let dev = dir.join("fk_order_dev.bin");

    let data: Vec<u8> = (0u8..=255).cycle().take(256 * 1024).collect();
    std::fs::write(&img, &data).unwrap();
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline(img.to_str().unwrap(), dev.to_str().unwrap(), tx, cancel);

    let events = drain(&rx);

    // Collect all Stage events in order.
    let stages: Vec<&FlashStage> = events
        .iter()
        .filter_map(|e| {
            if let FlashEvent::Stage(s) = e {
                Some(s)
            } else {
                None
            }
        })
        .collect();

    // Verify the mandatory stages appear and in correct relative order.
    let pos = |target: &FlashStage| {
        stages
            .iter()
            .position(|s| *s == target)
            .unwrap_or(usize::MAX)
    };

    let unmounting = pos(&FlashStage::Unmounting);
    let writing = pos(&FlashStage::Writing);
    let syncing = pos(&FlashStage::Syncing);
    let rereading = pos(&FlashStage::Rereading);
    let verifying = pos(&FlashStage::Verifying);

    assert!(unmounting < writing, "Unmounting must precede Writing");
    assert!(writing < syncing, "Writing must precede Syncing");
    assert!(syncing < rereading, "Syncing must precede Rereading");
    assert!(rereading < verifying, "Rereading must precede Verifying");

    let _ = std::fs::remove_file(&img);
    let _ = std::fs::remove_file(&dev);
}

// ── Linux-specific tests ─────────────────────────────────────────────────

// ── macOS-specific tests ─────────────────────────────────────────────────

/// On macOS, reread_partition_table calls diskutil — must emit a log even
/// if the path is a temp file (diskutil will fail gracefully).
#[test]
#[cfg(target_os = "macos")]
fn test_reread_partition_table_macos_emits_log() {
    let dir = std::env::temp_dir();
    let dev = dir.join("fk_macos_reread_dev.bin");
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dev)
        .unwrap();
    reread_partition_table(&file, dev.to_str().unwrap(), &tx);

    let events = drain(&rx);
    let has_log = events.iter().any(|e| matches!(e, FlashEvent::Log(_)));
    assert!(has_log, "reread_partition_table must emit a log on macOS");

    let _ = std::fs::remove_file(&dev);
}

// ── Windows-specific pipeline tests ─────────────────────────────────────

/// On Windows, open_device_for_writing on a nonexistent physical drive
/// must return an Err containing a meaningful message.
#[test]
#[cfg(target_os = "windows")]
fn test_open_device_for_writing_windows_access_denied_message() {
    let dir = std::env::temp_dir();
    let img = dir.join("fk_win_open_img.bin");
    std::fs::write(&img, vec![1u8; 512]).unwrap();

    let (tx, _rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let result = write_image(
        img.to_str().unwrap(),
        r"\\.\PhysicalDrive999",
        512,
        &tx,
        &cancel,
    );

    assert!(result.is_err());
    let msg = result.unwrap_err();
    // Must mention either the path, or give a clear error.
    assert!(
        msg.contains("PhysicalDrive999")
            || msg.contains("Access denied")
            || msg.contains("Cannot open"),
        "error must be descriptive: {msg}"
    );

    let _ = std::fs::remove_file(&img);
}

/// Generate a platform-gated test verifying Unmounting precedes Writing.
macro_rules! pipeline_stage_order_test {
    ($name:ident, $os:meta) => {
        #[$os]
        #[test]
        fn $name() {
            let dir = match tempfile::tempdir() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("skipping {}: cannot create tempdir: {e}", stringify!($name));
                    return;
                }
            };
            let img = dir.path().join("img.bin");
            let dev = dir.path().join("dev.bin");

            let data: Vec<u8> = (0u8..=255).cycle().take(256 * 1024).collect();
            if let Err(e) = std::fs::write(&img, &data) {
                eprintln!(
                    "skipping {}: cannot write test image: {e}",
                    stringify!($name)
                );
                return;
            }
            if let Err(e) = std::fs::File::create(&dev) {
                eprintln!(
                    "skipping {}: cannot create test device: {e}",
                    stringify!($name)
                );
                return;
            }

            let (tx, rx) = make_channel();
            let cancel = Arc::new(AtomicBool::new(false));
            run_pipeline(img.to_str().unwrap(), dev.to_str().unwrap(), tx, cancel);

            let events = drain(&rx);

            if let Some(msg) = find_error(&events) {
                assert!(
                    !msg.contains("already in use"),
                    "must not emit a false-positive busy error: {msg}"
                );
            }

            let stages: Vec<&FlashStage> = events
                .iter()
                .filter_map(|e| {
                    if let FlashEvent::Stage(s) = e {
                        Some(s)
                    } else {
                        None
                    }
                })
                .collect();

            let pos_unmounting = stages.iter().position(|s| **s == FlashStage::Unmounting);
            let pos_writing = stages.iter().position(|s| **s == FlashStage::Writing);

            assert!(
                pos_unmounting.is_some(),
                "pipeline must emit Unmounting stage"
            );
            assert!(pos_writing.is_some(), "pipeline must emit Writing stage");
            assert!(
                pos_unmounting.unwrap() < pos_writing.unwrap(),
                "Unmounting must precede Writing"
            );
        }
    };
}

pipeline_stage_order_test!(
    pipeline_unmounting_precedes_busy_check_in_stage_stream,
    cfg(target_os = "linux")
);
pipeline_stage_order_test!(
    pipeline_unmounting_precedes_writing_macos,
    cfg(target_os = "macos")
);
pipeline_stage_order_test!(
    pipeline_unmounting_precedes_writing_windows,
    cfg(target_os = "windows")
);

/// Verify that `open_device_for_writing` on Windows produces a descriptive
/// message for `ERROR_SHARING_VIOLATION` (win32 error 32) — the Windows
/// equivalent of EBUSY.
#[test]
#[cfg(target_os = "windows")]
fn open_device_for_writing_sharing_violation_message() {
    // We cannot easily synthesise error 32 without a real locked device,
    // but we can confirm the non-existent-path error is descriptive and
    // does NOT accidentally claim "already in use".
    let dir = tempfile::tempdir().expect("tempdir");
    let img = dir.path().join("img.bin");
    let nonexistent_dev = dir.path().join("no_such_device");

    let data: Vec<u8> = vec![0u8; 512];
    std::fs::write(&img, &data).unwrap();

    let (tx, rx) = make_channel();
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline(
        img.to_str().unwrap(),
        nonexistent_dev.to_str().unwrap(),
        tx,
        cancel,
    );

    let events = drain(&rx);
    // The pipeline must fail (device not found or cannot open).
    let has_error = events.iter().any(|e| matches!(e, FlashEvent::Error(_)));
    assert!(has_error, "pipeline must fail for a non-existent device");

    if let Some(msg) = find_error(&events) {
        assert!(
            !msg.contains("already in use"),
            "non-existent device must not emit a spurious 'already in use' message: {msg}"
        );
    }
}

// ── compute_speed_mb_s tests ─────────────────────────────────────────────

#[test]
fn test_compute_speed_mb_s_normal() {
    use std::time::Duration;
    let speed = compute_speed_mb_s(10 * 1024 * 1024, Duration::from_secs(1));
    assert!(
        (speed - 10.0).abs() < 0.1,
        "10 MiB in 1s ≈ 10 MB/s, got {speed}"
    );
}

#[test]
fn test_compute_speed_mb_s_zero_elapsed() {
    use std::time::Duration;
    let speed = compute_speed_mb_s(1024 * 1024, Duration::from_secs(0));
    assert_eq!(speed, 0.0);
}

#[test]
fn test_compute_speed_mb_s_tiny_elapsed() {
    use std::time::Duration;
    // Less than 1ms → should return 0.0 to avoid division explosion
    let speed = compute_speed_mb_s(1024 * 1024, Duration::from_micros(500));
    assert_eq!(speed, 0.0);
}

#[test]
fn test_compute_speed_mb_s_zero_bytes() {
    use std::time::Duration;
    let speed = compute_speed_mb_s(0, Duration::from_secs(5));
    assert_eq!(speed, 0.0);
}

#[test]
fn test_compute_speed_mb_s_large_transfer() {
    use std::time::Duration;
    // 1 GiB in 10 seconds = ~102.4 MB/s
    let speed = compute_speed_mb_s(1024 * 1024 * 1024, Duration::from_secs(10));
    assert!((speed - 102.4).abs() < 1.0, "got {speed}");
}

// ── FlashUpdate::from(FlashEvent) tests ──────────────────────────────────

#[test]
fn test_flash_update_from_progress_normal() {
    let event = FlashEvent::Progress {
        bytes_written: 500,
        total_bytes: 1000,
        speed_mb_s: 10.0,
    };
    let update: FlashUpdate = event.into();
    match update {
        FlashUpdate::Progress {
            progress,
            bytes_written,
            speed_mb_s,
        } => {
            assert!((progress - 0.5).abs() < 0.01);
            assert_eq!(bytes_written, 500);
            assert_eq!(speed_mb_s, 10.0);
        }
        _ => panic!("expected Progress variant"),
    }
}

#[test]
fn test_flash_update_from_progress_zero_total() {
    let event = FlashEvent::Progress {
        bytes_written: 100,
        total_bytes: 0,
        speed_mb_s: 5.0,
    };
    let update: FlashUpdate = event.into();
    match update {
        FlashUpdate::Progress { progress, .. } => {
            assert_eq!(progress, 0.0, "zero total_bytes should give 0.0 progress");
        }
        _ => panic!("expected Progress variant"),
    }
}

#[test]
fn test_flash_update_from_progress_exceeds_total() {
    let event = FlashEvent::Progress {
        bytes_written: 2000,
        total_bytes: 1000,
        speed_mb_s: 50.0,
    };
    let update: FlashUpdate = event.into();
    match update {
        FlashUpdate::Progress { progress, .. } => {
            assert_eq!(progress, 1.0, "progress should clamp to 1.0");
        }
        _ => panic!("expected Progress variant"),
    }
}

#[test]
fn test_flash_update_from_log() {
    let event = FlashEvent::Log("some log message".to_string());
    let update: FlashUpdate = event.into();
    match update {
        FlashUpdate::Message(msg) => {
            assert_eq!(msg, "some log message");
        }
        _ => panic!("expected Message variant"),
    }
}

#[test]
fn test_flash_update_from_done() {
    let event = FlashEvent::Done;
    let update: FlashUpdate = event.into();
    assert!(matches!(update, FlashUpdate::Completed));
}

#[test]
fn test_flash_update_from_error() {
    let event = FlashEvent::Error("write failed".to_string());
    let update: FlashUpdate = event.into();
    match update {
        FlashUpdate::Failed(msg) => assert_eq!(msg, "write failed"),
        _ => panic!("expected Failed variant"),
    }
}

// ── FlashUpdate conversions ──────────────────────────────────────────────

#[test]
fn flash_update_keeps_the_stage_typed() {
    for stage in [
        FlashStage::Unmounting,
        FlashStage::Writing,
        FlashStage::Syncing,
        FlashStage::Rereading,
        FlashStage::Verifying,
    ] {
        assert_eq!(
            FlashUpdate::from(FlashEvent::Stage(stage.clone())),
            FlashUpdate::Stage(stage)
        );
    }
}

#[test]
fn flash_update_verify_progress_is_a_plain_fraction() {
    let at = |bytes_read, total_bytes| match FlashUpdate::from(FlashEvent::VerifyProgress {
        bytes_read,
        total_bytes,
        speed_mb_s: 1.0,
    }) {
        FlashUpdate::VerifyProgress { overall, .. } => overall,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(at(0, 100), 0.0);
    assert_eq!(at(50, 100), 0.5);
    assert_eq!(at(100, 100), 1.0);
    assert_eq!(at(300, 100), 1.0, "clamped");
    assert_eq!(at(5, 0), 0.0, "no division by zero");
}

#[test]
fn flash_stage_round_trips_through_json() {
    for stage in [FlashStage::Writing, FlashStage::Failed("x".into())] {
        let json = serde_json::to_string(&stage).unwrap();
        assert_eq!(serde_json::from_str::<FlashStage>(&json).unwrap(), stage);
    }
}

// ── overall_progress ─────────────────────────────────────────────────────

#[test]
fn overall_progress_splits_write_and_verify() {
    assert_eq!(overall_progress(0.0, 0.0), 0.0);
    assert_eq!(overall_progress(1.0, 0.0), WRITE_SHARE);
    assert_eq!(overall_progress(1.0, 1.0), 1.0);
    assert_eq!(overall_progress(0.5, 0.0), WRITE_SHARE / 2.0);
    // out-of-range input never leaves 0..=1
    assert_eq!(overall_progress(7.0, 9.0), 1.0);
    assert_eq!(overall_progress(-1.0, -1.0), 0.0);
    // never goes backwards as either part advances
    let mut last = 0.0;
    for i in 0..=20 {
        let (w, v) = (
            (i as f32 / 10.0).min(1.0),
            ((i as f32 - 10.0) / 10.0).max(0.0),
        );
        let p = overall_progress(w, v);
        assert!(p >= last);
        last = p;
    }
}

// ── sector alignment ─────────────────────────────────────────────────────

#[test]
fn sector_aligned_len_rounds_up_within_the_room() {
    assert_eq!(sector_aligned_len(4096, u64::MAX), 4096);
    assert_eq!(sector_aligned_len(1, u64::MAX), 4096);
    assert_eq!(sector_aligned_len(4097, u64::MAX), 8192);
    assert_eq!(sector_aligned_len(0, u64::MAX), 0);
    // 4096 does not fit before the end of the device, 512 does
    assert_eq!(sector_aligned_len(700, 1024), 1024);
    assert_eq!(sector_aligned_len(100, 512), 512);
    // nothing fits: the length is left alone and the OS reports the error
    assert_eq!(sector_aligned_len(100, 99), 100);
}

#[test]
fn regular_files_are_never_padded() {
    let dir = tempfile::tempdir().unwrap();
    let dev = dir.path().join("dev.bin");
    std::fs::File::create(&dev).unwrap();
    let target = prepare_target(dev.to_str().unwrap(), Some(10)).unwrap();
    assert!(!target.is_device);
    assert_eq!(target.capacity, None);
    assert!(!needs_sector_alignment(&target));
}

#[test]
fn read_full_fills_across_short_reads() {
    /// Hands out one byte per call.
    struct Trickle(Vec<u8>, usize);
    impl Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.1 >= self.0.len() || buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.0[self.1];
            self.1 += 1;
            Ok(1)
        }
    }
    let mut buf = [0u8; 8];
    assert_eq!(read_full(&mut Trickle(vec![7; 8], 0), &mut buf).unwrap(), 8);
    assert_eq!(buf, [7; 8]);
    assert_eq!(read_full(&mut Trickle(vec![7; 3], 0), &mut buf).unwrap(), 3);
}

// ── image hash comes from the write ──────────────────────────────────────

#[test]
fn write_returns_the_hash_of_the_image_and_syncs_on_the_way() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join("img.bin"), dir.path().join("dev.bin"));
    // Larger than SYNC_INTERVAL and not a multiple of the block size.
    let size = SYNC_INTERVAL as usize + BLOCK_SIZE + 12_345;
    let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(&img, &data).unwrap();
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    let hash = write_image(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        size as u64,
        &tx,
        &AtomicBool::new(false),
    )
    .unwrap();

    assert_eq!(hash, hex(&Sha256::digest(&data)));
    assert_eq!(std::fs::read(&dev).unwrap(), data, "written byte for byte");
    let last = drain(&rx)
        .into_iter()
        .filter_map(|e| match e {
            FlashEvent::Progress {
                bytes_written,
                total_bytes,
                ..
            } => Some((bytes_written, total_bytes)),
            _ => None,
        })
        .next_back();
    assert_eq!(last, Some((size as u64, size as u64)), "ends at 100 %");
}

/// (Unix: there a file that is open can be renamed away. On Windows the
/// exclusive open itself keeps the path from being replaced.)
#[cfg(unix)]
#[test]
fn verify_uses_the_retained_handle_after_the_path_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let image_path = dir.path().join("image.bin");
    let target_path = dir.path().join("target.bin");
    let data = vec![0xA5u8; 4096];
    std::fs::write(&image_path, &data).unwrap();
    std::fs::write(&target_path, &data).unwrap();

    let path = target_path.to_str().unwrap();
    let mut target = prepare_target(path, Some(data.len() as u64)).unwrap();
    std::fs::rename(&target_path, dir.path().join("moved.bin")).unwrap();
    std::fs::write(&target_path, vec![0xFFu8; data.len()]).unwrap();

    let (tx, _rx) = make_channel();
    let hash = sha256_first_n_bytes(image_path.to_str().unwrap(), data.len() as u64).unwrap();
    let result = verify_target(
        &mut target,
        &hash,
        path,
        data.len() as u64,
        &tx,
        &AtomicBool::new(false),
    );
    assert!(result.is_ok(), "verification must use the retained handle");
}

#[test]
fn verify_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let dev = dir.path().join("dev.bin");
    std::fs::write(&dev, vec![1u8; 4096]).unwrap();
    let mut target = prepare_target(dev.to_str().unwrap(), Some(4096)).unwrap();
    let (tx, _rx) = make_channel();
    let err = verify_target(&mut target, "00", "dev", 4096, &tx, &AtomicBool::new(true));
    assert!(err.unwrap_err().contains("cancelled"));
}

// ── packed images are refused ────────────────────────────────────────────

/// Run the pipeline on plain files; returns its events and the target.
fn flash_files(
    image_name: &str,
    image: &[u8],
    sidecar: Option<(&str, &str)>,
) -> (Vec<FlashEvent>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join(image_name), dir.path().join("dev.bin"));
    std::fs::write(&img, image).unwrap();
    std::fs::write(&dev, b"untouched").unwrap();
    if let Some((name, text)) = sidecar {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let (tx, rx) = make_channel();
    run_pipeline(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        tx,
        Arc::new(AtomicBool::new(false)),
    );
    (drain(&rx), std::fs::read(&dev).unwrap())
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i / 7) % 251) as u8 ^ (i % 13) as u8)
        .collect()
}

#[test]
fn pipeline_refuses_a_container_it_cannot_unpack_and_leaves_the_target_alone() {
    let mut data = b"QFI\xfb".to_vec();
    data.extend_from_slice(&[9u8; 4096]);
    let (events, target) = flash_files("vm.qcow2", &data, None);
    let error = find_error(&events).expect("must fail");
    assert!(error.contains("qcow2"), "{error}");
    assert!(
        !has_stage(&events, &FlashStage::Unmounting),
        "nothing started"
    );
    assert_eq!(target, b"untouched");
}

/// The point of unpacking: the drive holds the image, not the archive.
#[test]
fn pipeline_unpacks_compressed_images_while_writing() {
    use std::io::Write;
    let data = pattern(6 * 1024 * 1024 + 777); // more than one block
    let gz = {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(&data).unwrap();
        e.finish().unwrap()
    };
    let xz = {
        let mut e =
            lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
        e.write_all(&data).unwrap();
        e.finish().unwrap()
    };
    let zst = ruzstd::encoding::compress_to_vec(
        data.as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    for (name, packed) in [("os.img.gz", gz), ("os.img.xz", xz), ("os.img.zst", zst)] {
        let (events, target) = flash_files(name, &packed, None);
        assert_eq!(find_error(&events), None, "{name}");
        assert!(matches!(events.last(), Some(FlashEvent::Done)), "{name}");
        assert!(
            target == data,
            "{name}: the drive must hold the unpacked image"
        );
        // Progress never overshoots and ends at exactly the written length.
        let progress: Vec<(u64, u64)> = events
            .iter()
            .filter_map(|e| match e {
                FlashEvent::Progress {
                    bytes_written,
                    total_bytes,
                    ..
                } => Some((*bytes_written, *total_bytes)),
                _ => None,
            })
            .collect();
        assert!(progress.iter().all(|(done, total)| done <= total), "{name}");
        let len = data.len() as u64;
        assert_eq!(progress.last(), Some(&(len, len)), "{name}");
        // The read-back covers the unpacked length.
        assert!(events.iter().any(|e| matches!(
            e,
            FlashEvent::VerifyProgress { bytes_read, total_bytes, .. }
                if *bytes_read == len && *total_bytes == len
        )));
    }
}

#[test]
fn a_cut_compressed_image_fails_the_flash() {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&pattern(500_000)).unwrap();
    let mut gz = e.finish().unwrap();
    gz.truncate(gz.len() / 2);
    let (events, _) = flash_files("os.img.gz", &gz, None);
    let error = find_error(&events).expect("a cut download must not pass");
    assert!(error.contains("Read error on image"), "{error}");
    assert!(!events.iter().any(|e| matches!(e, FlashEvent::Done)));
}

// ── published checksum ───────────────────────────────────────────────────

/// SHA-256 of "hello".
const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

#[test]
fn an_image_that_matches_its_checksum_file_is_flashed() {
    let sums = format!("{HELLO_SHA256}  os.img\n");
    let (events, target) = flash_files("os.img", b"hello", Some(("SHA256SUMS", &sums)));
    assert_eq!(find_error(&events), None);
    // (a regular-file target keeps its tail, like a drive would)
    assert_eq!(&target[..5], b"hello");
    assert!(has_stage(&events, &FlashStage::Checking));
    assert!(
        events.iter().any(
            |e| matches!(e, FlashEvent::Log(m) if m.contains("matches its published checksum"))
        )
    );
    // The check comes before the drive is touched.
    let at = |stage: FlashStage| {
        events
            .iter()
            .position(|e| matches!(e, FlashEvent::Stage(s) if *s == stage))
    };
    assert!(at(FlashStage::Checking) < at(FlashStage::Unmounting));
}

#[test]
fn an_image_that_does_not_match_its_checksum_file_is_not_flashed() {
    let sums = format!("{}  os.img\n", "0".repeat(64));
    let (events, target) = flash_files("os.img", b"hello", Some(("SHA256SUMS", &sums)));
    let error = find_error(&events).expect("must fail");
    assert!(
        error.contains("does not match its published checksum"),
        "{error}"
    );
    assert!(!has_stage(&events, &FlashStage::Unmounting));
    assert_eq!(target, b"untouched");
}

#[test]
fn without_a_checksum_file_there_is_no_checking_stage() {
    let (events, _) = flash_files("os.img", b"hello", None);
    assert!(!has_stage(&events, &FlashStage::Checking));
    assert_eq!(find_error(&events), None);
}

#[test]
fn pipeline_warns_about_an_iso_without_partition_table() {
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join("win.iso"), dir.path().join("dev.bin"));
    let mut data = vec![0u8; 0x9000];
    data[0x8001..0x8006].copy_from_slice(b"CD001");
    std::fs::write(&img, &data).unwrap();
    std::fs::File::create(&dev).unwrap();

    let (tx, rx) = make_channel();
    run_pipeline(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        tx,
        Arc::new(AtomicBool::new(false)),
    );
    let events = drain(&rx);
    assert!(find_error(&events).is_none(), "a warning, not an error");
    assert!(events.iter().any(
        |e| matches!(e, FlashEvent::Log(m) if m.starts_with("Warning") && m.contains("partition table"))
    ));
    assert!(matches!(events.last(), Some(FlashEvent::Done)));
}

// ── opening the target ───────────────────────────────────────────────────

#[cfg(unix)]
#[test]
fn open_errors_are_described_by_cause() {
    let describe = |errno| describe_open_error("/dev/sdz", &io::Error::from_raw_os_error(errno));
    assert!(describe(libc::EBUSY).contains("busy"));
    assert!(describe(libc::EROFS).contains("write-protected"));
    assert!(describe(libc::EACCES).contains("root"));
    assert!(describe(libc::EPERM).contains("root"));
    assert!(describe(libc::ENXIO).contains("no medium"));
    let other = describe(libc::EIO);
    assert!(other.contains("Cannot open target") && other.contains("/dev/sdz"));
    assert!(!other.contains("root"), "no setuid hint for an I/O error");
}

/// Root is used to open device nodes only: an unwritable regular file stays
/// unwritable even in a process that could become root.
#[cfg(unix)]
#[test]
fn an_unwritable_regular_file_is_not_opened_through_root() {
    use std::os::unix::fs::PermissionsExt;
    if nix::unistd::geteuid().is_root() {
        return; // root ignores file modes
    }
    let dir = tempfile::tempdir().unwrap();
    let dev = dir.path().join("locked.bin");
    std::fs::write(&dev, b"x").unwrap();
    std::fs::set_permissions(&dev, std::fs::Permissions::from_mode(0o400)).unwrap();
    assert!(!is_device_node(dev.to_str().unwrap()));
    let err = prepare_target(dev.to_str().unwrap(), Some(1)).unwrap_err();
    assert!(err.contains("No permission"), "{err}");
}

#[cfg(unix)]
#[test]
fn device_nodes_are_told_from_files() {
    assert!(is_device_node("/dev/null"));
    assert!(!is_device_node("/"));
    assert!(!is_device_node("/nonexistent/x"));
}

// ── privilege ────────────────────────────────────────────────────────────

/// Many threads entering the root window at once must each see a
/// consistent result and leave the process unprivileged.
#[cfg(unix)]
#[test]
fn root_windows_are_serialised_across_threads() {
    let before = nix::unistd::geteuid();
    let handles: Vec<_> = (0..16)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..50 {
                    // Fails with "Unable to acquire" when not setuid; what
                    // matters is that it never panics or leaves root behind.
                    let _ = with_effective_root(|| Ok(nix::unistd::geteuid().is_root()));
                    let _ = can_escalate_in_process();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(nix::unistd::geteuid(), before);
}

#[cfg(unix)]
#[test]
fn helper_mode_is_refused_unless_started_by_root() {
    if started_by_root() {
        return;
    }
    let err = initialize_helper_privileges().unwrap_err();
    assert!(err.contains("started by root"), "{err}");
}

// ── unmounting ───────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
#[test]
fn unmounting_something_not_mounted_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let entry = crate::mounts::MountEntry {
        device: "/dev/flashkraft-no-such-device".into(),
        mount_point: dir.path().join("gone").display().to_string(),
    };
    assert_eq!(unmount_entry(&entry), Ok(()));
}

// ── a drive as the source (clone, backup) ────────────────────────────────

#[test]
fn the_same_drive_is_recognised_through_links_and_names() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    std::fs::write(&a, b"x").unwrap();
    let a = a.to_str().unwrap();
    assert!(same_device(a, a));
    assert!(!same_device(a, "/dev/null"));
    // macOS names one disk twice.
    assert!(same_device("/dev/rdisk4", "/dev/disk4"));
    assert!(!same_device("/dev/rdisk4", "/dev/disk5"));
    #[cfg(unix)]
    {
        let link = dir.path().join("by-id");
        std::os::unix::fs::symlink(a, &link).unwrap();
        assert!(same_device(link.to_str().unwrap(), a), "a by-id style link");
    }
}

#[cfg(unix)]
#[test]
fn drives_are_told_from_files() {
    assert!(is_device_path("/dev/null"));
    assert!(!is_device_path("/etc/hostname"));
    assert!(!is_device_path("/nonexistent/x"));
}

#[test]
fn a_source_opened_for_reading_reports_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let drive = dir.path().join("drive.bin");
    std::fs::write(&drive, vec![3u8; 12_345]).unwrap();
    let (_file, len) = open_device_for_reading(drive.to_str().unwrap()).unwrap();
    assert_eq!(len, 12_345);
    assert!(open_device_for_reading("/nonexistent/drive").is_err());
}

/// The clone path of the pipeline, with a file standing in for the source
/// drive: exactly its length is copied and verified.
#[test]
fn a_device_source_is_copied_whole_and_verified() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dev) = (dir.path().join("src.bin"), dir.path().join("dev.bin"));
    let data = pattern(5 * 1024 * 1024 + 17);
    std::fs::write(&src, &data).unwrap();
    std::fs::File::create(&dev).unwrap();

    let (file, len) = open_device_for_reading(src.to_str().unwrap()).unwrap();
    let mut source = ImageSource::from_device(file, len);
    assert_eq!(source.len(), Some(data.len() as u64));
    let mut target = prepare_target(dev.to_str().unwrap(), source.len()).unwrap();
    let (tx, _rx) = make_channel();
    let never = AtomicBool::new(false);
    let (hash, written) = write_image_files(&mut source, &mut target, "dev", &tx, &never).unwrap();
    assert_eq!(written, data.len() as u64);
    verify_target(&mut target, &hash, "dev", written, &tx, &never).unwrap();
    drop(target);
    assert!(std::fs::read(&dev).unwrap() == data);
}

#[cfg(unix)]
#[test]
fn cloning_a_drive_onto_itself_is_refused() {
    // /dev/null is a device node; as source and target it is "the same drive".
    let (tx, rx) = make_channel();
    run_pipeline(
        "/dev/null",
        "/dev/null",
        tx,
        Arc::new(AtomicBool::new(false)),
    );
    let events = drain(&rx);
    let error = find_error(&events).expect("must fail");
    assert!(error.contains("same drive"), "{error}");
}

// ── block maps ───────────────────────────────────────────────────────────

const BMAP_BLOCK: usize = 4096;

/// The `.bmap` text for `image` with the given block ranges mapped, with
/// the real SHA-256 of each range.
fn bmap_for(image: &[u8], ranges: &[(usize, usize)]) -> String {
    use sha2::{Digest, Sha256};
    let mut xml = format!(
        "<bmap version=\"2.0\">\n<ImageSize> {} </ImageSize>\n<BlockSize> {BMAP_BLOCK} </BlockSize>\n\
         <ChecksumType> sha256 </ChecksumType>\n<BlockMap>\n",
        image.len()
    );
    for (first, last) in ranges {
        let end = ((last + 1) * BMAP_BLOCK).min(image.len());
        let sum = hex(&Sha256::digest(&image[first * BMAP_BLOCK..end]));
        xml += &format!("<Range chksum=\"{sum}\"> {first}-{last} </Range>\n");
    }
    xml + "</BlockMap>\n</bmap>\n"
}

/// Flash `image_file` (named `name`) with `bmap` next to it onto a target
/// that is `target_len` bytes of 0xEE; returns the events and the target.
fn flash_with_bmap(
    name: &str,
    image_file: &[u8],
    bmap_name: &str,
    bmap: &str,
    target_len: usize,
) -> (Vec<FlashEvent>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join(name), dir.path().join("dev.bin"));
    std::fs::write(&img, image_file).unwrap();
    std::fs::write(dir.path().join(bmap_name), bmap).unwrap();
    std::fs::write(&dev, vec![0xEEu8; target_len]).unwrap();
    let (tx, rx) = make_channel();
    run_pipeline(
        img.to_str().unwrap(),
        dev.to_str().unwrap(),
        tx,
        Arc::new(AtomicBool::new(false)),
    );
    (drain(&rx), std::fs::read(&dev).unwrap())
}

/// An image of 40 blocks (the last one short) and the ranges that count.
fn sparse_image() -> (Vec<u8>, Vec<(usize, usize)>) {
    let image = pattern(39 * BMAP_BLOCK + 1000);
    (image, vec![(0, 2), (10, 10), (30, 39)])
}

fn is_mapped(ranges: &[(usize, usize)], byte: usize) -> bool {
    ranges
        .iter()
        .any(|(first, last)| (first * BMAP_BLOCK..(last + 1) * BMAP_BLOCK).contains(&byte))
}

/// What a block map is for: mapped blocks are written, the rest of the
/// drive is not touched.
#[test]
fn with_a_block_map_only_mapped_blocks_are_written() {
    let (image, ranges) = sparse_image();
    let (events, target) = flash_with_bmap(
        "os.wic",
        &image,
        "os.wic.bmap",
        &bmap_for(&image, &ranges),
        image.len() + 5000,
    );
    assert_eq!(find_error(&events), None);
    assert!(matches!(events.last(), Some(FlashEvent::Done)));

    for (i, byte) in target.iter().enumerate() {
        let expected = if i < image.len() && is_mapped(&ranges, i) {
            image[i]
        } else {
            0xEE
        };
        assert_eq!(*byte, expected, "byte {i}");
    }

    // Progress and verification count the mapped bytes only.
    let mapped = (3 + 1 + 9) as u64 * BMAP_BLOCK as u64 + 1000;
    assert!(events.iter().any(|e| matches!(
        e,
        FlashEvent::Progress { bytes_written, total_bytes, .. }
            if *bytes_written == mapped && *total_bytes == mapped
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        FlashEvent::VerifyProgress { bytes_read, total_bytes, .. }
            if *bytes_read == mapped && *total_bytes == mapped
    )));
    assert!(
        events.iter().any(
            |e| matches!(e, FlashEvent::Log(m) if m.contains("Using the block map os.wic.bmap"))
        )
    );
}

#[test]
fn a_block_map_works_with_a_compressed_image() {
    use std::io::Write;
    let (image, ranges) = sparse_image();
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&image).unwrap();
    let packed = e.finish().unwrap();
    // The map is named after the unpacked image.
    let (events, target) = flash_with_bmap(
        "os.wic.gz",
        &packed,
        "os.wic.bmap",
        &bmap_for(&image, &ranges),
        image.len(),
    );
    assert_eq!(find_error(&events), None);
    for (i, byte) in target.iter().enumerate() {
        let expected = if is_mapped(&ranges, i) {
            image[i]
        } else {
            0xEE
        };
        assert_eq!(*byte, expected, "byte {i}");
    }
}

#[test]
fn an_image_that_does_not_match_its_block_map_fails_the_flash() {
    let (image, ranges) = sparse_image();
    let bmap = bmap_for(&image, &ranges);
    let mut damaged = image.clone();
    damaged[10 * BMAP_BLOCK + 7] ^= 0xff; // inside the second range
    let (events, _) = flash_with_bmap("os.wic", &damaged, "os.wic.bmap", &bmap, image.len());
    let error = find_error(&events).expect("must fail");
    assert!(error.contains("does not match its block map"), "{error}");
    assert!(!events.iter().any(|e| matches!(e, FlashEvent::Done)));

    // Damage in an unmapped block is nobody's business.
    let mut harmless = image.clone();
    harmless[5 * BMAP_BLOCK] ^= 0xff;
    let (events, _) = flash_with_bmap("os.wic", &harmless, "os.wic.bmap", &bmap, image.len());
    assert_eq!(find_error(&events), None);
}

/// A map that cannot be used is ignored with a warning and the image is
/// written whole — never a reason to fail, never a reason to skip data.
#[test]
fn a_block_map_that_does_not_fit_is_ignored() {
    let (image, ranges) = sparse_image();
    let other = pattern(image.len() + BMAP_BLOCK);
    for (bmap, reason) in [
        (bmap_for(&other, &ranges), "describes an image of"),
        ("<bmap>not a map</bmap>".to_string(), "ignoring os.wic.bmap"),
    ] {
        let (events, target) = flash_with_bmap("os.wic", &image, "os.wic.bmap", &bmap, image.len());
        assert_eq!(find_error(&events), None, "{reason}");
        assert!(target == image, "{reason}: the whole image is written");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, FlashEvent::Log(m) if m.starts_with("Warning") && m.contains(reason))),
            "{reason}"
        );
    }
}

#[test]
fn a_block_map_larger_than_the_image_stream_is_an_error() {
    // gzip does not say how long it unpacks, so the map is believed — until
    // the stream ends before the map does.
    use std::io::Write;
    let (image, _) = sparse_image();
    let longer = pattern(image.len() + 20 * BMAP_BLOCK);
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&image).unwrap();
    let packed = e.finish().unwrap();
    let (events, _) = flash_with_bmap(
        "os.wic.gz",
        &packed,
        "os.wic.bmap",
        &bmap_for(&longer, &[(0, 1), (50, 59)]),
        longer.len(),
    );
    let error = find_error(&events).expect("must fail");
    assert!(error.contains("ended early"), "{error}");
}

#[test]
fn a_mapped_write_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join("a.img"), dir.path().join("dev.bin"));
    std::fs::write(&img, pattern(3 * BMAP_BLOCK)).unwrap();
    std::fs::File::create(&dev).unwrap();
    let mut source = ImageSource::open(&img).unwrap();
    let mut target = prepare_target(dev.to_str().unwrap(), source.len()).unwrap();
    let (tx, _rx) = make_channel();
    let extents = [Extent {
        offset: BMAP_BLOCK as u64,
        len: BMAP_BLOCK as u64,
        sha256: None,
    }];
    let error = write_mapped(
        &mut source,
        &mut target,
        "dev",
        &extents,
        &tx,
        &AtomicBool::new(true),
    );
    assert!(error.unwrap_err().contains("cancelled"));
}

/// "Done" means the drive can be opened by the next reader: the pipeline
/// lets go of it *before* it says so. (With the old order a front-end could
/// act on "done" while the exclusive handle was still open — a sharing
/// violation on Windows.)
///
/// Be aware of what this test can and cannot show: on Linux the gap between
/// "announced" and "closed" is a few microseconds and a plain file takes a
/// second open anyway, so there it is only a guard; on Windows, where the
/// open is exclusive, it fails reliably with the old order.
#[test]
fn the_drive_is_free_when_done_is_announced() {
    let dir = tempfile::tempdir().unwrap();
    let (img, dev) = (dir.path().join("a.img"), dir.path().join("dev.bin"));
    std::fs::write(&img, pattern(300_000)).unwrap();
    std::fs::File::create(&dev).unwrap();
    let (tx, rx) = make_channel();
    let (img_s, dev_s) = (img.display().to_string(), dev.display().to_string());
    let pipeline = std::thread::spawn(move || {
        run_pipeline(&img_s, &dev_s, tx, Arc::new(AtomicBool::new(false)));
    });

    // The moment `Done` arrives — the pipeline thread may still be running —
    // the drive must be closed. Windows refuses an open of a drive that is
    // held (the exclusive open); Linux lets a second open through, so there
    // the open descriptors of this process are looked at instead.
    let still_open = |dev: &std::path::Path| -> bool {
        #[cfg(target_os = "linux")]
        {
            let target = std::fs::canonicalize(dev).unwrap();
            std::fs::read_dir("/proc/self/fd")
                .unwrap()
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|l| l == target))
        }
        #[cfg(not(target_os = "linux"))]
        {
            open_target_once(dev.to_str().unwrap()).is_err()
        }
    };
    for event in rx {
        if matches!(event, FlashEvent::Done) {
            assert!(
                !still_open(&dev),
                "the drive was still open when Done was announced"
            );
            break;
        }
    }
    pipeline.join().unwrap();
}
