//! Unit tests of [`super`] (`state.rs`).

use super::*;
use tokio::sync::mpsc;

// ── Update checker ───────────────────────────────────────────────────────

#[test]
fn should_check_for_update_true_when_never_checked() {
    let app = App::new();
    assert!(app.should_check_for_update());
}

#[test]
fn poll_update_check_sets_banner_when_update_available() {
    let mut app = App::new();
    let (tx, rx) = mpsc::unbounded_channel::<Option<String>>();
    app.update_check_rx = Some(rx);
    tx.send(Some("9.9.9".to_string())).unwrap();

    app.poll_update_check();

    let banner = app.update_banner.as_ref().expect("banner should be set");
    assert_eq!(banner.latest_version, "9.9.9");
    assert!(
        app.update_check_rx.is_none(),
        "one-shot check should not be re-armed"
    );
}

#[test]
fn poll_update_check_leaves_banner_unset_when_up_to_date() {
    let mut app = App::new();
    let (tx, rx) = mpsc::unbounded_channel::<Option<String>>();
    app.update_check_rx = Some(rx);
    tx.send(None).unwrap();

    app.poll_update_check();

    assert!(app.update_banner.is_none());
}

#[test]
fn poll_update_banner_expiry_clears_stale_banner() {
    let mut app = App::new();
    app.update_banner = Some(UpdateBanner {
        latest_version: "9.9.9".to_string(),
        shown_at: std::time::Instant::now()
            - UPDATE_BANNER_DURATION
            - std::time::Duration::from_secs(1),
    });

    app.poll_update_banner_expiry();

    assert!(app.update_banner.is_none());
}

#[test]
fn poll_update_banner_expiry_keeps_fresh_banner() {
    let mut app = App::new();
    app.update_banner = Some(UpdateBanner {
        latest_version: "9.9.9".to_string(),
        shown_at: std::time::Instant::now(),
    });

    app.poll_update_banner_expiry();

    assert!(app.update_banner.is_some());
}

// ── Test helpers ─────────────────────────────────────────────────────────

/// Create a test drive with the given flags.
fn make_drive(name: &str, device: &str, system: bool, ro: bool) -> DriveInfo {
    DriveInfo::with_constraints(
        name.into(),
        format!("/media/{name}"),
        16.0,
        device.into(),
        system,
        ro,
    )
}

/// Create a test ImageInfo with a known size.
fn make_image(size_mb: f64) -> ImageInfo {
    ImageInfo {
        path: PathBuf::from("/tmp/test_image.img"),
        name: "test_image.img".into(),
        size_mb,
    }
}

// ── Initial state ─────────────────────────────────────────────────────────

#[test]
fn test_new_initial_state() {
    let app = App::new();
    assert_eq!(app.screen, AppScreen::SelectImage);
    assert_eq!(app.input_mode, InputMode::Editing);
    assert!(app.image_input.is_empty());
    assert_eq!(app.image_cursor, 0);
    assert!(app.available_drives.is_empty());
    assert!(app.selected_image.is_none());
    assert!(app.selected_drive.is_none());
    assert!(!app.should_quit);
    assert_eq!(app.flash_progress, 0.0);
    assert_eq!(app.flash_bytes, 0);
    assert_eq!(app.flash_speed, 0.0);
    assert!(app.flash_log.is_empty());
    assert_eq!(app.tick_count, 0);
    assert!(app.error_message.is_empty());
    assert!(app.usb_contents.is_empty());
    assert_eq!(app.contents_scroll, 0);
    assert!(!app.drives_loading);
}

#[test]
fn test_default_equals_new() {
    let a = App::new();
    let b = App::default();
    // Both should be in the same initial screen
    assert_eq!(a.screen, b.screen);
    assert_eq!(a.input_mode, b.input_mode);
    assert_eq!(a.image_input, b.image_input);
}

// ── Image text field ──────────────────────────────────────────────────────

#[test]
fn test_image_insert_appends_and_advances_cursor() {
    let mut app = App::new();
    app.image_insert('h');
    app.image_insert('i');
    assert_eq!(app.image_input, "hi");
    assert_eq!(app.image_cursor, 2);
}

#[test]
fn test_image_insert_at_middle_position() {
    let mut app = App::new();
    for c in "abcd".chars() {
        app.image_insert(c);
    }
    // Move cursor to position 2 (between 'b' and 'c')
    app.image_cursor = 2;
    app.image_insert('X');
    assert_eq!(app.image_input, "abXcd");
    assert_eq!(app.image_cursor, 3);
}

#[test]
fn test_image_insert_unicode_chars() {
    let mut app = App::new();
    app.image_insert('\u{2192}');
    app.image_insert('\u{221e}');
    assert_eq!(app.image_input, "\u{2192}\u{221e}");
    assert_eq!(app.image_cursor, 2);
}

#[test]
fn test_image_backspace_deletes_previous_char() {
    let mut app = App::new();
    for c in "hello".chars() {
        app.image_insert(c);
    }
    app.image_backspace();
    assert_eq!(app.image_input, "hell");
    assert_eq!(app.image_cursor, 4);
}

#[test]
fn test_image_backspace_at_start_is_noop() {
    let mut app = App::new();
    app.image_insert('a');
    app.image_cursor = 0;
    app.image_backspace();
    // Nothing deleted, cursor stays at 0
    assert_eq!(app.image_input, "a");
    assert_eq!(app.image_cursor, 0);
}

#[test]
fn test_image_backspace_empty_string_is_noop() {
    let mut app = App::new();
    app.image_backspace(); // should not panic
    assert!(app.image_input.is_empty());
    assert_eq!(app.image_cursor, 0);
}

#[test]
fn test_image_cursor_left_clamps_at_zero() {
    let mut app = App::new();
    app.image_cursor_left(); // already 0 — no-op
    assert_eq!(app.image_cursor, 0);
}

#[test]
fn test_image_cursor_left_decrements() {
    let mut app = App::new();
    for c in "abc".chars() {
        app.image_insert(c);
    }
    app.image_cursor_left();
    assert_eq!(app.image_cursor, 2);
}

#[test]
fn test_image_cursor_right_clamps_at_end() {
    let mut app = App::new();
    for c in "abc".chars() {
        app.image_insert(c);
    }
    // Cursor is already at end (3)
    app.image_cursor_right();
    assert_eq!(app.image_cursor, 3);
}

#[test]
fn test_image_cursor_right_increments() {
    let mut app = App::new();
    for c in "abc".chars() {
        app.image_insert(c);
    }
    app.image_cursor = 0;
    app.image_cursor_right();
    assert_eq!(app.image_cursor, 1);
}

#[test]
fn test_image_cursor_full_left_right_round_trip() {
    let mut app = App::new();
    let text = "/home/user/ubuntu.iso";
    for c in text.chars() {
        app.image_insert(c);
    }
    let end = text.chars().count();
    assert_eq!(app.image_cursor, end);

    // Move all the way left
    for _ in 0..end {
        app.image_cursor_left();
    }
    assert_eq!(app.image_cursor, 0);

    // Move all the way right
    for _ in 0..end {
        app.image_cursor_right();
    }
    assert_eq!(app.image_cursor, end);
}

// ── confirm_image ─────────────────────────────────────────────────────────

