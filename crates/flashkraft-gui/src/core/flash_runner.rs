//! Flash subscription — streams the progress of a flash to the Iced runtime.
//!
//! One stream serves both the single-drive and the multi-drive flow: every
//! flash is a [`flashkraft_core::spawn_multi_flash`] of one or more devices.
//!
//! ```text
//!   Iced executor                bridge thread            core
//!   ─────────────                ─────────────            ────
//!   rx.next().await  ◄─ futures ─  for update in ─ mpsc ─ spawn_multi_flash()
//!        │              channel       std_rx               (in this process)
//!   MultiUpdate → Message                              or  privileged helper
//!                                                          (a pkexec child)
//! ```
//!
//! The pipeline's channel is a blocking `std::sync::mpsc`. Iced drives
//! subscriptions on a `futures` thread pool, where a blocking `recv` would
//! starve the repaint loop — so a dedicated thread forwards each update into
//! a `futures` channel and applies back-pressure when the UI falls behind.
//!
//! ## Where the flash runs
//!
//! A setuid-root install (or demo mode) flashes in this process. A plain
//! build cannot open raw devices, so the same updates come from a headless
//! child started through `pkexec` — see [`crate::privileged_helper`].
//!
//! ## Cancellation
//!
//! Setting the cancel token asks the pipeline to stop. The stream stays
//! alive until [`MultiUpdate::Finished`] arrives, which is only sent once no
//! drive is being written any more — the UI must not call a flash
//! "cancelled" earlier than that.

use crate::core::message::Message;
use crate::privileged_helper;
use flashkraft_core::flash_helper::can_escalate_in_process;
use flashkraft_core::flash_worker::{CANCELLED_MSG, TERMINATED_MSG};
use flashkraft_core::multi_flash::{DEFAULT_MAX_PARALLEL, MultiSummary, MultiUpdate};
use flashkraft_core::{FlashUpdate, spawn_multi_flash};
use futures::StreamExt;
use futures::channel::mpsc as futures_mpsc;
use iced::Subscription;
use iced::stream;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

// ---------------------------------------------------------------------------
// Subscription identity
// ---------------------------------------------------------------------------

/// Everything the flash stream needs.
///
/// [`Hash`] is implemented by hand so that only the deterministic fields
/// identify the subscription. `cancel_token` is left out: its pointer value
/// differs on every allocation and would defeat subscription deduplication.
#[derive(Clone)]
struct FlashSubData {
    image_path: PathBuf,
    devices: Vec<PathBuf>,
    cancel_token: Arc<AtomicBool>,
    run_id: u64,
}

