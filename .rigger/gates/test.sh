#!/bin/sh
# The test gate: the tests of what a change touched, side by side under nextest, then the doc
# tests of the libraries it touched. The whole suites run weekly in CI.
#
# Usage: sh .rigger/gates/test.sh [base]   (from the worktree root; .rigger/gates/base.sh says
# which diff no base and a base select)
#
# Each path the diff from the base names selects:
#   what decides how the code is built (a Cargo.toml, Cargo.lock, a build.rs, build/, .cargo/,
#     .config/nextest.toml): every workspace crate's tests and doc tests;
#   a file of a crate under crates/: that package's tests and doc tests;
#   a file under the root src/: the root package's unit tests and doc tests, and the module of the
#     `all` executable named after its first component, when there is one (src/cli/: `cli`);
#   either of those two: the sweep suite (`prompt_surface_sweep`), which reads the literals of
#     each crate's `prompt_surface` module and checks every committed rendered document against
#     its render;
#   a file under skills/ or docs/handbook/, where rendered documents are, a deleted one too: the
#     sweep suite alone;
#   what the root suites share or run (tests/common/, tests/fixtures/, .rigger/gates/, scaffold/):
#     every test of the root package;
#   tests/all.rs: nothing, since a suite it mounts is selected by its own path;
#   any other test file: its own test executable when Cargo.toml declares one, else its module of
#     the `all` executable. A deleted one selects nothing.
# A change that selects nothing passes with no test run. A selection that runs no test fails, which
# is nextest's own rule.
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
# every load of the workflow on a machine without the tool.
#
# The container runtime snippet (.rigger/gates/container-env.sh) is sourced before any test, in
# this shell, so what it exports - DOCKER_HOST at the local rootless podman when none is set -
# reaches the `cargo` started below and the container-backed tests run instead of skipping.
#
# The snippet is resolved from the working directory, the unit's worktree, whose tree may
# predate it: a missing snippet runs the tests without it, and a snippet that fails to source
# fails the gate before any test runs, never a silent run without the container runtime.

if ! command -v cargo-nextest >/dev/null 2>&1; then
    echo "The test gate needs cargo-nextest, which is not installed, so no test was started." >&2
    exit 1
fi
. "$(dirname "$0")/base.sh" || exit 1
gate_base test "$@"

# Whether the root suite $1 is a test executable of its own, which Cargo.toml declares.
own_executable() {
    grep -qF "path = \"tests/$1.rs\"" Cargo.toml
}

# What each changed path read from stdin selects, one line each: `--workspace`, or a package, `doc`
# when its doc tests run too (else `-`), and the nextest filter of its tests.
selection() {
    sweep='rigger - binary_id(rigger::all) & test(/^prompt_surface_sweep::/)'
    while IFS= read -r path; do
        case "$path" in
        Cargo.toml | Cargo.lock | build.rs | */build.rs | build/* | .cargo/* | .config/nextest.toml | crates/*/Cargo.toml)
            echo "--workspace" ;;
        crates/*/*)
            crate=${path#crates/}
            package=$(awk -F '"' '/^name = / { print $2; exit }' "crates/${crate%%/*}/Cargo.toml")
            echo "$package doc package($package)"
            echo "$sweep" ;;
        src/*)
            echo "rigger doc package(rigger) & (kind(lib) + kind(bin))"
            echo "$sweep"
            suite=${path#src/}
            suite=${suite%%/*}
            suite=${suite%.rs}
            if test -e "tests/$suite.rs" && ! own_executable "$suite"; then
                echo "rigger - binary_id(rigger::all) & test(/^$suite::/)"
            fi ;;
        skills/* | docs/handbook/*)
            echo "$sweep" ;;
        tests/all.rs) ;;
        tests/common/* | tests/fixtures/* | .rigger/gates/* | scaffold/*)
            echo "rigger - package(rigger)" ;;
        tests/*.rs | tests/*/*)
            test -e "$path" || continue
            module=${path#tests/}
            suite=${module%%/*}
            suite=${suite%.rs}
            if own_executable "$suite"; then
                echo "rigger - binary_id(rigger::$suite)"
                continue
            fi
            case "$module" in
            *.rs) module=${module%.rs} module=${module%/mod} ;;
            *) module=$suite ;;
            esac
            echo "rigger - binary_id(rigger::all) & test(/^$(echo "$module" | sed 's|/|::|g')::/)" ;;
        esac
    done
}

changed=$(git -c core.quotePath=false diff --no-renames --name-only "$base"...HEAD) || exit 1
selected=$(printf '%s\n' "$changed" | selection | sort -u)
# $packages and $docs are word lists of cargo's package options, split on purpose.
case "$selected" in
'')
    echo "No code changed, so no test was run."
    exit 0 ;;
*--workspace*)
    packages=--workspace
    docs=--workspace
    set -- ;;
*)
    packages=$(echo "$selected" | awk '{ print "-p", $1 }' | sort -u)
    docs=$(echo "$selected" | awk '$2 == "doc" { print "-p", $1 }' | sort -u)
    set -- -E "$(echo "$selected" | awk '{ sub(/^[^ ]+ [^ ]+ /, ""); printf "%s%s", sep, $0; sep = " + " }')" ;;
esac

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
if ! cargo nextest run $packages "$@" --no-fail-fast --status-level fail >"$kept" 2>&1; then
    status=1
    failed_tests "$kept"
fi
cat "$kept"
test -z "$docs" || cargo test $docs --doc --no-fail-fast || status=1
exit "$status"
