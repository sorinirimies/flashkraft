//! Privileged flash helper — lets the GUI flash raw devices even when it was
//! started as a plain unprivileged build (e.g. `cargo run`), without ever
//! re-executing the GUI's own process image.
//!
//! ## Why not just re-exec the whole GUI through `sudo`/`pkexec`?
//!
//! That was tried and reverted: `execvp` replaces the entire process image,
//! which kills the visible window mid-startup (looks like a crash) and can
//! break the native file-picker's access to the desktop D-Bus/portal session.
//! The GUI must stay running, unprivileged, for its whole lifetime.
//!
//! ## Design
//!
//! Only the raw-device write is escalated, via a **separate, short-lived,
//! non-interactive child process**:
//!
//! ```text
//!  unprivileged GUI (this process, keeps running)
//!       │
//!       │ pkexec <self-exe> --flash-write-helper <image> <device>...
//!       ▼
//!  privileged helper (no UI, no D-Bus, exits when done)
//!       │  stdout: one JSON `MultiUpdate` per line
//!       │  stdin : "cancel" — or simply closing it — stops the flash
//!       ▼
//!  reader thread → std::sync::mpsc::Receiver<MultiUpdate>
//! ```
//!
//! One helper flashes every drive of a batch, so the user is asked for a
//! password once.
//!
//! ## What the helper refuses
//!
//! The helper takes its image and devices from the command line, so it
//! trusts nothing about them ([`run`]):
//!
//! - it only runs when **started by root** (`pkexec`/`sudo`). A setuid-root
//!   `flashkraft` run by a normal user is *not* that, so the flag cannot be
//!   used to borrow the setuid bit;
//! - it drops to the calling user (`PKEXEC_UID`/`SUDO_UID`) and keeps root
//!   only for opening device nodes, so the image is read as the caller;
//! - every device must be one that the helper's **own** drive detection
//!   finds and that passes the same checks as in the UI — no system drive,
//!   no read-only medium, large enough, and never a regular file.
//!
//! ## Cancellation
//!
//! The helper runs as another user, so the GUI cannot signal it. The cancel
//! request goes down the helper's stdin instead; the helper sets the
//! pipeline's cancel flag and reports each drive as cancelled only once it
//! is no longer being written. A GUI that dies closes the pipe, which
//! cancels too.

use flashkraft_core::domain::{ImageInfo, validate_targets};
use flashkraft_core::multi_flash::{DEFAULT_MAX_PARALLEL, MultiSummary, MultiUpdate};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

pub const HELPER_FLAG: &str = "--flash-write-helper";

/// The line the GUI writes to the helper's stdin to stop the flash.
const CANCEL_LINE: &str = "cancel";

/// Exit code for a request the helper refused before touching anything.
const EXIT_REFUSED: i32 = 2;

// ---------------------------------------------------------------------------
// Child side — entered from `main()` before any UI initialisation
// ---------------------------------------------------------------------------

/// A parsed helper command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperRequest {
    pub image: PathBuf,
    pub devices: Vec<String>,
}

/// Find `--flash-write-helper <image> <device>...` in `args`.
///
/// `None` when the flag is absent (a normal GUI start); `Some(Err)` when it
/// is there without an image and at least one device.
pub fn parse_args(args: &[String]) -> Option<Result<HelperRequest, String>> {
    let flag = args.iter().position(|a| a == HELPER_FLAG)?;
    let rest = &args[flag + 1..];
    Some(match rest {
        [image, devices @ ..] if !devices.is_empty() => Ok(HelperRequest {
            image: PathBuf::from(image),
            devices: devices.to_vec(),
        }),
        _ => Err(format!("{HELPER_FLAG} requires <image> <device>...")),
    })
}

