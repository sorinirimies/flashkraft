//! TUI Event Handling
//!
//! Maps crossterm [`KeyEvent`]s to [`App`] state transitions.
//! Every key press is routed through [`handle_key`], which delegates
//! to a screen-specific handler keeping each case small and focused.
//!
//! ## Testing
//!
//! Every screen handler has unit tests at the bottom of this file.
//! Tests use `KeyEvent::new` to synthesise key presses without a real TTY.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::message::{AppScreen, ClipOp, FileOpMode, InputMode};
use super::state::App;
use tui_file_explorer::ExplorerOutcome;

/// Try `$call`; on error set the error message and transition to the Error screen.
macro_rules! try_or_error_screen {
    ($app:expr_2021, $call:expr_2021) => {
        match $call {
            Ok(()) => {}
            Err(msg) => {
                $app.error_message = msg;
                $app.screen = AppScreen::Error;
            }
        }
    };
}

/// `true` while a text field has the keyboard: letters belong to the text,
/// not to shortcuts.
fn typing(app: &App) -> bool {
    (app.screen == AppScreen::SelectImage && app.input_mode == InputMode::Editing)
        || (app.screen == AppScreen::Tools
            && app.tools.step == crate::core::tools::ToolsStep::Input)
}

/// The tools screen's text field: every letter, capitals too, is text.
/// (On the first screen Shift+T stays the theme panel, as its footer says.)
fn typing_in_tools(app: &App) -> bool {
    app.screen == AppScreen::Tools && app.tools.step == crate::core::tools::ToolsStep::Input
}

/// Process a single key event and mutate `app` accordingly.
///
/// Returns `true` if the event was consumed (no further handling needed).
pub fn handle_key(app: &mut App, key: KeyEvent) -> bool {
    // ── Global shortcuts (work on every screen) ──────────────────────────────
    match key.code {
        // Ctrl-C / Ctrl-Q → quit (or cancel flash if one is running)
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if app.screen == AppScreen::Flashing {
                app.cancel_flash();
            } else if app.tools.is_busy() {
                // Never walk away from a drive that is being written.
                return app.tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            } else {
                app.should_quit = true;
            }
            return true;
        }
        KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.should_quit = true;
            return true;
        }
        // Ctrl+T cycles the global app theme everywhere — including when the
        // user is actively typing in the image-path text field.
        KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.next_explorer_theme();
            return true;
        }
        // T (uppercase / Shift+T) toggles the global theme panel on every screen.
        KeyCode::Char('T')
            if !typing_in_tools(app)
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) =>
        {
            if app.show_app_theme_panel {
                app.close_app_theme_panel();
            } else {
                app.open_app_theme_panel();
            }
            return true;
        }
        // Bare 't' cycles theme on every screen except when the user is
        // actively typing in the image-path text field (SelectImage +
        // Editing mode) — there 't' should be inserted as a character instead.
        KeyCode::Char('t') if key.modifiers.is_empty() => {
            if !typing(app) {
                app.next_explorer_theme();
                return true;
            }
        }
        // Ctrl+U dismisses the "update available" banner immediately,
        // instead of waiting out its auto-hide timer.
        KeyCode::Char('u')
            if key.modifiers.contains(KeyModifiers::CONTROL) && app.update_banner.is_some() =>
        {
            app.update_banner = None;
            return true;
        }
        _ => {}
    }

    // F2 — or Ctrl+O, for keyboards and terminals where function keys are
    // awkward — opens the drive tools from the two screens where no flash is
    // under way. Neither is a letter, so both work while a path is typed.
    let tools_key = key.code == KeyCode::F(2)
        || (key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL);
    if tools_key
        && matches!(app.screen, AppScreen::SelectImage | AppScreen::SelectDrive)
        && app.download.is_none()
    {
        app.open_tools();
        return true;
    }

    // ── Global theme panel navigation (intercept before screen dispatch) ─────
    if app.show_app_theme_panel {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                app.theme_panel_up();
                return true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                app.theme_panel_down();
                return true;
            }
            KeyCode::Enter => {
                app.theme_panel_confirm();
                return true;
            }
            KeyCode::Esc => {
                app.close_app_theme_panel();
                return true;
            }
            _ => {}
        }
    }

    // ── Screen-specific handling ─────────────────────────────────────────────
    match app.screen {
        AppScreen::SelectImage => handle_select_image(app, key),
        AppScreen::BrowseImage => handle_browse_image(app, key),
        AppScreen::SelectDrive => handle_select_drive(app, key),
        AppScreen::DriveInfo => handle_drive_info(app, key),
        AppScreen::ConfirmFlash => handle_confirm_flash(app, key),
        AppScreen::Flashing => handle_flashing(app, key),
        AppScreen::Complete => handle_complete(app, key),
        AppScreen::Error => handle_error(app, key),
        AppScreen::Tools => app.tools_key(key),
    }
}

