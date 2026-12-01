//! The command line, through the real binary, in demo mode: fake drives and
//! simulated writes, but the real argument parsing, checks, confirmation
//! rules, output formats and exit codes.

use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Run `flashkraft-tui <args>` in demo mode with its own settings directory.
fn run(config: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flashkraft-tui"))
        .args(args)
        .env("FLASHKRAFT_DEMO", "1")
        .env("FLASHKRAFT_DEMO_STEP_MS", "1")
        .env("FLASHKRAFT_CONFIG_DIR", config)
        .env("FLASHKRAFT_DOWNLOAD_DIR", config.join("downloads"))
        .stdin(Stdio::null())
        .output()
        .expect("run flashkraft-tui")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn image(dir: &Path) -> String {
    let path = dir.join("os.img");
    std::fs::write(&path, [7u8; 64 * 1024]).expect("write the test image");
    path.display().to_string()
}

#[test]
fn list_prints_the_drives_for_people_and_for_programs() {
    let dir = tempfile::tempdir().unwrap();
    let plain = run(dir.path(), &["list"]);
    assert!(plain.status.success());
    let out = text(&plain.stdout);
    assert!(out.contains("/dev/sdb"), "{out}");
    assert!(
        out.contains("system drive"),
        "the system disk says why not: {out}"
    );

    let json = run(dir.path(), &["list", "--json"]);
    assert!(json.status.success());
    let rows: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    let rows = rows.as_array().expect("an array of drives");
    assert!(
        rows.iter()
            .any(|r| r["device"] == "/dev/sdb" && r["usable"] == true)
    );
    assert!(
        rows.iter()
            .any(|r| r["usable"] == false && r["reason"].is_string())
    );
}

#[test]
fn flash_writes_reports_and_records() {
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path());

    let done = run(
        dir.path(),
        &["flash", &img, "/dev/sdb", "/dev/sdc", "--yes"],
    );
    let err = text(&done.stderr);
    assert_eq!(done.status.code(), Some(0), "{err}");
    assert!(err.contains("/dev/sdb: written and verified"), "{err}");
    assert!(err.contains("/dev/sdc: written and verified"), "{err}");
    assert!(err.contains("100%"), "{err}");
    assert!(done.stdout.is_empty(), "without --json stdout stays empty");

    // Both drives are in the history the interfaces show.
    let settings = std::fs::read_to_string(dir.path().join("web-settings.json"))
        .or_else(|_| std::fs::read_to_string(dir.path().join("tui-settings.json")))
        .expect("a settings file with the history");
    assert_eq!(settings.matches("os.img").count(), 2, "{settings}");
}

#[test]
fn json_progress_is_one_object_per_line_ending_with_the_summary() {
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path());
    let done = run(dir.path(), &["flash", &img, "/dev/sdb", "-y", "--json"]);
    assert_eq!(done.status.code(), Some(0), "{}", text(&done.stderr));

    let lines: Vec<serde_json::Value> = text(&done.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("every line is JSON"))
        .collect();
    assert!(lines.len() > 2);
    let last = lines.last().unwrap();
    assert_eq!(last["Finished"]["succeeded"][0], "/dev/sdb", "{last}");
    assert!(
        lines
            .iter()
            .any(|l| l["Target"]["update"]["Progress"].is_object())
    );
}

#[test]
fn nothing_is_erased_without_yes_when_nobody_can_be_asked() {
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path());
    let refused = run(dir.path(), &["flash", &img, "/dev/sdb"]);
    assert_eq!(refused.status.code(), Some(2));
    let err = text(&refused.stderr);
    assert!(err.contains("--yes"), "{err}");
    assert!(err.contains("/dev/sdb"), "the drive is named: {err}");
}

#[test]
fn refusals_exit_with_2_and_say_why() {
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path());
    let cases: &[(&[&str], &str)] = &[
        (&["flash", &img, "/dev/nvme0n1", "-y"], "system drive"),
        (
            &["flash", &img, "/etc/passwd", "-y"],
            "not a detected drive",
        ),
        (
            &["flash", "/nonexistent/a.iso", "/dev/sdb", "-y"],
            "not found",
        ),
        (
            &["flash", &img, "/dev/sdb", "-y", "--sha256", "xyz"],
            "64 hexadecimal",
        ),
        (&["clone", "/dev/sdb", "/dev/sdc", "-y"], "demo mode"),
        (
            &["backup", "/dev/sdb", "/tmp/flashkraft-never-written.img"],
            "demo mode",
        ),
        (&["format", "/dev/sdb", "-y"], "demo mode"),
        (&["check", "/dev/sdb", "-y"], "demo mode"),
    ];
    for (args, reason) in cases {
        let out = run(dir.path(), args);
        let err = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains(reason), "{args:?}: {err}");
    }
    assert!(!Path::new("/tmp/flashkraft-never-written.img").exists());
}

#[test]
fn a_given_checksum_must_match() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hello.img");
    std::fs::write(&path, b"hello").unwrap();
    let img = path.display().to_string();
    let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    let ok = run(
        dir.path(),
        &["flash", &img, "/dev/sdb", "-y", "--sha256", hello],
    );
    assert_eq!(ok.status.code(), Some(0), "{}", text(&ok.stderr));
    assert!(text(&ok.stderr).contains("matches the given SHA-256"));

    let wrong = "0".repeat(64);
    let bad = run(
        dir.path(),
        &["flash", &img, "/dev/sdb", "-y", "--sha256", &wrong],
    );
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad.stderr).contains("does not match"));
}

#[test]
fn help_and_version_describe_the_commands() {
    let dir = tempfile::tempdir().unwrap();
    let help = run(dir.path(), &["--help"]);
    assert!(help.status.success());
    let out = text(&help.stdout);
    for command in ["list", "flash", "clone", "backup", "format", "check"] {
        assert!(out.contains(command), "{command} missing from --help");
    }
    let version = run(dir.path(), &["--version"]);
    assert!(text(&version.stdout).contains(env!("CARGO_PKG_VERSION")));
    // Usage errors are clap's: status 2.
    assert_eq!(run(dir.path(), &["flash"]).status.code(), Some(2));
    assert_eq!(run(dir.path(), &["no-such-command"]).status.code(), Some(2));
}
