//! FlashKraft TUI — application entry point.
//!
//! Privileges are initialized before the Tokio runtime is created, ensuring no
//! application thread starts with effective root privileges. A setuid-root
//! installation retains only the saved identity needed by the core flash
//! pipeline for narrowly scoped raw-device operations.
//!
//! Unlike the GUI, the TUI opts into transparent sudo/pkexec escalation for
//! non-setuid installs (`cargo run`/`cargo install`): the TUI is already tied
//! to a terminal, so `sudo` prompting for a password there is expected,
//! unsurprising behaviour, and the re-exec never disturbs a display/D-Bus
//! session the TUI doesn't use anyway. See
//! `flashkraft_core::flash_helper::initialize_privileges`.
//!
//! With a subcommand (`list`, `flash`, `clone`, `backup`) the binary is a
//! plain command-line tool — see [`flashkraft_tui::cli`].

use clap::Parser;

fn main() -> anyhow::Result<()> {
    let cli = flashkraft_tui::cli::Cli::parse();
    let demo = flashkraft_core::commands::demo::is_demo();

    // A command: do it and leave. No interface, no async runtime.
    if let Some(command) = &cli.command {
        // Demo mode never opens a device, so root is neither needed nor refused.
        if !demo {
            flashkraft_core::flash_helper::initialize_privileges(command.needs_root(demo))
                .map_err(anyhow::Error::msg)?;
        }
        std::process::exit(flashkraft_tui::cli::run_with_stdio(command));
    }

    // Demo mode never opens a device, so it must not ask for a password.
    flashkraft_core::flash_helper::initialize_privileges(!demo).map_err(anyhow::Error::msg)?;

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(flashkraft_tui::run())
}
