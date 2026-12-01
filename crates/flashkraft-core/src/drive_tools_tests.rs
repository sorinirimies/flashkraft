//! Unit tests of [`super`] (`drive_tools.rs`).

use super::*;

fn usb(path: &str, size_gb: f64) -> DriveInfo {
    DriveInfo::new(format!("Stick {path}"), path.into(), size_gb, path.into())
}

fn drives() -> Vec<DriveInfo> {
    let mut system = usb("/dev/sda", 500.0);
    system.is_system = true;
    let mut locked = usb("/dev/sdd", 16.0);
    locked.is_read_only = true;
    vec![system, usb("/dev/sdb", 32.0), usb("/dev/sdc", 16.0), locked]
}

fn format(device: &str) -> ToolRequest {
    ToolRequest::Format {
        device: device.into(),
        label: "x".into(),
    }
}

fn collect(request: ToolRequest, cancel: bool) -> Vec<ToolUpdate> {
    spawn_tool(request, Arc::new(AtomicBool::new(cancel)))
        .into_iter()
        .collect()
}

// ── what may run ─────────────────────────────────────────────────────────────

#[test]
fn only_detected_drives_are_worked_on() {
    let drives = drives();
    for request in [
        format("/dev/sdz"),
        format("/etc/passwd"),
        ToolRequest::Check {
            device: "/dev/sdz".into(),
            full: false,
        },
        ToolRequest::Backup {
            device: "/dev/sdz".into(),
            dest: "/tmp/x.img".into(),
            overwrite: false,
        },
        ToolRequest::Clone {
            source: "/dev/sdz".into(),
            target: "/dev/sdb".into(),
        },
        ToolRequest::Clone {
            source: "/dev/sdb".into(),
            target: "/dev/sdz".into(),
        },
    ] {
        let error = authorize(&request, &drives).unwrap_err();
        assert!(
            error.contains("not a detected drive"),
            "{request:?}: {error}"
        );
    }
}

#[test]
fn system_and_read_only_drives_are_never_erased() {
    let drives = drives();
    for device in ["/dev/sda", "/dev/sdd"] {
        assert!(authorize(&format(device), &drives).is_err(), "{device}");
        let check = ToolRequest::Check {
            device: device.into(),
            full: true,
        };
        assert!(authorize(&check, &drives).is_err(), "{device}");
        let clone = ToolRequest::Clone {
            source: "/dev/sdb".into(),
            target: device.into(),
        };
        assert!(authorize(&clone, &drives).is_err(), "{device}");
    }
    assert_eq!(authorize(&format("/dev/sdb"), &drives), Ok(()));
}

#[test]
fn any_detected_drive_may_be_read_for_a_backup() {
    let drives = drives();
    let backup = |device: &str, dest: &str| ToolRequest::Backup {
        device: device.into(),
        dest: dest.into(),
        overwrite: false,
    };
    // Reading the system disk or a write-protected card harms nothing.
    assert_eq!(
        authorize(&backup("/dev/sda", "/tmp/a.img"), &drives),
        Ok(())
    );
    assert_eq!(
        authorize(&backup("/dev/sdd", "/tmp/a.img"), &drives),
        Ok(())
    );
    assert!(
        authorize(&backup("/dev/sdb", ""), &drives)
            .unwrap_err()
            .contains("name")
    );
}

#[test]
fn a_clone_needs_two_drives_and_room_on_the_target() {
    let drives = drives();
    let clone = |source: &str, target: &str| ToolRequest::Clone {
        source: source.into(),
        target: target.into(),
    };
    assert_eq!(
        authorize(&clone("/dev/sdc", "/dev/sdb"), &drives),
        Ok(()),
        "16 → 32 GB"
    );
    let small = authorize(&clone("/dev/sdb", "/dev/sdc"), &drives).unwrap_err();
    assert!(small.contains("too small"), "32 → 16 GB: {small}");
    let same = authorize(&clone("/dev/sdb", "/dev/sdb"), &drives).unwrap_err();
    assert!(same.contains("same drive"), "{same}");
}