#[test]
fn test_confirm_image_nonexistent_file_returns_err() {
    let mut app = App::new();
    app.image_input = "/nonexistent/path/does_not_exist.iso".into();
    let result = app.confirm_image();
    assert!(result.is_err(), "expected Err for missing file");
    let msg = result.unwrap_err();
    assert!(
        msg.contains("not found") || msg.contains("Not a file") || msg.contains("File"),
        "error should mention the file: {msg}"
    );
    // Screen must not have advanced
    assert_eq!(app.screen, AppScreen::SelectImage);
    assert!(app.selected_image.is_none());
}

#[test]
fn test_confirm_image_real_file_advances_screen() {
    use std::io::Write;
    let path = std::env::temp_dir().join("fk_test_confirm_image.img");
    {
        let mut f = std::fs::File::create(&path).expect("create temp");
        f.write_all(&[0xABu8; 2048]).expect("write");
    }

    let mut app = App::new();
    app.image_input = path.to_string_lossy().into();
    let result = app.confirm_image();
    let _ = std::fs::remove_file(&path);

    assert!(
        result.is_ok(),
        "expected Ok for real file, got: {:?}",
        result
    );
    assert_eq!(app.screen, AppScreen::SelectDrive);
    assert_eq!(app.input_mode, InputMode::Normal);
    let img = app.selected_image.expect("image should be set");
    assert_eq!(img.name, "fk_test_confirm_image.img");
    assert!(img.size_mb > 0.0);
}

#[test]
fn test_confirm_image_directory_returns_err() {
    let mut app = App::new();
    app.image_input = std::env::temp_dir().to_string_lossy().into();
    let result = app.confirm_image();
    assert!(result.is_err(), "expected Err for directory path");
    assert_eq!(app.screen, AppScreen::SelectImage);
}

// ── Drive navigation ──────────────────────────────────────────────────────

#[test]
fn test_drive_up_clamps_at_zero() {
    let mut app = App::new();
    app.available_drives = vec![
        make_drive("d0", "/dev/sdb", false, false),
        make_drive("d1", "/dev/sdc", false, false),
    ];
    app.drive_cursor = 0;
    app.drive_up(); // should clamp
    assert_eq!(app.drive_cursor, 0);
}

#[test]
fn test_drive_down_increments() {
    let mut app = App::new();
    app.available_drives = vec![
        make_drive("d0", "/dev/sdb", false, false),
        make_drive("d1", "/dev/sdc", false, false),
        make_drive("d2", "/dev/sdd", false, false),
    ];
    app.drive_down();
    assert_eq!(app.drive_cursor, 1);
    app.drive_down();
    assert_eq!(app.drive_cursor, 2);
}

#[test]
fn test_drive_down_clamps_at_last() {
    let mut app = App::new();
    app.available_drives = vec![
        make_drive("d0", "/dev/sdb", false, false),
        make_drive("d1", "/dev/sdc", false, false),
    ];
    app.drive_cursor = 1; // already at last
    app.drive_down();
    assert_eq!(app.drive_cursor, 1);
}

#[test]
fn test_drive_up_decrements() {
    let mut app = App::new();
    app.available_drives = vec![
        make_drive("d0", "/dev/sdb", false, false),
        make_drive("d1", "/dev/sdc", false, false),
    ];
    app.drive_cursor = 1;
    app.drive_up();
    assert_eq!(app.drive_cursor, 0);
}

#[test]
fn test_drive_navigation_on_empty_list() {
    let mut app = App::new();
    app.drive_up(); // should not panic
    app.drive_down(); // should not panic
    assert_eq!(app.drive_cursor, 0);
}

// ── confirm_drive ─────────────────────────────────────────────────────────

#[test]
fn test_confirm_drive_ok_advances_to_drive_info() {
    let mut app = App::new();
    app.screen = AppScreen::SelectDrive;
    app.available_drives = vec![make_drive("usb0", "/dev/sdb", false, false)];
    app.drive_cursor = 0;

    let result = app.confirm_drive();
    assert!(result.is_ok());
    assert_eq!(app.screen, AppScreen::DriveInfo);
    let drive = app.selected_drive.expect("drive should be set");
    assert_eq!(drive.name, "usb0");
    assert_eq!(drive.device_path, "/dev/sdb");
}

#[test]
fn test_confirm_drive_system_drive_rejected() {
    let mut app = App::new();
    app.screen = AppScreen::SelectDrive;
    app.available_drives = vec![make_drive("sysdrv", "/dev/sda", true, false)];
    app.drive_cursor = 0;

    let result = app.confirm_drive();
    assert!(result.is_err());
    let msg = result.unwrap_err();
    assert!(
        msg.contains("system") || msg.contains("sysdrv"),
        "error should mention system: {msg}"
    );
    assert_eq!(app.screen, AppScreen::SelectDrive);
    assert!(app.selected_drive.is_none());
}

#[test]
fn test_confirm_drive_readonly_rejected() {
    let mut app = App::new();
    app.screen = AppScreen::SelectDrive;
    app.available_drives = vec![make_drive("ro_usb", "/dev/sdb", false, true)];
    app.drive_cursor = 0;

    let result = app.confirm_drive();
    assert!(result.is_err());
    let msg = result.unwrap_err();
    assert!(
        msg.contains("read-only") || msg.contains("ro_usb"),
        "error should mention read-only: {msg}"
    );
}

#[test]
fn test_confirm_drive_rejects_undersized_target() {
    let mut app = App::new();
    app.selected_image = Some(make_image(2048.0));
    app.available_drives = vec![make_drive("tiny", "/dev/sdb", false, false)];
    app.available_drives[0].size_gb = 1.0;

    let result = app.confirm_drive();
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("too small"));
    assert!(app.selected_drive.is_none());
}

#[test]
fn test_confirm_drive_empty_list_returns_err() {
    let mut app = App::new();
    app.screen = AppScreen::SelectDrive;
    // no drives
    let result = app.confirm_drive();
    assert!(result.is_err());
    assert!(app.selected_drive.is_none());
}

#[test]
fn test_confirm_drive_cursor_out_of_bounds_returns_err() {
    let mut app = App::new();
    app.screen = AppScreen::SelectDrive;
    app.available_drives = vec![make_drive("usb0", "/dev/sdb", false, false)];
    app.drive_cursor = 99; // out of bounds

    let result = app.confirm_drive();
    assert!(result.is_err());
}

// ── Screen transitions ────────────────────────────────────────────────────

#[test]
fn test_advance_to_confirm() {
    let mut app = App::new();
    app.screen = AppScreen::DriveInfo;
    app.advance_to_confirm();
    assert_eq!(app.screen, AppScreen::ConfirmFlash);
}

#[test]
fn test_go_back_confirm_flash_to_drive_info() {
    let mut app = App::new();
    app.screen = AppScreen::ConfirmFlash;
    app.go_back();
    assert_eq!(app.screen, AppScreen::DriveInfo);
}

#[test]
fn test_go_back_drive_info_to_select_drive() {
    let mut app = App::new();
    app.screen = AppScreen::DriveInfo;
    app.go_back();
    assert_eq!(app.screen, AppScreen::SelectDrive);
}

