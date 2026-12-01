//! Drive Constraints Module
//!
//! This module contains validation logic for checking drive/image compatibility
//! based on various constraints similar to Etcher's constraint checking.

use crate::domain::{DriveInfo, ImageInfo};

/// The default unknown size for things such as images and drives
const UNKNOWN_SIZE: f64 = 0.0;

/// 128GB threshold for large drive warnings
pub const LARGE_DRIVE_SIZE: f64 = 128.0;

/// Compatibility status types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatibilityStatusType {
    /// Warning status - user can still proceed but should be cautious
    Warning,
    /// Error status - drive should not be selectable
    Error,
}

/// Compatibility status with type and message
#[derive(Debug, Clone)]
pub struct CompatibilityStatus {
    /// Type of status (warning or error)
    pub status_type: CompatibilityStatusType,
    /// Human-readable message describing the issue
    pub message: String,
}

impl CompatibilityStatus {
    /// Create a new compatibility status
    pub fn new(status_type: CompatibilityStatusType, message: String) -> Self {
        Self {
            status_type,
            message,
        }
    }

    /// Create an error status
    pub fn error(message: String) -> Self {
        Self::new(CompatibilityStatusType::Error, message)
    }

    /// Create a warning status
    pub fn warning(message: String) -> Self {
        Self::new(CompatibilityStatusType::Warning, message)
    }
}

/// Check if a drive is a system drive
///
/// In the context of FlashKraft, a system drive is one that contains
/// the operating system or critical system files.
pub fn is_system_drive(drive: &DriveInfo) -> bool {
    drive.is_system
}

/// The whole disk that holds `path` (`sdb` for a file on `/dev/sdb2`), read
/// from the file's device number. `None` when the file system has no single
/// backing disk the kernel exposes (btrfs, network and overlay mounts).
#[cfg(target_os = "linux")]
fn backing_disk(path: &std::path::Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    let dev = std::fs::metadata(path).ok()?.dev();
    let (major, minor) = (nix::sys::stat::major(dev), nix::sys::stat::minor(dev));
    let node = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()?;
    // A partition's directory sits inside its disk's directory.
    let disk = if node.join("partition").exists() {
        node.parent()?
    } else {
        &node
    };
    Some(disk.file_name()?.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "linux"))]
fn backing_disk(_path: &std::path::Path) -> Option<String> {
    None
}

