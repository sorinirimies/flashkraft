#![no_main]
use flashkraft_core::bmap::Bmap;
use libfuzzer_sys::fuzz_target;

// A block map decides which parts of a drive are written, and it may come
// from the network. Parsing must be total, and a map that parses must be
// one the pipeline can follow blindly: stretches in order, not overlapping,
// inside the image.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let Ok(map) = Bmap::parse(&text) else { return };
    assert!(map.block_size > 0);
    let mut end = 0u64;
    let mut total = 0u64;
    for (i, extent) in map.extents().iter().enumerate() {
        assert!(i == 0 || extent.offset >= end, "extents overlap");
        assert!(extent.len > 0);
        end = extent.offset + extent.len;
        assert!(end <= map.image_size, "extent outside the image");
        total += extent.len;
        if let Some(sum) = &extent.sha256 {
            assert_eq!(sum.len(), 64);
        }
    }
    assert_eq!(total, map.mapped_bytes());
});