#[test]
fn test_go_back_select_drive_to_select_image_and_editing() {
    let mut app = App::new();
    app.screen = AppScreen::SelectDrive;
    app.input_mode = InputMode::Normal;
    app.go_back();
    assert_eq!(app.screen, AppScreen::SelectImage);
    assert_eq!(
        app.input_mode,
        InputMode::Editing,
        "go_back from SelectDrive should re-enable editing mode"
    );
}

#[test]
fn test_go_back_is_noop_from_flashing() {
    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.go_back();
    assert_eq!(app.screen, AppScreen::Flashing);
}

#[test]
fn test_go_back_is_noop_from_complete() {
    let mut app = App::new();
    app.screen = AppScreen::Complete;
    app.go_back();
    assert_eq!(app.screen, AppScreen::Complete);
}

#[test]
fn test_go_back_is_noop_from_error() {
    let mut app = App::new();
    app.screen = AppScreen::Error;
    app.go_back();
    assert_eq!(app.screen, AppScreen::Error);
}

#[test]
fn test_go_back_is_noop_from_select_image() {
    let mut app = App::new();
    app.screen = AppScreen::SelectImage;
    app.go_back();
    assert_eq!(app.screen, AppScreen::SelectImage);
}

// ── Flash event handling ──────────────────────────────────────────────────

#[test]
fn test_apply_flash_event_progress_updates_fields() {
    let mut app = App::new();
    app.apply_flash_event(FlashEvent::Progress {
        progress: 0.42,
        bytes_written: 1_048_576,
        speed_mb_s: 28.5,
    });
    assert!((app.flash_progress - 0.42 * 0.5).abs() < 1e-5);
    assert!((app.flash_write - 0.42).abs() < 1e-5);
    assert_eq!(app.flash_bytes, 1_048_576);
    assert_eq!(app.flash_speed, 28.5);
}

#[test]
fn test_apply_flash_event_progress_overwrites_previous() {
    let mut app = App::new();
    app.apply_flash_event(FlashEvent::Progress {
        progress: 0.2,
        bytes_written: 512,
        speed_mb_s: 10.0,
    });
    app.apply_flash_event(FlashEvent::Progress {
        progress: 0.7,
        bytes_written: 2048,
        speed_mb_s: 35.0,
    });
    assert!((app.flash_progress - 0.7 * 0.5).abs() < 1e-5);
    assert_eq!(app.flash_bytes, 2048);
    assert_eq!(app.flash_speed, 35.0);
}

#[test]
fn test_apply_flash_event_stage_sets_label_and_logs() {
    let mut app = App::new();
    app.apply_flash_event(FlashEvent::Stage(flashkraft_core::FlashStage::Writing));
    assert_eq!(app.flash_stage, "Writing image to device\u{2026}");
    assert!(
        app.flash_log
            .iter()
            .any(|line| line == "Writing image to device\u{2026}")
    );
}

#[test]
fn test_apply_flash_event_log_appends_to_log() {
    let mut app = App::new();
    app.apply_flash_event(FlashEvent::Message("SHA-256 verified \u{2713}".to_string()));
    assert!(
        app.flash_log
            .iter()
            .any(|line| line == "SHA-256 verified \u{2713}")
    );
}

#[test]
fn test_apply_flash_event_multiple_logs_accumulate() {
    let mut app = App::new();
    for i in 0..5 {
        app.apply_flash_event(FlashEvent::Message(format!("log {i}")));
    }
    assert_eq!(app.flash_log.len(), 5);
}

#[test]
fn test_apply_flash_event_completed_sets_full_progress_and_screen() {
    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.flash_progress = 0.9;
    app.apply_flash_event(FlashEvent::Completed);
    assert_eq!(app.flash_progress, 1.0);
    assert_eq!(app.screen, AppScreen::Complete);
    // A completion message should have been logged
    assert!(!app.flash_log.is_empty());
    assert!(
        app.flash_log
            .iter()
            .any(|l| l.contains("complet") || l.contains("success"))
    );
}

#[test]
fn test_apply_flash_event_failed_sets_error_screen() {
    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.apply_flash_event(FlashEvent::Failed("Write failed: I/O error".to_string()));
    assert_eq!(app.screen, AppScreen::Error);
    assert_eq!(app.error_message, "Write failed: I/O error");
}

// ── push_log capacity ─────────────────────────────────────────────────────

#[test]
fn test_push_log_enforces_max_capacity() {
    let mut app = App::new();
    // Push more than MAX_LOG (200) entries via apply_flash_event
    for i in 0..250 {
        app.apply_flash_event(FlashEvent::Message(format!("log line {i}")));
    }
    assert!(
        app.flash_log.len() <= 200,
        "log should be capped at 200, got {}",
        app.flash_log.len()
    );
    // The most recent entry must be retained
    assert_eq!(
        app.flash_log.last().unwrap(),
        "log line 249",
        "most-recent log entry must be at the tail"
    );
}

#[test]
fn test_push_log_exactly_at_limit_does_not_trim() {
    let mut app = App::new();
    for i in 0..200 {
        app.apply_flash_event(FlashEvent::Message(format!("entry {i}")));
    }
    assert_eq!(app.flash_log.len(), 200);
}

// ── Channel polling ───────────────────────────────────────────────────────

#[test]
fn test_poll_drives_applies_result_and_clears_loading() {
    let (tx, rx) = mpsc::unbounded_channel::<Vec<DriveInfo>>();
    let drives = vec![
        make_drive("sdb", "/dev/sdb", false, false),
        make_drive("sdc", "/dev/sdc", false, false),
    ];
    tx.send(drives).unwrap();

    let mut app = App::new();
    app.drives_loading = true;
    app.drives_rx = Some(rx);

    app.poll_drives();

    assert_eq!(app.available_drives.len(), 2);
    assert!(!app.drives_loading, "loading flag should be cleared");
    assert_eq!(app.drive_cursor, 0, "cursor should reset");
    assert!(
        app.drives_rx.is_none(),
        "one-shot channel should be consumed"
    );
}

#[test]
fn test_poll_drives_keeps_receiver_when_channel_empty() {
    let (_tx, rx) = mpsc::unbounded_channel::<Vec<DriveInfo>>();

    let mut app = App::new();
    app.drives_loading = true;
    app.drives_rx = Some(rx);

    app.poll_drives();

    assert!(app.drives_loading, "loading should stay true");
    assert!(app.drives_rx.is_some(), "receiver must be retained");
}

#[test]
fn test_poll_drives_disconnected_clears_loading() {
    let (tx, rx) = mpsc::unbounded_channel::<Vec<DriveInfo>>();
    drop(tx);
    let mut app = App::new();
    app.drives_loading = true;
    app.drives_rx = Some(rx);

    app.poll_drives();

    assert!(!app.drives_loading);
    assert!(app.drives_rx.is_none());
}

#[test]
fn test_poll_drives_does_nothing_when_no_receiver() {
    let mut app = App::new();
    // drives_rx is None by default
    app.poll_drives(); // should not panic
    assert!(app.available_drives.is_empty());
}

#[test]
fn test_poll_flash_applies_progress_event() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    tx.send(FlashEvent::Progress {
        progress: 0.5,
        bytes_written: 1024,
        speed_mb_s: 22.0,
    })
    .unwrap();

    let mut app = App::new();
    app.flash_rx = Some(rx);
    app.poll_flash();

    assert!((app.flash_progress - 0.5 * 0.5).abs() < 1e-5);
    assert_eq!(app.flash_bytes, 1024);
    assert_eq!(app.flash_speed, 22.0);
}

