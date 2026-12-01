//! Is the image the file its publisher made?
//!
//! Distributions publish a SHA-256 next to each image — `SHA256SUMS`,
//! `<image>.sha256`, … . When such a file lies next to the image (the
//! downloader puts it there, see [`crate::download`]), the flash pipeline
//! hashes the image file and refuses to write one that does not match: a
//! truncated or corrupted download is caught before the drive is erased.
//!
//! The checksum is of the file **as published** — the compressed file for a
//! compressed image.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// A published checksum for an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    /// Lower-case hex SHA-256.
    pub sha256: String,
    /// Where it was found (a file name, or "given").
    pub origin: String,
}

/// `Some(lower-case hex)` when `text` is a SHA-256 in hex.
pub fn parse_sha256(text: &str) -> Option<String> {
    let text = text.trim();
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

/// Find the SHA-256 of `file_name` in the text of a checksum file.
///
/// Understood: GNU coreutils lines (`<hash>  <name>`, `<hash> *<name>`), BSD
/// lines (`SHA256 (<name>) = <hash>`), and a file that holds nothing but one
/// hash. Names are compared without their directory.
pub fn find_in_sums(text: &str, file_name: &str) -> Option<String> {
    let base = |name: &str| {
        name.trim()
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_string()
    };
    let mut lone = None;
    let mut lines = 0;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        lines += 1;
        // BSD: SHA256 (name) = hash
        if let Some(rest) = line.strip_prefix("SHA256 (")
            && let Some((name, hash)) = rest.rsplit_once(") = ")
        {
            if base(name) == file_name
                && let Some(hash) = parse_sha256(hash)
            {
                return Some(hash);
            }
            continue;
        }
        // GNU: hash, whitespace, optional '*', name
        let (hash, name) = match line.split_once(char::is_whitespace) {
            Some((hash, name)) => (hash, Some(name)),
            None => (line, None),
        };
        let Some(hash) = parse_sha256(hash) else {
            continue;
        };
        match name {
            Some(name) if base(name) == file_name => return Some(hash),
            Some(_) => {}
            None => lone = Some(hash),
        }
    }
    // A file with a single bare hash speaks about the image it sits next to.
    if lines == 1 { lone } else { None }
}

/// Names of checksum files looked for next to an image, most specific first.
pub fn sidecar_names(file_name: &str) -> Vec<String> {
    vec![
        format!("{file_name}.sha256"),
        format!("{file_name}.sha256sum"),
        format!("{file_name}.sha256.txt"),
        "SHA256SUMS".to_string(),
        "SHA256SUMS.txt".to_string(),
        "sha256sum.txt".to_string(),
        "sha256sums.txt".to_string(),
        "CHECKSUM".to_string(),
    ]
}

/// Checksum files larger than this are not ours to read.
const MAX_SUMS_LEN: u64 = 4 * 1024 * 1024;

/// The published SHA-256 of `image`, from a checksum file next to it.
pub fn find_sidecar(image: &Path) -> Option<Expected> {
    let dir = image.parent()?;
    let file_name = image.file_name()?.to_str()?;
    sidecar_names(file_name).into_iter().find_map(|name| {
        let path = dir.join(&name);
        let small = path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_SUMS_LEN);
        let text = small
            .then(|| std::fs::read_to_string(&path).ok())
            .flatten()?;
        find_in_sums(&text, file_name).map(|sha256| Expected {
            sha256,
            origin: name,
        })
    })
}

/// SHA-256 (lower-case hex) of a file. `progress` gets `(done, total)` bytes.
pub fn sha256_file(
    path: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Cannot open image: {e}"))?;
    let total = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Flash operation cancelled by user".to_string());
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Read error on image: {e}")),
        };
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// What identifies an unchanged file: path, length, modification time.
type FileKey = (PathBuf, u64, Option<SystemTime>);

/// Hashes already computed in this process. A batch flashes one image to
/// several drives; the lanes take this lock in turn, and all but the first
/// find the answer here instead of reading the file again.
static HASHES: Mutex<Option<HashMap<FileKey, String>>> = Mutex::new(None);

fn file_key(path: &Path) -> Option<FileKey> {
    let meta = path.metadata().ok()?;
    Some((path.to_path_buf(), meta.len(), meta.modified().ok()))
}

/// [`sha256_file`], computed once per unchanged file per process.
pub fn sha256_file_cached(
    path: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<String, String> {
    let key = file_key(path);
    let mut cache = HASHES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(key) = &key
        && let Some(hash) = cache.as_ref().and_then(|c| c.get(key))
    {
        return Ok(hash.clone());
    }
    let hash = sha256_file(path, cancel, progress)?;
    if let Some(key) = key {
        cache
            .get_or_insert_with(HashMap::new)
            .insert(key, hash.clone());
    }
    Ok(hash)
}

/// The outcome of checking an image against its published checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// No checksum is published next to the image.
    NoChecksum,
    /// The image matches; the string names where the checksum came from.
    Matches(String),
}

