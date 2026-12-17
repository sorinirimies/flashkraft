//! Unit tests of [`super`] (`download.rs`), against a local HTTP server.

use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

/// A file the test server offers.
#[derive(Clone, Default)]
struct Served {
    body: Vec<u8>,
    /// Close the connection after this many body bytes (a dropped link).
    cut_after: Option<usize>,
    /// Ignore `Range` and always answer 200 with the whole file.
    no_ranges: bool,
}

/// A small HTTP/1.1 server: GET and HEAD, `Range: bytes=N-`.
struct Server {
    port: u16,
    files: Arc<Mutex<HashMap<String, Served>>>,
    /// Every request line with its `Range` header, in order.
    log: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let files: Arc<Mutex<HashMap<String, Served>>> = Arc::default();
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let (f, l) = (files.clone(), log.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (f, l) = (f.clone(), l.clone());
                std::thread::spawn(move || serve(stream, &f, &l));
            }
        });
        Self { port, files, log }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn put(&self, path: &str, served: Served) {
        self.files.lock().unwrap().insert(path.to_string(), served);
    }

    fn put_body(&self, path: &str, body: &[u8]) {
        self.put(
            path,
            Served {
                body: body.to_vec(),
                ..Served::default()
            },
        );
    }

    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

fn serve(mut stream: TcpStream, files: &Mutex<HashMap<String, Served>>, log: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut range = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            range = value.trim().trim_end_matches('-').parse::<usize>().ok();
        }
    }
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    log.lock().unwrap().push(match range {
        Some(from) => format!("{method} {path} from {from}"),
        None => format!("{method} {path}"),
    });

    let Some(served) = files.lock().unwrap().get(path).cloned() else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let from = range.filter(|_| !served.no_ranges);
    let (status, body) = match from {
        Some(from) if from > served.body.len() => ("416 Range Not Satisfiable", &[][..]),
        Some(from) => ("206 Partial Content", &served.body[from..]),
        None => ("200 OK", &served.body[..]),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    if method != "HEAD" {
        let send = served
            .cut_after
            .map_or(body, |n| &body[..n.min(body.len())]);
        let _ = stream.write_all(send);
    }
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

/// Run a download to its end; returns the verdict and every message.
fn run(url: &str, dir: &Path) -> (Result<PathBuf, String>, Vec<String>) {
    let (tx, rx) = mpsc::channel();
    let result = download(url, dir, &AtomicBool::new(false), &tx);
    drop(tx);
    let messages = rx
        .into_iter()
        .filter_map(|u| match u {
            DownloadUpdate::Message(m) => Some(m),
            _ => None,
        })
        .collect();
    (result, messages)
}

// ── names and URLs ───────────────────────────────────────────────────────

#[test]
fn urls_are_told_from_paths() {
    for url in [
        "https://example.org/a.iso",
        "  HTTP://example.org/a.iso ",
        "http://x/y",
    ] {
        assert!(is_url(url), "{url}");
    }
    for path in [
        "/home/me/a.iso",
        "a.iso",
        "ftp://example.org/a.iso",
        "file:///a.iso",
        "https",
        "",
    ] {
        assert!(!is_url(path), "{path}");
    }
}

#[test]
fn the_local_name_is_the_last_segment_made_safe() {
    let name = file_name_from_url;
    assert_eq!(
        name("https://example.org/pub/debian-13.iso"),
        "debian-13.iso"
    );
    assert_eq!(
        name("https://example.org/a.img.xz?token=1&x=/etc/passwd#frag"),
        "a.img.xz"
    );
    assert_eq!(name("https://example.org/my%20image.iso"), "my_image.iso");
    assert_eq!(name("https://example.org/dir/"), "dir");
    // never a path, never hidden, never empty
    assert_eq!(
        name("https://example.org/..%2F..%2Fetc%2Fpasswd"),
        "_.._etc_passwd"
    );
    assert_eq!(name("https://example.org/.bashrc"), "bashrc");
    assert_eq!(name("https://example.org"), "image.img");
    assert_eq!(name("https://example.org/"), "image.img");
    assert_eq!(name("https://example.org/%"), "_");
    for url in [
        "https://example.org/a/../b.iso",
        "https://e.org/%2e%2e",
        "https://e.org/a\\b.iso",
    ] {
        let n = name(url);
        assert!(
            !n.contains('/') && !n.contains('\\') && !n.starts_with('.') && !n.is_empty(),
            "{n}"
        );
    }
    assert!(name(&format!("https://e.org/{}", "a".repeat(500))).len() <= 200);
}

#[test]
fn checksum_candidates_sit_next_to_the_image() {
    let urls = checksum_urls("https://example.org/pub/a.iso?mirror=1");
    assert_eq!(urls[0], "https://example.org/pub/a.iso.sha256");
    assert!(
        urls.iter()
            .any(|url| url == "https://example.org/pub/SHA256SUMS")
    );
    assert!(urls.iter().all(|u| !u.contains('?')));
}

#[test]
fn the_download_directory_can_be_overridden() {
    let cache = Some(PathBuf::from("/home/me/.cache"));
    assert_eq!(
        downloads_dir_from(None, cache.clone()),
        Some(PathBuf::from("/home/me/.cache/flashkraft/downloads"))
    );
    assert_eq!(
        downloads_dir_from(Some("/data/images".into()), cache.clone()),
        Some(PathBuf::from("/data/images"))
    );
    assert_eq!(
        downloads_dir_from(Some("".into()), cache),
        Some(PathBuf::from("/home/me/.cache/flashkraft/downloads"))
    );
    assert_eq!(downloads_dir_from(None, None), None);
}

#[test]
fn progress_fraction() {
    let p = |bytes, total| DownloadUpdate::Progress {
        bytes,
        total,
        speed_mb_s: 0.0,
    };
    assert_eq!(p(50, Some(100)).fraction(), Some(0.5));
    assert_eq!(p(500, Some(100)).fraction(), Some(1.0));
    assert_eq!(p(50, None).fraction(), None);
    assert_eq!(p(50, Some(0)).fraction(), None);
    assert_eq!(DownloadUpdate::Message("x".into()).fraction(), None);
}

#[test]
fn state_folds_updates_and_summarises() {
    let mut state = DownloadState::new("https://example.org/pub/debian.iso?x=1");
    assert_eq!(state.name, "debian.iso");
    assert_eq!(state.fraction(), None);
    assert_eq!(state.summary(), "0 MiB  0.0 MB/s");

    state.apply(&DownloadUpdate::Progress {
        bytes: 300 * 1024 * 1024,
        total: Some(600 * 1024 * 1024),
        speed_mb_s: 12.5,
    });
    state.apply(&DownloadUpdate::Message("Found the checksum".into()));
    assert_eq!(state.fraction(), Some(0.5));
    assert_eq!(state.summary(), "50%  300 / 600 MiB  12.5 MB/s");
    assert_eq!(state.message, "Found the checksum");

    // Verdicts change nothing here.
    let before = state.clone();
    state.apply(&DownloadUpdate::Done("/x".into()));
    state.apply(&DownloadUpdate::Failed("no".into()));
    assert_eq!(state, before);
}

// ── downloads ────────────────────────────────────────────────────────────

#[test]
fn a_file_is_downloaded_with_progress_and_no_part_left() {
    let server = Server::start();
    let data = pattern(700_000);
    server.put_body("/pub/os.img", &data);
    let dir = tempfile::tempdir().unwrap();

    let rx = spawn_download(&server.url("/pub/os.img"), dir.path(), Arc::default());
    let updates: Vec<DownloadUpdate> = rx.into_iter().collect();

    let Some(DownloadUpdate::Done(path)) = updates.last() else {
        panic!("expected Done, got {:?}", updates.last());
    };
    assert_eq!(path, &dir.path().join("os.img"));
    assert!(std::fs::read(path).unwrap() == data);
    assert!(!dir.path().join("os.img.part").exists());
    let len = data.len() as u64;
    assert!(updates.iter().any(|u| matches!(
        u,
        DownloadUpdate::Progress { bytes, total: Some(total), .. } if *bytes == len && *total == len
    )));
    assert_eq!(
        updates
            .iter()
            .filter(|u| matches!(u, DownloadUpdate::Done(_) | DownloadUpdate::Failed(_)))
            .count(),
        1,
        "one verdict"
    );
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, DownloadUpdate::Message(m) if m.contains("plain HTTP")))
    );
}

