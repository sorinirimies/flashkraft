//! Application State Module
//!
//! NOTE: `hotplug_stream` is defined at the bottom of this file as a free
//! function so it can be passed as a `fn() -> impl Stream` pointer to
//! `Subscription::run`.
//!
//! ## Hotplug
//!
//! [`FlashKraft::subscription`] includes a persistent hotplug watch powered
//! by `watch_usb_events()` (a once-a-second look at the system's disks — no
//! elevated privileges required).
//! When any block device is connected or disconnected the subscription emits
//! [`Message::UsbHotplugDetected`], which `update.rs` handles by re-running
//! drive detection — identical to the user pressing Refresh, but automatic.
//!
//! This module contains the main application state (FlashKraft struct)
//! which represents the complete state of the application at any point in time.
//!
//! Following The Elm Architecture, this module also implements the core
//! application methods: update, view, and subscription.

use crate::core::storage::Storage;
use crate::core::{Message, update};
use crate::domain::{DriveInfo, ImageInfo};
use crate::ui;
use crate::ui::components::animated_progress::AnimatedProgress;
use flashkraft_core::commands::watch_usb_events;
use futures::StreamExt as _;
use iced::Color;
use iced::{Element, Subscription, Task, Theme, stream};
use std::sync::{Arc, atomic::AtomicBool};

/// The main application state
///
/// This struct represents the complete state of the FlashKraft application.
/// All state is managed immutably and changes only through the `update` function.
#[derive(Debug)]
pub struct FlashKraft {
    /// Currently selected image file
    pub selected_image: Option<ImageInfo>,

    /// Currently selected target drive
    pub selected_target: Option<DriveInfo>,

    /// List of available drives detected on the system
    pub available_drives: Vec<DriveInfo>,

    /// Current flash progress (0.0 to 1.0), None if not flashing
    pub flash_progress: Option<f32>,

    /// Bytes written during flash operation
    pub flash_bytes_written: u64,

    /// Current transfer speed in MB/s
    pub flash_speed_mb_s: f32,

    /// Current pipeline stage label (e.g. "Writing image to device…", "Verifying written data…")
    pub flash_stage: String,

    /// Fraction of the image written so far (0.0–1.0).
    pub write_fraction: f32,

    /// Fraction of the device read back for verification (0.0–1.0).
    /// `None` when verification has not started yet.
    pub verify_progress: Option<f32>,

    /// Current verification read speed in MB/s (0.0 when not verifying).
    pub verify_speed_mb_s: f32,

    /// The latest log line of the running flash (warnings included).
    pub flash_log_line: String,

    /// A caution about the selected image, shown before flashing
    /// (e.g. an ISO that will not boot from USB).
    pub image_warning: Option<String>,

    /// The "erase these drives?" dialog is open.
    pub confirm_open: bool,

    /// The user asked to stop; the pipeline has not confirmed yet. The flash
    /// stays active until it does — "cancelled" is only shown once no drive
    /// is being written any more.
    pub cancelling: bool,

    /// Error message if an error occurred
    pub error_message: Option<String>,

    /// Whether the device selection view is currently open
    pub device_selection_open: bool,

    /// Whether a flash operation is currently active (for subscription).
    /// Remains true through the entire pipeline including verification —
    /// only set to false when `FlashCompleted` arrives.
    pub flashing_active: bool,

    /// Set to true when `FlashCompleted(Ok(()))` arrives.
    /// Distinct from `flashing_active` so the view can show the complete
    /// screen without killing the subscription prematurely.
    pub flash_complete: bool,

    /// Drives marked for a multi-device flash (empty = single target flow).
    pub marked_targets: Vec<DriveInfo>,

    /// Live per-device state of a running multi-device flash.
    pub batch: Option<flashkraft_core::MultiState>,

    /// Cancellation token for flash operation
    pub flash_cancel_token: Arc<AtomicBool>,

