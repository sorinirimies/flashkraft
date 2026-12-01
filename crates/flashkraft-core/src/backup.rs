//! Back a drive up to an image file — the reverse of a flash.
//!
//! The whole drive is read and written to a file, compressed when the file
//! name asks for it (`.gz`, `.zst`, `.xz`; anything else is a raw image).
//! Next to the file its SHA-256 is stored as `<file>.sha256`, so flashing
//! the backup later checks it first ([`crate::checksum`]).
//!
//! The image is written to `<file>.part` and moved into place when it is
//! complete: a backup that was cancelled or failed never looks finished.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::flash_helper::open_device_for_reading;

/// What the user sees when a backup is cancelled.
pub const CANCELLED_MSG: &str = "Backup cancelled";

/// One message of a backup. The last one is always `Done` or `Failed`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum BackupUpdate {
    /// `bytes` of the drive's `total` have been read.
    Progress {
        bytes: u64,
        total: u64,
        speed_mb_s: f32,
    },
    /// A line for the log.
    Message(String),
    /// The image is complete.
    Done {
        path: PathBuf,
        /// Bytes read from the drive.
        bytes: u64,
        /// Size of the image file.
        file_len: u64,
        /// SHA-256 of the image file (lower-case hex).
        sha256: String,
    },
    /// The backup failed or was cancelled.
    Failed(String),
}

/// How the image file is written, decided by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packing {
    Raw,
    Gzip,
    Zstd,
    Xz,
}

impl Packing {
    /// `.gz`, `.zst`, `.xz` (case-insensitive) compress; anything else is raw.
    pub fn for_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("gz") => Self::Gzip,
            Some("zst") => Self::Zstd,
            Some("xz") => Self::Xz,
            _ => Self::Raw,
        }
    }
}

/// Hashes and counts what is written to the image file.
struct Hashing<W> {
    inner: W,
    hasher: Sha256,
    written: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Start backing `device` up to `dest` on a thread of its own.
///
/// The receiver gets progress and exactly one final `Done` or `Failed`.
/// An existing `dest` is only replaced when `overwrite` is set.
pub fn spawn_backup(
    device: &str,
    dest: &Path,
    overwrite: bool,
    cancel: Arc<AtomicBool>,
) -> mpsc::Receiver<BackupUpdate> {
    let (tx, rx) = mpsc::channel();
    let (device, dest) = (device.to_string(), dest.to_path_buf());
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("flashkraft-backup".into())
        .spawn(move || {
            let verdict = backup(&device, &dest, overwrite, &cancel, &tx)
                .unwrap_or_else(BackupUpdate::Failed);
            let _ = tx.send(verdict);
        });
    if let Err(error) = spawned {
        let _ = failed.send(BackupUpdate::Failed(format!(
            "Cannot start the backup thread: {error}"
        )));
    }
    rx
}

/// Back `device` up to `dest`; returns the final `Done`.
pub fn backup(
    device: &str,
    dest: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<BackupUpdate>,
) -> Result<BackupUpdate, String> {
    let say = |message: String| {
        let _ = tx.send(BackupUpdate::Message(message));
    };
    if dest.exists() && !overwrite {
        return Err(format!(
            "{} already exists; choose another name or allow overwriting",
            dest.display()
        ));
    }
    if dest.is_dir() {
        return Err(format!("{} is a directory", dest.display()));
    }
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // An image written onto the drive it is read from would grow for ever —
    // and be part of itself.
    if crate::domain::constraints::path_is_on_device(dir, device) {
        return Err(format!(
            "{} is on the drive being backed up; save the image somewhere else",
            dest.display()
        ));
    }
    if !crate::mounts::for_device(&crate::mounts::read(), device).is_empty() {
        say(
            "Warning — the drive is mounted; files changed during the backup may be inconsistent in the image"
                .into(),
        );
    }

    let (mut source, total) = open_device_for_reading(device)?;
    if total == 0 {
        return Err(format!("Drive {device} reports zero capacity"));
    }

    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let cannot_write = |e: io::Error| format!("Cannot write {}: {e}", part.display());
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&part)
        .map_err(cannot_write)?;

    let packing = Packing::for_path(dest);
    say(match packing {
        Packing::Raw => format!("Reading {total} bytes from {device}"),
        _ => format!("Reading {total} bytes from {device}, compressing ({packing:?})"),
    });

