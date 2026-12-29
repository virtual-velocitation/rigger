#!/bin/sh
# A fixture standing in for the real `podman` or `docker` CLI, for the container runtime snippet's
# tests in `tests/principle_gates_wiring.rs`: appends its argv, one line per call, to
# $RECORDING_PODMAN_LOG and `<the name it was run by> <the socket it was sent to>`, one line per
# call, to $RECORDING_PODMAN_LOG.sent, and answers `ps` with one line per `id:age-in-seconds` entry
# of $RECORDING_PODMAN_CONTAINERS, shaped as podman prints `{{.ID}} {{.CreatedAt}}`, so a test sees
# exactly which containers the snippet listed and removed without any container runtime.
#
# As the real CLIs do, it reads the socket from CONTAINER_HOST as podman and DOCKER_HOST as docker,
# and with none podman answers from its local storage, whatever became of the service.
#
# $RECORDING_PODMAN_FAULT is `<verb> <fault>`, what a call of that verb sent to a socket meets:
#   hang      it never answers, and ends when it is asked to
#   ignore    it never answers and ignores being asked to end, as does a child it started, which
#             holds its output open past its own end
#   slow      it answers after a second
#   say TEXT  it prints TEXT on stderr and exits 125
name="${0##*/}"
sent_to="${CONTAINER_HOST:-}"
test "$name" = podman || sent_to="${DOCKER_HOST:-}"
echo "$*" >> "$RECORDING_PODMAN_LOG"
echo "$name $sent_to" >> "$RECORDING_PODMAN_LOG.sent"
fault="${RECORDING_PODMAN_FAULT:-}"
if test -n "$sent_to" && test "${fault%% *}" = "$1"; then
    case "${fault#* }" in
        hang) exec sleep 90 ;;
        ignore)
            trap '' TERM
            sleep 90
            exit 0
            ;;
        slow) sleep 1 ;;
        "say "*)
            echo "${fault#* say }" >&2
            exit 125
            ;;
    esac
fi
test "$1" = ps || exit 0
now="$(date +%s)"
for entry in $RECORDING_PODMAN_CONTAINERS; do
    echo "${entry%%:*} $(date -d "@$((now - ${entry#*:}))" '+%Y-%m-%d %H:%M:%S.%N %z %Z')"
done
