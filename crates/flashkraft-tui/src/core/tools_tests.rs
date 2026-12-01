//! Unit tests of [`super`] (`tools.rs`).

use super::*;
use crossterm::event::KeyModifiers;
use flashkraft_core::drive_tools::CANCELLED_MSG;

fn usb(name: &str, path: &str, size_gb: f64) -> DriveInfo {
    DriveInfo::new(name.into(), path.into(), size_gb, path.into())
}

/// An app on the tools screen with a system disk and two sticks.
fn app() -> App {
    let mut app = App::new();
    let mut system = usb("Internal", "/dev/sda", 500.0);
    system.is_system = true;
    app.available_drives = vec![
        system,
        usb("Ultra", "/dev/sdb", 32.0),
        usb("Cruzer", "/dev/sdc", 16.0),
    ];
    app.screen = AppScreen::Tools;
    app
}

fn press(app: &mut App, code: KeyCode) -> bool {
    app.tools_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

/// Move the cursor to `index` and choose.
fn choose(app: &mut App, index: usize) {
    app.tools.cursor = 0;
    for _ in 0..index {
        press(app, KeyCode::Down);
    }
    press(app, KeyCode::Enter);
}

fn clear_input(app: &mut App) {
    while !app.tools.input.is_empty() {
        press(app, KeyCode::Backspace);
    }
}

#[test]
fn the_cursor_stays_inside_the_list() {
    let mut app = app();
    press(&mut app, KeyCode::Up);
    assert_eq!(app.tools.cursor, 0);
    for _ in 0..10 {
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(app.tools.cursor, 2, "three drives");
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.tools.cursor, 1);
}

#[test]
fn a_capacity_check_is_two_choices_and_a_confirmation() {
    let mut app = app();
    choose(&mut app, 1); // Ultra
    assert_eq!(app.tools.step, ToolsStep::Action);
    assert_eq!(app.tools.drive.as_ref().unwrap().device_path, "/dev/sdb");
    choose(&mut app, 3); // quick check
    assert_eq!(app.tools.step, ToolsStep::Confirm);
    assert_eq!(
        app.tools.request,
        Some(ToolRequest::Check {
            device: "/dev/sdb".into(),
            full: false
        })
    );
    assert_eq!(app.tools.refusal, None);

    let mut app = self::app();
    choose(&mut app, 1);
    choose(&mut app, 4); // every byte
    assert!(matches!(
        app.tools.request,
        Some(ToolRequest::Check { full: true, .. })
    ));
}

#[test]
fn a_format_asks_for_the_label() {
    let mut app = app();
    choose(&mut app, 2); // Cruzer
    choose(&mut app, 2); // format
    assert_eq!(app.tools.step, ToolsStep::Input);
    assert_eq!(
        app.tools.input, "FLASHKRAFT",
        "a default to accept or replace"
    );
    clear_input(&mut app);
    // Letters that are shortcuts elsewhere are text here.
    type_text(&mut app, "kjyn data");
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        app.tools.request,
        Some(ToolRequest::Format {
            device: "/dev/sdc".into(),
            label: "kjyn data".into()
        })
    );
}

#[test]
fn a_backup_asks_for_the_file_and_notices_an_existing_one() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("new.img.zst");
    let existing = dir.path().join("old.img");
    std::fs::write(&existing, b"x").unwrap();

    for (path, overwrite) in [(&fresh, false), (&existing, true)] {
        let mut app = app();
        choose(&mut app, 1);
        choose(&mut app, 0); // backup
        assert!(
            app.tools.input.ends_with("flashkraft-sdb.img.zst"),
            "{}",
            app.tools.input
        );
        clear_input(&mut app);
        type_text(&mut app, &path.display().to_string());
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.tools.request,
            Some(ToolRequest::Backup {
                device: "/dev/sdb".into(),
                dest: path.clone(),
                overwrite
            })
        );
    }
}

#[test]
fn a_clone_offers_the_other_drives_as_targets() {
    let mut app = app();
    choose(&mut app, 2); // Cruzer, 16 GB
    choose(&mut app, 1); // clone
    assert_eq!(app.tools.step, ToolsStep::Target);
    let targets: Vec<_> = app
        .clone_targets()
        .into_iter()
        .map(|d| d.device_path)
        .collect();
    assert_eq!(
        targets,
        ["/dev/sda", "/dev/sdb"],
        "every drive but the source"
    );

    choose(&mut app, 1); // onto Ultra, 32 GB
    assert_eq!(
        app.tools.request,
        Some(ToolRequest::Clone {
            source: "/dev/sdc".into(),
            target: "/dev/sdb".into()
        })
    );
    assert_eq!(app.tools.refusal, None);
}

/// What may not run is said before the user is asked — and `y` does nothing.
#[test]
fn a_request_that_may_not_run_cannot_be_confirmed() {
    // Format the system disk.
    let mut app = app();
    choose(&mut app, 0);
    choose(&mut app, 3);
    assert!(app.tools.refusal.as_ref().unwrap().contains("system drive"));
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(app.tools.step, ToolsStep::Confirm);
    assert!(app.tools.run.is_none(), "nothing started");

    // Clone onto the system disk, and onto a smaller drive.
    let mut app = self::app();
    choose(&mut app, 1);
    choose(&mut app, 1);
    choose(&mut app, 0);
    assert!(app.tools.refusal.is_some());
    let mut app = self::app();
    choose(&mut app, 1); // Ultra 32 GB
    choose(&mut app, 1);
    choose(&mut app, 1); // onto Cruzer 16 GB
    assert!(app.tools.refusal.as_ref().unwrap().contains("too small"));
}