    let result = copy(&mut source, file, packing, total, cancel, tx);
    let (sha256, file_len) = match result {
        Ok(done) => done,
        Err(error) => {
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
    };

    std::fs::rename(&part, dest).map_err(|e| format!("Cannot move the image into place: {e}"))?;
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut sidecar = dest.as_os_str().to_owned();
    sidecar.push(".sha256");
    if let Err(e) = std::fs::write(&sidecar, format!("{sha256}  {name}\n")) {
        say(format!("Warning — could not store the checksum: {e}"));
    }

    Ok(BackupUpdate::Done {
        path: dest.to_path_buf(),
        bytes: total,
        file_len,
        sha256,
    })
}

/// Read `total` bytes of `source` into `file`; returns the SHA-256 and the
/// length of what was written to the file.
fn copy(
    source: &mut File,
    file: File,
    packing: Packing,
    total: u64,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<BackupUpdate>,
) -> Result<(String, u64), String> {
    let hashing = Hashing {
        inner: io::BufWriter::with_capacity(1024 * 1024, file),
        hasher: Sha256::new(),
        written: 0,
    };
    let cannot_pack = |e: &dyn std::fmt::Display| format!("Cannot write the image: {e}");

    // Every encoder hands the hashing writer back when it is finished.
    enum Sink<W: Write> {
        Raw(W),
        Gzip(flate2::write::GzEncoder<W>),
        Xz(lzma_rust2::XzWriter<W>),
        Zstd(ZstdBlocks<W>),
    }
    let mut sink = match packing {
        Packing::Raw => Sink::Raw(hashing),
        Packing::Gzip => Sink::Gzip(flate2::write::GzEncoder::new(
            hashing,
            flate2::Compression::fast(),
        )),
        Packing::Xz => Sink::Xz(
            lzma_rust2::XzWriter::new(hashing, lzma_rust2::XzOptions::with_preset(1))
                .map_err(|e| cannot_pack(&e))?,
        ),
        Packing::Zstd => Sink::Zstd(ZstdBlocks { inner: hashing }),
    };

    let mut buf = vec![0u8; 4 * 1024 * 1024];
    let mut bytes = 0u64;
    let start = Instant::now();
    let mut last_report = Instant::now();
    while bytes < total {
        if cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED_MSG.to_string());
        }
        let wanted = (total - bytes).min(buf.len() as u64) as usize;
        let n = read_full(source, &mut buf[..wanted])
            .map_err(|e| format!("Read error on the drive: {e}"))?;
        if n == 0 {
            return Err(format!(
                "The drive ended early: read {bytes} of {total} bytes"
            ));
        }
        let chunk = &buf[..n];
        match &mut sink {
            Sink::Raw(w) => w.write_all(chunk),
            Sink::Gzip(w) => w.write_all(chunk),
            Sink::Xz(w) => w.write_all(chunk),
            Sink::Zstd(w) => w.write_all(chunk),
        }
        .map_err(|e| cannot_pack(&e))?;
        bytes += n as u64;

        if last_report.elapsed() >= Duration::from_millis(200) || bytes == total {
            last_report = Instant::now();
            let secs = start.elapsed().as_secs_f32();
            let _ = tx.send(BackupUpdate::Progress {
                bytes,
                total,
                speed_mb_s: if secs > 0.001 {
                    (bytes as f32 / (1024.0 * 1024.0)) / secs
                } else {
                    0.0
                },
            });
        }
    }

    let mut hashing = match sink {
        Sink::Raw(w) => w,
        Sink::Gzip(w) => w.finish().map_err(|e| cannot_pack(&e))?,
        Sink::Xz(w) => w.finish().map_err(|e| cannot_pack(&e))?,
        Sink::Zstd(w) => w.inner,
    };
    hashing.flush().map_err(|e| cannot_pack(&e))?;
    let file = hashing
        .inner
        .into_inner()
        .map_err(|e| cannot_pack(&e.error()))?;
    file.sync_all().map_err(|e| cannot_pack(&e))?;
    let sha256 = hashing
        .hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((sha256, hashing.written))
}

/// zstd, one frame per block written: frames simply follow each other in
/// the file, which every zstd decoder reads as one stream. (The pure-Rust
/// encoder compresses whole buffers; a 4 MiB block per frame keeps memory
/// flat for any drive size.)
struct ZstdBlocks<W> {
    inner: W,
}

