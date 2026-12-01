//! Unit tests of [`super`] (`update.rs`).

use super::*;
use crate::domain::DriveInfo;
use std::path::PathBuf;

#[test]
fn test_update_available_sets_banner() {
    let mut state = FlashKraft::new();
    assert!(state.update_banner.is_none());

    let _ = update(
        &mut state,
        Message::UpdateCheckCompleted(Some("9.9.9".to_string())),
    );

    let banner = state.update_banner.as_ref().expect("banner should be set");
    assert_eq!(banner.latest_version, "9.9.9");
}

#[test]
fn test_update_check_completed_none_leaves_banner_unset() {
    let mut state = FlashKraft::new();

    let _ = update(&mut state, Message::UpdateCheckCompleted(None));

    assert!(state.update_banner.is_none());
}

#[test]
fn test_dismiss_update_banner_clears_it() {
    let mut state = FlashKraft::new();
    let _ = update(
        &mut state,
        Message::UpdateCheckCompleted(Some("9.9.9".to_string())),
    );
    assert!(state.update_banner.is_some());

    let _ = update(&mut state, Message::DismissUpdateBanner);

    assert!(state.update_banner.is_none());
}

#[test]
fn test_animation_tick_auto_dismisses_stale_banner() {
    let mut state = FlashKraft::new();
    state.update_banner = Some(crate::core::state::UpdateBanner {
        latest_version: "9.9.9".to_string(),
        // Already older than UPDATE_BANNER_DURATION — next tick should clear it.
        shown_at: std::time::Instant::now()
            - crate::core::state::UPDATE_BANNER_DURATION
            - std::time::Duration::from_secs(1),
    });

    let _ = update(&mut state, Message::AnimationTick);

    assert!(state.update_banner.is_none());
}

#[test]
fn test_cancel_clicked() {
    let mut state = FlashKraft::new();
    state.selected_image = Some(ImageInfo {
        path: PathBuf::from("/tmp/test.img"),
        name: "test.img".to_string(),
        size_mb: 100.0,
    });

    let _ = update(&mut state, Message::CancelClicked);

    assert!(state.selected_image.is_none());
}

#[test]
fn test_target_drive_clicked() {
    let mut state = FlashKraft::new();
    let drive = DriveInfo::new(
        "USB".to_string(),
        "/media/usb".to_string(),
        32.0,
        "/dev/sdb".to_string(),
    );

    let _ = update(&mut state, Message::TargetDriveClicked(drive.clone()));

    assert_eq!(state.selected_target.as_ref().unwrap().name, "USB");
}

#[test]
fn test_image_selected() {
    let mut state = FlashKraft::new();
    let path = PathBuf::from("/tmp/test.img");

    let _ = update(&mut state, Message::ImageSelected(Some(path.clone())));

    assert!(state.selected_image.is_some());
}

#[test]
fn test_image_selected_none_preserves_current_image() {
    let mut state = FlashKraft::new();
    state.selected_image = Some(ImageInfo {
        path: PathBuf::from("/tmp/current.img"),
        name: "current.img".into(),
        size_mb: 100.0,
    });

    let _ = update(&mut state, Message::ImageSelected(None));

    assert_eq!(state.selected_image.as_ref().unwrap().name, "current.img");
}

#[test]
fn test_flash_clicked_without_selections() {
    let mut state = FlashKraft::new();

    let _ = update(&mut state, Message::FlashClicked);

    assert!(state.error_message.is_some());
    assert!(state.flash_progress.is_none());
}

#[test]
fn test_flash_completed_success() {
    let mut state = FlashKraft::new();
    state.flash_progress = Some(0.5);

    let _ = update(&mut state, Message::FlashCompleted(Ok(())));

    assert_eq!(state.flash_progress, Some(1.0));
    assert!(state.error_message.is_none());
}

#[test]
fn test_flash_completed_error() {
    let mut state = FlashKraft::new();
    state.flash_progress = Some(0.5);

    let _ = update(
        &mut state,
        Message::FlashCompleted(Err("Test error".to_string())),
    );

    assert!(state.flash_progress.is_none());
    assert_eq!(state.error_message.as_deref(), Some("Test error"));
}

#[test]
fn test_reset_clicked() {
    let mut state = FlashKraft::new();
    state.selected_image = Some(ImageInfo {
        path: PathBuf::from("/tmp/test.img"),
        name: "test.img".to_string(),
        size_mb: 100.0,
    });
    state.flash_progress = Some(1.0);

    let _ = update(&mut state, Message::ResetClicked);

    assert!(state.selected_image.is_none());
    assert!(state.flash_progress.is_none());
}