    /// Monotonically increasing counter incremented on every new flash attempt.
    /// Included in the subscription ID hash so that flashing the same image to
    /// the same device a second time always creates a fresh subscription instead
    /// of reusing the completed (pending) one from the previous run.
    pub flash_run_id: u64,

    /// Currently selected theme
    pub theme: Theme,

    /// Storage for persistent preferences
    pub storage: Option<Storage>,

    /// Animated progress bar for flash operations
    pub animated_progress: AnimatedProgress,

    /// Separate green animated progress bar shown during verification.
    pub verify_animated_progress: AnimatedProgress,

    /// Animation time for progress line glow effects (0.0 to infinity)
    pub animation_time: f32,

    /// Set once a background crates.io check finds a newer release than the
    /// one currently running. `None` when no update is known/pending, or
    /// after the user dismissed the banner / its auto-hide timer elapsed.
    pub update_banner: Option<UpdateBanner>,

    /// UI scale factor (1.0 = 100%). Adjusted with the Settings panel or
    /// `Ctrl`/`Cmd` `+`/`-`/`0`; persisted across restarts.
    pub ui_scale: f32,

    /// Whether the About dialog is open (overlays everything else).
    pub show_about: bool,

    /// Whether the Settings panel is open (overlays everything else).
    pub show_settings: bool,

    /// The "Drive tools" panel; `Some` while it is open.
    pub tools: Option<crate::core::tools::ToolsUi>,

    /// The "image URL" field.
    pub url_input: String,

    /// A download in progress; `None` when there is none. While it is
    /// `Some`, the download subscription runs.
    pub download: Option<flashkraft_core::download::DownloadState>,

    /// What is being downloaded, and where to (the subscription's identity,
    /// kept apart from the editable field).
    pub download_url: String,
    pub download_dir: std::path::PathBuf,

    /// Set to stop the running download.
    pub download_cancel: Arc<AtomicBool>,

    /// Incremented per download attempt (a fresh stream for each).
    pub download_run_id: u64,

    /// Recent flashes of all three front-ends, newest first — read from disk
    /// each time the Settings panel opens.
    pub history: Vec<flashkraft_core::FlashHistoryEntry>,
}

/// State backing the dismissible "a new version is available" banner.
#[derive(Debug, Clone)]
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

impl FlashKraft {
    /// Create a new FlashKraft instance with default values
    pub fn new() -> Self {
        // Try to initialize storage and load saved theme. Unit tests get no
        // storage, so they never read or write the developer's own settings.
        let storage = if cfg!(test) {
            None
        } else {
            Storage::new().ok()
        };
        let theme = storage
            .as_ref()
            .and_then(|s| s.load_theme())
            .unwrap_or_else(|| {
                crate::core::storage::custom_theme_from_core(
                    "Default",
                    &flashkraft_core::theme_by_index(0),
                )
            });

        // Initialize animated progress with theme
        let mut animated_progress = AnimatedProgress::new();
        animated_progress.set_theme(theme.clone());

        // Verification bar is always green regardless of theme.
        let verify_animated_progress =
            AnimatedProgress::new_with_color(Color::from_rgb(0.18, 0.78, 0.45));

        let ui_scale = storage.as_ref().map(|s| s.ui_scale()).unwrap_or(1.0);

        let mut this = Self {
            selected_image: None,
            selected_target: None,
            available_drives: Vec::new(),
            flash_progress: None,
            flash_bytes_written: 0,
            flash_speed_mb_s: 0.0,
            flash_stage: String::new(),
            write_fraction: 0.0,
            verify_progress: None,
            verify_speed_mb_s: 0.0,
            flash_log_line: String::new(),
            image_warning: None,
            confirm_open: false,
            cancelling: false,
            error_message: None,
            device_selection_open: false,
            flashing_active: false,
            flash_complete: false,
            marked_targets: Vec::new(),
            batch: None,
            flash_cancel_token: Arc::new(AtomicBool::new(false)),
            flash_run_id: 0,
            theme,
            storage,
            animated_progress,
            verify_animated_progress,
            animation_time: 0.0,
            update_banner: None,
            ui_scale,
            show_about: false,
            show_settings: false,
            tools: None,
            url_input: String::new(),
            download: None,
            download_url: String::new(),
            download_dir: std::path::PathBuf::new(),
            download_cancel: Arc::new(AtomicBool::new(false)),
            download_run_id: 0,
            history: Vec::new(),
        };
        if flashkraft_core::commands::demo::is_demo() {
            this.apply_demo_scene(std::env::var("FLASHKRAFT_SCENE").ok().as_deref());
        }
        this
    }