#[test]
fn requests_say_what_they_erase() {
    let backup = ToolRequest::Backup {
        device: "/dev/sdb".into(),
        dest: "/tmp/a.img".into(),
        overwrite: false,
    };
    assert_eq!(backup.erases(), None);
    assert!(backup.describe().contains("/tmp/a.img"));
    let clone = ToolRequest::Clone {
        source: "/dev/sdb".into(),
        target: "/dev/sdc".into(),
    };
    assert_eq!(clone.erases(), Some("/dev/sdc"));
    assert!(clone.describe().contains("/dev/sdc will be erased"));
    let format = ToolRequest::Format {
        device: "/dev/sdb".into(),
        label: "my data".into(),
    };
    assert_eq!(format.erases(), Some("/dev/sdb"));
    assert!(
        format.describe().contains("\"MY DATA\""),
        "the label as it will be written"
    );
    for full in [false, true] {
        let check = ToolRequest::Check {
            device: "/dev/sdb".into(),
            full,
        };
        assert_eq!(check.erases(), Some("/dev/sdb"));
        assert!(check.describe().contains("erased"));
        assert_ne!(check.name(), format.name());
    }
}

#[test]
fn requests_and_updates_survive_json() {
    let request = ToolRequest::Backup {
        device: "/dev/sdb".into(),
        dest: "/home/me/a b.img.zst".into(),
        overwrite: true,
    };
    let json = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<ToolRequest>(&json).unwrap(), request);
    for update in [
        ToolUpdate::Stage("x".into()),
        ToolUpdate::Progress {
            fraction: 0.5,
            speed_mb_s: 1.0,
        },
        ToolUpdate::Done("ok".into()),
        ToolUpdate::Failed("no".into()),
    ] {
        let json = serde_json::to_string(&update).unwrap();
        assert_eq!(serde_json::from_str::<ToolUpdate>(&json).unwrap(), update);
    }
}

// ── state ────────────────────────────────────────────────────────────────────

#[test]
fn state_folds_updates_and_never_moves_back() {
    let mut state = ToolState::new(&format("/dev/sdb"));
    assert_eq!(state.name, "Format");
    assert!(state.is_running());
    let progress = |fraction| ToolUpdate::Progress {
        fraction,
        speed_mb_s: 3.0,
    };
    state.apply(&ToolUpdate::Stage("Writing".into()));
    state.apply(&ToolUpdate::Message("a line".into()));
    state.apply(&progress(0.6));
    state.apply(&progress(0.2));
    state.apply(&progress(f32::NAN));
    state.apply(&progress(9.0));
    assert_eq!(
        (state.stage.as_str(), state.message.as_str()),
        ("Writing", "a line")
    );
    assert_eq!(
        state.fraction, 1.0,
        "clamped, and not undone by the lower figure"
    );

    state.apply(&ToolUpdate::Done("made".into()));
    assert_eq!(state.verdict, Some(Ok("made".into())));
    assert!(!state.is_running());

    let mut failed = ToolState::new(&format("/dev/sdb"));
    failed.apply(&progress(0.3));
    failed.apply(&ToolUpdate::Failed("broke".into()));
    assert_eq!(failed.verdict, Some(Err("broke".into())));
    assert_eq!(failed.fraction, 0.3, "a failure is not 100 %");
}

#[test]
fn summaries_are_plain_sentences() {
    let gib = 1024 * 1024 * 1024;
    let genuine = CapacityReport {
        claimed_bytes: 64 * gib,
        usable_bytes: 64 * gib,
        full: false,
        probes: 2049,
        bad_probes: 0,
    };
    assert!(capacity_summary("/dev/sdb", &genuine).contains("genuine"));
    let fake = CapacityReport {
        usable_bytes: 8 * gib,
        bad_probes: 1790,
        ..genuine.clone()
    };
    let text = capacity_summary("/dev/sdb", &fake);
    assert!(
        text.contains("NOT what it claims") && text.contains("1790 of 2049"),
        "{text}"
    );
    let full = CapacityReport {
        full: true,
        ..genuine
    };
    assert!(capacity_summary("/dev/sdb", &full).contains("every byte"));

    let report = FormatReport {
        file_system: "FAT32".into(),
        label: "DATA".into(),
        partition_bytes: 31 * gib,
    };
    let text = format_summary("/dev/sdb", &report);
    assert!(
        text.contains("FAT32") && text.contains("\"DATA\""),
        "{text}"
    );
}

