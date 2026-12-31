#!/bin/sh
# The red-before-green gate (TDD, workspace split step 0): on a unit branch, the first commit
# that touches source must be preceded by, or itself be, a commit that adds or changes a test.
# Source is any `.rs` file with a `src/` path component (`src/...`, `crates/<name>/src/...`,
# `tools/<name>/src/...`), so the rule holds wherever a workspace keeps its members; any other file
# there (an instruction, a page) owes no test. A test is
# a file under a `tests` directory or named `tests.rs`, or a hunk in a Rust source file that
# adds a `#[test]` item or reaches the file's test module. That module runs from the first
# column-0 `#[cfg(test)]` whose next non-attribute, non-comment, non-blank line opens a `mod`
# body (`mod`, `pub mod` or `pub(crate) mod` with its `{`) to the end of the file; a
# `#[cfg(test)]` on a `use`, `const`, `fn`, `impl`, `static` or a bodiless `mod name;` opens
# none, and a file without one has no test hunk by position.
#
# Usage: sh .rigger/gates/red-before-green.sh [run-branch]   (default: the branch
# $RIGGER_RUN_BRANCH names, which the conductor exports when the run names one, alone and with no
# fallback; with it unset or empty, rigger-run, then origin/main). The unit's commits are those
# since its merge base with the run branch, oldest first, first-parent, merges skipped. A
# $RIGGER_RUN_BRANCH that names no commit, or one sharing no history with HEAD, exits 1.

# The merge base of HEAD and the commit $1 names, or a failure. $1 reaches git only past
# --end-of-options, so it is never read as an option, and only a bare hex object id counts as an
# answer: git versions differ on what `-h` prints and exits.
merge_base_with() {
    sha=$(git rev-parse --verify --quiet --end-of-options "$1^{commit}" 2>/dev/null) || return 1
    case $sha in '' | *[!0123456789abcdef]*) return 1 ;; esac
    found=$(git merge-base HEAD "$sha" 2>/dev/null) || return 1
    case $found in '' | *[!0123456789abcdef]*) return 1 ;; esac
    echo "$found"
}

if [ -z "${1:-}" ] && [ -n "${RIGGER_RUN_BRANCH:-}" ]; then
    if ! base=$(merge_base_with "$RIGGER_RUN_BRANCH"); then
        echo "error[red-before-green]: RIGGER_RUN_BRANCH='$RIGGER_RUN_BRANCH' shares no merge base with HEAD (it names no commit, or one sharing no history with HEAD), so there is no unit to check; refusing"
        exit 1
    fi
else
    run_branch=${1:-rigger-run}
    base=$(merge_base_with "$run_branch" || merge_base_with origin/main) || base=
    if [ -z "$base" ]; then
        echo "red-before-green: no merge base with $run_branch or origin/main; nothing to check"
        exit 0
    fi
fi

is_test_path() {
    case "$1" in
        tests/* | */tests/* | */tests.rs) return 0 ;;
    esac
    return 1
}

is_source_path() {
    case "$1" in
        src/*.rs | */src/*.rs) return 0 ;;
    esac
    return 1
}

# Whether commit $1 changes a test inside the Rust source file $2: an added `#[test]`, or a
# hunk whose last line in the committed file is at or below the line its test module (see the
# header) starts on.
has_test_hunk() {
    tests_from=$(git show "$1:$2" 2>/dev/null | awk '
        /^#\[cfg\(test\)\]/ { at = NR; next }
        !at || /^[ \t]*(#\[|\/\/|$)/ { next }
        /^(pub(\([a-z]+\))? )?mod [^;]*[{]/ { print at; exit }
        { at = 0 }')
    git show -U0 --format= "$1" -- "$2" | awk -v from="${tests_from:-0}" '
        /^\+[^+]/ && /#\[test/ { found = 1 }
        /^@@/ {
            n = split($3, plus, ",")
            start = substr(plus[1], 2) + 0
            last = (n > 1 && plus[2] > 1) ? start + plus[2] - 1 : start
            if (from > 0 && last >= from) found = 1
        }
        END { exit found ? 0 : 1 }'
}

seen_test=0
for commit in $(git rev-list --reverse --first-parent --no-merges "$base"..HEAD); do
    touches_source=0
    for file in $(git diff-tree --no-commit-id --name-only -r "$commit"); do
        if is_test_path "$file"; then
            seen_test=1
        elif is_source_path "$file"; then
            touches_source=1
            has_test_hunk "$commit" "$file" && seen_test=1
        fi
    done
    if [ "$touches_source" = 1 ]; then
        if [ "$seen_test" = 1 ]; then
            exit 0
        fi
        echo "error[red-before-green]: $(git log -1 --format='%h %s' "$commit") is this unit's first source commit and no test commit precedes it - commit the failing test first (red), then the code that makes it pass (green); rebuild the branch with \`git reset --soft $(git rev-parse --short "$base")\` and two commits in that order"
        exit 1
    fi
done
exit 0
