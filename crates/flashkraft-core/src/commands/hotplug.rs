//! Drive hotplug detection
//!
//! A stream that fires whenever a disk appears, disappears or changes its
//! medium. Callers receive a bare [`UsbHotplugEvent`] and re-run
//! [`crate::commands::load_drives_sync`] themselves — hotplug is only a
//! *trigger*, not a source of drive data.
//!
//! ## Mechanism
//!
//! One background thread takes a cheap snapshot of the system's disks once a
//! second and reports when it differs from the last one:
//!
//! | Platform | Snapshot                                              |
//! |----------|-------------------------------------------------------|
//! | Linux    | names in `/sys/block` with each disk's `size`         |
//! | macOS    | `disk*` names in `/dev`                               |
//! | Windows  | the bitmask of drive letters (`GetLogicalDrives`)     |
//!
//! Polling is deliberate. File-system watchers do not see these changes:
//! `/sys/block` entries are created by the kernel, not through the VFS, so
//! inotify stays silent, and a watch on `C:\` says nothing about other
//! disks. The `size` attribute also catches a card being put into a reader
//! that was already plugged in — no directory entry changes then.
//!
//! No privileges are needed, and the thread stops as soon as the returned
//! stream is dropped.
//!
//! ## Usage
//!
//! ```rust,ignore
//! use flashkraft_core::commands::hotplug::watch_usb_events;
//! use futures::StreamExt;
//!
//! let mut stream = watch_usb_events()?;
//! while stream.next().await.is_some() {
//!     let drives = flashkraft_core::commands::load_drives_sync();
//! }
//! ```

use std::collections::BTreeMap;
use std::time::Duration;

use futures::Stream;
use tokio::sync::mpsc as tokio_mpsc;

/// How often the disks are looked at.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// A hotplug trigger. It carries no device data: re-run the drive detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbHotplugEvent {
    /// A disk appeared, or the medium of an existing one changed.
    Arrived,
    /// A disk disappeared.
    Left,
}

/// Error returned when the watcher thread cannot be started.
#[derive(Debug)]
pub struct HotplugError(String);

impl std::fmt::Display for HotplugError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "hotplug watch error: {}", self.0)
    }
}

impl std::error::Error for HotplugError {}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

/// The disks present at one moment: name → a value that changes when the
/// medium does (its size; empty where that is not known).
pub type Snapshot = BTreeMap<String, String>;

/// Pseudo block devices that come and go without any drive being plugged.
fn is_virtual_block_device(name: &str) -> bool {
    ["loop", "ram", "zram", "dm-", "md", "nbd"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// Snapshot of a `/sys/block`-shaped directory: one entry per disk with the
/// content of its `size` file.
pub fn snapshot_sys_block(dir: &std::path::Path) -> Snapshot {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Snapshot::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_virtual_block_device(&name) {
                return None;
            }
            let size = std::fs::read_to_string(e.path().join("size")).unwrap_or_default();
            Some((name, size.trim().to_string()))
        })
        .collect()
}

/// Snapshot of the whole-disk nodes (`disk0`, `disk4`, …) in a `/dev`-shaped
/// directory.
#[cfg(any(target_os = "macos", test))]
fn snapshot_dev_disks(dir: &std::path::Path) -> Snapshot {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Snapshot::new();
    };
    entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.strip_prefix("disk")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|name| (name, String::new()))
        .collect()
}

/// The disks of this machine right now.
fn system_snapshot() -> Snapshot {
    #[cfg(target_os = "linux")]
    {
        snapshot_sys_block(std::path::Path::new("/sys/block"))
    }
    #[cfg(target_os = "macos")]
    {
        snapshot_dev_disks(std::path::Path::new("/dev"))
    }
    #[cfg(target_os = "windows")]
    {
        #[allow(unsafe_code, reason = "GetLogicalDrives takes no arguments")]
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        (0..26u8)
            .filter(|bit| mask & (1 << bit) != 0)
            .map(|bit| (char::from(b'A' + bit).to_string(), String::new()))
            .collect()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Snapshot::new()
    }
}