#[test]
fn cancel_asks_the_pipeline_and_keeps_the_flash_active() {
    use std::sync::atomic::Ordering;

    let mut state = isolated_state();
    state.flashing_active = true;
    state.flash_progress = Some(0.5);

    let _ = update(&mut state, Message::CancelFlash);

    assert!(state.flash_cancel_token.load(Ordering::SeqCst));
    // The drive may still be written: nothing is reported as over yet.
    assert!(state.cancelling);
    assert!(state.flashing_active, "the stream must stay alive");
    assert!(state.is_flashing());
    assert!(state.error_message.is_none());
    assert_eq!(state.flash_stage, "Stopping…");

    // A stage change must not hide that we are stopping.
    let _ = update(
        &mut state,
        Message::StageChanged(flashkraft_core::FlashStage::Verifying),
    );
    assert_eq!(state.flash_stage, "Stopping…");

    // Only the pipeline's verdict ends the flash.
    let _ = update(
        &mut state,
        Message::FlashCompleted(Err("Flash operation cancelled by user".into())),
    );
    assert!(!state.flashing_active && !state.cancelling);
    assert!(state.flash_progress.is_none());
    assert_eq!(state.flash_bytes_written, 0);
    assert!(state.error_message.as_ref().unwrap().contains("cancelled"));
}

#[test]
fn cancel_without_a_running_flash_does_nothing() {
    use std::sync::atomic::Ordering;
    let mut state = isolated_state();
    let _ = update(&mut state, Message::CancelFlash);
    assert!(!state.cancelling);
    assert!(!state.flash_cancel_token.load(Ordering::SeqCst));
}

#[test]
fn confirming_the_flash_creates_a_new_cancel_token() {
    use std::sync::atomic::Ordering;

    let mut state = FlashKraft::new();

    // Set up valid selections
    state.selected_image = Some(ImageInfo {
        path: PathBuf::from("/tmp/test.img"),
        name: "test.img".to_string(),
        size_mb: 100.0,
    });
    state.selected_target = Some(DriveInfo::new(
        "USB".to_string(),
        "/media/usb".to_string(),
        32.0,
        "/dev/sdb".to_string(),
    ));

    // Set the old token to cancelled
    state.flash_cancel_token.store(true, Ordering::SeqCst);
    let old_token = state.flash_cancel_token.clone();

    // The Flash button only opens the dialog: nothing starts yet.
    let _ = update(&mut state, Message::FlashClicked);
    assert!(state.confirm_open);
    assert!(!state.flashing_active);
    assert!(std::sync::Arc::ptr_eq(
        &old_token,
        &state.flash_cancel_token
    ));

    let _ = update(&mut state, Message::ConfirmFlash);
    assert!(!state.confirm_open);

    // Verify a new token was created (different Arc)
    assert!(!std::sync::Arc::ptr_eq(
        &old_token,
        &state.flash_cancel_token
    ));

    // Verify new token is not cancelled
    assert!(!state.flash_cancel_token.load(Ordering::SeqCst));

    // Verify flashing is active
    assert!(state.flashing_active);
    assert_eq!(state.flash_progress, Some(0.0));
}

#[test]
fn test_cancel_clicked_resets_cancel_token() {
    use std::sync::atomic::Ordering;

    let mut state = FlashKraft::new();
    state.selected_image = Some(ImageInfo {
        path: PathBuf::from("/tmp/test.img"),
        name: "test.img".to_string(),
        size_mb: 100.0,
    });

    // Set the token to cancelled
    state.flash_cancel_token.store(true, Ordering::SeqCst);

    let _ = update(&mut state, Message::CancelClicked);

    // Verify a new token was created (not cancelled)
    assert!(!state.flash_cancel_token.load(Ordering::SeqCst));
    assert!(state.selected_image.is_none());
}

#[test]
fn test_reset_clicked_resets_cancel_token() {
    use std::sync::atomic::Ordering;

    let mut state = FlashKraft::new();
    state.flash_progress = Some(0.5);
    state.flashing_active = true;

    // Set the token to cancelled
    state.flash_cancel_token.store(true, Ordering::SeqCst);

    let _ = update(&mut state, Message::ResetClicked);

    // Verify a new token was created (not cancelled)
    assert!(!state.flash_cancel_token.load(Ordering::SeqCst));
    assert!(!state.flashing_active);
    assert!(state.flash_progress.is_none());
}

// ====================================================================
// FlashProgressUpdate
// ====================================================================

#[test]
fn test_flash_progress_update_sets_fields() {
    let mut state = isolated_state();

    let _ = update(&mut state, Message::FlashProgressUpdate(0.5, 1024, 10.0));

    // Writing is the first half of the overall bar.
    assert_eq!(state.write_fraction, 0.5);
    assert_eq!(state.flash_progress, Some(0.25));
    assert_eq!(state.flash_bytes_written, 1024);
    assert_eq!(state.flash_speed_mb_s, 10.0);
}

#[test]
fn test_flash_progress_update_never_goes_backwards() {
    let mut state = isolated_state();

    let _ = update(&mut state, Message::FlashProgressUpdate(0.6, 2048, 15.0));
    assert_eq!(state.flash_progress, Some(0.3));

    let _ = update(&mut state, Message::FlashProgressUpdate(0.4, 1024, 5.0));
    assert_eq!(state.flash_progress, Some(0.3));
    // But speed and bytes still update
    assert_eq!(state.flash_bytes_written, 1024);
    assert_eq!(state.flash_speed_mb_s, 5.0);
}

