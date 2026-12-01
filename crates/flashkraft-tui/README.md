# flashkraft-tui

The Ratatui terminal interface for FlashKraft, a pure-Rust OS image writer with removable-drive detection, progress reporting, and write-back verification — for one drive or several at once.

```sh
cargo install flashkraft-tui
flashkraft-tui
FLASHKRAFT_DEMO=1 flashkraft-tui     # fake drives, simulated writes, no password
```

Writing a raw device needs root: the program asks once through `sudo` when it starts, then runs as you and becomes root only to open the device.

See the [FlashKraft repository](https://github.com/sorinirimies/flashkraft) for installation, usage, architecture, and safety documentation.