    /// Put the window into a canned state for screenshots (demo mode only).
    ///
    /// `FLASHKRAFT_SCENE` = `ready` (image + one drive), `drives` (the drive
    /// picker with the image chosen), `batch` (picker with three marked
    /// drives), `confirm` (the "erase these drives?" dialog over three
    /// marked drives), `flashing` (three drives being flashed — simulated),
    /// `complete`, `url` (a URL typed in its field), `tools` (the drive
    /// tools form), `tools-review` (its confirmation of a format),
    /// `tools-running` (a capacity check at 40 %), `tools-done` (a finished
    /// one) or `settings` (the panel with the history of earlier flashes). Anything else leaves the start
    /// screen.
    pub fn apply_demo_scene(&mut self, scene: Option<&str>) {
        let Some(scene) = scene else { return };
        let image_path = std::env::var("FLASHKRAFT_DEMO_IMAGE")
            .unwrap_or_else(|_| "/tmp/fk/debian-12.iso".into());
        let image = ImageInfo::from_path(image_path.into());
        let mut drives = flashkraft_core::commands::demo::demo_drives();
        crate::domain::mark_invalid_drives(&mut drives, Some(&image));
        let usb: Vec<DriveInfo> = drives
            .iter()
            .filter(|d| d.usb_info.is_some() && !d.disabled)
            .cloned()
            .collect();
        if !matches!(
            scene,
            "ready"
                | "drives"
                | "batch"
                | "confirm"
                | "flashing"
                | "complete"
                | "url"
                | "tools"
                | "tools-review"
                | "tools-running"
                | "tools-done"
                | "settings"
        ) {
            return;
        }
        self.selected_image = Some(image);
        self.available_drives = drives;
        match scene {
            "url" => {
                self.selected_image = None;
                self.url_input =
                    "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/debian-12.iso"
                        .into();
            }
            "settings" => {
                self.selected_image = None;
                let now = flashkraft_core::now_unix();
                let entry = |image: &str, drive: &str, size_mb: f64, ago: u64| {
                    flashkraft_core::FlashHistoryEntry {
                        image_path: image.into(),
                        drive_label: drive.into(),
                        size_mb,
                        completed_at_unix: now.saturating_sub(ago),
                    }
                };
                self.history = vec![
                    entry(
                        "/home/me/isos/debian-12.iso",
                        "SanDisk Ultra (29.8 GB)",
                        700.0,
                        600,
                    ),
                    entry(
                        "/home/me/isos/debian-12.iso",
                        "Kingston DataTraveler (14.6 GB)",
                        700.0,
                        600,
                    ),
                    entry(
                        "/home/me/isos/raspios.img.xz",
                        "Samsung BAR Plus (59.6 GB)",
                        4200.0,
                        7_200,
                    ),
                    entry(
                        "/home/me/isos/ubuntu-24.04.iso",
                        "SanDisk Ultra (29.8 GB)",
                        6100.0,
                        172_800,
                    ),
                ];
                self.show_settings = true;
            }
            "tools" | "tools-review" | "tools-running" | "tools-done" => {
                use crate::core::tools::{ToolKind, ToolsUi};
                use flashkraft_core::drive_tools::{ToolRequest, ToolState, ToolUpdate};
                self.selected_image = None;
                let mut tools = ToolsUi {
                    drive: usb.first().map(|d| d.device_path.clone()),
                    ..ToolsUi::default()
                };
                match scene {
                    "tools" | "tools-review" => {
                        tools.kind = ToolKind::Format;
                        tools.label = "DATA".into();
                        if scene == "tools-review" {
                            tools.review(&self.available_drives);
                        }
                    }
                    _ => {
                        let request = ToolRequest::Check {
                            device: usb
                                .first()
                                .map(|d| d.device_path.clone())
                                .unwrap_or_default(),
                            full: false,
                        };
                        let mut run = ToolState::new(&request);
                        run.apply(&ToolUpdate::Stage(
                            "Writing and reading back samples".into(),
                        ));
                        if scene == "tools-running" {
                            run.apply(&ToolUpdate::Progress {
                                fraction: 0.4,
                                speed_mb_s: 38.5,
                            });
                        } else {
                            run.apply(&ToolUpdate::Done(
                                "/dev/sdb: genuine — samples across the drive came back as \
                                 written (29.8 GiB). The drive is now blank: format or flash it."
                                    .into(),
                            ));
                        }
                        // Not `running`: the picture must not start a tool.
                        tools.run = Some(run);
                    }
                }
                self.tools = Some(tools);
            }
            "confirm" => {
                // The confirmation is only ever shown for something that may run.
                self.marked_targets = usb;
                self.confirm_open = true;
            }
            "ready" => self.selected_target = usb.first().cloned(),
            "drives" => self.device_selection_open = true,
            "batch" => {
                self.device_selection_open = true;
                self.marked_targets = usb;
            }
            _ => {
                self.marked_targets = usb;
                if scene == "flashing" {
                    self.begin_flash_state();
                } else {
                    let names: Vec<String> =
                        self.marked_targets.iter().map(|d| d.name.clone()).collect();
                    let mut b = flashkraft_core::MultiState::new(&names);
                    for i in 0..names.len() {
                        b.apply(&flashkraft_core::MultiUpdate::Target {
                            index: i,
                            device: String::new(),
                            update: flashkraft_core::FlashUpdate::Completed,
                        });
                    }
                    self.batch = Some(b);
                    self.flash_progress = Some(1.0);
                    self.flash_complete = true;
                }
            }
        }
    }

