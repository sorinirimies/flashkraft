use super::super::*;

pub(in crate::ui) fn render_error(
    app: &mut App,
    frame: &mut Frame,
    area: Rect,
    pal: &tui_nuances::Theme,
    theme_name: &str,
) {
    let [hdr, _bc, body, ftr] = chrome_layout(area);

    render_header(frame, hdr, "Error", theme_name, pal);
    render_footer(
        frame,
        ftr,
        &[
            ("R / Enter", "Try again"),
            ("Ctrl+T", "Cycle theme"),
            ("Shift+T", "Theme panel"),
            ("Q / Esc", "Quit"),
        ],
        pal,
    );

    let dialog = tui_dialogs::Dialog::new("FlashKraft Error")
        .theme(dialog_theme(pal))
        .tone(tui_dialogs::Tone::Error)
        .show_icon(true)
        .border_type(BorderType::Rounded)
        .title_alignment(Alignment::Center)
        .width(tui_dialogs::Size::Fixed(62))
        .message(format!("An error occurred:\n\n{}", app.error_message))
        .hint("R / Enter: start over    Q / Esc: quit")
        .hint_style(Style::default().fg(pal.muted));
    frame.render_widget(&dialog, body);
}
