//! The command line: FlashKraft without the interface, for scripts.
//!
//! ```text
//! flashkraft-tui                          the interactive interface
//! flashkraft-tui list                     the drives that can be flashed
//! flashkraft-tui flash <image|url> <drive>...
//! flashkraft-tui clone <drive> <drive>...
//! flashkraft-tui backup <drive> <file>
//! flashkraft-tui format <drive>           an ordinary FAT stick again
//! flashkraft-tui check <drive>            does it hold what it claims?
//! ```
//!
//! The commands run the same code as the interface: the same drive
//! detection, the same checks before anything is erased
//! (`validate_targets`), the same pipeline. What differs is who confirms —
//! `--yes`, or a typed `yes` at a terminal — and where progress goes:
//! readable lines on stderr, or with `--json` one JSON object per line on
//! stdout.
//!
//! Exit status: `0` everything asked for was done, `1` it failed, `2` it
//! was refused before anything was touched.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::{Args, Parser, Subcommand};
use flashkraft_core::backup::{BackupUpdate, spawn_backup};
use flashkraft_core::checksum::{self, Expected};
use flashkraft_core::commands::{demo, load_drives_sync};
use flashkraft_core::domain::{DriveInfo, ImageInfo, validate_targets};
use flashkraft_core::download::{self, DownloadUpdate};
use flashkraft_core::multi_flash::{DEFAULT_MAX_PARALLEL, MultiState, MultiUpdate};
use flashkraft_core::{FlashUpdate, spawn_multi_flash};

/// Everything asked for was done.
pub const EXIT_OK: i32 = 0;
/// It was started and failed (or was cancelled).
pub const EXIT_FAILED: i32 = 1;
/// It was refused before anything was touched.
pub const EXIT_REFUSED: i32 = 2;

/// FlashKraft — write OS images to USB drives and SD cards.
#[derive(Debug, Parser)]
#[command(name = "flashkraft-tui", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List the drives that can be flashed
    List {
        /// Print the drives as JSON
        #[arg(long)]
        json: bool,
    },
    /// Write an image (a file or an https:// URL) to one or more drives
    Flash(FlashArgs),
    /// Copy one drive onto one or more other drives
    Clone(CloneArgs),
    /// Save a drive as an image file (.img, .img.gz, .img.zst, .img.xz)
    Backup(BackupArgs),
    /// Erase a drive and give it one FAT partition: an ordinary stick again
    Format(FormatArgs),
    /// Test whether a drive holds what it claims (finds fake flash drives); erases it
    Check(CheckArgs),
}

#[derive(Debug, Args)]
pub struct FormatArgs {
    /// The drive to erase and format
    pub drive: String,
    /// Volume label (up to 11 letters, digits, space, _ or -)
    #[arg(long, default_value = "FLASHKRAFT")]
    pub label: String,
    #[command(flatten)]
    pub common: Common,
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The drive to test
    pub drive: String,
    /// Write and read back every byte instead of samples (slow, certain)
    #[arg(long)]
    pub full: bool,
    #[command(flatten)]
    pub common: Common,
}

#[derive(Debug, Args)]
pub struct FlashArgs {
    /// Image file (raw, .xz, .gz, .bz2, .zst, .zip) or http(s) URL
    pub image: String,
    /// Drives to erase and write, e.g. /dev/sdb
    #[arg(required = true)]
    pub drives: Vec<String>,
    /// The image's SHA-256; the flash is refused when the file differs
    #[arg(long, value_name = "HEX")]
    pub sha256: Option<String>,
    #[command(flatten)]
    pub common: Common,
}

#[derive(Debug, Args)]
pub struct CloneArgs {
    /// The drive to copy
    pub source: String,
    /// Drives to erase and write
    #[arg(required = true)]
    pub drives: Vec<String>,
    #[command(flatten)]
    pub common: Common,
}

#[derive(Debug, Args)]
pub struct BackupArgs {
    /// The drive to read
    pub drive: String,
    /// The image file to write; .gz, .zst and .xz are compressed
    pub file: PathBuf,
    /// Replace the file if it exists
    #[arg(long)]
    pub overwrite: bool,
    /// Progress as JSON lines on stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct Common {
    /// Erase the drives without asking
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Progress as JSON lines on stdout
    #[arg(long)]
    pub json: bool,
}

impl Command {
    /// Whether the command may have to open a raw device (and so may ask
    /// for root). Listing never does; nothing does in demo mode.
    pub fn needs_root(&self, demo: bool) -> bool {
        !demo && !matches!(self, Command::List { .. })
    }
}

