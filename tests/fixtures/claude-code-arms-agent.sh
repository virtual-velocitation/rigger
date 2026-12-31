#!/bin/sh
# A fixture "agent" for the end-to-end `rigger run` tests: stands in for the real `claude`
# binary, put first on PATH as a symlink named `claude` by `tests/cli.rs::install_fake_claude`,
# and speaks the stream-json contract of the headless host. Beside the symlink, in the directory
# of `$0`, the test left `claude-arms`: a shell `case` over `$sp`, the system prompt its
# `--system-prompt-file` names. The arm runs in the stand-in's own shell, never a subshell, with
# the launch's arguments, its first user message in `$first` and the directory in `$here`, so it
# may record any of them there; what it prints is the session's answer, held in `reply.<pid>`
# beside the stand-in until the arm ends, and what it prints to fd 3 reaches the host as raw
# stream lines ahead of the rest. When the arm ends, or exits 0, the stand-in reports the spawn's
# `rigger` server connected, then a `result` carrying that answer as a JSON string, ended by the
# handover line when the session was told the author handover contract, by this launch's first
# message or the one of a launch it resumes (`launch-args.sh`'s `session_told` and `hand_over`).
# An arm that exits non-zero ends the session with its status and no `result`. An arm that
# `exec`s ends the session as what it execs, the very process the host spawned and reaps, with no
# `result`, and leaves its `reply.<pid>` beside the stand-in. Sharing the stand-in's shell, an arm
# leaves alone what `frame` below reads: it assigns none of `first`, `told`, `verb` and `reply`,
# defines no `frame`, sets `own_account` only where it records the account of its piece itself or
# hands back none, sets no `EXIT` trap of its own and never closes fd 3, else the session's
# answer is lost or misframed with no assertion naming why. A
# launch whose first argument is `auth` (the `claude auth status --json` read) prints the arm's
# answer as it stands, with no stream framing. A launch naming no `--system-prompt-file` (the
# hold probe's canary) reaches the arm for the empty prompt, `""`; the stand-in finds that file
# through `launch-args.sh`, sourced from beside this fixture's own path, which answers the version
# and models reads itself, so neither reaches an arm. A checked-in
# executable fixture (never written at test time), for the same reason as every sibling fixture
# here: no concurrent test's fork+exec can inherit a write fd to it.
here=$(dirname "$0")
self=$(readlink "$0") || self=$0
. "$(dirname "$self")/launch-args.sh"
answer_version "$@"
answer_models "$@"
sid=$(launched_session arms "$@")
sp_file=$(system_prompt_file "$@")
sp=""
if [ -n "$sp_file" ]; then
    sp=$(cat "$sp_file")
fi
IFS= read -r first
told=$(session_told "$here" "$first" "$@")
verb=$1
reply="$here/reply.$$"
exec 3>&1
frame() {
    status=$?
    answer=$(cat "$reply")
    rm -f "$reply"
    [ "$status" = 0 ] || exit "$status"
    if [ "$verb" = auth ]; then
        printf '%s\n' "$answer" >&3
        exit 0
    fi
    answer="$answer$(hand_over "$told")"
    tab=$(printf '\t')
    json=$(printf '%s' "$answer" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e "s/$tab/\\\\t/g" |
        awk 'NR > 1 { printf "%s", "\\n" } { printf "%s", $0 }')
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"'"$sid"'","mcp_servers":[{"name":"rigger","status":"connected"}]}' >&3
    printf '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"session_id":"arms","result":"%s"}\n' "$json" >&3
}
trap frame EXIT
. "$here/claude-arms" > "$reply"
