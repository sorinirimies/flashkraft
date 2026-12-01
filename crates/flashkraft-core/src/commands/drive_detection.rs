//! Drive Detection — USB-aware block device enumeration (cross-platform)
//!
//! Enumerates removable storage (USB drives everywhere, plus SD cards in a
//! built-in reader on Linux) using only native OS interfaces — no third-party
//! USB library required.
//!
//! | Platform | Primary source          | Metadata source                        | Block node format       |
//! |----------|-------------------------|----------------------------------------|-------------------------|
//! | Linux    | sysfs (`/sys/block`)    | sysfs attributes (world-readable)      | `/dev/sdX`              |
//! | macOS    | `diskutil list/info`    | `system_profiler SPUSBDataType -json`  | `/dev/rdiskN` (raw)     |
//! | Windows  | `Win32_DiskDrive` (CIM) | PNPDeviceID field (VID/PID parsing)    | `\\.\PhysicalDriveN`    |
//!
//! ## Privilege notes
//!
//! - **Linux**: sysfs attributes under `/sys/block` and `/sys/devices` are
//!   world-readable — no root needed for enumeration. Writing needs root
//!   (see `flash_helper`).
//! - **macOS**: `/dev/rdiskN` requires root; the flash pipeline's root window
//!   handles this.
//! - **Windows**: the process must run as Administrator for writing; the
//!   flash pipeline reports a clear error if it does not.

use crate::domain::drive_info::{DriveInfo, UsbInfo};

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Enumerate all USB mass-storage block devices currently connected.
///
/// Returns a [`Vec<DriveInfo>`] sorted by device path. Each entry has:
/// - A human-readable name built from USB descriptor strings.
/// - The OS block device path for writing.
/// - Size in GB.
/// - `usb_info` populated with VID/PID/manufacturer/product/serial/speed.
pub async fn load_drives() -> Vec<DriveInfo> {
    // Detection reads sysfs or runs `diskutil`/PowerShell, which can take
    // seconds: do it on a thread of its own, whatever executor polls this
    // (Tokio in the TUI and web server, Iced's thread pool in the GUI).
    let (tx, rx) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("flashkraft-drives".into())
        .spawn(move || {
            let _ = tx.send(load_drives_sync());
        });
    match spawned {
        Ok(_) => rx.await.unwrap_or_default(),
        Err(_) => load_drives_sync(),
    }
}

