//! All Windows-specific raw-device operations are collected here.
//!
//! ## Privilege
//! The binary must be run as Administrator (the UAC manifest embedded by
//! `build.rs` ensures Windows prompts for elevation on launch).  Raw physical
//! drive access (`\\.\PhysicalDriveN`) and volume lock/dismount both require
//! the `SeManageVolumePrivilege` that is only present in an elevated token.
//!
//! ## Volume vs physical drive paths
//! - **Physical drive**: `\\.\PhysicalDrive0`, `\\.\PhysicalDrive1`, …
//!   Used for writing the image, flushing, and partition-table refresh.
//! - **Volume (drive letter)**: `\\.\C:`, `\\.\D:`, …
//!   Used for locking and dismounting before we write.

#![allow(unsafe_code, reason = "the Win32 volume and device API is FFI")]

// ── Win32 type aliases ────────────────────────────────────────────────────
// windows-sys uses raw C types; give them readable names.
use windows_sys::Win32::{
    Foundation::{CloseHandle, FALSE, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, GET_LENGTH_INFORMATION,
            IOCTL_DISK_GET_LENGTH_INFO, IOCTL_DISK_UPDATE_PROPERTIES,
        },
    },
};

// ── Helpers ───────────────────────────────────────────────────────────────

/// Encode a Rust `&str` as a null-terminated UTF-16 `Vec<u16>`.
fn to_wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Open a device path (`\\.\PhysicalDriveN` or `\\.\C:`) and return its
/// Win32 `HANDLE`.  The handle must be closed with `CloseHandle` when done.
///
/// `access` should be `GENERIC_READ`, `GENERIC_WRITE`, or both OR-ed.
fn open_device_handle(path: &str, access: u32) -> Result<HANDLE, String> {
    let wide = to_wide(path);
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_WRITE_THROUGH,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(format!(
            "Cannot open device '{}': {}",
            path,
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(handle)
    }
}

/// Issue a simple `DeviceIoControl` call with no input or output buffer.
///
/// Returns `Ok(())` on success, or an `Err` with the Win32 error message.
fn device_ioctl(handle: HANDLE, code: u32) -> Result<(), String> {
    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            code,
            std::ptr::null(), // no input buffer
            0,
            std::ptr::null_mut(), // no output buffer
            0,
            &mut bytes_returned,
            std::ptr::null_mut(), // synchronous (no OVERLAPPED)
        )
    };
    if ok == FALSE {
        Err(format!("{}", std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

// ── Public helpers called from flash_helper ───────────────────────────────

/// Enumerate all logical drive letters whose underlying physical device
/// path matches `physical_drive` (e.g. `\\.\PhysicalDrive1`).
///
/// Returns a list of volume paths suitable for passing to
/// `lock_and_dismount_volume`, e.g. `["\\.\C:", "\\.\D:"]`.
///
/// Algorithm:
/// 1. Obtain the physical drive number from `physical_drive`.
/// 2. Call `GetLogicalDriveStringsW` to list all drive letters.
/// 3. For each letter, open the volume and call `IOCTL_STORAGE_GET_DEVICE_NUMBER`
///    to get its physical drive number.
/// 4. Collect those whose number matches.
pub(super) fn find_volumes_on_physical_drive(physical_drive: &str) -> Vec<String> {
    use windows_sys::Win32::{
        Storage::FileSystem::GetLogicalDriveStringsW,
        System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER},
    };

    // Extract the drive index from "\\.\PhysicalDriveN".
    let target_index: u32 = physical_drive
        .to_ascii_lowercase()
        .trim_start_matches(r"\\.\physicaldrive")
        .parse()
        .unwrap_or(u32::MAX);

    // Get all logical drive strings ("C:\", "D:\", …).
    let mut buf = vec![0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) };
    if len == 0 || len > buf.len() as u32 {
        return Vec::new();
    }

    // Parse the null-separated, double-null-terminated list.
    let drive_letters: Vec<String> = buf[..len as usize]
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| {
            // "C:\" → "\\.\C:"  (no trailing backslash — required for
            // CreateFileW on a volume)
            let letter: String = std::char::from_u32(s[0] as u32)
                .map(|c| c.to_string())
                .unwrap_or_default();
            format!(r"\\.\{}:", letter)
        })
        .collect();

    let mut matching = Vec::new();

    for vol_path in &drive_letters {
        let wide = to_wide(vol_path);
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            continue;
        }

        let mut dev_num = STORAGE_DEVICE_NUMBER {
            DeviceType: 0,
            DeviceNumber: u32::MAX,
            PartitionNumber: 0,
        };
        let mut bytes_returned: u32 = 0;

        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                std::ptr::null(),
                0,
                &mut dev_num as *mut _ as *mut _,
                std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32,
                &mut bytes_returned,
                std::ptr::null_mut(),
            )
        };

        unsafe { CloseHandle(handle) };

        if ok != FALSE && dev_num.DeviceNumber == target_index {
            matching.push(vol_path.clone());
        }
    }

    matching
}

