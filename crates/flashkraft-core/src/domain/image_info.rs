//! Image Information Domain Model
//!
//! This module contains the ImageInfo struct which represents
//! information about a disk image file.

use std::path::PathBuf;

/// Information about a disk image file
#[derive(Debug, Clone)]
pub struct ImageInfo {
    /// Full path to the image file
    pub path: PathBuf,
    /// Display name of the file
    pub name: String,
    /// Size of the file in megabytes
    pub size_mb: f64,
}

impl ImageInfo {
    /// Return the image size in bytes.
    pub fn size_bytes(&self) -> u64 {
        (self.size_mb * 1_048_576.0) as u64
    }

    /// What the file's first bytes say it is (reads the file's head).
    pub fn format(&self) -> ImageFormat {
        ImageFormat::of_file(&self.path)
    }

    /// Create a new ImageInfo from a PathBuf
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the image file
    ///
    /// # Returns
    ///
    /// An ImageInfo instance with extracted file name and size
    pub fn from_path(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown")
            .to_string();

        let size_mb = path
            .metadata()
            .map(|m| m.len() as f64 / (1024.0 * 1024.0))
            .unwrap_or(0.0);

        Self {
            path,
            name,
            size_mb,
        }
    }
}

/// File extensions every front-end offers in its image picker.
///
/// Only formats that are written to the device byte for byte. Compressed
/// images and virtual-disk containers are not listed: FlashKraft does not
/// unpack them (see [`ImageFormat`]).
pub const IMAGE_EXTENSIONS: &[&str] = &["iso", "img", "raw", "bin", "wic"];