    /// `true` when enough time has passed since the last crates.io check to
    /// perform another one (or none was ever recorded). Reads directly from
    /// persisted settings so the check survives restarts.
    pub fn should_check_for_update(&self) -> bool {
        let last_checked = self
            .storage
            .as_ref()
            .map(|s| s.last_update_check_unix())
            .unwrap_or(0);
        flashkraft_core::should_check(last_checked, flashkraft_core::now_unix())
    }

    /// Check if the application is ready to flash.
    ///
    /// Selections are revalidated here because the image or removable-device
    /// inventory may have changed after the target was originally chosen.
    pub fn is_ready_to_flash(&self) -> bool {
        let Some(image) = &self.selected_image else {
            return false;
        };
        if !self.marked_targets.is_empty() {
            return self
                .marked_targets
                .iter()
                .all(|t| crate::domain::is_drive_valid(t, Some(image)));
        }
        match &self.selected_target {
            Some(target) => crate::domain::is_drive_valid(target, Some(image)),
            None => false,
        }
    }

    /// Mark / unmark `drive` for a multi-device flash. Unsafe drives are refused.
    pub fn toggle_mark(&mut self, drive: DriveInfo) -> Result<(), String> {
        if let Some(pos) = self
            .marked_targets
            .iter()
            .position(|d| d.device_path == drive.device_path)
        {
            self.marked_targets.remove(pos);
            return Ok(());
        }
        if !crate::domain::is_drive_valid(&drive, self.selected_image.as_ref()) {
            return Err("The selected drive is not a safe flash target".into());
        }
        self.marked_targets.push(drive);
        Ok(())
    }

