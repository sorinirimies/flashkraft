//! Unit tests of [`super`] (`cli.rs`).

use super::*;
use clap::CommandFactory;

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("flashkraft-tui").chain(args.iter().copied()))
}

/// Run a command with captured output and the given answers on "stdin".
fn run_captured(command: &Command, answers: Option<&str>) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut reader = answers.map(|a| std::io::Cursor::new(a.as_bytes().to_vec()));
    let code = run(
        command,
        Io {
            out: &mut out,
            err: &mut err,
            answers: reader.as_mut().map(|r| r as &mut dyn BufRead),
        },
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

fn usb(path: &str, size_gb: f64) -> DriveInfo {
    DriveInfo::new(format!("Stick {path}"), path.into(), size_gb, path.into())
}

#[test]
fn the_command_line_is_well_formed() {
    Cli::command().debug_assert();
}

#[test]
fn no_arguments_means_the_interface() {
    assert!(parse(&[]).unwrap().command.is_none());
}

#[test]
fn flash_takes_an_image_and_at_least_one_drive() {
    let cli = parse(&["flash", "a.iso", "/dev/sdb", "/dev/sdc", "--yes", "--json"]).unwrap();
    let Some(Command::Flash(args)) = cli.command else {
        panic!("expected flash");
    };
    assert_eq!(args.image, "a.iso");
    assert_eq!(args.drives, ["/dev/sdb", "/dev/sdc"]);
    assert!(args.common.yes && args.common.json && args.sha256.is_none());

    assert!(parse(&["flash", "a.iso"]).is_err(), "a drive is required");
    assert!(parse(&["flash"]).is_err());
    let short = parse(&["flash", "a.iso", "/dev/sdb", "-y", "--sha256", "abc"]).unwrap();
    let Some(Command::Flash(args)) = short.command else {
        panic!("expected flash");
    };
    assert!(args.common.yes);
    assert_eq!(args.sha256.as_deref(), Some("abc"));
}

#[test]
fn clone_and_backup_parse() {
    let Some(Command::Clone(args)) = parse(&["clone", "/dev/sdb", "/dev/sdc"]).unwrap().command
    else {
        panic!("expected clone");
    };
    assert_eq!((args.source.as_str(), args.drives.len()), ("/dev/sdb", 1));
    assert!(parse(&["clone", "/dev/sdb"]).is_err());

    let Some(Command::Backup(args)) = parse(&["backup", "/dev/sdb", "b.img.zst", "--overwrite"])
        .unwrap()
        .command
    else {
        panic!("expected backup");
    };
    assert_eq!(args.file, PathBuf::from("b.img.zst"));
    assert!(args.overwrite && !args.json);
    assert!(parse(&["backup", "/dev/sdb"]).is_err());
}

#[test]
fn only_commands_that_open_a_device_ask_for_root() {
    let command = |args: &[&str]| parse(args).unwrap().command.unwrap();
    assert!(!command(&["list"]).needs_root(false));
    assert!(command(&["flash", "a", "b"]).needs_root(false));
    assert!(command(&["clone", "a", "b"]).needs_root(false));
    assert!(command(&["backup", "a", "b"]).needs_root(false));
    // Demo mode never opens a device.
    assert!(!command(&["flash", "a", "b"]).needs_root(true));
}

#[test]
fn drive_rows_say_which_drives_can_be_used_and_why_not() {
    let mut system = usb("/dev/sda", 500.0);
    system.is_system = true;
    let mut mounted = usb("/dev/sdb", 32.0);
    mounted.mount_point = "/media/me/stick".into();
    let rows = drive_rows(&[system, mounted]);

    assert!(!rows[0].usable);
    assert!(rows[0].reason.as_ref().unwrap().contains("system drive"));
    assert_eq!(rows[0].mount_point, None, "not mounted: no mount point");

    assert!(rows[1].usable && rows[1].reason.is_none());
    assert_eq!(rows[1].mount_point.as_deref(), Some("/media/me/stick"));
    assert_eq!(rows[1].size_bytes, 32 * 1024 * 1024 * 1024);
    let json = serde_json::to_value(&rows[1]).unwrap();
    assert_eq!(json["device"], "/dev/sdb");
}

// ── confirmation ─────────────────────────────────────────────────────────────

fn confirm_with(yes: bool, answers: Option<&str>) -> (Result<(), String>, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut reader = answers.map(|a| std::io::Cursor::new(a.as_bytes().to_vec()));
    let mut io = Io {
        out: &mut out,
        err: &mut err,
        answers: reader.as_mut().map(|r| r as &mut dyn BufRead),
    };
    let result = confirm(&[usb("/dev/sdb", 8.0), usb("/dev/sdc", 8.0)], yes, &mut io);
    (result, String::from_utf8(err).unwrap())
}

#[test]
fn yes_on_the_command_line_asks_nothing() {
    let (result, shown) = confirm_with(true, None);
    assert_eq!(result, Ok(()));
    assert!(shown.is_empty());
}

#[test]
fn without_yes_and_without_a_terminal_nothing_is_erased() {
    let (result, shown) = confirm_with(false, None);
    let refusal = result.unwrap_err();
    assert!(
        refusal.contains("--yes") && refusal.contains("2 drives"),
        "{refusal}"
    );
    assert!(shown.contains("/dev/sdb") && shown.contains("/dev/sdc"));
}

#[test]
fn at_a_terminal_only_a_typed_yes_goes_on() {
    let (result, shown) = confirm_with(false, Some("yes\n"));
    assert_eq!(result, Ok(()));
    assert!(shown.contains("Everything on 2 drives will be erased"));

    for answer in ["y\n", "YES\n", "no\n", "\n", ""] {
        let (result, _) = confirm_with(false, Some(answer));
        assert!(result.unwrap_err().contains("not confirmed"), "{answer:?}");
    }
}

// ── refusals that touch nothing ──────────────────────────────────────────────

fn flash_command(image: &str, drive: &str, extra: &[&str]) -> Command {
    let mut args = vec!["flash", image, drive];
    args.extend_from_slice(extra);
    parse(&args).unwrap().command.unwrap()
}

#[test]
fn a_missing_image_is_refused() {
    let (code, out, err) = run_captured(
        &flash_command("/nonexistent/a.iso", "/dev/sdz", &["-y"]),
        None,
    );
    assert_eq!(code, EXIT_REFUSED);
    assert!(err.contains("image file not found"), "{err}");
    assert!(out.is_empty());
}

#[test]
fn a_malformed_or_wrong_checksum_is_refused_before_any_drive_is_looked_at() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("a.img");
    std::fs::write(&image, b"hello").unwrap();
    let image = image.to_str().unwrap();

    let (code, _, err) = run_captured(
        &flash_command(image, "/dev/sdz", &["-y", "--sha256", "abc"]),
        None,
    );
    assert_eq!(code, EXIT_REFUSED);
    assert!(err.contains("64 hexadecimal digits"), "{err}");

    let wrong = "0".repeat(64);
    let (code, _, err) = run_captured(
        &flash_command(image, "/dev/sdz", &["-y", "--sha256", &wrong]),
        None,
    );
    assert_eq!(code, EXIT_REFUSED);
    assert!(err.contains("does not match"), "{err}");
}