/// Where a command's output goes, and how the user confirms.
pub struct Io<'a> {
    /// Machine-readable output (`--json`) and results.
    pub out: &'a mut dyn Write,
    /// Progress and messages for a person.
    pub err: &'a mut dyn Write,
    /// Answers to questions, when a person is there to give them.
    pub answers: Option<&'a mut dyn BufRead>,
}

impl std::fmt::Debug for Io<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Io")
            .field("interactive", &self.answers.is_some())
            .finish_non_exhaustive()
    }
}

impl Io<'_> {
    fn say(&mut self, line: &str) {
        let _ = writeln!(self.err, "{line}");
    }

    fn json<T: serde::Serialize>(&mut self, value: &T) {
        if let Ok(line) = serde_json::to_string(value) {
            let _ = writeln!(self.out, "{line}");
            let _ = self.out.flush();
        }
    }

    fn refuse(&mut self, reason: &str) -> i32 {
        self.say(&format!("flashkraft: {reason}"));
        EXIT_REFUSED
    }
}

/// Run a command with the process's own streams. Questions are only asked
/// when stdin is a terminal.
pub fn run_with_stdio(command: &Command) -> i32 {
    let stdin = std::io::stdin();
    let mut lock;
    let answers: Option<&mut dyn BufRead> = if stdin.is_terminal() {
        lock = stdin.lock();
        Some(&mut lock)
    } else {
        None
    };
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    run(
        command,
        Io {
            out: &mut out,
            err: &mut err,
            answers,
        },
    )
}

/// Run a command; returns the process exit status.
pub fn run(command: &Command, mut io: Io<'_>) -> i32 {
    match command {
        Command::List { json } => list(*json, &mut io),
        Command::Flash(args) => flash(args, &mut io),
        Command::Clone(args) => clone(args, &mut io),
        Command::Backup(args) => backup(args, &mut io),
        Command::Format(args) => format(args, &mut io),
        Command::Check(args) => check(args, &mut io),
    }
}

// ── list ─────────────────────────────────────────────────────────────────────

/// What `list --json` prints per drive.
#[derive(Debug, serde::Serialize, PartialEq)]
pub struct DriveRow {
    pub device: String,
    pub name: String,
    pub size_bytes: u64,
    pub mount_point: Option<String>,
    /// The drive can be chosen as a target.
    pub usable: bool,
    /// Why not, when it cannot.
    pub reason: Option<String>,
}

/// The rows of `list` for a set of detected drives.
pub fn drive_rows(drives: &[DriveInfo]) -> Vec<DriveRow> {
    drives
        .iter()
        .map(|d| {
            let reason = flashkraft_core::domain::validate_flash_target(d, None).err();
            DriveRow {
                device: d.device_path.clone(),
                name: d.name.clone(),
                size_bytes: d.size_bytes(),
                mount_point: (d.mount_point != d.device_path).then(|| d.mount_point.clone()),
                usable: reason.is_none(),
                reason,
            }
        })
        .collect()
}

fn list(json: bool, io: &mut Io<'_>) -> i32 {
    let rows = drive_rows(&load_drives_sync());
    if json {
        io.json(&rows);
        return EXIT_OK;
    }
    if rows.is_empty() {
        io.say("No removable drives found.");
    }
    for row in rows {
        let note = row.reason.map(|r| format!("  [{r}]")).unwrap_or_default();
        let _ = writeln!(
            io.out,
            "{:<16} {:>10}  {}{note}",
            row.device,
            flashkraft_core::fmt_bytes(row.size_bytes),
            row.name
        );
    }
    EXIT_OK
}

// ── flash ────────────────────────────────────────────────────────────────────

/// Fetch the image when it is a URL; returns the local path.
fn resolve_image(image: &str, json: bool, io: &mut Io<'_>) -> Result<PathBuf, String> {
    if !download::is_url(image) {
        return Ok(PathBuf::from(image));
    }
    let dir = download::downloads_dir()
        .ok_or_else(|| "no directory to download to (set FLASHKRAFT_DOWNLOAD_DIR)".to_string())?;
    let mut state = download::DownloadState::new(image);
    let mut last_percent = None;
    for update in download::spawn_download(image, &dir, Arc::default()) {
        if json {
            io.json(&serde_json::json!({ "download": &update }));
        }
        match update {
            DownloadUpdate::Done(path) => return Ok(path),
            DownloadUpdate::Failed(error) => return Err(error),
            DownloadUpdate::Message(message) => {
                if !json {
                    io.say(&message);
                }
            }
            progress => {
                state.apply(&progress);
                let percent = state.fraction().map(|f| (f * 100.0) as u32 / 10 * 10);
                if !json && percent != last_percent {
                    last_percent = percent;
                    io.say(&format!("downloading {}: {}", state.name, state.summary()));
                }
            }
        }
    }
    Err("the download ended unexpectedly".to_string())
}

