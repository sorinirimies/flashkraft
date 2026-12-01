//! Flash from a URL: fetch the image, then flash the file.
//!
//! The image is downloaded to a local directory first and flashed from
//! there, rather than streamed to the drive:
//!
//! - a connection that drops does not leave a half-written drive — the
//!   download resumes where it stopped (`Range`), also after a restart;
//! - the file's published checksum is checked **before** a drive is erased;
//! - several drives are flashed from one download.
//!
//! Next to the image the downloader looks for its publisher's checksum
//! (`<url>.sha256`, `SHA256SUMS` in the same directory, …) and stores it as
//! `<image>.sha256`, where [`crate::checksum`] — and so the flash pipeline —
//! finds it. A download that does not match is deleted and reported.
//!
//! Only `http://` and `https://` are accepted. Over plain HTTP the image is
//! only as trustworthy as its checksum, and the checksum came the same way:
//! a warning says so.

use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_LENGTH, RANGE};
use reqwest::{Client, StatusCode};

use crate::checksum;

/// Environment variable that replaces the download directory.
pub const DOWNLOAD_DIR_ENV: &str = "FLASHKRAFT_DOWNLOAD_DIR";

/// What the user sees when a download is cancelled.
pub const CANCELLED_MSG: &str = "Download cancelled";

/// Checksum files larger than this are not fetched.
const MAX_SUMS_LEN: u64 = 4 * 1024 * 1024;

/// A connection that delivers nothing for this long is given up.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How often a quiet connection is left alone before the cancel flag is
/// looked at again.
const CANCEL_POLL: Duration = Duration::from_millis(200);

/// One message of a download. The last one is always `Done` or `Failed`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum DownloadUpdate {
    /// `bytes` of `total` (when the server says how many) are on disk.
    Progress {
        bytes: u64,
        total: Option<u64>,
        speed_mb_s: f32,
    },
    /// A line for the log.
    Message(String),
    /// The image is complete (and matches its checksum, if one was found).
    Done(PathBuf),
    /// The download failed or was cancelled.
    Failed(String),
}

impl DownloadUpdate {
    /// `0.0–1.0` for a progress update with a known total.
    pub fn fraction(&self) -> Option<f32> {
        match self {
            Self::Progress {
                bytes,
                total: Some(total),
                ..
            } if *total > 0 => Some((*bytes as f64 / *total as f64).clamp(0.0, 1.0) as f32),
            _ => None,
        }
    }
}

/// What a front-end shows about a running download: fold the updates in
/// with [`DownloadState::apply`].
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct DownloadState {
    /// Local file name of the image.
    pub name: String,
    /// Bytes on disk so far.
    pub bytes: u64,
    /// Size of the file, when the server says.
    pub total: Option<u64>,
    pub speed_mb_s: f32,
    /// The latest log line (checksum found, resuming, …).
    pub message: String,
}

impl DownloadState {
    /// The state of a download of `url` that has just been started.
    pub fn new(url: &str) -> Self {
        Self {
            name: file_name_from_url(url),
            ..Self::default()
        }
    }

    /// Take in a progress or log update (verdicts are the caller's).
    pub fn apply(&mut self, update: &DownloadUpdate) {
        match update {
            DownloadUpdate::Progress {
                bytes,
                total,
                speed_mb_s,
            } => (self.bytes, self.total, self.speed_mb_s) = (*bytes, *total, *speed_mb_s),
            DownloadUpdate::Message(message) => self.message.clone_from(message),
            DownloadUpdate::Done(_) | DownloadUpdate::Failed(_) => {}
        }
    }

    /// `0.0–1.0`, or `None` while the size is unknown.
    pub fn fraction(&self) -> Option<f64> {
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.bytes as f64 / t as f64).clamp(0.0, 1.0))
    }

    /// `50%  300 / 600 MiB  12.5 MB/s`, or without the percentage while
    /// the size is unknown.
    pub fn summary(&self) -> String {
        let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
        let amount = match (self.fraction(), self.total) {
            (Some(fraction), Some(total)) => format!(
                "{:.0}%  {:.0} / {:.0} MiB",
                fraction * 100.0,
                mib(self.bytes),
                mib(total)
            ),
            _ => format!("{:.0} MiB", mib(self.bytes)),
        };
        format!("{amount}  {:.1} MB/s", self.speed_mb_s)
    }
}

