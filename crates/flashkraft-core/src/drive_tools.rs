//! The drive tools, as one job every front-end can run: back a drive up,
//! clone it, format it, check its capacity.
//!
//! A front-end builds a [`ToolRequest`], checks it with [`authorize`]
//! against freshly detected drives, and runs it with [`spawn_tool`], which
//! streams [`ToolUpdate`]s ending in exactly one `Done` or `Failed`.
//! [`ToolState`] folds the stream into what a screen shows.
//!
//! The work itself is in [`crate::backup`], the flash pipeline (a clone is a
//! flash whose image is a drive) and [`crate::flash_helper::tools`]. Demo
//! mode simulates every tool and touches nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use serde::{Deserialize, Serialize};

use crate::backup::{self, BackupUpdate};
use crate::domain::{DriveInfo, ImageInfo, validate_flash_target, validate_targets};
use crate::flash_helper::tools::{self, CapacityReport, FormatReport};
use crate::flash_helper::{FlashEvent, FlashUpdate};

/// What the user sees when a tool is cancelled.
pub const CANCELLED_MSG: &str = "Cancelled";

/// Something to do with a drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolRequest {
    /// Read `device` into the image file `dest`.
    Backup {
        device: String,
        dest: PathBuf,
        overwrite: bool,
    },
    /// Copy `source` onto `target`. Erases `target`.
    Clone { source: String, target: String },
    /// One FAT partition labelled `label`. Erases `device`.
    Format { device: String, label: String },
    /// Test whether `device` holds what it claims. Erases it.
    Check { device: String, full: bool },
}

impl ToolRequest {
    /// The drive whose content is lost, if the tool erases one.
    pub fn erases(&self) -> Option<&str> {
        match self {
            Self::Backup { .. } => None,
            Self::Clone { target, .. } => Some(target),
            Self::Format { device, .. } | Self::Check { device, .. } => Some(device),
        }
    }

    /// A short name for titles: "Backup", "Clone", …
    pub fn name(&self) -> &'static str {
        match self {
            Self::Backup { .. } => "Backup",
            Self::Clone { .. } => "Clone",
            Self::Format { .. } => "Format",
            Self::Check { full: false, .. } => "Capacity check",
            Self::Check { full: true, .. } => "Full capacity check",
        }
    }

    /// What is about to happen, in a sentence — for the confirmation.
    pub fn describe(&self) -> String {
        match self {
            Self::Backup { device, dest, .. } => {
                format!("Save {device} as the image {}", dest.display())
            }
            Self::Clone { source, target } => {
                format!("Copy {source} onto {target}. Everything on {target} will be erased.")
            }
            Self::Format { device, label } => format!(
                "Erase {device} and give it one FAT partition \"{}\".",
                tools::fat_label(label)
            ),
            Self::Check { device, full } => format!(
                "Test {device} by writing to it and reading back ({}). Everything on it will be erased.",
                if *full {
                    "every byte; this takes long"
                } else {
                    "samples across the drive"
                }
            ),
        }
    }
}

/// One message of a running tool. The last one is `Done` or `Failed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToolUpdate {
    /// What the tool is doing now.
    Stage(String),
    /// A line for the log.
    Message(String),
    Progress {
        fraction: f32,
        speed_mb_s: f32,
    },
    /// Finished; the text says what was made or found.
    Done(String),
    Failed(String),
}

/// What a screen shows about a tool: fold the updates in with `apply`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ToolState {
    pub name: String,
    pub stage: String,
    pub message: String,
    pub fraction: f32,
    pub speed_mb_s: f32,
    /// `None` while it runs; then what it made or found, or why it failed.
    pub verdict: Option<Result<String, String>>,
}

impl ToolState {
    pub fn new(request: &ToolRequest) -> Self {
        Self {
            name: request.name().to_string(),
            stage: "Starting…".to_string(),
            ..Self::default()
        }
    }

    pub fn apply(&mut self, update: &ToolUpdate) {
        match update {
            ToolUpdate::Stage(stage) => self.stage.clone_from(stage),
            ToolUpdate::Message(message) => self.message.clone_from(message),
            ToolUpdate::Progress {
                fraction,
                speed_mb_s,
            } => {
                // Never backwards within a tool; NaN is not progress.
                if fraction.is_finite() {
                    self.fraction = self.fraction.max(fraction.clamp(0.0, 1.0));
                }
                self.speed_mb_s = *speed_mb_s;
            }
            ToolUpdate::Done(summary) => {
                self.fraction = 1.0;
                self.verdict = Some(Ok(summary.clone()));
            }
            ToolUpdate::Failed(error) => self.verdict = Some(Err(error.clone())),
        }
    }

