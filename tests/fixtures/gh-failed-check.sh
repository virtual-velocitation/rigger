#!/bin/sh
# A fixture `gh` whose every commit has one failed check: put first on PATH as a symlink named
# `gh` by `tests/common/repo.rs::stub_path`, it answers GitHub's check runs whatever it is asked,
# so `rigger watch` reads a red CI with no network. Checked in like every sibling fixture here.
printf '%s\n' '{"check_runs":[{"name":"build-test","conclusion":"failure"}]}'