    /// The drives the next flash erases: the marked ones, or the selected
    /// drive when nothing is marked.
    pub fn flash_targets(&self) -> Vec<DriveInfo> {
        if self.marked_targets.is_empty() {
            self.selected_target.iter().cloned().collect()
        } else {
            self.marked_targets.clone()
        }
    }

    /// `true` when the next flash writes more than one drive.
    pub fn is_batch(&self) -> bool {
        self.marked_targets.len() > 1
    }

    /// Check if a flash operation is currently in progress
    pub fn is_flashing(&self) -> bool {
        self.flash_progress.is_some()
    }

    /// Check if the flash operation is complete (pipeline finished successfully).
    pub fn is_flash_complete(&self) -> bool {
        self.flash_complete
    }

    /// Check if there is an error
    pub fn has_error(&self) -> bool {
        self.error_message.is_some()
    }

    /// Reset the application state
    pub fn reset(&mut self) {
        self.selected_image = None;
        self.selected_target = None;
        self.marked_targets.clear();
        self.batch = None;
        self.flash_progress = None;
        self.flash_bytes_written = 0;
        self.flash_speed_mb_s = 0.0;
        self.flash_stage = String::new();
        self.write_fraction = 0.0;
        self.verify_progress = None;
        self.verify_speed_mb_s = 0.0;
        self.flash_log_line.clear();
        self.image_warning = None;
        self.confirm_open = false;
        self.cancelling = false;
        self.error_message = None;
        self.device_selection_open = false;
        self.flashing_active = false;
        self.flash_complete = false;
        self.flash_cancel_token = Arc::new(AtomicBool::new(false));
        // Do NOT reset flash_run_id — it must keep incrementing across resets
        // so that a re-flash after Reset always gets a fresh subscription.
    }

    /// Cancel current selections
    pub fn cancel_selections(&mut self) {
        self.reset();
    }

    /// Prepare state for a new flash attempt.
    pub fn begin_flash_state(&mut self) {
        self.flash_cancel_token = Arc::new(AtomicBool::new(false));
        self.flash_run_id = self.flash_run_id.wrapping_add(1);
        self.flash_progress = Some(0.0);
        self.flash_bytes_written = 0;
        self.flash_speed_mb_s = 0.0;
        self.flash_stage = String::new();
        self.flash_log_line.clear();
        self.write_fraction = 0.0;
        self.verify_progress = None;
        self.verify_speed_mb_s = 0.0;
        self.confirm_open = false;
        self.cancelling = false;
        self.batch = self.is_batch().then(|| {
            let names: Vec<String> = self.marked_targets.iter().map(|d| d.name.clone()).collect();
            flashkraft_core::MultiState::new(&names)
        });
        self.error_message = None;
        self.flashing_active = true;
        self.flash_complete = false;
    }
}

impl Default for FlashKraft {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Elm Architecture Implementation
// ============================================================================

impl FlashKraft {
    /// Update the application state based on a message
    ///
    /// This is the core of The Elm Architecture. All state changes
    /// flow through this function.
    ///
    /// # Arguments
    ///
    /// * `message` - The message to process
    ///
    /// # Returns
    ///
    /// A Task that may trigger async operations, or Task::none()
    pub fn update(&mut self, message: Message) -> Task<Message> {
        update::update(self, message)
    }

    /// Render the user interface
    ///
    /// This is a pure function that describes what the UI should look
    /// like based on the current state.
    ///
    /// # Returns
    ///
    /// An Element describing the UI to render
    pub fn view(&self) -> Element<'_, Message> {
        // Delegate to the view function
        ui::view(self)
    }

    /// Subscribe to long-running operations
    ///
    /// This enables streaming progress updates from the flash operation,
    /// animation ticks for the progress bar, and automatic USB hotplug
    /// detection (so the drive list updates without the user pressing Refresh).
    ///
    /// # Returns
    ///
    /// A Subscription that emits messages for ongoing operations
    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = Vec::new();

