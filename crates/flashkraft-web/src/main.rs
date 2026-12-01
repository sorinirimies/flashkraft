//! `flashkraft-web` — local web dashboard.
//!
//! Binds `127.0.0.1:3000` by default; `--host` / `--port` (or `HOST` / `PORT`)
//! override. The page opens in your browser on start; `--no-open` skips that.

use clap::Parser;
use flashkraft_web::{ServerOptions, serve};

#[derive(Debug, Parser)]
#[command(name = "flashkraft-web", version, about)]
struct Args {
    /// Interface to bind (0.0.0.0 exposes it on the network — there is no auth).
    #[arg(long, env = "HOST", default_value = "127.0.0.1")]
    host: String,

    /// Port to listen on.
    #[arg(long, short, env = "PORT", default_value_t = 3000)]
    port: u16,

    /// Don't open the dashboard in a browser on start.
    #[arg(long)]
    no_open: bool,

    /// Show fake drives instead of the real ones (same as FLASHKRAFT_DEMO=1).
    #[arg(long)]
    demo: bool,

    /// Never flash from the browser (list drives and history only).
    #[arg(long)]
    read_only: bool,

    /// Print every theme name and exit.
    #[arg(long)]
    list_themes: bool,
}

/// Whether this run may have to open a raw device (and so may ask for root).
fn needs_root(can_flash: bool, demo: bool) -> bool {
    can_flash && !demo
}

fn main() -> std::io::Result<()> {
    let args = Args::parse();
    if args.list_themes {
        for name in flashkraft_core::THEME_NAMES {
            println!("{name}");
        }
        return Ok(());
    }
    if args.demo {
        flashkraft_core::commands::demo::enable();
    }
    let can_flash = flashkraft_web::flash::flashing_allowed(&args.host, args.read_only);
    // Same privilege model as the TUI: drop root now, regain it only inside
    // the flash pipeline. Before the runtime starts any threads. A server
    // that will never write a device (read-only, demo, or reachable from the
    // network) must not ask for a password at all.
    flashkraft_core::flash_helper::initialize_privileges(needs_root(
        can_flash,
        // `--demo`, or `FLASHKRAFT_DEMO=1` in the environment.
        flashkraft_core::commands::demo::is_demo(),
    ))
    .map_err(std::io::Error::other)?;
    flashkraft_web::flash::configure(can_flash);
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve(ServerOptions {
            host: args.host,
            port: args.port,
            open_browser: !args.no_open,
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_only_asked_for_when_a_device_may_be_written() {
        assert!(needs_root(true, false));
        assert!(!needs_root(true, true), "demo never opens a device");
        assert!(!needs_root(false, false), "read-only or network-bound");
        assert!(!needs_root(false, true));
    }

    #[test]
    fn command_line_is_well_formed() {
        use clap::CommandFactory;
        Args::command().debug_assert();
        let args = Args::parse_from(["flashkraft-web", "--read-only", "--port", "8123"]);
        assert!(args.read_only && args.port == 8123 && !args.demo);
    }
}