#[test]
fn test_poll_flash_drains_multiple_events() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    // A stage sets the label; a log line after it is logged and leaves
    // the label alone.
    let writing_str = flashkraft_core::FlashStage::Writing.to_string();
    let second_msg = "Chunk 1 written".to_string();
    tx.send(FlashEvent::Stage(flashkraft_core::FlashStage::Writing))
        .unwrap();
    tx.send(FlashEvent::Message(second_msg.clone())).unwrap();
    tx.send(FlashEvent::Progress {
        progress: 0.25,
        bytes_written: 256,
        speed_mb_s: 15.0,
    })
    .unwrap();

    let mut app = App::new();
    app.flash_rx = Some(rx);
    app.poll_flash();

    assert_eq!(app.flash_stage, writing_str);
    assert!((app.flash_progress - 0.25 * 0.5).abs() < 1e-5);
    // Both Message events are logged.
    assert!(app.flash_log.len() >= 2);
    assert!(app.flash_log.contains(&writing_str));
    assert!(app.flash_log.contains(&second_msg));
}

#[test]
fn test_poll_flash_keeps_receiver_when_channel_empty() {
    let (_tx, rx) = mpsc::unbounded_channel::<FlashEvent>();

    let mut app = App::new();
    app.flash_rx = Some(rx);
    app.poll_flash();

    assert!(
        app.flash_rx.is_some(),
        "receiver must be retained while channel is open"
    );
}

#[test]
fn test_poll_flash_drops_receiver_when_disconnected() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    drop(tx); // close the sender

    let mut app = App::new();
    app.flash_rx = Some(rx);
    app.poll_flash();

    assert!(
        app.flash_rx.is_none(),
        "receiver should be dropped after disconnect"
    );
}

// ── begin_flash validation ────────────────────────────────────────────────

#[test]
fn test_begin_flash_without_image_returns_err() {
    let mut app = App::new();
    app.selected_drive = Some(make_drive("usb0", "/dev/sdb", false, false));
    let result = app.begin_flash();
    assert!(result.is_err());
    let msg = result.unwrap_err();
    assert!(
        msg.contains("image"),
        "error should mention missing image: {msg}"
    );
}

#[test]
fn test_begin_flash_without_drive_returns_err() {
    let mut app = App::new();
    app.selected_image = Some(make_image(512.0));
    let result = app.begin_flash();
    assert!(result.is_err());
    let msg = result.unwrap_err();
    assert!(
        msg.contains("drive"),
        "error should mention missing drive: {msg}"
    );
}

#[test]
fn test_begin_flash_revalidates_target() {
    let mut app = App::new();
    app.selected_image = Some(make_image(2048.0));
    let mut drive = make_drive("tiny", "/dev/sdb", false, false);
    drive.size_gb = 1.0;
    app.selected_drive = Some(drive);

    let result = app.begin_flash();
    assert!(result.is_err());
    assert!(!matches!(app.screen, AppScreen::Flashing));
    assert!(app.flash_rx.is_none());
}

#[test]
fn test_begin_flash_without_both_returns_err() {
    let mut app = App::new();
    let result = app.begin_flash();
    assert!(result.is_err());
}

// ── cancel_flash ──────────────────────────────────────────────────────────

#[test]
fn test_cancel_flash_sets_cancel_token() {
    use std::sync::atomic::Ordering;

    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    assert!(
        !app.cancel_token.load(Ordering::SeqCst),
        "cancel token must start as false"
    );

    app.cancel_flash();

    assert!(
        app.cancel_token.load(Ordering::SeqCst),
        "cancel token must be set after cancel_flash"
    );
}

#[test]
fn test_cancel_flash_transitions_to_error_screen() {
    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.cancel_flash();
    assert_eq!(app.screen, AppScreen::Error);
}

#[test]
fn test_cancel_flash_sets_error_message() {
    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.cancel_flash();
    assert!(!app.error_message.is_empty(), "error_message must be set");
    assert!(
        app.error_message.to_lowercase().contains("cancel"),
        "error message should mention cancellation: {}",
        app.error_message
    );
}

// ── log panel focus + scrolling ──────────────────────────────────

#[test]
fn test_toggle_log_focus_flips_flag() {
    let mut app = App::new();
    assert!(!app.log_focused);
    app.toggle_log_focus();
    assert!(app.log_focused);
    app.toggle_log_focus();
    assert!(!app.log_focused);
}

#[test]
fn test_log_scroll_up_increments_and_clamps() {
    let mut app = App::new();
    app.flash_log = (0..10).map(|i| format!("line {i}")).collect();
    app.log_view_height = 4;

    for _ in 0..3 {
        app.log_scroll_up();
    }
    assert_eq!(app.log_scroll, 3);

    // Further scrolling must clamp at len - view_height (10 - 4 = 6).
    for _ in 0..10 {
        app.log_scroll_up();
    }
    assert_eq!(app.log_scroll, 6);
}

#[test]
fn test_log_scroll_down_saturates_at_zero() {
    let mut app = App::new();
    app.flash_log = (0..10).map(|i| format!("line {i}")).collect();
    app.log_view_height = 4;
    app.log_scroll_down();
    assert_eq!(app.log_scroll, 0, "must not underflow below 0");
}

#[test]
fn test_log_scroll_page_up_and_down() {
    let mut app = App::new();
    app.flash_log = (0..20).map(|i| format!("line {i}")).collect();
    app.log_view_height = 5;

    app.log_scroll_page_up();
    assert_eq!(app.log_scroll, 5);
    app.log_scroll_page_up();
    assert_eq!(app.log_scroll, 10);

    app.log_scroll_page_down();
    assert_eq!(app.log_scroll, 5);
    app.log_scroll_page_down();
    assert_eq!(app.log_scroll, 0);
    // Further page-down must saturate at 0, not underflow.
    app.log_scroll_page_down();
    assert_eq!(app.log_scroll, 0);
}

#[test]
fn test_log_scroll_home_and_end() {
    let mut app = App::new();
    app.flash_log = (0..20).map(|i| format!("line {i}")).collect();
    app.log_view_height = 5;

    app.log_scroll_home();
    assert_eq!(app.log_scroll, 15);

    app.log_scroll_end();
    assert_eq!(app.log_scroll, 0);
}

#[test]
fn test_log_scroll_up_noop_when_log_shorter_than_view() {
    let mut app = App::new();
    app.flash_log = vec!["only one line".to_string()];
    app.log_view_height = 20;
    app.log_scroll_up();
    assert_eq!(
        app.log_scroll, 0,
        "nothing to scroll to when log fits on screen"
    );
}

// ── reset ─────────────────────────────────────────────────────────────────