/// `true` when `text` is something to download rather than a path.
pub fn is_url(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// The URL without its query and fragment.
fn without_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

/// Decode `%41`-style escapes; anything malformed is kept as written.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A safe local file name for the image behind `url`: its last path
/// segment, reduced to letters, digits and `. _ - +`. Never empty, never a
/// path, never hidden.
pub fn file_name_from_url(url: &str) -> String {
    let segment = without_query(url.trim())
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let decoded = percent_decode(segment);
    let cleaned: String = decoded
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+') {
                c
            } else {
                '_'
            }
        })
        .take(200)
        .collect();
    let cleaned = cleaned.trim_start_matches('.').to_string();
    // A host name alone ("https://example.org") is not a file name.
    let is_host = !without_query(url).trim_end_matches('/').contains("//")
        || without_query(url)
            .trim_end_matches('/')
            .split("//")
            .nth(1)
            .is_some_and(|rest| !rest.contains('/'));
    if cleaned.is_empty() || is_host {
        "image.img".to_string()
    } else {
        cleaned
    }
}

/// Where downloads go: `$FLASHKRAFT_DOWNLOAD_DIR`, else
/// `<OS cache dir>/flashkraft/downloads`.
pub fn downloads_dir() -> Option<PathBuf> {
    downloads_dir_from(std::env::var_os(DOWNLOAD_DIR_ENV), dirs::cache_dir())
}

/// [`downloads_dir`] from its two inputs (pure).
pub fn downloads_dir_from(
    override_dir: Option<std::ffi::OsString>,
    cache_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    override_dir
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| cache_dir.map(|d| d.join("flashkraft").join("downloads")))
}

/// URLs where the publisher's checksum of `url` may be, most specific first.
pub fn checksum_urls(url: &str) -> Vec<String> {
    let plain = without_query(url.trim());
    let base = plain.rsplit_once('/').map_or(plain, |(base, _)| base);
    let mut urls = vec![format!("{plain}.sha256"), format!("{plain}.sha256sum")];
    urls.extend(
        ["SHA256SUMS", "sha256sum.txt", "SHA256SUMS.txt", "CHECKSUM"]
            .iter()
            .map(|name| format!("{base}/{name}")),
    );
    urls
}

/// Start downloading `url` into `dir` on a thread of its own.
///
/// The receiver gets progress and exactly one final `Done` or `Failed`.
/// Setting `cancel` stops the download; what was fetched stays on disk as
/// `<name>.part` and the next attempt continues from there.
pub fn spawn_download(
    url: &str,
    dir: &Path,
    cancel: Arc<AtomicBool>,
) -> mpsc::Receiver<DownloadUpdate> {
    let (tx, rx) = mpsc::channel();
    let (url, dir) = (url.trim().to_string(), dir.to_path_buf());
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("flashkraft-download".into())
        .spawn(move || {
            let verdict = match download(&url, &dir, &cancel, &tx) {
                Ok(path) => DownloadUpdate::Done(path),
                Err(error) => DownloadUpdate::Failed(error),
            };
            let _ = tx.send(verdict);
        });
    if let Err(error) = spawned {
        let _ = failed.send(DownloadUpdate::Failed(format!(
            "Cannot start the download thread: {error}"
        )));
    }
    rx
}

fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("flashkraft/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        // No overall timeout: an image may take an hour. A connection that
        // goes quiet is given up after STALL_TIMEOUT (see `fetch`).
        .build()
        .map_err(|e| format!("Cannot set up the HTTP client: {e}"))
}

/// Download `url` into `dir`; returns the path of the finished image.
///
/// Blocks until done. Call it from a thread of its own ([`spawn_download`]
/// does), never from inside an async runtime.
pub fn download(
    url: &str,
    dir: &Path,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<DownloadUpdate>,
) -> Result<PathBuf, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Cannot start the download: {e}"))?
        .block_on(download_async(url, dir, cancel, tx))
}

