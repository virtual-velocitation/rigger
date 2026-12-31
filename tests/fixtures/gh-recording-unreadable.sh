#!/bin/sh
# A fixture `gh` that records its calls and reads no CI: put first on PATH as a symlink named `gh`
# by `tests/common/repo.rs::stub_path`, it appends its arguments as one line to `gh-invocations`
# beside that symlink, then fails as `gh` does without a good login. Checked in like every sibling
# fixture here.
printf '%s\n' "$*" >> "${0%/*}/gh-invocations"
echo 'gh: HTTP 401: Bad credentials' >&2
exit 1
