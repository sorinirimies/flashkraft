//! The "Drive tools" panel: pick a drive and a tool, review, run.

use iced::widget::{
    Space, button, column, container, mouse_area, pick_list, progress_bar, row, text, text_input,
};
use iced::{Alignment, Element, Length};

use crate::core::FlashKraft;
use crate::core::message::Message;
use crate::core::tools::{DriveChoice, ToolKind, ToolsUi};
use crate::ui::theme as style;
use crate::utils::icons;
use flashkraft_core::drive_tools::ToolRequest;
use iced_fonts::bootstrap;

/// The button that starts a reviewed request: it says when a drive is erased.
pub fn run_label(request: &ToolRequest) -> String {
    match request.erases() {
        Some(device) => format!("Erase {device} and go on"),
        None => "Go on".to_string(),
    }
}

fn error_text<'a>(message: String) -> Element<'a, Message> {
    text(message)
        .size(12)
        .style(|t: &iced::Theme| text::Style {
            color: Some(style::status_color(t, true)),
        })
        .into()
}

/// The form: drive, tool, and what the tool needs.
fn view_form<'a>(state: &'a FlashKraft, tools: &'a ToolsUi) -> Element<'a, Message> {
    let choices: Vec<DriveChoice> = state.available_drives.iter().map(DriveChoice::of).collect();
    let selected = choices
        .iter()
        .find(|c| Some(&c.device) == tools.drive.as_ref())
        .cloned();
    let targets: Vec<DriveChoice> = choices
        .iter()
        .filter(|c| Some(&c.device) != tools.drive.as_ref())
        .cloned()
        .collect();
    let target = targets
        .iter()
        .find(|c| Some(&c.device) == tools.target.as_ref())
        .cloned();

    let kinds = row(ToolKind::ALL.iter().map(|kind| {
        let active = *kind == tools.kind;
        button(text(kind.label()).size(12))
            .padding([6, 10])
            .style(move |t, s| {
                if active {
                    style::primary_button(t, s)
                } else {
                    style::ghost_button(t, s)
                }
            })
            .on_press(Message::ToolsKind(*kind))
            .into()
    }))
    .spacing(6);

    let mut form = column![
        text("Drive").size(12).style(style::muted_text),
        pick_list(choices, selected, |c: DriveChoice| Message::ToolsDrive(
            c.device
        ))
        .placeholder(if state.available_drives.is_empty() {
            "No removable drives found"
        } else {
            "Choose a drive…"
        })
        .width(Length::Fill)
        .text_size(13),
        Space::new().height(6),
        kinds,
        text(tools.kind.hint()).size(12).style(style::muted_text),
    ]
    .spacing(6);

    form = match tools.kind {
        ToolKind::Backup => form.push(
            text_input("/path/to/drive.img.zst", &tools.dest)
                .on_input(Message::ToolsDest)
                .on_submit(Message::ToolsReview)
                .size(13)
                .padding(8),
        ),
        ToolKind::Clone => form.push(
            pick_list(targets, target, |c: DriveChoice| {
                Message::ToolsTarget(c.device)
            })
            .placeholder("Clone onto…")
            .width(Length::Fill)
            .text_size(13),
        ),
        ToolKind::Format => form.push(
            text_input("Volume label", &tools.label)
                .on_input(Message::ToolsLabel)
                .on_submit(Message::ToolsReview)
                .size(13)
                .padding(8),
        ),
        ToolKind::Check | ToolKind::CheckFull => form,
    };
    if let Some(refusal) = &tools.refusal {
        form = form.push(error_text(refusal.clone()));
    }
    form.push(Space::new().height(8))
        .push(
            row![
                Space::new().width(Length::Fill),
                button(text("Close").size(13))
                    .padding([8, 18])
                    .style(style::ghost_button)
                    .on_press(Message::ToggleTools),
                button(text("Continue").size(13))
                    .padding([8, 18])
                    .style(style::primary_button)
                    .on_press(Message::ToolsReview),
            ]
            .spacing(10),
        )
        .into()
}

/// The request spelled out, waiting for the go-ahead.
fn view_review<'a>(tools: &'a ToolsUi, request: &'a ToolRequest) -> Element<'a, Message> {
    let mut body = column![text(request.describe()).size(14)].spacing(8);
    if matches!(
        request,
        ToolRequest::Backup {
            overwrite: true,
            ..
        }
    ) {
        body = body.push(error_text(
            "The file exists and will be replaced.".to_string(),
        ));
    }
    if let Some(refusal) = &tools.refusal {
        body = body.push(error_text(refusal.clone()));
    }
    body.push(Space::new().height(8))
        .push(
            row![
                Space::new().width(Length::Fill),
                button(text("Back").size(13))
                    .padding([8, 18])
                    .style(style::ghost_button)
                    .on_press(Message::ToolsBack),
                button(text(run_label(request)).size(13))
                    .padding([8, 18])
                    .style(style::primary_button)
                    .on_press(Message::ToolsRun),
            ]
            .spacing(10),
        )
        .into()
}

