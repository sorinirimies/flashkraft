use super::super::*;

/// The colours of every dialog, from the active theme.
pub(in crate::ui) fn dialog_theme(pal: &tui_nuances::Theme) -> tui_dialogs::DialogTheme {
    let t = tui_dialogs::DialogTheme::default()
        .accent(pal.accent)
        .success(pal.success)
        .warning(pal.warning)
        .error(pal.error)
        .muted(pal.muted)
        .foreground(pal.foreground);
    match pal.background {
        Some(bg) if bg != Color::Reset => t.background(bg),
        _ => t,
    }
}

pub(in crate::ui) fn render_file_op_modal(
    frame: &mut Frame,
    title: &str,
    body: &str,
    area: Rect,
    pal: &tui_nuances::Theme,
) {
    let dialog = tui_dialogs::Dialog::new(title.trim())
        .theme(dialog_theme(pal))
        .width(tui_dialogs::Size::Fixed(60))
        .message(body)
        .hint("y: Yes    n / Esc: No")
        .hint_style(
            Style::default()
                .fg(pal.success)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_widget(&dialog, area);
}

pub(in crate::ui) fn render_file_op_status(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
) {
    use crate::core::message::ClipOp;
    let text = if !app.file_op_status.is_empty() {
        app.file_op_status.clone()
    } else if let Some(clip) = &app.file_clipboard {
        let op = match clip.op {
            ClipOp::Copy => "Copy",
            ClipOp::Cut => "Cut",
        };
        format!(
            "{op}: {}",
            clip.path.file_name().unwrap_or_default().to_string_lossy()
        )
    } else {
        return;
    };
    let bar_w = (text.len() as u16 + 4).min(area.width);
    let bar = Rect {
        x: area.x + area.width.saturating_sub(bar_w),
        y: area.y + area.height.saturating_sub(4),
        width: bar_w,
        height: 3,
    };
    frame.render_widget(Clear, bar);
    let p = Paragraph::new(Span::styled(
        format!(" {text} "),
        Style::default().fg(pal.success),
    ))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(pal.border)),
    );
    frame.render_widget(p, bar);
}
