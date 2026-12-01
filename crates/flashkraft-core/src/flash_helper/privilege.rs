//! Process credentials: the startup privilege drop and the short, checked
//! windows in which the flash pipeline is root again.
//!
//! `seteuid` changes the credentials of the **whole process**, not of one
//! thread. Every switch therefore happens under [`PRIVILEGE_LOCK`], so two
//! flash lanes can never interleave "become root" and "drop root".

use std::sync::OnceLock;

/// Serialises every effective-UID switch of the process.
#[cfg(unix)]
static PRIVILEGE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The unprivileged UID of the user who launched the process.
///
/// Captured in `main.rs` via `nix::unistd::getuid()` before any `seteuid`
/// call and stored here via [`set_real_uid`].
static REAL_UID: OnceLock<u32> = OnceLock::new();

/// Store the real (unprivileged) UID of the process owner.
///
/// Must be called once from `main()` before any flash operation.
/// On non-Unix platforms this is a no-op.
pub fn set_real_uid(uid: u32) {
    let _ = REAL_UID.set(uid);
}

/// Initialize Unix credentials before a UI starts.
///
/// Whatever the starting point, the process ends up running as the user,
/// with root kept — if at all — only as the saved UID:
///
/// 1. **setuid-root binary** — the caller is the real user and root the
///    effective user. The effective UID is dropped back to the caller.
/// 2. **Started as root with a known caller** (`sudo flashkraft-tui`,
///    `pkexec …`, or our own re-exec below) — real and effective UID are set
///    to the caller named by `SUDO_UID`/`PKEXEC_UID`/`FLASHKRAFT_DROP_UID`.
/// 3. **Plain unprivileged start** with `allow_transparent_escalation`
///    — the process re-execs itself once through `sudo -E` or
///    `pkexec` and then lands in case 2. Without the flag, or when neither
///    tool exists, it simply continues unprivileged and a flash reports that
///    it needs root.
///
/// Pass `true` only where a password prompt at start is expected and no
/// device will be touched without it: the TUI and the web server do, except
/// in demo or read-only mode. The GUI always passes `false` — re-exec'ing a
/// graphical app replaces the whole process image, which breaks the native
/// file picker's access to the desktop session; it flashes through a
/// privileged helper process instead.
///
/// Started as root with **no** identifiable caller (a root login shell) is
/// rejected: there is no user to drop to, and an interactive UI must not run
/// as root.
pub fn initialize_privileges(allow_transparent_escalation: bool) -> Result<(), String> {
    #[cfg(unix)]
    {
        use nix::unistd::{geteuid, getuid, seteuid};

        let real = getuid();
        let effective = geteuid();

        // ── setuid-root install: real = invoker, effective = root ──────────
        if effective.is_root() && !real.is_root() {
            set_real_uid(real.as_raw());
            seteuid(real).map_err(|e| format!("Failed to drop root privileges at startup: {e}"))?;
            if geteuid() != real {
                return Err("Failed to verify the startup privilege drop".to_string());
            }
            return Ok(());
        }

        // ── already running fully as root ───────────────────────────────────
        // This happens after our own transparent-escalation re-exec (via
        // sudo/pkexec), or if the user manually ran `sudo flashkraft`.
        if real.is_root() {
            if let Some(drop_uid) = escalation_drop_uid() {
                return drop_to_uid_keeping_saved_root(drop_uid);
            }

            return Err(
                "Refusing to start the interactive application as root. Start it as a normal \
                 user: it asks for root itself when it has to write a device."
                    .to_string(),
            );
        }

        // ── plain unprivileged process: try transparent escalation (Linux) ──
        #[cfg(not(test))]
        if allow_transparent_escalation
            && std::env::var("FLASHKRAFT_ESCALATED").as_deref() != Ok("1")
        {
            try_reexec_as_root(real.as_raw());
            // Only reached if no escalation helper was available, or exec
            // itself failed to start — fall through and continue unprivileged.
        }
        #[cfg(test)]
        let _ = allow_transparent_escalation;

        set_real_uid(real.as_raw());
    }
    #[cfg(not(unix))]
    let _ = allow_transparent_escalation;

    Ok(())
}

/// Read the UID FlashKraft should drop back to after landing at root.
///
/// Checked in order: our own re-exec marker (set right before `execvp` in
/// [`try_reexec_as_root`]), then `SUDO_UID` (set by `sudo`), then
/// `PKEXEC_UID` (set by `pkexec`) — covering both our own transparent
/// escalation and a user manually running `sudo flashkraft`/`pkexec flashkraft`.
#[cfg(unix)]
fn escalation_drop_uid() -> Option<u32> {
    for var in ["FLASHKRAFT_DROP_UID", "SUDO_UID", "PKEXEC_UID"] {
        if let Ok(value) = std::env::var(var)
            && let Ok(uid) = value.parse::<u32>()
            && uid != 0
        {
            return Some(uid);
        }
    }
    None
}