/// The running tool, or what it made or found.
fn view_run(run: &flashkraft_core::drive_tools::ToolState) -> Element<'_, Message> {
    match &run.verdict {
        None => column![
            text(run.stage.clone()).size(14),
            progress_bar(0.0..=1.0, run.fraction).girth(8),
            text(format!(
                "{:.0}%   {:.1} MB/s",
                run.fraction * 100.0,
                run.speed_mb_s
            ))
            .size(12),
            text(run.message.clone()).size(12).style(style::muted_text),
            Space::new().height(8),
            row![
                Space::new().width(Length::Fill),
                button(text("Stop").size(13))
                    .padding([8, 18])
                    .style(style::ghost_button)
                    .on_press(Message::ToolsStop),
            ],
        ]
        .spacing(8)
        .into(),
        Some(verdict) => {
            let (title, body, failed) = match verdict {
                Ok(summary) => ("Done", summary.clone(), false),
                Err(error) => ("Not done", error.clone(), true),
            };
            column![
                text(title)
                    .size(16)
                    .style(move |t: &iced::Theme| text::Style {
                        color: Some(style::status_color(t, failed)),
                    }),
                text(body).size(13),
                Space::new().height(8),
                row![
                    Space::new().width(Length::Fill),
                    button(text("OK").size(13))
                        .padding([8, 18])
                        .style(style::primary_button)
                        .on_press(Message::ToolsBack),
                ],
            ]
            .spacing(8)
            .into()
        }
    }
}

/// Render the panel as a centred modal over a dimmed backdrop.
pub fn view_tools<'a>(state: &'a FlashKraft, tools: &'a ToolsUi) -> Element<'a, Message> {
    let title = match &tools.run {
        Some(run) => run.name.clone(),
        None => "Drive tools".to_string(),
    };
    let body = match (&tools.run, &tools.review) {
        (Some(run), _) => view_run(run),
        (None, Some(request)) => view_review(tools, request),
        (None, None) => view_form(state, tools),
    };
    let content = column![
        row![icons::icon(bootstrap::tools(), 22.0), text(title).size(20)]
            .spacing(8)
            .align_y(Alignment::Center),
        Space::new().height(12),
        body,
    ]
    .width(Length::Fill);

    let panel = container(content)
        .width(Length::Fill)
        .max_width(620)
        .padding(24)
        .style(|t| style::card(t, false));

    // A click beside the panel closes it — but never under a running tool.
    let backdrop = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill)).style(style::backdrop),
    )
    .on_press(if tools.is_busy() {
        Message::Noop
    } else {
        Message::ToggleTools
    });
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
    use flashkraft_core::drive_tools::{ToolState, ToolUpdate};

    #[test]
    fn the_run_button_says_what_is_erased() {
        let format = ToolRequest::Format {
            device: "/dev/sdb".into(),
            label: "x".into(),
        };
        assert_eq!(run_label(&format), "Erase /dev/sdb and go on");
        let clone = ToolRequest::Clone {
            source: "/dev/sdb".into(),
            target: "/dev/sdc".into(),
        };
        assert_eq!(run_label(&clone), "Erase /dev/sdc and go on");
        let backup = ToolRequest::Backup {
            device: "/dev/sdb".into(),
            dest: "/tmp/a.img".into(),
            overwrite: true,
        };
        assert_eq!(run_label(&backup), "Go on", "a backup erases nothing");
    }

    #[test]
    fn the_panel_builds_in_every_state() {
        let mut state = FlashKraft::new();
        let mut tools = ToolsUi::default();
        let _ = view_tools(&state, &tools); // no drives
        state.available_drives = vec![
            DriveInfo::new("Ultra".into(), "/m".into(), 32.0, "/dev/sdb".into()),
            DriveInfo::new("Cruzer".into(), "/n".into(), 16.0, "/dev/sdc".into()),
        ];
        tools.drive = Some("/dev/sdb".into());
        for kind in ToolKind::ALL {
            tools.kind = kind;
            let _ = view_tools(&state, &tools);
        }
        tools.refusal = Some("Choose the drive to clone onto".into());
        let _ = view_tools(&state, &tools);

        let request = ToolRequest::Backup {
            device: "/dev/sdb".into(),
            dest: "/tmp/a.img".into(),
            overwrite: true,
        };
        tools.review = Some(request.clone());
        let _ = view_tools(&state, &tools);

        tools.review = None;
        let mut run = ToolState::new(&request);
        tools.run = Some(run.clone());
        let _ = view_tools(&state, &tools);
        run.apply(&ToolUpdate::Done("saved".into()));
        tools.run = Some(run);
        let _ = view_tools(&state, &tools);
        let mut failed = ToolState::new(&request);
        failed.apply(&ToolUpdate::Failed("no".into()));
        tools.run = Some(failed);
        let _ = view_tools(&state, &tools);
    }
}
