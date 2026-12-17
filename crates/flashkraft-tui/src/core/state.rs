//! TUI Application State
//!
//! Defines the complete state machine for the FlashKraft terminal UI.
//! All state mutations go through `handle_key` keeping the logic
//! centralised and easy to reason about.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::sync::mpsc;

use crate::domain::{DriveInfo, ImageInfo, constraints, validate_flash_target};
use tui_file_explorer::{FileExplorer, Theme};

use super::storage::TuiStorage;
use crate::ui::theme::all_app_themes;
use flashkraft_core::THEME_NAMES;

use super::message::{
    AppScreen, ClipOp, FileClipboard, FileOpMode, FlashEvent, InputMode, UsbEntry,
};

// ---------------------------------------------------------------------------
// Main application state
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct App {
    // ── Screen ───────────────────────────────────────────────────────────────
    /// Active screen.
    pub screen: AppScreen,

    // ── Image selection ───────────────────────────────────────────────────────
    /// Raw text the user typed in the image-path field.
    pub image_input: String,
    /// Cursor position inside `image_input`.
    pub image_cursor: usize,
    /// Current input mode.
    pub input_mode: InputMode,
    /// Resolved & validated image, set after the user confirms.
    pub selected_image: Option<ImageInfo>,

    // ── Drive selection ───────────────────────────────────────────────────────
    /// All drives detected on the system.
    pub available_drives: Vec<DriveInfo>,
    /// Index of the currently highlighted drive in the list.
    pub drive_cursor: usize,
    /// The drive the user confirmed for flashing.
    pub selected_drive: Option<DriveInfo>,
    /// Device paths marked with `m` for a multi-device flash (empty = single flash).
    pub marked_drives: Vec<String>,
    /// Live per-device state while a multi-device flash runs.
    pub batch: Option<flashkraft_core::MultiState>,
    /// Channel receiving [`flashkraft_core::MultiUpdate`]s from the batch flash.
    pub batch_rx: Option<mpsc::UnboundedReceiver<flashkraft_core::MultiUpdate>>,
    /// True while the background drive-detection task is running.
    pub drives_loading: bool,
    /// Channel receiving the result of the async drive-detection task.
    pub drives_rx: Option<mpsc::UnboundedReceiver<Vec<DriveInfo>>>,
    /// Channel receiving bare hotplug triggers from the watch task. Each
    /// received value means "a disk connected or disconnected — re-enumerate
    /// drives". It lives as long as the application: [`App::reset`] keeps it.
    pub hotplug_rx: Option<mpsc::UnboundedReceiver<()>>,

    // ── Flash operation ───────────────────────────────────────────────────────
    /// Overall progress 0.0–1.0 (writing is the first half, verifying the
    /// second — [`flashkraft_core::flash_helper::overall_progress`]).
    pub flash_progress: f32,
    /// Fraction of the image written so far, 0.0–1.0.
    pub flash_write: f32,
    /// The user asked to stop and the pipeline has not confirmed yet. The
    /// Flashing screen stays until it does: "cancelled" is only shown once
    /// no drive is being written any more.
    pub cancelling: bool,
    /// The "Drive tools" screen.
    pub tools: super::tools::ToolsState,
    /// A download in progress (the image was given as a URL).
    pub download: Option<DownloadState>,
    /// Updates of the running download.
    pub download_rx: Option<std::sync::mpsc::Receiver<flashkraft_core::download::DownloadUpdate>>,
    /// Set to stop the running download.
    pub download_cancel: Arc<AtomicBool>,
    /// A caution about the selected image, shown on the confirmation screen
    /// (e.g. an ISO that will not boot from USB).
    pub image_warning: Option<String>,
    /// Bytes written so far.
    pub flash_bytes: u64,
    /// Current write speed in MB/s.
    pub flash_speed: f32,
    /// Human-readable stage label (e.g. "Writing…").
    pub flash_stage: String,
    /// Recent log lines from the flash helper.
    pub flash_log: Vec<String>,
    /// Whether the Log panel currently has keyboard focus (toggled with Tab
    /// while on the Flashing screen). When focused, Up/Down/PageUp/PageDown/
    /// Home/End scroll the log instead of being ignored.
    pub log_focused: bool,
    /// Manual scroll offset from the bottom of the log, in lines. `0` means
    /// "pinned to the latest line" (auto-follow); scrolling up increases
    /// this and suspends auto-follow until the user scrolls back to `0`.
    pub log_scroll: usize,
    /// Height (in lines) of the log viewport as last rendered — used to
    /// clamp scrolling and compute page-up/page-down jumps.
    pub log_view_height: usize,
    /// Shared cancellation token.
    pub cancel_token: Arc<AtomicBool>,
    /// Channel receiving [`FlashEvent`]s from the background flash task.
    pub flash_rx: Option<mpsc::UnboundedReceiver<FlashEvent>>,

    // ── Verification ──────────────────────────────────────────────────────────
    /// Fraction of the device read back for verification, 0.0–1.0
    /// (None = not yet started).
    pub verify_progress: Option<f32>,
    /// Current verification read speed in MB/s.
    pub verify_speed: f32,

    // ── Completion ────────────────────────────────────────────────────────────
    /// File/directory entries found on the USB drive after flashing.
    pub usb_contents: Vec<UsbEntry>,
    /// Scroll offset for the USB contents list.
    pub contents_scroll: usize,

    // ── File explorer ─────────────────────────────────────────────────────────
    /// File-browser state used on the `BrowseImage` screen.
    pub file_explorer: FileExplorer,
    /// All available themes, as `(name, Theme)` pairs.
    pub explorer_themes: Vec<(String, Theme)>,
    /// All available app-level palettes, parallel to `explorer_themes`.
    pub app_themes: Vec<(String, tui_nuances::Theme)>,
    /// Index into `explorer_themes` / `app_themes` for the currently active theme.
    pub explorer_theme_idx: usize,
    /// Whether the global theme-picker side panel is visible (shown on every screen).
    pub show_app_theme_panel: bool,
    /// Whether the browse-screen options panel (sort, hidden files) is open.
    pub show_browse_options: bool,
    /// Whether the browse-screen editor-picker panel is open.
    pub show_browse_editor: bool,
    /// Cursor position inside the global theme panel (for keyboard navigation).
    pub app_theme_panel_cursor: usize,
    /// The `explorer_theme_idx` that was active when the panel was opened —
    /// restored on Esc so the live preview is rolled back if cancelled.
    pub theme_panel_prev_idx: usize,
    /// Preference store — persists the theme, last directory and history.
    pub storage: TuiStorage,
    /// Recent flashes of all three front-ends, newest first (read once at
    /// start and after each flash; shown on the first screen).
    pub history: Vec<flashkraft_core::FlashHistoryEntry>,
    /// Clipboard entry for copy/cut operations inside the file explorer.
    pub file_clipboard: Option<FileClipboard>,
    /// Pending confirmation mode for destructive file operations.
    pub file_op_mode: FileOpMode,
    /// Status message shown in the file-explorer overlay (e.g. "Yanked: foo.iso").
    pub file_op_status: String,

    // ── Error ─────────────────────────────────────────────────────────────────
    /// Error message shown on the error screen.
    pub error_message: String,

    // ── Misc ──────────────────────────────────────────────────────────────────
    /// Ticked upward on every terminal frame; used for animations.
    pub tick_count: u64,
    /// Set to true by the event loop when the user requests quit.
    pub should_quit: bool,

    // ── Update checker ───────────────────────────────────────────────────────
    /// Receives the result of a background crates.io check, spawned once at
    /// startup by `run_app` when a check is due. Drained by `poll_update_check`.
    pub update_check_rx: Option<mpsc::UnboundedReceiver<Option<String>>>,
    /// Set once a background crates.io check finds a newer release than the
    /// one currently running. `None` when no update is known/pending, or
    /// after the auto-hide timer elapsed.
    pub update_banner: Option<UpdateBanner>,
}