/// What happened between two snapshots, if anything.
pub fn diff(before: &Snapshot, after: &Snapshot) -> Option<UsbHotplugEvent> {
    if before == after {
        None
    } else if after.keys().any(|name| !before.contains_key(name)) {
        Some(UsbHotplugEvent::Arrived)
    } else if before.keys().any(|name| !after.contains_key(name)) {
        Some(UsbHotplugEvent::Left)
    } else {
        // Same disks, another size: a medium was inserted or removed.
        Some(UsbHotplugEvent::Arrived)
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Start watching for disks being connected or disconnected.
///
/// Returns a [`Stream`] of [`UsbHotplugEvent`]s. Drop it to stop watching:
/// the background thread notices within one [`POLL_INTERVAL`] and exits.
///
/// # Errors
///
/// [`HotplugError`] when the watcher thread cannot be started.
pub fn watch_usb_events() -> Result<impl Stream<Item = UsbHotplugEvent>, HotplugError> {
    watch_with(system_snapshot, POLL_INTERVAL)
}

/// [`watch_usb_events`] with the snapshot source and interval given — the
/// seam the tests use.
pub fn watch_with(
    mut snapshot: impl FnMut() -> Snapshot + Send + 'static,
    interval: Duration,
) -> Result<impl Stream<Item = UsbHotplugEvent>, HotplugError> {
    let (tx, rx) = tokio_mpsc::unbounded_channel::<UsbHotplugEvent>();

    std::thread::Builder::new()
        .name("flashkraft-hotplug".into())
        .spawn(move || {
            let mut before = snapshot();
            while !tx.is_closed() {
                std::thread::sleep(interval);
                let after = snapshot();
                if let Some(event) = diff(&before, &after)
                    && tx.send(event).is_err()
                {
                    break;
                }
                before = after;
            }
        })
        .map_err(|e| HotplugError(e.to_string()))?;

    Ok(UnboundedReceiverStream { inner: rx })
}

/// A [`Stream`] over a Tokio unbounded receiver (avoids a `tokio-stream`
/// dependency for one type).
struct UnboundedReceiverStream<T> {
    inner: tokio_mpsc::UnboundedReceiver<T>,
}

impl<T> Stream for UnboundedReceiverStream<T> {
    type Item = T;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.inner.poll_recv(cx)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use std::sync::{Arc, Mutex};

    fn snap(items: &[(&str, &str)]) -> Snapshot {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn diff_reports_arrivals_departures_and_media_changes() {
        let base = snap(&[("sda", "100"), ("sdb", "0")]);
        assert_eq!(diff(&base, &base), None);
        assert_eq!(
            diff(&base, &snap(&[("sda", "100"), ("sdb", "0"), ("sdc", "8")])),
            Some(UsbHotplugEvent::Arrived)
        );
        assert_eq!(
            diff(&base, &snap(&[("sda", "100")])),
            Some(UsbHotplugEvent::Left)
        );
        // card put into an already connected reader
        assert_eq!(
            diff(&base, &snap(&[("sda", "100"), ("sdb", "62333952")])),
            Some(UsbHotplugEvent::Arrived)
        );
        // one out, another in during the same interval
        assert_eq!(
            diff(&base, &snap(&[("sda", "100"), ("sdc", "8")])),
            Some(UsbHotplugEvent::Arrived)
        );
        assert_eq!(diff(&Snapshot::new(), &Snapshot::new()), None);
    }

    #[test]
    fn sys_block_snapshot_reads_sizes_and_skips_virtual_devices() {
        let dir = tempfile::tempdir().unwrap();
        for (name, size) in [("sda", "1000\n"), ("mmcblk0", "0\n"), ("loop3", "5\n")] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::fs::write(dir.path().join(name).join("size"), size).unwrap();
        }
        std::fs::create_dir(dir.path().join("nvme0n1")).unwrap(); // no size file
        std::fs::create_dir(dir.path().join("zram0")).unwrap();
        std::fs::create_dir(dir.path().join("dm-0")).unwrap();

        assert_eq!(
            snapshot_sys_block(dir.path()),
            snap(&[("mmcblk0", "0"), ("nvme0n1", ""), ("sda", "1000")])
        );
        assert!(snapshot_sys_block(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn dev_snapshot_keeps_whole_disks_only() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["disk0", "disk12", "disk0s1", "rdisk0", "disk", "null"] {
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        assert_eq!(
            snapshot_dev_disks(dir.path()),
            snap(&[("disk0", ""), ("disk12", "")])
        );
    }

    #[test]
    fn system_snapshot_does_not_panic() {
        let _ = system_snapshot();
    }

    async fn next_event<S: Stream<Item = UsbHotplugEvent> + Unpin>(
        stream: &mut S,
    ) -> Option<UsbHotplugEvent> {
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("no hotplug event within 5 s")
    }

    #[tokio::test]
    async fn watcher_reports_changes_in_order() {
        let frames = Arc::new(Mutex::new(vec![
            snap(&[("sda", "1")]),
            snap(&[("sda", "1")]),
            snap(&[("sda", "1"), ("sdb", "2")]),
            snap(&[("sda", "1")]),
        ]));
        let source = frames.clone();
        let mut stream = Box::pin(
            watch_with(
                move || {
                    let mut f = source.lock().unwrap();
                    if f.len() > 1 {
                        f.remove(0)
                    } else {
                        f[0].clone()
                    }
                },
                Duration::from_millis(5),
            )
            .unwrap(),
        );
        assert_eq!(
            next_event(&mut stream).await,
            Some(UsbHotplugEvent::Arrived)
        );
        assert_eq!(next_event(&mut stream).await, Some(UsbHotplugEvent::Left));
    }

    #[tokio::test]
    async fn watcher_thread_stops_when_the_stream_is_dropped() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let stream = watch_with(
            move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Snapshot::new()
            },
            Duration::from_millis(2),
        )
        .unwrap();
        drop(stream);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let settled = calls.load(std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            settled,
            "no snapshots after the stream is gone"
        );
    }

    #[test]
    fn error_display() {
        assert_eq!(
            HotplugError("boom".into()).to_string(),
            "hotplug watch error: boom"
        );
    }
}
