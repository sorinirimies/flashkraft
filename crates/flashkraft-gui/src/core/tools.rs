//! The "Drive tools" panel: back a drive up, clone it, format it, check its
//! capacity — the form's state and the stream of the running tool.
//!
//! The request is built from the form, checked with
//! `flashkraft_core::drive_tools::authorize` against the current drive list
//! and shown for confirmation; only then does it run. Where it runs follows
//! the flash: in this process on a setuid-root install or in demo mode,
//! else in the privileged helper ([`crate::privileged_helper::spawn_tool`]).

use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool, mpsc};

use flashkraft_core::drive_tools::{self, ToolRequest, ToolState, ToolUpdate};
use futures::StreamExt;
use futures::channel::mpsc as futures_mpsc;
use iced::Subscription;
use iced::stream;

use crate::domain::DriveInfo;

/// The tools the panel offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Backup,
    Clone,
    Format,
    Check,
    CheckFull,
}

impl ToolKind {
    pub const ALL: [Self; 5] = [
        Self::Backup,
        Self::Clone,
        Self::Format,
        Self::Check,
        Self::CheckFull,
    ];

    /// The button's text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Backup => "Back up",
            Self::Clone => "Clone",
            Self::Format => "Format",
            Self::Check => "Check capacity",
            Self::CheckFull => "Check every byte",
        }
    }

    /// What the tool does, under the buttons.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Backup => "Save the whole drive as an image file. Nothing on the drive changes.",
            Self::Clone => "Copy this drive onto another one, which is erased.",
            Self::Format => "Erase the drive and make it an ordinary FAT stick again.",
            Self::Check => {
                "Find out whether the drive holds what it claims, by writing and reading \
                 samples across it. Erases the drive; takes seconds."
            }
            Self::CheckFull => {
                "Write and read back every byte of the drive. Erases it; takes as long as \
                 filling the drive twice."
            }
        }
    }
}

/// A drive in a pick list: shown with its size, compared by its device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveChoice {
    pub device: String,
    pub label: String,
}

impl DriveChoice {
    pub fn of(drive: &DriveInfo) -> Self {
        Self {
            device: drive.device_path.clone(),
            label: format!(
                "{}  —  {}  —  {}",
                drive.name,
                flashkraft_core::fmt_bytes(drive.size_bytes()),
                drive.device_path
            ),
        }
    }
}

impl std::fmt::Display for DriveChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// State of the open "Drive tools" panel.
#[derive(Debug, Clone)]
pub struct ToolsUi {
    /// Device path of the drive to work on.
    pub drive: Option<String>,
    pub kind: ToolKind,
    /// Device path of a clone's target.
    pub target: Option<String>,
    /// The image file of a backup.
    pub dest: String,
    /// The label of a format.
    pub label: String,
    /// The request under review: spelled out, waiting for the go-ahead.
    pub review: Option<ToolRequest>,
    /// Why the form (or the reviewed request) cannot run.
    pub refusal: Option<String>,
    /// The running or finished tool.
    pub run: Option<ToolState>,
    /// What is running — the subscription's identity.
    pub running: Option<ToolRequest>,
    pub cancel: Arc<AtomicBool>,
    pub run_id: u64,
}

impl Default for ToolsUi {
    fn default() -> Self {
        Self {
            drive: None,
            kind: ToolKind::Backup,
            target: None,
            dest: String::new(),
            label: "FLASHKRAFT".to_string(),
            review: None,
            refusal: None,
            run: None,
            running: None,
            cancel: Arc::new(AtomicBool::new(false)),
            run_id: 0,
        }
    }
}

impl ToolsUi {
    /// `true` while a tool is at work (the panel must stay).
    pub fn is_busy(&self) -> bool {
        self.run.as_ref().is_some_and(ToolState::is_running)
    }

    /// The request the form describes, or what is still missing.
    pub fn request(&self) -> Result<ToolRequest, String> {
        let device = self.drive.clone().ok_or("Choose a drive")?;
        Ok(match self.kind {
            ToolKind::Backup => {
                let dest = PathBuf::from(self.dest.trim());
                if dest.as_os_str().is_empty() {
                    return Err("Give the image file a name".to_string());
                }
                // Reviewing the request is reviewing the overwrite: the
                // panel says that the file exists.
                let overwrite = dest.exists();
                ToolRequest::Backup {
                    device,
                    dest,
                    overwrite,
                }
            }
            ToolKind::Clone => ToolRequest::Clone {
                source: device,
                target: self
                    .target
                    .clone()
                    .ok_or("Choose the drive to clone onto")?,
            },
            ToolKind::Format => ToolRequest::Format {
                device,
                label: self.label.clone(),
            },
            ToolKind::Check | ToolKind::CheckFull => ToolRequest::Check {
                device,
                full: self.kind == ToolKind::CheckFull,
            },
        })
    }

