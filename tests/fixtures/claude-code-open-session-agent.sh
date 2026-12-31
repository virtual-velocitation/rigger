#!/bin/sh
# A fixture "agent" for a session its host keeps open (spec 232): stands in for the real `claude`
# binary under stream-json input, where each line of input begins a turn and the session ends
# when its input closes. Each line it reads it appends to `given` in the directory
# `RIGGER_TEST_OPEN_SESSION` names, then answers with a `system/init` and a `result` whose words
# are `answer <n>`, n counted from 0, so a test reads which turn a result is. A line that holds
# `stay silent` is never answered: the session then sleeps as one hung in mid turn does. On a line
# that holds `end unheard` the session ends at once, with no line in answer to it, and on one that holds
# `die unheard` it does so in failure. On a line that
# holds `answer as you end` it ends at once too, and its answer reaches its output a moment later,
# from a writer it left behind: the lines of a session seen gone before they are read. After
# the turn `RIGGER_TEST_OPEN_SESSION_ENDS` counts, when it is set, the session ends by itself with
# its input still open. When its input closes it leaves `input-closed` in that directory and
# ends. A checked-in executable fixture, for the same reason as every sibling fixture here: no
# concurrent test's fork+exec can inherit a write fd to it.
dir=$RIGGER_TEST_OPEN_SESSION
turn=0

# Prints the answer to the turn `$1`.
answer() {
    printf '{"type":"system","subtype":"init","session_id":"open-session","model":"claude-stub","mcp_servers":[]}\n'
    printf '{"type":"result","subtype":"success","is_error":false,"result":"answer %s","session_id":"open-session"}\n' "$1"
}

while IFS= read -r line; do
    printf '%s\n' "$line" >> "$dir/given"
    case "$line" in
        *'stay silent'*) exec sleep 600 ;;
        *'end unheard'*) exit 0 ;;
        *'die unheard'*) exit 1 ;;
        *'answer as you end'*)
            (sleep 0.3; answer "$turn") &
            exit 0 ;;
    esac
    answer "$turn"
    turn=$((turn + 1))
    [ "$turn" != "${RIGGER_TEST_OPEN_SESSION_ENDS-}" ] || exit 0
done
: > "$dir/input-closed"