    pub fn is_running(&self) -> bool {
        self.verdict.is_none()
    }
}

fn detected<'a>(drives: &'a [DriveInfo], device: &str) -> Result<&'a DriveInfo, String> {
    drives
        .iter()
        .find(|d| d.device_path == device)
        .ok_or_else(|| format!("{device} is not a detected drive (was it unplugged?)"))
}

/// The last check before a tool runs. `drives` must be a fresh detection by
/// the caller's own process.
///
/// Every drive named must be a detected one. A drive that is erased must
/// also pass the checks of a flash target (no system drive, not
/// read-only); a clone's target must hold the source.
pub fn authorize(request: &ToolRequest, drives: &[DriveInfo]) -> Result<(), String> {
    let erasable = |device: &str| {
        let drive = detected(drives, device)?;
        validate_flash_target(drive, None)
            .map_err(|reason| format!("{} ({device}): {reason}", drive.name))
    };
    match request {
        ToolRequest::Backup { device, dest, .. } => {
            detected(drives, device)?;
            if dest.as_os_str().is_empty() {
                return Err("Give the image file a name".to_string());
            }
            Ok(())
        }
        ToolRequest::Clone { source, target } => {
            let source_drive = detected(drives, source)?;
            if source == target {
                return Err("Source and target are the same drive".to_string());
            }
            // The source stands in for the image: its size is what must fit.
            let image = ImageInfo {
                path: PathBuf::from(source),
                name: source_drive.name.clone(),
                size_mb: source_drive.size_bytes() as f64 / (1024.0 * 1024.0),
            };
            validate_targets(&image, std::slice::from_ref(target), drives).map(|_| ())
        }
        ToolRequest::Format { device, .. } | ToolRequest::Check { device, .. } => erasable(device),
    }
}

/// `50%`-style sentence about a finished format.
pub fn format_summary(device: &str, report: &FormatReport) -> String {
    format!(
        "{device} is now a {} drive \"{}\" ({}).",
        report.file_system,
        report.label,
        crate::fmt_bytes(report.partition_bytes)
    )
}

/// What a capacity check found, in a sentence.
pub fn capacity_summary(device: &str, report: &CapacityReport) -> String {
    let size = crate::fmt_bytes;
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

/// Run `request` on a thread of its own.
///
/// The receiver gets stages, log lines and progress, and exactly one final
/// `Done` or `Failed`. Setting `cancel` stops the tool. Call [`authorize`]
/// first: this runs what it is given.
pub fn spawn_tool(request: ToolRequest, cancel: Arc<AtomicBool>) -> mpsc::Receiver<ToolUpdate> {
    let (tx, rx) = mpsc::channel();
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("flashkraft-tool".into())
        .spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| {
                if crate::commands::demo::is_demo() {
                    simulate(&request, demo_step_ms(), &cancel, &tx)
                } else {
                    run(&request, &cancel, &tx)
                }
            });
            let verdict = match std::panic::catch_unwind(run) {
                Ok(Ok(summary)) => ToolUpdate::Done(summary),
                Ok(Err(error)) => ToolUpdate::Failed(error),
                Err(_) => ToolUpdate::Failed("The tool stopped unexpectedly".to_string()),
            };
            let _ = tx.send(verdict);
        });
    if let Err(error) = spawned {
        let _ = failed.send(ToolUpdate::Failed(format!(
            "Cannot start the tool thread: {error}"
        )));
    }
    rx
}

fn demo_step_ms() -> u64 {
    std::env::var("FLASHKRAFT_DEMO_STEP_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60)
}

/// Play a tool without touching anything (demo mode).
fn simulate(
    request: &ToolRequest,
    step_ms: u64,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<ToolUpdate>,
) -> Result<String, String> {
    let _ = tx.send(ToolUpdate::Stage(format!(
        "{} (simulated)…",
        request.name()
    )));
    for step in 0..=40u8 {
        if cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED_MSG.to_string());
        }
        let _ = tx.send(ToolUpdate::Progress {
            fraction: f32::from(step) / 40.0,
            speed_mb_s: 42.0,
        });
        std::thread::sleep(std::time::Duration::from_millis(step_ms));
    }
    Ok(format!(
        "Demo mode: {} was simulated; no drive was touched.",
        request.name().to_lowercase()
    ))
}

