//! FlashKraft TUI — Fully Functional Example
//!
//! Runs the complete Ratatui terminal application exactly as the
//! `flashkraft-tui` binary does.  The only difference is the banner
//! printed to stderr before the alternate screen opens.
//!
//! # What you get
//!
//! - Full keyboard-driven multi-screen UI
//! - Built-in file explorer  (Tab / Ctrl+F)
//! - Live drive detection    (r / F5)
//! - Drive info + pie-chart
//! - Confirm-flash checklist
//! - Real flash progress (needs a USB target and root — use the installed `flashkraft-tui`)
//!
//! # Keyboard quick-reference
//!
//! | Screen       | Key            | Action                        |
//! |--------------|----------------|-------------------------------|
//! | SelectImage  | i / Enter      | Start typing a path           |
//! | SelectImage  | Tab / Ctrl+F   | Open file browser             |
//! | SelectImage  | Esc / q        | Quit                          |
//! | BrowseImage  | j/k / ↑↓       | Navigate                      |
//! | BrowseImage  | Enter          | Descend / select file         |
//! | BrowseImage  | Backspace      | Ascend to parent              |
//! | BrowseImage  | Esc / q        | Dismiss                       |
//! | SelectDrive  | j/k / ↑↓       | Scroll drive list             |
//! | SelectDrive  | r / F5         | Refresh drives                |
//! | SelectDrive  | Enter / Space  | Confirm drive                 |
//! | SelectDrive  | Esc / b        | Go back                       |
//! | DriveInfo    | f / Enter      | Advance to confirm            |
//! | DriveInfo    | Esc / b        | Go back                       |
//! | ConfirmFlash | y / Y          | Begin flashing                |
//! | ConfirmFlash | n / Esc / b    | Go back                       |
//! | Flashing     | c / Esc        | Cancel                        |
//! | Complete     | r / R          | Reset to start                |
//! | Complete     | q / Esc        | Quit                          |
//! | Error        | r / Enter      | Reset to start                |
//! | Error        | q / Esc        | Quit                          |
//! | Any          | Ctrl+C / Ctrl+Q| Force quit                    |
//!
//! # Run
//!
//! ```bash
//! cargo run -p flashkraft-tui --example tui
//! # or via just:
//! just example-tui
//! ```

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // ── Credentials ──────────────────────────────────────────────────────────
    //
    // The example never asks for root (`false`): it is for looking at the UI.
    // A flash started from it works with a setuid-root binary and otherwise
    // reports that it has no permission to write the device.
    flashkraft_core::flash_helper::initialize_privileges(false).map_err(anyhow::Error::msg)?;

    // ── Banner (written before alternate screen opens) ────────────────────────
    eprintln!();
    eprintln!("  ⚡ FlashKraft TUI");
    eprintln!("  ─────────────────────────────────────────────");
    eprintln!("  A keyboard-driven OS image writer.");
    eprintln!();
    eprintln!("  Quick start:");
    eprintln!("    1. Press i or Enter to type an image path");
    eprintln!("       (or Tab / Ctrl+F to browse for a file)");
    eprintln!("    2. Select a target drive with j / k, then Enter");
    eprintln!("    3. Review drive info, press f to continue");
    eprintln!("    4. Read the safety checklist, press y to flash");
    eprintln!("    5. Press q or Esc when done");
    eprintln!();
    eprintln!("  This example does not ask for root, so a real flash is refused.");
    eprintln!("  Try it without a drive:  FLASHKRAFT_DEMO=1 cargo run -p flashkraft-tui");
    eprintln!("  ─────────────────────────────────────────────");
    eprintln!();

    // ── Run the full TUI event loop ───────────────────────────────────────────
    flashkraft_tui::run().await
}