/// Synchronous implementation — [`load_drives`] runs it on the blocking
/// thread pool. Call it directly from code that is already on its own thread.
pub fn load_drives_sync() -> Vec<DriveInfo> {
    if super::demo::is_demo() {
        return super::demo::demo_drives();
    }

    #[cfg(target_os = "linux")]
    let mut drives = linux::enumerate();

    #[cfg(target_os = "macos")]
    let mut drives = macos::enumerate();

    #[cfg(target_os = "windows")]
    let mut drives = windows::enumerate();

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let mut drives: Vec<DriveInfo> = Vec::new();

    drives.sort_by(|a, b| a.device_path.cmp(&b.device_path));
    drives
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Build the display name shown in the drive selector.
///
/// Format: `"{usb_label} ({dev_name})"`, e.g. `"SanDisk Ultra (sdb)"`.
/// Falls back to just `dev_name` when no label is available.
fn build_display_name(info: &UsbInfo, dev_name: &str) -> String {
    let label = info.display_label();
    if label.contains(':') {
        // display_label() returned a raw VID:PID fallback — use just the device name.
        dev_name.to_string()
    } else {
        format!("{} ({})", label, dev_name)
    }
}

// ---------------------------------------------------------------------------
// Linux implementation
//
// Primary source : /sys/block  (world-readable, no privileges needed)
// Metadata source: sysfs attributes in /sys/devices hierarchy
//                  idVendor, idProduct, manufacturer, product, serial, speed
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::mounts::{self, MountEntry};
    use std::path::{Path, PathBuf};

    /// Enumerate the flashable drives via sysfs. No elevated privileges required.
    pub(super) fn enumerate() -> Vec<DriveInfo> {
        let swaps = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
        enumerate_in(Path::new("/sys/block"), &mounts::read(), &swaps)
    }

    /// [`enumerate`] over a given `/sys/block`-shaped directory, mount table
    /// and `/proc/swaps` text — what the tests drive with a made-up tree.
    pub(super) fn enumerate_in(
        block_root: &Path,
        table: &[MountEntry],
        swaps: &str,
    ) -> Vec<DriveInfo> {
        let Ok(entries) = std::fs::read_dir(block_root) else {
            return Vec::new();
        };

        let mut drives = Vec::new();

        for entry in entries.flatten() {
            let dev_name = entry.file_name().to_string_lossy().to_string();

            if should_skip_device(&dev_name) {
                continue;
            }

            let block_sysfs = block_root.join(&dev_name);

            // Canonicalize resolves the /sys/block/<name> symlink to the real
            // sysfs path under /sys/devices/...
            let canonical = match std::fs::canonicalize(&block_sysfs) {
                Ok(p) => p,
                Err(_) => continue,
            };

            // Two kinds of removable storage are offered: disks behind a USB
            // device (found by walking up to the directory with `idVendor`),
            // and SD cards in a built-in reader (`mmcblkN` of type `SD`).
            let usb_info = find_usb_sysfs_dir(&canonical).map(|d| read_usb_info_from_sysfs(&d));
            let sd_card_name = is_sd_card(&block_sysfs)
                .then(|| read_sysfs_str(&block_sysfs.join("device/name")).unwrap_or_default());
            if usb_info.is_none() && sd_card_name.is_none() {
                continue;
            }

            // ── Capacity ──────────────────────────────────────────────────────
            let size_sectors = read_sysfs_u64(&block_sysfs.join("size")).unwrap_or(0);
            if size_sectors == 0 {
                continue;
            }
            let Some(size_bytes) = size_sectors.checked_mul(512) else {
                continue;
            };
            let size_gb = size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

            // ── Flags ─────────────────────────────────────────────────────────
            let is_read_only = read_sysfs_u64(&block_sysfs.join("ro"))
                .map(|v| v != 0)
                .unwrap_or(false);

            // ── Paths ─────────────────────────────────────────────────────────
            let device_path = format!("/dev/{dev_name}");
            let mount_point =
                mounts::mount_point_of(table, &device_path).unwrap_or_else(|| device_path.clone());

            let name = match (&usb_info, sd_card_name) {
                (Some(info), _) => build_display_name(info, &dev_name),
                (None, Some(card)) if card.is_empty() => format!("SD card ({dev_name})"),
                (None, Some(card)) => format!("SD card {card} ({dev_name})"),
                (None, None) => dev_name.clone(),
            };

            let mut drive = DriveInfo::with_constraints(
                name,
                mount_point,
                size_gb,
                device_path.clone(),
                is_in_use_by_system(&device_path, &block_sysfs, table, swaps),
                is_read_only,
            );
            if let Some(info) = usb_info {
                drive = drive.with_usb_info(info);
            }

            drives.push(drive);
        }

        drives
    }

    /// Return `true` for device names that are never flash targets: loop
    /// devices, RAM disks, device-mapper, zram, NVMe, optical drives, and the
    /// hardware partitions of an eMMC (`mmcblk0boot0`, `mmcblk0rpmb`).
    ///
    /// `mmcblkN` itself is not skipped here: whether it is an SD card (offered)
    /// or a soldered eMMC (not offered) is decided by [`is_sd_card`].
    pub(super) fn should_skip_device(name: &str) -> bool {
        name.starts_with("loop")
            || name.starts_with("ram")
            || name.starts_with("dm-")
            || name.starts_with("md")
            || name.starts_with("zram")
            || name.starts_with("nvme")
            || name.starts_with("sr")
            || (name.starts_with("mmcblk") && (name.contains("boot") || name.contains("rpmb")))
            || name.is_empty()
    }

    /// `true` when the block device is an SD card (as opposed to an eMMC,
    /// which is soldered to the board and usually holds the system).
    pub(super) fn is_sd_card(block_sysfs: &Path) -> bool {
        block_sysfs
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("mmcblk"))
            && read_sysfs_str(&block_sysfs.join("device/type")).as_deref() == Some("SD")
    }

    /// Mount points whose disk is part of the running system.
    const SYSTEM_MOUNT_POINTS: &[&str] = &[
        "/",
        "/boot",
        "/boot/efi",
        "/efi",
        "/usr",
        "/var",
        "/home",
        "/etc",
        "/opt",
        "/root",
        "/srv",
        "/nix",
        "/nix/store",
    ];

    /// `true` when writing to the disk would damage the running system:
    ///
    /// - it or one of its partitions is mounted at a system mount point,
    /// - one of them is an active swap device, or
    /// - one of them is held by another block device (`holders/` in sysfs is
    ///   not empty) — the backing disk of an LVM volume, a LUKS container or
    ///   an MD array never shows up in the mount table itself.
    pub(super) fn is_in_use_by_system(
        device_path: &str,
        block_sysfs: &Path,
        table: &[MountEntry],
        swaps: &str,
    ) -> bool {
        let belongs = |dev: &str| dev == device_path || mounts::is_partition_of(dev, device_path);

        let system_mount = mounts::for_device(table, device_path)
            .iter()
            .any(|m| SYSTEM_MOUNT_POINTS.contains(&m.mount_point.as_str()));

        let swap = swaps
            .lines()
            .filter_map(|line| line.split_ascii_whitespace().next())
            .any(belongs);

        system_mount || swap || has_holders(block_sysfs)
    }

    /// `true` when the disk or one of its partitions has an entry in its
    /// sysfs `holders` directory.
    pub(super) fn has_holders(block_sysfs: &Path) -> bool {
        let held = |dir: &Path| {
            std::fs::read_dir(dir.join("holders")).is_ok_and(|mut entries| entries.next().is_some())
        };
        if held(block_sysfs) {
            return true;
        }
        // Partitions are the sub-directories that have a `partition` file.
        std::fs::read_dir(block_sysfs).is_ok_and(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .any(|p| p.join("partition").exists() && held(&p))
        })
    }

    /// Read a decimal integer from a single-line sysfs file.
    pub(super) fn read_sysfs_u64(path: &Path) -> Option<u64> {
        std::fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    }

    /// Read and trim a sysfs attribute file, returning `None` if empty.
    pub(super) fn read_sysfs_str(path: &Path) -> Option<String> {
        let s = std::fs::read_to_string(path).ok()?;
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    /// Parse a hex string (with or without `0x` prefix) into a `u16`.
    pub(super) fn parse_hex_u16(s: &str) -> Option<u16> {
        u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
    }

    /// Convert the kernel's numeric USB speed value (in Mbps) to a
    /// human-readable string.
    ///
    /// The kernel writes one of: `1.5`, `12`, `480`, `5000`, `10000`, `20000`.
    pub(super) fn sysfs_speed_string(raw: &str) -> String {
        match raw.trim() {
            "1.5" => "Low Speed (1.5 Mbps)".to_string(),
            "12" => "Full Speed (12 Mbps)".to_string(),
            "480" => "High Speed (480 Mbps)".to_string(),
            "5000" => "SuperSpeed (5 Gbps)".to_string(),
            "10000" => "SuperSpeed+ (10 Gbps)".to_string(),
            "20000" => "SuperSpeed+ (20 Gbps)".to_string(),
            other => format!("{other} Mbps"),
        }
    }

    /// Walk `path` upward through the sysfs hierarchy to find the USB device
    /// directory — identified by the presence of an `idVendor` attribute file.
    ///
    /// Returns `None` if the block device is not USB-attached.
    pub(super) fn find_usb_sysfs_dir(path: &Path) -> Option<PathBuf> {
        let mut current = path.to_path_buf();
        loop {
            if current.join("idVendor").exists() {
                return Some(current);
            }
            if current == Path::new("/sys/devices") || current == Path::new("/sys") {
                return None;
            }
            match current.parent() {
                Some(p) if p != current => current = p.to_path_buf(),
                _ => return None,
            }
        }
    }

    /// Build a [`UsbInfo`] by reading sysfs attribute files from the USB
    /// device directory (the one containing `idVendor`).
    ///
    /// All files are world-readable — no root or udev rule required.
    pub(super) fn read_usb_info_from_sysfs(usb_dir: &Path) -> UsbInfo {
        let vendor_id = read_sysfs_str(&usb_dir.join("idVendor"))
            .and_then(|s| parse_hex_u16(&s))
            .unwrap_or(0);

        let product_id = read_sysfs_str(&usb_dir.join("idProduct"))
            .and_then(|s| parse_hex_u16(&s))
            .unwrap_or(0);

        let manufacturer = read_sysfs_str(&usb_dir.join("manufacturer"));
        let product = read_sysfs_str(&usb_dir.join("product"));
        let serial = read_sysfs_str(&usb_dir.join("serial"));
        let speed = read_sysfs_str(&usb_dir.join("speed")).map(|s| sysfs_speed_string(&s));

        UsbInfo {
            vendor_id,
            product_id,
            manufacturer,
            product,
            serial,
            speed,
        }
    }
}

