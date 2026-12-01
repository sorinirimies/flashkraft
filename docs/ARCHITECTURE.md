# Architecture

FlashKraft is one engine (`flashkraft-core`) and three front-ends that show
it: a terminal UI, a desktop GUI and a local web dashboard.

```
flashkraft-tui (Ratatui)   flashkraft (Iced)   flashkraft-web (Topcoat)
        │                        │                       │
        └────────────────────────┼───────────────────────┘
                                 ▼
                          flashkraft-core
   domain/      what a drive and an image are; whether they may meet
   commands/    which drives exist (detection, hot-plug, demo)
   flash_helper the pipeline that writes and verifies one drive
   flash_worker the pipeline as a stream with exactly one verdict
   multi_flash  N workers, one stream
   image_source an image as a stream of bytes: raw, compressed, or a drive
   checksum     SHA-256 files published next to an image
   bmap         block maps (which blocks hold data)
   download     fetch an image by URL: resumable, with its checksum
   backup       a drive read into an image file
   mounts       the mount table
   settings     where settings live; the merged history
   theme        43 palettes
```

## One flash

```
front-end ── spawn_multi_flash(image, devices, cancel) ──► Receiver<MultiUpdate>
                     │  up to 4 lanes
                     ▼
              spawn_flash_worker ──► Receiver<FlashUpdate>   (per drive)
                     │  worker thread: forwards, guarantees one verdict
                     ▼
              run_pipeline ──► Sender<FlashEvent>            (pipeline thread)
```

- `FlashEvent` is what the pipeline says: stages, byte counts, log lines.
- `FlashUpdate` is what a UI needs: the stage as a value
  (`Stage(FlashStage)`), fractions `0.0–1.0`, `Completed` / `Failed`.
- `MultiUpdate` tags a `FlashUpdate` with its drive; `Finished(MultiSummary)`
  is always the last message. `MultiState` folds the stream into per-drive
  state for drawing.

The GUI and web server use `spawn_multi_flash` for one drive as well as for
many. The TUI uses `spawn_flash_worker` directly for a single drive (its
single-drive screen shows a log and statistics the batch view does not).

### The pipeline (`flash_helper/mod.rs`)

| Step | What | Fails the flash? |
|---|---|---|
| check | image is a non-empty regular file (or a drive, for a clone) of a kind that can be unpacked or written as it is; if a checksum file lies next to it, it matches; target exists and is a whole disk | yes |
| unmount | every mounted partition of the target (`udisksctl`, else `umount2`; `diskutil unmountDisk`; lock + dismount on Windows) | no — a warning is logged; a partition still mounted makes the open fail as "busy" |
| open | once, exclusively; capacity read from the device and compared with the image | yes |
| write | 4 MiB blocks, unpacked on the fly (`image_source`); with a block map only the mapped ranges, each checked against the map; SHA-256 of what is written computed on the way; `fdatasync` every 32 MiB | yes |
| sync | `fsync` of the device | yes |
| reread | ask the kernel to re-read the partition table | no |
| verify | drop cached pages, read back the stretches that were written, compare SHA-256 | yes |

Cancellation is a shared `AtomicBool` checked before every block of the
write and of the read-back. The pipeline answers a cancel with
`Error("… cancelled by user")` — after it has stopped.

Why sync during the write: without it the kernel accepts the whole image
into its page cache within seconds. The progress bar reaches 100 % and the
real write then happens inside one final `fsync` that can take minutes,
reports nothing and cannot be cancelled.

Why hash during the write: the image has to be read once anyway. Hashing it
again for verification would read it a second time — per drive, in a batch.

### Privileges (`flash_helper/privilege.rs`)

`initialize_privileges` runs first thing in `main`, before any thread
exists, and leaves the process running as the user with root kept only as
the saved UID (setuid install), or after re-executing through `sudo`/`pkexec`
(TUI, web), or not at all (GUI, which uses a helper process).
`with_effective_root` is the only place the effective UID becomes 0; it
holds a process-wide lock because `seteuid` changes the whole process, and
several drives are flashed on several threads.

The GUI's helper (`flashkraft-gui/src/privileged_helper.rs`) is the same
binary started as `pkexec flashkraft --flash-write-helper <image> <device>…`.
It validates its arguments itself, runs `spawn_multi_flash`, and writes each
`MultiUpdate` as one JSON line to stdout. The GUI cancels it by writing
`cancel` to its stdin (it cannot signal a process of another user); a closed
stdin cancels too, so a GUI that dies does not leave a flash running
unattended.

### Where the bytes come from (`image_source.rs`)