/// `true` when `name` ends in one of [`IMAGE_EXTENSIONS`] (case-insensitive).
pub fn has_image_extension(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// What the first bytes of an image file say it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// A disk image that can be written as it is (raw image, hybrid ISO).
    Raw,
    /// An ISO 9660 file system without a partition table: it boots from an
    /// optical drive, but most firmware will not boot it from a USB stick
    /// (typical for Windows installation ISOs).
    PlainIso,
    /// A compressed file or virtual-disk container. Writing it byte for byte
    /// produces a stick that holds the archive, not the disk in it.
    Packed(&'static str),
}

impl ImageFormat {
    /// Classify the head of an image. `head` should hold the first 34 KiB
    /// ([`ImageFormat::HEAD_LEN`]); a shorter slice only limits detection.
    pub fn detect(head: &[u8]) -> Self {
        const MAGIC: &[(&[u8], &str)] = &[
            (&[0x1f, 0x8b], "gzip"),
            (&[0xfd, b'7', b'z', b'X', b'Z', 0x00], "xz"),
            (b"BZh", "bzip2"),
            (&[0x28, 0xb5, 0x2f, 0xfd], "zstd"),
            (b"PK\x03\x04", "zip"),
            (&[b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c], "7z"),
            (b"QFI\xfb", "qcow2"),
            (b"vhdxfile", "vhdx"),
            (b"KDMV", "vmdk"),
            (b"conectix", "vhd"),
        ];
        if let Some((_, kind)) = MAGIC.iter().find(|(m, _)| head.starts_with(m)) {
            return Self::Packed(kind);
        }
        let iso = head.get(0x8001..0x8006) == Some(b"CD001".as_slice());
        let partition_table = head.get(510..512) == Some([0x55, 0xaa].as_slice());
        if iso && !partition_table {
            Self::PlainIso
        } else {
            Self::Raw
        }
    }

    /// Bytes [`ImageFormat::detect`] needs to see.
    pub const HEAD_LEN: usize = 0x8006;

    /// Read the head of `path` and classify it. Anything that is not a
    /// readable regular file is `Raw`: the flash itself reports that it
    /// cannot be used — and a pipe or device node is never opened here,
    /// where reading it could block.
    pub fn of_file(path: &std::path::Path) -> Self {
        use std::io::Read;
        if !path.metadata().is_ok_and(|m| m.is_file()) {
            return Self::Raw;
        }
        let mut head = Vec::with_capacity(Self::HEAD_LEN);
        match std::fs::File::open(path) {
            Ok(f) => {
                let _ = f.take(Self::HEAD_LEN as u64).read_to_end(&mut head);
                Self::detect(&head)
            }
            Err(_) => Self::Raw,
        }
    }

    /// Why this image must not be flashed, if it must not.
    pub fn error(self) -> Option<String> {
        match self {
            Self::Packed(kind) => Some(format!(
                "This is a {kind} file, not a raw disk image. Unpack or convert it first; \
                 written as it is, the drive would hold the {kind} file and would not boot."
            )),
            _ => None,
        }
    }

    /// A caution to show before flashing, if there is one.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::PlainIso => Some(
                "This ISO has no partition table (typical for Windows installers). \
                 Written as it is, most computers will not boot it from USB.",
            ),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    #[test]
    fn test_image_info_from_path() {
        // Create a temporary file for testing
        let temp_dir = std::env::temp_dir();
        let test_path = temp_dir.join("test_image.img");

        // Write some data to get a known size
        if let Ok(mut file) = File::create(&test_path) {
            let _ = file.write_all(&[0u8; 1024 * 1024]); // 1 MB
        }

        let image_info = ImageInfo::from_path(test_path.clone());

        assert_eq!(image_info.name, "test_image.img");
        assert_eq!(image_info.path, test_path);
        // Size should be approximately 1 MB
        assert!((image_info.size_mb - 1.0).abs() < 0.1);

        // Cleanup
        let _ = std::fs::remove_file(test_path);
    }

    #[test]
    fn test_image_info_nonexistent_file() {
        let path = PathBuf::from("/nonexistent/test.img");
        let image_info = ImageInfo::from_path(path);

        assert_eq!(image_info.name, "test.img");
        assert_eq!(image_info.size_mb, 0.0);
    }

    #[test]
    fn picker_extensions() {
        for n in ["a.iso", "A.ISO", "disk.img", "x.raw", "fw.bin", "yocto.wic"] {
            assert!(has_image_extension(n), "{n}");
        }
        for n in [
            "a.txt", "iso", "a.iso.xz", "a.img.gz", ".iso", "a.zip", "a.qcow2", "a.dmg",
        ] {
            assert!(!has_image_extension(n), "{n}");
        }
    }

    fn head_with(magic: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; ImageFormat::HEAD_LEN];
        h[..magic.len()].copy_from_slice(magic);
        h
    }

    #[test]
    fn packed_formats_are_recognised_by_content() {
        let cases: &[(&[u8], &str)] = &[
            (&[0x1f, 0x8b, 0x08], "gzip"),
            (&[0xfd, b'7', b'z', b'X', b'Z', 0x00], "xz"),
            (b"BZh9", "bzip2"),
            (&[0x28, 0xb5, 0x2f, 0xfd], "zstd"),
            (b"PK\x03\x04", "zip"),
            (b"QFI\xfb", "qcow2"),
            (b"vhdxfile", "vhdx"),
            (b"KDMV", "vmdk"),
        ];
        for (magic, kind) in cases {
            let f = ImageFormat::detect(&head_with(magic));
            assert_eq!(f, ImageFormat::Packed(kind));
            assert!(f.error().is_some_and(|e| e.contains(kind)));
            // a short head still shows the magic
            assert_eq!(ImageFormat::detect(magic), ImageFormat::Packed(kind));
        }
    }

    #[test]
    fn iso_with_and_without_partition_table() {
        let mut plain = vec![0u8; ImageFormat::HEAD_LEN];
        plain[0x8001..0x8006].copy_from_slice(b"CD001");
        assert_eq!(ImageFormat::detect(&plain), ImageFormat::PlainIso);
        assert!(ImageFormat::PlainIso.warning().is_some());
        assert!(ImageFormat::PlainIso.error().is_none());

        let mut hybrid = plain.clone();
        hybrid[510] = 0x55;
        hybrid[511] = 0xaa;
        assert_eq!(ImageFormat::detect(&hybrid), ImageFormat::Raw);
    }

    #[test]
    fn raw_and_degenerate_input() {
        assert_eq!(ImageFormat::detect(&[]), ImageFormat::Raw);
        assert_eq!(ImageFormat::detect(&[0u8; 4096]), ImageFormat::Raw);
        assert!(ImageFormat::Raw.error().is_none() && ImageFormat::Raw.warning().is_none());
        // Missing files, directories and device nodes are never opened.
        for path in ["/nonexistent/x.img", "/", "/dev/zero"] {
            assert_eq!(
                ImageFormat::of_file(std::path::Path::new(path)),
                ImageFormat::Raw
            );
        }
    }

    #[test]
    fn of_file_reads_the_head() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.img.gz");
        std::fs::write(&p, [0x1f, 0x8b, 0x08, 0, 0]).unwrap();
        assert_eq!(ImageFormat::of_file(&p), ImageFormat::Packed("gzip"));
    }
}