#[test]
fn a_drive_that_vanished_while_confirming_is_not_worked_on() {
    let mut app = app();
    choose(&mut app, 1);
    choose(&mut app, 3);
    assert_eq!(app.tools.refusal, None);
    app.available_drives.retain(|d| d.device_path != "/dev/sdb"); // unplugged
    press(&mut app, KeyCode::Char('y'));
    assert!(
        app.tools
            .refusal
            .as_ref()
            .unwrap()
            .contains("not a detected drive")
    );
    assert!(app.tools.run.is_none());
}

#[test]
fn escape_walks_back_one_step_at_a_time() {
    let mut app = app();
    choose(&mut app, 1);
    choose(&mut app, 2); // format → input
    press(&mut app, KeyCode::Enter); // → confirm
    for expected in [ToolsStep::Input, ToolsStep::Action, ToolsStep::Drive] {
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.tools.step, expected);
    }
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.screen, AppScreen::SelectImage, "out of the tools");

    // `n` on the confirmation is "back" too.
    let mut app = self::app();
    choose(&mut app, 1);
    choose(&mut app, 1);
    choose(&mut app, 0);
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.tools.step, ToolsStep::Target);
}

/// A confirmed tool with its channel in the test's hands.
fn running() -> (App, std::sync::mpsc::Sender<ToolUpdate>) {
    let mut app = app();
    let request = ToolRequest::Format {
        device: "/dev/sdb".into(),
        label: "x".into(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    app.tools.run = Some(ToolState::new(&request));
    app.tools.request = Some(request);
    app.tools.rx = Some(rx);
    app.tools.step = ToolsStep::Running;
    (app, tx)
}

#[tokio::test]
async fn progress_is_shown_and_the_verdict_ends_the_run() {
    let (mut app, tx) = running();
    tx.send(ToolUpdate::Stage("Writing".into())).unwrap();
    tx.send(ToolUpdate::Progress {
        fraction: 0.4,
        speed_mb_s: 9.0,
    })
    .unwrap();
    app.poll_tools();
    let run = app.tools.run.as_ref().unwrap();
    assert_eq!((run.stage.as_str(), run.fraction), ("Writing", 0.4));
    assert!(app.tools.is_busy());

    tx.send(ToolUpdate::Done("made a FAT32 drive".into()))
        .unwrap();
    app.poll_tools();
    assert!(!app.tools.is_busy());
    assert_eq!(
        app.tools.run.as_ref().unwrap().verdict,
        Some(Ok("made a FAT32 drive".into()))
    );
    assert!(app.tools.rx.is_none());
    assert!(app.drives_loading, "the drive list is refreshed");

    // Enter leaves the result and starts over.
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.tools.step, ToolsStep::Drive);
    assert!(app.tools.run.is_none());
}

#[tokio::test]
async fn a_running_tool_can_only_be_stopped_and_waits_for_its_end() {
    let (mut app, tx) = running();
    for code in [KeyCode::Enter, KeyCode::Char('y'), KeyCode::Down] {
        assert!(press(&mut app, code), "swallowed");
    }
    assert_eq!(app.tools.step, ToolsStep::Running);
    assert!(!app.tools.cancel.load(Ordering::SeqCst));

    press(&mut app, KeyCode::Esc);
    assert!(app.tools.cancel.load(Ordering::SeqCst));
    assert!(app.tools.is_busy(), "still at work until it says so");
    assert_eq!(app.tools.run.as_ref().unwrap().stage, "Stopping…");

    // The tool is still busy: its stage must not hide that we are stopping.
    tx.send(ToolUpdate::Stage("Syncing".into())).unwrap();
    app.poll_tools();
    assert_eq!(app.tools.run.as_ref().unwrap().stage, "Stopping…");

    tx.send(ToolUpdate::Failed(CANCELLED_MSG.into())).unwrap();
    app.poll_tools();
    assert!(!app.tools.is_busy());
    assert_eq!(
        app.tools.run.as_ref().unwrap().verdict,
        Some(Err(CANCELLED_MSG.into()))
    );
}

#[tokio::test]
async fn a_tool_that_ends_without_a_word_has_failed() {
    let (mut app, tx) = running();
    drop(tx);
    app.poll_tools();
    assert!(matches!(
        app.tools.run.as_ref().unwrap().verdict,
        Some(Err(ref e)) if e.contains("unexpectedly")
    ));
}

#[test]
fn the_default_backup_file_is_named_after_the_device() {
    let drive = usb("Ultra", "/dev/sdb", 32.0);
    // Compared as paths: the separator is the platform's.
    assert_eq!(
        PathBuf::from(default_backup_path(&drive, Some("/home/me".into()))),
        PathBuf::from("/home/me").join("flashkraft-sdb.img.zst")
    );
    assert_eq!(default_backup_path(&drive, None), "flashkraft-sdb.img.zst");
    let windows = usb("Stick", r"\\.\PhysicalDrive2", 8.0);
    assert!(default_backup_path(&windows, None).ends_with(".img.zst"));
}

#[test]
fn every_action_has_a_line_and_erasing_ones_say_so() {
    for action in ToolAction::ALL {
        assert!(!action.label().is_empty());
    }
    assert!(!ToolAction::Backup.label().contains("erases"));
    for action in [ToolAction::Format, ToolAction::Check, ToolAction::CheckFull] {
        assert!(action.label().contains("erases"), "{action:?}");
    }
}