/// Check `image` against `expected`, or against a checksum file next to it.
///
/// `Err` on a mismatch (with both hashes), a read error, or cancellation.
pub fn verify_image(
    image: &Path,
    expected: Option<&Expected>,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<Verdict, String> {
    let found;
    let expected = match expected {
        Some(expected) => expected,
        None => match find_sidecar(image) {
            Some(sidecar) => {
                found = sidecar;
                &found
            }
            None => return Ok(Verdict::NoChecksum),
        },
    };
    let actual = sha256_file_cached(image, cancel, progress)?;
    if actual == expected.sha256 {
        Ok(Verdict::Matches(expected.origin.clone()))
    } else {
        Err(format!(
            "The image does not match its published checksum ({}): expected {}, the file is {}. \
             It is damaged or incomplete — download it again.",
            expected.origin, expected.sha256, actual
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    /// SHA-256 of "hello".
    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn a_hash_is_64_hex_digits() {
        assert_eq!(
            parse_sha256(&format!("  {} \n", A.to_uppercase())).as_deref(),
            Some(A)
        );
        for bad in [
            "",
            "abc",
            &A[..63],
            &format!("{A}a"),
            &format!("{}g", &A[..63]),
        ] {
            assert_eq!(parse_sha256(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn gnu_and_bsd_lines_are_understood() {
        let sums = format!(
            "# comment\n{A}  other.iso\n{B} *debian.iso\nSHA256 (bsd.img) = {A}\nnot a line\n\n"
        );
        assert_eq!(find_in_sums(&sums, "debian.iso").as_deref(), Some(B));
        assert_eq!(find_in_sums(&sums, "other.iso").as_deref(), Some(A));
        assert_eq!(find_in_sums(&sums, "bsd.img").as_deref(), Some(A));
        assert_eq!(find_in_sums(&sums, "missing.iso"), None);
        // a name with its directory, as some mirrors write it
        let with_dir = format!("{A}  ./iso/debian.iso\n");
        assert_eq!(find_in_sums(&with_dir, "debian.iso").as_deref(), Some(A));
        // a name that only ends the same is another file
        assert_eq!(
            find_in_sums(&format!("{A}  xdebian.iso\n"), "debian.iso"),
            None
        );
    }

    #[test]
    fn a_lone_hash_speaks_for_its_neighbour_but_only_alone() {
        assert_eq!(find_in_sums(&format!("{A}\n"), "x.iso").as_deref(), Some(A));
        assert_eq!(find_in_sums(&format!("{A}\n{B}\n"), "x.iso"), None);
        assert_eq!(find_in_sums("", "x.iso"), None);
    }

    fn image_with(dir: &Path, sidecar: Option<(&str, String)>) -> PathBuf {
        let image = dir.join("os.img");
        std::fs::write(&image, b"hello").unwrap();
        if let Some((name, text)) = sidecar {
            std::fs::write(dir.join(name), text).unwrap();
        }
        image
    }

    fn check(image: &Path) -> Result<Verdict, String> {
        verify_image(image, None, &AtomicBool::new(false), |_, _| {})
    }

    #[test]
    fn an_image_without_checksum_file_is_not_checked() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            check(&image_with(dir.path(), None)),
            Ok(Verdict::NoChecksum)
        );
    }

    #[test]
    fn a_matching_sidecar_passes_and_names_its_file() {
        for name in ["os.img.sha256", "SHA256SUMS", "sha256sum.txt"] {
            let dir = tempfile::tempdir().unwrap();
            let image = image_with(dir.path(), Some((name, format!("{HELLO}  os.img\n"))));
            assert_eq!(check(&image), Ok(Verdict::Matches(name.to_string())));
        }
    }

    #[test]
    fn a_mismatch_is_an_error_with_both_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let image = image_with(dir.path(), Some(("SHA256SUMS", format!("{A}  os.img\n"))));
        let err = check(&image).unwrap_err();
        assert!(
            err.contains(A) && err.contains(HELLO) && err.contains("SHA256SUMS"),
            "{err}"
        );
    }

    #[test]
    fn the_specific_sidecar_wins_and_other_files_entries_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let image = image_with(dir.path(), Some(("SHA256SUMS", format!("{A}  os.img\n"))));
        std::fs::write(dir.path().join("os.img.sha256"), format!("{HELLO}\n")).unwrap();
        assert_eq!(check(&image), Ok(Verdict::Matches("os.img.sha256".into())));

        let dir = tempfile::tempdir().unwrap();
        let image = image_with(
            dir.path(),
            Some(("SHA256SUMS", format!("{A}  another.img\n"))),
        );
        assert_eq!(check(&image), Ok(Verdict::NoChecksum));
    }

    #[test]
    fn a_given_checksum_is_used_instead_of_a_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let image = image_with(dir.path(), Some(("SHA256SUMS", format!("{A}  os.img\n"))));
        let given = Expected {
            sha256: HELLO.into(),
            origin: "given".into(),
        };
        let verdict = verify_image(&image, Some(&given), &AtomicBool::new(false), |_, _| {});
        assert_eq!(verdict, Ok(Verdict::Matches("given".into())));
    }

    #[test]
    fn hashing_reports_progress_and_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let image = image_with(dir.path(), None);
        let mut seen = Vec::new();
        let hash = sha256_file(&image, &AtomicBool::new(false), |d, t| seen.push((d, t)));
        assert_eq!(hash.as_deref(), Ok(HELLO));
        assert_eq!(seen.last(), Some(&(5, 5)));
        assert!(
            sha256_file(&image, &AtomicBool::new(true), |_, _| {})
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(sha256_file(&dir.path().join("nope"), &AtomicBool::new(false), |_, _| {}).is_err());
    }

    #[test]
    fn the_cache_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("cached.img");
        std::fs::write(&image, b"hello").unwrap();
        let hash = |p: &Path| sha256_file_cached(p, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert_eq!(hash(&image), HELLO);
        // Second call: answered from the cache — no read, so no progress.
        let mut reads = 0;
        let again = sha256_file_cached(&image, &AtomicBool::new(false), |_, _| reads += 1);
        assert_eq!((again.as_deref(), reads), (Ok(HELLO), 0));
        // Another length is another file.
        std::fs::write(&image, b"hello!").unwrap();
        assert_ne!(hash(&image), HELLO);
    }
}
