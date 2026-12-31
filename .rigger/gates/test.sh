#!/bin/sh
# The test gate: every workspace crate's tests, then every workspace crate's doc tests.
#
# `cargo test` walks the workspace's test programs one after another, so the gate waits on each
# program's slowest test in turn. nextest runs every test as its own process and draws from all
# the programs at once, which takes about half the time. It runs no doc tests, so `cargo test
# --doc` runs them after it.
#
# One pass lists every failure: neither command stops at its first (`--no-fail-fast`), and the
# doc tests run whether or not the tests passed, so an author sent back by this gate gets all of
# them at once. The gate fails when either command fails. nextest prints no line for a test that
# passes (`--status-level fail`): the evidence kept from a red gate is a few lines picked by words
# such as "error" and "fail", which the names of passing tests hold too.
#
# A red run prints one `test <name> ... FAILED` line for each failed test before nextest's own
# output, which is kept in a temporary file until nextest ends: a failed test's own output would
# fill those few lines by itself, and this way they name as many failed tests as they can hold.
#
# nextest is a tool of its own: without `cargo-nextest` on PATH the gate stops before it runs
# anything. The workflow declares no `requires` for it, because a declared requirement refuses
# every load of the workflow on a machine without the tool, CI's test job included.
#
# The container runtime snippet (.rigger/gates/container-env.sh) is sourced first, in this
# shell, so what it exports - DOCKER_HOST at the local rootless podman when none is set -
# reaches the `cargo` started below and the container-backed tests run instead of skipping.
#
# The snippet is resolved from the working directory, the unit's worktree, whose tree may
# predate it: a missing snippet runs the tests without it, and a snippet that fails to source
# fails the gate before any test runs, never a silent run without the container runtime.
#
# Usage: sh .rigger/gates/test.sh   (from the worktree root)

if ! command -v cargo-nextest >/dev/null 2>&1; then
    echo "The test gate needs cargo-nextest, which is not installed, so no test was started." >&2
    exit 1
fi
if test -f .rigger/gates/container-env.sh; then
    . .rigger/gates/container-env.sh || exit 1
fi

# One line per failed test in the nextest output $1, each test once, in nextest's order. nextest
# right-aligns a status to column 12, which tells its lines from a failed test's own output, set in
# by four more; a leak it only warns of (`LEAK`) is no failure.
failed_tests() {
    LC_ALL=C awk '
        index($0, " [") == 13 &&
        /^ *(FAIL|FAIL \+ LEAK|LEAK-FAIL|TIMEOUT|XFAIL|ABORT|SIG ?[A-Z0-9]+) \[/ {
            sub(/^[^]]*\] */, "")
            sub(/^\([^)]*\) */, "")
            if (!seen[$0]++) print "test " $0 " ... FAILED"
        }' "$1"
}

kept="$(mktemp)" || exit 1
trap 'rm -f "$kept"' EXIT
trap 'exit 1' HUP INT TERM
status=0
if ! cargo nextest run --workspace --no-fail-fast --status-level fail >"$kept" 2>&1; then
    status=1
    failed_tests "$kept"
fi
cat "$kept"
cargo test --workspace --doc --no-fail-fast || status=1
exit "$status"
