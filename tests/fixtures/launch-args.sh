# Sourced, never run, by the stand-in `claude` fixtures beside it: reads what a launch's arguments
# name, as the real binary reads them, and puts a launch on record for a test to read back. A
# fixture passes it its own launch's arguments, `"$@"`, and
# sources this file from the directory it is checked in under, which a test that links the fixture
# elsewhere reaches through the link:
# `self=$(readlink "$0") || self=$0; . "$(dirname "$self")/launch-args.sh"`.

# The session host's answer to the version read: when `$1` is `--version`, the line the installed
# binary prints, `2.1.139 (Claude Code)`, or the line `RIGGER_TEST_HOST_VERSION` holds when it is
# set (set empty, an empty line), then the fixture exits before it reads its input or puts
# anything on record. Every fixture a `rigger run` or `rigger validate` finds as `claude` on PATH
# calls it right after sourcing this file: `answer_version "$@"`.
answer_version() {
    if [ "${1-}" = --version ]; then
        printf '%s\n' "${RIGGER_TEST_HOST_VERSION-2.1.139 (Claude Code)}"
        exit 0
    fi
}

# The session host's answer to the models read: an `initialize` control request, its one line of
# input, under the arguments the hold probe's canary shares. When the directory the fixture is
# started from holds a `host-models` file, the arguments go on record beside it (`models-argv`,
# one NUL-terminated field each) with the line as it was sent, its newline only when the request
# ended it (`models-first`), and the file is the answer; with no such file the read gets no answer
# and nothing goes on record. The fixture then exits once its input closes, as the host does, so a
# read that leaves it open is seen to wait. When that directory holds a `models-hang` file, the
# shell in it runs first, once the input has closed, in the fixture's own shell, for a host that
# goes on running: text naming the directory as `$here` needs a fixture that sets it, as
# `claude-code-arms-agent.sh` does. Any other launch goes on as it would have: no session of a
# unit carries `--no-session-persistence`, so its input is not touched, and the canary's one line,
# read to tell the two apart, is its input again, which then ends, where the host's stays open
# until the canary's `result`. Every fixture a `rigger run` finds as `claude` on PATH calls it
# right after `answer_version`, before it counts, records or replays anything:
# `answer_models "$@"`.
answer_models() {
    case " $* " in
        *" --no-session-persistence "*) ;;
        *) return 0 ;;
    esac
    am_ended=1
    IFS= read -r am_line || am_ended=
    case "$am_line" in
        *'"subtype":"initialize"'*) ;;
        *)
            exec <<LINE
$am_line
LINE
            return 0
            ;;
    esac
    am_dir=$(dirname "$0")
    if [ -e "$am_dir/host-models" ]; then
        printf '%s\0' "$@" > "$am_dir/models-argv"
        printf '%s' "$am_line" > "$am_dir/models-first"
        [ -z "$am_ended" ] || printf '\n' >> "$am_dir/models-first"
        cat "$am_dir/host-models"
    fi
    cat > /dev/null
    [ ! -e "$am_dir/models-hang" ] || . "$am_dir/models-hang"
    exit 0
}

# The value after the last `$1` among the rest of the arguments; nothing when none names it.
launch_arg() {
    la_flag=$1
    shift
    la_value=""
    la_next=0
    for la_arg in "$@"; do
        if [ "$la_next" = "1" ]; then
            la_value="$la_arg"
            la_next=0
        fi
        if [ "$la_arg" = "$la_flag" ]; then
            la_next=1
        fi
    done
    printf '%s' "$la_value"
}

# The path the arguments name after `--system-prompt-file`; nothing when none does.
system_prompt_file() {
    launch_arg --system-prompt-file "$@"
}

# The session the launch runs as: the `--session-id` the host minted (a fresh launch and the fork
# of a relaunch), else the session `--resume` continues, else `$1`, for a fixture run with neither.
launched_session() {
    ls_fallback=$1
    shift
    ls_session=$(launch_arg --session-id "$@")
    [ -n "$ls_session" ] || ls_session=$(launch_arg --resume "$@")
    printf '%s' "${ls_session:-$ls_fallback}"
}

# Puts the launch on record under the directory `$1`, in a directory of its own named for the
# stand-in's process: the rest of the arguments, the launch's own, one NUL-terminated field each
# (`argv`), its working directory with every link resolved (`cwd`) and the spawn it runs as
# (`spawn`, from `RIGGER_SPAWN`). A launch is read back as a whole, so concurrent launches never
# share a file.
record_launch() {
    rl_dir="$1/$$"
    shift
    mkdir -p "$rl_dir"
    printf '%s\0' "$@" > "$rl_dir/argv"
    pwd -P > "$rl_dir/cwd"
    printf '%s' "$RIGGER_SPAWN" > "$rl_dir/spawn"
}

# Copies its input to its output with the `session_id` of each `system/init` line read as `$1`, so
# a replayed transcript shows the session the launch runs as. Every other line, and every line
# when `$1` is empty, passes unchanged.
as_launched() {
    if [ -n "$1" ]; then
        sed "/\"subtype\":\"init\"/s/\"session_id\":\"[^\"]*\"/\"session_id\":\"$1\"/"
    else
        cat
    fi
}

