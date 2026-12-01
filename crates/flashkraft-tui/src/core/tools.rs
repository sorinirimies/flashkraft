//! The "Drive tools" screen: back a drive up, clone it, format it, check
//! its capacity.
//!
//! A small wizard — pick a drive, pick a tool, give what the tool needs,
//! confirm, watch it run — over `flashkraft_core::drive_tools`. The request
//! is checked with `authorize` against the current drive list before the
//! confirmation is shown, so what the user confirms is what may run.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use crossterm::event::{KeyCode, KeyEvent};
use flashkraft_core::drive_tools::{ToolRequest, ToolState, ToolUpdate, authorize, spawn_tool};

use super::message::AppScreen;
use super::state::App;
use crate::domain::DriveInfo;

/// The tools the screen offers, in menu order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAction {
    Backup,
    Clone,
    Format,
    Check,
    CheckFull,
}

impl ToolAction {
    pub const ALL: [Self; 5] = [
        Self::Backup,
        Self::Clone,
        Self::Format,
        Self::Check,
        Self::CheckFull,
    ];

    /// The menu line: what it does and whether it erases.
    pub fn label(self) -> &'static str {
        match self {
            Self::Backup => "Back up to an image file",
            Self::Clone => "Clone onto another drive",
            Self::Format => "Format as an ordinary FAT stick (erases)",
            Self::Check => "Check for fake capacity — quick (erases)",
            Self::CheckFull => "Check for fake capacity — every byte (erases)",
        }
    }
}

/// Where the wizard is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsStep {
    /// Choosing the drive to work on.
    Drive,
    /// Choosing what to do with it.
    Action,
    /// Choosing the drive a clone is written to.
    Target,
    /// Typing the image file (backup) or the label (format).
    Input,
    /// The request is spelled out; `y` runs it.
    Confirm,
    /// The tool is running, or has finished (`ToolState::verdict`).
    Running,
}

/// State of the "Drive tools" screen.
#[derive(Debug)]
pub struct ToolsState {
    pub step: ToolsStep,
    /// Cursor in the list of the current step.
    pub cursor: usize,
    pub drive: Option<DriveInfo>,
    pub action: Option<ToolAction>,
    /// The text being typed in the `Input` step.
    pub input: String,
    /// What will run, once it is complete and authorized.
    pub request: Option<ToolRequest>,
    /// Why the request may not run, shown instead of the confirmation.
    pub refusal: Option<String>,
    pub run: Option<ToolState>,
    pub rx: Option<Receiver<ToolUpdate>>,
    pub cancel: Arc<AtomicBool>,
}

