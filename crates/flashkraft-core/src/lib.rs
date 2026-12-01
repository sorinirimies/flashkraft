//! FlashKraft Core
//!
//! This crate contains all shared, framework-free logic that is reused by
//! both the Iced desktop GUI (`flashkraft-gui`) and the Ratatui TUI
//! (`flashkraft-tui`).
//!
//! ## Contents
//!
//! | Module | What lives here |
//! |--------|-----------------|
//! | [`domain`] | Domain models — [`DriveInfo`], [`ImageInfo`], drive constraints |
//! | [`flash_helper`] | In-process flash pipeline — `run_pipeline`, [`FlashEvent`], [`FlashStage`] |
//! | [`commands`] | Async helpers — drive detection |
//! | [`utils`] | Debug-logging macros (`debug_log!`, `flash_debug!`, …) |
//!
//! ## Dependency policy
//!
//! This crate intentionally has **no** GUI or TUI dependencies (no `iced`,
//! no `ratatui`, no `crossterm`).  It may only depend on:
//! - OS / system crates (`nix`, `sha2`, …)
//! - Async utilities (`tokio`, `futures`, `futures-timer`)
//! - Config directory resolution (`dirs`)

// Utility macros must be declared first so they are available to every
// subsequent module via the implicit `#[macro_use]` on the crate root.
#[macro_use]
pub mod utils;

pub mod backup;
pub mod bmap;
pub mod checksum;
pub mod commands;
pub mod domain;
#[cfg(feature = "download")]
pub mod download;
pub mod drive_tools;
pub mod flash_helper;
pub mod flash_worker;
pub mod image_source;
pub mod mounts;
pub mod multi_flash;
pub mod settings;
pub mod theme;
pub mod update_check;

// ── Convenience re-exports ────────────────────────────────────────────────────

pub use domain::push_history_entry;
pub use domain::{
    DriveInfo, FlashHistoryEntry, IMAGE_EXTENSIONS, ImageFormat, ImageInfo, MAX_HISTORY_ENTRIES,
    has_image_extension,
};
pub use theme::{AppTheme, Rgb, THEME_COUNT, THEME_NAMES, theme_by_index, theme_index_by_name};
pub use utils::fmt_bytes;

/// Re-export the flash pipeline event types so consumers only need to import
/// from `flashkraft_core` rather than the sub-module path.
pub use flash_helper::{FlashEvent, FlashStage, FlashUpdate};

/// Re-export the update-check comparison helpers at the crate root. The
/// actual network fetch lives in each frontend crate (see module docs).
pub use flash_worker::{forward_events, spawn_flash_worker};
pub use multi_flash::{MultiState, MultiSummary, MultiUpdate, spawn_multi_flash};

pub use update_check::{CHECK_INTERVAL_SECS, is_newer, now_unix, should_check};