/// Ask before erasing, unless `--yes` was given. `Err` is the refusal.
fn confirm(drives: &[DriveInfo], yes: bool, io: &mut Io<'_>) -> Result<(), String> {
    if yes {
        return Ok(());
    }
    for d in drives {
        io.say(&format!(
            "  {}  {}  {}",
            d.device_path,
            flashkraft_core::fmt_bytes(d.size_bytes()),
            d.name
        ));
    }
    let plural = if drives.len() == 1 { "" } else { "s" };
    let Some(answers) = io.answers.as_mut() else {
        return Err(format!(
            "refusing to erase {} drive{plural} without --yes (no terminal to ask at)",
            drives.len()
        ));
    };
    let _ = write!(
        io.err,
        "Everything on {} drive{plural} will be erased. Type 'yes' to go on: ",
        drives.len()
    );
    let _ = io.err.flush();
    let mut answer = String::new();
    let _ = answers.read_line(&mut answer);
    if answer.trim() == "yes" {
        Ok(())
    } else {
        Err("not confirmed; nothing was written".to_string())
    }
}

/// Flash `image` to `targets` and report; returns the exit status.
fn run_flash(
    image: &Path,
    image_size_mb: f64,
    targets: &[DriveInfo],
    json: bool,
    io: &mut Io<'_>,
) -> i32 {
    let devices: Vec<PathBuf> = targets
        .iter()
        .map(|d| PathBuf::from(&d.device_path))
        .collect();
    let labels: Vec<String> = targets.iter().map(|d| d.device_path.clone()).collect();
    let mut state = MultiState::new(&labels);
    let mut last_percent = None;
    let mut all_ok = false;

    let cancel = Arc::new(AtomicBool::new(false));
    for update in spawn_multi_flash(image, &devices, DEFAULT_MAX_PARALLEL, cancel) {
        state.apply(&update);
        if json {
            io.json(&update);
        }
        match &update {
            MultiUpdate::Finished(summary) => {
                all_ok = summary.all_ok();
                // Every drive that was written goes into the shared history.
                for device in &summary.succeeded {
                    let label = targets
                        .iter()
                        .find(|d| &d.device_path == device)
                        .map(|d| format!("{} ({:.1} GB)", d.name, d.size_gb))
                        .unwrap_or_else(|| device.clone());
                    // A history write must never fail a flash.
                    let _ = flashkraft_core::settings::record_flash(
                        flashkraft_core::FlashHistoryEntry::new(
                            image.display().to_string(),
                            label,
                            image_size_mb,
                        ),
                    );
                }
                if !json {
                    for device in &summary.succeeded {
                        io.say(&format!("{device}: written and verified"));
                    }
                    for (device, error) in &summary.failed {
                        io.say(&format!("{device}: FAILED — {error}"));
                    }
                }
            }
            MultiUpdate::Target { device, update, .. } if !json => match update {
                FlashUpdate::Stage(stage) => io.say(&format!("{device}: {stage}")),
                FlashUpdate::Message(message) if message.starts_with("Warning") => {
                    io.say(&format!("{device}: {message}"));
                }
                _ => {
                    let percent = (state.overall() * 100.0) as u32 / 5 * 5;
                    if Some(percent) != last_percent {
                        last_percent = Some(percent);
                        io.say(&format!("{percent}%"));
                    }
                }
            },
            MultiUpdate::Target { .. } => {}
        }
    }
    if all_ok { EXIT_OK } else { EXIT_FAILED }
}

