#![no_main]
use flashkraft_core::checksum::{find_in_sums, parse_sha256};
use libfuzzer_sys::fuzz_target;

// Checksum files come from the network (downloaded next to an image) and
// decide whether an image is flashed. Parsing must be total, and whatever
// it returns must be a well-formed lower-case SHA-256.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (name, sums) = text.split_once('\n').unwrap_or(("image.iso", &text));
    if let Some(hash) = find_in_sums(sums, name) {
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(parse_sha256(&hash).as_deref(), Some(hash.as_str()));
    }
    let _ = parse_sha256(&text);
});