async fn download_async(
    url: &str,
    dir: &Path,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<DownloadUpdate>,
) -> Result<PathBuf, String> {
    let say = |message: String| {
        let _ = tx.send(DownloadUpdate::Message(message));
    };
    if !is_url(url) {
        return Err(format!("Not an http(s) URL: {url}"));
    }
    if url.to_ascii_lowercase().starts_with("http://") {
        say(
            "Warning — plain HTTP: the download and its checksum are not protected in transit"
                .into(),
        );
    }
    std::fs::create_dir_all(dir).map_err(|e| {
        format!(
            "Cannot create the download directory {}: {e}",
            dir.display()
        )
    })?;

    let name = file_name_from_url(url);
    let dest = dir.join(&name);
    let part = dir.join(format!("{name}.part"));
    let sidecar = dir.join(format!("{name}.sha256"));
    let client = client()?;

    if is_complete(&client, url, &dest).await {
        say(format!("{name} is already downloaded"));
    } else {
        fetch(&client, url, &part, cancel, tx).await?;
        std::fs::rename(&part, &dest)
            .map_err(|e| format!("Cannot move the download into place: {e}"))?;
        // A checksum from an earlier, different download must not judge this one.
        let _ = std::fs::remove_file(&sidecar);
    }

    if !sidecar.exists() {
        match fetch_checksum(&client, url, &name).await {
            Some((sha256, origin)) => {
                say(format!("Found the publisher's checksum ({origin})"));
                std::fs::write(&sidecar, format!("{sha256}  {name}\n"))
                    .map_err(|e| format!("Cannot store the checksum: {e}"))?;
            }
            None => say("No published checksum found next to the image".into()),
        }
    }

    // A block map next to the image lets the flash skip its empty blocks.
    if crate::bmap::find(&dest).is_none()
        && let Some((local_name, text)) = fetch_block_map(&client, url, &name).await
    {
        match std::fs::write(dir.join(&local_name), text) {
            Ok(()) => say(format!("Found a block map ({local_name})")),
            Err(e) => say(format!("Warning — could not store the block map: {e}")),
        }
    }

    match checksum::verify_image(&dest, None, cancel, |_, _| {}) {
        Ok(checksum::Verdict::Matches(_)) => say("The download matches its checksum".into()),
        Ok(checksum::Verdict::NoChecksum) => {}
        Err(error) => {
            // Cancelled while hashing: the file is fine, keep it.
            if !cancel.load(Ordering::SeqCst) {
                let _ = std::fs::remove_file(&dest);
                let _ = std::fs::remove_file(&sidecar);
            }
            return Err(error);
        }
    }
    Ok(dest)
}

/// `true` when `dest` exists and is as long as the server says the file is.
async fn is_complete(client: &Client, url: &str, dest: &Path) -> bool {
    let Ok(meta) = dest.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    let head = tokio::time::timeout(STALL_TIMEOUT, client.head(url).send()).await;
    matches!(head, Ok(Ok(r)) if r.status().is_success()
        && content_length(r.headers()) == Some(meta.len()))
}

fn content_length(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Wait for `future`, giving up when `cancel` is set or nothing happens for
/// [`STALL_TIMEOUT`].
async fn guarded<T>(
    future: impl std::future::Future<Output = T>,
    cancel: &AtomicBool,
) -> Result<T, String> {
    let mut future = std::pin::pin!(future);
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED_MSG.to_string());
        }
        match tokio::time::timeout(CANCEL_POLL, &mut future).await {
            Ok(value) => return Ok(value),
            Err(_) if started.elapsed() >= STALL_TIMEOUT => {
                return Err(format!(
                    "Download interrupted: the server sent nothing for {} s. Try again to continue it.",
                    STALL_TIMEOUT.as_secs()
                ));
            }
            Err(_) => {}
        }
    }
}

