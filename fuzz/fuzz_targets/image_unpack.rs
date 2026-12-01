#![no_main]
use std::io::Read;

use flashkraft_core::image_source::{ImageSource, probe};
use libfuzzer_sys::fuzz_target;

// Any file can be picked as an image, and compressed ones are parsed: zip
// directories, the xz index, four decoders. Whatever the bytes, opening and
// unpacking must end in data or an error — never a panic, never more output
// than the cap below (a decompression bomb only costs time, not memory: the
// pipeline streams, and so does this).
fuzz_target!(|data: &[u8]| {
    let Ok(dir) = tempfile::tempdir() else { return };
    let path = dir.path().join("image");
    if std::fs::write(&path, data).is_err() {
        return;
    }
    let Ok(probed) = probe(&path) else { return };
    assert_eq!(probed.file_len, data.len() as u64);
    let Ok(mut source) = ImageSource::open(&path) else {
        return;
    };
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    while total < 64 * 1024 * 1024 {
        match source.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n as u64,
        }
        let fraction = source.input_fraction();
        assert!((0.0..=1.0).contains(&fraction));
        assert!(source.estimated_total(total) >= total);
    }
});