pub use flashkraft_core::download::DownloadState;

/// State backing the auto-hiding "a new version is available" banner.
#[derive(Debug)]
pub struct UpdateBanner {
    /// Version string reported by crates.io (e.g. `"1.6.0"`).
    pub latest_version: String,
    /// When the banner was first shown — used to auto-hide it after
    /// [`UPDATE_BANNER_DURATION`].
    pub shown_at: std::time::Instant,
}

/// How long the "update available" banner stays visible before it
/// auto-dismisses itself (the user can also dismiss it immediately).
pub const UPDATE_BANNER_DURATION: std::time::Duration = std::time::Duration::from_secs(15);

/// Generate a pair of cursor-navigation methods that clamp at list bounds.
macro_rules! cursor_nav {
    (up: $fn_up:ident, down: $fn_down:ident, cursor: $cursor:ident, list: $list:ident) => {
        impl App {
            pub fn $fn_up(&mut self) {
                if self.$cursor > 0 {
                    self.$cursor -= 1;
                }
            }

            pub fn $fn_down(&mut self) {
                if !self.$list.is_empty() && self.$cursor < self.$list.len().saturating_sub(1) {
                    self.$cursor += 1;
                }
            }
        }
    };
}

cursor_nav!(up: drive_up,        down: drive_down,        cursor: drive_cursor,           list: available_drives);
cursor_nav!(up: contents_up,      down: contents_down,      cursor: contents_scroll,        list: usb_contents);

impl App {
    // -----------------------------------------------------------------------
    // Construction
    // -----------------------------------------------------------------------

