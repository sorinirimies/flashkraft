//! "Erase these drives?" — the last step before anything is written.
//!
//! The dialog names the image and every drive that will be erased. Only its
//! "Erase and flash" button starts the flash; the backdrop, "Cancel" and a
//! refresh that invalidates the selection all leave the drives untouched.

use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text};
use iced::{Alignment, Element, Length};

use crate::core::FlashKraft;
use crate::core::message::Message;
use crate::ui::theme as style;
use crate::utils::icons;
use iced_fonts::bootstrap;

/// "Erase 1 drive and flash" / "Erase 3 drives and flash".
pub fn confirm_label(drives: usize) -> String {
    format!(
        "Erase {drives} drive{} and flash",
        if drives == 1 { "" } else { "s" }
    )
}

/// The lines of the dialog that name what is erased: one per drive.
pub fn target_lines(state: &FlashKraft) -> Vec<String> {
    state
        .flash_targets()
        .iter()
        .map(|d| format!("{}  —  {:.1} GB  —  {}", d.name, d.size_gb, d.device_path))
        .collect()
}

/// Render the confirmation dialog as a centred modal over a dimmed backdrop.
pub fn view_confirm(state: &FlashKraft) -> Element<'_, Message> {
    let targets = target_lines(state);
    let image = state
        .selected_image
        .as_ref()
        .map(|i| format!("{}  ({:.0} MB)", i.name, i.size_mb))
        .unwrap_or_default();

    let drives = column(targets.iter().map(|line| {
        row![
            icons::icon(bootstrap::usb_drive_fill(), 14.0),
            text(line.clone()).size(13)
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }))
    .spacing(6);

    let mut content = column![
        row![
            icons::icon(bootstrap::exclamation_triangle_fill(), 22.0),
            text("Everything on these drives will be erased").size(18),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        Space::new().height(6),
        text(format!("Image: {image}"))
            .size(13)
            .style(style::muted_text),
        container(scrollable(drives).height(Length::Shrink))
            .max_height(220)
            .padding(12)
            .width(Length::Fill)
            .style(style::code_card),
    ]
    .spacing(8)
    .width(Length::Fill);

    if let Some(warning) = &state.image_warning {
        content = content.push(text(format!("Note: {warning}")).size(12).style(
            |t: &iced::Theme| text::Style {
                color: Some(style::status_color(t, true)),
            },
        ));
    }

    let content = content.push(Space::new().height(8)).push(
        row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(13))
                .padding([8, 18])
                .style(style::ghost_button)
                .on_press(Message::CancelConfirm),
            button(text(confirm_label(targets.len())).size(13))
                .padding([8, 18])
                .style(style::primary_button)
                .on_press(Message::ConfirmFlash),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    );

    let panel = container(content)
        .width(Length::Fill)
        .max_width(560)
        .padding(24)
        .style(|t| style::card(t, false));

    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill)).style(style::backdrop),
    )
    .on_press(Message::CancelConfirm);

    // Swallow clicks on the panel itself so they don't dismiss the dialog.
    let panel = mouse_area(panel).on_press(Message::Noop);

    let centered = container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(16);

    iced::widget::stack![backdrop, centered].into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::DriveInfo;

    #[test]
    fn label_counts_the_drives() {
        assert_eq!(confirm_label(1), "Erase 1 drive and flash");
        assert_eq!(confirm_label(3), "Erase 3 drives and flash");
    }

    #[test]
    fn every_target_is_named_with_size_and_device() {
        let mut state = FlashKraft::new();
        state.selected_target = Some(DriveInfo::new(
            "SanDisk Ultra (sdb)".into(),
            "/media/usb".into(),
            32.0,
            "/dev/sdb".into(),
        ));
        assert_eq!(
            target_lines(&state),
            ["SanDisk Ultra (sdb)  —  32.0 GB  —  /dev/sdb"]
        );

        // Marked drives replace the single selection.
        state.marked_targets = vec![
            DriveInfo::new("A".into(), "/a".into(), 8.0, "/dev/sdc".into()),
            DriveInfo::new("B".into(), "/b".into(), 16.0, "/dev/sdd".into()),
        ];
        let lines = target_lines(&state);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("/dev/sdc") && lines[1].contains("/dev/sdd"));
        let _ = view_confirm(&state);
    }
}
