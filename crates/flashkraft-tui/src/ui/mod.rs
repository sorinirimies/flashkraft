//! TUI UI Rendering
//!
//! All ratatui `Frame` rendering lives here. Each screen in [`AppScreen`]
//! has a dedicated `render_*` function called from the top-level [`render`]
//! entry point.
//!
//! Widget usage:
//! - [`tui_slider::Slider`]     — flash-progress bar (Flashing screen)
//! - [`tui_piechart::PieChart`] — drive-storage overview (DriveInfo screen)
//!   and file-type breakdown (Complete screen)
//! - [`tui_checkbox::Checkbox`] — drive-list items (SelectDrive screen)
//!   and confirmation checklist (ConfirmFlash screen)

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap,
    },
};

use tui_checkbox::Checkbox;
use tui_piechart::{LegendLayout, LegendPosition, PieChart, PieSlice};
use tui_slider::{Slider, SliderOrientation, SliderState};
use tui_spinner::{BarSpinner, FluxFrames, FluxSpinner, Spin as SpinDir};

use crate::core::message::{AppScreen, FileOpMode, InputMode};
use crate::core::state::App;
use tui_file_explorer::render_themed;

/// Build a [`Block`] with a bold styled title, rounded borders, and coloured border.
macro_rules! themed_block {
    ($title:expr_2021, $title_color:expr_2021, $border_color:expr_2021) => {
        Block::default()
            .title(Span::styled(
                $title,
                Style::default()
                    .fg($title_color)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg($border_color))
    };
}

/// Build a key-value [`Line`] with a dim label and a styled value.
macro_rules! kv_line {
    ($label:expr_2021, $value:expr_2021, $pal:expr_2021) => {
        Line::from(vec![
            Span::styled($label, Style::default().fg($pal.muted)),
            Span::styled($value, Style::default().fg($pal.foreground)),
        ])
    };
    ($label:expr_2021, $value:expr_2021, $pal:expr_2021, $color:expr_2021) => {
        Line::from(vec![
            Span::styled($label, Style::default().fg($pal.muted)),
            Span::styled($value, Style::default().fg($color)),
        ])
    };
    ($label:expr_2021, $value:expr_2021, $pal:expr_2021, bold $color:expr_2021) => {
        Line::from(vec![
            Span::styled($label, Style::default().fg($pal.muted)),
            Span::styled(
                $value,
                Style::default().fg($color).add_modifier(Modifier::BOLD),
            ),
        ])
    };
}

/// Build a palette-styled [`Checkbox`].
macro_rules! themed_checkbox {
    ($label:expr_2021, $checked:expr_2021, $color:expr_2021, $pal:expr_2021) => {
        Checkbox::new($label, $checked)
            .checkbox_style(Style::default().fg($color).add_modifier(Modifier::BOLD))
            .label_style(Style::default().fg($pal.muted))
            .checked_symbol("☑ ")
            .unchecked_symbol("☐ ")
    };
    ($label:expr_2021, $checked:expr_2021, $color:expr_2021, $pal:expr_2021, $check_sym:expr_2021, $uncheck_sym:expr_2021) => {
        Checkbox::new($label, $checked)
            .checkbox_style(Style::default().fg($color).add_modifier(Modifier::BOLD))
            .label_style(Style::default().fg($pal.muted))
            .checked_symbol($check_sym)
            .unchecked_symbol($uncheck_sym)
    };
}

// ── Module declarations (AFTER macros so children can use them) ───────────────

mod components;
pub mod responsive;
mod screens;
pub mod theme;

use components::helpers::{build_filetype_piechart, centred_rect, file_icon};
use components::*;
use screens::*;

// ── Pie-chart slice palette (theme-independent) ───────────────────────────────
pub(in crate::ui) const SLICE_COLORS: &[Color] = &[
    Color::Rgb(80, 200, 255),
    Color::Rgb(255, 100, 30),
    Color::Rgb(80, 220, 120),
    Color::Rgb(255, 200, 50),
    Color::Rgb(200, 80, 255),
    Color::Rgb(255, 80, 130),
    Color::Rgb(80, 255, 200),
    Color::Rgb(255, 180, 80),
];

pub(in crate::ui) fn slice_color(i: usize) -> Color {
    SLICE_COLORS[i % SLICE_COLORS.len()]
}

// ── Entry point ───────────────────────────────────────────────────────────────

/// Top-level render function — called on every frame from the event loop.
pub fn render(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
    let pal = app.palette().clone();
    let theme_name = app.current_theme_name().to_string();
    frame.render_widget(
        Block::default().style(Style::default().bg(pal.background.unwrap_or_default())),
        area,
    );

    if responsive::too_small(area) {
        render_too_small(frame, area, &pal);
        return;
    }

    match app.screen {
        AppScreen::SelectImage => render_select_image(app, frame, area, &pal, &theme_name),
        AppScreen::BrowseImage => render_browse_image(app, frame, area, &pal, &theme_name),
        AppScreen::SelectDrive => render_select_drive(app, frame, area, &pal, &theme_name),
        AppScreen::DriveInfo => render_drive_info(app, frame, area, &pal, &theme_name),
        AppScreen::ConfirmFlash => render_confirm_flash(app, frame, area, &pal, &theme_name),
        AppScreen::Flashing => render_flashing(app, frame, area, &pal, &theme_name),
        AppScreen::Complete => render_complete(app, frame, area, &pal, &theme_name),
        AppScreen::Error => render_error(app, frame, area, &pal, &theme_name),
        AppScreen::Tools => render_tools(app, frame, area, &pal, &theme_name),
    }

    // The global theme panel floats on top of any screen.
    if app.show_app_theme_panel {
        render_app_theme_panel(app, frame, area, &pal);
    }

    // The "update available" banner floats above everything, top row.
    if let Some(banner) = &app.update_banner {
        render_update_banner(banner, frame, area, &pal);
    }
}

/// Fallback shown when the terminal is smaller than the minimum usable size.
fn render_too_small(frame: &mut Frame, area: Rect, pal: &tui_nuances::Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let msg = format!(
        "Terminal too small ({}x{}). Need {}x{}.",
        area.width,
        area.height,
        responsive::MIN_WIDTH,
        responsive::MIN_HEIGHT
    );
    frame.render_widget(
        Paragraph::new(msg)
            .wrap(Wrap { trim: true })
            .alignment(Alignment::Center)
            .style(
                Style::default()
                    .fg(pal.warning)
                    .bg(pal.background.unwrap_or_default()),
            ),
        area,
    );
}

/// Render the dismissible "a new version is available" banner as a single
/// highlighted row across the very top of the terminal.
///
/// Auto-hides after `UPDATE_BANNER_DURATION` (checked every tick in
/// `App::poll_update_banner_expiry`) or immediately on Ctrl+U.
fn render_update_banner(
    banner: &crate::core::state::UpdateBanner,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
) {
    if area.height == 0 {
        return;
    }

    let banner_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: 1,
    };

    let text = format!(
        " \u{1F680} FlashKraft {} is available — you're on {}.  (Ctrl+U to dismiss) ",
        banner.latest_version,
        env!("CARGO_PKG_VERSION"),
    );

    frame.render_widget(Clear, banner_area);
    frame.render_widget(
        Paragraph::new(text).style(
            Style::default()
                .fg(pal.background.unwrap_or_default())
                .bg(pal.border)
                .add_modifier(Modifier::BOLD),
        ),
        banner_area,
    );
}