/// Fetch `url` into `part`, continuing an earlier attempt when the server
/// allows it.
async fn fetch(
    client: &Client,
    url: &str,
    part: &Path,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<DownloadUpdate>,
) -> Result<(), String> {
    let have = part.metadata().map(|m| m.len()).unwrap_or(0);
    let request = async |from: u64| {
        let mut request = client.get(url);
        if from > 0 {
            request = request.header(RANGE, format!("bytes={from}-"));
        }
        guarded(request.send(), cancel)
            .await?
            .map_err(|e| format!("Download failed: {e}"))
    };

    let mut response = request(have).await?;
    // The part we have is not a prefix the server can continue: start over.
    if have > 0 && response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        response = request(0).await?;
    }
    let offset = match response.status() {
        StatusCode::PARTIAL_CONTENT => have,
        status if status.is_success() => 0,
        status => return Err(format!("Download failed: the server answered {status}")),
    };
    if offset > 0 {
        let _ = tx.send(DownloadUpdate::Message(format!(
            "Continuing the download at {} MiB",
            offset / (1024 * 1024)
        )));
    }
    let total = content_length(response.headers()).map(|len| offset + len);

    let cannot_write = |e: std::io::Error| format!("Cannot write {}: {e}", part.display());
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(offset == 0)
        .open(part)
        .map_err(cannot_write)?;
    file.seek(SeekFrom::Start(offset)).map_err(cannot_write)?;

    let mut bytes = offset;
    let start = Instant::now();
    let mut last_report = Instant::now();
    loop {
        let chunk = match guarded(response.chunk(), cancel).await? {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(e) => {
                return Err(format!(
                    "Download interrupted: {e}. Try again to continue it."
                ));
            }
        };
        file.write_all(&chunk).map_err(cannot_write)?;
        bytes += chunk.len() as u64;
        if last_report.elapsed() >= Duration::from_millis(200) {
            last_report = Instant::now();
            let _ = tx.send(DownloadUpdate::Progress {
                bytes,
                total,
                speed_mb_s: speed(bytes - offset, start),
            });
        }
    }
    file.sync_all().map_err(cannot_write)?;

    if let Some(total) = total
        && bytes != total
    {
        return Err(format!(
            "Download interrupted: got {bytes} of {total} bytes. Try again to continue it."
        ));
    }
    let _ = tx.send(DownloadUpdate::Progress {
        bytes,
        total: Some(bytes),
        speed_mb_s: speed(bytes - offset, start),
    });
    Ok(())
}

fn speed(bytes: u64, since: Instant) -> f32 {
    let secs = since.elapsed().as_secs_f32();
    if secs > 0.001 {
        (bytes as f32 / (1024.0 * 1024.0)) / secs
    } else {
        0.0
    }
}

/// The publisher's SHA-256 of the file `name` behind `url`, and the URL it
/// was found at.
async fn fetch_checksum(client: &Client, url: &str, name: &str) -> Option<(String, String)> {
    // The name in a checksum list is the one on the server, not our
    // sanitised local one.
    let remote_name = percent_decode(
        without_query(url)
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(name),
    );
    for sums_url in checksum_urls(url) {
        let Some(text) = fetch_small_text(client, &sums_url).await else {
            continue;
        };
        if let Some(sha256) = checksum::find_in_sums(&text, &remote_name)
            .or_else(|| checksum::find_in_sums(&text, name))
        {
            return Some((sha256, sums_url));
        }
    }
    None
}

/// The publisher's block map of the image behind `url`: the local name to
/// store it under and its text. Only a file that parses as a block map
/// counts — a server's "not found" page does not.
async fn fetch_block_map(client: &Client, url: &str, name: &str) -> Option<(String, String)> {
    let plain = without_query(url.trim()).trim_end_matches('/');
    let (base, remote_name) = plain.rsplit_once('/')?;
    let remote = crate::bmap::candidate_names(remote_name);
    let local = crate::bmap::candidate_names(name);
    for (remote_name, local_name) in remote.into_iter().zip(local) {
        let Some(text) = fetch_small_text(client, &format!("{base}/{remote_name}")).await else {
            continue;
        };
        if crate::bmap::Bmap::parse(&text).is_ok() {
            return Some((local_name, text));
        }
    }
    None
}

/// The body of `url` as text, if it answers 200 with at most
/// [`MAX_SUMS_LEN`] bytes within 20 seconds.
async fn fetch_small_text(client: &Client, url: &str) -> Option<String> {
    let fetch = async {
        let mut response = client.get(url).send().await.ok()?;
        if !response.status().is_success()
            || content_length(response.headers()).is_some_and(|len| len > MAX_SUMS_LEN)
        {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            body.extend_from_slice(&chunk);
            if body.len() as u64 > MAX_SUMS_LEN {
                return None;
            }
        }
        String::from_utf8(body).ok()
    };
    tokio::time::timeout(Duration::from_secs(20), fetch)
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