/// Forward the pipeline's events of a format or check as tool updates.
fn forward_events(
    events: mpsc::Receiver<FlashEvent>,
    tx: &mpsc::Sender<ToolUpdate>,
) -> std::thread::JoinHandle<()> {
    let tx = tx.clone();
    std::thread::spawn(move || {
        for event in events {
            let update = match event {
                FlashEvent::Stage(stage) => ToolUpdate::Stage(stage.to_string()),
                FlashEvent::Log(message) => ToolUpdate::Message(message),
                FlashEvent::VerifyProgress {
                    bytes_read,
                    total_bytes,
                    speed_mb_s,
                } => ToolUpdate::Progress {
                    fraction: (bytes_read as f64 / total_bytes.max(1) as f64) as f32,
                    speed_mb_s,
                },
                _ => continue,
            };
            if tx.send(update).is_err() {
                break;
            }
        }
    })
}

fn cancelled_or(error: String, cancel: &AtomicBool) -> String {
    if cancel.load(Ordering::SeqCst) {
        CANCELLED_MSG.to_string()
    } else {
        error
    }
}

fn run(
    request: &ToolRequest,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<ToolUpdate>,
) -> Result<String, String> {
    match request {
        ToolRequest::Backup {
            device,
            dest,
            overwrite,
        } => run_backup(device, dest, *overwrite, cancel, tx),
        ToolRequest::Clone { source, target } => run_clone(source, target, cancel, tx),
        ToolRequest::Format { device, label } => {
            let (events_tx, events) = mpsc::channel();
            let forwarder = forward_events(events, tx);
            let result = tools::format_drive(device, label, &events_tx, cancel);
            drop(events_tx);
            let _ = forwarder.join();
            result
                .map(|report| format_summary(device, &report))
                .map_err(|e| cancelled_or(e, cancel))
        }
        ToolRequest::Check { device, full } => {
            let (events_tx, events) = mpsc::channel();
            let forwarder = forward_events(events, tx);
            let result = tools::check_capacity(device, *full, &events_tx, cancel);
            drop(events_tx);
            let _ = forwarder.join();
            result
                .map(|report| capacity_summary(device, &report))
                .map_err(|e| cancelled_or(e, cancel))
        }
    }
}

fn run_backup(
    device: &str,
    dest: &Path,
    overwrite: bool,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<ToolUpdate>,
) -> Result<String, String> {
    let _ = tx.send(ToolUpdate::Stage(format!("Reading {device}…")));
    for update in backup::spawn_backup(device, dest, overwrite, cancel.clone()) {
        match update {
            BackupUpdate::Progress {
                bytes,
                total,
                speed_mb_s,
            } => {
                let _ = tx.send(ToolUpdate::Progress {
                    fraction: (bytes as f64 / total.max(1) as f64) as f32,
                    speed_mb_s,
                });
            }
            BackupUpdate::Message(message) => {
                let _ = tx.send(ToolUpdate::Message(message));
            }
            BackupUpdate::Done {
                path,
                file_len,
                sha256,
                ..
            } => {
                return Ok(format!(
                    "Saved {} ({}). SHA-256 {sha256}",
                    path.display(),
                    crate::fmt_bytes(file_len)
                ));
            }
            BackupUpdate::Failed(error) if error == backup::CANCELLED_MSG => {
                return Err(CANCELLED_MSG.to_string());
            }
            BackupUpdate::Failed(error) => return Err(error),
        }
    }
    Err("The backup ended unexpectedly".to_string())
}

fn run_clone(
    source: &str,
    target: &str,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<ToolUpdate>,
) -> Result<String, String> {
    let (mut write, mut verify) = (0.0f32, 0.0f32);
    let updates = crate::spawn_flash_worker(Path::new(source), Path::new(target), cancel.clone());
    for update in updates {
        let forwarded = match update {
            FlashUpdate::Stage(stage) => ToolUpdate::Stage(stage.to_string()),
            FlashUpdate::Message(message) => ToolUpdate::Message(message),
            FlashUpdate::Progress {
                progress,
                speed_mb_s,
                ..
            } => {
                write = progress;
                ToolUpdate::Progress {
                    fraction: crate::flash_helper::overall_progress(write, verify),
                    speed_mb_s,
                }
            }
            FlashUpdate::VerifyProgress {
                overall,
                speed_mb_s,
                ..
            } => {
                (write, verify) = (1.0, overall);
                ToolUpdate::Progress {
                    fraction: crate::flash_helper::overall_progress(write, verify),
                    speed_mb_s,
                }
            }
            FlashUpdate::Completed => {
                return Ok(format!("{target} now holds a verified copy of {source}."));
            }
            FlashUpdate::Failed(error) => return Err(cancelled_or(error, cancel)),
        };
        let _ = tx.send(forwarded);
    }
    Err("The clone ended unexpectedly".to_string())
}

#[cfg(test)]
#[path = "drive_tools_tests.rs"]
mod tests;