#[test]
fn a_finished_write_is_half_of_the_bar() {
    let mut state = isolated_state();

    // Raw progress beyond 1.0 is clamped.
    let _ = update(&mut state, Message::FlashProgressUpdate(1.5, 4096, 20.0));
    assert_eq!(state.flash_progress, Some(0.5));
}

// ====================================================================
// VerifyProgressUpdate
// ====================================================================

#[test]
fn test_verify_progress_update_sets_fields() {
    let mut state = isolated_state();
    state.flash_progress = Some(0.4);

    let _ = update(
        &mut state,
        Message::VerifyProgressUpdate(0.5, 500_000, 1_000_000, 42.0),
    );

    assert_eq!(state.verify_progress, Some(0.5));
    assert_eq!(state.verify_speed_mb_s, 42.0);
    // Verifying implies the write is complete: 0.5 + 0.5 * 0.5.
    assert_eq!(state.write_fraction, 1.0);
    assert_eq!(state.flash_progress, Some(0.75));

    // A late, lower figure never moves anything back.
    let _ = update(&mut state, Message::VerifyProgressUpdate(0.2, 1, 2, 1.0));
    assert_eq!(state.verify_progress, Some(0.5));
    assert_eq!(state.flash_progress, Some(0.75));
}

// ====================================================================
// AnimationTick
// ====================================================================

#[test]
fn test_animation_tick_increments_animation_time() {
    let mut state = FlashKraft::new();
    assert_eq!(state.animation_time, 0.0);

    state.flash_speed_mb_s = 20.0;
    let _ = update(&mut state, Message::AnimationTick);

    // speed_multiplier = (20.0 / 20.0).clamp(0.15, 1.2) = 1.0
    // animation_time += 0.016 * 1.0 = 0.016
    assert!(
        (state.animation_time - 0.016).abs() < 1e-6,
        "expected ~0.016, got {}",
        state.animation_time
    );
}

#[test]
fn test_animation_tick_scales_with_speed() {
    let mut state = FlashKraft::new();
    state.flash_speed_mb_s = 3.0; // low speed
    let _ = update(&mut state, Message::AnimationTick);

    // speed_multiplier = (3.0 / 20.0).clamp(0.15, 1.2) = 0.15
    let expected = 0.016 * 0.15;
    assert!(
        (state.animation_time - expected).abs() < 1e-6,
        "expected ~{}, got {}",
        expected,
        state.animation_time
    );
}

// ====================================================================
// DrivesRefreshed
// ====================================================================

#[test]
fn test_drives_refreshed_populates_drives() {
    let mut state = FlashKraft::new();
    assert!(state.available_drives.is_empty());

    let drives = vec![
        DriveInfo::new(
            "USB-A".to_string(),
            "/media/a".to_string(),
            16.0,
            "/dev/sdb".to_string(),
        ),
        DriveInfo::new(
            "USB-B".to_string(),
            "/media/b".to_string(),
            32.0,
            "/dev/sdc".to_string(),
        ),
    ];

    let _ = update(&mut state, Message::DrivesRefreshed(drives));

    assert_eq!(state.available_drives.len(), 2);
    assert_eq!(state.available_drives[0].name, "USB-A");
    assert_eq!(state.available_drives[1].name, "USB-B");
}

#[test]
fn test_drives_refreshed_clears_stale_selection() {
    let mut state = FlashKraft::new();
    state.selected_target = Some(DriveInfo::new(
        "Removed".into(),
        "/media/removed".into(),
        32.0,
        "/dev/sdb".into(),
    ));

    let _ = update(&mut state, Message::DrivesRefreshed(vec![]));

    assert!(state.selected_target.is_none());
}

#[test]
fn test_drives_refreshed_empty_clears_drives() {
    let mut state = FlashKraft::new();
    // Pre-populate with a drive
    state.available_drives = vec![DriveInfo::new(
        "Old".to_string(),
        "/media/old".to_string(),
        8.0,
        "/dev/sda".to_string(),
    )];

    let _ = update(&mut state, Message::DrivesRefreshed(vec![]));

    assert!(state.available_drives.is_empty());
}

// ====================================================================
// Status (stage floor logic)
// ====================================================================

#[test]
fn a_stage_change_sets_the_label_from_the_typed_stage() {
    use flashkraft_core::FlashStage;
    let mut state = isolated_state();

    let _ = update(&mut state, Message::StageChanged(FlashStage::Writing));
    assert_eq!(state.flash_stage, FlashStage::Writing.to_string());
    assert_eq!(state.flash_progress, None, "writing has not moved the bar");
}

#[test]
fn stages_after_the_write_complete_the_first_half() {
    use flashkraft_core::FlashStage;
    for stage in [
        FlashStage::Syncing,
        FlashStage::Rereading,
        FlashStage::Verifying,
    ] {
        let mut state = isolated_state();
        let _ = update(&mut state, Message::FlashProgressUpdate(0.9, 1, 1.0));
        let _ = update(&mut state, Message::StageChanged(stage.clone()));
        assert_eq!(state.flash_progress, Some(0.5), "{stage:?}");
        assert_eq!(state.flash_stage, stage.to_string());
    }
}

