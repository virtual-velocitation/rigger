#!/bin/sh
# A stand-in for `rm`, first on PATH: it waits before it runs the machine's own, as a removal of a
# large tree takes a while, so what else happens meanwhile is not left to chance.
sleep 0.5
PATH=${PATH#*:} exec rm "$@"
