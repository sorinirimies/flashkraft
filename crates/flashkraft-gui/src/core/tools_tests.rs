//! Unit tests of [`super`] (`tools.rs`).

use super::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

fn usb(name: &str, path: &str, size_gb: f64) -> DriveInfo {
    DriveInfo::new(name.into(), path.into(), size_gb, path.into())
}

fn drives() -> Vec<DriveInfo> {
    let mut system = usb("Internal", "/dev/sda", 500.0);
    system.is_system = true;
    vec![
        system,
        usb("Ultra", "/dev/sdb", 32.0),
        usb("Cruzer", "/dev/sdc", 16.0),
    ]
}

fn form(kind: ToolKind, drive: &str) -> ToolsUi {
    ToolsUi {
        drive: Some(drive.into()),
        kind,
        ..ToolsUi::default()
    }
}

#[test]
fn the_form_says_what_is_missing() {
    assert_eq!(ToolsUi::default().request().unwrap_err(), "Choose a drive");
    assert!(
        form(ToolKind::Backup, "/dev/sdb")
            .request()
            .unwrap_err()
            .contains("name")
    );
    assert!(
        form(ToolKind::Clone, "/dev/sdb")
            .request()
            .unwrap_err()
            .contains("clone onto")
    );
}

#[test]
fn each_tool_builds_its_request() {
    let mut tools = form(ToolKind::Format, "/dev/sdb");
    tools.label = "DATA".into();
    assert_eq!(
        tools.request(),
        Ok(ToolRequest::Format {
            device: "/dev/sdb".into(),
            label: "DATA".into()
        })
    );
    for (kind, full) in [(ToolKind::Check, false), (ToolKind::CheckFull, true)] {
        assert_eq!(
            form(kind, "/dev/sdb").request(),
            Ok(ToolRequest::Check {
                device: "/dev/sdb".into(),
                full
            })
        );
    }
    let mut clone = form(ToolKind::Clone, "/dev/sdc");
    clone.target = Some("/dev/sdb".into());
    assert_eq!(
        clone.request(),
        Ok(ToolRequest::Clone {
            source: "/dev/sdc".into(),
            target: "/dev/sdb".into()
        })
    );
}

#[test]
fn a_backup_notices_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("old.img");
    std::fs::write(&existing, b"x").unwrap();
    for (path, overwrite) in [(dir.path().join("new.img"), false), (existing, true)] {
        let mut tools = form(ToolKind::Backup, "/dev/sdb");
        tools.dest = format!("  {}  ", path.display());
        assert_eq!(
            tools.request(),
            Ok(ToolRequest::Backup {
                device: "/dev/sdb".into(),
                dest: path,
                overwrite
            })
        );
    }
}

#[test]
fn only_a_request_that_may_run_is_put_up_for_review() {
    let drives = drives();
    let mut ok = form(ToolKind::Check, "/dev/sdb");
    ok.review(&drives);
    assert!(ok.review.is_some() && ok.refusal.is_none());

    let mut system = form(ToolKind::Format, "/dev/sda");
    system.review(&drives);
    assert!(system.review.is_none());
    assert!(system.refusal.as_ref().unwrap().contains("system drive"));

    let mut small = form(ToolKind::Clone, "/dev/sdb");
    small.target = Some("/dev/sdc".into());
    small.review(&drives);
    assert!(small.refusal.as_ref().unwrap().contains("too small"));

    let mut incomplete = ToolsUi::default();
    incomplete.review(&drives);
    assert_eq!(incomplete.refusal.as_deref(), Some("Choose a drive"));
}

#[test]
fn starting_checks_once_more_and_gives_the_run_an_identity() {
    let drives = drives();
    let mut tools = form(ToolKind::Check, "/dev/sdb");
    tools.review(&drives);
    tools.start(&drives);
    assert!(tools.is_busy());
    assert_eq!(tools.run_id, 1);
    assert!(tools.running.is_some() && tools.review.is_none());

    // The drive was unplugged while the request was on screen.
    let mut gone = form(ToolKind::Check, "/dev/sdb");
    gone.review(&drives);
    gone.start(&[]);
    assert!(!gone.is_busy() && gone.running.is_none());
    assert!(
        gone.refusal
            .as_ref()
            .unwrap()
            .contains("not a detected drive")
    );

    // Nothing reviewed: nothing starts.
    let mut nothing = form(ToolKind::Check, "/dev/sdb");
    nothing.start(&drives);
    assert!(nothing.run.is_none());
}

#[test]
fn the_verdict_ends_the_run_and_its_stream() {
    let drives = drives();
    let mut tools = form(ToolKind::Check, "/dev/sdb");
    tools.review(&drives);
    tools.start(&drives);
    tools.apply(&ToolUpdate::Progress {
        fraction: 0.5,
        speed_mb_s: 1.0,
    });
    assert!(tools.is_busy() && tools.running.is_some());
    tools.apply(&ToolUpdate::Done("genuine".into()));
    assert!(!tools.is_busy());
    assert!(tools.running.is_none(), "the subscription ends");
    assert_eq!(tools.run.unwrap().verdict, Some(Ok("genuine".into())));
}

#[test]
fn drives_are_listed_with_size_and_device() {
    let choice = DriveChoice::of(&usb("Ultra", "/dev/sdb", 32.0));
    assert_eq!(choice.device, "/dev/sdb");
    let shown = choice.to_string();
    assert!(
        shown.contains("Ultra") && shown.contains("/dev/sdb") && shown.contains("32"),
        "{shown}"
    );
    // Compared as paths: the separator is the platform's.
    assert_eq!(
        PathBuf::from(default_backup_path(
            &usb("Ultra", "/dev/sdb", 32.0),
            Some("/home/me".into())
        )),
        PathBuf::from("/home/me").join("flashkraft-sdb.img.zst")
    );
}

#[test]
fn every_tool_has_a_label_and_a_hint() {
    for kind in ToolKind::ALL {
        assert!(!kind.label().is_empty() && !kind.hint().is_empty());
    }
    assert!(!ToolKind::Backup.hint().contains("Erases"));
    for kind in [ToolKind::Format, ToolKind::Check, ToolKind::CheckFull] {
        assert!(kind.hint().to_lowercase().contains("erase"), "{kind:?}");
    }
}

#[test]
fn the_stream_identity_follows_request_and_attempt() {
    let id = |device: &str, run_id| {
        let data = ToolSubData {
            request: ToolRequest::Check {
                device: device.into(),
                full: false,
            },
            cancel: Arc::new(AtomicBool::new(false)),
            run_id,
        };
        let mut hasher = DefaultHasher::new();
        data.hash(&mut hasher);
        hasher.finish()
    };
    assert_eq!(id("/dev/sdb", 1), id("/dev/sdb", 1));
    assert_ne!(id("/dev/sdb", 1), id("/dev/sdc", 1));
    assert_ne!(id("/dev/sdb", 1), id("/dev/sdb", 2));
    assert!(
        is_verdict(&ToolUpdate::Done("x".into())) && is_verdict(&ToolUpdate::Failed("x".into()))
    );
    assert!(!is_verdict(&ToolUpdate::Stage("x".into())));
}
