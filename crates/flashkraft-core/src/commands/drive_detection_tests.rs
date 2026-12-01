//! Unit tests of [`super`] (`drive_detection.rs`).

use super::macos_parse::*;
use super::windows_parse::*;
use super::*;

#[cfg(target_os = "linux")]
use std::path::Path;

// ── Linux helpers ─────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
macro_rules! skip_device_tests {
    ($( $name:ident : $device:literal => $expected:expr ),+ $(,)?) => {
        $(
            #[cfg(target_os = "linux")]
            #[test]
            fn $name() {
                assert_eq!(linux::should_skip_device($device), $expected,
                    "should_skip_device({:?}) should be {}", $device, $expected);
            }
        )+
    };
}

#[cfg(target_os = "linux")]
skip_device_tests! {
    test_skip_loop_devices_loop0:  "loop0"  => true,
    test_skip_loop_devices_loop1:  "loop1"  => true,
    test_skip_nvme_devices:        "nvme0n1" => true,
    test_skip_ram_devices:         "ram0"   => true,
    test_skip_dm_devices:          "dm-0"   => true,
    test_skip_optical_drives:      "sr0"    => true,
    test_skip_empty_name:          ""       => true,
    test_allow_sata_usb_sda:       "sda"    => false,
    test_allow_sata_usb_sdb:       "sdb"    => false,
    test_allow_sata_usb_sdc:       "sdc"    => false,
    test_skip_md_arrays:           "md0"    => true,
    test_skip_emmc_boot_partition: "mmcblk0boot0" => true,
    test_skip_emmc_rpmb_partition: "mmcblk0rpmb"  => true,
    test_mmcblk_is_decided_by_card_type: "mmcblk0" => false,
}

#[cfg(target_os = "linux")]
#[test]
fn test_read_sysfs_u64_valid() {
    let path = std::env::temp_dir().join("fk_sysfs_u64_test.txt");
    std::fs::write(&path, "1953525168\n").unwrap();
    assert_eq!(linux::read_sysfs_u64(&path), Some(1953525168u64));
    let _ = std::fs::remove_file(path);
}

#[cfg(target_os = "linux")]
#[test]
fn test_read_sysfs_u64_invalid() {
    let path = std::env::temp_dir().join("fk_sysfs_invalid.txt");
    std::fs::write(&path, "not_a_number\n").unwrap();
    assert_eq!(linux::read_sysfs_u64(&path), None);
    let _ = std::fs::remove_file(path);
}

#[cfg(target_os = "linux")]
#[test]
fn test_read_sysfs_u64_missing_file() {
    assert_eq!(
        linux::read_sysfs_u64(Path::new("/nonexistent/sysfs/file")),
        None
    );
}

