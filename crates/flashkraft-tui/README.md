# flashkraft-tui

The Ratatui terminal interface for FlashKraft, a pure-Rust OS image writer with removable-drive detection, progress reporting, and write-back verification — for one drive or several at once.

```sh
cargo install flashkraft-tui
flashkraft-tui
FLASHKRAFT_DEMO=1 flashkraft-tui     # fake drives, simulated writes, no password
```

With a command it is a tool for scripts:

```sh
flashkraft-tui list
flashkraft-tui flash https://example.org/image.img.xz /dev/sdb --yes
flashkraft-tui backup /dev/sdb stick.img.zst
flashkraft-tui clone /dev/sdb /dev/sdc
flashkraft-tui format /dev/sdb
flashkraft-tui check /dev/sdb
```

After a flash, mounted USB contents are shown with directories first and names sorted case-insensitively. Sort keys are cached during each scan.

Writing a raw device needs root: the program asks once through `sudo` when it starts, then runs as you and becomes root only to open the device.

See the [FlashKraft repository](https://github.com/sorinirimies/flashkraft) for installation, usage, architecture, and safety documentation.