/// An open, locked volume. The lock lasts until this is dropped
/// (`FSCTL_UNLOCK_VOLUME` is implicit when the handle closes).
#[derive(Debug)]
pub(super) struct VolumeLock(HANDLE);

impl Drop for VolumeLock {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Lock a volume exclusively and dismount it so writes to the underlying
/// physical disk can proceed without the filesystem intercepting I/O.
///
/// Steps (mirrors what Rufus / dd for Windows do):
/// 1. Open the volume with `GENERIC_READ | GENERIC_WRITE`.
/// 2. `FSCTL_LOCK_VOLUME`   — exclusive lock; fails if files are open.
/// 3. `FSCTL_DISMOUNT_VOLUME` — tell the FS driver to flush and detach.
///
/// The returned [`VolumeLock`] must be kept until the flash is over: closing
/// it earlier lets Windows mount the volume again in the middle of the write.
/// The `Option<String>` is a note when the lock could not be taken (files
/// open in Explorer) but the dismount still worked.
pub(super) fn lock_and_dismount_volume(
    volume_path: &str,
) -> Result<(VolumeLock, Option<String>), String> {
    let lock = VolumeLock(open_device_handle(
        volume_path,
        GENERIC_READ | GENERIC_WRITE,
    )?);

    let note = device_ioctl(lock.0, FSCTL_LOCK_VOLUME)
        .err()
        .map(|e| format!("could not lock {volume_path} ({e}); dismounted it without a lock"));

    // Dismount — detaches the filesystem; flushes dirty data first.
    device_ioctl(lock.0, FSCTL_DISMOUNT_VOLUME)?;
    Ok((lock, note))
}

fn file_handle(file: &std::fs::File) -> HANDLE {
    use std::os::windows::io::AsRawHandle;
    file.as_raw_handle() as HANDLE
}

/// Query the exact byte length of the retained physical-drive handle.
pub(super) fn disk_capacity(file: &std::fs::File) -> Result<u64, String> {
    let mut length = GET_LENGTH_INFORMATION { Length: 0 };
    let mut bytes_returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            file_handle(file),
            IOCTL_DISK_GET_LENGTH_INFO,
            std::ptr::null(),
            0,
            &mut length as *mut _ as *mut _,
            std::mem::size_of::<GET_LENGTH_INFORMATION>() as u32,
            &mut bytes_returned,
            std::ptr::null_mut(),
        )
    };
    if ok == FALSE || length.Length <= 0 {
        Err(format!("{}", std::io::Error::last_os_error()))
    } else {
        Ok(length.Length as u64)
    }
}

/// Send `IOCTL_DISK_UPDATE_PROPERTIES` through the retained drive handle.
pub(super) fn update_disk_properties(file: &std::fs::File) -> Result<(), String> {
    device_ioctl(file_handle(file), IOCTL_DISK_UPDATE_PROPERTIES)
}

// ── Unit tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// `to_wide` must produce a null-terminated UTF-16 sequence.
    #[test]
    fn test_to_wide_null_terminated() {
        let wide = to_wide("ABC");
        assert_eq!(wide.last(), Some(&0u16), "must be null-terminated");
        assert_eq!(&wide[..3], &[b'A' as u16, b'B' as u16, b'C' as u16]);
    }

    /// `to_wide` on an empty string produces exactly one null.
    #[test]
    fn test_to_wide_empty() {
        let wide = to_wide("");
        assert_eq!(wide, vec![0u16]);
    }

    /// `open_device_handle` on a nonexistent path must return an error.
    #[test]
    fn test_open_device_handle_bad_path_returns_error() {
        let result = open_device_handle(r"\\.\NonExistentDevice999", GENERIC_READ);
        assert!(result.is_err(), "expected error for nonexistent device");
    }

    /// `lock_and_dismount_volume` on a nonexistent path must return an error.
    #[test]
    fn test_lock_and_dismount_bad_path() {
        let result = lock_and_dismount_volume(r"\\.\Z99:");
        assert!(result.is_err());
    }

    /// `find_volumes_on_physical_drive` with an unparseable path should
    /// return an empty Vec (no panic).
    #[test]
    fn test_find_volumes_bad_path_no_panic() {
        let result = find_volumes_on_physical_drive("not-a-valid-path");
        // May be empty or contain volumes; must not panic.
        let _ = result;
    }

    /// `find_volumes_on_physical_drive` for a very high drive number
    /// (almost certainly nonexistent) should return an empty list.
    #[test]
    fn test_find_volumes_nonexistent_drive_returns_empty() {
        let result = find_volumes_on_physical_drive(r"\\.\PhysicalDrive999");
        assert!(
            result.is_empty(),
            "expected no volumes for PhysicalDrive999"
        );
    }
}
