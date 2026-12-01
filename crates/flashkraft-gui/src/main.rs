//! FlashKraft GUI — application entry point.
//!
//! The window process is never root. How it gets to write a raw device
//! depends on the install:
//!
//! - **setuid-root install** (packages that set the bit, the NixOS module):
//!   the process starts with a saved root identity and drops its effective
//!   UID to the invoking user before Iced or any other UI subsystem starts.
//!   The flash pipeline regains root only for single device operations.
//! - **plain build** (`cargo run`, `cargo install`, `just install`): the
//!   flash runs in a short-lived, headless child started through `pkexec` —
//!   see [`flashkraft_gui::privileged_helper`].
//!
//! Unlike the TUI, the GUI never re-execs *itself* through sudo/pkexec: that
//! replaces the whole process image and breaks the native file picker's
//! access to the desktop D-Bus/portal session.

fn main() -> iced::Result {
    // Hidden, non-interactive worker mode: started through `pkexec`/`sudo` by
    // an unprivileged GUI to perform the flash. It refuses to run unless it
    // was started by root and re-validates every target itself — see
    // `privileged_helper` — so the flag gives nothing to a normal user, also
    // on a setuid-root install.
    if let Some(code) = flashkraft_gui::privileged_helper::run_if_invoked() {
        std::process::exit(code);
    }

    if let Err(error) = flashkraft_core::flash_helper::initialize_privileges(false) {
        eprintln!("FlashKraft privilege initialization failed: {error}");
        std::process::exit(1);
    }

    flashkraft_gui::run_gui()
}