/// If this process was invoked as the hidden privileged-helper worker, run
/// it and return `Some(exit_code)`; `None` for a normal GUI start.
///
/// This never touches iced, D-Bus, or any UI subsystem.
pub fn run_if_invoked() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let request = match parse_args(&args)? {
        Ok(request) => request,
        Err(usage) => {
            eprintln!("{usage}");
            return Some(EXIT_REFUSED);
        }
    };
    let stdout = std::io::stdout();
    let control = std::io::BufReader::new(std::io::stdin());
    Some(run(&request, control, &mut stdout.lock()))
}

/// Check a request against this process's own view of the system.
///
/// Returns the image and the device paths to flash, or the reason to refuse.
pub fn authorize(
    request: &HelperRequest,
    drives: &[flashkraft_core::DriveInfo],
) -> Result<(ImageInfo, Vec<PathBuf>), String> {
    if !request.image.is_file() {
        return Err(format!("Image file not found: {}", request.image.display()));
    }
    let image = ImageInfo::from_path(request.image.clone());
    let targets = validate_targets(&image, &request.devices, drives)?;
    Ok((
        image,
        targets
            .into_iter()
            .map(|d| PathBuf::from(d.device_path))
            .collect(),
    ))
}

/// Run one helper request: refuse or flash, reporting on `out`.
///
/// `control` is the helper's stdin: a `cancel` line, or its end, stops the
/// flash. Returns the process exit code — `0` only when every drive was
/// written and verified.
pub fn run(
    request: &HelperRequest,
    control: impl BufRead + Send + 'static,
    out: &mut impl Write,
) -> i32 {
    let refuse = |out: &mut dyn Write, reason: String| {
        let devices: Vec<PathBuf> = request.devices.iter().map(PathBuf::from).collect();
        emit(
            out,
            &MultiUpdate::Finished(MultiSummary::all_failed(&devices, &reason)),
        );
        eprintln!("{reason}");
        EXIT_REFUSED
    };

    // Before anything else: who started us, and as whom do we work?
    if let Err(reason) = flashkraft_core::flash_helper::initialize_helper_privileges() {
        return refuse(out, reason);
    }
    let drives = flashkraft_core::commands::load_drives_sync();
    let (image, devices) = match authorize(request, &drives) {
        Ok(ok) => ok,
        Err(reason) => return refuse(out, reason),
    };

    let cancel = Arc::new(AtomicBool::new(false));
    watch_control(control, cancel.clone());

    let updates =
        flashkraft_core::spawn_multi_flash(&image.path, &devices, DEFAULT_MAX_PARALLEL, cancel);
    let mut all_ok = false;
    for update in updates {
        if let MultiUpdate::Finished(summary) = &update {
            all_ok = summary.all_ok();
        }
        emit(out, &update);
    }
    i32::from(!all_ok)
}

/// Write one update as a JSON line. A reader that went away is not an error
/// worth acting on: the flash is stopped through `control`, not through this.
fn emit(out: &mut (impl Write + ?Sized), update: &MultiUpdate) {
    if let Ok(json) = serde_json::to_string(update) {
        let _ = writeln!(out, "{json}");
        let _ = out.flush();
    }
}

