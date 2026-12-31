# The base a gate's diff starts from, sourced by the gate scripts that check a diff.
#
# gate_base <gate> [base] sets $base, for a three-dot diff to HEAD:
#   no base - a unit's own changes: from the run branch, run in the unit worktree, so it reports
#     only THIS branch's changes, never the whole tree. The run branch is the one
#     $RIGGER_RUN_BRANCH names, which the conductor exports when the run names one, alone and with
#     no fallback; with it unset or empty, `rigger-run`, with an origin/main / HEAD fallback.
#   base - everything since `base`: the check-in stage passes "$RIGGER_RUN_BASE" (the run branch's
#     tip when the run started, which the conductor exports), so the gate reads the whole spec
#     diff, operator commits that landed on the run branch directly included, never only the
#     check-in branch's own commits. An empty base refuses: the run recorded no base tip, so there
#     is no spec diff to check.
# A base that names no commit, or one sharing no history with HEAD, refuses too, rather than
# reading a failed diff as a clean one. A refusal names <gate> and exits 1.
gate_base() {
    if [ $# -ge 2 ]; then
        base=$2
        test -n "$base" || {
            echo "$1 gate: no run base - the run recorded no base tip, so there is no spec diff to check; refusing"
            exit 1
        }
    elif [ -n "${RIGGER_RUN_BRANCH:-}" ]; then
        base=$RIGGER_RUN_BRANCH
    else
        base=$(git rev-parse --verify -q rigger-run || git rev-parse --verify -q origin/main || git rev-parse --verify -q HEAD)
    fi
    git rev-parse -q --verify "$base^{commit}" > /dev/null || {
        echo "$1 gate: base '$base' names no commit in this repository, so there is no diff to check; refusing"
        exit 1
    }
    git merge-base "$base" HEAD > /dev/null || {
        echo "$1 gate: base '$base' shares no history with HEAD, so there is no diff to check; refusing"
        exit 1
    }
}