#[test]
fn a_log_line_is_kept_and_does_not_touch_the_stage() {
    let mut state = isolated_state();
    state.flash_stage = "Writing image to device…".to_string();

    let _ = update(&mut state, Message::Status("Warning — slow drive".into()));

    assert_eq!(state.flash_log_line, "Warning — slow drive");
    assert_eq!(state.flash_stage, "Writing image to device…");
}

#[test]
fn a_flash_that_ends_without_verdict_is_a_failure() {
    use flashkraft_core::MultiSummary;
    let mut state = isolated_state();
    state.flashing_active = true;
    state.flash_progress = Some(0.3);
    let _ = update(
        &mut state,
        Message::FlashFinished(MultiSummary {
            succeeded: vec![],
            failed: vec![("/dev/sdb".into(), "helper died".into())],
        }),
    );
    assert!(!state.flashing_active);
    assert_eq!(state.error_message.as_deref(), Some("helper died"));

    // After a normal verdict the closing summary changes nothing.
    let mut state = isolated_state();
    state.flashing_active = true;
    let _ = update(&mut state, Message::FlashCompleted(Ok(())));
    let _ = update(&mut state, Message::FlashFinished(MultiSummary::default()));
    assert!(state.is_flash_complete());
    assert!(state.error_message.is_none());
}

// ====================================================================
// ThemeChanged
// ====================================================================

#[test]
fn test_theme_changed_updates_theme() {
    let mut state = FlashKraft::new();
    // Force a known starting theme so the test is deterministic
    // regardless of what is saved in the real settings file.
    state.theme = iced::Theme::Dark;
    assert!(matches!(state.theme, iced::Theme::Dark));

    let _ = update(&mut state, Message::ThemeChanged(iced::Theme::Light));

    assert!(matches!(state.theme, iced::Theme::Light));
}

// ====================================================================
// OpenDeviceSelection / CloseDeviceSelection
// ====================================================================

#[test]
fn test_open_device_selection() {
    let mut state = FlashKraft::new();
    assert!(!state.device_selection_open);

    let _ = update(&mut state, Message::OpenDeviceSelection);

    assert!(state.device_selection_open);
}

#[test]
fn test_close_device_selection() {
    let mut state = FlashKraft::new();
    state.device_selection_open = true;

    let _ = update(&mut state, Message::CloseDeviceSelection);

    assert!(!state.device_selection_open);
}

// ========================================================================
// Multi-device flash
// ========================================================================

fn drive(name: &str, dev: &str) -> DriveInfo {
    DriveInfo::new(name.into(), format!("/media/{name}"), 16.0, dev.into())
}

fn state_with_image() -> FlashKraft {
    let mut state = isolated_state();
    state.selected_image = Some(ImageInfo {
        path: "/tmp/x.img".into(),
        name: "x.img".into(),
        size_mb: 10.0,
    });
    state
}

#[test]
fn marking_drives_toggles_and_enables_batch() {
    let mut state = state_with_image();
    let (a, b) = (drive("a", "/dev/sda"), drive("b", "/dev/sdb"));
    let _ = update(&mut state, Message::ToggleMarkTarget(a.clone()));
    assert!(!state.is_batch());
    let _ = update(&mut state, Message::ToggleMarkTarget(b));
    assert!(state.is_batch());
    assert!(state.is_ready_to_flash());
    let _ = update(&mut state, Message::ToggleMarkTarget(a));
    assert_eq!(state.marked_targets.len(), 1);
}

#[test]
fn unsafe_drives_cannot_be_marked() {
    let mut state = state_with_image();
    let mut sys = drive("sys", "/dev/sdz");
    sys.is_system = true;
    let _ = update(&mut state, Message::ToggleMarkTarget(sys));
    assert!(state.marked_targets.is_empty());
    assert!(state.error_message.is_some());
}

#[test]
fn flashing_two_marked_drives_creates_batch_state() {
    let mut state = state_with_image();
    for (n, d) in [("a", "/dev/sda"), ("b", "/dev/sdb")] {
        let _ = update(&mut state, Message::ToggleMarkTarget(drive(n, d)));
    }
    let _ = update(&mut state, Message::FlashClicked);
    assert!(state.confirm_open && !state.flashing_active);
    let _ = update(&mut state, Message::ConfirmFlash);
    assert!(state.flashing_active);
    assert_eq!(state.batch.as_ref().unwrap().targets.len(), 2);
}

#[test]
fn a_single_marked_drive_uses_the_single_flow() {
    let mut state = state_with_image();
    let _ = update(
        &mut state,
        Message::ToggleMarkTarget(drive("a", "/dev/sda")),
    );
    let _ = update(&mut state, Message::FlashClicked);
    let _ = update(&mut state, Message::ConfirmFlash);
    assert!(state.batch.is_none());
    assert_eq!(
        state.selected_target.as_ref().unwrap().device_path,
        "/dev/sda"
    );
}

