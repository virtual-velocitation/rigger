#!/bin/sh
# A fixture standing in for the real `cargo` binary, for `crates/rigger-servers/build/console_wasm.rs`'s
# `build_wasm_artifact` periphery tests: records its own argv and every env var it
# actually received into $RECORDING_CARGO_DUMP_FILE (an env var the test sets before
# calling `build_wasm_artifact`), so a test can assert on the exact command line and the
# exact environment a REAL subprocess boundary sees - never a `Command` built in-process
# and inspected without ever being spawned. Each call appends its record, so a script that calls
# `cargo` more than once leaves every call, in order. Exits with $RECORDING_CARGO_EXIT_CODE
# (default 0) so a test can drive both the success and failure return paths of
# `build_wasm_artifact` without ever running a real (slow) nested cross-compile; a call whose
# subcommand is one of the words of $RECORDING_CARGO_FAILS exits 1 instead. A `nextest` call prints
# the file $RECORDING_CARGO_NEXTEST_OUTPUT names, when it names one, on stderr as nextest does.
{
  echo "ARGS:$*"
  env
} >> "$RECORDING_CARGO_DUMP_FILE"
if [ "$1" = nextest ] && [ -n "${RECORDING_CARGO_NEXTEST_OUTPUT:-}" ]; then
  cat "$RECORDING_CARGO_NEXTEST_OUTPUT" >&2
fi
case " ${RECORDING_CARGO_FAILS:-} " in
  *" $1 "*) exit 1 ;;
esac
exit "${RECORDING_CARGO_EXIT_CODE:-0}"
