# Contributing

## Set up

```sh
cargo install just nu          # the task runner and the shell its recipes use
just install-tools             # git-cliff, cargo-audit/deny/fuzz/llvm-cov/outdated/machete
```

Rust 1.90 or newer builds everything except `flashkraft-web`, which needs
1.98 (Topcoat).

## The loop

```sh
just test          # cargo test --workspace --all-features
just check-all     # what CI runs: fmt, clippy -D warnings, tests, docs, versions, unused deps, script tests
```

A change is done when `just check-all` is green.

Nothing in the test suite touches a real drive. To exercise the flash
pipeline against a block device, use a loop device:

```sh
just test-loop     # asks through sudo; needs losetup and mkfs.vfat
```

The pictures in the README (`docs/media/`) are generated, in demo mode, by
`just media`: VHS tapes for the terminal UI and the command line, the app
itself for the GUI (`FLASHKRAFT_SHOT`, any OS), a headless Chromium for the
web dashboard. A change that alters a screen should regenerate the ones it
touches — see "Regenerating the screenshots" in the README.

To look at a front-end without any hardware:

```sh
FLASHKRAFT_DEMO=1 cargo run -p flashkraft-tui
FLASHKRAFT_DEMO=1 cargo run -p flashkraft
just demo-web
```

Demo mode shows fake drives and simulates writes; it never opens a device
and never asks for a password.

## Where things go

- Logic that more than one front-end needs belongs in `flashkraft-core`.
  The three front-ends are meant to *behave* the same; when you change what
  one does around flashing, check the other two (the table in
  [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#what-the-front-ends-share)).
- Everything that decides whether a drive may be erased goes through
  `validate_targets`. Do not add a second check next to it.
- Code that needs root goes through `with_effective_root`, for one
  operation at a time. Read [SECURITY.md](SECURITY.md) first.
- `unsafe` is denied workspace-wide; each use carries
  `#[allow(unsafe_code, reason = "…")]`.
- Scripts are Nushell (`scripts/`), with tests in `scripts/tests/`. A `just`
  recipe longer than a line calls a script.

## Tests

- Unit tests sit next to the code; long ones in `<module>_tests.rs`.
- Tests must not read or write your real settings. The stores are in-memory
  under `cfg(test)`; a test that needs a file uses a `tempfile` directory.
- `crates/flashkraft-web/tests/` starts the real server; `demo_flash.rs`
  runs whole flashes through the HTTP API in demo mode.
- `crates/flashkraft-core/tests/real_tools.rs` checks unpacking, backups and
  formatting against `gzip`, `xz`, `zstd`, `fsck.vfat` … themselves; a tool
  that is not installed is skipped.
- `cargo clippy -p flashkraft-core --no-default-features --target
  x86_64-pc-windows-gnu` (or `aarch64-apple-darwin`) checks the Windows and
  macOS code from Linux — without the downloader the crate needs no C
  toolchain.
- Platform code that cannot run on Linux (Win32, `diskutil`) keeps its
  parsing in pure functions that are compiled for tests on every platform.
- New parser or new input from outside the process? Add a fuzz target in
  `fuzz/fuzz_targets/` (`just fuzz <target> 60`).

```sh
just coverage      # target/llvm-cov/html/index.html
```

## Commits and releases

[Conventional Commits](https://www.conventionalcommits.org) — the changelog
is generated from them by git-cliff; do not edit `CHANGELOG.md` by hand.
Releases are cut with `just release X.Y.Z`.

## Platforms

Linux is the reference. If you can test on macOS or Windows, the most
useful contribution is a report of a complete flash on real hardware — what
worked, what the log said — see the platform table in the README.
