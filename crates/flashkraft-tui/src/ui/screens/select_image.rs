use super::super::*;

pub(in crate::ui) fn render_select_image(
    app: &mut App,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
    theme_name: &str,
) {
    let [hdr, bc, body, ftr] = chrome_layout(area);

    render_header(frame, hdr, "OS Image Writer", theme_name, pal);
    render_breadcrumbs(frame, bc, 1, pal);
    render_footer(
        frame,
        ftr,
        &[
            ("Enter", "Confirm path"),
            ("Tab", "Browse files"),
            ("F2", "Drive tools"),
            ("Ctrl+T", "Cycle theme"),
            ("Shift+T", "Theme panel"),
            ("\u{2190}/\u{2192}", "Move cursor"),
            ("Ctrl-C", "Quit"),
        ],
        pal,
    );

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(9),
            Constraint::Length(3),
            Constraint::Min(0),
        ])
        .split(body);

    // Under the input field: the running download, else recent flashes.
    match &app.download {
        Some(download) => render_download(download, frame, rows[3], pal),
        None => render_recent_flashes(app, frame, rows[3], pal),
    }

    // Instruction panel
    let instr = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(
                "Enter the full path to an image (",
                Style::default().fg(pal.muted),
            ),
            Span::styled(
                ".iso .img .xz .gz .zst .zip",
                Style::default().fg(pal.border).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                ") or an https:// URL to flash onto your USB drive.",
                Style::default().fg(pal.muted),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Example: ", Style::default().fg(pal.muted)),
            Span::styled(
                "/home/user/Downloads/ubuntu-24.04-desktop-amd64.iso",
                Style::default().fg(pal.muted),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Press ", Style::default().fg(pal.muted)),
            Span::styled(
                "Tab",
                Style::default().fg(pal.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" to open the interactive ", Style::default().fg(pal.muted)),
            Span::styled(
                "file browser",
                Style::default().fg(pal.border).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" instead.", Style::default().fg(pal.muted)),
        ]),
    ])
    .alignment(Alignment::Center)
    .block(
        themed_block!(" \u{1f4c1}  Select OS Image ", pal.accent, pal.border)
            .padding(Padding::uniform(1)),
    );
    frame.render_widget(instr, rows[1]);

    // Text input field
    let is_editing = app.input_mode == InputMode::Editing;
    let border_color = if is_editing { pal.accent } else { pal.muted };
    let mode_label = if is_editing {
        " EDITING "
    } else {
        " PRESS i TO EDIT "
    };

    // Build display string with cursor marker
    let display: String = {
        let chars: Vec<char> = app.image_input.chars().collect();
        let mut s = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if i == app.image_cursor && is_editing {
                s.push('\u{2502}');
            }
            s.push(c);
        }
        if app.image_cursor == chars.len() && is_editing {
            s.push('\u{2502}');
        }
        s
    };

    let input_para = Paragraph::new(Span::raw(display))
        .style(Style::default().fg(pal.foreground))
        .block(themed_block!(mode_label, border_color, border_color));
    frame.render_widget(input_para, rows[2]);
}

/// The running download: name, bar, speed and the latest log line.
fn render_download(
    download: &crate::core::state::DownloadState,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
) {
    if area.height < 5 {
        return;
    }
    let area = Rect {
        y: area.y + 1,
        height: 4,
        ..area
    };
    let block = themed_block!(
        format!(" \u{2b07}  Downloading {} ", download.name),
        pal.accent,
        pal.accent
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // A bar as wide as the panel, filled to the fraction (empty while the
    // size is unknown).
    let width = usize::from(inner.width);
    let filled = ((download.fraction().unwrap_or(0.0) * width as f64) as usize).min(width);
    let bar = Line::from(vec![
        Span::styled("\u{2501}".repeat(filled), Style::default().fg(pal.accent)),
        Span::styled(
            "\u{2501}".repeat(width - filled),
            Style::default().fg(pal.muted),
        ),
    ]);
    let status = Line::from(vec![
        Span::styled(
            format!(" {}  ", download.summary()),
            Style::default().fg(pal.foreground),
        ),
        Span::styled(download.message.clone(), Style::default().fg(pal.muted)),
        Span::styled("  (Esc stops)", Style::default().fg(pal.muted)),
    ]);
    frame.render_widget(Paragraph::new(vec![bar, status]), inner);
}

/// Lines the "Recent flashes" panel needs to be worth drawing: one entry
/// plus its border.
const RECENT_MIN_HEIGHT: u16 = 4;

/// The history of all three front-ends, newest first — as many lines as fit.
fn render_recent_flashes(app: &App, frame: &mut Frame, area: Rect, pal: &tui_nuances::Theme) {
    if app.history.is_empty() || area.height < RECENT_MIN_HEIGHT + 1 {
        return;
    }
    // Leave a blank line between the input field and the panel.
    let area = Rect {
        y: area.y + 1,
        height: area.height - 1,
        ..area
    };
    let fits = usize::from(area.height.saturating_sub(2));
    let now = flashkraft_core::now_unix();
    let lines: Vec<Line> = app
        .history
        .iter()
        .take(fits)
        .map(|entry| {
            Line::from(Span::styled(
                format!(" {}", entry.summary(now)),
                Style::default().fg(pal.muted),
            ))
        })
        .collect();
    let height = (lines.len() as u16 + 2).min(area.height);
    frame.render_widget(
        Paragraph::new(lines).block(themed_block!(
            " \u{1f553}  Recent flashes ",
            pal.muted,
            pal.muted
        )),
        Rect { height, ..area },
    );
}

pub(in crate::ui) fn render_browse_image(
    app: &mut App,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
    theme_name: &str,
) {
    let [hdr, bc, body, ftr] = chrome_layout(area);

    render_header(frame, hdr, "OS Image Writer", theme_name, pal);
    render_breadcrumbs(frame, bc, 1, pal);
    render_footer(
        frame,
        ftr,
        &[
            ("\u{2191}\u{2193}/j/k", "Navigate"),
            ("\u{2192}/l/Enter", "Open"),
            ("\u{2190}/h/Bksp", "Go up"),
            ("/", "Search"),
            ("s", "Sort"),
            (".", "Hidden"),
            ("n", "Mkdir"),
            ("N", "Touch"),
            ("r", "Rename"),
            ("Spc", "Mark"),
            ("y/x/p/d", "Copy/Cut/Paste/Del"),
            ("Ctrl+T", "Cycle theme"),
            ("Shift+T", "Theme panel"),
            ("Esc", "Back"),
        ],
        pal,
    );

    let theme = *app.current_explorer_theme();
    render_themed(&mut app.file_explorer, frame, body, &theme);

    match &app.file_op_mode {
        FileOpMode::ConfirmDelete(path) => {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            render_file_op_modal(
                frame,
                " \u{26a0}  Confirm Delete ",
                &format!("Delete \"{}\"?", name),
                area,
                pal,
            );
        }
        FileOpMode::ConfirmOverwrite { dst, .. } => {
            let name = dst
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            render_file_op_modal(
                frame,
                " \u{26a0}  Confirm Overwrite ",
                &format!("\"{}\" already exists. Overwrite?", name),
                area,
                pal,
            );
        }
        FileOpMode::Normal => {
            if !app.file_op_status.is_empty() || app.file_clipboard.is_some() {
                render_file_op_status(app, frame, body, pal);
            }
        }
    }
}
