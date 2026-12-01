#![no_main]
use flashkraft_core::mounts;
use libfuzzer_sys::fuzz_target;

// The mount table decides what gets unmounted before a flash and which
// drives count as system drives; it is text the kernel writes with octal
// escapes. Parsing must be total, and decoding must not grow the text.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let table = mounts::parse(&text);
    assert!(table.len() <= text.lines().count());
    for entry in &table {
        assert!(!entry.device.is_empty() && !entry.mount_point.is_empty());
        let _ = mounts::is_partition_of(&entry.device, &entry.mount_point);
        let _ = mounts::for_device(&table, &entry.device);
        let _ = mounts::mount_point_of(&table, &entry.mount_point);
    }
    for field in text.split_ascii_whitespace() {
        let decoded = mounts::unescape(field);
        // Every escape is 4 bytes for 1; an invalid byte becomes U+FFFD (3).
        assert!(decoded.len() <= field.len().saturating_mul(3));
        if !field.contains('\\') {
            assert_eq!(decoded, field);
        }
    }
});