/// Set `cancel` when `control` says `cancel` or ends.
fn watch_control(control: impl BufRead + Send + 'static, cancel: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("flashkraft-helper-control".into())
        .spawn(move || {
            for line in control.lines() {
                match line {
                    Ok(line) if line.trim() == CANCEL_LINE => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            cancel.store(true, Ordering::SeqCst);
        });
}

// ---------------------------------------------------------------------------
// Parent side — spawns the privileged child and bridges its output
// ---------------------------------------------------------------------------

/// The command that starts a program as root with a graphical prompt:
/// `pkexec`, or `sudo -A` when an askpass program is configured.
fn escalation_command() -> Result<Command, String> {
    if which_exists("pkexec") {
        Ok(Command::new("pkexec"))
    } else if which_exists("sudo") && std::env::var_os("SUDO_ASKPASS").is_some() {
        let mut c = Command::new("sudo");
        c.arg("-A");
        Ok(c)
    } else {
        Err(
            "Raw devices require root privileges, and neither pkexec nor sudo with an askpass \
             program is available to ask for them. Install polkit, or run the terminal version \
             (flashkraft-tui), which asks through sudo."
                .to_string(),
        )
    }
}

/// Start the privileged helper for `devices` and return a channel of the
/// [`MultiUpdate`]s it reports. The last item is always a
/// [`MultiUpdate::Finished`] — synthesized here if the helper dies, the
/// password prompt is dismissed, or its output cannot be read.
///
/// Setting `cancel` asks the helper to stop; the channel still ends with the
/// helper's own `Finished` once the drives are no longer written.
pub fn spawn(
    image_path: &Path,
    devices: &[PathBuf],
    cancel: Arc<AtomicBool>,
) -> Result<mpsc::Receiver<MultiUpdate>, String> {
    let self_exe =
        std::env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;

    let mut cmd = escalation_command()?;
    cmd.arg(&self_exe).arg(HELPER_FLAG).arg(image_path);
    cmd.args(devices);
    spawn_command(cmd, devices, cancel)
}

/// [`spawn`] for an already built command (the seam the tests use).
fn spawn_command(
    mut cmd: Command,
    devices: &[PathBuf],
    cancel: Arc<AtomicBool>,
) -> Result<mpsc::Receiver<MultiUpdate>, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch privileged helper: {e}"))?;

    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        return Err("Failed to connect to the privileged helper".to_string());
    };

    let (tx, rx) = mpsc::channel::<MultiUpdate>();
    let finished = Arc::new(AtomicBool::new(false));

    spawn_cancel_forwarder(stdin, cancel.clone(), finished.clone());
    let stderr_tail = spawn_stderr_drain(stderr);
    spawn_stdout_reader(
        child,
        stdout,
        tx,
        stderr_tail,
        devices.to_vec(),
        cancel,
        finished,
    );

    Ok(rx)
}

/// Holds the helper's stdin open and writes the cancel line once `cancel` is
/// set. Dropping the handle (when the helper is done) closes the pipe.
fn spawn_cancel_forwarder(
    mut stdin: std::process::ChildStdin,
    cancel: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("flashkraft-helper-cancel".into())
        .spawn(move || {
            while !finished.load(Ordering::SeqCst) {
                if cancel.load(Ordering::SeqCst) {
                    let _ = writeln!(stdin, "{CANCEL_LINE}");
                    let _ = stdin.flush();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
}

/// Drains the helper's stderr into a shared buffer so the pipe never fills
/// up and blocks the child; the buffer is surfaced only if the helper ends
/// without a verdict.
fn spawn_stderr_drain(stderr: std::process::ChildStderr) -> Arc<Mutex<String>> {
    let buf = Arc::new(Mutex::new(String::new()));
    let buf_writer = buf.clone();
    let _ = std::thread::Builder::new()
        .name("flashkraft-helper-stderr".into())
        .spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Ok(mut b) = buf_writer.lock() {
                    b.push_str(&line);
                    b.push('\n');
                }
            }
        });
    buf
}

/// Why a helper ended without reporting a result.
///
/// `pkexec` exits with 126 when the password dialog is dismissed and 127
/// when the user is not authorized.
fn describe_silent_exit(code: Option<i32>, cancelled: bool, stderr: &str) -> String {
    let detail = stderr.trim();
    match code {
        Some(126) => "Authentication was cancelled; nothing was written.".to_string(),
        Some(127) if detail.is_empty() => {
            "Not authorized to run the privileged helper; nothing was written.".to_string()
        }
        _ if cancelled => flashkraft_core::flash_worker::CANCELLED_MSG.to_string(),
        Some(0) => "Privileged helper exited without reporting a result".to_string(),
        _ if detail.is_empty() => {
            "Privileged helper process was terminated or failed to start".to_string()
        }
        _ => format!("Privileged helper failed: {detail}"),
    }
}

/// Reads one [`MultiUpdate`] JSON object per line from the helper's stdout
/// and forwards it. If the helper ends without a `Finished`, one is
/// synthesized from its exit status and stderr.
fn spawn_stdout_reader(
    mut child: std::process::Child,
    stdout: std::process::ChildStdout,
    tx: mpsc::Sender<MultiUpdate>,
    stderr_tail: Arc<Mutex<String>>,
    devices: Vec<PathBuf>,
    cancel: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("flashkraft-helper-stdout".into())
        .spawn(move || {
            let mut saw_finished = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(update) = serde_json::from_str::<MultiUpdate>(&line) else {
                    continue;
                };
                saw_finished = matches!(update, MultiUpdate::Finished(_));
                if tx.send(update).is_err() || saw_finished {
                    break;
                }
            }
            finished.store(true, Ordering::SeqCst);

            let code = child.wait().ok().and_then(|status| status.code());
            if !saw_finished {
                let stderr = stderr_tail.lock().map(|b| b.clone()).unwrap_or_default();
                let reason = describe_silent_exit(code, cancel.load(Ordering::SeqCst), &stderr);
                let _ = tx.send(MultiUpdate::Finished(MultiSummary::all_failed(
                    &devices, &reason,
                )));
            }
        });
}