// ---------------------------------------------------------------------------
// Screen: SelectImage
// ---------------------------------------------------------------------------

fn handle_select_image(app: &mut App, key: KeyEvent) -> bool {
    // While an image downloads, the only thing to do is to stop it.
    if app.download.is_some() {
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('c')) {
            app.cancel_download();
        }
        return true;
    }
    match app.input_mode {
        InputMode::Editing => match key.code {
            // Open the interactive file browser.
            KeyCode::Tab => {
                app.open_file_explorer();
                true
            }
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.open_file_explorer();
                true
            }

            // Confirm path.
            KeyCode::Enter => {
                match app.confirm_image() {
                    Ok(()) => {
                        // Kick off async drive detection.
                        app.start_drive_detection();
                    }
                    Err(msg) => {
                        app.error_message = msg;
                        app.screen = AppScreen::Error;
                    }
                }
                true
            }

            // Text editing.
            KeyCode::Char(c) => {
                app.image_insert(c);
                true
            }
            KeyCode::Backspace => {
                app.image_backspace();
                true
            }
            KeyCode::Delete => {
                // Delete character under cursor (shift cursor left first then
                // delete — simplest approach compatible with our helpers).
                app.image_cursor_right();
                app.image_backspace();
                true
            }
            KeyCode::Left => {
                app.image_cursor_left();
                true
            }
            KeyCode::Right => {
                app.image_cursor_right();
                true
            }
            KeyCode::Home => {
                app.image_cursor = 0;
                true
            }
            KeyCode::End => {
                app.image_cursor = app.image_input.chars().count();
                true
            }

            // Escape exits the app from the first screen.
            KeyCode::Esc => {
                app.should_quit = true;
                true
            }

            _ => false,
        },

        InputMode::Normal => match key.code {
            KeyCode::Enter | KeyCode::Char('i') => {
                app.input_mode = InputMode::Editing;
                true
            }
            // Open the interactive file browser from normal mode too.
            KeyCode::Tab => {
                app.open_file_explorer();
                true
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                app.should_quit = true;
                true
            }
            _ => false,
        },
    }
}

// ---------------------------------------------------------------------------
// Screen: BrowseImage
// ---------------------------------------------------------------------------

fn handle_browse_image(app: &mut App, key: KeyEvent) -> bool {
    // Clear stale file-op status on any new keypress.
    app.file_op_status.clear();

    // ── Confirmation modals take priority ─────────────────────────────────
    match std::mem::replace(&mut app.file_op_mode, FileOpMode::Normal) {
        FileOpMode::ConfirmDelete(path) => {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => app.explorer_do_delete(path),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    app.file_op_status = "Delete cancelled.".to_string();
                }
                _ => {
                    app.file_op_mode = FileOpMode::ConfirmDelete(path);
                }
            }
            return true;
        }
        FileOpMode::ConfirmOverwrite { src, dst, op } => {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    app.explorer_do_paste(&src.clone(), &dst.clone(), op);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    app.file_op_status = "Paste cancelled.".to_string();
                }
                _ => {
                    app.file_op_mode = FileOpMode::ConfirmOverwrite { src, dst, op };
                }
            }
            return true;
        }
        FileOpMode::Normal => {}
    }

    let searching = app.file_explorer.is_searching();

    // ── Theme controls (only outside search) ──────────────────────────────
    if !searching {
        match key.code {
            KeyCode::Char('t') if key.modifiers.is_empty() => {
                app.next_explorer_theme();
                return true;
            }
            KeyCode::Char('[') => {
                app.prev_explorer_theme();
                return true;
            }

            // ── File operations (only outside search) ─────────────────────
            KeyCode::Char('y') if key.modifiers.is_empty() => {
                app.explorer_yank(ClipOp::Copy);
                return true;
            }
            KeyCode::Char('x') if key.modifiers.is_empty() => {
                app.explorer_yank(ClipOp::Cut);
                return true;
            }
            KeyCode::Char('p') if key.modifiers.is_empty() => {
                app.explorer_initiate_paste();
                return true;
            }
            KeyCode::Char('d') if key.modifiers.is_empty() => {
                app.explorer_initiate_delete();
                return true;
            }
            _ => {}
        }
    }

    // ── Forward remaining keys to the explorer widget ─────────────────────
    let outcome = app.file_explorer.handle_key(key);
    match outcome {
        ExplorerOutcome::Selected(path) => {
            app.apply_explorer_selection(path);
            true
        }
        ExplorerOutcome::Dismissed => {
            app.screen = AppScreen::SelectImage;
            app.input_mode = InputMode::Editing;
            true
        }
        ExplorerOutcome::Pending => true,
        ExplorerOutcome::Unhandled => false,
        ExplorerOutcome::MkdirCreated(_)
        | ExplorerOutcome::TouchCreated(_)
        | ExplorerOutcome::RenameCompleted { .. } => true,
    }
}

