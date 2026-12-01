#![no_main]
use flashkraft_core::{ImageFormat, has_image_extension};
use libfuzzer_sys::fuzz_target;

// The first bytes of whatever file the user picks decide whether it is
// flashed. Detection must be total; a container that cannot be unpacked
// must always be an error, a raw or compressed image never.
fuzz_target!(|data: &[u8]| {
    let format = ImageFormat::detect(data);
    match format {
        ImageFormat::Packed(kind) => {
            assert!(format.error().is_some_and(|e| e.contains(kind)));
        }
        ImageFormat::Compressed(_) => {
            assert!(format.error().is_none() && format.warning().is_none());
        }
        ImageFormat::PlainIso => {
            assert!(format.error().is_none() && format.warning().is_some());
        }
        ImageFormat::Raw => {
            assert!(format.error().is_none() && format.warning().is_none());
        }
    }
    // Shorter input only ever limits detection: never a panic.
    let _ = ImageFormat::detect(&data[..data.len() / 2]);
    let _ = has_image_extension(&String::from_utf8_lossy(data));
});