    pub fn new() -> Self {
        // Open persistent storage once and resolve the saved theme index.
        let storage = TuiStorage::open();

        // Start the file explorer in the last directory an image was picked
        // from (if any was persisted), falling back to the user's home
        // directory or the current working directory, pre-filtered for
        // image files.
        let start_dir = storage
            .last_image_dir()
            .filter(|d| d.is_dir())
            .or_else(dirs::home_dir)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));

        let explorer_theme_idx = storage
            .load_theme()
            .and_then(|name| THEME_NAMES.iter().position(|n| *n == name))
            .unwrap_or(0);

        Self {
            screen: AppScreen::SelectImage,
            image_input: String::new(),
            image_cursor: 0,
            input_mode: InputMode::Editing, // start in edit mode for convenience
            selected_image: None,
            available_drives: Vec::new(),
            drive_cursor: 0,
            selected_drive: None,
            marked_drives: Vec::new(),
            batch: None,
            batch_rx: None,
            drives_loading: false,
            drives_rx: None,
            hotplug_rx: None,
            flash_progress: 0.0,
            flash_write: 0.0,
            cancelling: false,
            tools: super::tools::ToolsState::default(),
            download: None,
            download_rx: None,
            download_cancel: Arc::new(AtomicBool::new(false)),
            image_warning: None,
            flash_bytes: 0,
            flash_speed: 0.0,
            flash_stage: "Initialising\u{2026}".to_string(),
            flash_log: Vec::new(),
            log_focused: false,
            log_scroll: 0,
            log_view_height: 0,
            cancel_token: Arc::new(AtomicBool::new(false)),
            flash_rx: None,
            verify_progress: None,
            verify_speed: 0.0,
            usb_contents: Vec::new(),
            contents_scroll: 0,
            file_explorer: FileExplorer::new(
                start_dir,
                flashkraft_core::IMAGE_EXTENSIONS
                    .iter()
                    .map(|e| e.to_string())
                    .collect(),
            ),
            explorer_themes: (0..flashkraft_core::THEME_COUNT)
                .map(|i| {
                    (
                        flashkraft_core::THEME_NAMES[i].to_string(),
                        Theme::from(&crate::ui::theme::nuances_theme(i)),
                    )
                })
                .collect(),
            app_themes: all_app_themes(),
            explorer_theme_idx,
            show_app_theme_panel: false,
            show_browse_options: false,
            show_browse_editor: false,
            app_theme_panel_cursor: 0,
            theme_panel_prev_idx: 0,
            history: Self::load_history(&storage),
            storage,
            file_clipboard: None,
            file_op_mode: FileOpMode::Normal,
            file_op_status: String::new(),
            error_message: String::new(),
            tick_count: 0,
            should_quit: false,
            update_check_rx: None,
            update_banner: None,
        }
    }

    /// The merged history of the TUI, GUI and web dashboard. Unit tests see
    /// only what their own (in-memory) store holds — never the developer's.
    fn load_history(storage: &TuiStorage) -> Vec<flashkraft_core::FlashHistoryEntry> {
        if cfg!(test) {
            storage.flash_history().to_vec()
        } else {
            flashkraft_core::settings::load_history()
        }
    }

    /// `true` when enough time has passed since the last crates.io check to
    /// perform another one (or none was ever recorded). Reads directly from
    /// persisted settings so the check survives restarts.
    pub fn should_check_for_update(&self) -> bool {
        flashkraft_core::should_check(
            self.storage.last_update_check_unix(),
            flashkraft_core::now_unix(),
        )
    }

    // -----------------------------------------------------------------------
    // Channel polling — called on every tick from the main event loop
    // -----------------------------------------------------------------------

    /// Kick off an asynchronous drive-detection task.
    ///
    /// Sets the loading flag, clears the current drive list, creates a
    /// channel, and spawns a Tokio task that calls
    /// [`crate::core::commands::load_drives`].  The result is later consumed
    /// by [`Self::poll_drives`].
    ///
    /// This is called from the hotplug handler, from key-event refresh
    /// (`r` / `F5`), and after confirming an image path.
    pub fn start_drive_detection(&mut self) {
        // The current list stays on screen (and keeps the marks' identity
        // check possible) until the new one arrives.
        self.drives_loading = true;

        let (tx, rx) = mpsc::unbounded_channel::<Vec<crate::domain::DriveInfo>>();
        self.drives_rx = Some(rx);

        tokio::spawn(async move {
            let drives = crate::core::commands::load_drives().await;
            let _ = tx.send(drives);
        });
    }

    /// Drain the USB hotplug channel and trigger drive re-detection on any event.
    ///
    /// Called on every tick from the main event loop.  A received `()` means
    /// a USB device was connected or disconnected; we respond by kicking off
    /// a fresh drive enumeration — identical to the user pressing `r`/`F5`.
    ///
    /// The hotplug task is started once in `run_app` and runs for the lifetime
    /// of the application.  We keep the receiver here so poll is cheap
    /// (non-blocking `try_recv`) and the watcher is never re-created.
    pub fn poll_hotplug(&mut self) {
        let mut rx = match self.hotplug_rx.take() {
            Some(r) => r,
            None => return,
        };

        // Drain all pending events (there may be bursts when a hub is
        // plugged in with multiple devices attached).  A single drive
        // re-detection is enough regardless of burst size.
        let mut triggered = false;
        while rx.try_recv().is_ok() {
            triggered = true;
        }

        // Put the receiver back before potentially starting detection,
        // so that future ticks can continue to receive events.
        self.hotplug_rx = Some(rx);

        if triggered && !self.drives_loading {
            // Only re-detect when we are not already mid-detection and not
            // actively flashing (disturbing the drive list during a flash
            // would be confusing and is unnecessary).
            let flashing = matches!(self.screen, AppScreen::Flashing);
            if !flashing {
                self.start_drive_detection();
            }
        }
    }

    /// Drain the drive-detection channel (if active) and apply results.
    pub fn poll_drives(&mut self) {
        // Take ownership temporarily so we can mutate `self` freely.
        let mut rx = match self.drives_rx.take() {
            Some(r) => r,
            None => return,
        };

        match rx.try_recv() {
            Ok(mut drives) => {
                constraints::mark_invalid_drives(&mut drives, self.selected_image.as_ref());
                self.selected_drive = self.selected_drive.as_ref().and_then(|selected| {
                    drives
                        .iter()
                        .find(|drive| selected.has_same_physical_identity(drive))
                        .filter(|drive| {
                            constraints::is_drive_valid(drive, self.selected_image.as_ref())
                        })
                        .cloned()
                });
                // Marks follow the same rule as the selection: a path that now
                // belongs to another physical device is not flashed. A running
                // batch keeps its targets (a refresh must not change them).
                if self.batch.is_none() {
                    let image = self.selected_image.as_ref();
                    let previous = &self.available_drives;
                    self.marked_drives.retain(|path| {
                        let before = previous.iter().find(|d| &d.device_path == path);
                        let after = drives.iter().find(|d| &d.device_path == path);
                        matches!((before, after), (Some(b), Some(a))
                            if b.has_same_physical_identity(a)
                                && constraints::is_drive_valid(a, image))
                    });
                }
                self.drive_cursor = self.drive_cursor.min(drives.len().saturating_sub(1));
                self.available_drives = drives;
                self.drives_loading = false;
                // Don't put the receiver back — detection is one-shot.
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                self.drives_rx = Some(rx);
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.drives_loading = false;
            }
        }
    }

    /// Drain the update-check channel (if active) and apply results.
    ///
    /// One-shot, like `poll_drives`: the sender is dropped after a single
    /// message, so once we've received it (or the channel disconnected) the
    /// receiver is not put back.
    pub fn poll_update_check(&mut self) {
        let mut rx = match self.update_check_rx.take() {
            Some(r) => r,
            None => return,
        };

        match rx.try_recv() {
            Ok(maybe_version) => {
                self.storage.record_update_check();
                if let Some(latest_version) = maybe_version {
                    self.update_banner = Some(UpdateBanner {
                        latest_version,
                        shown_at: std::time::Instant::now(),
                    });
                }
                // Don't put the receiver back — the check is one-shot.
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                self.update_check_rx = Some(rx);
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {}
        }
    }

    /// Auto-hide the "update available" banner once it has been visible
    /// longer than [`UPDATE_BANNER_DURATION`]. Called every tick alongside
    /// the other `poll_*` methods.
    pub fn poll_update_banner_expiry(&mut self) {
        if let Some(banner) = &self.update_banner
            && banner.shown_at.elapsed() >= UPDATE_BANNER_DURATION
        {
            self.update_banner = None;
        }
    }

    /// Drain the flash-progress channel (if active) and apply results.
    pub fn poll_flash(&mut self) {
        let mut rx = match self.flash_rx.take() {
            Some(r) => r,
            None => return,
        };

        loop {
            match rx.try_recv() {
                Ok(event) => {
                    // A verdict ends the flash; whatever might follow it
                    // belongs to nothing and is dropped with the channel.
                    let verdict = flashkraft_core::flash_worker::is_terminal(&event);
                    self.apply_flash_event(event);
                    if verdict {
                        break;
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => {
                    self.flash_rx = Some(rx);
                    break;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    // The worker always ends with a verdict. A channel that
                    // closes without one must not leave the screen waiting.
                    if self.screen == AppScreen::Flashing {
                        let msg = if self.cancelling {
                            flashkraft_core::flash_worker::CANCELLED_MSG
                        } else {
                            flashkraft_core::flash_worker::TERMINATED_MSG
                        };
                        self.apply_flash_event(FlashEvent::Failed(msg.to_string()));
                    }
                    break;
                }
            }
        }
    }

    /// The overall bar from its write and verify parts; never moves back.
    fn refresh_flash_progress(&mut self) {
        let overall = flashkraft_core::flash_helper::overall_progress(
            self.flash_write,
            self.verify_progress.unwrap_or(0.0),
        );
        self.flash_progress = self.flash_progress.max(overall);
    }

    fn apply_flash_event(&mut self, event: FlashEvent) {
        use flashkraft_core::FlashStage;
        match event {
            FlashEvent::Progress {
                progress,
                bytes_written,
                speed_mb_s,
            } => {
                self.flash_write = self.flash_write.max(progress.clamp(0.0, 1.0));
                self.flash_bytes = bytes_written;
                self.flash_speed = speed_mb_s;
                self.refresh_flash_progress();
            }
            FlashEvent::VerifyProgress {
                overall,
                bytes_read: _,
                total_bytes: _,
                speed_mb_s,
            } => {
                let fraction = overall.clamp(0.0, 1.0);
                self.verify_progress = Some(self.verify_progress.unwrap_or(0.0).max(fraction));
                self.verify_speed = speed_mb_s;
                // Verification only starts once everything is written.
                self.flash_write = 1.0;
                self.refresh_flash_progress();
            }
            FlashEvent::Stage(stage) => {
                // Everything after the write means the write is complete.
                if matches!(
                    stage,
                    FlashStage::Syncing | FlashStage::Rereading | FlashStage::Verifying
                ) {
                    self.flash_write = 1.0;
                    self.refresh_flash_progress();
                }
                let label = stage.to_string();
                // A stage change must not hide "Stopping…" after a cancel.
                if !self.cancelling {
                    self.flash_stage = label.clone();
                }
                self.push_log(label);
            }
            FlashEvent::Message(line) => self.push_log(line),
            FlashEvent::Completed => {
                self.cancelling = false;
                self.flash_progress = 1.0;
                self.flash_stage = "Complete!".to_string();
                self.push_log("Flash operation completed successfully.".to_string());
                self.scan_usb_contents();

                if let (Some(image), Some(drive)) =
                    (self.selected_image.as_ref(), self.selected_drive.as_ref())
                {
                    let entry = flashkraft_core::FlashHistoryEntry::new(
                        image.path.display().to_string(),
                        format!("{} ({:.1} GB)", drive.name, drive.size_gb),
                        image.size_mb,
                    );
                    self.storage.record_flash(entry);
                }

                self.screen = AppScreen::Complete;
            }
            FlashEvent::Failed(err) => {
                self.cancelling = false;
                self.error_message = err;
                self.screen = AppScreen::Error;
            }
        }
    }

    fn push_log(&mut self, msg: String) {
        const MAX_LOG: usize = 200;
        self.flash_log.push(msg);
        if self.flash_log.len() > MAX_LOG {
            self.flash_log.drain(0..self.flash_log.len() - MAX_LOG);
        }
    }

    // -----------------------------------------------------------------------
    // Image input helpers
    // -----------------------------------------------------------------------

    /// Insert a character at the current cursor position.
    pub fn image_insert(&mut self, c: char) {
        // Guard against inserting non-UTF-8-safe chars (shouldn't happen via
        // crossterm, but be safe).
        let byte_pos = self
            .image_input
            .char_indices()
            .nth(self.image_cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.image_input.len());
        self.image_input.insert(byte_pos, c);
        self.image_cursor += 1;
    }

    /// Delete the character before the cursor (backspace).
    pub fn image_backspace(&mut self) {
        if self.image_cursor == 0 {
            return;
        }
        let byte_pos = self
            .image_input
            .char_indices()
            .nth(self.image_cursor - 1)
            .map(|(i, _)| i)
            .unwrap_or(self.image_input.len());
        self.image_input.remove(byte_pos);
        self.image_cursor -= 1;
    }

    /// Move the cursor one character to the left.
    pub fn image_cursor_left(&mut self) {
        if self.image_cursor > 0 {
            self.image_cursor -= 1;
        }
    }

    /// Move the cursor one character to the right.
    pub fn image_cursor_right(&mut self) {
        let len = self.image_input.chars().count();
        if self.image_cursor < len {
            self.image_cursor += 1;
        }
    }

    // -----------------------------------------------------------------------
    // State transitions
    // -----------------------------------------------------------------------

    /// Validate the image path and advance to the drive-selection screen.
    ///
    /// Returns `Err` with a human-readable message if the path is invalid.
    pub fn confirm_image(&mut self) -> Result<(), String> {
        // A URL is downloaded first; `poll_download` comes back here with
        // the path of the finished file.
        if flashkraft_core::download::is_url(&self.image_input) {
            return self.start_download();
        }
        let path = PathBuf::from(self.image_input.trim());
        if !path.exists() {
            return Err(format!("File not found: {}", path.display()));
        }
        if !path.is_file() {
            return Err(format!("Not a file: {}", path.display()));
        }

        let info = ImageInfo::from_path(path.clone());
        if info.size_mb == 0.0 {
            return Err("Image file appears to be empty.".to_string());
        }

        // A container that cannot be unpacked would never boot.
        let format = info.format();
        if let Some(error) = format.error() {
            return Err(error);
        }
        self.image_warning = format.warning().map(str::to_string);

        if let Some(dir) = path.parent().map(|p| p.to_path_buf()) {
            self.storage.save_last_image_dir(dir);
        }

        self.selected_image = Some(info);
        self.input_mode = InputMode::Normal;
        self.screen = AppScreen::SelectDrive;
        Ok(())
    }

    /// Confirm the highlighted drive and advance to the drive-info screen.
    pub fn confirm_drive(&mut self) -> Result<(), String> {
        // With marked drives the batch decides; show the first one's details.
        let drive = match self.batch_targets().into_iter().next() {
            Some(first) if !self.marked_drives.is_empty() => first,
            _ => self
                .available_drives
                .get(self.drive_cursor)
                .cloned()
                .ok_or_else(|| "No drive selected.".to_string())?,
        };

        validate_flash_target(&drive, self.selected_image.as_ref())?;

        self.selected_drive = Some(drive);
        self.screen = AppScreen::DriveInfo;
        Ok(())
    }

    /// Mark / unmark the highlighted drive for a multi-device flash.
    pub fn toggle_mark(&mut self) -> Result<(), String> {
        let drive = self
            .available_drives
            .get(self.drive_cursor)
            .ok_or_else(|| "No drive selected.".to_string())?
            .clone();
        if let Some(pos) = self
            .marked_drives
            .iter()
            .position(|d| *d == drive.device_path)
        {
            self.marked_drives.remove(pos);
            return Ok(());
        }
        validate_flash_target(&drive, self.selected_image.as_ref())?;
        self.marked_drives.push(drive.device_path);
        Ok(())
    }

    /// Drives the next flash will write: the marked ones (in list order), or
    /// just the selected drive when nothing is marked.
    pub fn batch_targets(&self) -> Vec<DriveInfo> {
        if self.marked_drives.is_empty() {
            return self.selected_drive.iter().cloned().collect();
        }
        self.available_drives
            .iter()
            .filter(|d| self.marked_drives.contains(&d.device_path))
            .cloned()
            .collect()
    }

    /// `true` when more than one drive will be flashed.
    pub fn is_batch(&self) -> bool {
        self.batch_targets().len() > 1
    }

    /// Start a multi-device flash of `image` to `targets`.
    fn begin_batch(&mut self, image: ImageInfo, targets: Vec<DriveInfo>) -> Result<(), String> {
        for d in &targets {
            validate_flash_target(d, Some(&image))?;
        }
        self.flash_progress = 0.0;
        self.flash_write = 0.0;
        self.cancelling = false;
        self.flash_stage = format!("Flashing {} drives…", targets.len());
        self.flash_log.clear();
        self.log_scroll = 0;
        self.cancel_token = Arc::new(AtomicBool::new(false));
        self.verify_progress = None;

        let names: Vec<String> = targets.iter().map(|d| d.name.clone()).collect();
        self.batch = Some(flashkraft_core::MultiState::new(&names));

        let devices: Vec<PathBuf> = targets
            .iter()
            .map(|d| PathBuf::from(&d.device_path))
            .collect();
        let std_rx = flashkraft_core::spawn_multi_flash(
            &image.path,
            &devices,
            flashkraft_core::multi_flash::DEFAULT_MAX_PARALLEL,
            self.cancel_token.clone(),
        );
        let (tx, rx) = mpsc::unbounded_channel();
        self.batch_rx = Some(rx);
        std::thread::spawn(move || {
            for update in std_rx {
                if tx.send(update).is_err() {
                    break;
                }
            }
        });
        self.screen = AppScreen::Flashing;
        Ok(())
    }

    /// Drain the batch channel and apply results; finish the flash when done.
    pub fn poll_batch(&mut self) {
        let Some(mut rx) = self.batch_rx.take() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(update) => {
                    if let Some(b) = self.batch.as_mut() {
                        b.apply(&update);
                    }
                    if let flashkraft_core::MultiUpdate::Finished(summary) = update {
                        self.finish_batch(summary);
                        return;
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => {
                    self.batch_rx = Some(rx);
                    return;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    // Closed without `Finished`: fail what has no verdict yet.
                    let unfinished: Vec<std::path::PathBuf> = self
                        .batch
                        .as_ref()
                        .map(|b| {
                            b.targets
                                .iter()
                                .filter(|t| !t.is_finished())
                                .map(|t| std::path::PathBuf::from(&t.device))
                                .collect()
                        })
                        .unwrap_or_default();
                    self.finish_batch(flashkraft_core::MultiSummary::all_failed(
                        &unfinished,
                        flashkraft_core::flash_worker::TERMINATED_MSG,
                    ));
                    return;
                }
            }
        }
    }

    /// The end of a multi-drive flash: no drive is being written any more.
    /// Every drive that was written is recorded, also when another failed.
    fn finish_batch(&mut self, summary: flashkraft_core::MultiSummary) {
        let cancelled = std::mem::take(&mut self.cancelling);
        if let Some(image) = self.selected_image.clone() {
            for ok in &summary.succeeded {
                let label = self
                    .available_drives
                    .iter()
                    .find(|d| &d.device_path == ok)
                    .map(|d| format!("{} ({:.1} GB)", d.name, d.size_gb))
                    .unwrap_or_else(|| ok.clone());
                self.storage
                    .record_flash(flashkraft_core::FlashHistoryEntry::new(
                        image.path.display().to_string(),
                        label,
                        image.size_mb,
                    ));
            }
        }
        if summary.all_ok() {
            self.flash_progress = 1.0;
            self.flash_stage = format!("Flashed {} drives", summary.succeeded.len());
            self.screen = AppScreen::Complete;
        } else {
            let failed: Vec<String> = summary
                .failed
                .iter()
                .map(|(d, e)| format!("{d}: {e}"))
                .collect();
            self.error_message = format!(
                "{}{} of {} drives flashed. Failed — {}",
                if cancelled { "Cancelled. " } else { "" },
                summary.succeeded.len(),
                summary.total(),
                failed.join("; ")
            );
            self.screen = AppScreen::Error;
        }
    }

    // ── Download (image given as a URL) ──────────────────────────────────────

    /// Start downloading the URL in the image field.
    fn start_download(&mut self) -> Result<(), String> {
        let url = self.image_input.trim().to_string();
        let dir = flashkraft_core::download::downloads_dir().ok_or_else(|| {
            "No directory to download to (set FLASHKRAFT_DOWNLOAD_DIR)".to_string()
        })?;
        self.download_cancel = Arc::new(AtomicBool::new(false));
        self.download_rx = Some(flashkraft_core::download::spawn_download(
            &url,
            &dir,
            self.download_cancel.clone(),
        ));
        self.download = Some(DownloadState::new(&url));
        Ok(())
    }

    /// Ask the running download to stop. What was fetched is kept and the
    /// next attempt continues from there.
    pub fn cancel_download(&mut self) {
        self.download_cancel.store(true, Ordering::SeqCst);
    }

    /// Drain the download's updates; called every tick.
    pub fn poll_download(&mut self) {
        use flashkraft_core::download::{CANCELLED_MSG, DownloadUpdate};
        let Some(rx) = self.download_rx.take() else {
            return;
        };
        loop {
            let update = match rx.try_recv() {
                Ok(update) => update,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.download_rx = Some(rx);
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    DownloadUpdate::Failed("The download ended unexpectedly".to_string())
                }
            };
            match update {
                DownloadUpdate::Progress { .. } | DownloadUpdate::Message(_) => {
                    if let Some(state) = self.download.as_mut() {
                        state.apply(&update);
                    }
                }
                DownloadUpdate::Done(path) => {
                    self.download = None;
                    // The field now holds the local file: go on as if the
                    // user had typed its path.
                    self.image_input = path.display().to_string();
                    self.image_cursor = self.image_input.chars().count();
                    match self.confirm_image() {
                        Ok(()) => self.start_drive_detection(),
                        Err(message) => {
                            self.error_message = message;
                            self.screen = AppScreen::Error;
                        }
                    }
                    return;
                }
                DownloadUpdate::Failed(message) => {
                    self.download = None;
                    // A cancel is the user's own doing: back to the field.
                    if message != CANCELLED_MSG {
                        self.error_message = message;
                        self.screen = AppScreen::Error;
                    }
                    return;
                }
            }
        }
    }

    /// Advance from drive-info to the confirmation screen.
    pub fn advance_to_confirm(&mut self) {
        self.screen = AppScreen::ConfirmFlash;
    }

    /// Begin the flash operation.
    ///
    /// Returns `Err` if state is inconsistent (image / drive not set).
    pub fn begin_flash(&mut self) -> Result<(), String> {
        let image = self
            .selected_image
            .as_ref()
            .ok_or("No image selected.")?
            .clone();
        let drive = self
            .selected_drive
            .as_ref()
            .ok_or("No drive selected.")?
            .clone();

        // Validate again at the destructive transition; the image or removable
        // device may have changed since the confirmation screen was shown.
        validate_flash_target(&drive, Some(&image))?;

        let targets = self.batch_targets();
        if targets.len() > 1 {
            return self.begin_batch(image, targets);
        }
        self.batch = None;

        // Reset flash state.
        self.flash_progress = 0.0;
        self.flash_write = 0.0;
        self.cancelling = false;
        self.flash_bytes = 0;
        self.flash_speed = 0.0;
        self.flash_stage = flashkraft_core::FlashStage::Starting.to_string();
        self.flash_log.clear();
        self.log_scroll = 0;
        self.cancel_token = Arc::new(AtomicBool::new(false));
        self.verify_progress = None;
        self.verify_speed = 0.0;

        let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
        self.flash_rx = Some(rx);

        let cancel = self.cancel_token.clone();

        // Spawn the flash task onto the Tokio runtime that owns this thread.
        tokio::spawn(crate::core::flash_runner::run_flash(
            image.path,
            PathBuf::from(&drive.device_path),
            cancel,
            tx,
        ));

        self.screen = AppScreen::Flashing;
        Ok(())
    }

    /// Ask the running flash to stop.
    ///
    /// This only *requests* the stop. The Flashing screen stays, labelled
    /// "Stopping…", until the pipeline reports that it stopped — up to that
    /// moment a drive is still being written, and saying "cancelled" (or
    /// letting the user start another flash) would be a lie.
    pub fn cancel_flash(&mut self) {
        if self.cancelling {
            return;
        }
        self.cancel_token.store(true, Ordering::SeqCst);
        // Nothing is running (the channel is gone): there is no verdict to
        // wait for.
        if self.flash_rx.is_none() && self.batch_rx.is_none() {
            self.error_message = flashkraft_core::flash_worker::CANCELLED_MSG.to_string();
            self.screen = AppScreen::Error;
            return;
        }
        self.cancelling = true;
        self.flash_stage = "Stopping…".to_string();
        self.push_log("Stopping — waiting for the drive to be released…".to_string());
    }

    // ── Log panel focus + scrolling ───────────────────────────────────

    /// Toggle keyboard focus on the Flashing screen's Log panel.
    pub fn toggle_log_focus(&mut self) {
        self.log_focused = !self.log_focused;
    }

    /// Largest valid `log_scroll` value: enough to scroll the oldest line to
    /// the top of the viewport, and no further.
    fn max_log_scroll(&self) -> usize {
        self.flash_log.len().saturating_sub(self.log_view_height)
    }

    /// Scroll one line towards older entries (suspends auto-follow).
    pub fn log_scroll_up(&mut self) {
        self.log_scroll = (self.log_scroll + 1).min(self.max_log_scroll());
    }

    /// Scroll one line towards the newest entry. Reaching `0` resumes
    /// auto-follow (new lines will keep the view pinned to the bottom).
    pub fn log_scroll_down(&mut self) {
        self.log_scroll = self.log_scroll.saturating_sub(1);
    }

    /// Scroll a full page (viewport height) towards older entries.
    pub fn log_scroll_page_up(&mut self) {
        let page = self.log_view_height.max(1);
        self.log_scroll = (self.log_scroll + page).min(self.max_log_scroll());
    }

    /// Scroll a full page (viewport height) towards the newest entry.
    pub fn log_scroll_page_down(&mut self) {
        let page = self.log_view_height.max(1);
        self.log_scroll = self.log_scroll.saturating_sub(page);
    }

    /// Jump to the oldest available log line.
    pub fn log_scroll_home(&mut self) {
        self.log_scroll = self.max_log_scroll();
    }

    /// Jump back to the newest log line and resume auto-follow.
    pub fn log_scroll_end(&mut self) {
        self.log_scroll = 0;
    }

    /// Full reset — go back to the first screen.
    ///
    /// What belongs to the running application rather than to one flash is
    /// kept: the hotplug watcher's channel (it is created once, at start —
    /// dropping it here would silently end hotplug detection), a pending
    /// update check and its banner.
    pub fn reset(&mut self) {
        // A download nobody waits for any more must not keep running.
        self.download_cancel.store(true, Ordering::SeqCst);
        let hotplug_rx = self.hotplug_rx.take();
        let update_check_rx = self.update_check_rx.take();
        let update_banner = self.update_banner.take();
        *self = Self::new();
        self.hotplug_rx = hotplug_rx;
        self.update_check_rx = update_check_rx;
        self.update_banner = update_banner;
    }

    /// Go back one step (where meaningful).
    pub fn go_back(&mut self) {
        match self.screen {
            AppScreen::BrowseImage => {
                self.screen = AppScreen::SelectImage;
                self.input_mode = InputMode::Editing;
            }
            AppScreen::SelectDrive => {
                self.screen = AppScreen::SelectImage;
                self.input_mode = InputMode::Editing;
            }
            AppScreen::DriveInfo => {
                self.screen = AppScreen::SelectDrive;
            }
            AppScreen::ConfirmFlash => {
                self.screen = AppScreen::DriveInfo;
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // File explorer helpers
    // -----------------------------------------------------------------------

    /// Open the interactive file browser, navigating to the directory of the
    /// currently typed path (if valid) or falling back to the home directory.
    pub fn open_file_explorer(&mut self) {
        // Try to derive a sensible starting directory from the current input.
        let typed = PathBuf::from(self.image_input.trim());
        let start_dir = if typed.is_dir() {
            typed
        } else if let Some(parent) = typed.parent().filter(|p| p.is_dir()) {
            parent.to_path_buf()
        } else {
            dirs::home_dir()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("/"))
        };

        self.file_explorer.navigate_to(start_dir);
        self.screen = AppScreen::BrowseImage;
    }

    /// Accept a path chosen by the file explorer, populate the image-input
    /// field, and return to the `SelectImage` screen.
    pub fn apply_explorer_selection(&mut self, path: PathBuf) {
        self.image_input = path.to_string_lossy().to_string();
        self.image_cursor = self.image_input.chars().count();
        self.input_mode = InputMode::Editing;
        self.screen = AppScreen::SelectImage;
    }

    // -----------------------------------------------------------------------
    // File explorer — theme helpers
    // -----------------------------------------------------------------------

    /// The currently active file-explorer theme.
    ///
    /// Clamps the index to the explorer's smaller catalogue (27 entries vs
    /// the full 28-entry app palette), so themes beyond the explorer's range
    /// (e.g. Cyberpunk) fall back to the Default explorer theme.
    pub fn current_explorer_theme(&self) -> &Theme {
        let idx = self
            .explorer_theme_idx
            .min(self.explorer_themes.len().saturating_sub(1));
        &self.explorer_themes[idx].1
    }

    /// The currently active TUI application palette.
    pub fn palette(&self) -> &tui_nuances::Theme {
        &self.app_themes[self.explorer_theme_idx].1
    }

    /// The display name of the currently active theme.
    pub fn current_theme_name(&self) -> &str {
        &self.app_themes[self.explorer_theme_idx].0
    }

    /// Advance to the next theme (wraps around) and persist the choice.
    pub fn next_explorer_theme(&mut self) {
        self.explorer_theme_idx = (self.explorer_theme_idx + 1) % self.app_themes.len();
        self.persist_theme();
    }

    /// Go back to the previous theme (wraps around) and persist the choice.
    pub fn prev_explorer_theme(&mut self) {
        let n = self.app_themes.len();
        self.explorer_theme_idx = (self.explorer_theme_idx + n - 1) % n;
        self.persist_theme();
    }

    // -----------------------------------------------------------------------
    // Global theme panel
    // -----------------------------------------------------------------------

    /// Open the global theme panel, positioning the cursor at the active theme.
    pub fn open_app_theme_panel(&mut self) {
        self.theme_panel_prev_idx = self.explorer_theme_idx; // save for Esc rollback
        self.app_theme_panel_cursor = self.explorer_theme_idx;
        self.show_app_theme_panel = true;
    }

    /// Close the global theme panel, reverting the live preview to the original theme.
    pub fn close_app_theme_panel(&mut self) {
        self.explorer_theme_idx = self.theme_panel_prev_idx; // roll back live preview
        self.show_app_theme_panel = false;
    }

    /// Apply the theme currently under the panel cursor, persist it, and close the panel.
    pub fn theme_panel_confirm(&mut self) {
        // explorer_theme_idx is already set to app_theme_panel_cursor via live preview
        self.show_app_theme_panel = false;
        self.persist_theme();
    }

    /// Move the theme-panel cursor up and immediately preview the theme.
    pub fn theme_panel_up(&mut self) {
        if self.app_theme_panel_cursor > 0 {
            self.app_theme_panel_cursor -= 1;
            self.explorer_theme_idx = self.app_theme_panel_cursor;
        }
    }

    /// Move the theme-panel cursor down and immediately preview the theme.
    pub fn theme_panel_down(&mut self) {
        let last = self.app_themes.len().saturating_sub(1);
        if self.app_theme_panel_cursor < last {
            self.app_theme_panel_cursor += 1;
            self.explorer_theme_idx = self.app_theme_panel_cursor;
        }
    }

    /// Write the current theme name to the JSON settings file.
    fn persist_theme(&mut self) {
        let name = self.app_themes[self.explorer_theme_idx].0.clone();
        self.storage.save_theme(&name);
    }

    // -----------------------------------------------------------------------
    // File explorer — clipboard / file operations
    // -----------------------------------------------------------------------

    /// Yank (copy or cut) the currently highlighted entry.
    pub fn explorer_yank(&mut self, op: ClipOp) {
        if let Some(entry) = self.file_explorer.current_entry() {
            let label = match op {
                ClipOp::Copy => "Yanked",
                ClipOp::Cut => "Cut",
            };
            self.file_op_status = format!("{}: {}", label, entry.name);
            self.file_clipboard = Some(FileClipboard {
                path: entry.path.clone(),
                op,
            });
        }
    }

    /// Initiate a paste: if destination exists, request overwrite confirmation;
    /// otherwise perform the operation immediately.
    pub fn explorer_initiate_paste(&mut self) {
        let Some(clip) = self.file_clipboard.clone() else {
            self.file_op_status = "Clipboard is empty.".to_string();
            return;
        };
        let dst = self
            .file_explorer
            .current_dir
            .join(clip.path.file_name().unwrap_or_default());
        if dst.exists() {
            self.file_op_mode = FileOpMode::ConfirmOverwrite {
                src: clip.path,
                dst,
                op: clip.op,
            };
        } else {
            self.explorer_do_paste(&clip.path.clone(), &dst.clone(), clip.op);
        }
    }

    /// Perform the actual copy/move after confirmation.
    pub fn explorer_do_paste(&mut self, src: &std::path::Path, dst: &std::path::Path, op: ClipOp) {
        match explorer_fs_copy(src, dst) {
            Ok(()) => {
                if op == ClipOp::Cut {
                    if let Err(e) = explorer_fs_delete(src) {
                        self.file_op_status = format!("Cut: copy OK but delete failed: {e}");
                    } else {
                        self.file_clipboard = None;
                        self.file_op_status = format!(
                            "Moved to {}",
                            dst.file_name().unwrap_or_default().to_string_lossy()
                        );
                    }
                } else {
                    self.file_op_status = format!(
                        "Copied to {}",
                        dst.file_name().unwrap_or_default().to_string_lossy()
                    );
                }
            }
            Err(e) => self.file_op_status = format!("Paste failed: {e}"),
        }
        self.file_op_mode = FileOpMode::Normal;
        self.file_explorer.reload();
    }

    /// Enter delete-confirmation mode for the highlighted entry.
    pub fn explorer_initiate_delete(&mut self) {
        if let Some(entry) = self.file_explorer.current_entry() {
            self.file_op_mode = FileOpMode::ConfirmDelete(entry.path.clone());
        }
    }

    /// Perform the delete after the user confirmed with y.
    pub fn explorer_do_delete(&mut self, path: std::path::PathBuf) {
        match explorer_fs_delete(&path) {
            Ok(()) => {
                self.file_op_status = format!(
                    "Deleted: {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                )
            }
            Err(e) => self.file_op_status = format!("Delete failed: {e}"),
        }
        self.file_op_mode = FileOpMode::Normal;
        self.file_explorer.reload();
    }

    // -----------------------------------------------------------------------
    // USB content scanning (post-flash)
    // -----------------------------------------------------------------------

    /// Scan the USB device's first mount point for files and populate
    /// `self.usb_contents`.  Falls back gracefully if the device is not
    /// yet mounted or the scan fails.
    fn scan_usb_contents(&mut self) {
        self.usb_contents.clear();

        let device_path = match &self.selected_drive {
            Some(d) => d.device_path.clone(),
            None => return,
        };

        // Try to find a mount point for the device (or any of its partitions).
        let mount_point =
            flashkraft_core::mounts::mount_point_of(&flashkraft_core::mounts::read(), &device_path)
                .filter(|mp| mp != "/");

        if let Some(mp) = mount_point {
            let root = PathBuf::from(&mp);
            let mut entries = Vec::new();
            collect_entries(&root, 0, &mut entries, 3); // max 3 levels deep
            self.usb_contents = entries;
        } else {
            // Device not (yet) mounted — show a placeholder.
            self.usb_contents.push(UsbEntry {
                name: "(device not mounted — re-plug to browse)".to_string(),
                size_bytes: 0,
                is_dir: false,
                depth: 0,
            });
        }
    }

    // -----------------------------------------------------------------------
    // Convenience accessors
    // -----------------------------------------------------------------------

    /// Image size in bytes (0 if no image selected).
    pub fn image_size_bytes(&self) -> u64 {
        self.selected_image
            .as_ref()
            .map(|i| (i.size_mb * 1024.0 * 1024.0) as u64)
            .unwrap_or(0)
    }

    /// Drive capacity in bytes (0 if no drive selected).
    pub fn drive_size_bytes(&self) -> u64 {
        self.selected_drive
            .as_ref()
            .map(|d| (d.size_gb * 1024.0 * 1024.0 * 1024.0) as u64)
            .unwrap_or(0)
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// Recursively collect file/directory entries up to `max_depth` levels.
fn collect_entries(dir: &PathBuf, depth: usize, out: &mut Vec<UsbEntry>, max_depth: usize) {
    if depth > max_depth {
        return;
    }

    let read_result = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return,
    };

    // Collect and sort entries for a deterministic display order.
    let mut entries: Vec<_> = read_result.flatten().collect();
    entries.sort_by_cached_key(|e| {
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        // Directories first, then files, each sorted alphabetically.
        (!is_dir, e.file_name().to_string_lossy().to_lowercase())
    });

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        // Skip hidden files / special entries at the root level.
        if depth == 0 && name.starts_with('.') {
            continue;
        }

        let meta = path.metadata();
        let (is_dir, size) = meta
            .as_ref()
            .map(|m| (m.is_dir(), m.len()))
            .unwrap_or((false, 0));

        out.push(UsbEntry {
            name,
            size_bytes: size,
            is_dir,
            depth,
        });

        if is_dir && depth < max_depth {
            collect_entries(&path, depth + 1, out, max_depth);
        }
    }
}

// ---------------------------------------------------------------------------
// File-system helpers (used by file-op methods above)
// ---------------------------------------------------------------------------

fn explorer_fs_copy(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    use std::fs;
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)?.flatten() {
            explorer_fs_copy(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
    }
    Ok(())
}

fn explorer_fs_delete(path: &std::path::Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
