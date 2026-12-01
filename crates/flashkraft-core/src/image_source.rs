//! Where the bytes of an image come from.
//!
//! The flash pipeline writes a stream of bytes. For a raw image that stream
//! is the file; for a compressed one (`.xz`, `.gz`, `.bz2`, `.zst`, `.zip`)
//! it is the file unpacked on the fly — nothing is written to a temp file.
//! The format is recognised by the file's first bytes, never by its name.
//!
//! All decoders are pure Rust.
//!
//! ## Length
//!
//! The unpacked length is known up front for raw images, zip archives and
//! xz files (their index says so), so the drive's capacity is checked before
//! anything is erased. gzip, bzip2 and zstd do not record it reliably: for
//! those the pipeline checks the capacity while it writes, and progress
//! follows the position in the compressed file.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A compression FlashKraft unpacks while it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Gzip,
    Xz,
    Bzip2,
    Zstd,
    Zip,
}

impl Compression {
    /// Recognise a compressed file by its first bytes.
    pub fn detect(head: &[u8]) -> Option<Self> {
        const MAGIC: &[(&[u8], Compression)] = &[
            (&[0x1f, 0x8b], Compression::Gzip),
            (&[0xfd, b'7', b'z', b'X', b'Z', 0x00], Compression::Xz),
            (b"BZh", Compression::Bzip2),
            (&[0x28, 0xb5, 0x2f, 0xfd], Compression::Zstd),
            (b"PK\x03\x04", Compression::Zip),
            // An archive without entries starts with its end record.
            (b"PK\x05\x06", Compression::Zip),
        ];
        MAGIC
            .iter()
            .find(|(magic, _)| head.starts_with(magic))
            .map(|(_, kind)| *kind)
    }

    /// The name shown to the user.
    pub fn name(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::Xz => "xz",
            Self::Bzip2 => "bzip2",
            Self::Zstd => "zstd",
            Self::Zip => "zip",
        }
    }
}

/// Counts the bytes read from the compressed file, for progress.
struct Counting<R> {
    inner: R,
    position: Arc<AtomicU64>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.position.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Fails at the end of the stream when its CRC-32 is not the expected one
/// (zip entries carry one; the other formats check themselves).
struct CrcChecked<R> {
    inner: R,
    crc: flate2::Crc,
    expected: u32,
}

impl<R: Read> Read for CrcChecked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.crc.update(&buf[..n]);
        if n == 0 && !buf.is_empty() && self.crc.sum() != self.expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "zip entry is damaged (CRC mismatch)",
            ));
        }
        Ok(n)
    }
}

/// The image of a zip archive: where its data is and how it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ZipEntry {
    name: String,
    data_start: u64,
    compressed_size: u64,
    size: u64,
    crc32: u32,
    deflated: bool,
}

/// Pick the image inside a zip: the largest entry with an image extension,
/// else the largest entry.
fn zip_entry(file: &File) -> Result<ZipEntry, String> {
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Cannot read the zip archive: {e}"))?;
    let mut best: Option<(bool, ZipEntry)> = None;
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(index) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let deflated = match entry.compression() {
            zip::CompressionMethod::Stored => false,
            zip::CompressionMethod::Deflated => true,
            other => {
                return Err(format!(
                    "The zip archive uses {other}, which is not supported; unpack it first"
                ));
            }
        };
        if entry.encrypted() {
            return Err("The zip archive is encrypted; unpack it first".to_string());
        }
        let Some(data_start) = entry.data_start() else {
            continue;
        };
        let candidate = ZipEntry {
            name: entry.name().map(|n| n.into_owned()).unwrap_or_default(),
            data_start,
            compressed_size: entry.compressed_size(),
            size: entry.size(),
            crc32: entry.crc32(),
            deflated,
        };
        let is_image = crate::domain::has_raw_image_extension(&candidate.name);
        let better = best
            .as_ref()
            .is_none_or(|(b_image, b)| (is_image, candidate.size) > (*b_image, b.size));
        if better {
            best = Some((is_image, candidate));
        }
    }
    best.map(|(_, entry)| entry)
        .ok_or_else(|| "The zip archive contains no file".to_string())
}

