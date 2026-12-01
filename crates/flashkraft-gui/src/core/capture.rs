//! Screenshots of the window, taken by the window itself — for the
//! pictures in the README, in demo mode only.
//!
//! `FLASHKRAFT_SHOT=<file.png>` makes the app save a PNG of its window
//! after `FLASHKRAFT_SHOT_DELAY_MS` (default 1500) and exit. The picture
//! comes from the renderer, so it is the same on Linux, macOS and Windows:
//! no window manager, no screen-capture permission, no other window in the
//! way.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment variable naming the file to write.
pub const SHOT_ENV: &str = "FLASHKRAFT_SHOT";
/// Environment variable with the delay before the shot, in milliseconds.
pub const DELAY_ENV: &str = "FLASHKRAFT_SHOT_DELAY_MS";

/// Where and when to take the shot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    pub path: PathBuf,
    pub delay: Duration,
}

impl Shot {
    /// The shot asked for by the environment — only in demo mode, so a
    /// stray variable can never make a real session write files.
    pub fn from_env() -> Option<Self> {
        Self::parse(
            std::env::var(SHOT_ENV).ok().as_deref(),
            std::env::var(DELAY_ENV).ok().as_deref(),
            flashkraft_core::commands::demo::is_demo(),
        )
    }

    /// [`Shot::from_env`] from its inputs (pure).
    pub fn parse(path: Option<&str>, delay_ms: Option<&str>, demo: bool) -> Option<Self> {
        let path = path.filter(|p| !p.is_empty() && demo)?;
        Some(Self {
            path: PathBuf::from(path),
            delay: Duration::from_millis(
                delay_ms.and_then(|d| d.trim().parse().ok()).unwrap_or(1500),
            ),
        })
    }
}

/// Wait `delay` without blocking the executor.
pub async fn wait(delay: Duration) {
    let (tx, rx) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("flashkraft-shot-timer".into())
        .spawn(move || {
            std::thread::sleep(delay);
            let _ = tx.send(());
        });
    if spawned.is_ok() {
        let _ = rx.await;
    }
}

/// Write RGBA pixels as a PNG.
pub fn save_png(path: &Path, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    let expected = u64::from(width) * u64::from(height) * 4;
    if rgba.len() as u64 != expected {
        return Err(format!(
            "the window picture has {} bytes, a {width}×{height} one needs {expected}",
            rgba.len()
        ));
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let file = std::fs::File::create(path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(rgba))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_is_only_taken_in_demo_mode_with_a_file_name() {
        assert_eq!(Shot::parse(Some("/o/x.png"), None, false), None);
        assert_eq!(Shot::parse(None, None, true), None);
        assert_eq!(Shot::parse(Some(""), None, true), None);
        let shot = Shot::parse(Some("/o/x.png"), None, true).unwrap();
        assert_eq!(shot.path, PathBuf::from("/o/x.png"));
        assert_eq!(shot.delay, Duration::from_millis(1500));
    }

    #[test]
    fn the_delay_is_read_or_defaulted() {
        let delay = |text| Shot::parse(Some("x.png"), text, true).unwrap().delay;
        assert_eq!(delay(Some(" 250 ")), Duration::from_millis(250));
        assert_eq!(delay(Some("soon")), Duration::from_millis(1500));
        assert_eq!(delay(Some("")), Duration::from_millis(1500));
    }

    #[test]
    fn pixels_become_a_png_that_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/shot.png");
        let rgba: Vec<u8> = (0..4 * 3 * 4).map(|i| i as u8).collect();
        save_png(&path, &rgba, 4, 3).unwrap();

        let mut reader =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()))
                .read_info()
                .unwrap();
        let mut back = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut back).unwrap();
        assert_eq!((info.width, info.height), (4, 3));
        assert_eq!(&back[..rgba.len()], &rgba[..]);
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let error = save_png(&dir.path().join("x.png"), &[0; 10], 4, 4).unwrap_err();
        assert!(error.contains("needs 64"), "{error}");
        assert!(!dir.path().join("x.png").exists());
    }
}
