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
| The no-record suffix (`left_by_the_reap`) | `reap.rs` | its body unchanged; its doc reworded |
| The `Rigged` end OS and its `Cgroups` | `reap.rs` tests | `driver` becomes `drivers` |

**MECHANISMS CONSIDERED AND NOT USED.**

- A check that a unit's directory still exists under the cgroup mount: it names a mount path the
  `os_process` interface does not read, so it adds an OS facility; and a unit no process runs in
  holds nothing a reap could end, so the live-process prune keeps the same units for this purpose.
- Pruning at the reap instead of at `hold`: the set is written into the record at `keep`, so a
  prune at the reap would leave each record one file longer than the last.
- Keeping the set across a clean end: `KeptRecord`'s `Drop` empties the record so that a free lock
  holding a record reads as a dead driver (`rigger status`, `rigger watch`); a record left at a
  clean end would read as one.

**THE RECORD, decided here.** `DriverRecord` gains `dead_drivers: Vec<String>` with
`#[serde(default, skip_serializing_if = "Vec::is_empty")]`, whose doc, given whole, is "The cgroup
files the drivers that ended before this one recorded, each as that driver recorded its own, kept
once per unit and, where this driver could list processes as it started, only for a unit a
process still ran in ([`rigger_process::reap::still_held`]), so this driver's cwd reaps end
what each left there and the driver after this one reads them too. Empty on an OS without
control groups and in a record an older driver wrote." `recorded_cgroup` becomes
`recorded_cgroups(prior: Option<&DriverRecord>) -> Result<Vec<String>, String>`, answering
`prior.cgroup` where present, then `prior.dead_drivers`. Its two `Err` strings keep their bytes:
"the step lock held no earlier driver's record" for no parsed record, and "the earlier driver's
record names no cgroup" where the record carries neither a `cgroup` nor a dead driver's file.
`KeptRecord` gains `dead_drivers: Vec<String>`; its doc and `recorded_cgroups`' name the cgroup
files the drivers before this one recorded, as the field's does. `hold` binds
`recorded_cgroups(prior.as_ref()).map(reap::still_held)` once, hands `record_driver_cgroup` that
binding (the pruned `Ok` set, or the `Err` unchanged), and keeps its `Ok` value, empty on an `Err`,
in `KeptRecord::dead_drivers`. `keep` writes `dead_drivers` from `KeptRecord::dead_drivers`, beside
its own `cgroup`. `revive`'s stamp path (`..record.clone()`) and `leave_for_release` (`..record`)
rebuild the record from the parsed one, so both keep the field. The tests' `left` fixture, taking
`cgroup` and `dead_drivers`, moves to the tests module, where the reading table and the hold table
call it; it writes an empty set without the key, so the reading table's row over a record that names
one cgroup reads a record as an older driver wrote it.

**THE PRUNE, decided here.** `reap::still_held(recorded: Vec<String>) -> Vec<String>` answers
`still_held_in(recorded, &live)`, where `live` holds `os_process::cgroup` of each pid
`os_process::pids` lists, `None` where unread. `still_held_in(recorded: Vec<String>, live:
&[Option<String>]) -> Vec<String>` keeps the first recorded file of each unit (`unit_named`) once,
in order, and drops a file that names no unit, as `held_apart` adds nothing for one; where `live`
lists a process, it keeps only the units a file in `live` names. An empty `live` is a failed
listing, since a listing that read holds this process, and a failed read keeps the units rather
than empty the set. So the set holds each unit once, and has no other bound. A recorded unit stays
while any process runs in it, the operator's own included, and such a process rooted under a
reaped base is ended as the driver's would be; that is accepted, as the last driver's unit
(`cgroup`) is read so now.

**THE REAP, decided here.** `unit_named(cgroup: &str) -> Option<&str>`, the unit a cgroup file
names (`unit_of` over `unified_path`), is that composition's one home: `held_apart` reads its files
through it, and so does the prune; `units_untold`, which names which of the two steps failed,
keeps reading them one at a time. `DRIVER_CGROUP` holds `Result<Vec<String>, String>`, which
`record_driver_cgroup` takes and `recorded_driver_cgroup` answers; the first a process keeps is
still the one it reads, and the default `Err` keeps its bytes. `LiveOs::driver` becomes `drivers:
Vec<String>`, `LiveOs::beside` stores the `Vec<String>` it takes there, `LiveOs::new` passes an
empty set, and the `LiveOs` literal in `an_end_that_signalled_by_pid_says_why_in_its_report` takes
an empty set. `reap_authorized` passes `beside` the `Ok` set, or an empty set beside the `Err` it
hands `left_by_the_reap` as now. `held_apart(reference, drivers: &[impl AsRef<str>], process)`
answers `None` where the process's unit is the unit of a file in `drivers` that names one; its
other readings keep their rules. `LiveOs` and `Rigged` pass their own fields as slices, and
`assert_held_apart` takes `drivers: &[&str]`. The docs of `held_apart`, `DRIVER_CGROUP`,
`record_driver_cgroup`, `recorded_driver_cgroup`, `reap_authorized`, the `LiveOs` type,
`LiveOs::beside`, `Cgroups` and `assert_held_apart` name the cgroup files the drivers recorded
where they name the one file the driver recorded, and `left_by_the_reap`'s gives `unread` where
this process read no driver's record. An `Ok` empty set adds no suffix: the record was read, and
no unit it named still holds a process.