#[test]
fn batch_updates_drive_progress_and_finish_with_failure_shows_error() {
    use flashkraft_core::{FlashUpdate, MultiSummary, MultiUpdate};
    let mut state = state_with_image();
    for (n, d) in [("a", "/dev/sda"), ("b", "/dev/sdb")] {
        let _ = update(&mut state, Message::ToggleMarkTarget(drive(n, d)));
    }
    let _ = update(&mut state, Message::FlashClicked);
    let _ = update(&mut state, Message::ConfirmFlash);
    let _ = update(
        &mut state,
        Message::BatchUpdate(MultiUpdate::Target {
            index: 0,
            device: "/dev/sda".into(),
            update: FlashUpdate::Progress {
                progress: 1.0,
                bytes_written: 1,
                speed_mb_s: 5.0,
            },
        }),
    );
    assert!(state.flash_progress.unwrap() > 0.0);
    let _ = update(
        &mut state,
        Message::BatchUpdate(MultiUpdate::Finished(MultiSummary {
            succeeded: vec!["/dev/sda".into()],
            failed: vec![("/dev/sdb".into(), "boom".into())],
        })),
    );
    assert!(!state.flashing_active);
    assert!(state.error_message.as_ref().unwrap().contains("1 of 2"));
    assert!(!state.is_flash_complete());
}

#[test]
fn batch_success_completes_and_cancel_clears_batch() {
    use flashkraft_core::{MultiSummary, MultiUpdate};
    let mut state = state_with_image();
    for (n, d) in [("a", "/dev/sda"), ("b", "/dev/sdb")] {
        let _ = update(&mut state, Message::ToggleMarkTarget(drive(n, d)));
    }
    let _ = update(&mut state, Message::FlashClicked);
    let _ = update(&mut state, Message::ConfirmFlash);
    let _ = update(
        &mut state,
        Message::BatchUpdate(MultiUpdate::Finished(MultiSummary {
            succeeded: vec!["/dev/sda".into(), "/dev/sdb".into()],
            failed: vec![],
        })),
    );
    assert!(state.is_flash_complete());

    // Cancelling a batch keeps its cards until the pipeline is done.
    let mut state = state_with_image();
    state.batch = Some(flashkraft_core::MultiState::new(&["x".into()]));
    state.flashing_active = true;
    let _ = update(&mut state, Message::CancelFlash);
    assert!(state.batch.is_some() && state.cancelling && state.flashing_active);
    let _ = update(
        &mut state,
        Message::BatchUpdate(MultiUpdate::Finished(MultiSummary {
            succeeded: vec![],
            failed: vec![("x".into(), "Flash operation cancelled by user".into())],
        })),
    );
    assert!(!state.flashing_active && !state.cancelling);
    assert!(
        state
            .error_message
            .as_ref()
            .unwrap()
            .starts_with("Cancelled.")
    );
}

#[test]
fn the_dialog_can_be_backed_out_of_and_revalidates_on_confirm() {
    let mut state = state_with_image();
    state.selected_target = Some(drive("a", "/dev/sda"));

    let _ = update(&mut state, Message::FlashClicked);
    assert!(state.confirm_open);
    let _ = update(&mut state, Message::CancelConfirm);
    assert!(!state.confirm_open && !state.flashing_active);

    // The drive turns out to be unsafe while the dialog is open.
    let _ = update(&mut state, Message::FlashClicked);
    state.selected_target.as_mut().unwrap().is_system = true;
    let _ = update(&mut state, Message::ConfirmFlash);
    assert!(!state.flashing_active, "nothing may start");
    assert!(state.error_message.is_some());
    assert!(!state.confirm_open);
}

#[test]
fn a_packed_image_is_refused_and_the_previous_one_kept() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.img");
    std::fs::write(&good, [0u8; 2048]).unwrap();
    let packed = dir.path().join("vm.qcow2");
    std::fs::write(&packed, b"QFI\xfb\0\0\0\x03").unwrap();

    let mut state = isolated_state();
    let _ = update(&mut state, Message::ImageSelected(Some(good.clone())));
    assert_eq!(state.selected_image.as_ref().unwrap().path, good);
    assert!(state.image_warning.is_none());

    let _ = update(&mut state, Message::ImageSelected(Some(packed)));
    assert_eq!(state.selected_image.as_ref().unwrap().path, good, "kept");
    assert!(state.error_message.as_ref().unwrap().contains("qcow2"));
}

#[test]
fn an_iso_without_partition_table_is_selected_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("win.iso");
    let mut data = vec![0u8; 0x9000];
    data[0x8001..0x8006].copy_from_slice(b"CD001");
    std::fs::write(&iso, data).unwrap();

    let mut state = isolated_state();
    let _ = update(&mut state, Message::ImageSelected(Some(iso)));
    assert!(state.selected_image.is_some());
    assert!(
        state
            .image_warning
            .as_ref()
            .unwrap()
            .contains("partition table")
    );
    assert!(state.error_message.is_none());
}