#[cfg(test)]
mod responsive_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    const SCREENS: [AppScreen; 9] = [
        AppScreen::SelectImage,
        AppScreen::BrowseImage,
        AppScreen::SelectDrive,
        AppScreen::DriveInfo,
        AppScreen::ConfirmFlash,
        AppScreen::Flashing,
        AppScreen::Complete,
        AppScreen::Error,
        AppScreen::Tools,
    ];

    const SIZES: [(u16, u16); 16] = [
        (0, 0),
        (1, 1),
        (10, 3),
        (29, 9),
        (30, 10),
        (30, 10),
        (40, 12),
        (60, 20),
        (69, 24),
        (79, 24),
        (80, 24),
        (99, 30),
        (100, 30),
        (140, 40),
        (250, 70),
        (300, 5),
    ];

    fn draw(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(app, f)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn every_screen_renders_at_every_size_without_panic() {
        for screen in SCREENS {
            for (w, h) in SIZES {
                for panel in [false, true] {
                    let mut app = App::new();
                    app.screen = screen.clone();
                    app.show_app_theme_panel = panel;
                    let _ = draw(&mut app, w, h);
                }
            }
        }
    }

    #[test]
    fn tiny_terminal_shows_too_small_message() {
        let mut app = App::new();
        let out = draw(&mut app, 29, 9);
        assert!(out.contains("too small"), "{out}");
    }

    #[test]
    fn usable_terminal_does_not_show_too_small_message() {
        let mut app = App::new();
        let out = draw(&mut app, 30, 10);
        assert!(!out.contains("too small"), "{out}");
    }

    #[test]
    fn footer_hints_are_dropped_not_cut_mid_word() {
        let mut app = App::new();
        app.screen = AppScreen::SelectDrive;
        let wide = draw(&mut app, 140, 30);
        assert!(wide.contains("Refresh"));
        let narrow = draw(&mut app, 40, 30);
        assert!(!narrow.contains("Refres "), "{narrow}");
    }

    #[test]
    fn resizing_between_frames_is_safe() {
        let mut app = App::new();
        app.screen = AppScreen::SelectDrive;
        for (w, h) in SIZES.iter().chain(SIZES.iter().rev()) {
            let _ = draw(&mut app, *w, *h);
        }
    }

    // ── screens with content ─────────────────────────────────────────────────

    use crate::domain::{DriveInfo, ImageInfo};

    fn usb(name: &str, path: &str, size_gb: f64) -> DriveInfo {
        DriveInfo::new(name.into(), path.into(), size_gb, path.into()).with_usb_info(
            flashkraft_core::domain::drive_info::UsbInfo {
                vendor_id: 0x0781,
                product_id: 0x5581,
                manufacturer: Some("SanDisk".into()),
                product: Some("Ultra".into()),
                serial: Some(format!("S-{path}")),
                speed: Some("SuperSpeed (5 Gbps)".into()),
            },
        )
    }

    /// An app with an image chosen and three drives: two sticks and a
    /// system disk that must not be selectable.
    fn loaded_app() -> App {
        let mut app = App::new();
        app.selected_image = Some(ImageInfo {
            path: "/isos/debian-13.iso".into(),
            name: "debian-13.iso".into(),
            size_mb: 700.0,
        });
        let mut system = usb("Internal (sda)", "/dev/sda", 500.0);
        system.is_system = true;
        system.disabled = true;
        app.available_drives = vec![
            system,
            usb("Ultra (sdb)", "/dev/sdb", 32.0),
            usb("Cruzer (sdc)", "/dev/sdc", 16.0),
        ];
        app
    }

    #[test]
    fn the_drive_list_names_every_drive_and_counts_the_marks() {
        let mut app = loaded_app();
        app.screen = AppScreen::SelectDrive;
        let out = draw(&mut app, 140, 40);
        for name in ["Internal (sda)", "Ultra (sdb)", "Cruzer (sdc)"] {
            assert!(out.contains(name), "{name} missing:\n{out}");
        }

        app.marked_drives = vec!["/dev/sdb".into(), "/dev/sdc".into()];
        let marked = draw(&mut app, 140, 40);
        assert_ne!(out, marked, "marking drives changes the screen");
        assert!(marked.contains('2'), "{marked}");

        // An empty list and a list still loading both draw.
        app.available_drives.clear();
        let _ = draw(&mut app, 140, 40);
        app.drives_loading = true;
        let _ = draw(&mut app, 140, 40);
    }

    #[test]
    fn the_confirm_screen_names_the_image_the_targets_and_the_warning() {
        let mut app = loaded_app();
        app.selected_drive = Some(app.available_drives[1].clone());
        app.screen = AppScreen::ConfirmFlash;
        let one = draw(&mut app, 140, 40);
        assert!(
            one.contains("debian-13.iso") && one.contains("/dev/sdb"),
            "{one}"
        );
        assert!(one.contains("ERASED"));
        assert!(!one.contains("Note:"));

        app.marked_drives = vec!["/dev/sdb".into(), "/dev/sdc".into()];
        app.image_warning = Some("This ISO has no partition table".into());
        let two = draw(&mut app, 140, 40);
        assert!(
            two.contains("2 drives") && two.contains("/dev/sdc"),
            "{two}"
        );
        assert!(two.contains("no partition table"), "{two}");
    }

    #[test]
    fn the_flashing_screen_shows_stage_log_and_the_read_back_bar() {
        let mut app = loaded_app();
        app.selected_drive = Some(app.available_drives[1].clone());
        app.screen = AppScreen::Flashing;
        app.flash_stage = flashkraft_core::FlashStage::Writing.to_string();
        app.flash_log = vec!["Unmounting /media/me/My Stick (/dev/sdb1)".into()];
        app.flash_progress = 0.25;
        let writing = draw(&mut app, 140, 40);
        assert!(writing.contains("Writing image to device"), "{writing}");
        assert!(writing.contains("My Stick"), "{writing}");
        assert!(!writing.contains("read-back"));

        app.verify_progress = Some(0.4);
        app.verify_speed = 80.0;
        let verifying = draw(&mut app, 140, 40);
        assert!(verifying.contains("Device read-back  40.0%"), "{verifying}");

        app.cancelling = true;
        app.flash_stage = "Stopping…".into();
        assert!(draw(&mut app, 140, 40).contains("Stopping"));
    }

    #[test]
    fn the_batch_view_has_a_line_per_drive() {
        let mut app = loaded_app();
        app.screen = AppScreen::Flashing;
        let mut batch =
            flashkraft_core::MultiState::new(&["Ultra (sdb)".into(), "Cruzer (sdc)".into()]);
        batch.apply(&flashkraft_core::MultiUpdate::Target {
            index: 0,
            device: "/dev/sdb".into(),
            update: flashkraft_core::FlashUpdate::Failed("boom".into()),
        });
        batch.apply(&flashkraft_core::MultiUpdate::Target {
            index: 1,
            device: "/dev/sdc".into(),
            update: flashkraft_core::FlashUpdate::Progress {
                progress: 0.5,
                bytes_written: 1,
                speed_mb_s: 12.0,
            },
        });
        app.batch = Some(batch);
        let out = draw(&mut app, 140, 40);
        assert!(
            out.contains("Ultra (sdb)") && out.contains("Cruzer (sdc)"),
            "{out}"
        );
        assert!(out.contains("boom"), "{out}");
    }

    #[test]
    fn the_complete_screen_lists_what_is_on_the_drive() {
        use crate::core::message::UsbEntry;
        let mut app = loaded_app();
        app.selected_drive = Some(app.available_drives[1].clone());
        app.screen = AppScreen::Complete;
        app.usb_contents = vec![
            UsbEntry {
                name: "EFI".into(),
                size_bytes: 0,
                is_dir: true,
                depth: 0,
            },
            UsbEntry {
                name: "bootx64.efi".into(),
                size_bytes: 1_048_576,
                is_dir: false,
                depth: 1,
            },
        ];
        let out = draw(&mut app, 140, 40);
        assert!(out.contains("EFI") && out.contains("bootx64.efi"), "{out}");
        // also at a size where the panels stack
        let _ = draw(&mut app, 60, 24);
    }

    #[test]
    fn the_error_screen_shows_the_message() {
        let mut app = App::new();
        app.screen = AppScreen::Error;
        app.error_message = "Device '/dev/sdb' is busy".into();
        assert!(draw(&mut app, 100, 30).contains("is busy"));
    }

    #[test]
    fn recent_flashes_are_listed_on_the_first_screen_when_there_is_room() {
        let mut app = App::new();
        app.history = vec![flashkraft_core::FlashHistoryEntry {
            image_path: "/isos/arch.iso".into(),
            drive_label: "Ultra (32.0 GB)".into(),
            size_mb: 900.0,
            completed_at_unix: flashkraft_core::now_unix(),
        }];
        let tall = draw(&mut app, 120, 40);
        assert!(tall.contains("Recent flashes"), "{tall}");
        assert!(
            tall.contains("arch.iso") && tall.contains("Ultra (32.0 GB)"),
            "{tall}"
        );
        // No room: the list gives way, the input field stays.
        let short = draw(&mut app, 120, 16);
        assert!(!short.contains("Recent flashes"), "{short}");

        app.history.clear();
        assert!(!draw(&mut app, 120, 40).contains("Recent flashes"));
    }

    #[test]
    fn file_operation_prompts_are_drawn_over_the_browser() {
        use crate::core::message::{ClipOp, FileOpMode};
        let mut app = App::new();
        app.screen = AppScreen::BrowseImage;
        app.file_op_mode = FileOpMode::ConfirmDelete("/tmp/old.iso".into());
        let delete = draw(&mut app, 120, 40);
        assert!(delete.contains("old.iso"), "{delete}");

        app.file_op_mode = FileOpMode::ConfirmOverwrite {
            src: "/tmp/a.iso".into(),
            dst: "/tmp/b.iso".into(),
            op: ClipOp::Copy,
        };
        let overwrite = draw(&mut app, 120, 40);
        assert!(overwrite.contains("b.iso"), "{overwrite}");

        app.file_op_mode = FileOpMode::Normal;
        app.file_op_status = "Yanked: a.iso".into();
        assert!(draw(&mut app, 120, 40).contains("Yanked"));
    }

    #[test]
    fn a_running_download_is_shown_on_the_first_screen() {
        let mut app = App::new();
        app.download = Some(crate::core::state::DownloadState {
            name: "debian-13.iso".into(),
            bytes: 300 * 1024 * 1024,
            total: Some(600 * 1024 * 1024),
            speed_mb_s: 12.5,
            message: "Found the publisher's checksum".into(),
        });
        let out = draw(&mut app, 120, 40);
        assert!(out.contains("Downloading debian-13.iso"), "{out}");
        assert!(
            out.contains("50%") && out.contains("300 / 600 MiB"),
            "{out}"
        );
        assert!(
            out.contains("12.5 MB/s") && out.contains("checksum"),
            "{out}"
        );

        // Size unknown: an amount, no percentage.
        app.download.as_mut().unwrap().total = None;
        let out = draw(&mut app, 120, 40);
        assert!(out.contains("300 MiB") && !out.contains('%'), "{out}");
        // No room: nothing drawn, nothing broken.
        let _ = draw(&mut app, 120, 14);
    }

    // ── drive tools ──────────────────────────────────────────────────────────

    #[test]
    fn the_tools_screen_shows_each_step() {
        use crate::core::tools::{ToolAction, ToolsStep};
        use flashkraft_core::drive_tools::{ToolRequest, ToolState, ToolUpdate};
        let mut app = loaded_app();
        app.screen = AppScreen::Tools;

        let drives = draw(&mut app, 120, 40);
        assert!(
            drives.contains("Which drive?") && drives.contains("/dev/sdb"),
            "{drives}"
        );

        app.tools.drive = Some(app.available_drives[1].clone());
        app.tools.step = ToolsStep::Action;
        let actions = draw(&mut app, 120, 40);
        assert!(
            actions.contains("Ultra (sdb)"),
            "the drive is in the title: {actions}"
        );
        for action in ToolAction::ALL {
            assert!(actions.contains(action.label()), "{}", action.label());
        }

        app.tools.step = ToolsStep::Target;
        assert!(draw(&mut app, 120, 40).contains("It will be erased"));

        app.tools.action = Some(ToolAction::Backup);
        app.tools.input = "/home/me/stick.img.zst".into();
        app.tools.step = ToolsStep::Input;
        let input = draw(&mut app, 120, 40);
        assert!(input.contains("/home/me/stick.img.zst") && input.contains("Save the image as"));

        let request = ToolRequest::Format {
            device: "/dev/sdb".into(),
            label: "data".into(),
        };
        app.tools.request = Some(request.clone());
        app.tools.step = ToolsStep::Confirm;
        let confirm = draw(&mut app, 120, 40);
        assert!(
            confirm.contains("Erase /dev/sdb") && confirm.contains("[Y]"),
            "{confirm}"
        );
        app.tools.refusal = Some("it is a system drive".into());
        let refused = draw(&mut app, 120, 40);
        assert!(
            refused.contains("Not possible: it is a system drive"),
            "{refused}"
        );
        assert!(!refused.contains("[Y]"), "nothing to confirm");

        let mut run = ToolState::new(&request);
        run.apply(&ToolUpdate::Stage("Writing image".into()));
        run.apply(&ToolUpdate::Progress {
            fraction: 0.5,
            speed_mb_s: 20.0,
        });
        app.tools.run = Some(run.clone());
        app.tools.step = ToolsStep::Running;
        let running = draw(&mut app, 120, 40);
        assert!(
            running.contains("Writing image") && running.contains("50%"),
            "{running}"
        );

        run.apply(&ToolUpdate::Done("/dev/sdb is now a FAT32 drive".into()));
        app.tools.run = Some(run.clone());
        assert!(draw(&mut app, 120, 40).contains("now a FAT32 drive"));
        let mut failed = ToolState::new(&request);
        failed.apply(&ToolUpdate::Failed("Device is busy".into()));
        app.tools.run = Some(failed);
        let out = draw(&mut app, 120, 40);
        assert!(
            out.contains("Not done") && out.contains("Device is busy"),
            "{out}"
        );

        // No drives at all.
        let mut empty = App::new();
        empty.screen = AppScreen::Tools;
        assert!(draw(&mut empty, 120, 40).contains("No removable drives found"));
    }
}