The live OS is proved by one test that reads this process's own cgroup file, with `files` the
`DRIVER` file and that own file (the `DRIVER` file alone where it reads none). Before any return
it expects `LiveOs::beside(files.clone()).drivers == files` and `LiveOs::new().drivers` empty.
Then, over a `LiveOs` literal with `cgroup: Some(SESSION)` and no pid reason,
`held_apart(std::process::id())` answers `None` with `drivers` holding `files`, and this process's
own unit name with `drivers` holding the `DRIVER` file alone; it returns early before those two
where `os_process::cgroup` reads no file for this process, where that file names no unit, and
where its unit is the unit of `SESSION` or `DRIVER`.

**ACCEPTED AS READ, decided here.** No test reaches the docs this spec gives or rewords, since a
test reads no doc, nor `DRIVER_CGROUP` and the hand-offs through it (`hold`'s to
`record_driver_cgroup`, `recorded_driver_cgroup`'s answer, and `reap_authorized`'s to `beside` and
`left_by_the_reap`), since that `OnceLock` is process-wide, its first value wins and tests run in
no fixed order, so no test can know what it holds (each `hold` in `src/cli/relaunch.rs`'s tests
sets it); each is accepted as read.

**PER OS, decided here.** Linux and Android read a cgroup file; `os_process::cgroup` answers `None`
on macOS, Windows and the other OSes. There a record carries no `cgroup` and no `dead_drivers`,
`recorded_cgroups` answers one of its `Err`s, so `still_held` never runs, and `held_apart`, which
reads no file of the reaping process's own, ends each process the reap finds, as now. An Android
file names no `.scope` or `.service` unit, so the prune drops it and the reap reads as now. On
Windows the job a session's tree is held in (`Containment::Job`) also ends that tree with its
driver. No OS-specific code is added.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- Production items, counted alone: one new `DriverRecord` field (`dead_drivers`); the
  `KeptRecord::dead_drivers` field that carries it from `hold` to `keep`; `recorded_cgroup` renamed
  `recorded_cgroups`; three new functions (`unit_named`, `still_held`, `still_held_in`). No new
  event type, config key, verb, file, printed line, limit or constant. `left_by_the_reap`'s lines
  keep their bytes.
- Each OS read goes through `os_process`; `rigger-process` gains no dependency.

## Done when

- [ ] a test proves THE REAP READS A SET: `unit_named`, `held_apart` over `drivers`, and `LiveOs`'s
  field, `beside` and `new`, as THE REAP gives them. The `assert_held_apart` table takes `drivers`,
  each `None` row becoming `&[]`, each `Some(DRIVER)` row `&[DRIVER]` and the `Some("0::/\n")` row
  `&["0::/\n"]`, each with its expectation kept, and gains three rows over one new test const,
  `EARLIER_DRIVER`, the file of a driver that ended before the one that recorded `DRIVER`, in a
  third terminal scope: a process in the second of two recorded units is ended, a process in
  neither is held apart in its own unit, and a set whose only file is a v1 file leaves the end its
  own unit. `Cgroups::driver` becomes `drivers: Vec<&'static str>`, and the body of
  `a_reap_from_another_unit_ends_what_the_driver_left_in_the_unit_it_recorded` becomes one
  function over the recorded files and the files the root and its child run in, run by
  `crate::test_cases!` with two rows: that name, both processes in `DRIVER`; and
  `a_reap_ends_what_each_earlier_driver_left_in_the_unit_it_recorded`, the root in `DRIVER` and the
  child in `EARLIER_DRIVER`, both recorded, expecting both ended and neither held apart. The live
  OS's test is the one THE REAP gives. In the commit that lands it, `hold` hands `recorded_cgroup`'s
  answer on as a set of one, which THE RECORD CARRIES THE SET replaces. This criterion OWNS
  `unit_named`, `held_apart`, `LiveOs`'s field, `beside` and `new`, `DRIVER_CGROUP`,
  `record_driver_cgroup`, `recorded_driver_cgroup`, `reap_authorized`'s hand-off, the docs THE REAP
  rewords, the `LiveOs` literal in `an_end_that_signalled_by_pid_says_why_in_its_report`,
  `Cgroups::drivers`, `EARLIER_DRIVER`, the table's rows, the two-row reap test and the live OS's
  test, in `crates/rigger-process/src/reap.rs`, and `hold`'s interim wrap in `src/cli/relaunch.rs`;
  the prune and the record are criteria THE PRUNE KEEPS LIVE UNITS's and THE RECORD CARRIES THE
  SET's, NOT this one's.