/// A drive that was written stays in the history even when another
/// drive of the same batch failed.
#[test]
fn a_partly_failed_batch_still_records_the_drives_that_were_written() {
    use flashkraft_core::{MultiSummary, MultiUpdate};
    let dir = tempfile::tempdir().unwrap();
    let mut state = state_with_image();
    state.storage = Some(crate::core::storage::Storage::in_dir(dir.path()).unwrap());
    for (n, d) in [("a", "/dev/sda"), ("b", "/dev/sdb")] {
        let _ = update(&mut state, Message::ToggleMarkTarget(drive(n, d)));
    }
    let _ = update(&mut state, Message::FlashClicked);
    let _ = update(&mut state, Message::ConfirmFlash);
    let _ = update(
        &mut state,
        Message::BatchUpdate(MultiUpdate::Finished(MultiSummary {
            succeeded: vec!["/dev/sda".into()],
            failed: vec![("/dev/sdb".into(), "boom".into())],
        })),
    );
    let history = state.storage.as_ref().unwrap().flash_history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].drive_label, "a (16.0 GB)");
    assert!(state.error_message.as_ref().unwrap().contains("1 of 2"));
}

/// A state that never touches the real `~/.config/flashkraft/gui-settings.json`
/// (zoom persists `ui_scale`; parallel tests would race and pollute the user's file).
fn isolated_state() -> FlashKraft {
    let mut state = FlashKraft::new();
    state.storage = None;
    state.ui_scale = 1.0;
    state
}

#[test]
fn test_toggle_about_opens_and_closes_and_closes_settings() {
    let mut state = isolated_state();
    state.show_settings = true;

    let _ = update(&mut state, Message::ToggleAbout);
    assert!(state.show_about);
    assert!(!state.show_settings, "opening About should close Settings");

    let _ = update(&mut state, Message::ToggleAbout);
    assert!(!state.show_about);
}

#[test]
fn test_toggle_settings_opens_and_closes_and_closes_about() {
    let mut state = isolated_state();
    state.show_about = true;

    let _ = update(&mut state, Message::ToggleSettings);
    assert!(state.show_settings);
    assert!(!state.show_about, "opening Settings should close About");

    let _ = update(&mut state, Message::ToggleSettings);
    assert!(!state.show_settings);
}

#[test]
fn test_zoom_in_out_reset_clamp_and_step() {
    let mut state = isolated_state();
    assert_eq!(state.ui_scale, 1.0);

    let _ = update(&mut state, Message::ZoomIn);
    assert!((state.ui_scale - 1.1).abs() < 1e-6, "{}", state.ui_scale);

    let _ = update(&mut state, Message::ZoomOut);
    let _ = update(&mut state, Message::ZoomOut);
    assert!((state.ui_scale - 0.9).abs() < 1e-6, "{}", state.ui_scale);

    let _ = update(&mut state, Message::ZoomReset);
    assert_eq!(state.ui_scale, 1.0);

    // Clamp at the top.
    for _ in 0..20 {
        let _ = update(&mut state, Message::ZoomIn);
    }
    assert_eq!(state.ui_scale, 2.0);

    // Clamp at the bottom.
    for _ in 0..40 {
        let _ = update(&mut state, Message::ZoomOut);
    }
    assert_eq!(state.ui_scale, 0.5);
}

#[test]
fn test_noop_does_nothing() {
    let mut state = isolated_state();
    let before = state.ui_scale;
    let _ = update(&mut state, Message::Noop);
    assert_eq!(state.ui_scale, before);
}

// ── flash from a URL ─────────────────────────────────────────────────────────

mod download {
    use super::*;
    use flashkraft_core::download::{CANCELLED_MSG, DownloadState, DownloadUpdate};
    use std::sync::atomic::Ordering;

    fn downloading() -> FlashKraft {
        let mut state = isolated_state();
        state.url_input = "https://example.org/os.img".into();
        state.download = Some(DownloadState::new(&state.url_input));
        state
    }

    #[test]
    fn only_a_url_starts_a_download() {
        let mut state = isolated_state();
        for not_a_url in ["", "/home/me/a.iso", "ftp://example.org/a.iso"] {
            state.url_input = not_a_url.into();
            let _ = update(&mut state, Message::DownloadClicked);
            assert!(state.download.is_none(), "{not_a_url:?}");
            assert!(state.error_message.is_some());
        }
        assert_eq!(state.download_run_id, 0);
    }

    #[test]
    fn a_url_starts_a_download_with_a_fresh_identity() {
        let mut state = isolated_state();
        state.error_message = Some("old".into());
        state.url_input = "  https://example.org/pub/debian.iso  ".into();
        let _ = update(&mut state, Message::DownloadClicked);

        // (No download directory on this machine: the only other outcome.)
        let Some(download) = &state.download else {
            assert!(
                state
                    .error_message
                    .as_ref()
                    .unwrap()
                    .contains("FLASHKRAFT_DOWNLOAD_DIR")
            );
            return;
        };
        assert_eq!(download.name, "debian.iso");
        assert_eq!(state.download_url, "https://example.org/pub/debian.iso");
        assert_eq!(state.download_run_id, 1);
        assert!(state.error_message.is_none());
        assert!(!state.download_cancel.load(Ordering::SeqCst));

        // A second click while it runs changes nothing.
        let _ = update(&mut state, Message::DownloadClicked);
        assert_eq!(state.download_run_id, 1);
    }

