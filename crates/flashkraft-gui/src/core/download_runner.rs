//! Download subscription — streams the progress of an image download.
//!
//! The download itself is `flashkraft_core::download`; this module only
//! bridges its blocking channel to Iced, the same way
//! [`crate::core::flash_runner`] does for a flash. The stream ends with one
//! `Done` or `Failed`; setting the cancel token stops the download, and the
//! `Failed("Download cancelled")` that follows is its last word.

use flashkraft_core::download::{DownloadUpdate, spawn_download};
use futures::StreamExt;
use futures::channel::mpsc as futures_mpsc;
use iced::Subscription;
use iced::stream;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};

/// Identifies one download. The cancel token is left out of the hash: its
/// address differs per allocation and would restart the stream.
#[derive(Clone)]
struct DownloadSubData {
    url: String,
    dir: PathBuf,
    cancel: Arc<AtomicBool>,
    run_id: u64,
}

impl Hash for DownloadSubData {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.url.hash(state);
        self.dir.hash(state);
        self.run_id.hash(state);
    }
}

/// Stream [`DownloadUpdate`]s while `url` is downloaded into `dir`.
///
/// `run_id` must change with every attempt, so that trying the same URL
/// again (to continue an interrupted download) starts a fresh stream.
pub fn download_updates(
    url: String,
    dir: PathBuf,
    cancel: Arc<AtomicBool>,
    run_id: u64,
) -> Subscription<DownloadUpdate> {
    Subscription::run_with(
        DownloadSubData {
            url,
            dir,
            cancel,
            run_id,
        },
        build_stream,
    )
}

fn build_stream(
    data: &DownloadSubData,
) -> impl futures::Stream<Item = DownloadUpdate> + Send + 'static + use<> {
    let data = data.clone();
    stream::channel(64, async move |mut output| {
        use futures::SinkExt as _;

        let updates = spawn_download(&data.url, &data.dir, data.cancel.clone());
        let (mut tx, mut rx) = futures_mpsc::channel::<DownloadUpdate>(64);
        let bridge = std::thread::Builder::new()
            .name("flashkraft-download-bridge".into())
            .spawn(move || {
                for update in updates {
                    if futures::executor::block_on(tx.send(update)).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = bridge {
            let _ = output
                .send(DownloadUpdate::Failed(format!(
                    "Cannot start the download bridge thread: {error}"
                )))
                .await;
            return std::future::pending().await;
        }

        let mut finished = false;
        while let Some(update) = rx.next().await {
            finished = is_verdict(&update);
            let _ = output.send(update).await;
            if finished {
                break;
            }
        }
        if !finished {
            let _ = output
                .send(DownloadUpdate::Failed(
                    "The download ended unexpectedly".to_string(),
                ))
                .await;
        }

        // Iced requires the stream future never to return.
        std::future::pending().await
    })
}

/// `true` for the last message of a download.
pub fn is_verdict(update: &DownloadUpdate) -> bool {
    matches!(update, DownloadUpdate::Done(_) | DownloadUpdate::Failed(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;

    fn id(url: &str, dir: &str, run_id: u64) -> u64 {
        let data = DownloadSubData {
            url: url.into(),
            dir: dir.into(),
            cancel: Arc::new(AtomicBool::new(false)),
            run_id,
        };
        let mut hasher = DefaultHasher::new();
        data.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn identity_follows_url_directory_and_attempt_but_not_the_token() {
        let base = id("https://e.org/a.iso", "/d", 1);
        assert_eq!(base, id("https://e.org/a.iso", "/d", 1));
        assert_ne!(base, id("https://e.org/b.iso", "/d", 1));
        assert_ne!(base, id("https://e.org/a.iso", "/e", 1));
        assert_ne!(base, id("https://e.org/a.iso", "/d", 2));
    }

    #[test]
    fn verdicts_end_the_stream() {
        assert!(is_verdict(&DownloadUpdate::Done("/x".into())));
        assert!(is_verdict(&DownloadUpdate::Failed("no".into())));
        assert!(!is_verdict(&DownloadUpdate::Message("hi".into())));
        assert!(!is_verdict(&DownloadUpdate::Progress {
            bytes: 1,
            total: None,
            speed_mb_s: 0.0
        }));
    }
}