// ---------------------------------------------------------------------------
// macOS — pure parsing helpers
//
// These functions are pure string transforms with no OS calls. They are
// compiled on macOS (for production use) and on all platforms under `test`
// (so the Linux CI runner can execute the unit tests). The `#[cfg]` guard
// keeps the dead-code lint quiet in non-macOS release builds.
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "macos", test))]
/// Parsed entry from `diskutil info -plist`.
#[derive(Debug, Default)]
pub(crate) struct MacDiskInfo {
    pub(crate) whole_disk: bool,
    pub(crate) removable: bool,
    pub(crate) size_bytes: u64,
    pub(crate) read_only: bool,
    pub(crate) mount_point: Option<String>,
    pub(crate) usb_vendor_id: Option<u16>,
    pub(crate) usb_product_id: Option<u16>,
    pub(crate) usb_serial: Option<String>,
}

#[cfg(any(target_os = "macos", test))]
/// A USB device entry parsed from `system_profiler SPUSBDataType -json`.
#[derive(Debug, Default)]
pub(crate) struct SpUsbDevice {
    pub(crate) vendor_id: Option<u16>,
    pub(crate) product_id: Option<u16>,
    pub(crate) serial: Option<String>,
    pub(crate) manufacturer: Option<String>,
    pub(crate) product: Option<String>,
    pub(crate) speed: Option<String>,
}