The pipeline writes a stream. `ImageSource::open` looks at the file's first
bytes and returns the file itself, or a decoder over it (all pure Rust:
`flate2`, `lzma-rust2`, `bzip2` on `libbz2-rs`, `ruzstd`, and for zip the
entry's data read directly). Nothing is unpacked to disk.

- The unpacked length is known up front for raw, zip (central directory)
  and xz (its index, read from the end of the file). The capacity check
  then happens before the drive is touched. For gzip, bzip2 and zstd it
  happens while writing, and progress follows the position in the
  compressed file (`estimated_total`).
- zstd files may hold many frames, with skippable frames in between;
  `ZstdFrames` starts each next decoder where the last one ended.
- A clone is the same pipeline with `ImageSource::from_device`.

`tests/real_tools.rs` packs with `gzip`, `xz`, `bzip2`, `zstd` and `zip`
themselves and unpacks with this code — the unit tests alone would only
prove that the crates agree with themselves.

### Around the pipeline

- `download` fetches to `<cache>/flashkraft/downloads/<name>.part`, resumes
  with `Range`, and stores the publisher's checksum and block map next to
  the image — where `checksum::find_sidecar` and `bmap::find` look. The
  front-ends therefore need no "expected checksum" plumbing: a download is
  followed by an ordinary flash of a file.
- `backup` is a read loop the other way round, with the same root window
  for opening the drive, writing `<file>.part` → `<file>` and
  `<file>.sha256`.
- `flash_helper::tools` holds `format_drive` (MBR + FAT via `fatfs`) and
  `check_capacity` (pattern samples written, flushed, read back). Both are
  generic over `Read + Write + Seek` underneath, which is how the tests run
  them against an in-memory drive and against simulated fake drives.

### The drive tools as one job (`drive_tools.rs`)

Backup, clone, format and capacity check reach the front-ends as one
thing: a `ToolRequest`, checked by `authorize` against freshly detected
drives, run by `spawn_tool` into a stream of `ToolUpdate`s that ends in one
`Done` or `Failed`, folded into a `ToolState` for drawing. Each front-end
adds only its form and its confirmation. Demo mode simulates every tool.

The GUI runs a tool like a flash: in its own process on a setuid install,
else in the privileged helper (`--drive-tool-helper <json>`), which applies
the same rules as for a flash — started by root only, dropped to the
calling user (a backup is written as that user), drives from its own
detection.

## Which drives exist (`commands/`)

| | Source | Offered |
|---|---|---|
| Linux | `/sys/block` | disks with a USB ancestor; `mmcblkN` of type `SD` |
| macOS | `diskutil list external`, `diskutil info`, `system_profiler` | external whole disks |
| Windows | `Get-CimInstance Win32_DiskDrive` (PowerShell), `wmic` as fallback | disks with interface type USB |

A drive is marked `is_system` when it carries a system mount point, an
active swap partition, or a partition with holders (LVM, LUKS, MD).

Hot-plug is a thread that compares a cheap snapshot of the disks once a
second (`/sys/block` names and sizes; `/dev/disk*`; the drive-letter mask).
File-system watchers do not see these changes: sysfs entries are created by
the kernel, not through the VFS.

## Whether a drive may be flashed (`domain/constraints.rs`)

`validate_targets(image, device_paths, freshly_detected_drives)` is the last
check before anything is written. It is called by the web server for every
request and by the privileged helper for its arguments, each with a drive
detection of its own. The TUI and GUI re-check the drives of their
(hot-plug refreshed) list with the same rules when a flash is confirmed, and
the pipeline checks the image itself once more.

## What the front-ends share

| | TUI | GUI | Web |
|---|---|---|---|
| Confirmation before erasing | confirm screen | dialog | dialog + drive count checked by the server |
| Image picker offers | `IMAGE_EXTENSIONS` | `IMAGE_EXTENSIONS` | `IMAGE_EXTENSIONS` |
| Compressed image | unpacked by the pipeline | unpacked by the pipeline | unpacked by the pipeline |
| Container that cannot be unpacked | refused when chosen | refused when chosen | refused when chosen and on the request |
| Image from a URL | URL in the image field | URL field under the cards | "From URL…" dialog, `POST /api/download` |
| Checksum file / block map next to the image | used by the pipeline | used by the pipeline | used by the pipeline |
| Backup, clone, format, capacity check | `F2` / `Ctrl+O` wizard | tools panel (header) | "Drive tools…" dialog, `POST /api/tool` |
| …checked before they run | `drive_tools::authorize` | `drive_tools::authorize` (again in the helper) | `drive_tools::authorize` on the server + the erased drive named in `confirm` |
| Selection kept across a refresh | same physical device only | same physical device only | re-detected per request |
| Cancel | waits for the pipeline | waits for the pipeline | waits for the pipeline |
| Progress | `overall_progress` | `overall_progress` | `overall_progress` |
| History recorded | every drive written | every drive written | every drive written |
| History shown | first screen | Settings panel | History section |
| Log | scrollable panel | latest line | latest line per drive |
| Root | `sudo` re-exec at start | `pkexec` helper per flash | `sudo` re-exec at start, only if it can flash |

Settings stay per front-end (`tui-settings.json`, `gui-settings.json`,
`web-settings.json` in `settings::config_dir()`): the preferences differ.
The history has one shape and is read as one list by `settings::load_history`.

## The command line (`flashkraft-tui/src/cli.rs`)

`flashkraft-tui <command>` parses with clap, initialises privileges only
for commands that open a device, and runs without the async runtime. Each
command is a function over an `Io` (stdout, stderr, and — only when stdin is
a terminal — a reader for the typed `yes`), which is what the unit tests
drive. `tests/cli.rs` runs the real binary in demo mode.

## State and rendering

- **TUI** — `core/state.rs` is the state machine (`App`), `core/update.rs`
  maps keys to its methods, `ui/` draws. The event loop polls channels
  (drives, hot-plug, flash, batch) every 100 ms and redraws.
- **GUI** — The Elm Architecture: `core/message.rs`, `core/update.rs` (a
  reducer that returns tasks), `core/state.rs` (state and subscriptions),
  `ui/` (views). The flash is a subscription (`core/flash_runner.rs`).
- **Web** — server-rendered pages (`pages.rs`, `components.rs`), a JSON API
  (`api.rs`), and one `Manager` that owns the single flash job
  (`flash.rs`). `flash.js` is the browser side: selection, dialog, progress.