#[test]
fn test_reset_returns_to_factory_defaults() {
    let mut app = App::new();

    // Dirty up the state
    app.screen = AppScreen::Complete;
    app.image_input = "/some/path.iso".into();
    app.image_cursor = 5;
    app.flash_progress = 0.8;
    app.flash_bytes = 999_999;
    app.flash_speed = 42.0;
    app.flash_stage = "Done".into();
    app.flash_log = vec!["a".into(), "b".into(), "c".into()];
    app.tick_count = 1234;
    app.error_message = "previous error".into();
    app.should_quit = false;
    app.selected_image = Some(make_image(100.0));
    app.selected_drive = Some(make_drive("usb0", "/dev/sdb", false, false));

    app.reset();

    assert_eq!(app.screen, AppScreen::SelectImage);
    assert!(app.image_input.is_empty(), "image_input must be cleared");
    assert_eq!(app.image_cursor, 0);
    assert_eq!(app.flash_progress, 0.0);
    assert_eq!(app.flash_bytes, 0);
    assert_eq!(app.flash_speed, 0.0);
    assert!(app.flash_log.is_empty());
    assert_eq!(app.tick_count, 0);
    assert!(app.selected_image.is_none());
    assert!(app.selected_drive.is_none());
    assert!(!app.should_quit);
}

// ── Convenience accessors ─────────────────────────────────────────────────

#[test]
fn test_image_size_bytes_returns_zero_when_no_image() {
    let app = App::new();
    assert_eq!(app.image_size_bytes(), 0);
}

#[test]
fn test_image_size_bytes_converts_mb_to_bytes() {
    let mut app = App::new();
    app.selected_image = Some(make_image(512.0)); // 512 MB
    let expected = (512.0_f64 * 1024.0 * 1024.0) as u64;
    // Allow +/-1 for floating-point truncation
    assert!(
        (app.image_size_bytes() as i64 - expected as i64).abs() <= 1,
        "expected ~{expected} bytes, got {}",
        app.image_size_bytes()
    );
}

#[test]
fn test_drive_size_bytes_returns_zero_when_no_drive() {
    let app = App::new();
    assert_eq!(app.drive_size_bytes(), 0);
}

#[test]
fn test_drive_size_bytes_converts_gb_to_bytes() {
    let mut app = App::new();
    app.selected_drive = Some(make_drive("usb", "/dev/sdb", false, false));
    // make_drive uses 16.0 GB
    let expected = (16.0_f64 * 1024.0 * 1024.0 * 1024.0) as u64;
    assert!(
        (app.drive_size_bytes() as i64 - expected as i64).abs() <= 1,
        "expected ~{expected} bytes, got {}",
        app.drive_size_bytes()
    );
}

// ── USB contents scroll ───────────────────────────────────────────────────

fn make_usb_entries(n: usize) -> Vec<UsbEntry> {
    (0..n)
        .map(|i| UsbEntry {
            name: format!("file_{i:02}.txt"),
            size_bytes: (i as u64 + 1) * 512,
            is_dir: i % 4 == 0,
            depth: 0,
        })
        .collect()
}

#[test]
fn test_contents_up_clamps_at_zero() {
    let mut app = App::new();
    app.usb_contents = make_usb_entries(5);
    app.contents_scroll = 0;
    app.contents_up(); // should not underflow
    assert_eq!(app.contents_scroll, 0);
}

#[test]
fn test_contents_down_increments_scroll() {
    let mut app = App::new();
    app.usb_contents = make_usb_entries(5);
    app.contents_down();
    assert_eq!(app.contents_scroll, 1);
    app.contents_down();
    assert_eq!(app.contents_scroll, 2);
}

#[test]
fn test_contents_down_clamps_at_last_entry() {
    let mut app = App::new();
    app.usb_contents = make_usb_entries(3); // indices 0..2
    app.contents_scroll = 2; // already at last
    app.contents_down();
    assert_eq!(app.contents_scroll, 2, "should clamp at len-1");
}

#[test]
fn test_contents_up_decrements_scroll() {
    let mut app = App::new();
    app.usb_contents = make_usb_entries(5);
    app.contents_scroll = 3;
    app.contents_up();
    assert_eq!(app.contents_scroll, 2);
}

#[test]
fn test_contents_scroll_on_empty_list_is_noop() {
    let mut app = App::new();
    app.contents_up(); // should not panic
    app.contents_down(); // should not panic
    assert_eq!(app.contents_scroll, 0);
}

// ── poll_drives / poll_flash edge cases ───────────────────────────────────

#[test]
fn test_poll_flash_completed_event_via_channel() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    tx.send(FlashEvent::Completed).unwrap();

    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.flash_rx = Some(rx);
    app.poll_flash();

    assert_eq!(app.screen, AppScreen::Complete);
    assert_eq!(app.flash_progress, 1.0);
}

#[test]
fn test_poll_flash_failed_event_via_channel() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    tx.send(FlashEvent::Failed("Disk full".to_string()))
        .unwrap();

    let mut app = App::new();
    app.screen = AppScreen::Flashing;
    app.flash_rx = Some(rx);
    app.poll_flash();

    assert_eq!(app.screen, AppScreen::Error);
    assert_eq!(app.error_message, "Disk full");
}

// ── tick_count wrapping ───────────────────────────────────────────────────

#[test]
fn test_tick_count_wraps_on_overflow() {
    let mut app = App::new();
    app.tick_count = u64::MAX;
    app.tick_count = app.tick_count.wrapping_add(1);
    assert_eq!(app.tick_count, 0, "tick_count should wrap to 0 at u64::MAX");
}

// ── AppScreen & InputMode derive behaviour ────────────────────────────────

#[test]
fn test_app_screen_default_is_select_image() {
    assert_eq!(AppScreen::default(), AppScreen::SelectImage);
}

#[test]
fn test_input_mode_default_is_normal() {
    // Default for InputMode::Normal
    assert_eq!(InputMode::default(), InputMode::Normal);
}

#[test]
fn test_app_screen_equality() {
    assert_eq!(AppScreen::SelectImage, AppScreen::SelectImage);
    assert_ne!(AppScreen::SelectImage, AppScreen::SelectDrive);
    assert_ne!(AppScreen::Complete, AppScreen::Error);
}

// ── open_file_explorer ────────────────────────────────────────────────────

#[test]
fn test_open_file_explorer_transitions_to_browse_image() {
    let mut app = App::new();
    app.open_file_explorer();
    assert_eq!(app.screen, AppScreen::BrowseImage);
}

#[test]
fn test_open_file_explorer_uses_typed_dir_when_valid() {
    let tmp = tempfile::tempdir().unwrap();
    let iso = tmp.path().join("test.iso");
    std::fs::write(&iso, b"x").unwrap();

    let mut app = App::new();
    app.image_input = iso.to_string_lossy().to_string();
    app.open_file_explorer();

    // The explorer should have navigated to the iso's parent directory.
    assert_eq!(app.file_explorer.current_dir, tmp.path());
    assert_eq!(app.screen, AppScreen::BrowseImage);
}

#[test]
fn test_open_file_explorer_uses_dir_input_directly() {
    let tmp = tempfile::tempdir().unwrap();

    let mut app = App::new();
    app.image_input = tmp.path().to_string_lossy().to_string();
    app.open_file_explorer();

    assert_eq!(app.file_explorer.current_dir, tmp.path());
    assert_eq!(app.screen, AppScreen::BrowseImage);
}

#[test]
fn test_open_file_explorer_falls_back_when_input_invalid() {
    let mut app = App::new();
    app.image_input = "/this/path/does/not/exist/at/all.iso".to_string();
    app.open_file_explorer();
    // Should still transition — fallback to home or cwd.
    assert_eq!(app.screen, AppScreen::BrowseImage);
    // The directory must actually exist.
    assert!(app.file_explorer.current_dir.is_dir());
}