#[cfg(target_os = "linux")]
#[test]
fn test_find_usb_sysfs_dir_stops_at_sys_root() {
    assert!(linux::find_usb_sysfs_dir(Path::new("/sys")).is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn test_find_usb_sysfs_dir_no_id_vendor_in_tmp() {
    // A plain temp dir has no idVendor — should return None.
    let dir = std::env::temp_dir().join("fk_no_id_vendor");
    std::fs::create_dir_all(&dir).unwrap();
    assert!(linux::find_usb_sysfs_dir(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn test_find_usb_sysfs_dir_finds_id_vendor_in_dir() {
    let dir = std::env::temp_dir().join("fk_usb_test_direct");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("idVendor"), "0781\n").unwrap();
    assert_eq!(linux::find_usb_sysfs_dir(&dir), Some(dir.clone()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn test_find_usb_sysfs_dir_finds_id_vendor_in_parent() {
    // Simulate: usb_dev_dir/idVendor exists, block device is a child subdir.
    let base = std::env::temp_dir().join("fk_usb_test_parent");
    let child = base.join("child_block");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(base.join("idVendor"), "0781\n").unwrap();
    assert_eq!(linux::find_usb_sysfs_dir(&child), Some(base.clone()));
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(target_os = "linux")]
#[test]
fn test_read_usb_info_from_sysfs_all_fields() {
    let dir = std::env::temp_dir().join("fk_usb_info_all");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("idVendor"), "0781\n").unwrap();
    std::fs::write(dir.join("idProduct"), "5581\n").unwrap();
    std::fs::write(dir.join("manufacturer"), "SanDisk\n").unwrap();
    std::fs::write(dir.join("product"), "Ultra\n").unwrap();
    std::fs::write(dir.join("serial"), "SN123\n").unwrap();
    std::fs::write(dir.join("speed"), "5000\n").unwrap();

    let info = linux::read_usb_info_from_sysfs(&dir);
    assert_eq!(info.vendor_id, 0x0781);
    assert_eq!(info.product_id, 0x5581);
    assert_eq!(info.manufacturer.as_deref(), Some("SanDisk"));
    assert_eq!(info.product.as_deref(), Some("Ultra"));
    assert_eq!(info.serial.as_deref(), Some("SN123"));
    assert_eq!(info.speed.as_deref(), Some("SuperSpeed (5 Gbps)"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn test_read_usb_info_from_sysfs_missing_optional_fields() {
    // Only vendor/product IDs present; strings and speed are absent.
    let dir = std::env::temp_dir().join("fk_usb_info_minimal");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("idVendor"), "1234\n").unwrap();
    std::fs::write(dir.join("idProduct"), "abcd\n").unwrap();

    let info = linux::read_usb_info_from_sysfs(&dir);
    assert_eq!(info.vendor_id, 0x1234);
    assert_eq!(info.product_id, 0xabcd);
    assert!(info.manufacturer.is_none());
    assert!(info.product.is_none());
    assert!(info.serial.is_none());
    assert!(info.speed.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn test_read_usb_info_from_sysfs_empty_string_fields() {
    // Files exist but contain only whitespace — should be treated as None.
    let dir = std::env::temp_dir().join("fk_usb_info_empty_str");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("idVendor"), "0781\n").unwrap();
    std::fs::write(dir.join("idProduct"), "5581\n").unwrap();
    std::fs::write(dir.join("manufacturer"), "   \n").unwrap();
    std::fs::write(dir.join("product"), "\n").unwrap();

    let info = linux::read_usb_info_from_sysfs(&dir);
    assert!(info.manufacturer.is_none());
    assert!(info.product.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn test_sysfs_speed_all_variants() {
    // Verify all known speed strings round-trip correctly.
    assert_eq!(linux::sysfs_speed_string("1.5"), "Low Speed (1.5 Mbps)");
    assert_eq!(linux::sysfs_speed_string("12"), "Full Speed (12 Mbps)");
    assert_eq!(linux::sysfs_speed_string("480"), "High Speed (480 Mbps)");
    assert_eq!(linux::sysfs_speed_string("5000"), "SuperSpeed (5 Gbps)");
    assert_eq!(linux::sysfs_speed_string("10000"), "SuperSpeed+ (10 Gbps)");
    assert_eq!(linux::sysfs_speed_string("20000"), "SuperSpeed+ (20 Gbps)");
    assert_eq!(linux::sysfs_speed_string("999"), "999 Mbps");
}

#[cfg(target_os = "linux")]
#[test]
fn test_sysfs_speed_trims_whitespace() {
    assert_eq!(
        linux::sysfs_speed_string("  480  "),
        "High Speed (480 Mbps)"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn test_parse_hex_u16_bare() {
    assert_eq!(linux::parse_hex_u16("0781"), Some(0x0781));
}

#[cfg(target_os = "linux")]
#[test]
fn test_parse_hex_u16_with_prefix() {
    assert_eq!(linux::parse_hex_u16("0x5581"), Some(0x5581));
}

#[cfg(target_os = "linux")]
#[test]
fn test_parse_hex_u16_overflow() {
    // 0x10000 does not fit in u16
    assert!(linux::parse_hex_u16("10000").is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn test_parse_hex_u16_invalid() {
    assert!(linux::parse_hex_u16("zzzz").is_none());
    assert!(linux::parse_hex_u16("").is_none());
}

// ── Linux enumeration over a made-up sysfs tree ──────────────────────────

/// Builds `<root>/block/<name>` → `<root>/devices/…/block/<name>` the way
/// the kernel lays sysfs out.
#[cfg(target_os = "linux")]
struct FakeSysfs {
    root: tempfile::TempDir,
}

#[cfg(target_os = "linux")]
impl FakeSysfs {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("block")).unwrap();
        Self { root }
    }
    fn block_root(&self) -> std::path::PathBuf {
        self.root.path().join("block")
    }
    /// Add a disk under `bus` (a path below `devices/`), `size` in sectors.
    fn disk(&self, bus: &str, name: &str, size: u64) -> std::path::PathBuf {
        let dir = self
            .root
            .path()
            .join("devices")
            .join(bus)
            .join("block")
            .join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("size"), format!("{size}\n")).unwrap();
        std::fs::write(dir.join("ro"), "0\n").unwrap();
        std::os::unix::fs::symlink(&dir, self.block_root().join(name)).unwrap();
        dir
    }
    fn usb_disk(&self, port: &str, name: &str, size: u64) -> std::path::PathBuf {
        let usb = self.root.path().join("devices/usb1").join(port);
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(usb.join("idVendor"), "0781\n").unwrap();
        std::fs::write(usb.join("idProduct"), "5581\n").unwrap();
        std::fs::write(usb.join("product"), "Ultra\n").unwrap();
        std::fs::write(usb.join("serial"), format!("SER-{name}\n")).unwrap();
        self.disk(&format!("usb1/{port}/host0"), name, size)
    }
    fn mmc(&self, name: &str, kind: &str, size: u64) -> std::path::PathBuf {
        let dir = self.disk("platform/mmc0", name, size);
        std::fs::create_dir_all(dir.join("device")).unwrap();
        std::fs::write(dir.join("device/type"), format!("{kind}\n")).unwrap();
        std::fs::write(dir.join("device/name"), "SD64G\n").unwrap();
        dir
    }
    fn partition(disk: &Path, name: &str) -> std::path::PathBuf {
        let dir = disk.join(name);
        std::fs::create_dir_all(dir.join("holders")).unwrap();
        std::fs::write(dir.join("partition"), "1\n").unwrap();
        dir
    }
    fn drives(&self, mounts: &str, swaps: &str) -> Vec<DriveInfo> {
        let mut d = linux::enumerate_in(&self.block_root(), &crate::mounts::parse(mounts), swaps);
        d.sort_by(|a, b| a.device_path.cmp(&b.device_path));
        d
    }
}

#[cfg(target_os = "linux")]
#[test]
fn enumerate_offers_usb_disks_and_sd_cards_only() {
    let fs = FakeSysfs::new();
    fs.usb_disk("1-1", "sdb", 2 * 1024 * 1024 * 2); // 2 GiB
    fs.disk("pci0000:00/ata1", "sda", 1 << 30); // internal SATA
    fs.mmc("mmcblk0", "SD", 1 << 20);
    fs.mmc("mmcblk1", "MMC", 1 << 20); // soldered eMMC
    fs.usb_disk("1-2", "sdc", 0); // card reader without a card

    let drives = fs.drives("", "");
    let paths: Vec<_> = drives.iter().map(|d| d.device_path.as_str()).collect();
    assert_eq!(paths, ["/dev/mmcblk0", "/dev/sdb"]);

    let sd = &drives[0];
    assert_eq!(sd.name, "SD card SD64G (mmcblk0)");
    assert!(sd.usb_info.is_none());

    let usb = &drives[1];
    assert_eq!(usb.name, "Ultra (sdb)");
    assert_eq!(usb.size_gb, 2.0);
    assert_eq!(
        usb.usb_info.as_ref().unwrap().serial.as_deref(),
        Some("SER-sdb")
    );
    assert!(!usb.is_system && !usb.is_read_only);
    assert_eq!(usb.mount_point, "/dev/sdb", "not mounted: the device path");
}

#[cfg(target_os = "linux")]
#[test]
fn enumerate_decodes_mount_points_with_spaces() {
    let fs = FakeSysfs::new();
    fs.usb_disk("1-1", "sdb", 4096);
    let drives = fs.drives("/dev/sdb1 /media/me/My\\040Stick vfat rw 0 0\n", "");
    assert_eq!(drives[0].mount_point, "/media/me/My Stick");
    assert!(!drives[0].is_system);
}

#[cfg(target_os = "linux")]
#[test]
fn enumerate_marks_read_only_media() {
    let fs = FakeSysfs::new();
    let dir = fs.usb_disk("1-1", "sdb", 4096);
    std::fs::write(dir.join("ro"), "1\n").unwrap();
    assert!(fs.drives("", "")[0].is_read_only);
}

#[cfg(target_os = "linux")]
#[test]
fn a_disk_the_system_runs_from_is_a_system_drive() {
    for mounts in [
        "/dev/sdb2 / ext4 rw 0 0\n",
        "/dev/sdb1 /boot/efi vfat rw 0 0\n",
        "/dev/sdb3 /home ext4 rw 0 0\n",
        "/dev/sdb /var ext4 rw 0 0\n",
        "/dev/sdb1 /nix/store ext4 ro 0 0\n",
    ] {
        let fs = FakeSysfs::new();
        fs.usb_disk("1-1", "sdb", 4096);
        assert!(fs.drives(mounts, "")[0].is_system, "{mounts}");
    }
    // somebody else's root, and an ordinary data mount
    for mounts in [
        "/dev/sdc2 / ext4 rw 0 0\n",
        "/dev/sdb1 /media/usb vfat rw 0 0\n",
    ] {
        let fs = FakeSysfs::new();
        fs.usb_disk("1-1", "sdb", 4096);
        assert!(!fs.drives(mounts, "")[0].is_system, "{mounts}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn swap_and_held_partitions_make_a_system_drive() {
    let swaps = "Filename Type Size Used Priority\n/dev/sdb2 partition 8388604 0 -2\n";
    let fs = FakeSysfs::new();
    fs.usb_disk("1-1", "sdb", 4096);
    assert!(fs.drives("", swaps)[0].is_system, "active swap");
    assert!(!fs.drives("", "/dev/sdc2 partition 1 0 -2\n")[0].is_system);

    // LUKS/LVM: the partition is held by a dm device and mounted nowhere.
    let fs = FakeSysfs::new();
    let disk = fs.usb_disk("1-1", "sdb", 4096);
    let part = FakeSysfs::partition(&disk, "sdb3");
    assert!(!fs.drives("", "")[0].is_system, "empty holders directory");
    std::fs::create_dir(part.join("holders/dm-0")).unwrap();
    assert!(fs.drives("/dev/mapper/root / ext4 rw 0 0\n", "")[0].is_system);
}

#[cfg(target_os = "linux")]
#[test]
fn enumerate_of_a_missing_directory_is_empty() {
    let none = linux::enumerate_in(Path::new("/nonexistent/sys/block"), &[], "");
    assert!(none.is_empty());
}

// ── macOS system_profiler parser ─────────────────────────────────────────

#[test]
fn test_parse_system_profiler_single_device() {
    let json = r#"{
  "SPUSBDataType": [
{
  "_items": [
    {
      "_name": "Ultra",
      "manufacturer": "SanDisk",
      "vendor_id": "0x0781",
      "product_id": "0x5581",
      "serial_num": "AA01234567890",
      "device_speed": "high_speed"
    }
  ]
}
  ]
}"#;
    let devices = parse_system_profiler_json(json);
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].vendor_id, Some(0x0781));
    assert_eq!(devices[0].product_id, Some(0x5581));
    assert_eq!(devices[0].serial.as_deref(), Some("AA01234567890"));
    assert_eq!(devices[0].manufacturer.as_deref(), Some("SanDisk"));
    assert_eq!(devices[0].product.as_deref(), Some("Ultra"));
    assert_eq!(devices[0].speed.as_deref(), Some("High Speed (480 Mbps)"));
}

#[test]
fn test_parse_system_profiler_multiple_devices() {
    let json = r#"{
  "SPUSBDataType": [
{
  "_items": [
    {
      "_name": "Ultra",
      "vendor_id": "0x0781",
      "product_id": "0x5581",
      "serial_num": "SN001"
    },
    {
      "_name": "DataTraveler",
      "vendor_id": "0x0951",
      "product_id": "0x1666",
      "serial_num": "SN002"
    }
  ]
}
  ]
}"#;
    let devices = parse_system_profiler_json(json);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].vendor_id, Some(0x0781));
    assert_eq!(devices[1].vendor_id, Some(0x0951));
}

#[test]
fn test_parse_system_profiler_empty_items() {
    let json = r#"{"SPUSBDataType": [{"_items": []}]}"#;
    let devices = parse_system_profiler_json(json);
    assert!(devices.is_empty());
}

#[test]
fn test_parse_system_profiler_no_usb_data() {
    let json = r#"{"SPUSBDataType": []}"#;
    let devices = parse_system_profiler_json(json);
    assert!(devices.is_empty());
}

#[test]
fn test_parse_sp_hex_id_with_prefix() {
    assert_eq!(parse_sp_hex_id("0x0781"), Some(0x0781));
}

#[test]
fn test_parse_sp_hex_id_bare() {
    assert_eq!(parse_sp_hex_id("0781"), Some(0x0781));
}

#[test]
fn test_parse_sp_hex_id_invalid() {
    assert!(parse_sp_hex_id("zzzz").is_none());
    assert!(parse_sp_hex_id("").is_none());
}

#[test]
fn test_sp_speed_string_all_variants() {
    assert_eq!(sp_speed_string("low_speed"), "Low Speed (1.5 Mbps)");
    assert_eq!(sp_speed_string("full_speed"), "Full Speed (12 Mbps)");
    assert_eq!(sp_speed_string("high_speed"), "High Speed (480 Mbps)");
    assert_eq!(sp_speed_string("super_speed"), "SuperSpeed (5 Gbps)");
    assert_eq!(sp_speed_string("super_speed_plus"), "SuperSpeed+ (10 Gbps)");
    // Unknown variant passes through unchanged.
    assert_eq!(sp_speed_string("warp_speed"), "warp_speed");
}

#[test]
fn test_find_sp_device_by_vid_pid_serial() {
    let devices = vec![
        SpUsbDevice {
            vendor_id: Some(0x0781),
            product_id: Some(0x5581),
            serial: Some("SN001".to_string()),
            manufacturer: Some("SanDisk".to_string()),
            product: Some("Ultra".to_string()),
            speed: None,
        },
        SpUsbDevice {
            vendor_id: Some(0x0951),
            product_id: Some(0x1666),
            serial: Some("SN002".to_string()),
            manufacturer: Some("Kingston".to_string()),
            product: Some("DataTraveler".to_string()),
            speed: None,
        },
    ];

    let found = find_sp_device(&devices, Some(0x0781), Some(0x5581), Some("SN001"));
    assert!(found.is_some());
    assert_eq!(found.unwrap().manufacturer.as_deref(), Some("SanDisk"));
}

#[test]
fn test_find_sp_device_by_vid_pid_only() {
    let devices = vec![SpUsbDevice {
        vendor_id: Some(0x0781),
        product_id: Some(0x5581),
        serial: None,
        manufacturer: Some("SanDisk".to_string()),
        product: Some("Ultra".to_string()),
        speed: None,
    }];

    // No serial provided — should still match on VID+PID.
    let found = find_sp_device(&devices, Some(0x0781), Some(0x5581), None);
    assert!(found.is_some());
}

#[test]
fn test_find_sp_device_wrong_serial_falls_back_to_vid_pid() {
    let devices = vec![SpUsbDevice {
        vendor_id: Some(0x0781),
        product_id: Some(0x5581),
        serial: Some("CORRECT".to_string()),
        manufacturer: Some("SanDisk".to_string()),
        product: Some("Ultra".to_string()),
        speed: None,
    }];

    // Wrong serial but same VID+PID → falls through to VID+PID match.
    let found = find_sp_device(&devices, Some(0x0781), Some(0x5581), Some("WRONG"));
    assert!(found.is_some());
}

#[test]
fn test_find_sp_device_no_match() {
    let devices = vec![SpUsbDevice {
        vendor_id: Some(0x0781),
        product_id: Some(0x5581),
        serial: None,
        manufacturer: None,
        product: None,
        speed: None,
    }];

    // Different VID/PID — must not match.
    let found = find_sp_device(&devices, Some(0x1234), Some(0xabcd), None);
    assert!(found.is_none());
}

#[test]
fn test_find_sp_device_none_vid_returns_none() {
    let devices = vec![SpUsbDevice {
        vendor_id: Some(0x0781),
        product_id: Some(0x5581),
        serial: None,
        manufacturer: None,
        product: None,
        speed: None,
    }];

    // vid=None means we cannot correlate — must return None.
    let found = find_sp_device(&devices, None, Some(0x5581), None);
    assert!(found.is_none());
}

#[test]
fn test_json_str_value_present() {
    let block = r#""manufacturer": "SanDisk", "product_id": "0x5581""#;
    assert_eq!(
        json_str_value(block, "manufacturer"),
        Some("SanDisk".to_string())
    );
}

#[test]
fn test_json_str_value_missing_key() {
    let block = r#""other": "value""#;
    assert!(json_str_value(block, "manufacturer").is_none());
}

#[test]
fn test_json_str_value_non_string_value() {
    // Numeric value — not a quoted string, should return None.
    let block = r#""count": 42"#;
    assert!(json_str_value(block, "count").is_none());
}

// ── macOS plist parser (already inlined above) ────────────────────────────

#[test]
fn test_parse_plist_string_array_whole_disks() {
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "">
<plist version="1.0">
<dict>
<key>AllDisksAndPartitions</key>
<array/>
<key>WholeDisks</key>
<array>
    <string>disk2</string>
    <string>disk3</string>
</array>
</dict>
</plist>"#;
    let result = parse_plist_string_array(plist, "WholeDisks");
    assert_eq!(result, vec!["disk2", "disk3"]);
}

#[test]
fn test_parse_plist_string_array_missing_key() {
    let plist = "<plist><dict><key>Other</key><array/></dict></plist>";
    assert!(parse_plist_string_array(plist, "WholeDisks").is_empty());
}

#[test]
fn test_parse_disk_info_plist_whole_removable() {
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
<key>WholeDisk</key><true/>
<key>RemovableMediaOrExternalDevice</key><true/>
<key>ReadOnly</key><false/>
<key>TotalSize</key><integer>32017047552</integer>
<key>MountPoint</key><string>/Volumes/SANDISK</string>
<key>USBVendorID</key><integer>1921</integer>
<key>USBProductID</key><integer>21889</integer>
<key>USBSerialNumber</key><string>AA01234567890</string>
</dict>
</plist>"#;
    let info = parse_disk_info_plist(plist, "disk2").unwrap();
    assert!(info.whole_disk);
    assert!(info.removable);
    assert!(!info.read_only);
    assert_eq!(info.size_bytes, 32017047552);
    assert_eq!(info.mount_point.as_deref(), Some("/Volumes/SANDISK"));
    assert_eq!(info.usb_vendor_id, Some(1921));
    assert_eq!(info.usb_product_id, Some(21889));
    assert_eq!(info.usb_serial.as_deref(), Some("AA01234567890"));
}

#[test]
fn test_parse_disk_info_plist_not_whole_disk() {
    let plist = r#"<plist version="1.0"><dict>
        <key>WholeDisk</key><false/>
        <key>RemovableMediaOrExternalDevice</key><true/>
        <key>TotalSize</key><integer>16000000000</integer>
    </dict></plist>"#;
    let info = parse_disk_info_plist(plist, "disk2s1").unwrap();
    assert!(!info.whole_disk);
}

#[test]
fn test_parse_disk_info_plist_zero_size_returns_none() {
    let plist = r#"<plist version="1.0"><dict>
        <key>WholeDisk</key><true/>
        <key>TotalSize</key><integer>0</integer>
    </dict></plist>"#;
    assert!(parse_disk_info_plist(plist, "disk2").is_none());
}

#[test]
fn test_extract_integer_from_integer_tag() {
    assert_eq!(extract_integer("<integer>12345</integer>"), Some(12345));
}

#[test]
fn test_extract_integer_from_real_tag() {
    assert_eq!(
        extract_integer("<real>32017047552.0</real>"),
        Some(32017047552)
    );
}

#[test]
fn test_extract_string_tag() {
    assert_eq!(
        extract_string("<string>/Volumes/USB</string>"),
        Some("/Volumes/USB".to_string())
    );
}

// ── Windows wmic parser ───────────────────────────────────────────────────

#[test]
fn test_parse_wmic_csv_basic() {
    let csv = "\r\nNode,DeviceID,Model,PNPDeviceID,SerialNumber,Size\r\n\
        MYPC,\\\\.\\PhysicalDrive1,SanDisk Ultra,USB\\VID_0781&PID_5581\\AA0123,AA0123,32017047552\r\n";
    let disks = parse_wmic_csv(csv);
    assert_eq!(disks.len(), 1);
    assert!(disks[0].device_id.contains("PhysicalDrive1"));
    assert_eq!(disks[0].size_bytes, 32017047552);
    assert_eq!(disks[0].serial, "AA0123");
    assert_eq!(disks[0].vendor_id, Some(0x0781));
    assert_eq!(disks[0].product_id, Some(0x5581));
}

#[test]
fn test_parse_wmic_csv_multiple_disks() {
    let csv = "Node,DeviceID,Model,PNPDeviceID,SerialNumber,Size\r\n\
        PC,\\\\.\\PhysicalDrive1,SanDisk Ultra,USB\\VID_0781&PID_5581\\SN1,SN1,32017047552\r\n\
        PC,\\\\.\\PhysicalDrive2,Kingston DT,USB\\VID_0951&PID_1666\\SN2,SN2,16000000000\r\n";
    let disks = parse_wmic_csv(csv);
    assert_eq!(disks.len(), 2);
    assert_eq!(disks[0].vendor_id, Some(0x0781));
    assert_eq!(disks[1].vendor_id, Some(0x0951));
}

#[test]
fn test_parse_wmic_csv_zero_size_included() {
    // Zero-size entries are included by parse_wmic_csv; enumerate() filters them.
    let csv = "Node,DeviceID,Model,PNPDeviceID,SerialNumber,Size\r\n\
        PC,\\\\.\\PhysicalDrive1,Unknown,USB\\VID_1234&PID_5678\\SN,,0\r\n";
    let disks = parse_wmic_csv(csv);
    assert_eq!(disks.len(), 1);
    assert_eq!(disks[0].size_bytes, 0);
}

#[test]
fn test_parse_wmic_csv_empty() {
    assert!(parse_wmic_csv("").is_empty());
}

#[test]
fn test_parse_wmic_csv_header_only() {
    let csv = "Node,DeviceID,Model,PNPDeviceID,SerialNumber,Size\r\n";
    assert!(parse_wmic_csv(csv).is_empty());
}

#[test]
fn test_parse_wmic_csv_skips_non_physical() {
    let csv = "Node,DeviceID,Model,PNPDeviceID,SerialNumber,Size\r\n\
        MYPC,\\\\.\\CDROM0,Some CD Drive,,,\r\n";
    assert!(parse_wmic_csv(csv).is_empty());
}

#[test]
fn test_parse_wmic_csv_missing_pnp_column_still_parses() {
    // Older wmic versions may omit PNPDeviceID — VID/PID should be None.
    let csv = "Node,DeviceID,Model,SerialNumber,Size\r\n\
        PC,\\\\.\\PhysicalDrive1,SanDisk,SN1,32017047552\r\n";
    let disks = parse_wmic_csv(csv);
    assert_eq!(disks.len(), 1);
    assert_eq!(disks[0].vendor_id, None);
    assert_eq!(disks[0].product_id, None);
}

#[test]
fn test_parse_vid_pid_from_pnp_standard() {
    let (vid, pid) = parse_vid_pid_from_pnp("USB\\VID_0781&PID_5581\\AA01234567890");
    assert_eq!(vid, Some(0x0781));
    assert_eq!(pid, Some(0x5581));
}

#[test]
fn test_parse_vid_pid_from_pnp_lowercase() {
    // Windows PNPDeviceID is case-insensitive — we uppercase internally.
    let (vid, pid) = parse_vid_pid_from_pnp("usb\\vid_0781&pid_5581\\SN");
    assert_eq!(vid, Some(0x0781));
    assert_eq!(pid, Some(0x5581));
}

#[test]
fn test_parse_vid_pid_from_pnp_empty() {
    let (vid, pid) = parse_vid_pid_from_pnp("");
    assert_eq!(vid, None);
    assert_eq!(pid, None);
}

#[test]
fn test_parse_vid_pid_from_pnp_no_pid() {
    // Malformed: has VID but no PID.
    let (vid, pid) = parse_vid_pid_from_pnp("USB\\VID_0781\\SN");
    assert_eq!(vid, Some(0x0781));
    assert_eq!(pid, None);
}

#[test]
fn test_parse_vid_pid_from_pnp_no_vid() {
    // No VID at all.
    let (vid, pid) = parse_vid_pid_from_pnp("USB\\PID_5581\\SN");
    assert_eq!(vid, None);
    assert_eq!(pid, Some(0x5581));
}

#[test]
fn test_parse_vid_pid_from_pnp_non_usb_path() {
    // Non-USB PNP path — no VID/PID markers.
    let (vid, pid) = parse_vid_pid_from_pnp("SCSI\\DISK&VEN_WDC&PROD_WD10EZEX");
    assert_eq!(vid, None);
    assert_eq!(pid, None);
}

#[test]
fn test_parse_vid_pid_from_pnp_ffff_values() {
    let (vid, pid) = parse_vid_pid_from_pnp("USB\\VID_FFFF&PID_FFFF\\SN");
    assert_eq!(vid, Some(0xFFFF));
    assert_eq!(pid, Some(0xFFFF));
}

// ── Shared helpers ────────────────────────────────────────────────────────

#[test]
fn test_build_display_name_with_label() {
    let info = crate::domain::drive_info::UsbInfo {
        vendor_id: 0x0781,
        product_id: 0x5581,
        manufacturer: Some("SanDisk".into()),
        product: Some("Ultra".into()),
        serial: None,
        speed: None,
    };
    assert_eq!(build_display_name(&info, "sdb"), "SanDisk Ultra (sdb)");
}

#[test]
fn test_build_display_name_vid_pid_fallback() {
    let info = crate::domain::drive_info::UsbInfo {
        vendor_id: 0x1234,
        product_id: 0xabcd,
        manufacturer: None,
        product: None,
        serial: None,
        speed: None,
    };
    // VID:PID label → falls back to just dev_name
    assert_eq!(build_display_name(&info, "sdb"), "sdb");
}

#[test]
fn test_build_display_name_product_only() {
    let info = crate::domain::drive_info::UsbInfo {
        vendor_id: 0x0781,
        product_id: 0x5581,
        manufacturer: None,
        product: Some("Ultra".into()),
        serial: None,
        speed: None,
    };
    assert_eq!(build_display_name(&info, "sdb"), "Ultra (sdb)");
}

#[test]
fn test_load_drives_sync_returns_vec() {
    // Smoke test: must not panic and must return a Vec (possibly empty).
    let drives = load_drives_sync();
    let _ = drives;
}

// ── Windows CIM (PowerShell) JSON ────────────────────────────────────────

#[test]
fn cim_json_single_disk_is_an_object() {
    let json = r#"{"DeviceID":"\\\\.\\PHYSICALDRIVE1","Size":32012804608,"Model":"SanDisk Ultra USB Device","SerialNumber":" AA0123 ","PNPDeviceID":"USBSTOR\\DISK&VEN_SANDISK\\VID_0781&PID_5581"}"#;
    let disks = parse_cim_json(json);
    assert_eq!(disks.len(), 1);
    assert_eq!(disks[0].device_id, r"\\.\PHYSICALDRIVE1");
    assert_eq!(disks[0].size_bytes, 32012804608);
    assert_eq!(disks[0].model, "SanDisk Ultra USB Device");
    assert_eq!(disks[0].serial, "AA0123");
    assert_eq!(disks[0].vendor_id, Some(0x0781));
    assert_eq!(disks[0].product_id, Some(0x5581));
}

#[test]
fn cim_json_several_disks_are_an_array() {
    let json = r#"[{"DeviceID":"\\\\.\\PhysicalDrive1","Size":"1000","Model":"A","SerialNumber":null,"PNPDeviceID":null},
                   {"DeviceID":"\\\\.\\PhysicalDrive2","Size":2000,"Model":"B"},
                   {"DeviceID":"CDROM0","Size":5}]"#;
    let disks = parse_cim_json(json);
    assert_eq!(disks.len(), 2, "the non-disk entry is dropped");
    assert_eq!(disks[0].size_bytes, 1000, "a size given as text is read");
    assert_eq!(disks[0].serial, "");
    assert_eq!(disks[0].vendor_id, None);
    assert_eq!(disks[1].size_bytes, 2000);
}

#[test]
fn wmic_csv_accepts_the_upper_case_name_windows_prints() {
    let csv = "Node,DeviceID,Model,PNPDeviceID,SerialNumber,Size\n\
               PC,\\\\.\\PHYSICALDRIVE2,Stick,USB\\VID_0781&PID_5581\\X,X,1000\n";
    let disks = parse_wmic_csv(csv);
    assert_eq!(disks.len(), 1);
    assert_eq!(disks[0].device_id, r"\\.\PHYSICALDRIVE2");
}

#[test]
fn cim_json_nothing_or_garbage_is_no_disk() {
    for json in [
        "",
        "   ",
        "null",
        "42",
        "not json",
        "[]",
        "{}",
        r#"{"DeviceID":7}"#,
    ] {
        assert!(parse_cim_json(json).is_empty(), "{json:?}");
    }
}
