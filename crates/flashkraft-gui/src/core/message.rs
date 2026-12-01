//! Message - Events in The Elm Architecture
//!
//! This module defines all possible messages (events) that can occur
//! in the FlashKraft application. Messages are the only way to trigger
//! state changes, making the application predictable and debuggable.

use std::path::PathBuf;

use crate::domain::DriveInfo;
use iced::Theme;

/// All possible messages in the application
///
/// Messages represent events that can occur, either from user interactions
/// or as results of asynchronous operations (Commands).
#[derive(Debug, Clone)]
pub enum Message {
    // ========================================================================
    // User Interaction Messages
    // ========================================================================
    /// User clicked the "Select Image" button
    SelectImageClicked,

    /// User clicked the "Refresh Drives" button
    RefreshDrivesClicked,

    /// A USB device was connected or disconnected — triggers re-enumeration.
    ///
    /// Emitted by the hotplug subscription in [`crate::core::state`] and
    /// handled by immediately re-running drive detection, exactly as if the
    /// user had pressed Refresh.
    UsbHotplugDetected,

    /// User clicked on a specific target drive
    TargetDriveClicked(DriveInfo),

    /// User marked / unmarked a drive for a multi-device flash
    ToggleMarkTarget(DriveInfo),

    /// Progress of a multi-device flash
    BatchUpdate(flashkraft_core::MultiUpdate),

    /// User clicked to open the device selection view
    OpenDeviceSelection,

    /// User clicked to close the device selection view
    CloseDeviceSelection,

    /// Demo screenshots: the delay is over, take the picture
    CaptureNow,
    /// Demo screenshots: the picture of the window
    Captured(iced::window::Screenshot),
    /// Open or close the "Drive tools" panel
    ToggleTools,
    /// A drive was chosen in the tools panel (its device path)
    ToolsDrive(String),
    /// A tool was chosen
    ToolsKind(crate::core::tools::ToolKind),
    /// The drive to clone onto was chosen
    ToolsTarget(String),
    /// The backup's image file changed
    ToolsDest(String),
    /// The format's volume label changed
    ToolsLabel(String),
    /// Check the form and put the request up for review
    ToolsReview,
    /// Back to the form (from the review or a finished tool)
    ToolsBack,
    /// Run the reviewed request
    ToolsRun,
    /// Stop the running tool
    ToolsStop,
    /// Progress, a log line or the verdict of the running tool
    ToolsUpdate(flashkraft_core::drive_tools::ToolUpdate),
    /// The text in the "image URL" field changed
    UrlInputChanged(String),
    /// User asked to download the URL in the field
    DownloadClicked,
    /// User asked to stop the running download
    CancelDownload,
    /// Progress, a log line or the verdict of the running download
    DownloadUpdate(flashkraft_core::download::DownloadUpdate),
    /// User clicked the "Flash" button — opens the confirmation dialog
    FlashClicked,
    /// User confirmed the dialog: start erasing the listed drives
    ConfirmFlash,
    /// User backed out of the confirmation dialog
    CancelConfirm,

    /// User clicked the "Reset" button (start over)
    ResetClicked,

    /// User clicked the "Cancel" button
    CancelClicked,

    /// User clicked "Cancel" during flash operation
    CancelFlash,

    // ========================================================================
    // Animation Messages
    // ========================================================================
    /// Animation tick for progress bar effects
    AnimationTick,

    // ========================================================================
    // Async Result Messages
    // ========================================================================
    /// Result from async image file selection
    ///
    /// Contains `Some(path)` if user selected a file, `None` if cancelled
    ImageSelected(Option<PathBuf>),

    /// Result from async drive detection
    ///
    /// Contains a list of detected drives
    DrivesRefreshed(Vec<DriveInfo>),

    /// Progress update from flash subscription
    ///
    /// Contains (progress 0.0-1.0, bytes_written, speed_mb_per_sec)
    FlashProgressUpdate(f32, u64, f32),

    /// Verification read-back progress update.
    ///
    /// Contains (fraction 0.0–1.0, bytes_read, total_bytes, speed_mb_s)
    VerifyProgressUpdate(f32, u64, u64, f32),
    /// The flash pipeline entered a new stage
    StageChanged(flashkraft_core::FlashStage),
    /// A single-drive flash is over: the stream's last message. Normally the
    /// verdict already arrived as [`Message::FlashCompleted`]; this covers a
    /// flash that ended without one.
    FlashFinished(flashkraft_core::MultiSummary),

    /// Status message from flash operation
    Status(String),

