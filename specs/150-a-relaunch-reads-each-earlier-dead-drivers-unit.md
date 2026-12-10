# 150 - a relaunch reads each earlier dead driver's unit

## Goal

A cwd reap (`reap_authorized`, `crates/rigger-process/src/reap.rs`) leaves a process running,
never signalled, when a service manager holds it in a unit other than the reaping process's own
and other than the unit the driver recorded when it started (`held_apart`). A driver reads that one
recorded cgroup file from the record the step lock held when it took the lock (`recorded_cgroup`,
`KeptRecord::hold`, `src/cli/relaunch.rs`), then writes its own record over it
(`KeptRecord::keep`), which names only its own cgroup. So where two drivers die in a row and the
second's record still stands when a third starts, the third driver's reaps end what the second
left and hold apart what the first left in its unit, naming it as a service manager's: the record
they read exists, so `left_by_the_reap` adds no word that a driver left it. The second's record
stands at the third's start where the second outlived `revive`'s backoff (`BACKOFF`) before it
died, so the check relaunches the third over it, or where the second was started by hand, so no
backoff applies.

This spec changes exactly these: the driver record carries, beside its writer's own cgroup file,
the cgroup files of the earlier drivers its writer read, pruned to the units a live process still
runs in; and the reap's authorisation (`record_driver_cgroup`, `LiveOs`, `held_apart`) takes that
set in place of one file. No printed line changes.

OUT: a second death inside `BACKOFF` of a driver a check relaunched, whose record the next check
empties (`revive`), so the third driver reads no record and its reaps name why in the suffix, as
now; reaps run by a process other than a `rigger run` driver, which read no record and are accepted
as they are; `rigger validate`'s advisory wording; naming what a keeper leaves running after its
driver died (spec 151).

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The driver record in the step lock (`DriverRecord`) | `src/cli/relaunch.rs` | gains one field, `dead_drivers` |
| The per-OS process interface: `os_process::pids` and `os_process::cgroup` | `crates/rigger-process/src/os_process.rs` | the prune reads both; no new OS read |
| The unit comparison (`unified_path`, `unit_of`) | `reap.rs` | read through one function, `unit_named`, by the reap and the prune |
| The process-wide recorded cgroup (`DRIVER_CGROUP`, `record_driver_cgroup`, `recorded_driver_cgroup`) | `reap.rs` | holds a set |
| The no-record suffix (`left_by_the_reap`) | `reap.rs` | unchanged |
| The `Rigged` end OS and its `Cgroups` | `reap.rs` tests | `driver` becomes `drivers` |

**MECHANISMS CONSIDERED AND NOT USED.**

- A check that a unit's directory still exists under the cgroup mount: it names a mount path the
  `os_process` interface does not read, so it adds an OS facility; and a unit no process runs in
  holds nothing a reap could end, so the live-process prune keeps the same units for this purpose.
- Pruning at the reap instead of at `hold`: the set is written into the record at `keep`, so a
  prune at the reap would leave each record one file longer than the last.
- Unit names in place of cgroup files: `held_apart` reads cgroup files, and the record carries one
  (`cgroup`) already.
- Keeping the set across a clean end: `KeptRecord`'s `Drop` empties the record so that a free lock
  holding a record reads as a dead driver (`rigger status`, `rigger watch`); a record left at a
  clean end would read as one.

