# 150 - a relaunch reads each earlier dead driver's unit

## Goal

A cwd reap (`reap_authorized`, `crates/rigger-process/src/reap.rs`) leaves a process running,
never signalled, when a service manager holds it in a unit other than the reaping process's own
and other than the unit the driver recorded when it started (`held_apart`). A driver reads that one
recorded cgroup file from the record the step lock held when it took the lock (`recorded_cgroup`,
`KeptRecord::hold`, `src/cli/relaunch.rs`), then writes its own record over it
(`KeptRecord::keep`), which names only its own cgroup. So after two driver deaths in a row, the
third driver's reaps end what the second left and hold apart what the first left in its unit,
naming it as a service manager's: the record they read exists, so `left_by_the_reap` adds no word
that a driver left it.

This spec changes exactly these: the driver record carries, beside its writer's own cgroup file,
the cgroup files of the earlier dead drivers its writer read, pruned to the units a live process
still runs in; and the reap's authorisation (`record_driver_cgroup`, `LiveOs`, `held_apart`) takes
that set in place of one file. No printed line changes.

OUT: reaps run by a process other than a `rigger run` driver, which read no record and are accepted
as they are; `rigger validate`'s advisory wording; naming what a keeper leaves running after its
driver died (spec 151).

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The driver record in the step lock (`DriverRecord`) | `src/cli/relaunch.rs` | gains one field, `dead_drivers` |
| The per-OS process interface: `os_process::table` and `os_process::cgroup` | `crates/rigger-process/src/os_process.rs` | the prune reads both; no new OS read |
| The unit comparison (`unified_path`, `unit_of`) | `reap.rs` | the prune and the reap compare units through it |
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
files of the drivers that died before this one, each as that driver recorded its own, kept while a
process still runs in the unit it names ([`rigger_process::reap::still_held`]), so this driver's
cwd reaps end what each left there and the driver after this one reads them too. Empty on an OS
without control groups and in a record an older driver wrote." `recorded_cgroup` becomes
`recorded_cgroups(prior: Option<&DriverRecord>) -> Result<Vec<String>, String>`, answering
`prior.cgroup` where present, then `prior.dead_drivers`. Its two `Err` strings keep their bytes:
"the step lock held no earlier driver's record" for no parsed record, and "the earlier driver's
record names no cgroup" where the record carries neither a `cgroup` nor a dead driver's file.
`KeptRecord` gains `dead_drivers: Vec<String>`. `hold` maps the `Ok` set through `reap::still_held`,
hands the result to `record_driver_cgroup`, and keeps the pruned set (empty on an `Err`) in
`KeptRecord::dead_drivers`. `keep` writes `dead_drivers` from `KeptRecord::dead_drivers`, beside its
own `cgroup`. `revive` (`..record.clone()`) and `leave_for_release` (`..record`) rebuild the record
from the parsed one, so both keep the field unchanged.

**THE PRUNE, decided here.** `reap::still_held(recorded: Vec<String>) -> Vec<String>` answers
`still_held_in(recorded, &live)`, where `live` is `os_process::cgroup` of each pid
`os_process::table` lists, read only when `recorded` is not empty. `still_held_in(recorded: Vec<String>,
live: &[String]) -> Vec<String>` keeps each recorded file whose unit (`unit_of` over
`unified_path`) is the unit of a file in `live`, the first recorded file of each unit once, in
order. A recorded file that names no unit is dropped, as `held_apart` adds nothing for one. A unit
no live process runs in holds nothing a reap could end, so the set holds only units something still
runs in, each once, and has no other bound.