        // ── USB hotplug — always active ───────────────────────────────────────
        //
        // watch_usb_events() compares a snapshot of the system's disks once a
        // second; no elevated privileges are required. If the watcher cannot
        // be started we simply produce no events rather than crashing.
        let hotplug_sub = Subscription::run(hotplug_stream);
        subscriptions.push(hotplug_sub);

        // ── Flash progress ────────────────────────────────────────────────────
        // One stream for one drive or many; it lives until the pipeline's
        // last word, also after a cancel request.
        if self.flashing_active
            && let Some(image) = &self.selected_image
        {
            let devices: Vec<std::path::PathBuf> = self
                .flash_targets()
                .iter()
                .map(|d| d.device_path.clone().into())
                .collect();
            let updates = crate::core::flash_runner::flash_updates(
                image.path.clone(),
                devices,
                self.flash_cancel_token.clone(),
                self.flash_run_id,
            );
            subscriptions.push(if self.batch.is_some() {
                updates.map(Message::BatchUpdate)
            } else {
                updates.map(crate::core::flash_runner::single_flash_message)
            });
        }

        // ── Drive tool ────────────────────────────────────────────────────────
        if let Some(tools) = &self.tools
            && let Some(request) = &tools.running
        {
            subscriptions.push(
                crate::core::tools::tool_updates(
                    request.clone(),
                    tools.cancel.clone(),
                    tools.run_id,
                )
                .map(Message::ToolsUpdate),
            );
        }

        // ── Image download ────────────────────────────────────────────────────
        if self.download.is_some() {
            subscriptions.push(
                crate::core::download_runner::download_updates(
                    self.download_url.clone(),
                    self.download_dir.clone(),
                    self.download_cancel.clone(),
                    self.download_run_id,
                )
                .map(Message::DownloadUpdate),
            );
        }

        // Animation tick — always active for progress-line glow and spinner effects
        subscriptions.push(iced::window::frames().map(|_| Message::AnimationTick));

        // Ctrl/Cmd +/-/0 zoom shortcuts — `command()` covers Cmd on macOS and
        // Ctrl everywhere else, so the same handler works cross-platform.
        subscriptions.push(iced::event::listen_with(|event, _status, _window| {
            let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) =
                event
            else {
                return None;
            };
            if !(modifiers.control() || modifiers.command()) {
                return None;
            }
            match key.as_ref() {
                iced::keyboard::Key::Character("+" | "=") => Some(Message::ZoomIn),
                iced::keyboard::Key::Character("-") => Some(Message::ZoomOut),
                iced::keyboard::Key::Character("0") => Some(Message::ZoomReset),
                _ => None,
            }
        }));

        Subscription::batch(subscriptions)
    }
}