// ---------------------------------------------------------------------------
// Screen: SelectDrive
// ---------------------------------------------------------------------------

fn handle_select_drive(app: &mut App, key: KeyEvent) -> bool {
    match key.code {
        // Navigate list.
        KeyCode::Up | KeyCode::Char('k') => {
            app.drive_up();
            true
        }
        KeyCode::Down | KeyCode::Char('j') => {
            app.drive_down();
            true
        }

        // Confirm selection.
        KeyCode::Enter | KeyCode::Char(' ') => {
            if app.available_drives.is_empty() {
                return true; // nothing to select
            }
            try_or_error_screen!(app, app.confirm_drive());
            true
        }

        // Mark / unmark for a multi-device flash.
        KeyCode::Char('m') => {
            try_or_error_screen!(app, app.toggle_mark());
            true
        }

        // Refresh drive list.
        KeyCode::Char('r') | KeyCode::F(5) => {
            app.start_drive_detection();
            true
        }

        // Go back to image selection.
        KeyCode::Backspace | KeyCode::Esc | KeyCode::Char('b') => {
            app.go_back();
            true
        }

        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Screen: DriveInfo
// ---------------------------------------------------------------------------

fn handle_drive_info(app: &mut App, key: KeyEvent) -> bool {
    match key.code {
        // Advance to confirmation.
        KeyCode::Enter | KeyCode::Char('f') => {
            app.advance_to_confirm();
            true
        }

        // Go back to drive selection.
        KeyCode::Backspace | KeyCode::Esc | KeyCode::Char('b') => {
            app.go_back();
            true
        }

        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Screen: ConfirmFlash
// ---------------------------------------------------------------------------

fn handle_confirm_flash(app: &mut App, key: KeyEvent) -> bool {
    match key.code {
        // Confirm and start flash.
        KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
            try_or_error_screen!(app, app.begin_flash());
            true
        }

        // Cancel / go back.
        KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Char('b') => {
            app.go_back();
            true
        }

        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Screen: Flashing
// ---------------------------------------------------------------------------

fn handle_flashing(app: &mut App, key: KeyEvent) -> bool {
    match key.code {
        // Cancel the running flash operation.
        KeyCode::Char('c') | KeyCode::Esc => {
            app.cancel_flash();
            true
        }

        // Toggle keyboard focus on the Log panel.
        KeyCode::Tab => {
            app.toggle_log_focus();
            true
        }

        // Scrolling only applies once the Log panel is focused.
        KeyCode::Up | KeyCode::Char('k') if app.log_focused => {
            app.log_scroll_up();
            true
        }
        KeyCode::Down | KeyCode::Char('j') if app.log_focused => {
            app.log_scroll_down();
            true
        }
        KeyCode::PageUp if app.log_focused => {
            app.log_scroll_page_up();
            true
        }
        KeyCode::PageDown if app.log_focused => {
            app.log_scroll_page_down();
            true
        }
        KeyCode::Home | KeyCode::Char('g') if app.log_focused => {
            app.log_scroll_home();
            true
        }
        KeyCode::End | KeyCode::Char('G') if app.log_focused => {
            app.log_scroll_end();
            true
        }

        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Screen: Complete
// ---------------------------------------------------------------------------

fn handle_complete(app: &mut App, key: KeyEvent) -> bool {
    match key.code {
        // Scroll USB contents.
        KeyCode::Up | KeyCode::Char('k') => {
            app.contents_up();
            true
        }
        KeyCode::Down | KeyCode::Char('j') => {
            app.contents_down();
            true
        }
        KeyCode::PageUp => {
            for _ in 0..10 {
                app.contents_up();
            }
            true
        }
        KeyCode::PageDown => {
            for _ in 0..10 {
                app.contents_down();
            }
            true
        }

        // Flash another image — full reset.
        KeyCode::Char('r') | KeyCode::Char('R') => {
            app.reset();
            true
        }

        // Quit.
        KeyCode::Char('q') | KeyCode::Esc => {
            app.should_quit = true;
            true
        }

        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Screen: Error
// ---------------------------------------------------------------------------

fn handle_error(app: &mut App, key: KeyEvent) -> bool {
    match key.code {
        // Retry — full reset.
        KeyCode::Char('r') | KeyCode::Enter => {
            app.reset();
            true
        }

        // Quit.
        KeyCode::Char('q') | KeyCode::Esc => {
            app.should_quit = true;
            true
        }

        _ => false,
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