# What the session this launch runs as has been told: what the session it resumes (`--resume`)
# was told, then its first message `$2`, kept under the directory `$1` as `told.<session>` for a
# later launch resuming it, as a resumed session still holds what its earlier turns read. The rest
# of the arguments are the launch's own.
session_told() {
    st_dir=$1
    st_first=$2
    shift 2
    st_session=$(launched_session "" "$@")
    st_resumed=$(launch_arg --resume "$@")
    st_told=""
    if [ -n "$st_resumed" ] && [ -e "$st_dir/told.$st_resumed" ]; then
        st_told=$(cat "$st_dir/told.$st_resumed")
    fi
    st_told="$st_told$st_first"
    if [ -n "$st_session" ]; then
        printf '%s' "$st_told" > "$st_dir/told.$st_session"
    fi
    printf '%s' "$st_told"
}

# The answers an account gives about the files its work changed, one for each file of the tree this
# launch works in, in the same words each time, as `answers_for` beside `Accounting` gives them: a
# hand-back that leaves a changed file unanswered is not taken.
answers_for_its_files() {
    git ls-files --cached --others --exclude-standard --deduplicate |
        sed 's/.*/{"path":"&","account":"It holds a part of the work."}/' | paste -s -d , -
}

# Records the account of the piece `$1`, in the same words each time, with an answer for each file
# (`answers_for_its_files`), as this launch's spawn,
# `RIGGER_SPAWN`, through the rigger under test, whose binary `RIGGER_TEST_BIN` names
# (`tests/common/mod.rs::rigger_courier`): a piece handed back without one is not taken. A
# stand-in whose task does not say again what the session it goes on with was asked calls it itself.
record_account() {
    own_account=1
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-'"$1"'","summary":"The system behaves as before.","account":{"of":"piece","unit":"'"$1"'","not_done":"","files":['"$(answers_for_its_files)"']}}' > /dev/null
}

# Records the closing account of the run `$1`, in the same words each time, as `record_account` does a
# piece's.
record_closing_account() {
    own_account=1
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"closing-account-'"$1"'","summary":"The system behaves as before.","account":{"of":"run","run":"'"$1"'","planned":"What was asked.","delivered":"All of it.","changed":"Nothing.","files":['"$(answers_for_its_files)"']}}' > /dev/null
}

# In a lane other than the first of those racing for one unit, waits until the first has told its
# account (`first_lane_told`), or half a minute, so the account told last is never the first lane's.
# The mark stands in the directory `$1`.
await_first_lane() {
    tries=0
    until [ "${RIGGER_SPAWN##*#}" = 0 ] || [ -e "$1/lane-0-told" ] || [ "$tries" = 300 ]; do
        tries=$((tries + 1))
        sleep 0.1
    done
}

# Leaves the mark `await_first_lane` waits for in the directory `$1`, where this is the first lane.
first_lane_told() {
    [ "${RIGGER_SPAWN##*#}" != 0 ] || : > "$1/lane-0-told"
}

# The id the task `$1` names under the key `$3` in the account it asks for of a `$2`, if it asks for one.
account_asked() {
    printf '%s\n' "$1" |
        sed -n 's/.*account\\*":{\\*"of\\*":\\*"'"$2"'\\*",\\*"'"$3"'\\*":\\*"\([^"\\]*\).*/\1/p' | head -n 1
}

# Records the account the task `$1`, plain or as the JSON of a first user message, asks a piece's
# writer (`AUTHOR_ACCOUNT`) or a check-in (`CLOSING_ACCOUNT`) for. A task asking for none records
# nothing, and neither does a stand-in whose `own_account` is set, which recorded its own or hands back
# none, nor one under a conductor the test runs itself, which names no rigger and records it there
# (`Accounting`).
account_for() {
    [ -z "${own_account-}" ] && [ -n "${RIGGER_TEST_BIN-}" ] || return 0
    af_unit=$(account_asked "$1" piece unit)
    [ -z "$af_unit" ] || record_account "$af_unit"
    af_run=$(account_asked "$1" run run)
    [ -z "$af_run" ] || record_closing_account "$af_run"
}

# Hands over what the task `$1` asks an author to: records its account (`account_for`), then
# prints the handover line, after a blank line, when the task asks for it: the author
# handover contract the conductor appends to an author's task (`AUTHOR_HANDOVER`) asks the
# session's final message to end with `RIGGER-HANDOVER`, and a session ending without it is
# rerun as stopped mid-work. A stand-in prints it last, so its output hands over as a real
# session that finished its work does; a task with no contract (a reviewer's, a planner's)
# gets nothing.
hand_over() {
    account_for "$1"
    case "$1" in
        *"alone on the last line: RIGGER-HANDOVER"*) printf '\nRIGGER-HANDOVER\n' ;;
    esac
}

# What `hand_over` prints for the task `$1`, JSON-escaped, for a stand-in splicing it onto the end
# of a `result` string.
hand_over_json() {
    hand_over "$1" | sed -n 's/^\(..*\)$/\\n\\n\1/p'
}