- [ ] a test proves THE PRUNE KEEPS LIVE UNITS: a `still_held_in` table over the `SESSION` and
  `DRIVER` files and the `run-r9.scope` file the held-apart table spells inline expects a recorded
  file kept where a live file names its unit, kept where a live file names a group under its unit
  (the unit's path and `/sub`), dropped where no live file's unit is its unit and where the one
  live entry is `None`, two recorded files of one unit kept once as the first, a file that names no
  unit (`0::/`) and a v1 file dropped, an empty set answered empty, and, beside an empty `live`, two
  units kept and a second file of one of them dropped. A second test hands `still_held` this
  process's own cgroup file (left out where `os_process::cgroup` reads none) and the file of a unit
  no process runs in, and expects the own file alone where `unit_named` names a unit for it and an
  empty set otherwise; it returns early where `os_process::pids` lists nothing. This criterion OWNS
  `still_held`, `still_held_in` and both tests, in `crates/rigger-process/src/reap.rs`; the reap
  and the record are criteria THE REAP READS A SET's and THE RECORD CARRIES THE SET's, NOT this
  one's.
- [ ] a test proves THE RECORD CARRIES THE SET: `DriverRecord::dead_drivers`'s attributes,
  `recorded_cgroups`, `KeptRecord::dead_drivers`, `hold`'s binding and `keep`'s write.
  `a_driver_reads_the_cgroup_the_driver_before_it_recorded` becomes
  `a_driver_reads_the_cgroups_the_drivers_before_it_recorded` over `recorded_cgroups`: its four
  rows keep their expectations, the last as a set of one, and it gains a record carrying two
  earlier drivers' files and no `cgroup`, answering both in order, and one carrying a `cgroup` and
  one earlier file, answering `cgroup` first. A new two-row table,
  `a_driver_keeps_the_earlier_drivers_units_a_process_still_runs_in`, holds a lock whose record
  carries this process's own cgroup file in `dead_drivers` and, in `cgroup`, the file of a unit no
  process runs in (row one), or the own file in `cgroup` and that file in `dead_drivers` (row two).
  Each row expects `kept.dead_drivers` to equal `reap::still_held` of the own file alone, and after
  `keep` the written record's `dead_drivers` to equal it too; it returns early where
  `os_process::cgroup` reads no file for this process.
  `a_kept_record_holds_the_cgroup_the_driver_runs_in` also expects the text `keep` wrote over a
  fresh lock to hold no `dead_drivers` key. This criterion OWNS the field, `recorded_cgroups`,
  `hold`'s binding and its hand-off, `KeptRecord::dead_drivers`, `keep`'s write, the docs THE RECORD
  gives, the field in each `DriverRecord` literal of `src/cli/relaunch.rs`'s tests, the `left`
  fixture and those tests; the reap and the prune are criteria THE REAP READS A SET's and THE PRUNE
  KEEPS LIVE UNITS's, NOT this one's.

## Notes

**Corners:**

- A record a check empties on one of `revive`'s five clearing paths (a record that does not parse
  or whose directory moved, a relaunch stamp past its grace, a death inside `BACKOFF`, a binary
  that is gone, a launch that failed) empties its set with it: the next driver reads no record,
  and its reaps name why in the suffix, as now.
- A clean end (`KeptRecord`'s `Drop`) and a start refused between `hold` and `keep` empty the
  record, its set with it, with the same reading.
- A driver that dies between `hold` and `keep` leaves the earlier record, so the next driver reads
  the earlier set without this driver's file; accepted as now, since that window starts no unit.
- An older binary reads a newer record without the field and writes, or stamps, a record without
  it, so the driver after it reads one unit, as now.
- A reap ends only processes rooted under its base (`scan_with_starttime`): the set changes which of
  those it ends, never which it finds.
- A recorded file keeps the line end `os_process::cgroup` read with it; `unified_path` reads lines,
  so a file with it and one without compare alike.
- The prune runs once per driver start, where the record names a cgroup file, its own or a dead
  driver's. A unit that empties after it stays in this driver's set and is pruned by the next.
- A unit name a later boot reuses is read as the dead driver's, as now for the one recorded file.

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
