#!/bin/sh
# A fixture standing in for `date` on the machine `tests/principle_gates_wiring.rs` sources the
# container runtime snippet on: its clock stands still, so a container's age is the one the test
# gave it however long the snippet takes to read it. Any other question is the real `date`'s.
case "$*" in
    +%s) echo 1700000000 ;;
    *) command -p date "$@" ;;
esac