/// A LEB128-style integer of the xz container.
fn xz_varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in 0..9 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << (shift * 7);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// The unpacked length of a single-stream xz file, read from its index
/// (the last few bytes of the file) — no decompression.
///
/// `None` for anything unexpected (several streams, a damaged footer): the
/// pipeline then finds the length out while it unpacks.
fn xz_uncompressed_len(file: &mut File) -> Option<u64> {
    const HEADER: u64 = 12;
    const FOOTER: u64 = 12;
    let file_len = file.metadata().ok()?.len();
    if file_len < HEADER + FOOTER + 8 {
        return None;
    }
    let mut footer = [0u8; 12];
    file.seek(SeekFrom::Start(file_len - FOOTER)).ok()?;
    file.read_exact(&mut footer).ok()?;
    if &footer[10..] != b"YZ" {
        return None;
    }
    let backward = u64::from(u32::from_le_bytes(footer[4..8].try_into().ok()?));
    let index_len = (backward + 1) * 4;
    // An index larger than this is not one we want to read into memory.
    if index_len > 16 * 1024 * 1024 || index_len + HEADER + FOOTER > file_len {
        return None;
    }
    let mut index = vec![0u8; index_len as usize];
    file.seek(SeekFrom::Start(file_len - FOOTER - index_len))
        .ok()?;
    file.read_exact(&mut index).ok()?;

    let mut at = 0;
    if *index.first()? != 0 {
        return None;
    }
    at += 1;
    let records = xz_varint(&index, &mut at)?;
    let (mut blocks, mut total) = (0u64, 0u64);
    for _ in 0..records {
        let unpadded = xz_varint(&index, &mut at)?;
        let uncompressed = xz_varint(&index, &mut at)?;
        blocks = blocks.checked_add(unpadded.checked_add(3)? & !3)?;
        total = total.checked_add(uncompressed)?;
    }
    // One stream exactly: header + blocks + index + footer is the whole file.
    (HEADER + blocks + index_len + FOOTER == file_len).then_some(total)
}

/// The first bytes of a file (up to `len`).
fn read_head(file: &mut File, len: usize) -> io::Result<Vec<u8>> {
    let mut head = Vec::with_capacity(len);
    file.seek(SeekFrom::Start(0))?;
    file.take(len as u64).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(head)
}

/// What can be said about an image without unpacking it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    /// The compression, if the file is compressed.
    pub compression: Option<Compression>,
    /// Size of the file on disk.
    pub file_len: u64,
    /// Bytes that will be written to the drive, when the format says so.
    pub unpacked_len: Option<u64>,
}

impl Probe {
    /// The best known size of what gets written: the unpacked length, or
    /// the file's length as a lower bound.
    pub fn flash_len(&self) -> u64 {
        self.unpacked_len.unwrap_or(self.file_len)
    }
}

/// Look at an image file: compression and lengths. Reads a few kilobytes.
pub fn probe(path: &Path) -> Result<Probe, String> {
    let mut file = File::open(path).map_err(|e| format!("Cannot open image: {e}"))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("Cannot stat image: {e}"))?
        .len();
    let head = read_head(&mut file, 8).map_err(|e| format!("Cannot read image: {e}"))?;
    let compression = Compression::detect(&head);
    let unpacked_len = match compression {
        None => Some(file_len),
        Some(Compression::Zip) => Some(zip_entry(&file)?.size),
        Some(Compression::Xz) => xz_uncompressed_len(&mut file),
        Some(_) => None,
    };
    Ok(Probe {
        compression,
        file_len,
        unpacked_len,
    })
}

/// An opened image: a stream of the bytes to write.
pub struct ImageSource {
    reader: Box<dyn Read + Send>,
    probe: Probe,
    position: Arc<AtomicU64>,
    /// Length of the compressed data the reader consumes (the zip entry's,
    /// else the file's).
    input_len: u64,
}

