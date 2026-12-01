# FlashKraft

The Iced desktop interface for FlashKraft, a pure-Rust OS image writer with removable-drive detection, a confirmation dialog before anything is erased, progress reporting, and write-back verification — for one drive or several at once.

```sh
cargo install flashkraft
flashkraft
```

The window never runs as root. On Linux a flash asks for your password through `pkexec` (polkit) and runs in a small headless helper process.

See the [FlashKraft repository](https://github.com/sorinirimies/flashkraft) for installation, usage, architecture, and safety documentation.
