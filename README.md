<div align="center">

<img src="assets/icons/flashkraft-256.png" width="128" alt="FlashKraft icon">

# FlashKraft

**Write an OS image to one USB stick — or ten at once — from your terminal, your desktop or your browser.**

Pure Rust from the UI down to the block device: no Electron, no `dd`, no shell scripts. Verified writes, safe drive selection, 43 themes.

[![Crates.io](https://img.shields.io/crates/v/flashkraft)](https://crates.io/crates/flashkraft)
[![docs.rs](https://docs.rs/flashkraft-core/badge.svg)](https://docs.rs/flashkraft-core)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![CI](https://github.com/sorinirimies/flashkraft/actions/workflows/ci.yml/badge.svg)](https://github.com/sorinirimies/flashkraft/actions/workflows/ci.yml)
[![Audit](https://github.com/sorinirimies/flashkraft/actions/workflows/security.yml/badge.svg)](https://github.com/sorinirimies/flashkraft/actions/workflows/security.yml)
[![Fuzz](https://github.com/sorinirimies/flashkraft/actions/workflows/fuzz.yml/badge.svg)](https://github.com/sorinirimies/flashkraft/actions/workflows/fuzz.yml)

[![TUI installs](https://img.shields.io/crates/d/flashkraft-tui?label=flashkraft-tui%20installs&logo=rust&color=orange)](https://crates.io/crates/flashkraft-tui)
[![GUI installs](https://img.shields.io/crates/d/flashkraft?label=flashkraft%20installs&logo=rust&color=orange)](https://crates.io/crates/flashkraft)
[![Web installs](https://img.shields.io/crates/d/flashkraft-web?label=flashkraft-web%20installs&logo=rust&color=orange)](https://crates.io/crates/flashkraft-web)

<img src="docs/media/tui-workflow.gif" alt="FlashKraft terminal UI flashing three drives at once" width="900">

</div>

---

## Choose your front-end

Same engine, same 43 themes, same safety checks — pick whichever fits how you work.

| Binary | What | Best for |
|---|---|---|
| [`flashkraft-tui`](crates/flashkraft-tui) | Terminal UI ([Ratatui](https://ratatui.rs)) | SSH, headless boxes, keyboard people |
| [`flashkraft`](crates/flashkraft-gui) | Desktop GUI ([Iced](https://iced.rs)) | Mouse, native file dialogs |
| [`flashkraft-web`](crates/flashkraft-web) | Web dashboard ([Topcoat](https://github.com/tokio-rs/topcoat)) | Flashing one or many drives from a browser tab |

### 🖥️ Terminal UI — `flashkraft-tui`

Keyboard-driven, built-in file explorer, live theme preview, and a per-drive progress view.

| Pick the image | Mark several drives | Flash them all |
|---|---|---|
| ![](docs/media/tui-select-image.png) | ![](docs/media/tui-select-drive.png) | ![](docs/media/tui-flashing.png) |

Earlier flashes — from any of the three front-ends — are listed under the path field, and a URL can be typed instead of a path.

![Theme cycling](docs/media/tui-themes.gif)

**Drive tools** (`F2` or `Ctrl+O`): back a drive up, clone it, format it as an ordinary FAT stick, or test whether it holds what it claims — a few keys each, with the request spelled out before anything is erased.

![Drive tools in the terminal UI](docs/media/tui-tools.gif)

**On the command line** the same binary is a tool for scripts — `list`, `flash`, `clone`, `backup`, `format`, `check` (see [Command line](#command-line)). It asks before erasing and refuses what the interface would refuse:

![The command line](docs/media/tui-cli.gif)

```sh
cargo install flashkraft-tui && flashkraft-tui
```

### 🪟 Desktop GUI — `flashkraft`

Cards that light up as each step is done, a drive picker with one-click multi-select, and a card per drive while flashing.

| Ready to flash | Mark several drives |
|---|---|
| ![](docs/media/gui-ready.png) | ![](docs/media/gui-batch.png) |

| Flashing three drives | Done |
|---|---|
| ![](docs/media/gui-flashing.png) | ![](docs/media/gui-complete.png) |

Nothing is erased before a dialog names every drive; an image can be given as a URL; and the **tools** button in the header opens the drive tools (back up, clone, format, capacity check). Recent flashes of all three front-ends are listed in Settings.

| Confirm before erasing | Image from a URL | Recent flashes |
|---|---|---|
| ![](docs/media/gui-confirm.png) | ![](docs/media/gui-url.png) | ![](docs/media/gui-settings.png) |

| Drive tools | Review before it runs | A capacity check at work |
|---|---|---|
| ![](docs/media/gui-tools.png) | ![](docs/media/gui-tools-review.png) | ![](docs/media/gui-tools-running.png) |

```sh
cargo install flashkraft
```

### 🌐 Web dashboard — `flashkraft-web`

A local, server-rendered page ([Topcoat](https://github.com/tokio-rs/topcoat)) in the same visual language. It lists the connected drives, shows whether an image fits each one, and **flashes one or several drives at once** with per-drive progress. Drives appear live over a WebSocket — plug a stick in and the table updates.

![Web dashboard](docs/media/web-wide.png)

![Flashing three drives from the browser](docs/media/web-flashing.png)

Under the buttons: **From URL…** downloads an image (with its checksum) and **Drive tools…** backs a drive up, clones it, formats it or checks it for fake capacity. The server re-checks every drive, and a tool that erases a drive must name that drive again in the request.

| Drive tools | Flash from a URL | A capacity check at work |
|---|---|---|
| ![](docs/media/web-tools.png) | ![](docs/media/web-url.png) | ![](docs/media/web-tool.png) |

<details>
<summary>Medium, narrow and history views</summary>

| Medium | Narrow | History |
|---|---|---|
| ![](docs/media/web-medium.png) | ![](docs/media/web-narrow.png) | ![](docs/media/web-history.png) |

</details>

- Responsive on the same breakpoints as the TUI (wide ≥ 980 px, medium ≥ 700 px, narrow below)
- All 43 themes as CSS custom properties; `?theme=Nord`, or the one saved by the TUI
- `?image=/path/to.iso` checks the image against every drive
- JSON API: `/api/drives`, `/api/flash`, `/api/flash/cancel`, `/api/tool`, `/api/tool/cancel`, `/api/download`, `/api/download/cancel`, `/api/browse`, `/api/history`, `/api/themes`, `/api/health` ([details](crates/flashkraft-web/README.md#api))
- **Flash from the browser:** type an image path, pick one in the server-side file browser or give a URL to download, tick the drives, press **Flash**, confirm the dialog. Progress streams per drive; **Cancel all** stops everything
- `--read-only` turns flashing off completely

```sh
cargo install flashkraft-web
flashkraft-web                 # live mode needs the Topcoat bundle, see `just bundle-web`
flashkraft-web --demo          # fake drives, simulated writes
flashkraft-web --read-only     # never flash from the browser
```

#### Why flashing from a web page is safe

A page that can erase disks has to be hard to abuse. Every flash must pass **all** of these on the server:

1. **Loopback only.** Flashing is offered only when the server is bound to `127.0.0.1`/`::1` (the default). Bind elsewhere and it silently becomes read-only. `--read-only` disables it outright.
2. **No DNS rebinding.** The `Host` header must be `localhost` / a loopback address.
3. **Per-session token.** A random 128-bit token (`x-flashkraft-token`) is generated at start-up and embedded only in pages the server serves, so another website cannot read it. It is compared in constant time.
4. **No cross-site requests.** Topcoat's origin policy rejects cross-origin POSTs, and the endpoint only accepts `application/json` (browsers will not send that cross-site without a pre-flight, which is never granted).
5. **Server-side re-validation.** Device paths from the browser are only *names*: each one is matched against a fresh drive scan and re-checked by the same function the TUI and GUI use — system drives, read-only media, too-small drives and images that cannot be written (7z, virtual disks) are refused. Arbitrary paths such as `/dev/sda` or `/etc/passwd` never reach the writer.
6. **Explicit confirmation.** The request must state the exact number of drives being erased (the UI shows a dialog listing each one).
7. **One job at a time**, at most 16 drives.

Privileges follow the TUI model (see [Privileges](#privileges)). A server that cannot flash — `--read-only`, `--demo`, or bound to a network address — never asks for a password.

## Flash several drives at once

Mark any number of drives, press flash, and each gets its own worker, progress bar and verification.

- **TUI:** in the drive list press `m` on each drive, then `Enter`
- **Web:** tick the drives in the table, press **Flash N drives**
- **GUI:** open *Select target* and click **+ Add** on each drive, then **Use N marked**
- Up to **4 drives are written in parallel** (USB hubs share bandwidth); the rest queue
- One failing drive never stops the others — you get a per-drive verdict at the end
- **Cancel** stops everything; queued drives never start, and the batch is only reported as stopped once no drive is being written any more
- Drives that were written are recorded in the history even when another drive of the batch failed
- Every drive is checked with the same safety rules as a single flash (no system disks, no read-only media, must be big enough)

Under the hood it is [`flashkraft_core::spawn_multi_flash`](crates/flashkraft-core/src/multi_flash.rs): one `Receiver<MultiUpdate>` carrying tagged per-device updates and one final summary, plus `MultiState` to fold the stream into UI state.

## Features

**Images**

- 📦 **Compressed images, unpacked while writing** — `.xz`, `.gz`, `.bz2`, `.zst`, `.zip`, recognised by content, with pure-Rust decoders and no temp file
- 🌍 **Flash from a URL** — in all three front-ends; downloads resume after a dropped connection and are checked before a drive is erased
- 🧾 **Published checksums are honoured** — when `SHA256SUMS` or `<image>.sha256` lies next to the image (the downloader fetches it), an image that does not match is not flashed
- 🗺️ **Block maps** — with a `.bmap` next to the image only the blocks that hold data are written, each range checked against the map
- 🚫 **No silent bad flashes** — a container that cannot be unpacked (`.7z`, `.qcow2`, `.vhdx`, …) is refused instead of written as it is; an ISO without a partition table (typical for Windows installers) gets a warning

**Writing**

- ⚡ **Pure-Rust flash engine** — `std::fs`, `nix` ioctls and `sha2`; no `dd`
- 🔒 **Verified writes** — the image is hashed (SHA-256) while it is written; the device is then read back from the medium, not from the page cache, and compared
- 📈 **Progress that means something** — written data is forced to the device every 32 MiB, so the bar follows the drive, not the kernel's write cache
- 🧲 **Unmounts** every partition of the target first, including ones mounted at paths with spaces
- 🔄 **Partition-table refresh** — `BLKRRPART`, so the stick boots first time
- 🧮 **Several drives at once**, with a verdict per drive

**Safety**

- 🛡️ **Safe drive selection** — system drives blocked (also when the system sits on LVM/LUKS on that disk, or swaps to it), the drive that holds the image blocked, undersized and read-only drives refused, huge drives warned
- ✋ **Confirmation in every front-end** before anything is erased, naming each drive
- 🌐 **Guarded web flashing** — loopback only, session token, server-side re-validation, explicit confirmation

**Beyond flashing** — in every front-end (TUI: `F2` / `Ctrl+O` · GUI: the tools button in the header · web: **Drive tools…**) and on the [command line](#command-line)

- 💾 **Back a drive up** to `.img`, `.img.gz`, `.img.zst` or `.img.xz`, with its checksum
- 👯 **Clone** one drive onto others
- 🧹 **Format** a drive as an ordinary FAT stick again
- 🕵️ **Check for fake capacity** — find drives that claim more than they hold
- 🤖 **Scriptable** — every command has `--json` output and meaningful exit codes

**Everywhere**

- 🔌 **Hot-plug aware** — the drive list updates when you plug or unplug, or put a card into a reader
- 🕓 **One history** — flashes from the TUI, GUI, web and command line are shown together
- 🎨 **43 themes** shared by all three front-ends (`flashkraft-core`)
- 🧪 **Demo mode** — `FLASHKRAFT_DEMO=1` shows fake drives and *simulates* writes; it can never touch a real device and never asks for a password

## Platform support

| | Linux | macOS | Windows |
|---|---|---|---|
| Automated tests | unit tests, fuzzing, HTTP end-to-end in demo mode | unit tests in CI | unit tests in CI |
| A full flash on a real device | ✅ (and `just test-loop` on a loop device) | ⚠️ **not yet confirmed** | ⚠️ **not yet confirmed** |
| Drives offered | USB disks, SD cards in built-in readers | external USB disks | USB disks |
| Getting root | asks through `sudo` / `pkexec`; or setuid install | asks through `sudo` (TUI, web); or setuid install | run as Administrator |
| Hot-plug | ✅ | ✅ | drive letters only |
| `format` | ✅ | ✗ | ✗ |

Linux is where FlashKraft is developed and used. The macOS and Windows code paths (unmounting, capacity check, sector-aligned raw I/O, volume locking, privilege drop) follow each platform's rules, compile, and pass their unit tests in CI — but a complete flash on those systems has not been confirmed by the maintainers. Treat them as experimental and please report what you see.

## Supported images

| | |
|---|---|
| Raw disk images | `.iso` (hybrid), `.img`, `.raw`, `.bin`, `.wic` |
| Compressed, unpacked while writing | `.xz`, `.gz`, `.bz2`, `.zst` (also multi-frame), `.zip` (the largest image inside) |
| From the network | any of the above by `https://` / `http://` URL |
| Another drive | `flashkraft-tui clone` |

The kind of file is decided by its first bytes, not by its name. Unpacking is checked against `gzip`, `xz`, `bzip2`, `zstd` and `zip` themselves in the test suite.

For raw images, zip and xz the unpacked size is known up front, so a drive that is too small is refused before it is touched. gzip, bzip2 and zstd do not record it reliably: there the drive list judges by the compressed size, and the flash stops if the image turns out to be larger than the drive.

**Not supported** — refused with an explanation rather than written: `7z` and virtual-disk containers (`qcow2`, `vhd`, `vhdx`, `vmdk`). Convert them first (`qemu-img convert -O raw`).

**Windows installation ISOs** are not prepared for USB booting: FlashKraft writes images as they are, and most Windows ISOs have no partition table. It warns and lets you go on. Making them bootable (partitioning, copying files, splitting `install.wim`) is not implemented.

### Checksums and block maps

Put next to the image — or let the downloader fetch them:

- `SHA256SUMS`, `sha256sum.txt`, `<image>.sha256` … — the image must match before the drive is touched. The checksum is of the file as published (the compressed file, for a compressed image).
- `<image>.bmap` (as written by `bmaptool create`; for `a.wic.xz` also `a.wic.bmap` and `a.bmap`) — only mapped blocks are written and verified; the rest of the drive is left as it is.

## How flashing works

```
TUI / GUI / web                      always running as you, never as root
  └─ flash worker (flashkraft_core::flash_worker)
       └─ pipeline thread (flashkraft_core::flash_helper)
            1. CHECK       — image exists, is not empty, can be unpacked or written as it is, and
                             matches its published checksum if there is one; target is a whole disk
            2. UNMOUNTING  — unmounts every partition of the target
            3. OPEN        — opens the target once, exclusively, and reads its exact capacity
            4. WRITING     — copies the image in 4 MiB blocks (unpacking it on the fly; only the
                             mapped blocks with a block map), hashing it on the way, and forces
                             the data to the device every 32 MiB
            5. SYNCING     — fsyncs the retained handle
            6. REREADING   — refreshes the partition table through that handle
            7. VERIFYING   — drops the cached pages, reads back what was written, compares SHA-256
            8. DONE
```

The handle opened in step 3 is used to the end, so `/dev/sdb` cannot come to mean a different device between writing and verification.

### Privileges

Writing a raw device needs root. FlashKraft never runs its interface as root; it becomes root for single operations (open the device node, unmount, two ioctls) and drops back at once, under a process-wide lock.

| Front-end | Plain install (`cargo install`, packages) | setuid-root binary (optional) |
|---|---|---|
| TUI, web | re-starts itself once through `sudo` (or `pkexec`) when launched, then drops to your user and groups | no prompt |
| GUI on macOS | — (use the TUI, or a setuid install) | no prompt |
| GUI on Linux | starts a small headless helper through `pkexec` for each flash; the window itself stays unprivileged | no prompt |

- Root is only ever used to open **device nodes**. A regular file you cannot write stays unwritable.
- The GUI's helper takes its image and devices from the command line, so it trusts nothing about them: it runs only when started by root (it cannot be used to borrow a setuid bit), drops to your user to read the image, and flashes only drives that its **own** drive detection finds and that pass the same checks as in the UI.
- Starting a front-end from a root shell is refused: there is no user to drop to.

A setuid install is optional and only saves the password prompt:

```sh
sudo install -o root -g root -m 4755 target/release/flashkraft-tui /usr/local/bin/
```

Prefer it for the TUI. A setuid GUI works, but it puts a graphics stack into a process that can become root; the `pkexec` helper keeps the two apart. See [SECURITY.md](SECURITY.md).

### The flash worker

Every front-end drives the pipeline through one shared worker ([`flash_worker.rs`](crates/flashkraft-core/src/flash_worker.rs)) instead of its own bridge code:

- **Exactly one verdict.** The stream always ends with one `Completed` or `Failed` — even if the pipeline thread panics or exits silently — so a UI can never wait forever.
- **No polling.** The worker blocks on the pipeline's channel and forwards updates the instant they exist.
- **Honest cancel.** A cancel is reported only after the pipeline thread has really stopped writing the device. All three front-ends wait for that: the screen says "Stopping…" until the drive is released.
- **Typed stages.** Updates carry the stage as a value (`FlashUpdate::Stage`), not as a label to be compared.
- **One progress model.** Writing is the first half of the bar and verification the second, for one drive or many, in every front-end ([`overall_progress`](crates/flashkraft-core/src/flash_helper/mod.rs)).
- **Pre-flight.** Missing, empty, non-regular or non-UTF-8 paths are rejected with a precise message before any thread starts.

### Why not `dd`?

| | `dd` | FlashKraft |
|---|---|---|
| Shell dependency | ✗ bash, coreutils | ✓ pure Rust |
| Progress | `\r`-terminated, locale-dependent | ✓ typed events |
| Write verification | ✗ none | ✓ SHA-256 read-back from the medium |
| Compressed image | ✗ pipe it yourself | ✓ unpacked while writing |
| Damaged download | ✗ written | ✓ checked against the published checksum |
| Partition-table refresh | ✗ not done | ✓ `BLKRRPART` |
| Several drives at once | ✗ one process each | ✓ one click |
| Error reporting | ✗ exit code | ✓ message on every failure path |

## Command line

`flashkraft-tui` without arguments is the interface; with a command it is a tool for scripts. The commands use the same drive detection, the same checks and the same pipeline.

```sh
flashkraft-tui list                                  # drives that can be flashed, and why others cannot
flashkraft-tui flash debian.iso /dev/sdb             # asks before erasing
flashkraft-tui flash https://…/image.img.xz /dev/sdb /dev/sdc --yes
flashkraft-tui flash image.img /dev/sdb --sha256 2cf24d…  # refuse a file that differs
flashkraft-tui clone /dev/sdb /dev/sdc               # drive → drive
flashkraft-tui backup /dev/sdb stick.img.zst         # drive → image (+ stick.img.zst.sha256)
flashkraft-tui format /dev/sdb --label DATA          # one FAT partition: an ordinary stick again
flashkraft-tui check /dev/sdb                        # fake-capacity test (erases the drive)
```

- **Nothing is erased without consent**: `--yes`, or a typed `yes` when run at a terminal. Without either the command refuses.
- **Drives must be detected ones** (`list`) and pass the same checks as in the interface; a path such as `/dev/sda` or a regular file is refused.
- **`--json`** prints one JSON object per line on stdout (progress, then the result); readable progress goes to stderr.
- **Exit status**: `0` done · `1` failed (also: `check` found a fake drive) · `2` refused before anything was touched.
- `check` writes and reads back samples across the drive in seconds; `--full` tests every byte. `format` is Linux only for now. The interfaces offer the same four tools; there a clone has one target.

## Keyboard (TUI)

| Screen | Keys |
|---|---|
| Select image | `i`/`Enter` edit path · `Tab`/`Ctrl+F` file browser · `Esc`/`q` quit |
| Select drive | `↑↓`/`jk` move · `Enter`/`Space` select · **`m` mark for multi-flash** · `r`/`F5` refresh · `b`/`Esc` back |
| Drive info | `f`/`Enter` continue · `b`/`Esc` back |
| Confirm | `y`/`Enter` flash · `n`/`b`/`Esc` back |
| Flashing | `c`/`Esc` cancel (waits for the drive to be released) · `Tab` focus log |
| Complete / error | `r` start over · `q`/`Esc` quit |
| Drive tools (`F2` or `Ctrl+O`, from the first two screens) | `↑↓` move · `Enter` choose · `y` run · `Esc` back, or stop a running tool |
| Anywhere | `Ctrl+T` next theme · `Shift+T` theme panel · `Ctrl+C`/`Ctrl+Q` quit |

## Installing

| Where | How |
|---|---|
| macOS (Homebrew) | `brew install --cask sorinirimies/tap/flashkraft` (the app), `brew install sorinirimies/tap/flashkraft-tui sorinirimies/tap/flashkraft-web` |
| Linux (Homebrew) | the formulae above, without the cask |
| Windows (winget) | `winget install SorinIrimies.FlashKraft` |
| Windows (Scoop) | `scoop bucket add sorinirimies https://github.com/sorinirimies/scoop-bucket`, then `scoop install sorinirimies/flashkraft` |
| Debian 12+, Ubuntu 22.04+, Pop!_OS, Mint (apt) | add the repository once ([below](#apt-repository)); updates then come with the system |
| Fedora (COPR) | `sudo dnf copr enable sorinirimies/flashkraft && sudo dnf install flashkraft flashkraft-tui` |
| openSUSE Tumbleweed (OBS) | add `home:sorinirimies:flashkraft` from build.opensuse.org, then `zypper install flashkraft` |
| Arch, EndeavourOS, Manjaro | `yay -S flashkraft` after adding the repository once ([below](#arch-linux)) |
| Nix / NixOS | [below](#nix) |
| Rust | `cargo install flashkraft` (desktop), `flashkraft-tui` (terminal), `flashkraft-web` (browser) |

Not on Snap or Flathub: their sandboxes cannot raise privileges, so they could not write a drive.

<a id="apt-repository"></a>
**apt repository** (amd64 and arm64, signed):

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://sorinirimies.github.io/flashkraft/flashkraft.gpg | sudo tee /etc/apt/keyrings/flashkraft.gpg > /dev/null
curl -fsSL https://sorinirimies.github.io/flashkraft/flashkraft.sources | sudo tee /etc/apt/sources.list.d/flashkraft.sources > /dev/null
sudo apt update
sudo apt install flashkraft flashkraft-tui flashkraft-web
```

**macOS:** the app is not notarized, so after installing run `xattr -dr com.apple.quarantine /Applications/FlashKraft.app` once.

Release archives and packages are on the [releases page](https://github.com/sorinirimies/flashkraft/releases). No install step sets a setuid bit; see [Privileges](#privileges) for how root is obtained and for the optional setuid install.

The GUI needs X11 or Wayland and, on Linux, `pkexec` (polkit) to flash. The TUI works in any terminal.

### Nix

```sh
nix run github:sorinirimies/flashkraft                   # GUI
nix run github:sorinirimies/flashkraft#flashkraft-tui    # TUI
```

These run like any plain install: the TUI asks through `sudo` when it starts, the GUI through `pkexec` when a flash starts. The flake does not package `flashkraft-web` yet.

On NixOS you can add a setuid wrapper for password-free flashing with the GUI (binaries in `/nix/store` can never be setuid themselves):

```nix
{
  imports = [ flashkraft.nixosModules.default ];
  programs.flashkraft.enable = true;
}
```

Then launch `flashkraft` (the wrapper is first on `PATH`), not `nix run`.

### Build

The workspace needs **Rust 1.90+** (edition 2024); `flashkraft-web` needs **1.98+** (Topcoat requires it). Update with `rustup update stable`.

```sh
git clone https://github.com/sorinirimies/flashkraft.git && cd flashkraft
cargo build --release                       # everything
cargo build --release -p flashkraft         # GUI
cargo build --release -p flashkraft-tui     # TUI
cargo build --release -p flashkraft-web     # web
just install                                # cargo install all three from this checkout
```

### Settings

Downloads go to the OS cache directory (`~/.cache/flashkraft/downloads` on Linux); set `FLASHKRAFT_DOWNLOAD_DIR` to use another one. Finished downloads are kept and reused.

Each front-end keeps a small JSON file (`tui-settings.json`, `gui-settings.json`, `web-settings.json`) in the OS config directory — `~/.config/flashkraft/` on Linux. Set `FLASHKRAFT_CONFIG_DIR` to use another directory. The flash history in the three files is read as one list.

### Develop

```sh
just test                 # whole workspace
just check-all            # fmt + clippy + tests + docs + scripts
just coverage             # line coverage (cargo-llvm-cov)
just test-loop            # the pipeline on a loop device (asks through sudo; no real drive is touched)
just fuzz-all             # nightly + cargo-fuzz: parsers, mount table, image detection and unpacking, checksum files, block maps, web request guards, helper wire format, TUI keys, GUI reducer
just demo-web             # web dashboard with fake drives
FLASHKRAFT_DEMO=1 cargo run -p flashkraft-tui
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

### Arch Linux
<a id="arch-linux"></a>

Works on Arch, EndeavourOS, Manjaro and CachyOS (x86_64). Prebuilt packages come from the
[arch-repo](https://github.com/sorinirimies/arch-repo) pacman repository, which repacks each
release, so `yay`, `paru` and `pacman` find FlashKraft by name and updates come with
`yay -Syu`. The package installs `flashkraft`, `flashkraft-tui` and `flashkraft-web`, the desktop entries and the icons.

**1. Add the repository, once** (safe to run again). bash, zsh or any POSIX `sh`:

```sh
U=https://github.com/sorinirimies/arch-repo/releases/download/x86_64
grep -q '^\[sorinirimies\]' /etc/pacman.conf || printf '\n[sorinirimies]\nSigLevel = Optional TrustAll\nServer = %s\n' "$U" | sudo tee -a /etc/pacman.conf >/dev/null
```

Nushell:

```nu
let url = "https://github.com/sorinirimies/arch-repo/releases/download/x86_64"
if not (open --raw /etc/pacman.conf | str contains "[sorinirimies]") {
    $"\n[sorinirimies]\nSigLevel = Optional TrustAll\nServer = ($url)\n" | ^sudo tee -a /etc/pacman.conf | ignore
}
```

**2. Install:**

```sh
sudo pacman -Syu flashkraft      # or: yay -S flashkraft
```

**Check it:** `pacman -Si flashkraft` shows `Repository : sorinirimies`.

**Troubleshooting**

| You see | Fix |
|---|---|
| `target not found: flashkraft` | Run `sudo pacman -Sy` (or `yay -Syu`) first; check `pacman-conf --repo=sorinirimies Server` prints the URL on one line. |
| `failed retrieving file … .sig` / `404` | The `SigLevel` line is missing or split over two lines. Open `/etc/pacman.conf` and make the block exactly three lines (`[sorinirimies]`, `SigLevel = Optional TrustAll`, `Server = …`). |
| `unknown trust` / `invalid or corrupted package` | The repo is not signed yet; keep `SigLevel = Optional TrustAll` until the signed setup is announced in the arch-repo README. |
| `error: unable to lock database` | Another pacman or yay is running; wait for it, or remove `/var/lib/pacman/db.lck` if none is. |

**Remove:** `sudo pacman -Rns flashkraft`; to drop the repository too, delete the `[sorinirimies]` block from `/etc/pacman.conf`.

The repository is unsigned for now, so the packages are only protected by HTTPS from GitHub.
Prefer to build it yourself? Use `cargo install` or build from source.

## Regenerating the screenshots

Everything in `docs/media/` is generated in demo mode (fake drives, simulated writes, throw-away `HOME`) — never from real hardware.

```sh
just vhs-tui              # terminal GIFs + screenshots   (needs vhs)
just screenshots-gui      # desktop GUI                    (any OS: the app takes its own pictures)
just screenshots-web      # web dashboard                  (Chromium-based browser; FLASHKRAFT_BROWSER=/path picks one)
just media                # all of the above
```

In demo mode the GUI can be put into a canned state, and can take a picture of itself and quit:

```sh
FLASHKRAFT_DEMO=1 FLASHKRAFT_SCENE=tools-running FLASHKRAFT_SHOT=shot.png flashkraft
```

Scenes: `ready` `drives` `batch` `confirm` `flashing` `complete` `url` `tools` `tools-review` `tools-running` `tools-done` `settings`. The tapes (`examples/vhs/*.tape`) wait for what they need on the screen rather than for a fixed time, and run one after the other: they share one demo home.

## Project structure

```
flashkraft/
├── crates/
│   ├── flashkraft-core/     shared logic — no UI deps
│   │   └── src/
│   │       ├── flash_helper/      the pipeline (mod.rs), credentials (privilege.rs), format and
│   │       │                      capacity check (tools.rs), Win32 (windows.rs)
│   │       ├── flash_worker.rs    ★ one worker for every front-end: one verdict, no polling
│   │       ├── multi_flash.rs     ★ flash N drives at once + MultiState for UIs
│   │       ├── image_source.rs    images as a stream: raw, xz, gz, bz2, zst, zip, or another drive
│   │       ├── checksum.rs        published SHA-256 files next to an image
│   │       ├── bmap.rs            block maps: which blocks of an image hold data
│   │       ├── download.rs        resumable image downloads with checksum
│   │       ├── backup.rs          drive → image file
│   │       ├── drive_tools.rs     backup, clone, format, check as one job for every front-end
│   │       ├── mounts.rs          the mount table, parsed once for everybody
│   │       ├── settings.rs        settings directory, merged history, atomic writes
│   │       ├── commands/          drive detection, hot-plug, demo mode
│   │       ├── domain/            DriveInfo, ImageInfo + ImageFormat, constraints, history
│   │       └── theme/             the 43 themes
│   ├── flashkraft-tui/      Ratatui app  (core/ state+update, ui/ screens+chrome) and the command line (cli.rs)
│   ├── flashkraft-gui/      Iced app     (core/ Elm architecture, ui/ screens+components, privileged_helper)
│   └── flashkraft-web/      Topcoat app  (pages, components, data, api, style, theme)
├── fuzz/                    cargo-fuzz targets
├── scripts/                 Nushell scripts for CI, release and packaging (with tests)
├── examples/vhs/            VHS tapes + the demo environment (setup.nu)
├── examples/capture/        GUI / web screenshot scripts
└── docs/                    ARCHITECTURE.md, generated GIFs and screenshots (GIFs via Git LFS)
```

> GIFs are stored with [Git LFS](https://git-lfs.github.com/): run `git lfs install && git lfs pull` after cloning if they look broken.

## License

MIT © Sorin Irimies
