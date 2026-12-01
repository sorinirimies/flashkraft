//! Unit tests of [`super`] (`image_source.rs`).

use super::*;
use std::io::Write;

/// Data that compresses, but not to nothing.
fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i / 7) % 251) as u8 ^ (i % 13) as u8)
        .collect()
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn bz2(data: &[u8]) -> Vec<u8> {
    let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn xz(data: &[u8]) -> Vec<u8> {
    let mut e =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn zst(data: &[u8]) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest)
}

fn zip_of(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data, deflate) in entries {
        let method = if *deflate {
            zip::CompressionMethod::Deflated
        } else {
            zip::CompressionMethod::Stored
        };
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        w.start_file(*name, options).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn file(dir: &std::path::Path, name: &str, content: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

fn unpack(path: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    ImageSource::open(path)
        .unwrap()
        .read_to_end(&mut out)
        .unwrap();
    out
}

#[test]
fn compression_is_recognised_by_content() {
    let data = pattern(1000);
    assert_eq!(Compression::detect(&gz(&data)), Some(Compression::Gzip));
    assert_eq!(Compression::detect(&bz2(&data)), Some(Compression::Bzip2));
    assert_eq!(Compression::detect(&xz(&data)), Some(Compression::Xz));
    assert_eq!(Compression::detect(&zst(&data)), Some(Compression::Zstd));
    assert_eq!(
        Compression::detect(&zip_of(&[("a.img", &data, true)])),
        Some(Compression::Zip)
    );
    assert_eq!(Compression::detect(&data), None);
    assert_eq!(Compression::detect(&[]), None);
    for kind in [
        Compression::Gzip,
        Compression::Xz,
        Compression::Bzip2,
        Compression::Zstd,
        Compression::Zip,
    ] {
        assert!(!kind.name().is_empty());
    }
}

/// Every format unpacks to exactly the original bytes — whatever the file
/// is called.
#[test]
fn every_format_unpacks_to_the_original() {
    let dir = tempfile::tempdir().unwrap();
    // Larger than the input buffer and several decoder blocks.
    let data = pattern(3 * 1024 * 1024 + 4321);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("raw.img", data.clone()),
        ("a.img.gz", gz(&data)),
        ("a.img.bz2", bz2(&data)),
        ("a.img.xz", xz(&data)),
        ("a.img.zst", zst(&data)),
        ("deflated.zip", zip_of(&[("a.img", &data, true)])),
        ("stored.zip", zip_of(&[("a.img", &data, false)])),
        ("misnamed.iso", xz(&data)),
    ];
    for (name, packed) in cases {
        let path = file(dir.path(), name, &packed);
        assert!(
            unpack(&path) == data,
            "{name} did not unpack to the original"
        );
    }
}

#[test]
fn the_unpacked_length_is_known_for_raw_zip_and_xz() {
    let dir = tempfile::tempdir().unwrap();
    let data = pattern(200_000);
    let len = Some(data.len() as u64);

    let raw = probe(&file(dir.path(), "a.img", &data)).unwrap();
    assert_eq!((raw.compression, raw.unpacked_len), (None, len));
    assert_eq!(raw.flash_len(), data.len() as u64);

    let zip = probe(&file(
        dir.path(),
        "a.zip",
        &zip_of(&[("a.img", &data, true)]),
    ))
    .unwrap();
    assert_eq!(
        (zip.compression, zip.unpacked_len),
        (Some(Compression::Zip), len)
    );

    let xz_file = probe(&file(dir.path(), "a.xz", &xz(&data))).unwrap();
    assert_eq!(
        (xz_file.compression, xz_file.unpacked_len),
        (Some(Compression::Xz), len)
    );

    // These formats do not say: the file's length stands in as a lower bound.
    for (name, packed) in [
        ("a.gz", gz(&data)),
        ("a.bz2", bz2(&data)),
        ("a.zst", zst(&data)),
    ] {
        let p = probe(&file(dir.path(), name, &packed)).unwrap();
        assert_eq!(p.unpacked_len, None, "{name}");
        assert_eq!(p.flash_len(), packed.len() as u64, "{name}");
    }
}

#[test]
fn an_xz_index_that_does_not_add_up_gives_no_length() {
    let dir = tempfile::tempdir().unwrap();
    let data = pattern(50_000);
    let one = xz(&data);

    // Two streams in one file: the index of the last one is not the whole.
    let mut two = one.clone();
    two.extend_from_slice(&one);
    let path = file(dir.path(), "two.xz", &two);
    assert_eq!(probe(&path).unwrap().unpacked_len, None);
    let mut doubled = data.clone();
    doubled.extend_from_slice(&data);
    assert!(unpack(&path) == doubled, "both streams are unpacked");

    // A damaged footer, and a file too short to have one.
    let mut bad = one.clone();
    let end = bad.len();
    bad[end - 1] = b'X';
    assert_eq!(
        probe(&file(dir.path(), "bad.xz", &bad))
            .unwrap()
            .unpacked_len,
        None
    );
    assert_eq!(
        probe(&file(dir.path(), "short.xz", &one[..10]))
            .unwrap()
            .unpacked_len,
        None
    );
}

#[test]
fn the_image_in_a_zip_is_the_largest_image_file() {
    let dir = tempfile::tempdir().unwrap();
    let image = pattern(5000);
    let readme = vec![b'r'; 9000]; // larger, but not an image
    let small = pattern(100);
    let archive = zip_of(&[
        ("README.txt", &readme, true),
        ("small.img", &small, true),
        ("sub/os.img", &image, true),
    ]);
    let path = file(dir.path(), "bundle.zip", &archive);
    assert_eq!(probe(&path).unwrap().unpacked_len, Some(5000));
    assert!(unpack(&path) == image);

    // Without any image extension the largest file is taken.
    let other = zip_of(&[("a", &small, true), ("b", &readme, false)]);
    assert!(unpack(&file(dir.path(), "other.zip", &other)) == readme);
}

#[test]
fn a_zip_that_cannot_be_used_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let empty = zip_of(&[]);
    let err = ImageSource::open(&file(dir.path(), "empty.zip", &empty)).unwrap_err();
    assert!(err.contains("contains no file"), "{err}");

    let mut cut = zip_of(&[("a.img", &pattern(5000), true)]);
    cut.truncate(cut.len() / 2);
    assert!(ImageSource::open(&file(dir.path(), "cut.zip", &cut)).is_err());
}