    /// Result from async flash operation
    ///
    /// Contains `Ok(())` on success or `Err(message)` on failure
    FlashCompleted(Result<(), String>),

    /// User changed the application theme
    ThemeChanged(Theme),

    // ========================================================================
    // Update Checker
    // ========================================================================
    /// Background crates.io check finished. `Some(version)` if a newer
    /// release than the running binary is available, `None` otherwise (or
    /// if the check failed — failures are silent, never surfaced as errors).
    UpdateCheckCompleted(Option<String>),

    /// User dismissed the "update available" banner before its auto-hide
    /// timer elapsed.
    DismissUpdateBanner,

    // ========================================================================
    // About / Settings / Zoom
    // ========================================================================
    /// Toggle the About dialog (gear/info icons in the header).
    ToggleAbout,

    /// Toggle the Settings panel.
    ToggleSettings,

    /// Increase the UI scale by one step (`Ctrl`/`Cmd` `+`, or the Settings
    /// panel's "+" button).
    ZoomIn,

    /// Decrease the UI scale by one step (`Ctrl`/`Cmd` `-`, or the Settings
    /// panel's "-" button).
    ZoomOut,

    /// Reset the UI scale to 100% (`Ctrl`/`Cmd` `0`, or the Settings panel's
    /// "Reset" button).
    ZoomReset,

    /// Open a URL in the OS default browser (About dialog links).
    OpenUrl(String),

    /// No-op: used to swallow a click (e.g. on a modal panel) without it
    /// falling through to whatever is behind it.
    Noop,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    // ── Debug + Clone ────────────────────────────────────────────────────

    #[test]
    fn message_implements_debug() {
        let msg = Message::SelectImageClicked;
        // Debug formatting should not panic.
        let debug_str = format!("{:?}", msg);
        assert!(!debug_str.is_empty());
    }

    #[test]
    fn message_implements_clone() {
        let msg = Message::AnimationTick;
        let cloned = msg.clone();
        // Both should produce identical debug output.
        assert_eq!(format!("{:?}", msg), format!("{:?}", cloned));
    }

    // ── Unit variant construction ────────────────────────────────────────

    #[test]
    fn select_image_clicked_can_be_constructed() {
        let _msg = Message::SelectImageClicked;
    }

    #[test]
    fn animation_tick_can_be_constructed() {
        let _msg = Message::AnimationTick;
    }

    // ── Tuple variant construction ───────────────────────────────────────

    #[test]
    fn flash_progress_update_holds_values() {
        let msg = Message::FlashProgressUpdate(0.5, 1024, 10.0);
        match msg {
            Message::FlashProgressUpdate(progress, bytes, speed) => {
                assert!((progress - 0.5).abs() < f32::EPSILON);
                assert_eq!(bytes, 1024);
                assert!((speed - 10.0).abs() < f32::EPSILON);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn flash_completed_ok() {
        let msg = Message::FlashCompleted(Ok(()));
        match msg {
            Message::FlashCompleted(Ok(())) => {} // success
            _ => panic!("expected FlashCompleted(Ok(()))"),
        }
    }

    #[test]
    fn flash_completed_err() {
        let msg = Message::FlashCompleted(Err("test".into()));
        match msg {
            Message::FlashCompleted(Err(e)) => assert_eq!(e, "test"),
            _ => panic!("expected FlashCompleted(Err(..))"),
        }
    }

    #[test]
    fn status_holds_string() {
        let msg = Message::Status("test".into());
        match msg {
            Message::Status(s) => assert_eq!(s, "test"),
            _ => panic!("expected Status"),
        }
    }

    // ── ThemeChanged ─────────────────────────────────────────────────────

    #[test]
    fn theme_changed_holds_theme() {
        let msg = Message::ThemeChanged(Theme::Light);
        match msg {
            Message::ThemeChanged(t) => {
                // Just verify the variant can hold a theme.
                let _ = format!("{:?}", t);
            }
            _ => panic!("expected ThemeChanged"),
        }
    }

    // ── ImageSelected ────────────────────────────────────────────────────

    #[test]
    fn image_selected_none() {
        let msg = Message::ImageSelected(None);
        match msg {
            Message::ImageSelected(None) => {} // ok
            _ => panic!("expected ImageSelected(None)"),
        }
    }

    #[test]
    fn image_selected_some_path() {
        let msg = Message::ImageSelected(Some(PathBuf::from("/test")));
        match msg {
            Message::ImageSelected(Some(p)) => assert_eq!(p, PathBuf::from("/test")),
            _ => panic!("expected ImageSelected(Some(..))"),
        }
    }
}
