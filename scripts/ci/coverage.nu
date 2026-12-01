#!/usr/bin/env nu
# ──────────────────────────────────────────────────────────────────────────────
# FlashKraft — Line coverage, with a floor
# ──────────────────────────────────────────────────────────────────────────────
# Runs the workspace tests under cargo-llvm-cov and fails when line coverage is
# below MIN_LINES. The floor is a ratchet against losing tests, not a target:
# raise it when coverage has clearly moved up; never lower it to get green.
#
# What the figure leaves out by nature: code that needs root (the privilege
# drop, device ioctls — see `just test-loop`), the Windows and macOS branches,
# and the event loops that need a real terminal or window.
#
# Usage:
#   nu scripts/ci/coverage.nu            # summary, fails under the floor
#   nu scripts/ci/coverage.nu --html     # also writes target/llvm-cov/html
# ──────────────────────────────────────────────────────────────────────────────

# Lowest acceptable line coverage of the workspace, in percent.
export const MIN_LINES = 80

# The cargo arguments for a coverage run.
export def coverage_args [min: int, html: bool]: nothing -> list<string> {
    let report = if $html { ["--html"] } else { ["--summary-only"] }
    ["llvm-cov" "--workspace" "--all-features" ...$report "--fail-under-lines" ($min | into string)]
}

def main [--html] {
    ^nu ($env.CURRENT_FILE | path dirname | path join ".." "tools.nu") ensure cargo-llvm-cov
    ^cargo ...(coverage_args $MIN_LINES $html)
    if $html { print "→ target/llvm-cov/html/index.html" }
}