    #[test]
    fn the_field_is_locked_while_its_download_runs() {
        let mut state = isolated_state();
        let _ = update(&mut state, Message::UrlInputChanged("https://a".into()));
        assert_eq!(state.url_input, "https://a");

        let mut state = downloading();
        let _ = update(&mut state, Message::UrlInputChanged("other".into()));
        assert_eq!(state.url_input, "https://example.org/os.img");
    }

    #[test]
    fn progress_and_log_lines_are_folded_in() {
        let mut state = downloading();
        let _ = update(
            &mut state,
            Message::DownloadUpdate(DownloadUpdate::Progress {
                bytes: 1,
                total: Some(4),
                speed_mb_s: 2.0,
            }),
        );
        let _ = update(
            &mut state,
            Message::DownloadUpdate(DownloadUpdate::Message("checksum found".into())),
        );
        let download = state.download.as_ref().unwrap();
        assert_eq!(download.fraction(), Some(0.25));
        assert_eq!(download.message, "checksum found");
    }

    #[test]
    fn a_finished_download_is_selected_like_a_picked_file() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("os.img");
        std::fs::write(&image, [0u8; 4096]).unwrap();
        let mut state = downloading();

        let _ = update(
            &mut state,
            Message::DownloadUpdate(DownloadUpdate::Done(image.clone())),
        );

        assert!(state.download.is_none());
        assert_eq!(state.selected_image.as_ref().unwrap().path, image);
        assert!(state.url_input.is_empty(), "the field is free again");
        assert!(state.error_message.is_none());
    }

    #[test]
    fn a_downloaded_container_is_refused_like_a_picked_one() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("vm.qcow2");
        std::fs::write(&image, b"QFI\xfb\0\0\0\x03").unwrap();
        let mut state = downloading();
        let _ = update(
            &mut state,
            Message::DownloadUpdate(DownloadUpdate::Done(image)),
        );
        assert!(state.selected_image.is_none());
        assert!(state.error_message.as_ref().unwrap().contains("qcow2"));
    }

    #[test]
    fn a_failure_is_shown_and_a_cancel_is_not() {
        let mut state = downloading();
        let _ = update(
            &mut state,
            Message::DownloadUpdate(DownloadUpdate::Failed("the server answered 404".into())),
        );
        assert!(state.download.is_none());
        assert!(state.error_message.as_ref().unwrap().contains("404"));

        let mut state = downloading();
        let _ = update(&mut state, Message::CancelDownload);
        assert!(state.download_cancel.load(Ordering::SeqCst));
        assert!(state.download.is_some(), "shown until it has stopped");
        let _ = update(
            &mut state,
            Message::DownloadUpdate(DownloadUpdate::Failed(CANCELLED_MSG.into())),
        );
        assert!(state.download.is_none());
        assert!(state.error_message.is_none());
        assert_eq!(
            state.url_input, "https://example.org/os.img",
            "kept, to continue later"
        );
    }
}

// ── drive tools ──────────────────────────────────────────────────────────────

mod drive_tools {
    use super::*;
    use crate::core::tools::ToolKind;
    use flashkraft_core::drive_tools::{CANCELLED_MSG, ToolRequest, ToolUpdate};
    use std::sync::atomic::Ordering;

    /// A state with the panel open and two sticks and a system disk listed.
    fn open() -> FlashKraft {
        let mut state = isolated_state();
        let mut system = drive("Internal", "/dev/sda");
        system.is_system = true;
        state.available_drives = vec![
            system,
            drive("Ultra", "/dev/sdb"),
            drive("Cruzer", "/dev/sdc"),
        ];
        let _ = update(&mut state, Message::ToggleTools);
        state
    }

    fn tools(state: &FlashKraft) -> &crate::core::tools::ToolsUi {
        state.tools.as_ref().expect("the panel is open")
    }

    /// Choose a drive and a tool, review and run.
    fn run(state: &mut FlashKraft, device: &str, kind: ToolKind) {
        let _ = update(state, Message::ToolsDrive(device.into()));
        let _ = update(state, Message::ToolsKind(kind));
        let _ = update(state, Message::ToolsReview);
        let _ = update(state, Message::ToolsRun);
    }

    #[test]
    fn the_panel_opens_and_closes_and_pushes_the_others_aside() {
        let mut state = isolated_state();
        state.show_settings = true;
        let _ = update(&mut state, Message::ToggleTools);
        assert!(state.tools.is_some() && !state.show_settings);
        let _ = update(&mut state, Message::ToggleTools);
        assert!(state.tools.is_none());

        // Not while a flash runs.
        state.flashing_active = true;
        state.flash_progress = Some(0.1);
        let _ = update(&mut state, Message::ToggleTools);
        assert!(state.tools.is_none());
    }

    #[test]
    fn choosing_a_drive_suggests_a_backup_file_and_clears_a_clashing_target() {
        let mut state = open();
        let _ = update(&mut state, Message::ToolsTarget("/dev/sdb".into()));
        let _ = update(&mut state, Message::ToolsDrive("/dev/sdb".into()));
        assert!(tools(&state).dest.ends_with("flashkraft-sdb.img.zst"));
        assert_eq!(
            tools(&state).target,
            None,
            "a drive is not cloned onto itself"
        );

        // What the user typed is kept when another drive is chosen.
        let _ = update(&mut state, Message::ToolsDest("/data/mine.img".into()));
        let _ = update(&mut state, Message::ToolsDrive("/dev/sdc".into()));
        assert_eq!(tools(&state).dest, "/data/mine.img");
    }

