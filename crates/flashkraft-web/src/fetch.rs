//! Flash from a URL: the server downloads the image, then the page flashes
//! the file like any other.
//!
//! One download at a time. It is started, watched and stopped through
//!
//! | Route | Does |
//! |---|---|
//! | `POST /api/download` `{ "url": … }` | start (needs the flash guards) |
//! | `GET /api/download` | status |
//! | `POST /api/download/cancel` | stop (needs the flash guards) |
//!
//! Starting needs the same guards as flashing (loopback, `Host`, token):
//! the request makes the server fetch an address and write a file, which no
//! other page may trigger. The work itself is `flashkraft_core::download` —
//! resumable, with the publisher's checksum fetched and checked.

use std::path::Path;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use flashkraft_core::download::{self, DownloadState, DownloadUpdate};
use serde::{Deserialize, Serialize};

use crate::flash::Reject;

/// Body of `POST /api/download`.
#[derive(Debug, Clone, Deserialize)]
pub struct DownloadRequest {
    pub url: String,
}

/// The one download the server runs at a time.
#[derive(Debug)]
struct Job {
    url: String,
    state: DownloadState,
    cancel: Arc<AtomicBool>,
    /// `None` while it runs; then the path of the image or what went wrong.
    verdict: Option<Result<String, String>>,
}

/// What `GET /api/download` returns.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct DownloadStatus {
    /// A download was started since the server came up.
    pub present: bool,
    pub running: bool,
    pub url: String,
    pub name: String,
    pub bytes: u64,
    pub total: Option<u64>,
    /// `0.0–1.0`; `None` while the size is unknown.
    pub fraction: Option<f64>,
    pub speed_mb_s: f32,
    pub message: String,
    /// The finished image, ready to be flashed.
    pub path: Option<String>,
    pub error: Option<String>,
    /// The failure was the user's own cancel.
    pub cancelled: bool,
}

/// Holds the download job.
#[derive(Debug, Default)]
pub struct Manager {
    job: Mutex<Option<Job>>,
}

static MANAGER: OnceLock<Manager> = OnceLock::new();

/// The process-wide download manager.
pub fn manager() -> &'static Manager {
    MANAGER.get_or_init(Manager::default)
}

impl Manager {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Job>> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start downloading `url` into `dir`. Refused while another runs.
    pub fn start(&'static self, url: &str, dir: &Path) -> Result<(), Reject> {
        let url = url.trim();
        if !download::is_url(url) {
            return Err(Reject {
                status: 400,
                message: "the address must start with https:// or http://".into(),
            });
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut job = self.lock();
            if job.as_ref().is_some_and(|j| j.verdict.is_none()) {
                return Err(Reject {
                    status: 409,
                    message: "a download is already running".into(),
                });
            }
            *job = Some(Job {
                url: url.to_string(),
                state: DownloadState::new(url),
                cancel: cancel.clone(),
                verdict: None,
            });
        }
        let updates = download::spawn_download(url, dir, cancel);
        let spawned = std::thread::Builder::new()
            .name("flashkraft-web-download".into())
            .spawn(move || self.drain(updates));
        if let Err(e) = spawned {
            let reason = format!("could not start the download thread: {e}");
            self.finish(Err(reason.clone()));
            return Err(Reject {
                status: 500,
                message: reason,
            });
        }
        Ok(())
    }

    /// Fold the updates into the job until its verdict.
    fn drain(&self, updates: std::sync::mpsc::Receiver<DownloadUpdate>) {
        for update in updates {
            match update {
                DownloadUpdate::Done(path) => {
                    return self.finish(Ok(path.display().to_string()));
                }
                DownloadUpdate::Failed(error) => return self.finish(Err(error)),
                progress => {
                    if let Some(job) = self.lock().as_mut() {
                        job.state.apply(&progress);
                    }
                }
            }
        }
        self.finish(Err("the download ended unexpectedly".into()));
    }

    fn finish(&self, verdict: Result<String, String>) {
        if let Some(job) = self.lock().as_mut()
            && job.verdict.is_none()
        {
            job.cancel.store(true, Ordering::SeqCst);
            job.verdict = Some(verdict);
        }
    }

    /// Ask the running download to stop. Returns whether there was one.
    pub fn cancel(&self) -> bool {
        match self.lock().as_ref() {
            Some(job) if job.verdict.is_none() => {
                job.cancel.store(true, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }

    pub fn status(&self) -> DownloadStatus {
        let job = self.lock();
        let Some(job) = job.as_ref() else {
            return DownloadStatus::default();
        };
        let (path, error) = match &job.verdict {
            Some(Ok(path)) => (Some(path.clone()), None),
            Some(Err(error)) => (None, Some(error.clone())),
            None => (None, None),
        };
        DownloadStatus {
            present: true,
            running: job.verdict.is_none(),
            url: job.url.clone(),
            name: job.state.name.clone(),
            bytes: job.state.bytes,
            total: job.state.total,
            fraction: job.state.fraction(),
            speed_mb_s: job.state.speed_mb_s,
            message: job.state.message.clone(),
            cancelled: error.as_deref() == Some(download::CANCELLED_MSG),
            path,
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaked() -> &'static Manager {
        Box::leak(Box::default())
    }

    fn wait_until_finished(m: &Manager) -> DownloadStatus {
        for _ in 0..500 {
            let status = m.status();
            if status.present && !status.running {
                return status;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the download never finished: {:?}", m.status());
    }

    #[test]
    fn nothing_started_is_an_empty_status() {
        let m = leaked();
        assert_eq!(m.status(), DownloadStatus::default());
        assert!(!m.cancel());
    }

    #[test]
    fn only_urls_are_downloaded() {
        let m = leaked();
        let dir = tempfile::tempdir().unwrap();
        for bad in ["/etc/passwd", "file:///etc/passwd", "ftp://e.org/a.iso", ""] {
            let err = m.start(bad, dir.path()).unwrap_err();
            assert_eq!(err.status, 400, "{bad:?}");
        }
        assert!(!m.status().present, "nothing was started");
    }

    #[test]
    fn a_failed_download_is_reported_and_frees_the_slot() {
        // Nobody listens here.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}/os.img");
        let m = leaked();
        let dir = tempfile::tempdir().unwrap();

        m.start(&url, dir.path()).unwrap();
        let status = wait_until_finished(m);
        assert_eq!(
            (status.url.as_str(), status.name.as_str()),
            (url.as_str(), "os.img")
        );
        assert!(status.error.as_ref().unwrap().contains("Download failed"));
        assert!(status.path.is_none() && !status.cancelled);

        // The slot is free for the next attempt.
        m.start(&url, dir.path()).unwrap();
        wait_until_finished(m);
    }

    #[test]
    fn a_second_download_waits_for_the_first_and_cancel_stops_it() {
        // A server that accepts and then says nothing.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let held: Vec<_> = listener.incoming().flatten().collect();
            drop(held);
        });
        let url = format!("http://127.0.0.1:{port}/os.img");
        let m = leaked();
        let dir = tempfile::tempdir().unwrap();

        m.start(&url, dir.path()).unwrap();
        assert!(m.status().running);
        assert_eq!(m.start(&url, dir.path()).unwrap_err().status, 409);

        assert!(m.cancel());
        let status = wait_until_finished(m);
        assert!(status.cancelled);
        assert_eq!(status.error.as_deref(), Some(download::CANCELLED_MSG));
        assert!(!m.cancel(), "nothing left to cancel");
    }
}