#[cfg(any(target_os = "macos", test))]
mod macos_parse {
    use super::*;

    /// Find the best-matching system_profiler device by VID + PID + serial.
    pub(super) fn find_sp_device<'a>(
        devices: &'a [SpUsbDevice],
        vid: Option<u16>,
        pid: Option<u16>,
        serial: Option<&str>,
    ) -> Option<&'a SpUsbDevice> {
        let (v, p) = (vid?, pid?);

        // 1. VID + PID + serial (most specific).
        if let Some(s) = serial
            && let Some(dev) = devices.iter().find(|dev| {
                dev.vendor_id == Some(v)
                    && dev.product_id == Some(p)
                    && dev.serial.as_deref() == Some(s)
            })
        {
            return Some(dev);
        }

        // 2. VID + PID only.
        devices
            .iter()
            .find(|dev| dev.vendor_id == Some(v) && dev.product_id == Some(p))
    }

    /// Parse `system_profiler SPUSBDataType -json` output.
    ///
    /// Scans every `_items` array in the document recursively, extracting each
    /// array element that looks like a USB device (has `vendor_id` or
    /// `product_id`). Hub/controller wrapper objects that only contain
    /// `_items` sub-arrays are not emitted as devices themselves.
    pub(super) fn parse_system_profiler_json(json: &str) -> Vec<SpUsbDevice> {
        let mut devices = Vec::new();
        collect_items_arrays(json, &mut devices);
        devices
    }

    /// Find every `_items` array in `json` and collect device objects from it.
    /// Recurses into nested `_items` arrays (hubs containing hubs).
    fn collect_items_arrays(json: &str, out: &mut Vec<SpUsbDevice>) {
        let mut remaining = json;
        while let Some(pos) = remaining.find("\"_items\"") {
            remaining = &remaining[pos + "\"_items\"".len()..];

            let after_colon = match remaining.find('[') {
                Some(p) => &remaining[p + 1..],
                None => continue,
            };

            let array_content = extract_json_array(after_colon);

            let mut arr = array_content;
            while let Some(brace) = arr.find('{') {
                arr = &arr[brace + 1..];
                let block = extract_json_object(arr);

                if block.contains("\"vendor_id\"") || block.contains("\"product_id\"") {
                    let dev = parse_sp_device_block(block);
                    if dev.vendor_id.is_some() || dev.product_id.is_some() {
                        out.push(dev);
                    }
                }

                if block.contains("\"_items\"") {
                    collect_items_arrays(block, out);
                }

                arr = &arr[block.len()..];
            }
        }
    }

    /// Extract the text of a JSON array starting just after its opening `[`.
    fn extract_json_array(s: &str) -> &str {
        let mut depth = 1usize;
        let mut idx = 0;
        for (i, ch) in s.char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        idx = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        &s[..idx]
    }

    /// Extract the text of a JSON object starting just after its opening `{`.
    fn extract_json_object(s: &str) -> &str {
        let mut depth = 1usize;
        let mut idx = 0;
        for (i, ch) in s.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        idx = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        &s[..idx]
    }

    /// Parse a single USB device JSON object block (content between `{` and `}`).
    pub(super) fn parse_sp_device_block(block: &str) -> SpUsbDevice {
        SpUsbDevice {
            vendor_id: json_str_value(block, "vendor_id").and_then(|s| parse_sp_hex_id(&s)),
            product_id: json_str_value(block, "product_id").and_then(|s| parse_sp_hex_id(&s)),
            serial: json_str_value(block, "serial_num"),
            manufacturer: json_str_value(block, "manufacturer"),
            product: json_str_value(block, "_name"),
            speed: json_str_value(block, "device_speed").map(|s| sp_speed_string(&s)),
        }
    }

    /// Extract the string value for a JSON key from a raw JSON object block.
    pub(super) fn json_str_value(block: &str, key: &str) -> Option<String> {
        let needle = format!("\"{key}\"");
        let pos = block.find(&needle)?;
        let after_key = &block[pos + needle.len()..];
        let colon = after_key.find(':')?;
        let after_colon = after_key[colon + 1..].trim_start();
        if let Some(inner) = after_colon.strip_prefix('"') {
            let end = inner.find('"')?;
            Some(inner[..end].to_string())
        } else {
            None
        }
    }

    /// Parse a system_profiler hex ID string like `"0x0781"` or `"0781"` to u16.
    pub(super) fn parse_sp_hex_id(s: &str) -> Option<u16> {
        u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
    }

    /// Convert a system_profiler speed string to a human-readable label.
    pub(super) fn sp_speed_string(raw: &str) -> String {
        match raw.trim() {
            "low_speed" => "Low Speed (1.5 Mbps)".to_string(),
            "full_speed" => "Full Speed (12 Mbps)".to_string(),
            "high_speed" => "High Speed (480 Mbps)".to_string(),
            "super_speed" => "SuperSpeed (5 Gbps)".to_string(),
            "super_speed_plus" => "SuperSpeed+ (10 Gbps)".to_string(),
            other => other.to_string(),
        }
    }

    /// Extract a string array value for `key` from an Apple XML plist.
    pub(super) fn parse_plist_string_array(plist: &str, key: &str) -> Vec<String> {
        let key_tag = format!("<key>{key}</key>");
        let Some(key_pos) = plist.find(&key_tag) else {
            return Vec::new();
        };
        let after_key = &plist[key_pos + key_tag.len()..];
        let Some(array_start) = after_key.find("<array>") else {
            return Vec::new();
        };
        let after_array = &after_key[array_start + "<array>".len()..];
        let Some(array_end) = after_array.find("</array>") else {
            return Vec::new();
        };
        let array_content = &after_array[..array_end];

        let mut results = Vec::new();
        let mut remaining = array_content;
        while let Some(s) = remaining.find("<string>") {
            remaining = &remaining[s + "<string>".len()..];
            if let Some(e) = remaining.find("</string>") {
                results.push(remaining[..e].trim().to_string());
                remaining = &remaining[e + "</string>".len()..];
            } else {
                break;
            }
        }
        results
    }

    /// Parse `diskutil info -plist` output for a single disk.
    pub(super) fn parse_disk_info_plist(plist: &str, _bsd_name: &str) -> Option<MacDiskInfo> {
        let mut info = MacDiskInfo::default();
        let mut cursor = plist;

        while let Some(key_start) = cursor.find("<key>") {
            cursor = &cursor[key_start + "<key>".len()..];
            let key_end = cursor.find("</key>")?;
            let key = cursor[..key_end].trim();
            cursor = &cursor[key_end + "</key>".len()..];

            let value_start = cursor.find('<').unwrap_or(cursor.len());
            let value_section = cursor[value_start..].trim_start();

            match key {
                "WholeDisk" => {
                    info.whole_disk = value_section.starts_with("<true/>");
                }
                "Ejectable" | "Removable" | "RemovableMedia" | "RemovableMediaOrExternalDevice"
                    if value_section.starts_with("<true/>") =>
                {
                    info.removable = true;
                }
                "ReadOnly" => {
                    info.read_only = value_section.starts_with("<true/>");
                }
                "TotalSize" | "DiskSize" if info.size_bytes == 0 => {
                    if let Some(v) = extract_integer(value_section) {
                        info.size_bytes = v;
                    }
                }
                "MountPoint" => {
                    if let Some(v) = extract_string(value_section)
                        && !v.is_empty()
                    {
                        info.mount_point = Some(v);
                    }
                }
                "USBVendorID" => {
                    if let Some(v) = extract_integer(value_section) {
                        info.usb_vendor_id = Some(v as u16);
                    }
                }
                "USBProductID" => {
                    if let Some(v) = extract_integer(value_section) {
                        info.usb_product_id = Some(v as u16);
                    }
                }
                "USBSerialNumber" => {
                    if let Some(v) = extract_string(value_section)
                        && !v.is_empty()
                    {
                        info.usb_serial = Some(v);
                    }
                }
                _ => {}
            }

            cursor = advance_past_value(cursor);
        }

        if info.size_bytes == 0 {
            return None;
        }
        Some(info)
    }

    fn advance_past_value(cursor: &str) -> &str {
        let s = cursor.trim_start();
        if let Some(rest) = s
            .strip_prefix("<true/>")
            .or_else(|| s.strip_prefix("<false/>"))
        {
            return rest;
        }
        let tag_end = match s.find('>') {
            Some(p) => p,
            None => return "",
        };
        let tag_name_start = match s.find('<') {
            Some(p) => p + 1,
            None => return "",
        };
        if tag_name_start >= tag_end {
            return "";
        }
        let tag_name = &s[tag_name_start..tag_end];
        let close_tag = format!("</{tag_name}>");
        if let Some(pos) = cursor.find(&close_tag) {
            &cursor[pos + close_tag.len()..]
        } else {
            ""
        }
    }

    pub(super) fn extract_integer(s: &str) -> Option<u64> {
        for tag in &["<integer>", "<real>"] {
            if let Some(start) = s.find(tag) {
                let after = &s[start + tag.len()..];
                let close = tag.replace('<', "</");
                if let Some(end) = after.find(&close) {
                    let text = after[..end].trim();
                    let int_part = text.split('.').next().unwrap_or(text);
                    if let Ok(v) = int_part.parse::<u64>() {
                        return Some(v);
                    }
                }
            }
        }
        None
    }

    pub(super) fn extract_string(s: &str) -> Option<String> {
        let start = s.find("<string>")? + "<string>".len();
        let end = s[start..].find("</string>")?;
        Some(s[start..start + end].trim().to_string())
    }
}