fn flash(args: &FlashArgs, io: &mut Io<'_>) -> i32 {
    let expected = match args.sha256.as_deref().map(checksum::parse_sha256) {
        Some(None) => return io.refuse("--sha256 takes 64 hexadecimal digits"),
        Some(Some(sha256)) => Some(Expected {
            sha256,
            origin: "--sha256".to_string(),
        }),
        None => None,
    };
    let path = match resolve_image(&args.image, args.common.json, io) {
        Ok(path) => path,
        Err(error) => return io.refuse(&error),
    };
    if !path.is_file() {
        return io.refuse(&format!("image file not found: {}", path.display()));
    }
    // The given checksum first: a wrong file must not get as far as a drive.
    if let Some(expected) = &expected {
        match checksum::verify_image(&path, Some(expected), &AtomicBool::new(false), |_, _| {}) {
            Ok(_) => io.say("The image matches the given SHA-256"),
            Err(error) => return io.refuse(&error),
        }
    }
    let image = ImageInfo::from_path(path.clone());
    let targets = match validate_targets(&image, &args.drives, &load_drives_sync()) {
        Ok(targets) => targets,
        Err(error) => return io.refuse(&error),
    };
    if let Some(warning) = image.format().warning() {
        io.say(&format!("Warning — {warning}"));
    }
    io.say(&format!("Image: {}", path.display()));
    if let Err(refusal) = confirm(&targets, args.common.yes, io) {
        return io.refuse(&refusal);
    }
    run_flash(&path, image.size_mb, &targets, args.common.json, io)
}

// ── clone ────────────────────────────────────────────────────────────────────

/// The drive `device` among the detected ones.
fn detected<'a>(drives: &'a [DriveInfo], device: &str) -> Result<&'a DriveInfo, String> {
    drives
        .iter()
        .find(|d| d.device_path == device)
        .ok_or_else(|| format!("{device} is not a detected drive (see `flashkraft-tui list`)"))
}

fn clone(args: &CloneArgs, io: &mut Io<'_>) -> i32 {
    if demo::is_demo() {
        return io.refuse("clone is not available in demo mode");
    }
    let drives = load_drives_sync();
    let source = match detected(&drives, &args.source) {
        Ok(source) => source,
        Err(error) => return io.refuse(&error),
    };
    // The source drive stands in for the image: its size is what must fit.
    let image = ImageInfo {
        path: PathBuf::from(&source.device_path),
        name: source.name.clone(),
        size_mb: source.size_bytes() as f64 / (1024.0 * 1024.0),
    };
    let targets = match validate_targets(&image, &args.drives, &drives) {
        Ok(targets) => targets,
        Err(error) => return io.refuse(&error),
    };
    io.say(&format!("Source: {} ({})", source.device_path, source.name));
    if let Err(refusal) = confirm(&targets, args.common.yes, io) {
        return io.refuse(&refusal);
    }
    run_flash(&image.path, image.size_mb, &targets, args.common.json, io)
}

// ── backup ───────────────────────────────────────────────────────────────────

fn backup(args: &BackupArgs, io: &mut Io<'_>) -> i32 {
    if demo::is_demo() {
        return io.refuse("backup is not available in demo mode");
    }
    let drives = load_drives_sync();
    let drive = match detected(&drives, &args.drive) {
        Ok(drive) => drive,
        Err(error) => return io.refuse(&error),
    };
    io.say(&format!(
        "Backing up {} ({}) to {}",
        drive.device_path,
        drive.name,
        args.file.display()
    ));

    let mut last_percent = None;
    let cancel = Arc::new(AtomicBool::new(false));
    for update in spawn_backup(
        &drive.device_path,
        &args.file,
        args.overwrite,
        cancel.clone(),
    ) {
        if args.json {
            io.json(&update);
        }
        match update {
            BackupUpdate::Done {
                path,
                file_len,
                sha256,
                ..
            } => {
                if !args.json {
                    io.say(&format!(
                        "{}: {} — sha256 {sha256}",
                        path.display(),
                        flashkraft_core::fmt_bytes(file_len)
                    ));
                }
                return EXIT_OK;
            }
            BackupUpdate::Failed(error) => {
                io.say(&format!("flashkraft: {error}"));
                return EXIT_FAILED;
            }
            BackupUpdate::Message(message) => {
                if !args.json {
                    io.say(&message);
                }
            }
            BackupUpdate::Progress { bytes, total, .. } => {
                let percent = (bytes.saturating_mul(100) / total.max(1)) as u32 / 5 * 5;
                if !args.json && Some(percent) != last_percent {
                    last_percent = Some(percent);
                    io.say(&format!("{percent}%"));
                }
            }
        }
    }
    cancel.store(true, Ordering::SeqCst);
    io.say("flashkraft: the backup ended unexpectedly");
    EXIT_FAILED
}

// ── format, check ────────────────────────────────────────────────────────────

/// The detected drive `device`, if it may be erased; else the refusal.
fn erasable(device: &str, what: &str) -> Result<DriveInfo, String> {
    if demo::is_demo() {
        return Err(format!("{what} is not available in demo mode"));
    }
    let drives = load_drives_sync();
    let drive = detected(&drives, device)?;
    flashkraft_core::domain::validate_flash_target(drive, None)
        .map_err(|reason| format!("{} ({device}): {reason}", drive.name))?;
    Ok(drive.clone())
}

