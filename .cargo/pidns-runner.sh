#!/bin/sh
# Cargo test runner: every test binary runs inside a fresh user+pid+mount namespace.
#
# WHY (load-bearing - read before removing): rigger's own tests and reapers signal processes
# by COMPUTED identity - a process-group id, a pid read from a marker, a /proc cwd scan. A
# computed target that resolves too wide becomes kill(-1, SIGKILL): every process the operator
# owns. That destroyed the operator's entire desktop session (Xorg, gnome-shell, the terminal,
# systemd --user) at least seven times between 2026-08-15 and 2026-09-01, twice from a cargo
# test suite under cargo-mutants. Inside this namespace the ONLY reachable processes are the
# test binary's own descendants: kill(-1) kills the namespace and nothing else, and a /proc
# scan sees nothing but the namespace. The kernel also reaps every descendant when the test
# binary (pid 1 in here) exits, so no test can leak a detached process into the operator's
# session. The test still runs as the real uid (--map-current-user) with NO capabilities after
# exec, so file-permission and ownership tests behave exactly as outside.
#
# This is containment, not the fix: the standing rule is that rigger issues NO OS-level kills
# at all - lifecycle is handle-bound and internal (see specs/78-no-os-level-kills.md and the
# `no-os-kill` gate in .rigger/workflow.yml). The runner exists so a regression, a mutant, or a
# not-yet-fixed tree can never again take the machine down while that rule is being enforced.
#
# Fails CLOSED: if the namespace cannot be created, the test binary is NOT run unsandboxed.
# RIGGER_PIDNS=off        opt out - ONLY for a throwaway environment (a CI container without
#                         unprivileged user namespaces); never on an operator's workstation.
# RIGGER_PIDNS_TRACE=1    print one line per invocation to stderr (proof that the runner ran).
set -u
# Scratch placement (2026-09-11): every test binary gets a TMPDIR OUTSIDE the repository.
# A test fixture created under a TMPDIR nested inside the repo (agents pinned TMPDIR to
# .rigger/tmp/agent-scratch) sits inside the real git tree: a fixture with its own .rigger
# store but no .git resolves the REAL repo and the REAL scratch root while reading the
# fixture's unit-less events, and the step it drives sweeps every live unit worktree as
# terminal (u87c3, 2026-09-11 - all rigger-wt-* worktrees of a running spec vanished
# mid-round). Twelve store-walk unit tests fail the same way for the same nesting. The
# default lives on the large mount under the user cache, never under /tmp (the root
# partition) and never under any .rigger; RIGGER_TEST_TMPDIR overrides it explicitly.
# Applies to the RIGGER_PIDNS=off path too (CI), so the placement rule has one home. The user
# cache is the one rigger resolves: XDG_CACHE_HOME when it is an absolute path (the XDG base
# directory specification makes a relative value invalid), else `.cache` under the home.
case "${XDG_CACHE_HOME:-}" in
    /*) cache_home=$XDG_CACHE_HOME ;;
    *) cache_home=$HOME/.cache ;;
esac
TMPDIR="${RIGGER_TEST_TMPDIR:-$cache_home/rigger/test-tmp}"
export TMPDIR
mkdir -p "$TMPDIR" 2>/dev/null || true
# A run's scratch root never reaches a test (2026-12-28): a driver started with RIGGER_TMPDIR set
# hands it to every agent and gate, and a suite either one starts then built its fixtures in that
# live run's scratch root, where a fixture's sweep deleted the run's build cache, agent streams and
# agent scratch. A test that drives a scratch root of its own sets it itself.
unset RIGGER_TMPDIR
# The runner owns TMPDIR's lifecycle (2026-09-15). A test binary stopped mid-run (a gate or
# mutant timeout, a dead driver) never drops its tempdirs, and rigger's in-process unit tests
# resolve the cache-home scratch root from the ambient environment, so every fixture repo
# under TMPDIR used to leave one root behind in the OPERATOR's real ~/.cache/rigger - 105k of
# them (about 1 GB) in three days, until a shell glob over that directory exhausted memory. So:
# an entry idle for three hours is stale (nothing runs that long under the one-hour cap
# below) and is removed here; and the cache home for every test binary lives under TMPDIR,
# refreshed at each start so it is only ever swept when the whole suite has been idle that
# long. Inside it, rigger's own orphan-root reclaim keeps the directory small as tests run.
# One start at a time sweeps and refreshes: nextest starts a runner for every test, dozens at
# once, and a sweep that found the cache home stale would otherwise remove it from under a test
# whose own start had just made it anew.
XDG_CACHE_HOME="$TMPDIR/xdg-cache"
export XDG_CACHE_HOME
(
  flock 9
  find "$TMPDIR" -mindepth 1 -maxdepth 1 ! -name .sweep.lock -mmin +180 -exec rm -rf {} +
  mkdir -p "$XDG_CACHE_HOME"
  touch "$XDG_CACHE_HOME"
) 9>"$TMPDIR/.sweep.lock" 2>/dev/null || true
# Test git never signs (2026-09-11): the operator's global git has commit.gpgsign=true and the
# ~43 `git commit` sites in the unit tests never turn it off, so every test commit runs gpg
# against the operator's keyring - keyring-lock contention and a one-in-ten `git worktree add`
# race whenever several agents run the suite at once (spec 90 criterion 1). The signing keys are
# overridden through git's environment-config channel (git >= 2.31), which outranks even a
# config file a test names itself; production `rigger` runs are not under this runner and still
# sign with the operator's own config.
GIT_CONFIG_COUNT=2
GIT_CONFIG_KEY_0=commit.gpgsign
GIT_CONFIG_VALUE_0=false
GIT_CONFIG_KEY_1=tag.gpgsign
GIT_CONFIG_VALUE_1=false
# The rest of the operator's config decides nothing either: git reads no global and no system
# config here, so a hooks path, a default branch name, a template or a credential helper of the
# machine's never reaches a test. A test that drives a config of its own sets GIT_CONFIG_GLOBAL
# on its own command, which wins.
GIT_CONFIG_GLOBAL=/dev/null
GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
# Test git never signs OR prompts, and always commits as the same fixed identity
# (2026-09-15, spec 90 criterion 1): the block above closed the gpg half; the ~43 `git commit`
# sites still relied on ambient identity (repo config, or nothing - which fails outright with
# no operator gitconfig at all) and nothing stopped an interactive credential/passphrase
# prompt from hanging a test binary that has no TTY to answer it. Fixed author/committer
# identity, unrelated to and un-asserted by any existing test, so every commit succeeds
# deterministically; GIT_TERMINAL_PROMPT=0 refuses any prompt instead of hanging on one. A
# test that wants ITS OWN identity still gets it - these are plain environment variables, so a
# test's own `.env("GIT_AUTHOR_NAME", ...)` on its own `Command` overrides this default for
# that one child process, same as it always could.
GIT_AUTHOR_NAME=rigger-test
GIT_AUTHOR_EMAIL=rigger-test@localhost
GIT_COMMITTER_NAME=rigger-test
GIT_COMMITTER_EMAIL=rigger-test@localhost
GIT_TERMINAL_PROMPT=0
export GIT_CONFIG_COUNT GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0 GIT_CONFIG_KEY_1 GIT_CONFIG_VALUE_1 \
  GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL GIT_TERMINAL_PROMPT
# Low CPU priority for every test binary too (2026-09-11): a run's review fan-out runs many
# full suites at once; tests yield to the operator's interactive work like compiles do.
#
# The test process dies with its launcher (2026-09-12): cargo-mutants times a mutant out by
# ending its `cargo test` child, and cargo is the runner's parent - nothing told the runner.
# The namespace and the test binary under it survived every timeout, kept cargo-mutants'
# output pipe open (the sweep sat on one mutant for an hour, reading a pipe held by an
# orphan), and each orphan spun at 7-20 cores under systemd --user, one for 6.6 hours.
# `setpriv --pdeathsig=KILL` (util-linux >= 2.33) marks THIS pid (nice, setpriv and unshare
# all exec in place, so it is the same pid cargo waits on) to receive SIGKILL the moment its
# parent exits; `--kill-child` then takes the test binary with it. The plain path gets the
# same mark so a CI container cannot hang a sweep either.
#
# Memory bound: cap each test process's address space at 7 GiB. The cap bounds ADDRESS SPACE,
# not resident memory, and is sized from the root package's integration tests, which are ONE
# executable (`all`, about 2,700 tests on up to 128 threads): measured on the default lane at the
# default thread count, its peak virtual size (VmPeak) is 3.06 GiB and its peak resident memory
# 1.1 GiB (1.6 GiB over the cargo process tree), so the cap is about twice the virtual peak,
# rounded up to a whole GiB. It also bounds a runaway: a mutation sweep is never one process
# (`cargo mutants -j 3` runs three copies of the suite, each with nextest's one-process-per-test
# fan-out, 32 at once on a 32-core box), so a runaway mutant is up to ~100 identical runaways,
# and eight children that each grow past the cap fail their own allocation instead of growing
# until the global OOM killer ends the operator's session. The WHOLE sweep is bounded separately
# by the mutation gate's own memory scope (.rigger/gates/mutation.sh); this cap bounds each
# process. RIGGER_TEST_AS_BYTES overrides it for one invocation. The test process also runs on
# two malloc arenas: glibc reserves 64 MiB of address space for each arena and opens another
# whenever a thread finds the others locked, up to eight per core, so a binary running its tests
# on many threads grows its address space with lock contention rather than with memory and
# reaches the cap under load; two arenas keep the cap measuring what the tests really allocate.
as_bytes="${RIGGER_TEST_AS_BYTES:-7516192768}"
export MALLOC_ARENA_MAX=2
if [ "${RIGGER_PIDNS:-on}" = "off" ]; then
  # TERM here, not KILL: `timeout` forwards a TERM it receives to the test binary and exits;
  # a KILL would end only `timeout` and orphan the binary. The cap below still bounds a
  # binary that ignores TERM.
  exec nice -n 10 setpriv --pdeathsig=TERM timeout -s KILL "${RIGGER_TEST_MAX_SECS:-3600}" prlimit --as="$as_bytes" -- "$@"
fi
if [ -n "${RIGGER_PIDNS_TRACE:-}" ]; then
  echo "pidns-runner: $1" >&2
fi
if ! unshare --user --map-current-user --pid --fork --mount-proc true 2>/dev/null; then
  echo "pidns-runner: cannot create a user+pid namespace on this host; REFUSING to run the test binary unsandboxed: $1" >&2
  echo "pidns-runner: set RIGGER_PIDNS=off only in a throwaway environment (never on a workstation)." >&2
  exit 1
fi
# The memory bound is `as_bytes` above (one home for both paths).
# Lifetime bound (2026-09-12): inside the namespace, `timeout` (pid 1 in there) owns the test
# binary and ends it after RIGGER_TEST_MAX_SECS (default one hour - no single test binary of
# this crate runs that long even under a load of 200). A mutant that turns a loop infinite,
# or a binary whose launcher is already gone, can burn cores for at most that long instead of
# for days (one did: eight days at 17 cores, 2026-09-03 .. 09-11). Exit status 137 = capped.
exec nice -n 10 setpriv --pdeathsig=KILL unshare --user --map-current-user --pid --fork --mount-proc --kill-child -- timeout -s KILL "${RIGGER_TEST_MAX_SECS:-3600}" prlimit --as="$as_bytes" -- "$@"
