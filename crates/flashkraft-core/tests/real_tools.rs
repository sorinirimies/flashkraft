//! Images made by the tools people actually use — `gzip`, `xz`, `bzip2`,
//! `zstd`, `zip` — unpack to the original, and a backup FlashKraft writes is
//! read by those tools.
//!
//! Our own unit tests pack with the same Rust crates that unpack; this is
//! the check against the reference implementations. A tool that is not
//! installed is skipped (and named), never failed.

use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

use flashkraft_core::backup::{BackupUpdate, backup};
use flashkraft_core::image_source::{ImageSource, probe};

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i / 7) % 251) as u8 ^ (i % 13) as u8)
        .collect()
}

fn installed(tool: &str) -> bool {
    let found = Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty());
    if !found {
        eprintln!("skipped: {tool} is not installed");
    }
    found
}

fn run(tool: &str, args: &[&str], dir: &Path) {
    let out = Command::new(tool)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {tool}: {e}"));
    assert!(
        out.status.success(),
        "{tool} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn unpack(path: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    ImageSource::open(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .read_to_end(&mut out)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    out
}

#[test]
fn images_packed_by_the_usual_tools_unpack_to_the_original() {
    let dir = tempfile::tempdir().unwrap();
    // Several megabytes, so multi-block and multi-threaded modes kick in.
    let data = pattern(12 * 1024 * 1024 + 4321);
    let len = Some(data.len() as u64);
    std::fs::write(dir.path().join("os.img"), &data).unwrap();

    // (tool, arguments that keep os.img and write the packed file, result,
    //  whether the unpacked length must be known up front)
    let cases: &[(&str, &[&str], &str, bool)] = &[
        ("gzip", &["-k", "-1", "os.img"], "os.img.gz", false),
        ("bzip2", &["-k", "-1", "os.img"], "os.img.bz2", false),
        ("xz", &["-k", "-1", "os.img"], "os.img.xz", true),
        // Multi-threaded xz writes many blocks; the index still adds up.
        (
            "xz",
            &["-k", "-1", "-T2", "--block-size=1MiB", "-c", "os.img"],
            "",
            true,
        ),
        (
            "zstd",
            &["-q", "-1", "os.img", "-o", "os.img.zst"],
            "os.img.zst",
            false,
        ),
        (
            "zstd",
            &["-q", "-1", "-T2", "-B1MiB", "os.img", "-o", "mt.img.zst"],
            "mt.img.zst",
            false,
        ),
        (
            "zstd",
            &["-q", "--long=27", "os.img", "-o", "long.img.zst"],
            "long.img.zst",
            false,
        ),
        ("zip", &["-q", "os.zip", "os.img"], "os.zip", true),
    ];
    for (tool, args, result, knows_len) in cases {
        if !installed(tool) {
            continue;
        }
        let packed = if result.is_empty() {
            // The tool writes to stdout.
            let out = Command::new(tool)
                .args(*args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(out.status.success());
            let path = dir.path().join("stdout.img.xz");
            std::fs::write(&path, out.stdout).unwrap();
            path
        } else {
            run(tool, args, dir.path());
            dir.path().join(result)
        };
        assert!(
            unpack(&packed) == data,
            "{tool} {args:?}: does not unpack to the original"
        );
        if *knows_len {
            assert_eq!(probe(&packed).unwrap().unpacked_len, len, "{tool} {args:?}");
        }
    }

    // Two compressed files joined are one image (`cat a.gz b.gz`).
    if installed("gzip") {
        let one = std::fs::read(dir.path().join("os.img.gz")).unwrap();
        let joined = dir.path().join("joined.img.gz");
        std::fs::write(&joined, [one.clone(), one].concat()).unwrap();
        assert!(unpack(&joined) == [data.clone(), data.clone()].concat());
    }
}

/// A backup must be readable without FlashKraft.
#[test]
fn backups_are_read_by_the_usual_tools() {
    let dir = tempfile::tempdir().unwrap();
    let data = pattern(9 * 1024 * 1024 + 99);
    let drive = dir.path().join("drive.bin");
    std::fs::write(&drive, &data).unwrap();

    let cases: &[(&str, &str, &[&str])] = &[
        ("gzip", "b.img.gz", &["-dc", "b.img.gz"]),
        ("zstd", "b.img.zst", &["-dc", "b.img.zst"]),
        ("xz", "b.img.xz", &["-dc", "b.img.xz"]),
    ];
    for (tool, name, args) in cases {
        if !installed(tool) {
            continue;
        }
        let dest = dir.path().join(name);
        let (tx, _rx) = mpsc::channel();
        let done = backup(
            drive.to_str().unwrap(),
            &dest,
            false,
            &AtomicBool::new(false),
            &tx,
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let BackupUpdate::Done { sha256, .. } = done else {
            panic!("{name}: no verdict");
        };

        let out = Command::new(tool)
            .args(*args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{tool} cannot read {name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stdout == data,
            "{tool} unpacks {name} to something else"
        );

        // The stored checksum is what `sha256sum -c` expects.
        if installed("sha256sum") {
            let sums = std::fs::read_to_string(dir.path().join(format!("{name}.sha256"))).unwrap();
            assert_eq!(sums, format!("{sha256}  {name}\n"));
            run("sha256sum", &["-c", &format!("{name}.sha256")], dir.path());
        }
    }
}