#[test]
fn a_drive_that_is_not_detected_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("a.img");
    std::fs::write(&image, [0u8; 4096]).unwrap();
    let victim = dir.path().join("victim.bin");
    std::fs::write(&victim, b"precious").unwrap();

    // A regular file is never a drive, whatever --yes says.
    let command = flash_command(image.to_str().unwrap(), victim.to_str().unwrap(), &["-y"]);
    let (code, _, err) = run_captured(&command, None);
    assert_eq!(code, EXIT_REFUSED);
    assert!(err.contains("not a detected drive"), "{err}");
    assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
}

#[test]
fn a_container_that_cannot_be_unpacked_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("vm.qcow2");
    std::fs::write(&image, b"QFI\xfb\0\0\0\x03").unwrap();
    let (code, _, err) = run_captured(
        &flash_command(image.to_str().unwrap(), "/dev/sdz", &["-y"]),
        None,
    );
    assert_eq!(code, EXIT_REFUSED);
    assert!(err.contains("qcow2"), "{err}");
}

#[test]
fn clone_and_backup_only_take_detected_drives() {
    let clone = parse(&[
        "clone",
        "/dev/flashkraft-nope",
        "/dev/flashkraft-nope2",
        "-y",
    ])
    .unwrap()
    .command
    .unwrap();
    let (code, _, err) = run_captured(&clone, None);
    assert_eq!(code, EXIT_REFUSED);
    assert!(
        err.contains("not a detected drive") || err.contains("demo mode"),
        "{err}"
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("b.img");
    let backup = parse(&["backup", "/etc/passwd", file.to_str().unwrap()])
        .unwrap()
        .command
        .unwrap();
    let (code, _, err) = run_captured(&backup, None);
    assert_eq!(code, EXIT_REFUSED);
    assert!(
        err.contains("not a detected drive") || err.contains("demo mode"),
        "{err}"
    );
    assert!(!file.exists());
}

#[test]
fn detected_finds_a_drive_by_its_exact_path() {
    let drives = [usb("/dev/sdb", 8.0)];
    assert_eq!(
        detected(&drives, "/dev/sdb").unwrap().device_path,
        "/dev/sdb"
    );
    assert!(
        detected(&drives, "/dev/sdb1")
            .unwrap_err()
            .contains("not a detected drive")
    );
}

// ── format, check ────────────────────────────────────────────────────────────

#[test]
fn format_and_check_parse() {
    let Some(Command::Format(args)) = parse(&["format", "/dev/sdb"]).unwrap().command else {
        panic!("expected format");
    };
    assert_eq!(args.label, "FLASHKRAFT");
    assert!(!args.common.yes);
    let Some(Command::Format(args)) = parse(&["format", "/dev/sdb", "--label", "DATA", "-y"])
        .unwrap()
        .command
    else {
        panic!("expected format");
    };
    assert_eq!(args.label, "DATA");

    let Some(Command::Check(args)) = parse(&["check", "/dev/sdb", "--full", "--json"])
        .unwrap()
        .command
    else {
        panic!("expected check");
    };
    assert!(args.full && args.common.json);
    assert!(parse(&["check"]).is_err() && parse(&["format"]).is_err());
    assert!(
        parse(&["check", "/dev/sdb"])
            .unwrap()
            .command
            .unwrap()
            .needs_root(false)
    );
}

#[test]
fn format_and_check_only_take_detected_drives() {
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim.bin");
    std::fs::write(&victim, b"precious").unwrap();
    for name in ["format", "check"] {
        let command = parse(&[name, victim.to_str().unwrap(), "-y"])
            .unwrap()
            .command
            .unwrap();
        let (code, _, err) = run_captured(&command, None);
        assert_eq!(code, EXIT_REFUSED, "{name}");
        assert!(
            err.contains("not a detected drive") || err.contains("demo mode"),
            "{name}: {err}"
        );
    }
    assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
}

#[test]
fn the_capacity_verdict_is_plain() {
    use flashkraft_core::flash_helper::tools::CapacityReport;
    let gib = 1024 * 1024 * 1024;
    let genuine = CapacityReport {
        claimed_bytes: 64 * gib,
        usable_bytes: 64 * gib,
        full: false,
        probes: 2049,
        bad_probes: 0,
    };
    let text = capacity_verdict("/dev/sdb", &genuine);
    assert!(
        text.contains("genuine") && text.contains("samples"),
        "{text}"
    );
    assert!(
        capacity_verdict(
            "/dev/sdb",
            &CapacityReport {
                full: true,
                ..genuine.clone()
            }
        )
        .contains("every byte")
    );

    let fake = CapacityReport {
        usable_bytes: 8 * gib,
        bad_probes: 1790,
        ..genuine
    };
    let text = capacity_verdict("/dev/sdb", &fake);
    assert!(text.contains("NOT what it claims"), "{text}");
    assert!(text.contains("1790 of 2049"), "{text}");
}