#[test]
fn a_damaged_zip_entry_fails_its_crc() {
    let dir = tempfile::tempdir().unwrap();
    let data = pattern(50_000);
    let mut archive = zip_of(&[("a.img", &data, false)]);
    // Stored entry: flip a byte of the data itself.
    let at = archive.len() / 2;
    archive[at] ^= 0xff;
    let mut out = Vec::new();
    let err = ImageSource::open(&file(dir.path(), "bad.zip", &archive))
        .unwrap()
        .read_to_end(&mut out)
        .unwrap_err();
    assert!(err.to_string().contains("CRC"), "{err}");
}

#[test]
fn truncated_compressed_files_are_read_errors_not_short_images() {
    let dir = tempfile::tempdir().unwrap();
    let data = pattern(400_000);
    for (name, mut packed) in [
        ("a.gz", gz(&data)),
        ("a.xz", xz(&data)),
        ("a.bz2", bz2(&data)),
    ] {
        packed.truncate(packed.len() / 2);
        let mut out = Vec::new();
        let result = ImageSource::open(&file(dir.path(), name, &packed))
            .and_then(|mut s| s.read_to_end(&mut out).map_err(|e| e.to_string()));
        assert!(result.is_err(), "{name}: a cut file must not look complete");
    }
}

#[test]
fn progress_follows_the_compressed_input() {
    let dir = tempfile::tempdir().unwrap();
    let data = pattern(2 * 1024 * 1024);
    let mut source = ImageSource::open(&file(dir.path(), "a.gz", &gz(&data))).unwrap();
    assert_eq!(source.len(), None);
    assert!(!source.is_empty());
    assert!(source.estimated_total(0) >= 1, "never zero");

    let mut buf = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    let mut last = 0.0;
    loop {
        let n = source.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        written += n as u64;
        let fraction = source.input_fraction();
        assert!(fraction >= last && fraction <= 1.0);
        assert!(source.estimated_total(written) >= written);
        last = fraction;
    }
    assert_eq!(source.input_fraction(), 1.0);
    assert_eq!(source.estimated_total(written), written, "exact at the end");

    // A known length is the total from the first byte on.
    let raw = ImageSource::open(&file(dir.path(), "a.img", &data)).unwrap();
    assert_eq!(raw.estimated_total(10), data.len() as u64);
    assert!(format!("{raw:?}").contains("ImageSource"));
}

#[test]
fn missing_and_empty_files() {
    let dir = tempfile::tempdir().unwrap();
    assert!(probe(&dir.path().join("nope.img")).is_err());
    assert!(ImageSource::open(&dir.path().join("nope.img")).is_err());
    let empty = ImageSource::open(&file(dir.path(), "empty.img", b"")).unwrap();
    assert!(empty.is_empty());
    assert_eq!(empty.input_fraction(), 1.0);
}

#[test]
fn xz_varints() {
    let mut at = 0;
    assert_eq!(xz_varint(&[0x05], &mut at), Some(5));
    at = 0;
    assert_eq!(xz_varint(&[0x80, 0x01], &mut at), Some(128));
    assert_eq!(at, 2);
    at = 0;
    assert_eq!(xz_varint(&[0x80], &mut at), None, "unterminated");
    at = 0;
    assert_eq!(xz_varint(&[0xff; 12], &mut at), None, "too long");
}

/// zstd files may hold many frames (pzstd, `zstd -T`, our own backups) and
/// skippable frames between them: all of it is one image.
#[test]
fn zstd_files_of_several_frames_unpack_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (pattern(300_000), pattern(70_000), pattern(5));
    let skippable = |payload: &[u8]| {
        let mut frame = 0x184d_2a53u32.to_le_bytes().to_vec();
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload);
        frame
    };
    let mut packed = skippable(b"leading metadata");
    packed.extend(zst(&a));
    packed.extend(skippable(b""));
    packed.extend(zst(&b));
    packed.extend(zst(&c));
    // The file must start with a data frame to be recognised; put one first.
    let mut file_bytes = zst(b"");
    file_bytes.extend(packed);

    let expected: Vec<u8> = [a, b, c].concat();
    assert!(unpack(&file(dir.path(), "multi.zst", &file_bytes)) == expected);
}

#[test]
fn a_zstd_file_cut_between_or_inside_frames_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut two = zst(&pattern(100_000));
    let first_len = two.len();
    two.extend(zst(&pattern(100_000)));

    for cut in [first_len + 2, first_len + 9, two.len() - 3] {
        let mut out = Vec::new();
        let result = ImageSource::open(&file(dir.path(), "cut.zst", &two[..cut]))
            .unwrap()
            .read_to_end(&mut out);
        assert!(result.is_err(), "cut at {cut} must not look complete");
    }
    // Cut exactly between two frames is a valid, shorter file.
    assert!(unpack(&file(dir.path(), "one.zst", &two[..first_len])) == pattern(100_000));
}