impl Default for ToolsState {
    fn default() -> Self {
        Self {
            step: ToolsStep::Drive,
            cursor: 0,
            drive: None,
            action: None,
            input: String::new(),
            request: None,
            refusal: None,
            run: None,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl ToolsState {
    /// `true` while a tool is at work (the screen must not be left).
    pub fn is_busy(&self) -> bool {
        self.run.as_ref().is_some_and(ToolState::is_running)
    }
}

/// The default image file for a backup of `drive`: in the home directory,
/// named after the device, zstd-compressed.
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

impl App {
    /// Open the "Drive tools" screen (refreshing the drive list).
    pub fn open_tools(&mut self) {
        self.tools = ToolsState::default();
        self.screen = AppScreen::Tools;
        self.start_drive_detection();
    }

    /// Drives a clone of the chosen drive may be written to.
    pub fn clone_targets(&self) -> Vec<DriveInfo> {
        let source = self.tools.drive.as_ref().map(|d| d.device_path.as_str());
        self.available_drives
            .iter()
            .filter(|d| Some(d.device_path.as_str()) != source)
            .cloned()
            .collect()
    }

    /// Number of lines in the list of the current step.
    fn tools_list_len(&self) -> usize {
        match self.tools.step {
            ToolsStep::Drive => self.available_drives.len(),
            ToolsStep::Action => ToolAction::ALL.len(),
            ToolsStep::Target => self.clone_targets().len(),
            _ => 0,
        }
    }

    /// The request is complete: check it, then show the confirmation (or
    /// why it may not run).
    fn tools_review(&mut self, request: ToolRequest) {
        self.tools.refusal = authorize(&request, &self.available_drives).err();
        self.tools.request = Some(request);
        self.tools.step = ToolsStep::Confirm;
    }

    fn tools_choose(&mut self) {
        let cursor = self.tools.cursor;
        match self.tools.step {
            ToolsStep::Drive => {
                if let Some(drive) = self.available_drives.get(cursor).cloned() {
                    self.tools.drive = Some(drive);
                    self.tools.step = ToolsStep::Action;
                    self.tools.cursor = 0;
                }
            }
            ToolsStep::Action => {
                let (Some(action), Some(drive)) = (
                    ToolAction::ALL.get(cursor).copied(),
                    self.tools.drive.clone(),
                ) else {
                    return;
                };
                self.tools.action = Some(action);
                self.tools.cursor = 0;
                let device = drive.device_path.clone();
                match action {
                    ToolAction::Backup => {
                        self.tools.input = default_backup_path(&drive, dirs::home_dir());
                        self.tools.step = ToolsStep::Input;
                    }
                    ToolAction::Format => {
                        self.tools.input = "FLASHKRAFT".to_string();
                        self.tools.step = ToolsStep::Input;
                    }
                    ToolAction::Clone => self.tools.step = ToolsStep::Target,
                    ToolAction::Check | ToolAction::CheckFull => {
                        self.tools_review(ToolRequest::Check {
                            device,
                            full: action == ToolAction::CheckFull,
                        });
                    }
                }
            }
            ToolsStep::Target => {
                let (Some(target), Some(source)) = (
                    self.clone_targets().get(cursor).cloned(),
                    self.tools.drive.clone(),
                ) else {
                    return;
                };
                self.tools_review(ToolRequest::Clone {
                    source: source.device_path,
                    target: target.device_path,
                });
            }
            ToolsStep::Input => {
                let Some(device) = self.tools.drive.as_ref().map(|d| d.device_path.clone()) else {
                    return;
                };
                let text = self.tools.input.trim().to_string();
                let request = match self.tools.action {
                    Some(ToolAction::Backup) => {
                        let dest = PathBuf::from(&text);
                        // Confirming the request is confirming the overwrite:
                        // the confirmation says the file exists.
                        let overwrite = dest.exists();
                        ToolRequest::Backup {
                            device,
                            dest,
                            overwrite,
                        }
                    }
                    _ => ToolRequest::Format {
                        device,
                        label: text,
                    },
                };
                self.tools_review(request);
            }
            ToolsStep::Confirm | ToolsStep::Running => {}
        }
    }

    /// Start the confirmed request.
    fn tools_start(&mut self) {
        let Some(request) = self.tools.request.clone() else {
            return;
        };
        // Once more, at the moment of running: a drive may have been swapped
        // while the confirmation was on screen.
        if let Err(refusal) = authorize(&request, &self.available_drives) {
            self.tools.refusal = Some(refusal);
            return;
        }
        self.tools.cancel = Arc::new(AtomicBool::new(false));
        self.tools.run = Some(ToolState::new(&request));
        self.tools.rx = Some(spawn_tool(request, self.tools.cancel.clone()));
        self.tools.step = ToolsStep::Running;
    }

    /// One step back in the wizard; from its first step, back to the start.
    fn tools_back(&mut self) {
        self.tools.refusal = None;
        self.tools.cursor = 0;
        self.tools.step = match self.tools.step {
            ToolsStep::Drive => {
                self.screen = AppScreen::SelectImage;
                return;
            }
            ToolsStep::Action => ToolsStep::Drive,
            ToolsStep::Target | ToolsStep::Input => ToolsStep::Action,
            ToolsStep::Confirm => match self.tools.action {
                Some(ToolAction::Backup | ToolAction::Format) => ToolsStep::Input,
                Some(ToolAction::Clone) => ToolsStep::Target,
                _ => ToolsStep::Action,
            },
            ToolsStep::Running => {
                // Finished: start over with a fresh drive list.
                self.open_tools();
                return;
            }
        };
    }

    /// Handle a key on the "Drive tools" screen.
    pub fn tools_key(&mut self, key: KeyEvent) -> bool {
        // While a tool runs, the only thing to do is to stop it.
        if self.tools.is_busy() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('c')) {
                self.tools.cancel.store(true, Ordering::SeqCst);
                if let Some(run) = self.tools.run.as_mut() {
                    run.stage = "Stopping…".to_string();
                }
            }
            return true;
        }
        match (&self.tools.step, key.code) {
            (ToolsStep::Input, KeyCode::Char(c)) => self.tools.input.push(c),
            (ToolsStep::Input, KeyCode::Backspace) => {
                self.tools.input.pop();
            }
            (ToolsStep::Confirm, KeyCode::Char('y')) if self.tools.refusal.is_none() => {
                self.tools_start();
            }
            (ToolsStep::Confirm, KeyCode::Char('n')) => self.tools_back(),
            (ToolsStep::Running, KeyCode::Enter) => self.tools_back(),
            (_, KeyCode::Esc) => self.tools_back(),
            (ToolsStep::Drive, KeyCode::Char('r') | KeyCode::F(5)) => self.start_drive_detection(),
            (_, KeyCode::Up | KeyCode::Char('k')) => {
                self.tools.cursor = self.tools.cursor.saturating_sub(1);
            }
            (_, KeyCode::Down | KeyCode::Char('j')) => {
                let last = self.tools_list_len().saturating_sub(1);
                self.tools.cursor = (self.tools.cursor + 1).min(last);
            }
            (_, KeyCode::Enter) => self.tools_choose(),
            _ => return false,
        }
        true
    }

    /// Drain the running tool's updates; called every tick.
    pub fn poll_tools(&mut self) {
        let Some(rx) = self.tools.rx.take() else {
            return;
        };
        loop {
            let update = match rx.try_recv() {
                Ok(update) => update,
                Err(TryRecvError::Empty) => {
                    self.tools.rx = Some(rx);
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    ToolUpdate::Failed("The tool ended unexpectedly".to_string())
                }
            };
            let verdict = matches!(update, ToolUpdate::Done(_) | ToolUpdate::Failed(_));
            if let Some(run) = self.tools.run.as_mut() {
                // "Stopping…" stays until the tool has really stopped.
                let stopping = self.tools.cancel.load(Ordering::SeqCst);
                if !(stopping && matches!(update, ToolUpdate::Stage(_))) {
                    run.apply(&update);
                }
            }
            if verdict {
                // The drive changed: show it as it is now.
                self.start_drive_detection();
                return;
            }
        }
    }
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
