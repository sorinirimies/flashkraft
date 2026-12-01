//! Settings panel \u2014 currently just UI scale (zoom), shown as a centred
//! modal over a dimmed backdrop, the same pattern as the About dialog.

use iced::widget::{Space, button, column, container, mouse_area, row, text};
use iced::{Alignment, Element, Length};

use crate::core::FlashKraft;
use crate::core::message::Message;
use crate::ui::theme as style;
use crate::utils::icons;
use iced_fonts::bootstrap;

/// Render the Settings panel.
pub fn view_settings(state: &FlashKraft) -> Element<'_, Message> {
    let close_btn = button(text("Close").size(13))
        .padding([6, 18])
        .style(style::ghost_button)
        .on_press(Message::ToggleSettings);

    let step_btn = |icon: iced::widget::Text<'static>, msg: Message| {
        button(icon.size(16.0))
            .padding([6, 12])
            .style(style::ghost_button)
            .on_press(msg)
    };

    let scale_pct = (state.ui_scale * 100.0).round() as i32;

    let zoom_row = row![
        step_btn(bootstrap::dash(), Message::ZoomOut),
        container(text(format!("{scale_pct}%")).size(16))
            .width(64)
            .center_x(64),
        step_btn(bootstrap::plus(), Message::ZoomIn),
        Space::new().width(style::SPACE_SM),
        button(text("Reset").size(13))
            .padding([6, 14])
            .style(style::ghost_button)
            .on_press(Message::ZoomReset),
    ]
    .spacing(style::SPACE_SM)
    .align_y(Alignment::Center);

    let content = column![
        row![
            icons::icon(bootstrap::gear_fill(), 22.0),
            text("Settings").size(20),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        Space::new().height(16),
        text("UI scale").size(13).style(style::muted_text),
        text("Ctrl/Cmd + / Ctrl/Cmd - also work, anywhere in the window.")
            .size(11)
            .style(style::muted_text),
        Space::new().height(6),
        zoom_row,
        Space::new().height(18),
        text("Recent flashes").size(13).style(style::muted_text),
        Space::new().height(4),
        history_list(&state.history, flashkraft_core::now_unix()),
        Space::new().height(20),
        container(close_btn)
            .width(Length::Fill)
            .align_x(Alignment::End),
    ]
    .spacing(4)
    .width(Length::Fill);

    let panel = container(content)
        .width(Length::Fill)
        .max_width(460)
        .padding(24)
        .style(|t| style::card(t, false));

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill)).style(style::backdrop),
    )
    .on_press(Message::ToggleSettings);

    // Swallow clicks on the panel itself so they don't dismiss it.
    let panel = mouse_area(panel).on_press(Message::Noop);

    let centered = container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);

    iced::widget::stack![backdrop, centered].into()
}

/// How many history lines the panel shows.
pub const HISTORY_LINES: usize = 8;

/// The lines of the "Recent flashes" list (newest first), or the one line
/// that says there are none.
pub fn history_lines(history: &[flashkraft_core::FlashHistoryEntry], now_unix: u64) -> Vec<String> {
    if history.is_empty() {
        return vec!["Nothing flashed yet.".to_string()];
    }
    history
        .iter()
        .take(HISTORY_LINES)
        .map(|entry| entry.summary(now_unix))
        .collect()
}

fn history_list(
    history: &[flashkraft_core::FlashHistoryEntry],
    now_unix: u64,
) -> Element<'static, Message> {
    column(
        history_lines(history, now_unix)
            .into_iter()
            .map(|line| text(line).size(12).into()),
    )
    .spacing(4)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flashkraft_core::FlashHistoryEntry;

    fn entry(n: u64) -> FlashHistoryEntry {
        FlashHistoryEntry {
            image_path: format!("/isos/{n}.iso"),
            drive_label: "Stick (8.0 GB)".into(),
            size_mb: 1.0,
            completed_at_unix: 1000 - n,
        }
    }

    #[test]
    fn an_empty_history_says_so() {
        assert_eq!(history_lines(&[], 0), ["Nothing flashed yet."]);
    }

    #[test]
    fn the_newest_entries_are_listed_and_the_list_is_capped() {
        let history: Vec<_> = (0..20).map(entry).collect();
        let lines = history_lines(&history, 1000);
        assert_eq!(lines.len(), HISTORY_LINES);
        assert_eq!(lines[0], "0.iso → Stick (8.0 GB) · just now");
    }

    #[test]
    fn the_panel_builds_with_and_without_history() {
        let mut state = crate::core::FlashKraft::new();
        let _ = view_settings(&state);
        state.history = (0..3).map(entry).collect();
        let _ = view_settings(&state);
    }
}
