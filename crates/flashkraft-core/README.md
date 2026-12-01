# flashkraft-core

The engine behind FlashKraft's terminal, desktop and web front-ends: removable-drive detection, the checks that decide whether a drive may be erased, and a verified raw-device flash pipeline — for one drive or several at once. Images may be compressed (`xz`, `gz`, `bz2`, `zst`, `zip`; unpacked while writing), come from a URL, carry a published checksum or a block map; drives can be backed up, cloned, formatted and checked for fake capacity.

The `download` feature (on by default) brings an HTTP client with TLS; without it the crate is pure Rust.

```rust,no_run
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};
use flashkraft_core::{MultiUpdate, spawn_multi_flash};

let cancel = Arc::new(AtomicBool::new(false));
let updates = spawn_multi_flash(
    Path::new("debian.iso"),
    &[PathBuf::from("/dev/sdb")],
    4,
    cancel,
);
for update in updates {
    if let MultiUpdate::Finished(summary) = update {
        println!("{} written, {} failed", summary.succeeded.len(), summary.failed.len());
    }
}
```

Call `flashkraft_core::domain::validate_targets` on freshly detected drives before you start a flash: the pipeline writes to the path it is given.

See the [FlashKraft repository](https://github.com/sorinirimies/flashkraft) for the architecture, the privilege model and the safety documentation.
