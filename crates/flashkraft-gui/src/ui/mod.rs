//! UI Module — View Logic & Component Organisation
//!
//! This module contains the main view function that renders the UI
//! based on the application state, plus all reusable components and
//! per-screen views.
//!
//! ## Sub-modules
//!
//! | Module | What lives here |
//! |--------|-----------------|
//! | [`components`] | Reusable widgets (header, progress bars, theme picker, …) |
//! | [`screens`] | One file per screen (select image, select drive, flashing, …) |
//! | [`theme`] | Theme helpers and constants |

pub mod components;
pub mod layout;
pub mod screens;
pub mod theme;

use iced::widget::{column, container};
use iced::{Element, Length};

use crate::core::{FlashKraft, Message};

// ============================================================================
// Main View Entry Point
// ============================================================================

/// Main view function - decides what to show based on state
///
/// This is the entry point for rendering the UI. It examines the
/// current state and delegates to the appropriate view function.
///
/// # Arguments
///
/// * `state` - The current application state
///
/// # Returns
///
/// An Element describing the UI to render
pub fn view(state: &FlashKraft) -> Element<'_, Message> {
    let content = if state.is_flash_complete() {
        // Flash completed successfully
        screens::complete::view_complete(state)
    } else if state.is_flashing() {
        // Currently flashing
        screens::flashing::view_flashing(state)
    } else if state.has_error() {
        // Error occurred
        let error = state.error_message.as_deref().unwrap_or("Unknown error");
        screens::error::view_error(state, error)
    } else {
        // Normal main view
        view_main(state)
    };

    let body = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);

    let base: Element<'_, Message> = match &state.update_banner {
        Some(banner) => column![components::update_banner::view_update_banner(banner), body]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        None => body.into(),
    };

    // About / Settings overlay everything else, including mid-flash and error screens,
    // so they are reachable (and closeable) whatever the app is doing underneath.
    // The confirmation dialog sits on top of the main view while it is open.
    let base: Element<'_, Message> = if state.confirm_open && !state.is_flashing() {
        iced::widget::stack![base, components::confirm_dialog::view_confirm(state)].into()
    } else {
        base
    };

    // The tools panel covers the main view while it is open.
    let base: Element<'_, Message> = match &state.tools {
        Some(tools) => {
            iced::widget::stack![base, components::tools_panel::view_tools(state, tools)].into()
        }
        None => base,
    };

    if state.show_about {
        iced::widget::stack![base, components::about::view_about()].into()
    } else if state.show_settings {
        iced::widget::stack![base, components::settings_panel::view_settings(state)].into()
    } else {
        base
    }
}

// ============================================================================
// Main Application View
// ============================================================================

/// Main application view (normal state)
fn view_main(state: &FlashKraft) -> Element<'_, Message> {
    iced::widget::responsive(move |size| {
        view_main_sized(state, layout::Metrics::for_width(size.width))
    })
    .into()
}