impl std::fmt::Debug for ImageSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageSource")
            .field("probe", &self.probe)
            .field("input_len", &self.input_len)
            .finish_non_exhaustive()
    }
}

/// Buffer between the file and a decoder.
const INPUT_BUFFER: usize = 1024 * 1024;

impl ImageSource {
    /// Open `path`, unpacking it if it is compressed.
    pub fn open(path: &Path) -> Result<Self, String> {
        let probe = probe(path)?;
        let mut file = File::open(path).map_err(|e| format!("Cannot open image: {e}"))?;
        let position = Arc::new(AtomicU64::new(0));
        let mut input_len = probe.file_len;

        let entry = match probe.compression {
            Some(Compression::Zip) => {
                let entry = zip_entry(&file)?;
                file.seek(SeekFrom::Start(entry.data_start))
                    .map_err(|e| format!("Cannot read the zip archive: {e}"))?;
                input_len = entry.compressed_size;
                Some(entry)
            }
            _ => None,
        };

        // A zip entry ends where its data ends. A raw image ends at the
        // length it had when it was opened, also if the file grows meanwhile.
        let limit = match (&entry, probe.compression) {
            (Some(entry), _) => entry.compressed_size,
            (None, None) => probe.file_len,
            (None, Some(_)) => u64::MAX,
        };
        let counted = BufReader::with_capacity(
            INPUT_BUFFER,
            Counting {
                inner: file.take(limit),
                position: position.clone(),
            },
        );
        let bad =
            |kind: &str, e: &dyn std::fmt::Display| format!("Cannot read the {kind} image: {e}");

        let reader: Box<dyn Read + Send> = match (probe.compression, entry) {
            (None, _) => Box::new(counted),
            (Some(Compression::Gzip), _) => Box::new(flate2::bufread::MultiGzDecoder::new(counted)),
            (Some(Compression::Bzip2), _) => Box::new(bzip2::bufread::MultiBzDecoder::new(counted)),
            (Some(Compression::Xz), _) => Box::new(lzma_rust2::XzReader::new(counted, true)),
            (Some(Compression::Zstd), _) => Box::new(
                ruzstd::decoding::StreamingDecoder::new(counted).map_err(|e| bad("zstd", &e))?,
            ),
            (Some(Compression::Zip), Some(entry)) => {
                let (crc, expected) = (flate2::Crc::new(), entry.crc32);
                if entry.deflated {
                    Box::new(CrcChecked {
                        inner: flate2::bufread::DeflateDecoder::new(counted),
                        crc,
                        expected,
                    })
                } else {
                    Box::new(CrcChecked {
                        inner: counted,
                        crc,
                        expected,
                    })
                }
            }
            (Some(Compression::Zip), None) => {
                return Err("The zip archive contains no file".to_string());
            }
        };

        Ok(Self {
            reader,
            probe,
            position,
            input_len,
        })
    }

    /// What is known about the image.
    pub fn probe(&self) -> Probe {
        self.probe
    }

    /// Bytes that will come out of this source, when known up front.
    pub fn len(&self) -> Option<u64> {
        self.probe.unpacked_len
    }

    /// `true` when the source is known to yield nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }

    /// How far the compressed input has been consumed, `0.0–1.0`.
    pub fn input_fraction(&self) -> f64 {
        if self.input_len == 0 {
            return 1.0;
        }
        (self.position.load(Ordering::Relaxed) as f64 / self.input_len as f64).clamp(0.0, 1.0)
    }

    /// The total to show next to `written` bytes: the known length, else an
    /// estimate from how far the input has been consumed.
    pub fn estimated_total(&self, written: u64) -> u64 {
        match self.len() {
            Some(len) => len,
            None => {
                let fraction = self.input_fraction();
                if fraction > 0.0 {
                    ((written as f64 / fraction) as u64).max(written).max(1)
                } else {
                    written.max(1)
                }
            }
        }
    }
}

impl Read for ImageSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

#[cfg(test)]
#[path = "image_source_tests.rs"]
mod tests;