// ── running (on files standing in for drives) ────────────────────────────────

fn file_drive(len: usize) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.bin");
    std::fs::write(&path, vec![0xEEu8; len]).unwrap();
    (dir, path.display().to_string())
}

fn verdict(updates: &[ToolUpdate]) -> &ToolUpdate {
    let verdicts: Vec<_> = updates
        .iter()
        .filter(|u| matches!(u, ToolUpdate::Done(_) | ToolUpdate::Failed(_)))
        .collect();
    assert_eq!(verdicts.len(), 1, "exactly one verdict: {updates:?}");
    assert_eq!(updates.last(), Some(verdicts[0]), "and it comes last");
    verdicts[0]
}

#[test]
fn a_backup_runs_and_says_where_the_image_is() {
    let (dir, device) = file_drive(300_000);
    let dest = dir.path().join("b.img.gz");
    let updates = collect(
        ToolRequest::Backup {
            device,
            dest: dest.clone(),
            overwrite: false,
        },
        false,
    );
    let ToolUpdate::Done(summary) = verdict(&updates) else {
        panic!("{updates:?}");
    };
    assert!(
        summary.contains("b.img.gz") && summary.contains("SHA-256"),
        "{summary}"
    );
    assert!(dest.is_file());
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ToolUpdate::Progress { fraction, .. } if *fraction == 1.0))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_format_and_a_check_run_and_report() {
    let (_dir, device) = file_drive(64 * 1024 * 1024);
    let updates = collect(
        ToolRequest::Format {
            device: device.clone(),
            label: "usb".into(),
        },
        false,
    );
    let ToolUpdate::Done(summary) = verdict(&updates) else {
        panic!("{updates:?}");
    };
    assert!(summary.contains("\"USB\""), "{summary}");
    assert!(updates.iter().any(|u| matches!(u, ToolUpdate::Stage(_))));

    let updates = collect(
        ToolRequest::Check {
            device,
            full: false,
        },
        false,
    );
    let ToolUpdate::Done(summary) = verdict(&updates) else {
        panic!("{updates:?}");
    };
    assert!(summary.contains("genuine"), "{summary}");
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ToolUpdate::Progress { .. }))
    );
}

#[test]
fn a_cancelled_tool_says_cancelled_whatever_it_was() {
    let (dir, device) = file_drive(64 * 1024 * 1024);
    for request in [
        ToolRequest::Backup {
            device: device.clone(),
            dest: dir.path().join("b.img"),
            overwrite: false,
        },
        ToolRequest::Check {
            device: device.clone(),
            full: false,
        },
    ] {
        let updates = collect(request.clone(), true);
        assert_eq!(
            verdict(&updates),
            &ToolUpdate::Failed(CANCELLED_MSG.into()),
            "{request:?}"
        );
    }
    assert!(!dir.path().join("b.img").exists());
}

#[test]
fn failures_end_the_stream_with_a_reason() {
    let updates = collect(format("/nonexistent/drive"), false);
    assert!(matches!(verdict(&updates), ToolUpdate::Failed(_)));
    let updates = collect(
        ToolRequest::Clone {
            source: "/nonexistent/a".into(),
            target: "/nonexistent/b".into(),
        },
        false,
    );
    assert!(matches!(verdict(&updates), ToolUpdate::Failed(_)));
}

#[test]
fn the_simulation_runs_to_the_end_and_stops_on_cancel() {
    let (tx, rx) = mpsc::channel();
    let done = simulate(&format("/dev/sdb"), 0, &AtomicBool::new(false), &tx);
    assert!(done.unwrap().contains("no drive was touched"));
    drop(tx);
    let updates: Vec<_> = rx.into_iter().collect();
    assert!(updates.contains(&ToolUpdate::Progress {
        fraction: 1.0,
        speed_mb_s: 42.0
    }));

    let (tx, _rx) = mpsc::channel();
    let stopped = simulate(&format("/dev/sdb"), 0, &AtomicBool::new(true), &tx);
    assert_eq!(stopped.unwrap_err(), CANCELLED_MSG);
}
