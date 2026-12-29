# shellcheck shell=sh
# Sourced, never run, by a gate that runs tests: points testcontainers at the operator's
# rootless podman, so a container-backed test RUNS under the gate instead of skipping, removes
# the test containers an earlier run left behind, and ends the gate before its tests start when
# the machine's container runtime does not answer.
#
# WHY. The KurrentDB event-store adapter's contract test
# (crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs), like the root package's
# KurrentDB-backed tests, starts a real server through testcontainers and prints "skipping"
# and passes when it reaches no container runtime - right on a machine that has none.
# testcontainers looks for docker only (DOCKER_HOST, then docker's own socket paths), so on a
# workstation whose runtime is rootless podman it reaches nothing and skips: a gate passes the
# adapter untested, and the check-in mutation gate reports every mutant of it missed, a red no
# implementer can close because the one test that could catch them never runs.
#
# WHAT. Only when DOCKER_HOST is unset and the user's podman socket exists: DOCKER_HOST points
# at that socket. The socket is looked for under XDG_RUNTIME_DIR when that is an absolute path,
# else under /run/user/<uid>: the XDG base directory specification makes a relative value
# invalid, so an empty or relative one counts as unset, as it does in rigger itself. testcontainers
# for Rust starts no reaper container, so nothing else needs setting: a test removes its container
# when it drops it. A DOCKER_HOST already set (a docker host the caller configured) leaves
# everything as it is, and nothing is asked of it.
#
# A RUNTIME THAT DOES NOT ANSWER. A runtime that hangs would hold the gate without end, and one
# that is installed and cannot be reached would let every container-backed test skip and count as
# green. Either ends the gate before its tests start, with one line that names the runtime and
# reads as an infrastructure cause by the shipped failure taxonomy
# (crates/rigger-domain/src/failure.rs), so the gate is rerun and then holds the run, charging no
# piece. Each call the snippet makes goes to the socket the tests will use, since podman alone
# answers from its local storage whatever became of its service, and is given
# RIGGER_TEST_CONTAINER_RUNTIME_LIMIT_S seconds (20 by default); the first one that runs past it,
# that cannot connect, or that brings back no whole reply (a service that dies or drops the call
# after it let the CLI connect) ends the gate, so a hung listing or a hung removal costs one limit.
# An error the runtime sent back is an answer, and the gate goes on past it, as it does past a call
# that failed on this side of the socket (no `timeout` on PATH). With no podman socket, the
# tests reach the first of docker's sockets that testcontainers finds, so that one is asked, and
# nothing is removed there; a podman or docker CLI on PATH with no such socket is a runtime no test
# can reach; and with no CLI on PATH and no podman socket no runtime is installed, so nothing is
# said and the container-backed tests skip.
#
# LEFTOVERS. A test removes its container when it drops it, but only inside its async runtime: a
# test binary that aborts, or a panic that drops the container outside the runtime, leaves the
# container in place, a running server holding its memory until someone removes it (two leaked
# KurrentDB servers measured 2026-09-29). So, once it has found podman's socket, the snippet removes
# every container carrying the label `rigger.test` - the label rigger's test fixtures put on each
# container they start - that is older than RIGGER_TEST_CONTAINER_MAX_AGE_S seconds (600 by
# default, far past any test's own use of one), running or not, through the podman CLI, or the
# docker CLI when podman's is absent; with neither, one line says so and the gate goes on. The
# listing asks the runtime for that label alone, so a container without it is never listed and
# never removed. The age is now less the CreatedAt both CLIs print (`YYYY-MM-DD HH:MM:SS[.frac]
# +zzzz ZONE`), read with `date -d`; a container whose time does not read, or a max age that is
# not a number, is left in place, and a removal the runtime answers with a failure (its test
# removed it first) is not the gate's failure.
container_max_age="${RIGGER_TEST_CONTAINER_MAX_AGE_S:-600}"
container_limit="${RIGGER_TEST_CONTAINER_RUNTIME_LIMIT_S:-20}"

# The one line for a runtime that did not answer, $1 saying how. Fails.
container_unanswered() {
    echo "container-env: $container_cli did not answer (resource temporarily unavailable): $1, so no test was started"
    return 1
}