/// Run a drive tool on a thread of its own, showing its stages, warnings
/// and progress; returns what the tool returned.
fn run_tool<T: Send + 'static>(
    json: bool,
    io: &mut Io<'_>,
    tool: impl FnOnce(&std::sync::mpsc::Sender<flashkraft_core::FlashEvent>) -> Result<T, String>
    + Send
    + 'static,
) -> Result<T, String> {
    use flashkraft_core::FlashEvent;
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("flashkraft-tool".into())
        .spawn(move || tool(&tx))
        .map_err(|e| format!("cannot start a thread: {e}"))?;
    let mut last_percent = None;
    for event in rx {
        if json {
            continue;
        }
        match event {
            FlashEvent::Stage(stage) => io.say(&stage.to_string()),
            FlashEvent::Log(message) => io.say(&message),
            FlashEvent::VerifyProgress {
                bytes_read,
                total_bytes,
                ..
            } => {
                let percent =
                    (bytes_read.saturating_mul(100) / total_bytes.max(1)) as u32 / 10 * 10;
                if Some(percent) != last_percent {
                    last_percent = Some(percent);
                    io.say(&format!("{percent}%"));
                }
            }
            _ => {}
        }
    }
    worker
        .join()
        .unwrap_or_else(|_| Err("the operation stopped unexpectedly".to_string()))
}

fn format(args: &FormatArgs, io: &mut Io<'_>) -> i32 {
    let drive = match erasable(&args.drive, "format") {
        Ok(drive) => drive,
        Err(refusal) => return io.refuse(&refusal),
    };
    if let Err(refusal) = confirm(std::slice::from_ref(&drive), args.common.yes, io) {
        return io.refuse(&refusal);
    }
    let (device, label) = (drive.device_path.clone(), args.label.clone());
    let result = run_tool(args.common.json, io, move |tx| {
        flashkraft_core::flash_helper::tools::format_drive(
            &device,
            &label,
            tx,
            &AtomicBool::new(false),
        )
    });
    match result {
        Ok(report) => {
            if args.common.json {
                io.json(&report);
            } else {
                io.say(&format!(
                    "{}: {} \"{}\", {}",
                    drive.device_path,
                    report.file_system,
                    report.label,
                    flashkraft_core::fmt_bytes(report.partition_bytes)
                ));
            }
            EXIT_OK
        }
        Err(error) => {
            io.say(&format!("flashkraft: {error}"));
            EXIT_FAILED
        }
    }
}

fn check(args: &CheckArgs, io: &mut Io<'_>) -> i32 {
    let drive = match erasable(&args.drive, "check") {
        Ok(drive) => drive,
        Err(refusal) => return io.refuse(&refusal),
    };
    if let Err(refusal) = confirm(std::slice::from_ref(&drive), args.common.yes, io) {
        return io.refuse(&refusal);
    }
    let (device, full) = (drive.device_path.clone(), args.full);
    let result = run_tool(args.common.json, io, move |tx| {
        flashkraft_core::flash_helper::tools::check_capacity(
            &device,
            full,
            tx,
            &AtomicBool::new(false),
        )
    });
    match result {
        Ok(report) => {
            if args.common.json {
                io.json(&report);
            } else {
                io.say(&capacity_verdict(&drive.device_path, &report));
            }
            // A fake drive is a failed check: scripts can rely on the status.
            if report.genuine() {
                EXIT_OK
            } else {
                EXIT_FAILED
            }
        }
        Err(error) => {
            io.say(&format!("flashkraft: {error}"));
            EXIT_FAILED
        }
    }
}

/// What a capacity check found, in a sentence.
pub fn capacity_verdict(
    device: &str,
    report: &flashkraft_core::flash_helper::tools::CapacityReport,
) -> String {
    let size = flashkraft_core::fmt_bytes;
    if report.genuine() {
        let how = if report.full {
            "every byte"
        } else {
            "samples across the drive"
        };
        format!(
            "{device}: genuine — {how} came back as written ({}). \
             The drive is now blank: format or flash it.",
            size(report.claimed_bytes)
        )
    } else {
        format!(
            "{device}: NOT what it claims — it reports {}, but only about {} hold data \
             ({} of {} places tested came back wrong). Do not trust it with files.",
            size(report.claimed_bytes),
            size(report.usable_bytes),
            report.bad_probes,
            report.probes
        )
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