**THE RECORD, decided here.** `DriverRecord` gains `dead_drivers: Vec<String>` with
`#[serde(default, skip_serializing_if = "Vec::is_empty")]`, whose doc, given whole, is "The cgroup
files the drivers that ended before this one recorded, each as that driver recorded its own, kept
to the units a process still ran in when this driver started, or whole where it could list no
process ([`rigger_process::reap::still_held`]), so this driver's cwd reaps end what each left there
and the driver after this one reads them too. Empty on an OS without control groups and in a
record an older driver wrote." `recorded_cgroup` becomes `recorded_cgroups(prior:
Option<&DriverRecord>) -> Result<Vec<String>, String>`, answering `prior.cgroup` where present,
then `prior.dead_drivers`. Its two `Err` strings keep their bytes: "the step lock held no earlier
driver's record" for no parsed record, and "the earlier driver's record names no cgroup" where the
record carries neither a `cgroup` nor a dead driver's file. `KeptRecord` gains `dead_drivers:
Vec<String>`. `hold` binds `recorded_cgroups(prior.as_ref()).map(reap::still_held)` once, hands
`record_driver_cgroup` that binding (the pruned `Ok` set, or the `Err` unchanged), and keeps its
`Ok` value, empty on an `Err`, in `KeptRecord::dead_drivers`. That hand-off is accepted as read:
`DRIVER_CGROUP` is process-wide and its first value wins, so no in-process test reads what one
`hold` handed it. `keep` writes `dead_drivers` from `KeptRecord::dead_drivers`, beside its own
`cgroup`. `revive`'s stamp path (`..record.clone()`) and `leave_for_release` (`..record`) rebuild
the record from the parsed one, so both keep the field; `revive`'s clearing paths are a corner in
the Notes. The `left` fixture writes an empty set without the key, so the reading table's row over
a record that names one cgroup reads a record as an older driver wrote it: the parse and serialise
proofs are a row and an assertion of existing tests, not a new test.

**THE PRUNE, decided here.** `reap::still_held(recorded: Vec<String>) -> Vec<String>` answers
`still_held_in(recorded, live)`, where `live` is `os_process::cgroup` of each pid `os_process::pids`
lists, a file it cannot read left out, read only when `recorded` is not empty, and `None` where
`pids` lists no process: a listing that read holds this process, so an empty one is a failed read,
and a failed read keeps the set rather than empty it. `still_held_in(recorded: Vec<String>, live:
Option<&[String]>) -> Vec<String>` answers `recorded` whole for `None`, and otherwise keeps each
recorded file whose unit (`unit_named`) is the unit of a file in `live`, the first recorded file of
each unit once, in order. A recorded file that names no unit is dropped, as `held_apart` adds
nothing for one. A unit no live process runs in holds nothing a reap could end, so a pruned set
holds each unit something still runs in once, and has no other bound.

The prune cannot tell what a dead driver left in a unit from what the operator starts there after
it: a recorded unit stays while any process runs in it, the operator's own included, and such a
process rooted under a reaped base is ended as the driver's would be. That is accepted: the last
driver's unit (`cgroup`) is read so now, and the set reads each earlier driver's unit so while a
process runs in it.

**THE REAP, decided here.** `unit_named(cgroup: &str) -> Option<&str>`, the unit a cgroup file
names (`unit_of` over `unified_path`), is that composition's one home: `held_apart` reads its files
through it, and so does the prune; `units_untold`, which names which of the two steps failed,
keeps reading them one at a time. `DRIVER_CGROUP` holds `Result<Vec<String>, String>`, which
`record_driver_cgroup` takes and `recorded_driver_cgroup` answers; the first a process keeps is
still the one it reads, and the default `Err` keeps its bytes. `LiveOs::driver` becomes `drivers:
Vec<String>`, `LiveOs::beside` takes `Vec<String>`, `LiveOs::new` passes an empty set, and the
`LiveOs` literal in `an_end_that_signalled_by_pid_says_why_in_its_report` takes an empty set.
`reap_authorized` passes `beside` the `Ok` set, or an empty set beside the `Err` it hands
`left_by_the_reap` as now. That one-line hand-off is accepted as read: `DRIVER_CGROUP` is
process-wide, so a test that set it would change what each other reap test in the binary reads.
`held_apart(reference, drivers: &[impl AsRef<str>], process)` answers `None` where the process's
unit is the unit of a file in `drivers` that names one; its other readings keep their rules.
`LiveOs` and `Rigged` pass their own fields as slices, and `assert_held_apart` takes `drivers:
&[&str]`. The docs of `held_apart`, `DRIVER_CGROUP`, `record_driver_cgroup`,
`recorded_driver_cgroup`, `reap_authorized`, the `LiveOs` type, `LiveOs::beside`, `Cgroups` and
`assert_held_apart` name the cgroup files the drivers recorded where they name the one file the
driver recorded. An `Ok` empty set adds no suffix: the record was read, and no unit it named still
holds a process.

The live OS's reading is proved by one test over a `LiveOs` literal, `cgroup: Some(SESSION)` and
no pid reason, reading this process's own cgroup file: with `drivers` holding the `DRIVER` file and
that own file, `held_apart(std::process::id())` answers `None`; with `drivers` holding the `DRIVER`
file alone, it answers this process's own unit name. It returns early where `os_process::cgroup`
reads no file for this process, where that file names no unit, and where its unit is the unit of
`SESSION` or `DRIVER`.

**PER OS, decided here.** Linux and Android read a cgroup file; `os_process::cgroup` answers `None`
on macOS, Windows and the other OSes. There a record carries no `cgroup` and no `dead_drivers`,
`recorded_cgroups` answers the "names no cgroup" `Err`, `still_held` reads nothing, and
`held_apart`, which reads no file of the reaping process's own, ends each process the reap finds,
as now. An Android file names no `.scope` or `.service` unit, so the prune drops it and the reap
reads as now. On Windows the job a session's tree is held in (`Containment::Job`) also ends that
tree with its driver. No OS-specific code is added.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- Production items, counted alone: one new `DriverRecord` field (`dead_drivers`); the
  `KeptRecord::dead_drivers` field that carries it from `hold` to `keep`; `recorded_cgroup` renamed
  `recorded_cgroups`; three new functions (`unit_named`, `still_held`, `still_held_in`). No new
  event type, config key, verb, file, printed line, limit or constant. The tests the criteria name
  and the one test const THE REAP READS A SET adds are not counted. `left_by_the_reap`'s lines keep
  their bytes.
- Each OS read goes through `os_process`; `rigger-process` gains no dependency.

## Done when

- [ ] a test proves THE REAP READS A SET: `unit_named`, `held_apart` over `drivers`, `LiveOs`'s
  field, `beside` and `new`, `DRIVER_CGROUP`, `record_driver_cgroup`, `recorded_driver_cgroup` and
  `reap_authorized`'s hand-off as THE REAP gives them, with the live OS's test THE REAP names. The
  `assert_held_apart` table takes `drivers`, each `None` row becoming `&[]`, each `Some(DRIVER)`
  row `&[DRIVER]` and the `Some("0::/\n")` row `&["0::/\n"]`, each with its expectation kept, and
  gains three rows over one new test const, `EARLIER_DRIVER`, the file of a driver that ended
  before the one that recorded `DRIVER`, in a third terminal scope: a process in the second of two
  recorded units is ended, a process in neither is held apart in its own unit, and a set whose only
  file is a v1 file leaves the end its own unit. `Cgroups::driver` becomes `drivers: Vec<&'static
  str>`, and the body of `a_reap_from_another_unit_ends_what_the_driver_left_in_the_unit_it_recorded`
  becomes one function over the recorded files and the files the root and its child run in, run by
  `crate::test_cases!` with two rows: that name, both processes in `DRIVER`; and
  `a_reap_ends_what_each_earlier_driver_left_in_the_unit_it_recorded`, the root in `DRIVER` and the
  child in `EARLIER_DRIVER`, both recorded, expecting both ended and neither held apart, which a
  reap that reads one recorded file fails. In the commit that lands it, `hold` hands
  `recorded_cgroup`'s answer on as a set of one, which THE RECORD CARRIES THE SET replaces. This
  criterion OWNS `unit_named`, `held_apart`, `LiveOs`'s field, `beside` and `new`, `DRIVER_CGROUP`,
  `record_driver_cgroup`, `recorded_driver_cgroup`, `reap_authorized`'s hand-off, the docs THE REAP
  rewords, the `LiveOs` literal in `an_end_that_signalled_by_pid_says_why_in_its_report`,
  `Cgroups::drivers`, `EARLIER_DRIVER`, the table's rows, the two-row reap test and the live OS's
  test, in `crates/rigger-process/src/reap.rs`, and `hold`'s interim wrap in `src/cli/relaunch.rs`;
  the prune and the record are criteria THE PRUNE KEEPS LIVE UNITS's and THE RECORD CARRIES THE
  SET's, NOT this one's.
- [ ] a test proves THE PRUNE KEEPS LIVE UNITS: a `still_held_in` table over the `SESSION` and
  `DRIVER` files and the `run-r9.scope` file the held-apart table spells inline expects a recorded
  file kept where a live file names its unit, kept where a live file names a group under its unit
  (the unit's path and `/sub`), dropped where no live file's unit is its unit, two recorded files of
  one unit kept once as the first, a file that names no unit (`0::/`) and a v1 file dropped, an
  empty set answered empty, and a set beside no listing (`None`) answered whole, two files of one
  unit included. A second test hands `still_held` this process's own cgroup file
  (`os_process::cgroup(std::process::id())`, left out where it reads none) and the file of a unit
  no process runs in, and expects the own file alone where `unit_named` names a unit for it and an
  empty set otherwise, so the test holds on a host without the unified hierarchy. This criterion
  OWNS `still_held`, `still_held_in` and both tests, in `crates/rigger-process/src/reap.rs`; the
  reap and the record are criteria THE REAP READS A SET's and THE RECORD CARRIES THE SET's, NOT
  this one's.
- [ ] a test proves THE RECORD CARRIES THE SET: `DriverRecord::dead_drivers` with the doc and
  attributes THE RECORD gives, `recorded_cgroups`, `KeptRecord::dead_drivers`, `hold`'s one
  binding and `keep`'s write. `a_driver_reads_the_cgroup_the_driver_before_it_recorded` becomes
  `a_driver_reads_the_cgroups_the_drivers_before_it_recorded` over `recorded_cgroups`, its `left`
  fixture taking `dead_drivers` too: its four rows keep their expectations, the last as a set of
  one, and it gains a record carrying earlier drivers' files and no `cgroup`, answering those
  files, and one carrying both, answering `cgroup` first. A new test,
  `a_driver_keeps_the_earlier_drivers_units_a_process_still_runs_in`, holds a lock whose record
  carries this process's own cgroup file in `dead_drivers` alone and, in `cgroup`, the file of a
  unit no process runs in. It expects `kept.dead_drivers` to equal `reap::still_held` of the own
  file alone, that file where it names a unit and empty otherwise, so a `hold` that drops the
  earlier record's `dead_drivers` fails on a host whose own file names a unit; after `keep` it
  expects the written record's `dead_drivers` to equal `kept.dead_drivers`. It returns early where
  `os_process::cgroup` reads no file for this process. `a_kept_record_holds_the_cgroup_the_driver_runs_in`
  also expects the text `keep` wrote over a fresh lock to hold no `dead_drivers` key. This criterion
  OWNS the field, `recorded_cgroups`, `hold`'s binding, `KeptRecord::dead_drivers`, `keep`'s write,
  the field in each `DriverRecord` literal of `src/cli/relaunch.rs`'s tests, and those tests; the
  reap and the prune are criteria THE REAP READS A SET's and THE PRUNE KEEPS LIVE UNITS's, NOT this
  one's.

## Notes

**Corners:**

- A record a check empties on one of `revive`'s five clearing paths (a record that does not parse
  or whose directory moved, a relaunch stamp past its grace, a death inside `BACKOFF`, a binary
  that is gone, a launch that failed) empties its set with it: the next driver reads no record,
  and its reaps name why in the suffix, as now.
- A clean end (`KeptRecord`'s `Drop`) and a start refused between `hold` and `keep` empty the
  record, its set with it, with the same reading.
- A driver that dies between `hold` and `keep` writes no record, so the lock keeps the earlier one
  and the next driver reads the earlier set without this driver's file; accepted as now, since that
  window starts no unit agent of its own.
- An older binary reads a newer record without the field and writes its own without it, and a
  record an older binary's check stamps loses its set: either way the driver after it reads one
  unit, as now.
- A reap ends only processes rooted under its base (`scan_with_starttime`): the set changes which of
  those it ends, never which it finds.
- A recorded file keeps the line end `os_process::cgroup` read with it; `unified_path` reads lines,
  so a file with it and one without compare alike.
- The prune runs once per driver start, reads one cgroup file per listed process, and runs only
  where the record names a cgroup file, its own or a dead driver's. A unit that empties after it
  stays in this driver's set and is pruned by the next driver.
- Two driver records naming one unit (a relaunch started in the dead driver's own scope) keep that
  unit once in a pruned set.
- A unit name a later boot reuses is read as the dead driver's, as now for the one recorded file;
  the set carries it while a process runs in it.

**OUT of scope.**

- Reaps run by a process other than a `rigger run` driver (`rigger reset`, the orphan sweep, a
  `rigger critique` or canary process): `recorded_driver_cgroup` answers its default `Err`, and
  `left_by_the_reap` names it, as now.
- `rigger validate`'s advisory on processes left under the scratch root, and its wording.
- What a keeper leaves running after its driver died, which spec 151 names.

## Landing order

1. THE REAP READS A SET first: it adds `unit_named`, which the prune reads, and its commit hands
   `hold`'s one recorded file on as a set of one, so behaviour is unchanged and every test passes.
2. THE PRUNE KEEPS LIVE UNITS, after 1: additive.
3. THE RECORD CARRIES THE SET, after both: it calls `still_held` and hands `record_driver_cgroup` a
   set.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