#[test]
fn test_open_file_explorer_empty_input_falls_back() {
    let mut app = App::new();
    app.image_input = String::new();
    app.open_file_explorer();
    assert_eq!(app.screen, AppScreen::BrowseImage);
    assert!(app.file_explorer.current_dir.is_dir());
}

// ── apply_explorer_selection ──────────────────────────────────────────────

#[test]
fn test_apply_explorer_selection_populates_image_input() {
    let mut app = App::new();
    let path = PathBuf::from("/some/path/ubuntu.iso");
    app.apply_explorer_selection(path.clone());
    assert_eq!(app.image_input, "/some/path/ubuntu.iso");
}

#[test]
fn test_apply_explorer_selection_sets_cursor_to_end() {
    let mut app = App::new();
    let path = PathBuf::from("/some/ubuntu.iso");
    app.apply_explorer_selection(path.clone());
    let expected_len = path.to_string_lossy().chars().count();
    assert_eq!(app.image_cursor, expected_len);
}

#[test]
fn test_apply_explorer_selection_returns_to_select_image() {
    let mut app = App::new();
    app.screen = AppScreen::BrowseImage;
    app.apply_explorer_selection(PathBuf::from("/some/ubuntu.iso"));
    assert_eq!(app.screen, AppScreen::SelectImage);
}

#[test]
fn test_apply_explorer_selection_sets_editing_mode() {
    let mut app = App::new();
    app.input_mode = InputMode::Normal;
    app.apply_explorer_selection(PathBuf::from("/some/ubuntu.iso"));
    assert_eq!(app.input_mode, InputMode::Editing);
}

#[test]
fn test_apply_explorer_selection_unicode_path() {
    let mut app = App::new();
    let path = PathBuf::from("/home/utilisateur/t\u{e9}l\u{e9}chargements/debian.iso");
    app.apply_explorer_selection(path.clone());
    let expected_len = path.to_string_lossy().chars().count();
    assert_eq!(app.image_cursor, expected_len);
    assert_eq!(app.image_input, path.to_string_lossy().as_ref());
}

// ── go_back from BrowseImage ──────────────────────────────────────────────

#[test]
fn test_go_back_browse_image_to_select_image() {
    let mut app = App::new();
    app.screen = AppScreen::BrowseImage;
    app.go_back();
    assert_eq!(app.screen, AppScreen::SelectImage);
}

#[test]
fn test_go_back_browse_image_restores_editing_mode() {
    let mut app = App::new();
    app.screen = AppScreen::BrowseImage;
    app.input_mode = InputMode::Normal;
    app.go_back();
    assert_eq!(app.input_mode, InputMode::Editing);
}

// ── Multi-device flash ───────────────────────────────────────────────────

fn app_with_drives() -> App {
    let mut app = App::new();
    app.available_drives = vec![
        make_drive("a", "/dev/sda", false, false),
        make_drive("b", "/dev/sdb", false, false),
        make_drive("sys", "/dev/sdc", true, false),
    ];
    app.selected_image = Some(make_image(10.0));
    app
}

#[test]
fn toggle_mark_adds_removes_and_rejects_unsafe_drives() {
    let mut app = app_with_drives();
    app.drive_cursor = 0;
    app.toggle_mark().unwrap();
    app.drive_cursor = 1;
    app.toggle_mark().unwrap();
    assert_eq!(app.marked_drives, ["/dev/sda", "/dev/sdb"]);
    app.toggle_mark().unwrap();
    assert_eq!(app.marked_drives, ["/dev/sda"]);
    app.drive_cursor = 2; // system drive
    assert!(app.toggle_mark().is_err());
    assert_eq!(app.marked_drives, ["/dev/sda"]);
}

#[test]
fn batch_targets_follow_marks_in_list_order() {
    let mut app = app_with_drives();
    assert!(app.batch_targets().is_empty());
    app.selected_drive = Some(app.available_drives[1].clone());
    assert_eq!(app.batch_targets().len(), 1);
    assert!(!app.is_batch());
    app.marked_drives = vec!["/dev/sdb".into(), "/dev/sda".into()];
    let t: Vec<_> = app
        .batch_targets()
        .into_iter()
        .map(|d| d.device_path)
        .collect();
    assert_eq!(t, ["/dev/sda", "/dev/sdb"]);
    assert!(app.is_batch());
}

#[test]
fn confirm_drive_with_marks_selects_the_first_marked() {
    let mut app = app_with_drives();
    app.marked_drives = vec!["/dev/sdb".into()];
    app.drive_cursor = 0;
    app.confirm_drive().unwrap();
    assert_eq!(app.selected_drive.unwrap().device_path, "/dev/sdb");
}

#[test]
fn batch_flash_runs_every_target_and_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let img = dir.path().join("a.img");
    std::fs::write(&img, vec![5u8; 300 * 1024]).unwrap();
    let devs: Vec<_> = (0..2)
        .map(|i| {
            let p = dir.path().join(format!("d{i}"));
            std::fs::File::create(&p).unwrap();
            p
        })
        .collect();

    let mut app = App::new();
    app.available_drives = devs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            DriveInfo::new(
                format!("d{i}"),
                "/nowhere".into(),
                16.0,
                p.display().to_string(),
            )
        })
        .collect();
    app.selected_image = Some(ImageInfo {
        path: img.clone(),
        name: "a.img".into(),
        size_mb: 0.3,
    });
    app.marked_drives = app
        .available_drives
        .iter()
        .map(|d| d.device_path.clone())
        .collect();
    app.selected_drive = app.available_drives.first().cloned();

    app.begin_flash().unwrap();
    assert_eq!(app.screen, AppScreen::Flashing);
    assert_eq!(app.batch.as_ref().unwrap().targets.len(), 2);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.screen == AppScreen::Flashing && std::time::Instant::now() < deadline {
        app.poll_batch();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.batch.as_ref().unwrap().is_finished());
    // Plain files can fail only at the partition-table step; either way
    // the screen must have left Flashing with a verdict.
    assert!(matches!(app.screen, AppScreen::Complete | AppScreen::Error));
}

#[test]
fn cancelling_with_nothing_running_ends_at_once() {
    let mut app = app_with_drives();
    app.screen = AppScreen::Flashing;
    app.cancel_flash();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(!app.cancelling);
    assert!(app.error_message.contains("cancelled"));
}

/// The heart of "honest cancel": the request alone changes nothing the
/// user could mistake for "the drive is free".
#[test]
fn cancelling_a_single_flash_waits_for_the_pipeline() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    let mut app = app_with_drives();
    app.screen = AppScreen::Flashing;
    app.flash_rx = Some(rx);

    app.cancel_flash();
    assert!(app.cancel_token.load(Ordering::SeqCst));
    assert!(app.cancelling);
    assert_eq!(app.screen, AppScreen::Flashing, "still flashing");
    assert_eq!(app.flash_stage, "Stopping…");

    // The pipeline is still busy: progress and stages keep arriving.
    tx.send(FlashEvent::Stage(flashkraft_core::FlashStage::Syncing))
        .unwrap();
    app.poll_flash();
    assert_eq!(app.screen, AppScreen::Flashing);
    assert_eq!(app.flash_stage, "Stopping…", "the stage does not hide it");

    // A second request is harmless.
    app.cancel_flash();
    assert_eq!(app.screen, AppScreen::Flashing);

    // Only the pipeline's verdict ends it — and nothing after it counts.
    tx.send(FlashEvent::Failed(
        flashkraft_core::flash_worker::CANCELLED_MSG.into(),
    ))
    .unwrap();
    tx.send(FlashEvent::Completed).unwrap();
    app.poll_flash();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(!app.cancelling);
    assert!(
        app.flash_rx.is_none(),
        "a late event cannot change the screen"
    );
    app.poll_flash();
    assert_eq!(app.screen, AppScreen::Error);
}

