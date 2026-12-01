# Security

FlashKraft erases disks and, to do so, becomes root. This page says what it
defends against, how, and where the limits are.

## Reporting a vulnerability

Please do not open a public issue. Use GitHub's
[private vulnerability reporting](https://github.com/sorinirimies/flashkraft/security/advisories/new)
if it is available to you, or write to <sorinirimies@gmail.com>.

Fixes are released for the latest version only.

## What can go wrong, and what prevents it

### The wrong disk is erased

- Only removable storage is offered: disks behind a USB device, and SD cards
  in a built-in reader. Internal SATA/NVMe disks and soldered eMMC are not.
- A drive is refused when it is, or contains, part of the running system: a
  partition mounted at `/`, `/boot`, `/home`, `/usr`, `/var`, …; an active
  swap partition; or a partition held by LVM, LUKS or MD (which never shows
  up in the mount table itself).
- The drive that holds the image is refused.
- Read-only media and drives smaller than the image are refused.
- Every front-end asks for confirmation and names each drive before it
  writes.
- A selection survives a drive-list refresh only if the device at that path
  is provably the same one (USB vendor, product and serial number; name and
  size for an SD card). A stick that is swapped for another under the same
  `/dev/sdX` loses its selection.
- The target is opened once, exclusively, and that handle is used for
  writing, syncing and verification. The path is never resolved again.

All of these are one function, `validate_targets`
(`crates/flashkraft-core/src/domain/constraints.rs`), called by the TUI, the
GUI, the web server and the privileged helper.

### A local user gains root through FlashKraft

The interface never runs as root. Root is used for single operations —
opening a device node, `umount2`, two ioctls — inside
`with_effective_root`, under a process-wide lock, and the drop back is
verified (the process aborts if it fails).

- **Root is only used to open device nodes.** If the target path is a
  regular file the caller cannot write, it is not opened through root.
- **The GUI's privileged helper** (`flashkraft --flash-write-helper …`) takes
  an image and device paths from its command line. It therefore:
  - runs only when *started by root* (`pkexec`/`sudo`). On a setuid-root
    install, a normal user who passes the flag is not root's real UID and is
    refused — the flag cannot be used to borrow the setuid bit;
  - drops to the calling user (and their groups) and reads the image as that
    user, so it cannot be used to copy a file the caller could not read;
  - runs its own drive detection and flashes only drives that pass
    `validate_targets`. `/etc/shadow`, `/dev/sda` or any other path that is
    not a detected removable drive is refused.
- The helper's second mode (`--drive-tool-helper`, for backup, clone, format
  and capacity check) follows the same three rules; a backup's image file
  must be given with its full path and is written as the calling user.
- **Starting a front-end from a root shell is refused.**

#### About setuid installs

A setuid-root binary is optional; it only saves the password prompt. A
setuid **TUI** is a small, terminal-only program. A setuid **GUI** puts a
graphics stack (windowing, GPU drivers, fonts) into a process that can
become root again; FlashKraft drops the effective UID before any of it
starts, but the saved UID stays. If you do not need password-free flashing
from the GUI, do not make it setuid — the `pkexec` helper keeps the window
and the root operations in different processes.

### A web page erases a disk

`flashkraft-web` can flash, so its request path is strict. See
[Why flashing from a web page is safe](README.md#why-flashing-from-a-web-page-is-safe):
loopback only, `Host` check, per-process token, JSON-only same-origin
requests, server-side re-validation, confirmed drive count, one job at a
time. Bound to a network address it becomes read-only. There is **no
authentication**: on a network address anyone who can reach the port sees
your drive list.

### An image from the network

- Only `http://` and `https://` URLs are fetched; the local file name is
  reduced to letters, digits and `. _ - +` and can never be a path.
- The publisher's checksum is fetched from next to the image and the
  download is deleted if it does not match. This protects against a
  damaged or truncated download. It does **not** protect against a
  malicious server or — over plain HTTP, which is warned about — a
  man in the middle: the checksum comes from the same place as the image.
  Signatures (GPG, minisign) are not checked. Use `--sha256` with a hash
  you obtained elsewhere when that matters.
- Checksum files and block maps are parsed with bounded sizes, and both
  parsers are fuzzed. A block map only ever makes the pipeline write
  *less*; its ranges are validated to lie inside the image.
- In the web dashboard, starting a download needs the same guards as
  flashing (loopback, `Host`, token), so another web page cannot make the
  server fetch an address.

### A flash that looks fine and is not

- Containers that cannot be unpacked (7z, virtual disks) are recognised by
  content and refused; compressed images are unpacked, and a compressed
  file that is cut short is a read error, not a short image.
- An image that does not match the checksum file next to it is not flashed.
- Written data is forced to the device during the write and at its end.
- The read-back for verification comes from the medium: the kernel's cached
  copy of what was just written is dropped first.
- "Cancelled" is reported only once the device is no longer written.

## Limits

- macOS and Windows code paths are not verified on hardware (see the
  platform table in the README).
- The drive checks describe the system at the moment of the check. Mounting
  a partition of the target between confirmation and the write is caught by
  the unmount step, but FlashKraft cannot stop another root process from
  using the disk.
- Demo mode (`FLASHKRAFT_DEMO=1`, `--demo`) never opens a device.

## Supply chain

CI runs `cargo audit` and `cargo deny` (licenses, advisories, sources) nightly
and whenever a manifest or lockfile changes, scans for secrets on every push,
and fuzzes the parsers, request guards and UI reducers on a schedule.