# Asks the runtime `$container_cli "$@"` through $container_host, its whole output in the file
# $container_answer: a pipe would be held open by a child the CLI leaves behind. `timeout` ends the
# CLI alone (--foreground), again and for good two seconds later when it ignores the first.
# Answers 0 when the call succeeds, 1, its line printed, when the runtime does not answer, and 2
# when the call fails any other way. An error the service sent back is an answer whatever it says:
# docker's CLI marks one as the daemon's response, and podman's prints one unmarked, so of podman's
# output only its CLI's own texts are read as no answer. Those are that it cannot connect to Podman,
# unless it names the reply a docker service gave it; for a request with no reply, the request,
# always to `http://d/`; and for a reply cut off part way, that it could not process it.
container_ask() {
    DOCKER_HOST="$container_host" CONTAINER_HOST="$container_host" \
        timeout --foreground -k 2 "$container_limit" \
        "$container_cli" "$@" >"$container_answer" 2>&1 </dev/null
    case $? in
        0) return 0 ;;
        124 | 137)
            container_unanswered "\`$container_cli $1\` took more than $container_limit s"
            return
            ;;
    esac
    case "$container_cli:$(cat "$container_answer")" in
        *"ping response was"* | *"Error response from daemon"*) return 2 ;;
        docker:*"connect to"* | *"connect to Podman"* | *"error during connect"*)
            container_unanswered "\`$container_cli $1\` could not connect to $container_host"
            return
            ;;
        *'"http://d/'* | *"unable to process API response"* | docker:*"unexpected EOF"*)
            container_unanswered "\`$container_cli $1\` got no whole reply through $container_host"
            return
            ;;
    esac
    return 2
}

# Asks for the leftover test containers and, on podman's socket, removes them. Fails when the
# runtime does not answer.
container_leftovers() {
    container_ask ps -a --filter label=rigger.test --format '{{.ID}} {{.CreatedAt}}'
    case $? in
        1) return 1 ;;
        2)
            cat "$container_answer"
            return 0
            ;;
    esac
    test -n "${DOCKER_HOST:-}" || return 0 # docker's own socket: asked, never swept
    container_now="$(date +%s)"
    container_listing="$(cat "$container_answer")"
    while read -r container_id container_day container_time container_zone _; do
        container_created="$(date -d "$container_day $container_time $container_zone" +%s 2>/dev/null)" ||
            continue
        container_age=$((container_now - container_created))
        test "$container_age" -gt "$container_max_age" 2>/dev/null || continue
        container_ask rm -f "$container_id"
        case $? in
            0) echo "container-env: removed leftover test container $container_id (${container_age} s old)" ;;
            1) return 1 ;;
        esac
    done <<EOF
$container_listing
EOF
}

# Finds the socket the tests will use and asks the runtime behind it. Fails when the runtime does
# not answer, or is installed with no such socket.
container_check() {
    case "${XDG_RUNTIME_DIR:-}" in
        /*) podman_runtime_dir=$XDG_RUNTIME_DIR ;;
        *) podman_runtime_dir="/run/user/$(id -u 2>/dev/null)" ;;
    esac
    podman_socket="$podman_runtime_dir/podman/podman.sock"
    container_cli=podman
    command -v podman >/dev/null 2>&1 || container_cli=docker
    container_host=""
    if test -S "$podman_socket"; then
        DOCKER_HOST="unix://$podman_socket"
        export DOCKER_HOST
        container_host=$DOCKER_HOST
        if ! command -v "$container_cli" >/dev/null 2>&1; then
            echo "container-env: no podman or docker CLI on PATH, so no leftover test container is removed"
            return 0
        fi
    else
        command -v "$container_cli" >/dev/null 2>&1 || return 0
        # testcontainers' own search, in its order: the first that exists is the one it uses.
        for docker_socket in /var/run/docker.sock "${XDG_RUNTIME_DIR:-}/.docker/run/docker.sock" \
            "${HOME:-}/.docker/run/docker.sock" "${HOME:-}/.docker/desktop/docker.sock"; do
            test -e "$docker_socket" || continue
            container_host="unix://$docker_socket"
            ! command -v docker >/dev/null 2>&1 || container_cli=docker
            break
        done
        if test -z "$container_host"; then
            container_unanswered "it is installed and there is no socket at $podman_socket, nor where testcontainers looks for docker's"
            return
        fi
    fi
    container_answer="$(mktemp)" || return 1
    container_leftovers
    container_status=$?
    rm -f "$container_answer"
    return "$container_status"
}

test -n "${DOCKER_HOST:-}" || container_check