/// Drop real+effective UID to `uid` while keeping the saved-set-UID at root.
///
/// This is the same POSIX mechanism a setuid-root binary relies on: as long
/// as the saved-set-UID is 0, an unprivileged process may always `seteuid(0)`
/// to briefly reacquire root, then `seteuid(caller)` to drop back down.
///
/// The group identity is dropped for good first (primary group and
/// supplementary groups of `uid`): only the user ID is ever needed again,
/// and files the UI writes — its settings — must belong to the user's
/// group, not to root's.
#[cfg(unix)]
#[allow(
    unsafe_code,
    reason = "clears the escalation variables at startup; setreuid where there is no setresuid"
)]
fn drop_to_uid_keeping_saved_root(uid: u32) -> Result<(), String> {
    use nix::unistd::{Uid, geteuid, getuid};

    let target = Uid::from_raw(uid);
    drop_groups_to(target)?;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    nix::unistd::setresuid(target, target, Uid::from_raw(0))
        .map_err(|e| format!("Failed to drop root privileges after escalation: {e}"))?;

    // macOS and the BSDs have no setresuid. `setreuid(caller, 0)` makes the
    // real UID the caller's and — because the real UID changes — sets the
    // saved UID to the effective one, root. `seteuid` then drops the
    // effective UID and leaves the saved one alone.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        if unsafe { nix::libc::setreuid(uid, 0) } != 0 {
            return Err(format!(
                "Failed to drop root privileges after escalation: {}",
                std::io::Error::last_os_error()
            ));
        }
        nix::unistd::seteuid(target)
            .map_err(|e| format!("Failed to drop root privileges after escalation: {e}"))?;
    }

    if getuid() != target || geteuid() != target {
        return Err("Failed to verify the post-escalation privilege drop".to_string());
    }

    set_real_uid(uid);
    // SAFETY: runs at startup, before any other thread exists.
    unsafe {
        std::env::remove_var("FLASHKRAFT_ESCALATED");
        std::env::remove_var("FLASHKRAFT_DROP_UID");
    }
    Ok(())
}

/// Give up root's groups for the groups of `user`, while still root.
///
/// A user without a passwd entry keeps the groups the process has: there is
/// nothing to look the right ones up in.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn drop_groups_to(user: nix::unistd::Uid) -> Result<(), String> {
    use nix::unistd::{User, getgid, initgroups, setresgid};

    let Ok(Some(entry)) = User::from_uid(user) else {
        return Ok(());
    };
    let name = std::ffi::CString::new(entry.name)
        .map_err(|_| "User name contains an embedded NUL".to_string())?;
    initgroups(&name, entry.gid)
        .and_then(|()| setresgid(entry.gid, entry.gid, entry.gid))
        .map_err(|e| format!("Failed to drop root's groups after escalation: {e}"))?;
    if getgid() != entry.gid {
        return Err("Failed to verify the post-escalation group drop".to_string());
    }
    Ok(())
}

/// Only the user ID is dropped where `initgroups` differs per system
/// (macOS, BSDs); the process keeps the groups `sudo` gave it.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn drop_groups_to(_user: nix::unistd::Uid) -> Result<(), String> {
    Ok(())
}

/// Re-exec the current process through `sudo -E` or `pkexec`, replacing the
/// process image on success (`execvp` never returns in that case).
///
/// `sudo -E` is tried first because it preserves the full environment.
/// `pkexec` is the fallback, providing a graphical polkit prompt.
///
/// `FLASHKRAFT_DROP_UID` records the original unprivileged UID so
/// [`escalation_drop_uid`] can restore it after the re-exec'd process lands
/// at root; `FLASHKRAFT_ESCALATED` guards against a re-exec loop if the
/// escalation tool is present but keeps failing.
#[cfg(all(unix, not(test)))]
#[allow(
    unsafe_code,
    reason = "sets the escalation variables the re-exec'd process reads"
)]
fn try_reexec_as_root(original_uid: u32) {
    use std::ffi::CString;

    // `/proc/self/exe` on Linux; `current_exe` elsewhere.
    let self_exe = match std::fs::read_link("/proc/self/exe").or_else(|_| std::env::current_exe()) {
        Ok(p) => p,
        Err(_) => return,
    };
    let self_exe_str = match self_exe.to_str() {
        Some(s) => s.to_owned(),
        None => return,
    };

    let extra_args: Vec<String> = std::env::args().skip(1).collect();

    // SAFETY: runs at startup, before any other thread exists.
    unsafe {
        std::env::set_var("FLASHKRAFT_ESCALATED", "1");
        std::env::set_var("FLASHKRAFT_DROP_UID", original_uid.to_string());
    }

    if which_exists("sudo") {
        let mut argv: Vec<CString> = vec![c_str("sudo"), c_str("-E"), c_str(&self_exe_str)];
        argv.extend(extra_args.iter().map(|a| c_str(a)));
        let _ = nix::unistd::execvp(&c_str("sudo"), &argv);
    }

    if which_exists("pkexec") {
        let mut argv: Vec<CString> = vec![c_str("pkexec"), c_str(&self_exe_str)];
        argv.extend(extra_args.iter().map(|a| c_str(a)));
        let _ = nix::unistd::execvp(&c_str("pkexec"), &argv);
    }

    // Neither helper available (or both failed to exec) — unset the guards
    // so a later manual retry isn't mistaken for an already-attempted one.
    // SAFETY: still at startup, before any other thread exists.
    unsafe {
        std::env::remove_var("FLASHKRAFT_ESCALATED");
        std::env::remove_var("FLASHKRAFT_DROP_UID");
    }
}