impl Hash for FlashSubData {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.image_path.hash(state);
        self.devices.hash(state);
        self.run_id.hash(state);
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Stream [`MultiUpdate`]s while `image_path` is flashed to `devices`.
///
/// `run_id` must be incremented on every new flash attempt so that flashing
/// the same image to the same devices twice creates a fresh stream.
pub fn flash_updates(
    image_path: PathBuf,
    devices: Vec<PathBuf>,
    cancel_token: Arc<AtomicBool>,
    run_id: u64,
) -> Subscription<MultiUpdate> {
    Subscription::run_with(
        FlashSubData {
            image_path,
            devices,
            cancel_token,
            run_id,
        },
        build_stream,
    )
}

/// The message a **single-drive** flash turns an update into.
///
/// (A multi-drive flash hands the whole update to `Message::BatchUpdate`.)
pub fn single_flash_message(update: MultiUpdate) -> Message {
    match update {
        MultiUpdate::Finished(summary) => Message::FlashFinished(summary),
        MultiUpdate::Target { update, .. } => match update {
            FlashUpdate::Stage(stage) => Message::StageChanged(stage),
            FlashUpdate::Progress {
                progress,
                bytes_written,
                speed_mb_s,
            } => Message::FlashProgressUpdate(progress, bytes_written, speed_mb_s),
            FlashUpdate::VerifyProgress {
                overall,
                bytes_read,
                total_bytes,
                speed_mb_s,
            } => Message::VerifyProgressUpdate(overall, bytes_read, total_bytes, speed_mb_s),
            FlashUpdate::Message(text) => Message::Status(text),
            FlashUpdate::Completed => Message::FlashCompleted(Ok(())),
            FlashUpdate::Failed(error) => Message::FlashCompleted(Err(error)),
        },
    }
}

// ---------------------------------------------------------------------------
// Stream
// ---------------------------------------------------------------------------

/// Start the flash where this process is allowed to run it.
fn start_flash(data: &FlashSubData) -> mpsc::Receiver<MultiUpdate> {
    if can_escalate_in_process() || flashkraft_core::commands::demo::is_demo() {
        return spawn_multi_flash(
            &data.image_path,
            &data.devices,
            DEFAULT_MAX_PARALLEL,
            data.cancel_token.clone(),
        );
    }
    privileged_helper::spawn(&data.image_path, &data.devices, data.cancel_token.clone())
        .unwrap_or_else(|error| {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(failed_batch(&data.devices, &error));
            rx
        })
}

fn failed_batch(devices: &[PathBuf], error: &str) -> MultiUpdate {
    MultiUpdate::Finished(MultiSummary::all_failed(devices, error))
}

/// What to report when the update channel closes without a `Finished`.
fn closed_without_verdict(devices: &[PathBuf], cancelled: bool) -> MultiUpdate {
    failed_batch(
        devices,
        if cancelled {
            CANCELLED_MSG
        } else {
            TERMINATED_MSG
        },
    )
}

fn build_stream(
    data: &FlashSubData,
) -> impl futures::Stream<Item = MultiUpdate> + Send + 'static + use<> {
    let data = data.clone();
    stream::channel(64, async move |mut output| {
        use futures::SinkExt as _;

        let updates = start_flash(&data);
        let (mut tx, mut rx) = futures_mpsc::channel::<MultiUpdate>(64);
        let bridge = std::thread::Builder::new()
            .name("flashkraft-flash-bridge".into())
            .spawn(move || {
                for update in updates {
                    // `send` waits while the 64-slot channel is full; it only
                    // errors once the stream was dropped.
                    if futures::executor::block_on(tx.send(update)).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = bridge {
            let _ = output
                .send(failed_batch(
                    &data.devices,
                    &format!("Cannot start the flash bridge thread: {error}"),
                ))
                .await;
            return std::future::pending().await;
        }

        let mut finished = false;
        while let Some(update) = rx.next().await {
            finished = matches!(update, MultiUpdate::Finished(_));
            let _ = output.send(update).await;
            if finished {
                break;
            }
        }
        if !finished {
            let cancelled = data.cancel_token.load(Ordering::SeqCst);
            let _ = output
                .send(closed_without_verdict(&data.devices, cancelled))
                .await;
        }

        // Iced requires the stream future never to return.
        std::future::pending().await
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use flashkraft_core::FlashStage;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;

    fn id(image: &str, devices: &[&str], run_id: u64) -> u64 {
        let data = FlashSubData {
            image_path: PathBuf::from(image),
            devices: devices.iter().map(PathBuf::from).collect(),
            cancel_token: Arc::new(AtomicBool::new(false)),
            run_id,
        };
        let mut hasher = DefaultHasher::new();
        data.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn subscription_identity_ignores_the_cancel_token() {
        assert_eq!(
            id("/a.img", &["/dev/sdb"], 1),
            id("/a.img", &["/dev/sdb"], 1)
        );
    }

    #[test]
    fn subscription_identity_follows_image_devices_and_run() {
        let base = id("/a.img", &["/dev/sdb"], 1);
        assert_ne!(base, id("/b.img", &["/dev/sdb"], 1));
        assert_ne!(base, id("/a.img", &["/dev/sdc"], 1));
        assert_ne!(base, id("/a.img", &["/dev/sdb", "/dev/sdc"], 1));
        assert_ne!(base, id("/a.img", &["/dev/sdb"], 2));
    }

    fn target(update: FlashUpdate) -> MultiUpdate {
        MultiUpdate::Target {
            index: 0,
            device: "/dev/sdb".into(),
            update,
        }
    }

    #[test]
    fn single_flash_updates_become_messages() {
        assert!(matches!(
            single_flash_message(target(FlashUpdate::Stage(FlashStage::Verifying))),
            Message::StageChanged(FlashStage::Verifying)
        ));
        assert!(matches!(
            single_flash_message(target(FlashUpdate::Progress {
                progress: 0.5,
                bytes_written: 7,
                speed_mb_s: 2.0,
            })),
            Message::FlashProgressUpdate(p, 7, s) if p == 0.5 && s == 2.0
        ));
        assert!(matches!(
            single_flash_message(target(FlashUpdate::VerifyProgress {
                overall: 0.25,
                bytes_read: 1,
                total_bytes: 4,
                speed_mb_s: 3.0,
            })),
            Message::VerifyProgressUpdate(o, 1, 4, s) if o == 0.25 && s == 3.0
        ));
        assert!(matches!(
            single_flash_message(target(FlashUpdate::Message("hi".into()))),
            Message::Status(text) if text == "hi"
        ));
        assert!(matches!(
            single_flash_message(target(FlashUpdate::Completed)),
            Message::FlashCompleted(Ok(()))
        ));
        assert!(matches!(
            single_flash_message(target(FlashUpdate::Failed("no".into()))),
            Message::FlashCompleted(Err(e)) if e == "no"
        ));
        assert!(matches!(
            single_flash_message(MultiUpdate::Finished(MultiSummary::default())),
            Message::FlashFinished(_)
        ));
    }

    #[test]
    fn a_channel_closed_without_verdict_fails_every_device() {
        let devices = [PathBuf::from("/dev/sdb"), PathBuf::from("/dev/sdc")];
        let MultiUpdate::Finished(cancelled) = closed_without_verdict(&devices, true) else {
            panic!("expected Finished");
        };
        assert_eq!(cancelled.failed.len(), 2);
        assert!(cancelled.failed.iter().all(|(_, e)| e == CANCELLED_MSG));

        let MultiUpdate::Finished(died) = closed_without_verdict(&devices, false) else {
            panic!("expected Finished");
        };
        assert!(died.failed.iter().all(|(_, e)| e == TERMINATED_MSG));
    }
}