/// `true` when `path` lies on the disk `device_path` (any of its partitions).
/// Always `false` where the backing disk of a path cannot be told.
pub fn path_is_on_device(path: &std::path::Path, device_path: &str) -> bool {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let disk_name = std::path::Path::new(device_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    disk_name.is_some() && backing_disk(&resolved) == disk_name
}

/// Check if a drive is the source drive
///
/// A source drive is one that contains the image file being flashed:
/// writing to it would destroy the image while it is being read.
///
/// Two tests, either is enough: the image's (symlink-resolved) path lies
/// under the drive's mount point, or — on Linux — the image's file system
/// is on that disk, whichever of its partitions it is.
pub fn is_source_drive(drive: &DriveInfo, image: Option<&ImageInfo>) -> bool {
    let Some(img) = image else {
        return false;
    };
    let resolved = img.path.canonicalize().unwrap_or_else(|_| img.path.clone());

    // `Path::starts_with` compares path components, avoiding lexical false
    // positives such as `/media/usb2` matching `/media/usb`.
    let under = |dir: &str| {
        let dir = std::path::Path::new(dir);
        img.path.starts_with(dir) || resolved.starts_with(dir)
    };
    if !drive.mount_point.is_empty()
        && drive.mount_point != drive.device_path
        && under(&drive.mount_point)
    {
        return true;
    }
    if under(&drive.device_path) {
        return true;
    }

    path_is_on_device(&resolved, &drive.device_path)
}

/// Check if a drive is large enough for an image
///
/// Returns true if the drive has sufficient space for the image,
/// or if no image is provided (always valid). A drive of unknown size is
/// never large enough.
///
/// This is the check for the drive list. The flash itself compares the
/// image length with the exact capacity the opened device reports.
pub fn is_drive_large_enough(drive: &DriveInfo, image: Option<&ImageInfo>) -> bool {
    match image {
        Some(img) => drive.size_gb > UNKNOWN_SIZE && drive.size_bytes() >= img.size_bytes(),
        None => true,
    }
}

/// Check if a drive's size is considered "large"
///
/// Large drives (>128GB) trigger a warning to prevent accidental
/// formatting of large storage devices.
pub fn is_drive_size_large(drive: &DriveInfo) -> bool {
    drive.size_gb > LARGE_DRIVE_SIZE
}

/// Check if a drive is valid for flashing
///
/// A drive is valid if it's not disabled, large enough for the image,
/// and doesn't contain the source image.
pub fn is_drive_valid(drive: &DriveInfo, image: Option<&ImageInfo>) -> bool {
    !drive.disabled
        && !drive.is_system
        && !drive.is_read_only
        && is_drive_large_enough(drive, image)
        && !is_source_drive(drive, image)
}

/// Get all compatibility statuses for a drive/image pair
///
/// Returns a list of compatibility issues, which may be empty if
/// the drive is fully compatible.
pub fn get_drive_image_compatibility_statuses(
    drive: &DriveInfo,
    image: Option<&ImageInfo>,
) -> Vec<CompatibilityStatus> {
    let mut statuses = Vec::new();

    // Check if drive is locked/read-only
    if drive.is_read_only {
        statuses.push(CompatibilityStatus::error(
            "This drive is read-only and cannot be flashed.".to_string(),
        ));
    }

    // Check if drive is too small
    if !is_drive_large_enough(drive, image) {
        if let Some(img) = image {
            statuses.push(CompatibilityStatus::error(format!(
                "Drive is too small. Need at least {:.2} GB, but drive is {:.2} GB.",
                img.size_mb / 1024.0,
                drive.size_gb
            )));
        } else {
            statuses.push(CompatibilityStatus::error(
                "Drive is too small for the image.".to_string(),
            ));
        }
    } else {
        // Only check these if drive is large enough

        // System drives must never be selectable.
        if is_system_drive(drive) {
            statuses.push(CompatibilityStatus::error(
                "This is a system drive and cannot be flashed.".to_string(),
            ));
        } else if is_drive_size_large(drive) {
            // Check if drive is very large (warning)
            statuses.push(CompatibilityStatus::warning(format!(
                "This drive is larger than {}GB. Are you sure this is the right drive?",
                LARGE_DRIVE_SIZE as i32
            )));
        }

        // Check if drive contains the source image
        if is_source_drive(drive, image) {
            statuses.push(CompatibilityStatus::error(
                "This drive contains the source image and cannot be selected.".to_string(),
            ));
        }
    }

    statuses
}

/// Get compatibility statuses for a list of drives
///
/// Returns all compatibility statuses across all drives.
pub fn get_list_drive_image_compatibility_statuses(
    drives: &[DriveInfo],
    image: Option<&ImageInfo>,
) -> Vec<CompatibilityStatus> {
    drives
        .iter()
        .flat_map(|drive| get_drive_image_compatibility_statuses(drive, image))
        .collect()
}

/// Check if a drive has any compatibility issues
///
/// Returns true if there are any compatibility statuses (warnings or errors).
pub fn has_drive_image_compatibility_status(drive: &DriveInfo, image: Option<&ImageInfo>) -> bool {
    !get_drive_image_compatibility_statuses(drive, image).is_empty()
}

/// Mark drives as disabled based on compatibility checks
///
/// This updates the `disabled` field on drives that have error-level
/// compatibility issues. Drives with only warnings remain enabled.
pub fn mark_invalid_drives(drives: &mut [DriveInfo], image: Option<&ImageInfo>) {
    for drive in drives.iter_mut() {
        let statuses = get_drive_image_compatibility_statuses(drive, image);

        // Disable if there are any error-level statuses
        drive.disabled = statuses
            .iter()
            .any(|s| s.status_type == CompatibilityStatusType::Error);
    }
}

/// Why `drive` must not be flashed with `image`, in words for the user —
/// the first error-level status, or `Ok` when the drive is a valid target.
pub fn validate_flash_target(drive: &DriveInfo, image: Option<&ImageInfo>) -> Result<(), String> {
    if is_drive_valid(drive, image) {
        return Ok(());
    }
    Err(get_drive_image_compatibility_statuses(drive, image)
        .into_iter()
        .find(|status| status.status_type == CompatibilityStatusType::Error)
        .map(|status| status.message)
        .unwrap_or_else(|| format!("{} is not a safe flash target.", drive.name)))
}

/// The last check before anything is written, shared by every way a flash
/// can start (TUI, GUI, web request, privileged helper).
///
/// `drives` must be a **fresh** detection made by the caller's own process:
/// each path in `devices` has to be one of them and has to pass
/// [`validate_flash_target`], and the image must be a format that can be
/// written as it is. Returns the matching drives, duplicates removed, in the
/// order given.
pub fn validate_targets(
    image: &ImageInfo,
    devices: &[String],
    drives: &[DriveInfo],
) -> Result<Vec<DriveInfo>, String> {
    if devices.is_empty() {
        return Err("No drives selected.".to_string());
    }
    if let Some(error) = image.format().error() {
        return Err(error);
    }
    let mut targets: Vec<DriveInfo> = Vec::with_capacity(devices.len());
    for device in devices {
        if targets.iter().any(|t| &t.device_path == device) {
            continue;
        }
        let drive = drives
            .iter()
            .find(|d| &d.device_path == device)
            .ok_or_else(|| format!("{device} is not a detected drive (was it unplugged?)"))?;
        validate_flash_target(drive, Some(image))
            .map_err(|reason| format!("{} ({device}): {reason}", drive.name))?;
        targets.push(drive.clone());
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn create_test_drive(size_gb: f64, is_system: bool, is_read_only: bool) -> DriveInfo {
        DriveInfo::with_constraints(
            "Test Drive".to_string(),
            "/media/test".to_string(),
            size_gb,
            "/dev/sdb".to_string(),
            is_system,
            is_read_only,
        )
    }

    fn create_test_image(size_mb: f64) -> ImageInfo {
        ImageInfo {
            path: PathBuf::from("/tmp/test.img"),
            name: "test.img".to_string(),
            size_mb,
        }
    }

    #[test]
    fn test_is_drive_large_enough() {
        let drive = create_test_drive(16.0, false, false);
        let image = create_test_image(8000.0); // 8GB

        assert!(is_drive_large_enough(&drive, Some(&image)));
    }

    #[test]
    fn test_is_drive_too_small() {
        let drive = create_test_drive(4.0, false, false);
        let image = create_test_image(8000.0); // 8GB

        assert!(!is_drive_large_enough(&drive, Some(&image)));
    }

    #[test]
    fn test_is_drive_size_large() {
        let small_drive = create_test_drive(64.0, false, false);
        let large_drive = create_test_drive(256.0, false, false);

        assert!(!is_drive_size_large(&small_drive));
        assert!(is_drive_size_large(&large_drive));
    }

    #[test]
    fn test_system_drive_error() {
        let drive = create_test_drive(32.0, true, false);
        let image = create_test_image(4000.0); // 4GB

        let statuses = get_drive_image_compatibility_statuses(&drive, Some(&image));

        assert!(!statuses.is_empty());
        assert!(
            statuses
                .iter()
                .any(|s| s.status_type == CompatibilityStatusType::Error)
        );
        assert!(!is_drive_valid(&drive, Some(&image)));
    }

    #[test]
    fn test_source_drive_uses_path_components() {
        let drive = create_test_drive(32.0, false, false);
        let on_drive = ImageInfo {
            path: PathBuf::from("/media/test/images/os.img"),
            name: "os.img".into(),
            size_mb: 1.0,
        };
        let similar_prefix = ImageInfo {
            path: PathBuf::from("/media/test-backup/os.img"),
            name: "os.img".into(),
            size_mb: 1.0,
        };

        assert!(is_source_drive(&drive, Some(&on_drive)));
        assert!(!is_source_drive(&drive, Some(&similar_prefix)));
    }

    #[test]
    fn test_read_only_drive_error() {
        let drive = create_test_drive(32.0, false, true);
        let image = create_test_image(4000.0); // 4GB

        let statuses = get_drive_image_compatibility_statuses(&drive, Some(&image));

        assert!(!statuses.is_empty());
        assert!(
            statuses
                .iter()
                .any(|s| s.status_type == CompatibilityStatusType::Error)
        );
    }

    #[test]
    fn test_mark_invalid_drives() {
        let drives = vec![
            create_test_drive(32.0, false, false), // Valid
            create_test_drive(2.0, false, false),  // Too small
            create_test_drive(16.0, false, true),  // Read-only
        ];

        let image = create_test_image(4000.0); // 4GB

        let mut drives_mut = drives;
        mark_invalid_drives(&mut drives_mut, Some(&image));

        assert!(!drives_mut[0].disabled); // Valid drive
        assert!(drives_mut[1].disabled); // Too small
        assert!(drives_mut[2].disabled); // Read-only
    }

    #[test]
    fn test_is_drive_valid() {
        let mut valid_drive = create_test_drive(32.0, false, false);
        let invalid_drive = create_test_drive(2.0, false, false);
        let image = create_test_image(4000.0); // 4GB

        assert!(is_drive_valid(&valid_drive, Some(&image)));
        assert!(!is_drive_valid(&invalid_drive, Some(&image)));

        // Test disabled flag
        valid_drive.disabled = true;
        assert!(!is_drive_valid(&valid_drive, Some(&image)));
    }

    #[cfg(unix)]
    #[test]
    fn source_drive_is_found_through_a_symlink() {
        // The "drive" is mounted at <tmp>/mnt; the image is picked through a
        // link that lives somewhere else.
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().join("mnt");
        std::fs::create_dir(&mount).unwrap();
        std::fs::write(mount.join("os.img"), b"x").unwrap();
        let link = dir.path().join("link.img");
        std::os::unix::fs::symlink(mount.join("os.img"), &link).unwrap();

        let mount = mount.canonicalize().unwrap();
        let drive = DriveInfo::new(
            "USB".into(),
            mount.display().to_string(),
            32.0,
            "/dev/flashkraft-test-sdz".into(),
        );
        let image = ImageInfo {
            path: link,
            name: "link.img".into(),
            size_mb: 1.0,
        };
        assert!(is_source_drive(&drive, Some(&image)));
        assert!(!is_drive_valid(&drive, Some(&image)));

        let elsewhere = DriveInfo::new(
            "USB".into(),
            "/media/flashkraft-test-other".into(),
            32.0,
            "/dev/flashkraft-test-sdy".into(),
        );
        assert!(!is_source_drive(&elsewhere, Some(&image)));
        assert!(!is_source_drive(&drive, None));
    }

    #[test]
    fn fit_is_decided_in_bytes() {
        let drive = DriveInfo::new("USB".into(), "/m".into(), 1.0, "/dev/sdz".into());
        let image = |size_mb: f64| ImageInfo {
            path: "/nonexistent/a.img".into(),
            name: "a.img".into(),
            size_mb,
        };
        assert!(
            is_drive_large_enough(&drive, Some(&image(1024.0))),
            "exactly full"
        );
        assert!(!is_drive_large_enough(&drive, Some(&image(1024.01))));
        let unknown = DriveInfo::new("USB".into(), "/m".into(), 0.0, "/dev/sdz".into());
        assert!(!is_drive_large_enough(&unknown, Some(&image(1.0))));
        assert!(is_drive_large_enough(&unknown, None));
    }

    fn usb(path: &str, size_gb: f64) -> DriveInfo {
        DriveInfo::new(format!("USB {path}"), path.into(), size_gb, path.into())
    }

    fn real_image(dir: &std::path::Path, name: &str, content: &[u8]) -> ImageInfo {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        ImageInfo::from_path(path)
    }

    #[test]
    fn validate_flash_target_names_the_reason() {
        let image = ImageInfo {
            path: "/nonexistent/a.img".into(),
            name: "a.img".into(),
            size_mb: 2048.0,
        };
        assert_eq!(
            validate_flash_target(&usb("/dev/sdz", 8.0), Some(&image)),
            Ok(())
        );
        let small = validate_flash_target(&usb("/dev/sdz", 1.0), Some(&image)).unwrap_err();
        assert!(small.contains("too small"), "{small}");
        let system = DriveInfo::with_constraints(
            "Disk".into(),
            "/".into(),
            64.0,
            "/dev/sdz".into(),
            true,
            false,
        );
        let err = validate_flash_target(&system, Some(&image)).unwrap_err();
        assert!(err.contains("system drive"), "{err}");
        let locked = DriveInfo::with_constraints(
            "Card".into(),
            "/m".into(),
            64.0,
            "/dev/sdz".into(),
            false,
            true,
        );
        assert!(
            validate_flash_target(&locked, Some(&image))
                .unwrap_err()
                .contains("read-only")
        );
    }

    #[test]
    fn validate_targets_accepts_only_detected_valid_drives() {
        let dir = tempfile::tempdir().unwrap();
        let image = real_image(dir.path(), "a.img", &[0u8; 4096]);
        let drives = vec![usb("/dev/sdx", 8.0), usb("/dev/sdy", 8.0)];
        let dev = |s: &str| s.to_string();

        let ok = validate_targets(
            &image,
            &[dev("/dev/sdy"), dev("/dev/sdx"), dev("/dev/sdy")],
            &drives,
        )
        .unwrap();
        let paths: Vec<_> = ok.iter().map(|d| d.device_path.as_str()).collect();
        assert_eq!(
            paths,
            ["/dev/sdy", "/dev/sdx"],
            "order kept, duplicate dropped"
        );

        assert!(
            validate_targets(&image, &[], &drives)
                .unwrap_err()
                .contains("No drives")
        );
        let gone = validate_targets(&image, &[dev("/dev/sdq")], &drives).unwrap_err();
        assert!(gone.contains("not a detected drive"), "{gone}");
        // an arbitrary file is never a target, whatever the caller passes
        let file = validate_targets(&image, &[dev("/etc/shadow")], &drives).unwrap_err();
        assert!(file.contains("not a detected drive"), "{file}");

        let mut system = usb("/dev/sdx", 8.0);
        system.is_system = true;
        let err = validate_targets(&image, &[dev("/dev/sdx")], &[system]).unwrap_err();
        assert!(
            err.contains("/dev/sdx") && err.contains("system drive"),
            "{err}"
        );
    }

    #[test]
    fn validate_targets_refuses_a_packed_image() {
        let dir = tempfile::tempdir().unwrap();
        let image = real_image(dir.path(), "vm.qcow2", b"QFI\xfb\0\0\0\x03");
        let err = validate_targets(&image, &["/dev/sdx".to_string()], &[usb("/dev/sdx", 8.0)])
            .unwrap_err();
        assert!(err.contains("qcow2"), "{err}");
    }
}