impl<W: Write> Write for ZstdBlocks<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let frame =
            ruzstd::encoding::compress_to_vec(buf, ruzstd::encoding::CompressionLevel::Fastest);
        self.inner.write_all(&frame)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Read until `buf` is full or the reader ends.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_source::ImageSource;

    fn pattern(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| ((i / 7) % 251) as u8 ^ (i % 13) as u8)
            .collect()
    }

    /// A "drive" (a plain file) holding `data`, and the directory it is in.
    fn drive(data: &[u8]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drive.bin");
        std::fs::write(&path, data).unwrap();
        (dir, path.display().to_string())
    }

    fn run(
        device: &str,
        dest: &Path,
        overwrite: bool,
    ) -> (Result<BackupUpdate, String>, Vec<BackupUpdate>) {
        let (tx, rx) = mpsc::channel();
        let result = backup(device, dest, overwrite, &AtomicBool::new(false), &tx);
        drop(tx);
        (result, rx.into_iter().collect())
    }

    fn sha256_hex(data: &[u8]) -> String {
        Sha256::digest(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn the_file_name_decides_the_packing() {
        let packing = |name: &str| Packing::for_path(Path::new(name));
        assert_eq!(packing("a.img"), Packing::Raw);
        assert_eq!(packing("a.img.gz"), Packing::Gzip);
        assert_eq!(packing("a.img.ZST"), Packing::Zstd);
        assert_eq!(packing("a.img.xz"), Packing::Xz);
        assert_eq!(packing("a"), Packing::Raw);
    }

    /// The round trip that matters: back a drive up in every format, then
    /// read the image the way a flash would — it is the drive, byte for byte.
    #[test]
    fn a_backup_unpacks_to_the_drive_in_every_format() {
        // Several blocks, not a whole number of them.
        let data = pattern(9 * 1024 * 1024 + 321);
        let (dir, device) = drive(&data);
        for name in ["b.img", "b.img.gz", "b.img.zst", "b.img.xz"] {
            let dest = dir.path().join(name);
            let (result, updates) = run(&device, &dest, false);
            let Ok(BackupUpdate::Done {
                path,
                bytes,
                file_len,
                sha256,
            }) = result
            else {
                panic!("{name}: {result:?}");
            };
            assert_eq!((path.as_path(), bytes), (dest.as_path(), data.len() as u64));

            let file = std::fs::read(&dest).unwrap();
            assert_eq!(file_len, file.len() as u64, "{name}");
            assert_eq!(sha256, sha256_hex(&file), "{name}: the hash is of the file");
            if name != "b.img" {
                assert!(file.len() < data.len(), "{name} is compressed");
            }

            let mut unpacked = Vec::new();
            ImageSource::open(&dest)
                .unwrap()
                .read_to_end(&mut unpacked)
                .unwrap();
            assert!(unpacked == data, "{name} does not unpack to the drive");

            // The checksum is where a later flash looks for it.
            assert_eq!(
                crate::checksum::find_sidecar(&dest).map(|e| e.sha256),
                Some(sha256),
                "{name}"
            );
            assert!(!dir.path().join(format!("{name}.part")).exists());
            let len = data.len() as u64;
            assert!(updates.contains(&BackupUpdate::Progress {
                bytes: len,
                total: len,
                speed_mb_s: match updates.iter().rev().find_map(|u| match u {
                    BackupUpdate::Progress { speed_mb_s, .. } => Some(*speed_mb_s),
                    _ => None,
                }) {
                    Some(s) => s,
                    None => panic!("no progress"),
                },
            }));
        }
    }

    #[test]
    fn an_existing_image_is_kept_unless_overwriting_is_allowed() {
        let (dir, device) = drive(&pattern(5000));
        let dest = dir.path().join("b.img");
        std::fs::write(&dest, b"precious").unwrap();

        let (refused, _) = run(&device, &dest, false);
        assert!(refused.unwrap_err().contains("already exists"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"precious");

        let (allowed, _) = run(&device, &dest, true);
        assert!(allowed.is_ok());
        assert!(std::fs::read(&dest).unwrap() == pattern(5000));
    }

    #[test]
    fn a_cancelled_backup_leaves_no_file() {
        let (dir, device) = drive(&pattern(5000));
        let dest = dir.path().join("b.img");
        let (tx, _rx) = mpsc::channel();
        let result = backup(&device, &dest, false, &AtomicBool::new(true), &tx);
        assert_eq!(result.unwrap_err(), CANCELLED_MSG);
        assert!(!dest.exists());
        assert!(!dir.path().join("b.img.part").exists());
        assert!(!dir.path().join("b.img.sha256").exists());
    }

    #[test]
    fn failures_are_explained() {
        let (dir, device) = drive(&pattern(100));
        let (missing, _) = run("/nonexistent/drive", &dir.path().join("b.img"), false);
        assert!(missing.is_err());

        let (into_dir, _) = run(&device, dir.path(), true);
        assert!(into_dir.unwrap_err().contains("is a directory"));

        let (no_dir, _) = run(&device, Path::new("/nonexistent/dir/b.img"), false);
        assert!(no_dir.unwrap_err().contains("Cannot write"));

        let (_d, empty) = drive(b"");
        let (zero, _) = run(&empty, &dir.path().join("e.img"), false);
        assert!(zero.unwrap_err().contains("zero capacity"));
    }

    #[test]
    fn the_spawned_backup_ends_with_one_verdict() {
        let (dir, device) = drive(&pattern(100_000));
        let updates: Vec<_> =
            spawn_backup(&device, &dir.path().join("b.img.gz"), false, Arc::default())
                .into_iter()
                .collect();
        assert!(matches!(updates.last(), Some(BackupUpdate::Done { .. })));
        let verdicts = updates
            .iter()
            .filter(|u| matches!(u, BackupUpdate::Done { .. } | BackupUpdate::Failed(_)))
            .count();
        assert_eq!(verdicts, 1);
        assert!(
            updates
                .iter()
                .any(|u| matches!(u, BackupUpdate::Message(m) if m.contains("compressing")))
        );
    }
}
