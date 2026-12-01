use super::super::*;
use crate::core::tools::{ToolAction, ToolsStep};

pub(in crate::ui) fn render_tools(
    app: &mut App,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
    theme_name: &str,
) {
    let [hdr, _bc, body, ftr] = chrome_layout(area);
    render_header(frame, hdr, "Drive tools", theme_name, pal);
    let hints: &[(&str, &str)] = match app.tools.step {
        _ if app.tools.is_busy() => &[("Esc / C", "Stop")],
        ToolsStep::Drive => &[
            ("\u{2191}\u{2193}", "Move"),
            ("Enter", "Choose"),
            ("R", "Refresh"),
            ("Esc", "Back"),
        ],
        ToolsStep::Input => &[("Enter", "Continue"), ("Esc", "Back")],
        ToolsStep::Confirm => &[("Y", "Run"), ("N / Esc", "Back")],
        ToolsStep::Running => &[("Enter / Esc", "Done")],
        _ => &[
            ("\u{2191}\u{2193}", "Move"),
            ("Enter", "Choose"),
            ("Esc", "Back"),
        ],
    };
    render_footer(frame, ftr, hints, pal);

    let panel = centred_rect(body, body.width.min(96), body.height.min(18));
    let title = match (&app.tools.step, &app.tools.drive) {
        (ToolsStep::Drive, _) | (_, None) => " \u{1f9f0}  Drive tools ".to_string(),
        (_, Some(drive)) => format!(" \u{1f9f0}  {} ", drive.name),
    };
    let block = themed_block!(title, pal.accent, pal.border);
    let inner = block.inner(panel);
    frame.render_widget(Clear, panel);
    frame.render_widget(block, panel);

    let muted = Style::default().fg(pal.muted);
    let plain = Style::default().fg(pal.foreground);
    let heading = |text: &str| {
        Line::from(Span::styled(
            format!(" {text}"),
            Style::default().fg(pal.accent).add_modifier(Modifier::BOLD),
        ))
    };
    // A list with the cursor line marked.
    let list = |items: Vec<String>, cursor: usize| -> Vec<Line<'static>> {
        items
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                if i == cursor {
                    Line::from(Span::styled(
                        format!(" \u{25b8} {item}"),
                        Style::default().fg(pal.accent).add_modifier(Modifier::BOLD),
                    ))
                } else {
                    Line::from(Span::styled(format!("   {item}"), plain))
                }
            })
            .collect()
    };

    let mut lines: Vec<Line> = Vec::new();
    match app.tools.step {
        ToolsStep::Drive => {
            lines.push(heading("Which drive?"));
            lines.push(Line::from(""));
            if app.available_drives.is_empty() {
                lines.push(Line::from(Span::styled(
                    if app.drives_loading {
                        "   Looking for drives…"
                    } else {
                        "   No removable drives found. Plug one in, or press R."
                    },
                    muted,
                )));
            }
            let drives = app
                .available_drives
                .iter()
                .map(|d| {
                    format!(
                        "{}  {}  {}",
                        d.device_path,
                        flashkraft_core::fmt_bytes(d.size_bytes()),
                        d.name
                    )
                })
                .collect();
            lines.extend(list(drives, app.tools.cursor));
        }
        ToolsStep::Action => {
            lines.push(heading("What to do with it?"));
            lines.push(Line::from(""));
            let actions = ToolAction::ALL
                .iter()
                .map(|a| a.label().to_string())
                .collect();
            lines.extend(list(actions, app.tools.cursor));
        }
        ToolsStep::Target => {
            lines.push(heading("Clone onto which drive? It will be erased."));
            lines.push(Line::from(""));
            let targets = app.clone_targets();
            if targets.is_empty() {
                lines.push(Line::from(Span::styled(
                    "   No other drive is connected.",
                    muted,
                )));
            }
            let targets = targets
                .iter()
                .map(|d| {
                    format!(
                        "{}  {}  {}",
                        d.device_path,
                        flashkraft_core::fmt_bytes(d.size_bytes()),
                        d.name
                    )
                })
                .collect();
            lines.extend(list(targets, app.tools.cursor));
        }
        ToolsStep::Input => {
            let backup = app.tools.action == Some(ToolAction::Backup);
            lines.push(heading(if backup {
                "Save the image as"
            } else {
                "Volume label"
            }));
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled(format!(" {}", app.tools.input), plain),
                Span::styled("\u{2588}", Style::default().fg(pal.accent)),
            ]));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                if backup {
                    " .img is a raw image; .img.zst, .img.gz and .img.xz are compressed."
                } else {
                    " Up to 11 letters, digits, spaces, _ or -."
                },
                muted,
            )));
        }
        ToolsStep::Confirm => {
            if let Some(request) = &app.tools.request {
                lines.push(heading(request.name()));
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!(" {}", request.describe()),
                    plain,
                )));
                if matches!(
                    request,
                    flashkraft_core::drive_tools::ToolRequest::Backup {
                        overwrite: true,
                        ..
                    }
                ) {
                    lines.push(Line::from(Span::styled(
                        " The file exists and will be replaced.",
                        Style::default().fg(pal.warning),
                    )));
                }
                lines.push(Line::from(""));
                lines.push(match &app.tools.refusal {
                    Some(refusal) => Line::from(Span::styled(
                        format!(" Not possible: {refusal}"),
                        Style::default().fg(pal.error).add_modifier(Modifier::BOLD),
                    )),
                    None => Line::from(vec![
                        Span::styled(" Press ", muted),
                        Span::styled(
                            "[Y]",
                            Style::default()
                                .fg(pal.success)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" to go on, ", muted),
                        Span::styled("[N]", Style::default().fg(pal.error)),
                        Span::styled(" to go back.", muted),
                    ]),
                });
            }
        }
        ToolsStep::Running => {
            if let Some(run) = &app.tools.run {
                lines.push(heading(&run.name));
                lines.push(Line::from(""));
                match &run.verdict {
                    None => {
                        let width = usize::from(inner.width.saturating_sub(2));
                        let filled = ((run.fraction * width as f32) as usize).min(width);
                        lines.push(Line::from(Span::styled(format!(" {}", run.stage), plain)));
                        lines.push(Line::from(vec![
                            Span::raw(" "),
                            Span::styled(
                                "\u{2501}".repeat(filled),
                                Style::default().fg(pal.accent),
                            ),
                            Span::styled("\u{2501}".repeat(width - filled), muted),
                        ]));
                        lines.push(Line::from(Span::styled(
                            format!(" {:.0}%   {:.1} MB/s", run.fraction * 100.0, run.speed_mb_s),
                            plain,
                        )));
                        lines.push(Line::from(Span::styled(format!(" {}", run.message), muted)));
                    }
                    Some(Ok(summary)) => {
                        lines.push(Line::from(Span::styled(
                            " \u{2713}  Done",
                            Style::default()
                                .fg(pal.success)
                                .add_modifier(Modifier::BOLD),
                        )));
                        lines.push(Line::from(""));
                        lines.push(Line::from(Span::styled(format!(" {summary}"), plain)));
                    }
                    Some(Err(error)) => {
                        lines.push(Line::from(Span::styled(
                            " \u{2715}  Not done",
                            Style::default().fg(pal.error).add_modifier(Modifier::BOLD),
                        )));
                        lines.push(Line::from(""));
                        lines.push(Line::from(Span::styled(format!(" {error}"), plain)));
                    }
                }
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
