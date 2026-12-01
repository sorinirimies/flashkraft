#!/usr/bin/env nu
# ──────────────────────────────────────────────────────────────────────────────
# FlashKraft — The flash pipeline on a loop device
# ──────────────────────────────────────────────────────────────────────────────
# Runs crates/flashkraft-core/tests/loop_device.rs: a real block device (a loop
# device over a temp file) is formatted, mounted, flashed and read back. No
# real drive is touched.
#
# The tests need root. They are built as you and only *run* through sudo —
# cargo's test runner setting — so nothing in target/ ends up owned by root.
# Needs losetup, mount and mkfs.vfat (dosfstools).
#
# Usage: nu scripts/ci/test_loop.nu
# ──────────────────────────────────────────────────────────────────────────────

# The environment variable that sets cargo's runner for a target triple.
export def runner_var [triple: string]: nothing -> string {
    $"CARGO_TARGET_($triple | str uppercase | str replace --all '-' '_')_RUNNER"
}

# The host triple from `rustc -vV` output.
export def host_triple [rustc_vv: string]: nothing -> string {
    $rustc_vv | lines | where {|l| $l | str starts-with "host: " } | first | str replace "host: " "" | str trim
}

# The tools the tests call, that are missing here.
export def missing_tools [available: list<string>]: nothing -> list<string> {
    ["losetup" "mount" "mkfs.vfat"] | where {|t| $t not-in $available }
}

def main [] {
    let have = (["losetup" "mount" "mkfs.vfat"] | where {|t| (which $t | is-not-empty) })
    let missing = (missing_tools $have)
    if ($missing | is-not-empty) {
        print -e $"(ansi red)✗(ansi reset) missing: ($missing | str join ', ') — install util-linux and dosfstools"
        exit 1
    }
    let var = (runner_var (host_triple (^rustc -vV)))
    with-env { $var: "sudo -E" } {
        ^cargo test -p flashkraft-core --test loop_device -- --ignored --test-threads=1
    }
}