// ---------------------------------------------------------------------------
// macOS implementation — OS-dependent portion (shells out to diskutil /
// system_profiler). Gated on target_os so it only compiles on macOS.
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos {
    use super::macos_parse::*;
    use super::*;

    pub(super) fn enumerate() -> Vec<DriveInfo> {
        let whole_disks = list_external_disks();
        if whole_disks.is_empty() {
            return Vec::new();
        }

        let sp_devices = query_system_profiler();

        let mut drives = Vec::new();

        for bsd_name in &whole_disks {
            let Some(info) = disk_info(bsd_name) else {
                continue;
            };

            if !info.whole_disk || !info.removable || info.size_bytes == 0 {
                continue;
            }

            let size_gb = info.size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

            let sp = find_sp_device(
                &sp_devices,
                info.usb_vendor_id,
                info.usb_product_id,
                info.usb_serial.as_deref(),
            );

            let usb_info = UsbInfo {
                vendor_id: info.usb_vendor_id.unwrap_or(0),
                product_id: info.usb_product_id.unwrap_or(0),
                manufacturer: sp.and_then(|d| d.manufacturer.clone()),
                product: sp.and_then(|d| d.product.clone()),
                serial: info.usb_serial.clone(),
                speed: sp.and_then(|d| d.speed.clone()),
            };

            let device_path = format!("/dev/r{bsd_name}");
            let mount_point = info
                .mount_point
                .clone()
                .unwrap_or_else(|| device_path.clone());

            let name = build_display_name(&usb_info, bsd_name);

            let drive = DriveInfo::with_constraints(
                name,
                mount_point,
                size_gb,
                device_path,
                false,
                info.read_only,
            )
            .with_usb_info(usb_info);

            drives.push(drive);
        }

        drives
    }

    fn list_external_disks() -> Vec<String> {
        let output = std::process::Command::new("diskutil")
            .args(["list", "-plist", "external"])
            .output();
        let Ok(out) = output else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        parse_plist_string_array(&text, "WholeDisks")
    }

    fn disk_info(bsd_name: &str) -> Option<MacDiskInfo> {
        let output = std::process::Command::new("diskutil")
            .args(["info", "-plist", &format!("/dev/{bsd_name}")])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        parse_disk_info_plist(&text, bsd_name)
    }

    fn query_system_profiler() -> Vec<SpUsbDevice> {
        let output = std::process::Command::new("system_profiler")
            .args(["SPUSBDataType", "-json"])
            .output();
        let Ok(out) = output else {
            return Vec::new();
        };
        let json = String::from_utf8_lossy(&out.stdout);
        parse_system_profiler_json(&json)
    }
}