/// Main view laid out for the given [`layout::Metrics`].
fn view_main_sized(state: &FlashKraft, m: layout::Metrics) -> Element<'_, Message> {
    // If device selection is open, show it as an overlay
    if state.device_selection_open {
        return screens::select_drive::view_device_selector(
            &state.available_drives,
            &state.selected_target,
            &state.selected_image,
            &state.marked_targets,
        );
    }

    let header = components::header::view_header(state, m);
    let buttons = screens::select_image::view_buttons(
        &state.selected_image,
        &state.selected_target,
        &state.marked_targets,
        state.is_ready_to_flash(),
        &state.url_input,
        &state.download,
        m,
    );
    let drives_panel = components::drives_panel::view_drives_panel(
        &state.available_drives,
        &state.selected_target,
        &state.selected_image,
        &state.marked_targets,
    );

    // Scrollable so short windows never clip content.
    iced::widget::scrollable(
        column![header, buttons, drives_panel]
            .spacing(if m.stacked { 16 } else { 30 })
            .padding(m.padding)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_view_renders() {
        let state = FlashKraft::new();
        let _view = view(&state);
        // If this compiles and runs, the view renders successfully
    }

    #[test]
    fn view_builds_for_every_screen() {
        // Building the element tree must not panic in any state.
        let mut state = FlashKraft::new();
        let _ = view(&state);
        state.device_selection_open = true;
        let _ = view(&state);
        state.device_selection_open = false;
        state.error_message = Some("boom".into());
        let _ = view(&state);
        state.error_message = None;
        state.confirm_open = true;
        let _ = view(&state);
        state.confirm_open = false;
        // flashing, verifying, stopping
        state.begin_flash_state();
        let _ = view(&state);
        state.verify_progress = Some(0.4);
        state.flash_log_line = "Warning — something".into();
        let _ = view(&state);
        state.cancelling = true;
        let _ = view(&state);
        state.flash_complete = true;
        let _ = view(&state);
    }

    use crate::domain::{DriveInfo, ImageInfo};

    fn loaded_state() -> FlashKraft {
        let mut state = FlashKraft::new();
        state.selected_image = Some(ImageInfo {
            path: "/isos/debian.iso".into(),
            name: "debian.iso".into(),
            size_mb: 700.0,
        });
        let mut system = DriveInfo::new("Disk".into(), "/".into(), 500.0, "/dev/sda".into());
        system.is_system = true;
        system.disabled = true;
        let mut locked = DriveInfo::new("Card".into(), "/m".into(), 16.0, "/dev/sdd".into());
        locked.is_read_only = true;
        state.available_drives = vec![
            system,
            locked,
            DriveInfo::new("Ultra".into(), "/media/u".into(), 32.0, "/dev/sdb".into()),
            DriveInfo::new("Huge".into(), "/media/h".into(), 512.0, "/dev/sdc".into()),
        ];
        state
    }

    /// The main view is laid out lazily (`responsive`), so build it for each
    /// breakpoint directly: compact, medium and wide.
    #[test]
    fn main_view_builds_at_every_breakpoint_and_selection_state() {
        let widths = [
            layout::MIN_WINDOW.0,
            layout::COMPACT_BELOW - 1.0,
            layout::COMPACT_BELOW,
            layout::MEDIUM_BELOW,
            2400.0,
        ];
        for width in widths {
            let metrics = layout::Metrics::for_width(width);
            let mut state = FlashKraft::new();
            let _ = view_main_sized(&state, metrics); // nothing chosen
            state = loaded_state();
            let _ = view_main_sized(&state, metrics); // image only
            state.selected_target = Some(state.available_drives[2].clone());
            let _ = view_main_sized(&state, metrics); // ready
            state.marked_targets = vec![
                state.available_drives[2].clone(),
                state.available_drives[3].clone(),
            ];
            let _ = view_main_sized(&state, metrics); // batch
            state.device_selection_open = true;
            let _ = view_main_sized(&state, metrics); // picker
            state.device_selection_open = false;
            state.url_input = "https://example.org/os.img".into();
            let _ = view_main_sized(&state, metrics); // URL typed
            let mut download = flashkraft_core::download::DownloadState::new(&state.url_input);
            state.download = Some(download.clone());
            let _ = view_main_sized(&state, metrics); // downloading, size unknown
            download.total = Some(100);
            download.bytes = 40;
            state.download = Some(download);
            let _ = view_main_sized(&state, metrics); // downloading
        }
    }

    #[test]
    fn overlays_and_the_update_banner_build() {
        let mut state = loaded_state();
        state.update_banner = Some(crate::core::state::UpdateBanner {
            latest_version: "9.9.9".into(),
            shown_at: std::time::Instant::now(),
        });
        let _ = view(&state);
        state.show_about = true;
        let _ = view(&state);
        state.show_about = false;
        state.show_settings = true;
        let _ = view(&state);
        state.show_settings = false;
        state.tools = Some(crate::core::tools::ToolsUi::default());
        let _ = view(&state);
    }

    #[test]
    fn batch_progress_and_completion_build() {
        let mut state = loaded_state();
        state.marked_targets = vec![
            state.available_drives[2].clone(),
            state.available_drives[3].clone(),
        ];
        state.begin_flash_state();
        let batch = state.batch.as_mut().expect("two drives make a batch");
        batch.apply(&flashkraft_core::MultiUpdate::Target {
            index: 0,
            device: "/dev/sdb".into(),
            update: flashkraft_core::FlashUpdate::Failed("boom".into()),
        });
        batch.apply(&flashkraft_core::MultiUpdate::Target {
            index: 1,
            device: "/dev/sdc".into(),
            update: flashkraft_core::FlashUpdate::Completed,
        });
        let _ = view(&state);
        state.cancelling = true;
        let _ = view(&state);
        state.flash_complete = true;
        let _ = view(&state);
    }
}
