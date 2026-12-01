#!/usr/bin/env nu
# Tests for scripts/ci/coverage.nu

use std/assert
use runner.nu *
use ../ci/coverage.nu [MIN_LINES, coverage_args]

def "test coverage: the floor is passed to cargo-llvm-cov" [] {
    let args = coverage_args 80 false
    assert equal ($args | first 3) ["llvm-cov" "--workspace" "--all-features"]
    let at = ($args | enumerate | where item == "--fail-under-lines" | get index.0)
    assert equal ($args | get ($at + 1)) "80"
    assert ("--summary-only" in $args)
    assert ("--html" not-in $args)
}

def "test coverage: html replaces the summary" [] {
    let args = coverage_args 50 true
    assert ("--html" in $args)
    assert ("--summary-only" not-in $args)
}

def "test coverage: the floor is a sane percentage" [] {
    assert ($MIN_LINES >= 50 and $MIN_LINES <= 100)
}

def main [] { run-tests }