**THE REAP, decided here.** `DRIVER_CGROUP` holds `Result<Vec<String>, String>`, which
`record_driver_cgroup` takes and `recorded_driver_cgroup` answers; the first a process keeps is
still the one it reads, and the default `Err` keeps its bytes. `LiveOs::driver` becomes `drivers:
Vec<String>`, `LiveOs::beside` takes `Vec<String>`, and `LiveOs::new` passes an empty set.
`reap_authorized` passes `beside` the `Ok` set, or an empty set beside the `Err` it hands
`left_by_the_reap` as now. `held_apart(reference, drivers: &[&str], process)` answers `None` where
the process's unit is the unit of a file in `drivers` that names one; its other readings keep their
rules. The docs of `held_apart`, `DRIVER_CGROUP`, `record_driver_cgroup`, `recorded_driver_cgroup`
and `reap_authorized` name the cgroup files the drivers recorded where they name the one file the
driver recorded. An `Ok` empty set adds no suffix: the record was read, and no unit it named
still holds a process.

**PER OS, decided here.** Only Linux reads a cgroup file: `os_process::cgroup` answers `None` on
macOS, Windows and the other OSes. There a record carries no `cgroup` and no `dead_drivers`,
`recorded_cgroups` answers the "names no cgroup" `Err`, `still_held` reads nothing, and
`held_apart`, which reads no file of the reaping process's own, ends each process the reap finds,
as now. On Windows the job a session's tree is held in (`Containment::Job`) also ends that tree
with its driver. No OS-specific code is added.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- One new record field and two new functions (`still_held`, `still_held_in`); no new event type,
  config key, verb, file, printed line, limit or constant. `left_by_the_reap`'s lines keep their
  bytes.
- Each OS read goes through `os_process`; `rigger-process` gains no dependency.

## Done when

- [ ] a test proves THE REAP READS A SET: `held_apart` takes `drivers: &[&str]`, `LiveOs` holds
  `drivers: Vec<String>` through `beside` and `new`, `DRIVER_CGROUP`, `record_driver_cgroup` and
  `recorded_driver_cgroup` hold a set, and `reap_authorized` hands it on as THE REAP gives. The
  `assert_held_apart` table takes `drivers` in place of `driver`, each `None` row becoming `&[]` and
  each `Some(DRIVER)` row `&[DRIVER]` with its expectation kept, and gains three rows: a process in
  the second of two recorded units is ended, a process in neither is held apart in its own unit, and
  a set whose only file names no unit leaves the end its own unit. `Cgroups::driver` becomes
  `drivers: Vec<&'static str>`, and `a_reap_ends_what_each_earlier_driver_left_in_the_unit_it_recorded`,
  over `Rigged` and `FakeRepo` as `a_reap_from_another_unit_ends_what_the_driver_left_in_the_unit_it_recorded`
  is, reaps a base whose root runs in one recorded unit and whose child runs in a second, and
  expects both ended and neither held apart, which a reap that reads one recorded file fails. In the
  commit that lands it, `hold` hands `recorded_cgroup`'s answer on as a set of one, which THE
  RECORD CARRIES THE SET replaces, and that one-line wrap in `src/cli/relaunch.rs` is this
  criterion's too. This criterion OWNS `held_apart`, `LiveOs`'s field, `beside` and
  `new`, `DRIVER_CGROUP`, `record_driver_cgroup`, `recorded_driver_cgroup`, `reap_authorized`'s
  hand-off, the docs THE REAP rewords, `hold`'s interim wrap, `Cgroups::drivers`, the table's rows and the new test, in
  `crates/rigger-process/src/reap.rs`; the prune and the record are criteria THE PRUNE KEEPS LIVE
  UNITS's and THE RECORD CARRIES THE SET's, NOT this one's.