    /// Build the request and check it against `drives`; on success it is
    /// put up for review.
    pub fn review(&mut self, drives: &[DriveInfo]) {
        self.review = None;
        self.refusal = match self
            .request()
            .and_then(|request| drive_tools::authorize(&request, drives).map(|()| request))
        {
            Ok(request) => {
                self.review = Some(request);
                None
            }
            Err(reason) => Some(reason),
        };
    }

    /// Start the reviewed request — after checking it once more against the
    /// drives as they are now.
    pub fn start(&mut self, drives: &[DriveInfo]) {
        let Some(request) = self.review.take() else {
            return;
        };
        if let Err(reason) = drive_tools::authorize(&request, drives) {
            self.refusal = Some(reason);
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.run_id += 1;
        self.run = Some(ToolState::new(&request));
        self.running = Some(request);
    }

    /// Take in an update of the running tool.
    pub fn apply(&mut self, update: &ToolUpdate) {
        if let Some(run) = self.run.as_mut() {
            run.apply(update);
            if !run.is_running() {
                self.running = None;
            }
        }
    }
}

/// The default image file for a backup of `drive`.
pub fn default_backup_path(drive: &DriveInfo, home: Option<PathBuf>) -> String {
    let device = std::path::Path::new(&drive.device_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "drive".to_string());
    home.unwrap_or_default()
        .join(format!("flashkraft-{device}.img.zst"))
        .display()
        .to_string()
}

// ── the running tool, as a subscription ──────────────────────────────────────

#[derive(Clone)]
struct ToolSubData {
    request: ToolRequest,
    cancel: Arc<AtomicBool>,
    run_id: u64,
}

impl Hash for ToolSubData {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // The request and the attempt; not the cancel token's address.
        format!("{:?}", self.request).hash(state);
        self.run_id.hash(state);
    }
}

/// Stream the [`ToolUpdate`]s of `request` while it runs.
pub fn tool_updates(
    request: ToolRequest,
    cancel: Arc<AtomicBool>,
    run_id: u64,
) -> Subscription<ToolUpdate> {
    Subscription::run_with(
        ToolSubData {
            request,
            cancel,
            run_id,
        },
        build_stream,
    )
}

/// Start the tool where this process is allowed to run it.
fn start_tool(data: &ToolSubData) -> mpsc::Receiver<ToolUpdate> {
    if flashkraft_core::flash_helper::can_escalate_in_process()
        || flashkraft_core::commands::demo::is_demo()
    {
        return drive_tools::spawn_tool(data.request.clone(), data.cancel.clone());
    }
    crate::privileged_helper::spawn_tool(&data.request, data.cancel.clone()).unwrap_or_else(
        |error| {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(ToolUpdate::Failed(error));
            rx
        },
    )
}

fn is_verdict(update: &ToolUpdate) -> bool {
    matches!(update, ToolUpdate::Done(_) | ToolUpdate::Failed(_))
}

fn build_stream(
    data: &ToolSubData,
) -> impl futures::Stream<Item = ToolUpdate> + Send + 'static + use<> {
    let data = data.clone();
    stream::channel(64, async move |mut output| {
        use futures::SinkExt as _;

        let updates = start_tool(&data);
        let (mut tx, mut rx) = futures_mpsc::channel::<ToolUpdate>(64);
        let bridge = std::thread::Builder::new()
            .name("flashkraft-tool-bridge".into())
            .spawn(move || {
                for update in updates {
                    if futures::executor::block_on(tx.send(update)).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = bridge {
            let _ = output
                .send(ToolUpdate::Failed(format!(
                    "Cannot start the tool bridge thread: {error}"
                )))
                .await;
            return std::future::pending().await;
        }

        let mut finished = false;
        while let Some(update) = rx.next().await {
            finished = is_verdict(&update);
            let _ = output.send(update).await;
            if finished {
                break;
            }
        }
        if !finished {
            let _ = output
                .send(ToolUpdate::Failed(
                    "The tool ended unexpectedly".to_string(),
                ))
                .await;
        }
        std::future::pending().await
    })
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