#[test]
fn cancelling_a_batch_waits_for_its_summary() {
    let (tx, rx) = mpsc::unbounded_channel::<flashkraft_core::MultiUpdate>();
    let mut app = app_with_drives();
    app.screen = AppScreen::Flashing;
    app.batch = Some(flashkraft_core::MultiState::new(&["x".into()]));
    app.batch_rx = Some(rx);

    app.cancel_flash();
    assert!(app.batch.is_some() && app.batch_rx.is_some(), "kept");
    assert_eq!(app.screen, AppScreen::Flashing);

    tx.send(flashkraft_core::MultiUpdate::Finished(
        flashkraft_core::MultiSummary {
            succeeded: vec![],
            failed: vec![("x".into(), "Flash operation cancelled by user".into())],
        },
    ))
    .unwrap();
    app.poll_batch();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(app.error_message.starts_with("Cancelled."));
    assert!(!app.cancelling);
}

#[test]
fn a_flash_channel_that_closes_without_verdict_is_a_failure() {
    let (tx, rx) = mpsc::unbounded_channel::<FlashEvent>();
    let mut app = app_with_drives();
    app.screen = AppScreen::Flashing;
    app.flash_rx = Some(rx);
    drop(tx);
    app.poll_flash();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(app.error_message.contains("terminated unexpectedly"));

    let (tx, rx) = mpsc::unbounded_channel::<flashkraft_core::MultiUpdate>();
    let mut app = app_with_drives();
    app.screen = AppScreen::Flashing;
    app.batch = Some(flashkraft_core::MultiState::new(&["x".into()]));
    app.batch_rx = Some(rx);
    drop(tx);
    app.poll_batch();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(app.error_message.contains("0 of 1"));
}

// ── reset keeps what belongs to the application ──────────────────────────

#[tokio::test]
async fn reset_keeps_hotplug_detection_alive() {
    let (tx, rx) = mpsc::unbounded_channel::<()>();
    let mut app = app_with_drives();
    app.hotplug_rx = Some(rx);
    app.screen = AppScreen::Complete;

    app.reset();

    assert_eq!(app.screen, AppScreen::SelectImage);
    assert!(app.selected_image.is_none() && app.marked_drives.is_empty());
    assert!(app.hotplug_rx.is_some(), "the watcher's channel survives");
    tx.send(()).expect("the receiver is still there");
    app.poll_hotplug();
    assert!(app.drives_loading, "a hotplug event still starts detection");
}

#[test]
fn reset_keeps_a_pending_update_check_and_its_banner() {
    let (_tx, rx) = mpsc::unbounded_channel::<Option<String>>();
    let mut app = App::new();
    app.update_check_rx = Some(rx);
    app.update_banner = Some(UpdateBanner {
        latest_version: "9.9.9".into(),
        shown_at: std::time::Instant::now(),
    });
    app.reset();
    assert!(app.update_check_rx.is_some());
    assert_eq!(app.update_banner.unwrap().latest_version, "9.9.9");
}

// ── progress model ───────────────────────────────────────────────────────

#[test]
fn progress_is_half_write_half_verify_and_never_moves_back() {
    use flashkraft_core::FlashStage;
    let mut app = App::new();
    let write = |app: &mut App, progress| {
        app.apply_flash_event(FlashEvent::Progress {
            progress,
            bytes_written: 1,
            speed_mb_s: 1.0,
        })
    };
    let verify = |app: &mut App, overall| {
        app.apply_flash_event(FlashEvent::VerifyProgress {
            overall,
            bytes_read: 1,
            total_bytes: 2,
            speed_mb_s: 1.0,
        })
    };
    write(&mut app, 1.0);
    assert_eq!(app.flash_progress, 0.5);
    write(&mut app, 0.2);
    assert_eq!(app.flash_progress, 0.5, "a late lower figure is ignored");

    app.apply_flash_event(FlashEvent::Stage(FlashStage::Verifying));
    assert_eq!(app.flash_progress, 0.5);
    verify(&mut app, 0.5);
    assert_eq!(app.flash_progress, 0.75);
    assert_eq!(app.verify_progress, Some(0.5));
    verify(&mut app, 0.1);
    assert_eq!(app.verify_progress, Some(0.5));
    verify(&mut app, 1.0);
    assert_eq!(app.flash_progress, 1.0);
}

#[test]
fn a_stage_after_the_write_completes_the_first_half() {
    use flashkraft_core::FlashStage;
    for stage in [
        FlashStage::Syncing,
        FlashStage::Rereading,
        FlashStage::Verifying,
    ] {
        let mut app = App::new();
        app.apply_flash_event(FlashEvent::Progress {
            progress: 0.9,
            bytes_written: 1,
            speed_mb_s: 1.0,
        });
        app.apply_flash_event(FlashEvent::Stage(stage.clone()));
        assert_eq!(app.flash_progress, 0.5, "{stage:?}");
        assert_eq!(app.flash_stage, stage.to_string());
    }
}

// ── image checks ─────────────────────────────────────────────────────────

#[test]
fn a_packed_image_is_refused_on_the_first_screen() {
    let dir = tempfile::tempdir().unwrap();
    let packed = dir.path().join("vm.qcow2");
    std::fs::write(&packed, b"QFI\xfb\0\0\0\x03").unwrap();
    let mut app = App::new();
    app.image_input = packed.display().to_string();
    let err = app.confirm_image().unwrap_err();
    assert!(err.contains("qcow2"), "{err}");
    assert!(app.selected_image.is_none());
    assert_eq!(app.screen, AppScreen::SelectImage);
}

#[test]
fn an_iso_without_partition_table_gets_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("win.iso");
    let mut data = vec![0u8; 0x9000];
    data[0x8001..0x8006].copy_from_slice(b"CD001");
    std::fs::write(&iso, data).unwrap();
    let mut app = App::new();
    app.image_input = iso.display().to_string();
    app.confirm_image().unwrap();
    assert!(
        app.image_warning
            .as_ref()
            .unwrap()
            .contains("partition table")
    );
    assert_eq!(app.screen, AppScreen::SelectDrive);
}

// ── marks follow the physical device ─────────────────────────────────────

fn stick(path: &str, serial: &str) -> DriveInfo {
    DriveInfo::new(format!("Stick {path}"), path.into(), 16.0, path.into()).with_usb_info(
        flashkraft_core::domain::drive_info::UsbInfo {
            vendor_id: 0x0781,
            product_id: 0x5581,
            manufacturer: None,
            product: None,
            serial: Some(serial.into()),
            speed: None,
        },
    )
}

