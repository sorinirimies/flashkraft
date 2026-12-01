//! Update Logic - The Elm Architecture
//!
//! This module contains the update function that processes messages
//! and updates the application state. This is the core of The Elm
//! Architecture where all state transitions occur.

use crate::flash_debug;
use crate::status_log;
use iced::Task;

use crate::core::commands;
use crate::core::message::Message;
use crate::core::state::FlashKraft;
use crate::domain::{ImageInfo, constraints};

/// Update the application state based on a message
///
/// This is the heart of The Elm Architecture. It's a pure function that:
/// 1. Takes the current state and a message
/// 2. Updates the state
/// 3. Returns a Command for side effects (or Task::none())
///
/// # Arguments
///
/// * `state` - Mutable reference to the application state
/// * `message` - The message to process
///
/// # Returns
///
/// A Command that may trigger async operations, or Task::none()
pub fn update(state: &mut FlashKraft, message: Message) -> Task<Message> {
    match message {
        // ====================================================================
        // User Interaction Messages
        // ====================================================================
        Message::SelectImageClicked => {
            // Spawn async file selection dialog, opening in the directory
            // of the last image picked (if any was persisted).
            let start_dir = state.storage.as_ref().and_then(|s| s.last_image_dir());
            Task::perform(
                commands::select_image_file(start_dir),
                Message::ImageSelected,
            )
        }

        Message::RefreshDrivesClicked => {
            // Spawn async drive detection
            Task::perform(commands::load_drives(), Message::DrivesRefreshed)
        }

        Message::UsbHotplugDetected => {
            // A USB device was connected or disconnected — re-enumerate drives
            // exactly as if the user had pressed Refresh.  The drive list will
            // update automatically without any user interaction.
            Task::perform(commands::load_drives(), Message::DrivesRefreshed)
        }

        Message::TargetDriveClicked(drive) => {
            if constraints::is_drive_valid(&drive, state.selected_image.as_ref()) {
                state.selected_target = Some(drive);
                state.error_message = None;
                state.device_selection_open = false;
            } else {
                state.error_message = Some("The selected drive is not a safe flash target".into());
            }
            Task::none()
        }

        Message::ToggleMarkTarget(drive) => {
            match state.toggle_mark(drive) {
                Ok(()) => state.error_message = None,
                Err(e) => state.error_message = Some(e),
            }
            Task::none()
        }

        Message::BatchUpdate(update) => {
            if let Some(batch) = state.batch.as_mut() {
                batch.apply(&update);
                state.flash_progress = Some(batch.overall());
            }
            if let flashkraft_core::MultiUpdate::Finished(summary) = update {
                finish_batch(state, &summary);
            }
            Task::none()
        }

        Message::OpenDeviceSelection => {
            // Open the device selection view
            state.device_selection_open = true;
            // Refresh drives when opening the view
            Task::perform(commands::load_drives(), Message::DrivesRefreshed)
        }

        Message::CloseDeviceSelection => {
            // Close the device selection view
            state.device_selection_open = false;
            Task::none()
        }

        Message::CaptureNow => iced::window::oldest()
            .and_then(iced::window::screenshot)
            .map(Message::Captured),

        Message::Captured(shot) => {
            if let Some(capture) = crate::core::capture::Shot::from_env()
                && let Err(error) = crate::core::capture::save_png(
                    &capture.path,
                    &shot.rgba,
                    shot.size.width,
                    shot.size.height,
                )
            {
                eprintln!("flashkraft: {error}");
            }
            iced::exit()
        }

        Message::ToggleTools => {
            match &state.tools {
                // A running tool keeps its panel: closing it would hide a
                // drive being written.
                Some(tools) if tools.is_busy() => Task::none(),
                Some(_) => {
                    state.tools = None;
                    Task::none()
                }
                None if state.is_flashing() => Task::none(),
                None => {
                    state.tools = Some(crate::core::tools::ToolsUi::default());
                    state.show_about = false;
                    state.show_settings = false;
                    // The panel works on the drives as they are now.
                    Task::perform(commands::load_drives(), Message::DrivesRefreshed)
                }
            }
        }

        Message::ToolsDrive(device) => {
            if let Some(tools) = state.tools.as_mut() {
                if let Some(drive) = state
                    .available_drives
                    .iter()
                    .find(|d| d.device_path == device)
                    && tools.dest.is_empty()
                {
                    tools.dest = crate::core::tools::default_backup_path(drive, dirs_home());
                }
                if tools.target.as_ref() == Some(&device) {
                    tools.target = None;
                }
                tools.drive = Some(device);
                tools.refusal = None;
            }
            Task::none()
        }

        Message::ToolsKind(kind) => {
            if let Some(tools) = state.tools.as_mut() {
                tools.kind = kind;
                tools.refusal = None;
            }
            Task::none()
        }

        Message::ToolsTarget(device) => {
            if let Some(tools) = state.tools.as_mut() {
                tools.target = Some(device);
                tools.refusal = None;
            }
            Task::none()
        }

        Message::ToolsDest(text) => {
            if let Some(tools) = state.tools.as_mut() {
                tools.dest = text;
            }
            Task::none()
        }

        Message::ToolsLabel(text) => {
            if let Some(tools) = state.tools.as_mut() {
                tools.label = text;
            }
            Task::none()
        }

        Message::ToolsReview => {
            if let Some(tools) = state.tools.as_mut()
                && tools.run.is_none()
            {
                tools.review(&state.available_drives);
            }
            Task::none()
        }

        Message::ToolsBack => {
            if let Some(tools) = state.tools.as_mut()
                && !tools.is_busy()
            {
                tools.review = None;
                tools.refusal = None;
                // Leaving a finished tool: the drive may look different now.
                if tools.run.take().is_some() {
                    return Task::perform(commands::load_drives(), Message::DrivesRefreshed);
                }
            }
            Task::none()
        }

        Message::ToolsRun => {
            if let Some(tools) = state.tools.as_mut()
                && tools.run.is_none()
            {
                tools.start(&state.available_drives);
            }
            Task::none()
        }

        Message::ToolsStop => {
            if let Some(tools) = state.tools.as_mut()
                && tools.is_busy()
            {
                tools
                    .cancel
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                if let Some(run) = tools.run.as_mut() {
                    run.stage = "Stopping…".to_string();
                }
            }
            Task::none()
        }

        Message::ToolsUpdate(event) => {
            use flashkraft_core::drive_tools::ToolUpdate;
            if let Some(tools) = state.tools.as_mut() {
                // "Stopping…" stays until the tool has really stopped.
                let stopping = tools.cancel.load(std::sync::atomic::Ordering::SeqCst);
                if !(stopping && matches!(event, ToolUpdate::Stage(_))) {
                    tools.apply(&event);
                }
            }
            Task::none()
        }

        Message::UrlInputChanged(text) => {
            // The field is locked while its download runs.
            if state.download.is_none() {
                state.url_input = text;
            }
            Task::none()
        }

        Message::DownloadClicked => {
            use flashkraft_core::download;
            if state.download.is_some() || state.is_flashing() {
                return Task::none();
            }
            let url = state.url_input.trim().to_string();
            if !download::is_url(&url) {
                state.error_message =
                    Some("Enter an address that starts with https:// or http://".to_string());
                return Task::none();
            }
            let Some(dir) = download::downloads_dir() else {
                state.error_message =
                    Some("No directory to download to (set FLASHKRAFT_DOWNLOAD_DIR)".to_string());
                return Task::none();
            };
            state.error_message = None;
            state.download = Some(download::DownloadState::new(&url));
            state.download_url = url;
            state.download_dir = dir;
            state.download_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            state.download_run_id += 1;
            Task::none()
        }

        Message::CancelDownload => {
            // The download answers with `Failed("Download cancelled")`.
            state
                .download_cancel
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Task::none()
        }

        Message::DownloadUpdate(event) => {
            use flashkraft_core::download::{CANCELLED_MSG, DownloadUpdate};
            match event {
                DownloadUpdate::Done(path) => {
                    state.download = None;
                    state.url_input.clear();
                    // From here on it is an image like any other.
                    return update(state, Message::ImageSelected(Some(path)));
                }
                DownloadUpdate::Failed(message) => {
                    state.download = None;
                    // A cancel is the user's own doing; the URL stays in
                    // the field so the download can be continued.
                    if message != CANCELLED_MSG {
                        state.error_message = Some(message);
                    }
                }
                progress => {
                    if let Some(download) = state.download.as_mut() {
                        download.apply(&progress);
                    }
                }
            }
            Task::none()
        }

        Message::FlashClicked => {
            // Nothing is written yet: the dialog lists what will be erased
            // and only its button starts the flash.
            if state.is_ready_to_flash() {
                state.confirm_open = true;
                state.error_message = None;
            } else {
                state.error_message =
                    Some("Please select a compatible image and target drive".to_string());
            }
            Task::none()
        }

        Message::CancelConfirm => {
            state.confirm_open = false;
            Task::none()
        }

        Message::ConfirmFlash => {
            state.confirm_open = false;
            // Validate again at the destructive step: the image or a drive
            // may have changed while the dialog was open.
            if state.is_ready_to_flash() {
                // A single marked drive is just the single-target flow.
                if state.marked_targets.len() == 1 {
                    state.selected_target = state.marked_targets.pop();
                }
                // The UI intentionally runs unprivileged. The core pipeline
                // performs checked, narrowly scoped privilege transitions.
                state.begin_flash_state();
            } else {
                state.error_message =
                    Some("Please select a compatible image and target drive".to_string());
            }
            Task::none()
        }

        Message::ResetClicked => {
            // Reset all state
            state.reset();

            // Refresh drives list
            Task::perform(commands::load_drives(), Message::DrivesRefreshed)
        }

        Message::CancelClicked => {
            // Cancel current selections
            state.cancel_selections();
            Task::none()
        }

        Message::CancelFlash => {
            // Ask the pipeline to stop. The flash stays active — and is not
            // called cancelled — until the pipeline reports that it stopped:
            // up to that moment the drive is still being written.
            if state.flashing_active {
                state
                    .flash_cancel_token
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                state.cancelling = true;
                state.flash_stage = "Stopping…".to_string();
            }
            Task::none()
        }

        // ====================================================================
        // Async Result Messages
        // ====================================================================
        Message::ImageSelected(maybe_path) => {
            // Cancelling the file dialog means "no change", not "remove the
            // current image".
            let Some(path) = maybe_path else {
                return Task::none();
            };

            let image = ImageInfo::from_path(path.clone());
            let format = image.format();
            if let Some(error) = format.error() {
                // Keep the previous image: this one cannot be flashed.
                state.error_message = Some(error);
                return Task::none();
            }
            state.image_warning = format.warning().map(str::to_string);
            state.selected_image = Some(image);
            state.error_message = None;

            if let Some(dir) = path.parent().map(|p| p.to_path_buf())
                && let Some(storage) = state.storage.as_mut()
            {
                let _ = storage.save_last_image_dir(dir);
            }

            constraints::mark_invalid_drives(
                &mut state.available_drives,
                state.selected_image.as_ref(),
            );

            if state.selected_target.as_ref().is_some_and(|target| {
                !constraints::is_drive_valid(target, state.selected_image.as_ref())
            }) {
                state.selected_target = None;
            }

            Task::none()
        }

        Message::DrivesRefreshed(mut drives) => {
            constraints::mark_invalid_drives(&mut drives, state.selected_image.as_ref());

            // Keep a selection only when the refreshed entry proves it is the
            // same physical USB device. `/dev/sdX` paths can be reused after a
            // device is unplugged, so path equality alone is unsafe.
            state.selected_target = state.selected_target.as_ref().and_then(|selected| {
                drives
                    .iter()
                    .find(|drive| selected.has_same_physical_identity(drive))
                    .filter(|drive| {
                        constraints::is_drive_valid(drive, state.selected_image.as_ref())
                    })
                    .cloned()
            });

            // Marked drives follow the same identity rule; a running batch
            // keeps its targets (a refresh must not change what is written).
            if !state.flashing_active {
                let image = state.selected_image.clone();
                state.marked_targets = state
                    .marked_targets
                    .iter()
                    .filter_map(|m| {
                        drives
                            .iter()
                            .find(|d| m.has_same_physical_identity(d))
                            .filter(|d| constraints::is_drive_valid(d, image.as_ref()))
                            .cloned()
                    })
                    .collect();
            }

            state.available_drives = drives;
            Task::none()
        }

        Message::FlashProgressUpdate(progress, bytes, speed) => {
            // Only advance — never go backwards.
            state.write_fraction = state.write_fraction.max(progress.clamp(0.0, 1.0));
            state.flash_bytes_written = bytes;
            state.flash_speed_mb_s = speed;
            refresh_overall_progress(state);
            Task::none()
        }

        Message::AnimationTick => {
            // Tick animation for progress bar effects with speed-based scaling
            state.animated_progress.tick(state.flash_speed_mb_s);

            // Tick the green verification bar during the verify phase.
            if state.verify_progress.is_some() {
                state.verify_animated_progress.tick(state.verify_speed_mb_s);
            }

            // Increment animation time for progress line glow effects
            // Scale based on transfer speed for dynamic animations
            let speed_multiplier = (state.flash_speed_mb_s / 20.0).clamp(0.15, 1.2);
            state.animation_time += 0.016 * speed_multiplier; // ~60 FPS baseline, slowed down

            // Auto-hide the "update available" banner once it has been
            // visible long enough — piggy-backs on the existing per-frame
            // tick rather than adding a dedicated subscription/timer.
            if let Some(banner) = &state.update_banner
                && banner.shown_at.elapsed() >= crate::core::state::UPDATE_BANNER_DURATION
            {
                state.update_banner = None;
            }

            Task::none()
        }

        Message::VerifyProgressUpdate(fraction, _bytes_read, _total_bytes, speed_mb_s) => {
            let fraction = fraction.clamp(0.0, 1.0);
            state.verify_progress = Some(state.verify_progress.unwrap_or(0.0).max(fraction));
            state.verify_speed_mb_s = speed_mb_s;
            // Verification only starts once everything is written.
            state.write_fraction = 1.0;

            // The green verification bar (0–100 %).
            state.verify_animated_progress.set_progress(fraction);
            state.verify_animated_progress.tick(speed_mb_s);
            refresh_overall_progress(state);

            flash_debug!(
                "verify {:.1}% ({_bytes_read}/{_total_bytes}) @ {speed_mb_s:.1} MB/s",
                fraction * 100.0
            );

            Task::none()
        }

        Message::StageChanged(stage) => {
            use flashkraft_core::FlashStage;
            // Everything after the write means the write is complete.
            if matches!(
                stage,
                FlashStage::Syncing | FlashStage::Rereading | FlashStage::Verifying
            ) {
                state.write_fraction = 1.0;
                refresh_overall_progress(state);
            }
            // A stage change must not hide "Stopping…" after a cancel request.
            if !state.cancelling {
                state.flash_stage = stage.to_string();
            }
            Task::none()
        }

        Message::Status(message) => {
            status_log!("{}", message);
            state.flash_log_line = message;
            Task::none()
        }

        Message::FlashCompleted(result) => {
            finish_single(state, result);
            Task::none()
        }

        Message::FlashFinished(summary) => {
            // The verdict normally arrived as `FlashCompleted` already. If the
            // flash is still marked active, it ended without one.
            if state.flashing_active && state.batch.is_none() {
                let result = match summary.failed.first() {
                    Some((_, error)) => Err(error.clone()),
                    None if !summary.succeeded.is_empty() => Ok(()),
                    None => Err(flashkraft_core::flash_worker::TERMINATED_MSG.to_string()),
                };
                finish_single(state, result);
            }
            Task::none()
        }

        Message::ThemeChanged(theme) => {
            // Update the application theme
            state.theme = theme.clone();

            // Update animated progress bar theme
            state.animated_progress.set_theme(theme.clone());

            // Save theme to persistent storage
            if let Some(storage) = &mut state.storage
                && let Err(e) = storage.save_theme(&theme)
            {
                eprintln!("Failed to save theme preference: {}", e);
            }

            Task::none()
        }

        Message::UpdateCheckCompleted(maybe_version) => {
            if let Some(storage) = state.storage.as_mut()
                && let Err(e) = storage.record_update_check()
            {
                eprintln!("Failed to persist update-check timestamp: {e}");
            }

            if let Some(latest_version) = maybe_version {
                state.update_banner = Some(crate::core::state::UpdateBanner {
                    latest_version,
                    shown_at: std::time::Instant::now(),
                });
            }

            Task::none()
        }

        Message::DismissUpdateBanner => {
            state.update_banner = None;
            Task::none()
        }

        Message::ToggleAbout => {
            state.show_about = !state.show_about;
            if state.show_about {
                state.show_settings = false;
            }
            Task::none()
        }

        Message::ToggleSettings => {
            state.show_settings = !state.show_settings;
            if state.show_settings {
                state.show_about = false;
                // The merged history of TUI, GUI and web. Unit tests must
                // not depend on what the developer flashed.
                if !cfg!(test) {
                    state.history = flashkraft_core::settings::load_history();
                }
            }
            Task::none()
        }

        Message::ZoomIn => {
            set_ui_scale(state, state.ui_scale + 0.1);
            Task::none()
        }

        Message::ZoomOut => {
            set_ui_scale(state, state.ui_scale - 0.1);
            Task::none()
        }

        Message::ZoomReset => {
            set_ui_scale(state, 1.0);
            Task::none()
        }

        Message::OpenUrl(url) => {
            open_url(&url);
            Task::none()
        }

        Message::Noop => Task::none(),
    }
}