    #[test]
    fn a_request_is_reviewed_before_it_runs() {
        let mut state = open();
        let _ = update(&mut state, Message::ToolsDrive("/dev/sdb".into()));
        let _ = update(&mut state, Message::ToolsKind(ToolKind::Format));
        let _ = update(&mut state, Message::ToolsLabel("DATA".into()));

        // Run without a review does nothing.
        let _ = update(&mut state, Message::ToolsRun);
        assert!(tools(&state).run.is_none());

        let _ = update(&mut state, Message::ToolsReview);
        assert_eq!(
            tools(&state).review,
            Some(ToolRequest::Format {
                device: "/dev/sdb".into(),
                label: "DATA".into()
            })
        );
        // Back to the form: nothing ran, the form is as it was.
        let _ = update(&mut state, Message::ToolsBack);
        assert!(tools(&state).review.is_none() && tools(&state).run.is_none());
        assert_eq!(tools(&state).label, "DATA");

        let _ = update(&mut state, Message::ToolsReview);
        let _ = update(&mut state, Message::ToolsRun);
        assert!(tools(&state).is_busy());
        assert_eq!(tools(&state).run_id, 1);
    }

    #[test]
    fn what_may_not_run_is_refused_at_the_review() {
        let mut state = open();
        let _ = update(&mut state, Message::ToolsDrive("/dev/sda".into()));
        let _ = update(&mut state, Message::ToolsKind(ToolKind::Check));
        let _ = update(&mut state, Message::ToolsReview);
        assert!(tools(&state).review.is_none());
        assert!(
            tools(&state)
                .refusal
                .as_ref()
                .unwrap()
                .contains("system drive")
        );
        let _ = update(&mut state, Message::ToolsRun);
        assert!(tools(&state).run.is_none());

        // Changing the form takes the old complaint away.
        let _ = update(&mut state, Message::ToolsKind(ToolKind::Backup));
        assert!(tools(&state).refusal.is_none());
    }

    #[test]
    fn a_running_tool_keeps_its_panel_and_waits_for_its_end_after_stop() {
        let mut state = open();
        run(&mut state, "/dev/sdb", ToolKind::Check);
        assert!(tools(&state).is_busy());

        // Neither closing nor "back" gets rid of a tool at work.
        let _ = update(&mut state, Message::ToggleTools);
        let _ = update(&mut state, Message::ToolsBack);
        assert!(state.tools.is_some() && tools(&state).is_busy());

        let _ = update(&mut state, Message::ToolsStop);
        assert!(tools(&state).cancel.load(Ordering::SeqCst));
        assert!(tools(&state).is_busy(), "until the tool says it stopped");
        let _ = update(
            &mut state,
            Message::ToolsUpdate(ToolUpdate::Stage("Syncing".into())),
        );
        assert_eq!(tools(&state).run.as_ref().unwrap().stage, "Stopping…");

        let _ = update(
            &mut state,
            Message::ToolsUpdate(ToolUpdate::Failed(CANCELLED_MSG.into())),
        );
        assert!(!tools(&state).is_busy());
        assert!(tools(&state).running.is_none(), "the stream ends");
    }

    #[test]
    fn progress_and_the_verdict_are_shown_and_ok_returns_to_the_form() {
        let mut state = open();
        run(&mut state, "/dev/sdb", ToolKind::Check);
        let _ = update(
            &mut state,
            Message::ToolsUpdate(ToolUpdate::Progress {
                fraction: 0.5,
                speed_mb_s: 3.0,
            }),
        );
        assert_eq!(tools(&state).run.as_ref().unwrap().fraction, 0.5);
        let _ = update(
            &mut state,
            Message::ToolsUpdate(ToolUpdate::Done("genuine".into())),
        );
        assert_eq!(
            tools(&state).run.as_ref().unwrap().verdict,
            Some(Ok("genuine".into()))
        );

        let _ = update(&mut state, Message::ToolsBack);
        assert!(tools(&state).run.is_none(), "back at the form");
        assert_eq!(
            tools(&state).drive.as_deref(),
            Some("/dev/sdb"),
            "the choice stays"
        );
        // Now the panel can be closed.
        let _ = update(&mut state, Message::ToggleTools);
        assert!(state.tools.is_none());
    }

    #[test]
    fn tool_messages_without_a_panel_do_nothing() {
        let mut state = isolated_state();
        for message in [
            Message::ToolsDrive("/dev/sdb".into()),
            Message::ToolsKind(ToolKind::Format),
            Message::ToolsReview,
            Message::ToolsRun,
            Message::ToolsStop,
            Message::ToolsBack,
            Message::ToolsUpdate(ToolUpdate::Done("x".into())),
        ] {
            let _ = update(&mut state, message);
        }
        assert!(state.tools.is_none());
    }
}