/// Deliver `drives` as the result of a drive detection.
fn refresh(app: &mut App, drives: Vec<DriveInfo>) {
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(drives).unwrap();
    app.drives_rx = Some(rx);
    app.poll_drives();
}

#[test]
fn a_mark_is_dropped_when_another_device_takes_its_path() {
    let mut app = App::new();
    app.available_drives = vec![stick("/dev/sdb", "AAA"), stick("/dev/sdc", "BBB")];
    app.marked_drives = vec!["/dev/sdb".into(), "/dev/sdc".into()];

    // sdb is unplugged and a different stick appears under the same name.
    refresh(
        &mut app,
        vec![stick("/dev/sdb", "ZZZ"), stick("/dev/sdc", "BBB")],
    );
    assert_eq!(app.marked_drives, ["/dev/sdc"]);

    // A marked drive that is gone is no longer marked either.
    refresh(&mut app, vec![stick("/dev/sdb", "ZZZ")]);
    assert!(app.marked_drives.is_empty());
}

#[test]
fn a_refresh_keeps_the_list_until_the_new_one_arrives_and_clamps_the_cursor() {
    let mut app = App::new();
    app.available_drives = vec![stick("/dev/sdb", "A"), stick("/dev/sdc", "B")];
    app.drive_cursor = 1;
    let (tx, rx) = mpsc::unbounded_channel();
    app.drives_rx = Some(rx);
    app.drives_loading = true;
    app.poll_drives();
    assert_eq!(app.available_drives.len(), 2, "nothing arrived yet");

    tx.send(vec![stick("/dev/sdb", "A")]).unwrap();
    app.poll_drives();
    assert_eq!(app.available_drives.len(), 1);
    assert_eq!(app.drive_cursor, 0, "clamped to the shorter list");
    assert!(!app.drives_loading);
}

#[test]
fn a_running_batch_keeps_its_marks_through_a_refresh() {
    let mut app = App::new();
    app.available_drives = vec![stick("/dev/sdb", "AAA")];
    app.marked_drives = vec!["/dev/sdb".into()];
    app.batch = Some(flashkraft_core::MultiState::new(&["/dev/sdb".into()]));
    refresh(&mut app, vec![]);
    assert_eq!(app.marked_drives, ["/dev/sdb"]);
}

// ── download (image given as a URL) ──────────────────────────────────────────

use flashkraft_core::download::DownloadUpdate;

/// An app with a download running, and the sender that feeds it.
fn downloading_app() -> (App, std::sync::mpsc::Sender<DownloadUpdate>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = App::new();
    app.image_input = "https://example.org/os.img".into();
    app.download_rx = Some(rx);
    app.download = Some(DownloadState {
        name: "os.img".into(),
        ..DownloadState::default()
    });
    (app, tx)
}

#[test]
fn download_progress_and_messages_are_shown() {
    let (mut app, tx) = downloading_app();
    tx.send(DownloadUpdate::Progress {
        bytes: 50,
        total: Some(200),
        speed_mb_s: 3.5,
    })
    .unwrap();
    tx.send(DownloadUpdate::Message("Continuing the download".into()))
        .unwrap();
    app.poll_download();
    let state = app.download.as_ref().expect("still downloading");
    assert_eq!(state.fraction(), Some(0.25));
    assert_eq!(state.speed_mb_s, 3.5);
    assert_eq!(state.message, "Continuing the download");
    assert_eq!(app.screen, AppScreen::SelectImage);

    // Without a size there is no fraction.
    assert_eq!(DownloadState::default().fraction(), None);
}

#[tokio::test]
async fn a_finished_download_becomes_the_selected_image() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("os.img");
    std::fs::write(&image, [0u8; 4096]).unwrap();
    let (mut app, tx) = downloading_app();
    tx.send(DownloadUpdate::Done(image.clone())).unwrap();

    app.poll_download();

    assert!(app.download.is_none() && app.download_rx.is_none());
    assert_eq!(app.image_input, image.display().to_string());
    assert_eq!(app.selected_image.as_ref().unwrap().path, image);
    assert_eq!(app.screen, AppScreen::SelectDrive);
    assert!(app.drives_loading, "drive detection started");
}

#[test]
fn a_failed_download_is_an_error_but_a_cancelled_one_is_not() {
    let (mut app, tx) = downloading_app();
    tx.send(DownloadUpdate::Failed(
        "Download failed: the server answered 404".into(),
    ))
    .unwrap();
    app.poll_download();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(app.error_message.contains("404"));
    assert!(app.download.is_none());

    let (mut app, tx) = downloading_app();
    app.cancel_download();
    assert!(app.download_cancel.load(Ordering::SeqCst));
    assert!(
        app.download.is_some(),
        "shown until the download has stopped"
    );
    tx.send(DownloadUpdate::Failed(
        flashkraft_core::download::CANCELLED_MSG.into(),
    ))
    .unwrap();
    app.poll_download();
    assert_eq!(app.screen, AppScreen::SelectImage, "back to the field");
    assert!(app.download.is_none());
    assert_eq!(
        app.image_input, "https://example.org/os.img",
        "the URL stays"
    );
}

#[test]
fn a_download_that_ends_without_a_word_is_an_error() {
    let (mut app, tx) = downloading_app();
    drop(tx);
    app.poll_download();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(app.error_message.contains("ended unexpectedly"));
}

#[test]
fn a_downloaded_file_that_cannot_be_flashed_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("vm.qcow2");
    std::fs::write(&image, b"QFI\xfb\0\0\0\x03").unwrap();
    let (mut app, tx) = downloading_app();
    tx.send(DownloadUpdate::Done(image)).unwrap();
    app.poll_download();
    assert_eq!(app.screen, AppScreen::Error);
    assert!(app.error_message.contains("qcow2"));
}

#[test]
fn reset_stops_a_running_download() {
    let (mut app, _tx) = downloading_app();
    let cancel = app.download_cancel.clone();
    app.reset();
    assert!(cancel.load(Ordering::SeqCst));
    assert!(app.download.is_none());
}

#[test]
fn usb_listing_preserves_case_insensitive_directory_first_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for name in ["zeta", "Alpha", "ångström"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    for name in ["z.iso", "A.iso", "a.iso", "Ö.img", ".hidden"] {
        std::fs::write(root.join(name), b"x").unwrap();
    }
    std::fs::write(root.join("Alpha").join("nested"), b"x").unwrap();

    let mut baseline: Vec<_> = std::fs::read_dir(root).unwrap().flatten().collect();
    baseline.sort_by_key(|e| {
        (
            !e.file_type().unwrap().is_dir(),
            e.file_name().to_string_lossy().to_lowercase(),
        )
    });
    let expected: Vec<_> = baseline
        .into_iter()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    let mut entries = Vec::new();
    collect_entries(&root.to_path_buf(), 0, &mut entries, 0);
    assert_eq!(
        entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
        expected
    );
    assert!(entries.iter().all(|e| e.depth == 0));
    let mut recursive = Vec::new();
    collect_entries(&root.to_path_buf(), 0, &mut recursive, 1);
    assert!(recursive.iter().any(|e| e.name == "nested" && e.depth == 1));
    let empty = tempfile::tempdir().unwrap();
    let mut entries = Vec::new();
    collect_entries(&empty.path().to_path_buf(), 0, &mut entries, 3);
    assert!(entries.is_empty());
}