/// Free function that creates the USB hotplug event stream.
///
/// Defined as a named `fn` (not a closure) so it can be passed directly to
/// [`Subscription::run`], which requires a `fn() -> S` pointer.
fn hotplug_stream() -> impl futures::Stream<Item = Message> {
    stream::channel(4, async |mut output| {
        use futures::SinkExt as _;
        match watch_usb_events() {
            Ok(mut events) => {
                while let Some(_event) = events.next().await {
                    let _ = output.send(Message::UsbHotplugDetected).await;
                }
            }
            Err(e) => {
                eprintln!("[hotplug] watch_usb_events failed: {e}");
                // Park the future so the subscription stays alive but
                // silent — avoids Iced restarting it in a tight loop.
                std::future::pending::<()>().await;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_new_state() {
        let state = FlashKraft::new();
        assert!(state.selected_image.is_none());
        assert!(state.selected_target.is_none());
        assert!(state.available_drives.is_empty());
        assert!(!state.is_ready_to_flash());
        assert!(state.update_banner.is_none());
        assert!(!state.device_selection_open);
    }

    #[test]
    fn test_is_ready_to_flash() {
        let mut state = FlashKraft::new();
        assert!(!state.is_ready_to_flash());

        state.selected_image = Some(ImageInfo {
            path: PathBuf::from("/tmp/test.img"),
            name: "test.img".to_string(),
            size_mb: 100.0,
        });
        assert!(!state.is_ready_to_flash());

        state.selected_target = Some(DriveInfo::new(
            "USB".to_string(),
            "/media/usb".to_string(),
            32.0,
            "/dev/sdb".to_string(),
        ));
        assert!(state.is_ready_to_flash());
    }

    #[test]
    fn test_is_flashing() {
        let mut state = FlashKraft::new();
        assert!(!state.is_flashing());

        state.flash_progress = Some(0.5);
        assert!(state.is_flashing());
    }

    #[test]
    fn test_reset() {
        let mut state = FlashKraft::new();
        state.selected_image = Some(ImageInfo {
            path: PathBuf::from("/tmp/test.img"),
            name: "test.img".to_string(),
            size_mb: 100.0,
        });
        state.flash_progress = Some(0.5);
        state.error_message = Some("Error".to_string());
        state.device_selection_open = true;

        state.reset();

        assert!(state.selected_image.is_none());
        assert!(state.flash_progress.is_none());
        assert!(state.error_message.is_none());
        assert!(!state.device_selection_open);
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;

    fn scene(name: &str) -> FlashKraft {
        let mut s = FlashKraft::new();
        s.apply_demo_scene(Some(name));
        s
    }

    #[test]
    fn unknown_or_missing_scene_changes_nothing() {
        let mut s = FlashKraft::new();
        s.apply_demo_scene(None);
        s.apply_demo_scene(Some("nonsense"));
        assert!(s.selected_image.is_none() && s.marked_targets.is_empty());
    }

    #[test]
    fn the_new_scenes_show_what_their_names_say() {
        let confirm = scene("confirm");
        assert!(confirm.confirm_open && confirm.marked_targets.len() == 3);
        assert!(confirm.is_ready_to_flash());
        assert!(!confirm.is_flashing(), "the dialog is only the question");

        let url = scene("url");
        assert!(flashkraft_core::download::is_url(&url.url_input));
        assert!(url.selected_image.is_none() && url.download.is_none());

        let settings = scene("settings");
        assert!(settings.show_settings && settings.history.len() >= 3);
        assert!(
            settings
                .history
                .windows(2)
                .all(|w| w[0].completed_at_unix >= w[1].completed_at_unix)
        );

        let form = scene("tools");
        let panel = form.tools.as_ref().unwrap();
        assert!(panel.review.is_none() && panel.run.is_none() && panel.drive.is_some());
        let review = scene("tools-review");
        let panel = review.tools.as_ref().unwrap();
        assert!(
            panel.review.is_some(),
            "a format, reviewed: {:?}",
            panel.refusal
        );
        assert!(panel.run.is_none());
        for name in ["tools-running", "tools-done"] {
            let state = scene(name);
            let panel = state.tools.as_ref().unwrap();
            assert!(
                panel.running.is_none(),
                "{name}: the picture must not start a tool"
            );
            assert_eq!(
                panel.run.as_ref().unwrap().is_running(),
                name == "tools-running"
            );
        }
    }

    #[test]
    fn scenes_set_up_the_expected_state() {
        assert!(scene("drives").device_selection_open);
        let ready = scene("ready");
        assert!(ready.selected_target.is_some() && ready.selected_image.is_some());
        let batch = scene("batch");
        assert!(batch.device_selection_open && batch.marked_targets.len() >= 2);
        let flashing = scene("flashing");
        assert!(flashing.flashing_active && flashing.batch.is_some());
        let done = scene("complete");
        assert!(done.is_flash_complete());
        assert_eq!(done.batch.unwrap().done(), done.marked_targets.len());
    }
}
