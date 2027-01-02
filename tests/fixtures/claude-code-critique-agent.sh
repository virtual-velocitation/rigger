#!/bin/sh
# A fixture "agent" for `rigger critique`, the seats of a spec's meeting (specs 229 and 232): stands
# in for the real `claude` binary, put first on PATH as a symlink named `claude` by
# `tests/common/repo.rs::write_critique_stub`. Everything it records or replays lives beside that
# symlink, in the directory of `$0`.
#
# It is a session that stays open, as the real one does under stream-json input: each line of its
# input is a message that begins a turn, which it answers, and it ends when its input closes. While
# a `critique-ends-after-a-turn` file stands beside it, it ends by itself after each turn instead;
# where that file is not empty it ends as it answers, and its answer reaches its output a moment
# later, from a writer it left behind: the lines of a session seen gone before they are read.
# Its seat is the one its spawn names (`RIGGER_SPAWN`, `<run>/seat:<seat>#<attempt>`). A turn
# replays the transcript the writer left for that seat's turn, counted from 0 over every session
# of the seat: `says/<seat>/<n>.jsonl`, else `says/<seat>/last.jsonl`, and `says/any/` in the place
# of `says/<seat>/` for a seat with no directory of its own. Each turn it answers goes on record as
# one line of `turns/<seat>`, and each message it is given as `given/<seat>/<n>`.
#
# What stands in `leaves/<seat>/<n>/` is copied into its working directory as that turn is taken, before
# any hold on it. Every line of a transcript names the session the launch runs as, as the host's do.
#
# What stands in `records/<seat>/<n>` is shell that turn runs before it answers, under whatever held it: as
# the spawn `RIGGER_TEST_TURN` names, whose session this is where a piece's meeting started it, and with
# what `launch-args.sh` defines.
#
# While the first line of a `dies-<seat>` file is the number of the turn a session of that seat has read
# the message of, that session takes the line out and dies there, in failure and with nothing printed:
# the turn is not answered, so the seat's next session is given the same one. A `refused-<seat>` file is read
# so too, and the session then prints what the real one does of a start the API refuses, an assistant line of
# the class `rate_limit` and an `is_error` result, and exits in failure: at once, or, while a
# `hold-refused-<seat>` file stands, held there as a turn is below.
#
# The first session of all to read a message - one claims it, whichever seat's - records its argv
# (one NUL-terminated field per argument), the system prompt its `--system-prompt-file` names
# (found through `launch-args.sh`, sourced from beside this fixture's own path, and read now, since
# the host removes that file once the session ends), the KURRENTDB_CONN it was started with
# (`unset` when none) and the host's first stream-json user message; when a `critique-writes`
# directory stands beside it, it then copies that tree into its own working directory, so a test
# stages a file that lands in the checkout as the first turn runs. Every session goes on record
# under `critique-launches` there (`launch-args.sh`'s `record_launch`), and appends one line to
# `critique-spawns` once it has read its first message.
#
# While a `critique-hold` file stands beside it, or a `hold-<seat>` file for its own seat, which names one
# turn where it is not empty, a session
# that has read a message writes its pid to `critique-held`, or `held-<seat>`, and waits (bounded, for a test
# that panicked) until the hold is removed, so a test acts while that turn is under way. A
# checked-in executable fixture (never written at test time), for the same reason as every sibling
# fixture here: no concurrent test's fork+exec can inherit a write fd to it.
here=$(dirname "$0")
self=$(readlink "$0") || self=$0
. "$(dirname "$self")/launch-args.sh"
answer_version "$@"
answer_models "$@"
sid=$(launched_session "" "$@")
record_launch "$here/critique-launches" "$@"
seat=${RIGGER_SPAWN#*/seat:}
seat=${seat%%#*}
says="$here/says/$seat"
[ -d "$says" ] || says="$here/says/any"
mkdir -p "$here/turns" "$here/given/$seat"

# Waits while the hold `$1` stands, having left the mark `$2`.
held_by() {
    [ -e "$1" ] || return 0
    echo "$$" > "$2"
    waited=0
    while [ -e "$1" ] && [ "$waited" -lt 600 ]; do
        sleep 0.1
        waited=$((waited + 1))
    done
}

# Whether the file `$1` names this turn on its first line, which is then taken out.
is_due() {
    [ -s "$1" ] && [ "$(head -n 1 "$1")" = "$turn" ] || return 1
    tail -n +2 "$1" > "$1.left"
    mv "$1.left" "$1"
}

# The transcript `$1`, as the session this launch runs as prints it.
replayed() {
    sed "s/\"session_id\":\"[^\"]*\"/\"session_id\":\"$sid\"/" "$1"
}

first=1
while IFS= read -r line; do
    if [ -n "$first" ]; then
        first=
        if mkdir "$here/critique-first" 2>/dev/null; then
            for arg in "$@"; do
                printf '%s\0' "$arg"
            done > "$here/critique-argv"
            sp=$(system_prompt_file "$@")
            if [ -n "$sp" ]; then
                cat "$sp" > "$here/critique-system-prompt"
            fi
            printf '%s' "${KURRENTDB_CONN-unset}" > "$here/critique-conn"
            printf '%s\n' "$line" > "$here/critique-task.jsonl"
            if [ -d "$here/critique-writes" ]; then
                cp -R "$here/critique-writes/." .
            fi
        fi
        echo spawned >> "$here/critique-spawns"
    fi
    turn=0
    [ ! -e "$here/turns/$seat" ] || turn=$(($(wc -l < "$here/turns/$seat")))
    printf '%s\n' "$line" > "$here/given/$seat/$turn"
    transcript="$says/$turn.jsonl"
    [ -e "$transcript" ] || transcript="$says/last.jsonl"
    [ ! -d "$here/leaves/$seat/$turn" ] || cp -R "$here/leaves/$seat/$turn/." .
    held_by "$here/critique-hold" "$here/critique-held"
    hold="$here/hold-$seat"
    if [ ! -s "$hold" ] || [ "$(cat "$hold")" = "$turn" ]; then
        held_by "$hold" "$here/held-$seat"
    fi
    if is_due "$here/dies-$seat"; then
        exit 1
    fi
    if is_due "$here/refused-$seat"; then
        replayed "$transcript" | head -n 1
        echo '{"type":"assistant","message":{"content":[]},"error":"rate_limit"}'
        echo '{"type":"result","subtype":"success","is_error":true,"num_turns":1,"result":"Refused"}'
        held_by "$here/hold-refused-$seat" "$here/held-refused-$seat"
        exit 1
    fi
    records="$here/records/$seat/$turn"
    if [ -e "$records" ]; then
        (RIGGER_SPAWN=$RIGGER_TEST_TURN; . "$records") < /dev/null >&2
    fi
    echo "$turn" >> "$here/turns/$seat"
    if [ -s "$here/critique-ends-after-a-turn" ]; then
        (sleep 0.3; replayed "$transcript") &
        exit 0
    fi
    replayed "$transcript"
    [ ! -e "$here/critique-ends-after-a-turn" ] || exit 0
done