#[test]
fn a_dropped_connection_is_resumed_from_where_it_stopped() {
    let server = Server::start();
    let data = pattern(600_000);
    server.put(
        "/os.img",
        Served {
            body: data.clone(),
            cut_after: Some(250_000),
            ..Served::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/os.img");

    let (first, _) = run(&url, dir.path());
    let error = first.unwrap_err();
    assert!(
        error.contains("interrupted") && error.contains("Try again"),
        "{error}"
    );
    assert_eq!(
        dir.path().join("os.img.part").metadata().unwrap().len(),
        250_000
    );
    assert!(
        !dir.path().join("os.img").exists(),
        "an incomplete file is never the image"
    );

    // The link is back.
    server.put_body("/os.img", &data);
    let (second, messages) = run(&url, dir.path());
    assert!(std::fs::read(second.unwrap()).unwrap() == data);
    assert!(
        server
            .requests()
            .iter()
            .any(|line| line == "GET /os.img from 250000")
    );
    assert!(messages.iter().any(|m| m.contains("Continuing")));
}

#[test]
fn a_server_without_ranges_starts_over() {
    let server = Server::start();
    let data = pattern(100_000);
    server.put(
        "/os.img",
        Served {
            body: data.clone(),
            no_ranges: true,
            ..Served::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("os.img.part"),
        b"stale bytes from another file",
    )
    .unwrap();
    let (result, _) = run(&server.url("/os.img"), dir.path());
    assert!(std::fs::read(result.unwrap()).unwrap() == data);
}

#[test]
fn a_part_longer_than_the_file_starts_over() {
    let server = Server::start();
    let data = pattern(1000);
    server.put_body("/os.img", &data);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("os.img.part"), vec![0u8; 5000]).unwrap();
    let (result, _) = run(&server.url("/os.img"), dir.path());
    assert!(std::fs::read(result.unwrap()).unwrap() == data);
}

#[test]
fn a_complete_download_is_not_fetched_again() {
    let server = Server::start();
    let data = pattern(50_000);
    server.put_body("/os.img", &data);
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/os.img");
    run(&url, dir.path()).0.unwrap();
    let gets = |s: &Server| s.requests().iter().filter(|r| *r == "GET /os.img").count();
    assert_eq!(gets(&server), 1);

    let (again, messages) = run(&url, dir.path());
    assert!(again.is_ok());
    assert_eq!(gets(&server), 1, "only asked for its length");
    assert!(messages.iter().any(|m| m.contains("already downloaded")));

    // The file on the server changed: fetched again.
    server.put_body("/os.img", &pattern(60_000));
    run(&url, dir.path()).0.unwrap();
    assert_eq!(gets(&server), 2);
}

#[test]
fn the_publishers_checksum_is_fetched_stored_and_checked() {
    let server = Server::start();
    let data = pattern(80_000);
    server.put_body("/pub/os.img", &data);
    let sums = format!(
        "{}  other.iso\n{}  os.img\n",
        "0".repeat(64),
        sha256_hex(&data)
    );
    server.put_body("/pub/SHA256SUMS", sums.as_bytes());
    let dir = tempfile::tempdir().unwrap();

    let (result, messages) = run(&server.url("/pub/os.img"), dir.path());
    let path = result.unwrap();
    let stored = std::fs::read_to_string(dir.path().join("os.img.sha256")).unwrap();
    assert_eq!(stored, format!("{}  os.img\n", sha256_hex(&data)));
    assert!(messages.iter().any(|m| m.contains("SHA256SUMS")));
    assert!(messages.iter().any(|m| m.contains("matches its checksum")));
    // …and the flash pipeline finds it there.
    assert!(checksum::find_sidecar(&path).is_some());
}

#[test]
fn a_download_that_does_not_match_its_checksum_is_deleted() {
    let server = Server::start();
    server.put_body("/os.img", &pattern(10_000));
    server.put_body("/os.img.sha256", format!("{}\n", "1".repeat(64)).as_bytes());
    let dir = tempfile::tempdir().unwrap();

    let (result, _) = run(&server.url("/os.img"), dir.path());
    let error = result.unwrap_err();
    assert!(
        error.contains("does not match its published checksum"),
        "{error}"
    );
    assert!(
        !dir.path().join("os.img").exists(),
        "a bad image must not stay"
    );
    assert!(!dir.path().join("os.img.sha256").exists());
}

#[test]
fn without_a_published_checksum_the_download_still_succeeds() {
    let server = Server::start();
    server.put_body("/os.img", &pattern(1000));
    let dir = tempfile::tempdir().unwrap();
    let (result, messages) = run(&server.url("/os.img"), dir.path());
    assert!(result.is_ok());
    assert!(messages.iter().any(|m| m.contains("No published checksum")));
    assert!(!dir.path().join("os.img.sha256").exists());
}

#[test]
fn failures_are_explained() {
    let server = Server::start();
    let dir = tempfile::tempdir().unwrap();
    let (missing, _) = run(&server.url("/nope.img"), dir.path());
    assert!(missing.unwrap_err().contains("404"));

    let (not_url, _) = run("/etc/passwd", dir.path());
    assert!(not_url.unwrap_err().contains("Not an http(s) URL"));

    // Nobody listens on this port.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (refused, _) = run(&format!("http://127.0.0.1:{port}/a.img"), dir.path());
    assert!(refused.unwrap_err().contains("Download failed"));
}

#[test]
fn a_cancelled_download_keeps_its_part_for_later() {
    let server = Server::start();
    server.put_body("/os.img", &pattern(2_000_000));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("os.img.part"), pattern(1000)).unwrap();
    let (tx, _rx) = mpsc::channel();
    let result = download(
        &server.url("/os.img"),
        dir.path(),
        &AtomicBool::new(true),
        &tx,
    );
    assert_eq!(result.unwrap_err(), CANCELLED_MSG);
    assert_eq!(
        dir.path().join("os.img.part").metadata().unwrap().len(),
        1000
    );
    assert!(!dir.path().join("os.img").exists());
}

/// Cancelling while the server is silent must not wait for the server.
#[test]
fn cancel_interrupts_a_stalled_connection() {
    // A server that accepts and then says nothing.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let held: Vec<TcpStream> = listener.incoming().flatten().collect();
        drop(held);
    });
    let dir = tempfile::tempdir().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let rx = spawn_download(
        &format!("http://127.0.0.1:{port}/os.img"),
        dir.path(),
        cancel.clone(),
    );
    std::thread::sleep(Duration::from_millis(300));
    cancel.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let last = rx.into_iter().last();
    assert_eq!(last, Some(DownloadUpdate::Failed(CANCELLED_MSG.into())));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancel must be prompt"
    );
}