// ---------------------------------------------------------------------------
// Windows — pure parsing helpers (compiled on Windows and for tests, so the
// Linux CI runner executes their unit tests)
// ---------------------------------------------------------------------------

/// A USB disk drive as Windows reports it (`Win32_DiskDrive`).
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WmicDisk {
    pub(crate) device_id: String,
    pub(crate) size_bytes: u64,
    pub(crate) model: String,
    pub(crate) serial: String,
    pub(crate) vendor_id: Option<u16>,
    pub(crate) product_id: Option<u16>,
}

#[cfg(any(target_os = "windows", test))]
mod windows_parse {
    use super::*;

    /// `true` for a `\\.\PhysicalDriveN` path. Windows itself reports the
    /// name in upper case (`\\.\PHYSICALDRIVE1`), so case is ignored.
    pub(super) fn is_physical_drive(device_id: &str) -> bool {
        device_id.to_ascii_lowercase().contains("physicaldrive")
    }

    /// Parse the JSON that
    /// `Get-CimInstance Win32_DiskDrive | Select-Object … | ConvertTo-Json`
    /// prints: one object for a single disk, an array for several, nothing
    /// for none. `Size` is a number in PowerShell 7 and may be a string.
    pub(super) fn parse_cim_json(json: &str) -> Vec<WmicDisk> {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(json.trim()) else {
            return Vec::new();
        };
        let items = match value {
            serde_json::Value::Array(items) => items,
            object @ serde_json::Value::Object(_) => vec![object],
            _ => return Vec::new(),
        };
        items
            .iter()
            .filter_map(|item| {
                let text = |key: &str| {
                    item.get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string()
                };
                let device_id = text("DeviceID");
                if !is_physical_drive(&device_id) {
                    return None;
                }
                let size_bytes = item
                    .get("Size")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))
                    .unwrap_or(0);
                let (vendor_id, product_id) = parse_vid_pid_from_pnp(&text("PNPDeviceID"));
                Some(WmicDisk {
                    device_id,
                    size_bytes,
                    model: text("Model"),
                    serial: text("SerialNumber"),
                    vendor_id,
                    product_id,
                })
            })
            .collect()
    }

    /// Parse wmic `/format:csv` output into `WmicDisk` entries (the fallback
    /// for Windows versions that still ship `wmic` but no usable PowerShell).
    ///
    /// Expected header + data format:
    /// ```text
    /// Node,DeviceID,Model,PNPDeviceID,SerialNumber,Size
    /// HOSTNAME,\\.\PhysicalDrive1,SanDisk Ultra,USB\VID_0781&PID_5581\AA0123,AA0123,32012804608
    /// ```
    pub(super) fn parse_wmic_csv(csv: &str) -> Vec<WmicDisk> {
        let mut lines = csv.lines().map(|l| l.trim()).filter(|l| !l.is_empty());

        let header = loop {
            match lines.next() {
                Some(h) if h.to_lowercase().contains("deviceid") => break h,
                Some(_) => continue,
                None => return Vec::new(),
            }
        };

        let cols: Vec<&str> = header.split(',').collect();
        let idx = |name: &str| -> Option<usize> {
            cols.iter()
                .position(|c| c.trim().to_lowercase() == name.to_lowercase())
        };

        let idx_device = idx("DeviceID");
        let idx_size = idx("Size");
        let idx_model = idx("Model");
        let idx_serial = idx("SerialNumber");
        let idx_pnp = idx("PNPDeviceID");

        let mut disks = Vec::new();

        for line in lines {
            let fields: Vec<&str> = line.split(',').collect();
            let get = |i: Option<usize>| -> &str {
                i.and_then(|i| fields.get(i).copied()).unwrap_or("").trim()
            };

            let device_id = get(idx_device);
            if !is_physical_drive(device_id) {
                continue;
            }

            let size_bytes = get(idx_size).parse::<u64>().unwrap_or(0);
            let (vendor_id, product_id) = parse_vid_pid_from_pnp(get(idx_pnp));

            disks.push(WmicDisk {
                device_id: device_id.to_string(),
                size_bytes,
                model: get(idx_model).to_string(),
                serial: get(idx_serial).to_string(),
                vendor_id,
                product_id,
            });
        }

        disks
    }

    /// Extract VID and PID from a Windows PNPDeviceID string.
    ///
    /// Format: `USB\VID_0781&PID_5581\AA01234567890`
    pub(super) fn parse_vid_pid_from_pnp(pnp: &str) -> (Option<u16>, Option<u16>) {
        let upper = pnp.to_uppercase();

        let vid = upper.find("VID_").and_then(|pos| {
            let hex = &upper[pos + 4..];
            let end = hex
                .find(|c: char| !c.is_ascii_hexdigit())
                .unwrap_or(hex.len());
            u16::from_str_radix(&hex[..end], 16).ok()
        });

        let pid = upper.find("PID_").and_then(|pos| {
            let hex = &upper[pos + 4..];
            let end = hex
                .find(|c: char| !c.is_ascii_hexdigit())
                .unwrap_or(hex.len());
            u16::from_str_radix(&hex[..end], 16).ok()
        });

        (vid, pid)
    }
}