/// Clamp to `0.5..=2.0`, round to one decimal (so repeated +/- steps land on
/// clean percentages like 110% rather than drifting with float error), apply
/// and persist.
fn set_ui_scale(state: &mut FlashKraft, scale: f32) {
    let scale = ((scale * 10.0).round() / 10.0).clamp(0.5, 2.0);
    state.ui_scale = scale;
    if let Some(storage) = state.storage.as_mut()
        && let Err(e) = storage.save_ui_scale(scale)
    {
        eprintln!("Failed to save UI scale preference: {e}");
    }
}

/// Open a URL with the OS's default handler. Best-effort: failures are
/// logged, never surfaced as an application error (it's just an About-dialog
/// link).
fn open_url(url: &str) {
    let result = {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open").arg(url).spawn()
        }
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("cmd")
                .args(["/C", "start", "", url])
                .spawn()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open").arg(url).spawn()
        }
    };
    if let Err(e) = result {
        eprintln!("Failed to open {url}: {e}");
    }
}

/// The user's home directory, for the default backup file.
fn dirs_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

/// The overall bar of a single-drive flash, from its write and verify parts.
fn refresh_overall_progress(state: &mut FlashKraft) {
    let overall = flashkraft_core::flash_helper::overall_progress(
        state.write_fraction,
        state.verify_progress.unwrap_or(0.0),
    );
    let overall = overall.max(state.flash_progress.unwrap_or(0.0));
    state.flash_progress = Some(overall);
    state.animated_progress.set_progress(overall);
}