fn which_exists(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use flashkraft_core::{DriveInfo, FlashUpdate};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn usb(path: &str) -> DriveInfo {
        DriveInfo::new("Stick".into(), path.into(), 8.0, path.into())
    }

    fn image(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, content).unwrap();
        p
    }

    // ── command line ─────────────────────────────────────────────────────────

    #[test]
    fn a_normal_start_is_not_helper_mode() {
        assert_eq!(parse_args(&args(&["flashkraft"])), None);
        assert_eq!(parse_args(&args(&["flashkraft", "--demo"])), None);
        assert_eq!(parse_args(&[]), None);
    }

    #[test]
    fn helper_arguments_are_image_then_devices() {
        let parsed = parse_args(&args(&[
            "fk",
            HELPER_FLAG,
            "/a.img",
            "/dev/sdb",
            "/dev/sdc",
        ]));
        assert_eq!(
            parsed,
            Some(Ok(HelperRequest {
                image: "/a.img".into(),
                devices: args(&["/dev/sdb", "/dev/sdc"]),
            }))
        );
    }

    #[test]
    fn helper_flag_without_image_and_device_is_a_usage_error() {
        for bad in [
            args(&["fk", HELPER_FLAG]),
            args(&["fk", HELPER_FLAG, "/a.img"]),
        ] {
            assert!(matches!(parse_args(&bad), Some(Err(_))), "{bad:?}");
        }
    }

    // ── what the helper refuses ──────────────────────────────────────────────

    #[test]
    fn only_detected_drives_are_authorized() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(dir.path(), "a.img", &[0u8; 4096]);
        let victim = image(dir.path(), "victim.bin", b"precious");
        let drives = [usb("/dev/sdx")];
        let request = |device: &str| HelperRequest {
            image: img.clone(),
            devices: vec![device.to_string()],
        };

        let (info, devices) = authorize(&request("/dev/sdx"), &drives).unwrap();
        assert_eq!(info.path, img);
        assert_eq!(devices, [PathBuf::from("/dev/sdx")]);

        // A regular file, a system file, an undetected disk: all refused.
        for target in [victim.to_str().unwrap(), "/etc/shadow", "/dev/sda"] {
            let err = authorize(&request(target), &drives).unwrap_err();
            assert!(err.contains("not a detected drive"), "{target}: {err}");
        }
    }

    #[test]
    fn system_read_only_and_small_drives_are_not_authorized() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(dir.path(), "a.img", &[0u8; 4096]);
        let request = HelperRequest {
            image: img,
            devices: vec!["/dev/sdx".into()],
        };
        let mut system = usb("/dev/sdx");
        system.is_system = true;
        let mut locked = usb("/dev/sdx");
        locked.is_read_only = true;
        let tiny = DriveInfo::new("T".into(), "/dev/sdx".into(), 0.000_001, "/dev/sdx".into());
        for drive in [system, locked, tiny] {
            assert!(authorize(&request, &[drive]).is_err());
        }
    }

    #[test]
    fn missing_and_packed_images_are_not_authorized() {
        let dir = tempfile::tempdir().unwrap();
        let drives = [usb("/dev/sdx")];
        let missing = HelperRequest {
            image: dir.path().join("nope.img"),
            devices: vec!["/dev/sdx".into()],
        };
        assert!(
            authorize(&missing, &drives)
                .unwrap_err()
                .contains("not found")
        );

        let packed = HelperRequest {
            image: image(dir.path(), "a.img.xz", &[0xfd, b'7', b'z', b'X', b'Z', 0]),
            devices: vec!["/dev/sdx".into()],
        };
        assert!(authorize(&packed, &drives).unwrap_err().contains("xz"));
    }

    /// The hole this module once had: any user could run the helper flag on
    /// a setuid binary and have it write an arbitrary path as root. Run by a
    /// normal user, the helper must refuse and leave the target untouched.
    #[cfg(unix)]
    #[test]
    fn run_by_a_normal_user_refuses_and_writes_nothing() {
        if flashkraft_core::flash_helper::started_by_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let img = image(dir.path(), "a.img", &[7u8; 8192]);
        let victim = image(dir.path(), "victim.bin", b"precious");
        let request = HelperRequest {
            image: img,
            devices: vec![victim.display().to_string()],
        };

        let mut out = Vec::new();
        let code = run(&request, std::io::empty(), &mut out);

        assert_eq!(code, EXIT_REFUSED);
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        let line = String::from_utf8(out).unwrap();
        let update: MultiUpdate = serde_json::from_str(line.trim()).unwrap();
        let MultiUpdate::Finished(summary) = update else {
            panic!("expected Finished, got {update:?}");
        };
        assert!(summary.succeeded.is_empty());
        assert!(summary.failed[0].1.contains("started by root"));
    }

    // ── control channel ──────────────────────────────────────────────────────

    fn wait_for(flag: &AtomicBool) -> bool {
        for _ in 0..200 {
            if flag.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn a_cancel_line_or_a_closed_pipe_cancels() {
        for input in ["cancel\n", "noise\n  cancel  \n", ""] {
            let cancel = Arc::new(AtomicBool::new(false));
            watch_control(
                std::io::Cursor::new(input.as_bytes().to_vec()),
                cancel.clone(),
            );
            assert!(wait_for(&cancel), "{input:?}");
        }
    }

    #[test]
    fn an_open_silent_pipe_does_not_cancel() {
        let (reader, _writer) = std::io::pipe().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        watch_control(BufReader::new(reader), cancel.clone());
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(!cancel.load(Ordering::SeqCst));
    }

    // ── wire format ──────────────────────────────────────────────────────────

    #[test]
    fn every_update_survives_the_wire() {
        let updates = [
            FlashUpdate::Stage(flashkraft_core::FlashStage::Verifying),
            FlashUpdate::Progress {
                progress: 0.5,
                bytes_written: 10,
                speed_mb_s: 1.5,
            },
            FlashUpdate::VerifyProgress {
                overall: 0.25,
                bytes_read: 1,
                total_bytes: 4,
                speed_mb_s: 2.0,
            },
            FlashUpdate::Message("line\nwith \"quotes\"".into()),
            FlashUpdate::Completed,
            FlashUpdate::Failed("boom".into()),
        ];
        for update in updates {
            let wire = MultiUpdate::Target {
                index: 3,
                device: "/dev/sdb".into(),
                update,
            };
            let mut line = Vec::new();
            emit(&mut line, &wire);
            assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1, "one line");
            let back: MultiUpdate = serde_json::from_slice(&line).unwrap();
            assert_eq!(back, wire);
        }
    }

    // ── parent side, against stand-in helpers ────────────────────────────────

    #[cfg(unix)]
    fn shell(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        c
    }

    #[cfg(unix)]
    fn collect(cmd: Command, cancel: Arc<AtomicBool>) -> Vec<MultiUpdate> {
        let devices = [PathBuf::from("/dev/sdx"), PathBuf::from("/dev/sdy")];
        spawn_command(cmd, &devices, cancel)
            .unwrap()
            .into_iter()
            .collect()
    }

    #[cfg(unix)]
    fn last_summary(updates: &[MultiUpdate]) -> &MultiSummary {
        match updates.last() {
            Some(MultiUpdate::Finished(s)) => s,
            other => panic!("stream must end with Finished, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn updates_are_forwarded_until_finished() {
        let finished = serde_json::to_string(&MultiUpdate::Finished(MultiSummary {
            succeeded: vec!["/dev/sdx".into()],
            failed: vec![],
        }))
        .unwrap();
        let target = serde_json::to_string(&MultiUpdate::Target {
            index: 0,
            device: "/dev/sdx".into(),
            update: FlashUpdate::Completed,
        })
        .unwrap();
        let script = format!("echo garbage; echo '{target}'; echo '{finished}'; echo trailing");
        let updates = collect(shell(&script), Arc::new(AtomicBool::new(false)));
        assert_eq!(updates.len(), 2, "garbage skipped, nothing after Finished");
        assert!(last_summary(&updates).all_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_dismissed_password_prompt_fails_every_drive() {
        let updates = collect(shell("exit 126"), Arc::new(AtomicBool::new(false)));
        let summary = last_summary(&updates);
        assert_eq!(summary.failed.len(), 2);
        assert!(summary.failed[0].1.contains("Authentication was cancelled"));
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_dies_reports_its_stderr() {
        let updates = collect(
            shell("echo 'disk on fire' >&2; exit 3"),
            Arc::new(AtomicBool::new(false)),
        );
        assert!(last_summary(&updates).failed[0].1.contains("disk on fire"));
    }

    #[cfg(unix)]
    #[test]
    fn cancel_reaches_the_helper_through_its_stdin() {
        // Stands in for the helper: waits for the cancel line, then reports.
        let finished = serde_json::to_string(&MultiUpdate::Finished(MultiSummary::all_failed(
            &[PathBuf::from("/dev/sdx")],
            "stopped on request",
        )))
        .unwrap();
        let script = format!("read line; [ \"$line\" = cancel ] && echo '{finished}'");
        let cancel = Arc::new(AtomicBool::new(false));
        let rx =
            spawn_command(shell(&script), &[PathBuf::from("/dev/sdx")], cancel.clone()).unwrap();
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(150))
                .is_err(),
            "nothing before the cancel"
        );
        cancel.store(true, Ordering::SeqCst);
        let update = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        let MultiUpdate::Finished(summary) = update else {
            panic!("expected Finished");
        };
        assert_eq!(summary.failed[0].1, "stopped on request");
    }

    #[test]
    fn silent_exits_are_explained() {
        assert!(describe_silent_exit(Some(126), false, "").contains("Authentication"));
        assert!(describe_silent_exit(Some(127), false, "").contains("Not authorized"));
        assert!(describe_silent_exit(Some(1), true, "x").contains("cancelled"));
        assert!(describe_silent_exit(Some(0), false, "").contains("without reporting"));
        assert!(describe_silent_exit(None, false, "").contains("terminated"));
        assert!(describe_silent_exit(Some(1), false, " oops \n").ends_with("oops"));
    }
}