/// Build a `CString`, replacing interior NULs with `?` rather than panicking.
#[cfg(all(unix, not(test)))]
fn c_str(s: &str) -> std::ffi::CString {
    let sanitised: Vec<u8> = s.bytes().map(|b| if b == 0 { b'?' } else { b }).collect();
    // No NUL is left, so `new` cannot fail.
    std::ffi::CString::new(sanitised).unwrap_or_default()
}

/// Return `true` if `name` is an executable file reachable via `PATH`.
#[cfg(any(target_os = "linux", all(unix, not(test))))]
pub(super) fn which_exists(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .any(|dir| {
            let p = std::path::Path::new(dir).join(name);
            std::fs::metadata(&p)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

/// Retrieve the stored real UID, falling back to the current effective UID.
#[cfg(unix)]
pub(super) fn real_uid() -> nix::unistd::Uid {
    let raw = REAL_UID
        .get()
        .copied()
        .unwrap_or_else(|| nix::unistd::getuid().as_raw());
    nix::unistd::Uid::from_raw(raw)
}

/// Returns `true` if the calling process can regain root privileges for the
/// duration of a single privileged operation (i.e. the internal
/// `with_effective_root` helper would succeed).
///
/// This is `true` for setuid-root installs (the saved-set-UID is `0`) and for
/// processes already running as root (e.g. `sudo flashkraft`). It is `false`
/// for a plain unprivileged build such as one started with `cargo run` — in
/// that case the caller should fall back to spawning a short-lived privileged
/// helper process (via `pkexec`/`sudo`) rather than attempting the raw-device
/// operation in-process.
#[cfg(unix)]
pub fn can_escalate_in_process() -> bool {
    use nix::unistd::{Uid, geteuid, seteuid};

    let _guard = PRIVILEGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if geteuid().is_root() {
        return true;
    }

    let caller = geteuid();
    if seteuid(Uid::from_raw(0)).is_ok() {
        // This was only a probe — immediately drop back.
        let _ = seteuid(caller);
        true
    } else {
        false
    }
}

/// Non-Unix platforms (Windows) use a completely different privilege model
/// (UAC/administrator elevation via the executable's manifest), so the
/// in-process path is always attempted there.
#[cfg(not(unix))]
pub fn can_escalate_in_process() -> bool {
    true
}

/// Run `operation` with effective UID 0, then drop back to the caller.
///
/// Calls are serialised process-wide (see [`PRIVILEGE_LOCK`]): keep
/// `operation` to a single syscall-sized step — never a whole write loop.
/// If root cannot be dropped again the process aborts.
#[cfg(unix)]
pub(super) fn with_effective_root<T>(
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    use nix::unistd::{Uid, geteuid, seteuid};

    let _guard = PRIVILEGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let caller = real_uid();
    let already_root = geteuid().is_root();
    if !already_root {
        seteuid(Uid::from_raw(0)).map_err(|e| format!("Unable to acquire root privileges: {e}"))?;
        if !geteuid().is_root() {
            return Err("Unable to verify root privilege acquisition".to_string());
        }
    }

    let result = operation();

    if !already_root && (seteuid(caller).is_err() || geteuid() != caller) {
        // Returning to a multithreaded UI while still privileged is unsafe.
        std::process::abort();
    }

    result
}

/// `true` when the process was *started* by root (real UID 0) — the state a
/// `pkexec`/`sudo` child is in, and the one state a setuid-root binary run by
/// a normal user is never in.
#[cfg(unix)]
pub fn started_by_root() -> bool {
    nix::unistd::getuid().is_root()
}

/// Windows has no real/effective split; elevation is all-or-nothing.
#[cfg(not(unix))]
pub fn started_by_root() -> bool {
    true
}

/// Credentials for a headless privileged helper that `pkexec`/`sudo` started.
///
/// Refuses unless the process was started by root: a setuid-root binary run
/// by a normal user must never enter helper mode, because helper mode takes
/// its image and device from the command line.
///
/// When the caller's UID is known (`PKEXEC_UID` / `SUDO_UID`) the helper
/// drops to it and keeps root only as the saved UID, exactly like the
/// interactive front-ends: the image is then opened as the caller, so the
/// helper cannot be used to read a file the caller could not read.
pub fn initialize_helper_privileges() -> Result<(), String> {
    if !started_by_root() {
        return Err("The flash helper only runs when started by root (pkexec/sudo)".to_string());
    }
    #[cfg(unix)]
    if let Some(uid) = escalation_drop_uid() {
        return drop_to_uid_keeping_saved_root(uid);
    }
    #[cfg(unix)]
    set_real_uid(0);
    Ok(())
}