/// "Name (size)" as stored in the flash history.
fn history_label(drive: &crate::domain::DriveInfo) -> String {
    format!("{} ({:.1} GB)", drive.name, drive.size_gb)
}

fn record_history(state: &mut FlashKraft, drive_label: String) {
    let (Some(image), Some(storage)) = (state.selected_image.as_ref(), state.storage.as_mut())
    else {
        return;
    };
    let entry = flashkraft_core::FlashHistoryEntry::new(
        image.path.display().to_string(),
        drive_label,
        image.size_mb,
    );
    if let Err(e) = storage.record_flash(entry) {
        eprintln!("Failed to record flash history: {e}");
    }
}

/// The end of a single-drive flash: the pipeline has fully stopped.
fn finish_single(state: &mut FlashKraft, result: Result<(), String>) {
    state.flashing_active = false;
    state.cancelling = false;

    match result {
        Ok(()) => {
            state.flash_progress = Some(1.0);
            state.animated_progress.set_progress(1.0);
            state.flash_stage = flashkraft_core::FlashStage::Done.to_string();
            state.flash_complete = true;
            state.error_message = None;
            if let Some(label) = state.selected_target.as_ref().map(history_label) {
                record_history(state, label);
            }
        }
        Err(error_message) => {
            // Flash failed — clear progress so the error view is shown.
            state.flash_progress = None;
            state.flash_bytes_written = 0;
            state.flash_speed_mb_s = 0.0;
            state.flash_stage = String::new();
            state.flash_complete = false;
            state.error_message = Some(error_message);
        }
    }
}

/// The end of a multi-drive flash. Every drive that was written is recorded
/// in the history, also when another drive of the batch failed.
fn finish_batch(state: &mut FlashKraft, summary: &flashkraft_core::MultiSummary) {
    state.flashing_active = false;
    let cancelled = std::mem::take(&mut state.cancelling);

    for device in &summary.succeeded {
        let label = state
            .marked_targets
            .iter()
            .find(|d| &d.device_path == device)
            .map(history_label)
            .unwrap_or_else(|| device.clone());
        record_history(state, label);
    }

    if summary.all_ok() {
        state.flash_progress = Some(1.0);
        state.flash_stage = format!("Flashed {} drives", summary.succeeded.len());
        state.flash_complete = true;
        state.error_message = None;
        return;
    }

    let failed: Vec<String> = summary
        .failed
        .iter()
        .map(|(d, e)| format!("{d}: {e}"))
        .collect();
    state.flash_progress = None;
    state.flash_complete = false;
    state.error_message = Some(format!(
        "{}{} of {} drives flashed. Failed — {}",
        if cancelled { "Cancelled. " } else { "" },
        summary.succeeded.len(),
        summary.total(),
        failed.join("; ")
    ));
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