#[test]
fn a_block_map_next_to_the_image_is_fetched_too() {
    let server = Server::start();
    server.put_body("/pub/core.wic.gz", &pattern(20_000));
    let bmap = "<bmap><ImageSize>8192</ImageSize><BlockSize>4096</BlockSize>\
                <BlockMap><Range>0</Range></BlockMap></bmap>";
    // Named after the unpacked image, as bmaptool does.
    server.put_body("/pub/core.wic.bmap", bmap.as_bytes());
    let dir = tempfile::tempdir().unwrap();

    let (result, messages) = run(&server.url("/pub/core.wic.gz"), dir.path());
    let image = result.unwrap();
    assert!(
        messages.iter().any(|m| m.contains("block map")),
        "{messages:?}"
    );
    // …where the flash pipeline looks for it.
    let found = crate::bmap::find(&image).expect("the map is next to the image");
    assert_eq!(std::fs::read_to_string(found).unwrap(), bmap);
}

#[test]
fn something_that_is_not_a_block_map_is_not_stored_as_one() {
    let server = Server::start();
    server.put_body("/os.img", &pattern(1000));
    server.put_body(
        "/os.img.bmap",
        b"<html>Not found, but with status 200</html>",
    );
    let dir = tempfile::tempdir().unwrap();
    let (result, _) = run(&server.url("/os.img"), dir.path());
    assert!(crate::bmap::find(&result.unwrap()).is_none());
}
