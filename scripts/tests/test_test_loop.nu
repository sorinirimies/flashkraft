#!/usr/bin/env nu
# Tests for scripts/ci/test_loop.nu

use std/assert
use runner.nu *
use ../ci/test_loop.nu [runner_var, host_triple, missing_tools]

def "test test_loop: the runner variable is named after the triple" [] {
    assert equal (runner_var "x86_64-unknown-linux-gnu") "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER"
    assert equal (runner_var "aarch64-unknown-linux-musl") "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER"
}

def "test test_loop: the host triple is read from rustc -vV" [] {
    let out = "rustc 1.98.0 (abc 2026-01-01)\nbinary: rustc\nhost: x86_64-unknown-linux-gnu\nrelease: 1.98.0\n"
    assert equal (host_triple $out) "x86_64-unknown-linux-gnu"
}

def "test test_loop: missing tools are named" [] {
    assert equal (missing_tools ["losetup" "mount" "mkfs.vfat"]) []
    assert equal (missing_tools ["losetup"]) ["mount" "mkfs.vfat"]
    assert equal (missing_tools []) ["losetup" "mount" "mkfs.vfat"]
}

def main [] { run-tests }