// ---------------------------------------------------------------------------
// Windows implementation — OS-dependent portion.
// Gated on target_os so it only compiles on Windows.
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod windows {
    use super::windows_parse::*;
    use super::*;

    pub(super) fn enumerate() -> Vec<DriveInfo> {
        query_usb_disks()
            .iter()
            .filter(|disk| disk.size_bytes > 0)
            .map(|disk| {
                let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_string());
                let usb_info = UsbInfo {
                    vendor_id: disk.vendor_id.unwrap_or(0),
                    product_id: disk.product_id.unwrap_or(0),
                    manufacturer: None,
                    product: non_empty(&disk.model),
                    serial: non_empty(&disk.serial),
                    speed: None,
                };
                let short_name = disk
                    .device_id
                    .split('\\')
                    .next_back()
                    .unwrap_or(&disk.device_id);

                DriveInfo::with_constraints(
                    build_display_name(&usb_info, short_name),
                    disk.device_id.clone(),
                    disk.size_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                    disk.device_id.clone(),
                    false,
                    false,
                )
                .with_usb_info(usb_info)
            })
            .collect()
    }

    /// USB disks from CIM through PowerShell; `wmic` (removed from current
    /// Windows 11) is only tried when PowerShell cannot be run.
    fn query_usb_disks() -> Vec<WmicDisk> {
        let powershell = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Get-CimInstance Win32_DiskDrive -Filter \"InterfaceType='USB'\" | \
                 Select-Object DeviceID,Size,Model,SerialNumber,PNPDeviceID | \
                 ConvertTo-Json -Compress",
            ])
            .output();
        if let Ok(out) = powershell
            && out.status.success()
        {
            return parse_cim_json(&String::from_utf8_lossy(&out.stdout));
        }

        std::process::Command::new("wmic")
            .args([
                "diskdrive",
                "where",
                "InterfaceType=\"USB\"",
                "get",
                "DeviceID,Size,Model,SerialNumber,PNPDeviceID",
                "/format:csv",
            ])
            .output()
            .map(|out| parse_wmic_csv(&String::from_utf8_lossy(&out.stdout)))
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "drive_detection_tests.rs"]
mod tests;