- [ ] a test proves THE PRUNE KEEPS LIVE UNITS: a `still_held_in` table over the `SESSION` and
  `DRIVER` files and a third unit's expects a recorded file kept where a live file names its unit,
  kept where a live file names a group under its unit (the unit's path and `/sub`), dropped where no
  live file's unit is its unit, two recorded files of one unit kept once as the first, a file that
  names no unit (`0::/`) and a v1 file dropped, and an empty set answered empty. A second test hands
  `still_held` this process's own cgroup file (`os_process::cgroup(std::process::id())`) and the
  file of a unit no process runs in, and expects the own file alone where `unit_of` over
  `unified_path` names a unit for it and an empty set otherwise, so the test holds on a host
  without the unified hierarchy. This criterion OWNS `still_held`, `still_held_in` and both tests,
  in `crates/rigger-process/src/reap.rs`; the reap and the record are criteria THE REAP READS A
  SET's and THE RECORD CARRIES THE SET's, NOT this one's.
- [ ] a test proves THE RECORD CARRIES THE SET: `DriverRecord::dead_drivers` with the doc and
  attributes THE RECORD gives, `recorded_cgroups`, `KeptRecord::dead_drivers`, `hold`'s prune and
  `keep`'s write. `a_driver_reads_the_cgroup_the_driver_before_it_recorded` becomes
  `a_driver_reads_the_cgroups_the_drivers_before_it_recorded` over `recorded_cgroups`, its `left`
  fixture taking `dead_drivers` too: its four rows keep their expectations, the last as a set of
  one, and it gains a record carrying earlier drivers' files and no `cgroup`, answering those
  files, and one carrying both, answering `cgroup` first. A test over `KeptRecord::hold` of a lock
  whose record carries this process's own cgroup file (left out where `os_process::cgroup` reads
  none) and the file of a unit no process runs in expects `kept.dead_drivers` to equal `reap::still_held` of that set, and after `keep` expects the
  written record's `dead_drivers` to equal `kept.dead_drivers` and its `cgroup` to equal
  `os_process::cgroup(std::process::id())`.
  A record given whole as JSON without the key parses with an empty set, and a record with an empty
  set serialises without the key. This criterion OWNS the field, `recorded_cgroups`, `hold`,
  `KeptRecord::dead_drivers`, `keep`'s write, the field in each `DriverRecord` literal of
  `src/cli/relaunch.rs`'s tests, and those tests; the reap and the prune are criteria THE REAP
  READS A SET's and THE PRUNE KEEPS LIVE UNITS's, NOT this one's.

## Notes

**Corners:**

- A clean end (`KeptRecord`'s `Drop`) empties the record, its set with it: the next driver reads no
  record, and its reaps name why in the suffix as now.
- A start refused between `hold` and `keep` empties the record it took over, its set with it.
- A record left for `rigger release` (`leave_for_release`) and a record `revive` stamps keep the
  set, since both rebuild from the parsed record.
- An older binary reads a newer record without the field and writes its own without it, so the
  driver after it reads one unit, as now.
- A reap ends only processes rooted under its base (`scan_with_starttime`): the set changes which of
  those it ends, never which it finds.
- A recorded file keeps the line end `os_process::cgroup` read with it; `unified_path` reads lines,
  so a file with it and one without compare alike.
- The prune runs once per driver start, reads one cgroup file per listed process, and runs only
  where the record names a cgroup. A unit that empties after it stays in this driver's set and is
  pruned by the next driver.
- Two driver records naming one unit (a relaunch started in the dead driver's own scope) keep that
  unit once.

**OUT of scope.**

- Reaps run by a process other than a `rigger run` driver (`rigger reset`, the orphan sweep, a
  `rigger critique` or canary process): `recorded_driver_cgroup` answers its default `Err`, and
  `left_by_the_reap` names it, as now.
- `rigger validate`'s advisory on processes left under the scratch root, and its wording.
- What a keeper leaves running after its driver died, which spec 151 names.

## Landing order

1. THE PRUNE KEEPS LIVE UNITS and THE REAP READS A SET, in either order: both are in `reap.rs`, the
   prune is additive, and the reap's commit hands `hold`'s one recorded file on as a set of one, so
   behaviour is unchanged and every test passes.
2. THE RECORD CARRIES THE SET, after both: it calls `still_held` and hands `record_driver_cgroup` a
   set.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
