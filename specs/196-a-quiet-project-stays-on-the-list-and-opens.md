# 196 - A quiet project stays on the list and opens

## Goal

The dash is one server for the machine: `/api/instances` lists the projects whose last heartbeat is
within 15 minutes (`registry::DEFAULT_IDLE_MS`), and `?instance=<id>` serves any of those
(`serve_on`, `instance_views`, `crates/rigger-dash/src/dash.rs`). So a finished run is soon on no
list and opens from none. The console uses neither: it shows the one project it was started in, and
its project selector holds one fixed name. And nothing a person starts today deletes an entry, since
the one reader that does, `read_live`, is called by the watcher of a `--reap-on-idle` dash alone, so
the registry's files only grow.

This spec makes exactly these true, and nothing else:

1. A project's entry is kept for two days after its last heartbeat and then deleted; what live means
   stays as it is.
2. `?instance=<id>` opens any kept project as its configuration reads it now, and one whose
   directory is gone is refused with that reason.
3. The console names the project it shows, says when it is quiet, and opens any listed one, on a
   page whose own store cannot be read too.

OUT: the Fleet view and its cards (spec 97); what needs a person across the projects (192); a
project on another machine; a run whose store `--conn` or `KURRENTDB_CONN` chose and its project's
configuration does not, whose project opens as that configuration reads, as today; the earlier store
of a project that moved to another; a root on a dead mount stopping the watcher of a
`--reap-on-idle` dash, which reads each root it knows with no limit, as today and now for the two
days its entry is kept; any change to which entries `/api/instances` lists. The visual contract is
the planned side of `docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 198, 196, 97, 192, 195,
172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 196 relies on | What spec 196 changes in it |
|---|---|---|
| 183 | the header and its selector, `STATE`, `beginRun`, `FRAMES`, the link's view and position | each fetch and the stream carry the instance; the function that fills the page from a snapshot gains a caller |
| 175, 193 | the `{age}` part of `window.rigger.words`; the page's `base` in `STATE.run` | nothing |
| 198 | the one function every read of a project goes through, with its 5 s; what a route answers for a read's error | nothing |
| 176 | the `heartbeat` row, the snapshot's 500 and its repeated fetch, an attached instance's read answering its error | that 500 and the `heartbeat` frame carry this spec's three values, and a stream sends one `heartbeat` as it opens |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the attach, moved onto 1's reader, gains its rules |
| 3 | 1, 2 | the page lists 1's entries and opens them by 2's attach |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `read_live`, `read_live_no_prune`, `read_all`; `write`, a temporary file renamed over the entry | `crates/rigger-store-sqlite/src/registry.rs` | the readers, and why a reader needs no lock: an entry is whole or absent |
| `dash_resolve_attach`, `dash_attach_run`, `store_selection_at` | `src/cli/dashboard.rs`, `src/cli/mod.rs` | how an id becomes a project's stores |
| the run `provider`, `Fn + Send + Sync` in an `Arc` | `serve_on`, `handle_conn`, `dash.rs` | the one read of a run's store that every route and the stream make |
| `watch_and_self_reap_on_idle`, whose tick learns every root by `read_all` before it calls `read_live` | `src/cli/dashboard.rs` | the deletion of a dash that has a watcher |

**THE LIST, decided.** An entry is live while its heartbeat is within `DEFAULT_IDLE_MS`, as today,
and kept while it is within `registry::RETENTION_MS`, two days. `read_live` answers what it answers
now and deletes an entry past the second bound alone, or past the window its caller gives when that
is longer. A dash with no watcher calls it once as it starts to serve, its answer unused, so the
files of projects long gone go. A `--reap-on-idle` dash makes no such call: its watcher deletes at
each tick, after that tick's `read_all`, so it knows an old entry's root before the entry goes. One
new reader, `read_retained(dir, now_ms)`, answers every kept entry from the entry files alone,
touching no project's directory, each with its name and whether it is live, ordered by name, root,
then newest first. The heartbeat tells the two bounds apart, so the entry gains no field. The change
that adds the reader moves `dash_resolve_attach`'s search onto it.

A project's name is the last component of its root. `Instance.project` is no name: it is the
identity that scopes the streams, a hash or a random id in every project `rigger setup` made, and it
is shown nowhere here.

Whether a root stands, and its canonical form, are read for the list through spec 198's function, a
kind of read of its own with each root its instance, so side by side and one out for a root; each is
waited for 1 s. A root that has not answered counts as standing under its recorded path, since
nothing says it is gone, and opening it is refused as spec 198 refuses any read.

The listed projects are the kept entries whose root stands, the newest of each root made canonical,
so a project with two entries is listed once; the dash's own project comes before them when none of
them has its root, which the dash makes canonical once, as it starts.

**THE ATTACH, decided.** An id names a project, which is its root. The search matches it over
`read_retained` alone and answers the newest kept entry of the root it finds, so every id of one
root opens one project. The first row that holds answers, live or not alike:

| The id's root | It is |
|---|---|
| none, no kept entry having the id | the empty state, as today |
| is gone | refused, `the project's directory <root> is gone` |
| is the dash's own, both made canonical | read as a request with no id is |
| any other | read at that root, as its own configuration selects now |

Everything served for an id is its root's now: the run from the store its configuration selects at
that read, the graph and the progress from its own files, as today. So `dash_attach_run` does for
each entry what it does for a `Shared` one, `store_selection_at` with no flag and no environment,
and its match on the entry's store goes. The root is tested inside the read that needs it (spec
198), and a refusal is the error of every read made for that id, which each route answers as spec
198 says.

**THE PAGE'S PROJECT, decided.** It is `?instance=<id>` of the page's own address, the dash's own
project with none. One function of the shell adds the id to every fetch and to the stream's address,
each value encoded. An id no kept entry has is a project whose id and name are that id, with no root
and no heartbeat.

The console's snapshot, its 200 and its 500, and every `heartbeat` frame, one of which a stream
sends as it opens, after its null `store` frame (spec 176) and before any `event`, carry `{now_ms,
project, projects}`: the served project's name; its root, as its entry records it or, with no id,
the dash's own made canonical; its registry id, that of its root's listed entry when it has one, or
none; and whether it is live and its heartbeat's second, by its root's newest kept entry, or null
with none; and the same of each listed one. The dash's own project with no entry, as when a run
could not register, is live on its own page while the latest supervisor beat (spec 173) of the run
that request has read, a stream's latest poll, is within the idle window, that beat its heartbeat.
Where that run holds no beat or could not be read, and on another project's page, which reads no
store for it, it is not live, its heartbeat null, and the answer stands. So the list takes the
registry's entries and the roots' check, and no other read of a project. `serve_on` takes a provider
of the two lists. The 500's body is JSON, `error` beside the three, and the page reads `error` where
spec 176 reads the body. The page keeps the root its latest snapshot named. A `heartbeat` whose
`project.root` differs, one of the two being none included, comes from another project's dash that
took the address, or tells of a project that left the list or came back: before it draws anything of
it the page closes its stream, then empties the run it holds, by `beginRun` and by `fold_reset` with
no events, and only then fills again through the one function that fills it from a snapshot (spec
183), which opens the stream anew. While that fill is out, its repeats after a failure included, a
further `heartbeat` starts no second. So no event of one project is folded into another's run.

The page keeps the latest of the three outside `STATE.run`, since they are no run's, and draws the
header from each, and the selector when its options differ, so one that is open is not closed under
a person. So a project that goes quiet or is started again says so on an open page within a
heartbeat, and a page on a store that cannot be read can still leave it.

The header's selector lists `projects` by name, with the root for two of one name, and the page's
own first when its id is not among theirs. One not live reads `<name> · quiet for <age>`, and one
with no heartbeat `<name> · not running`. Choosing one loads the page at its address with the view
kept and no position or selection. The header line reads `run <short id> · spec <stem> · base
<base>`, the first two from the `RunStarted` the session holds and the base from `STATE.run`, a part
with no value left out, so a run that begins on an open page is the one named; with no run, the
sentence it has now; after a snapshot that failed, its error; and for an id no entry has, `<id> is
no longer listed on this machine`. It ends in ` · quiet for <age>` or ` · not running` by the
selector's rule.

**CONSTRAINTS WALK, decided.**
- empty: with no registry the page's own project is the one in the selector, ` · not running`.
- cold start: the selector and the header draw from the first snapshot, whether it holds a run or an
  error.
- repeated: a second dash that starts finds nothing the first should have deleted.
- concurrent: a heartbeat written while another process deletes that entry as past two days may go
  with it, and the project's next heartbeat writes it again.
- reverted: an entry past the idle window is live again at its next heartbeat.
- DROPPED: a project past the two days leaves the list, and a page open on it by its id is filled
  again as the empty state, named by its id in the selector; one whose root is gone leaves the list,
  and its page reads the refusal.
- crash-resume: a dash that restarts reads the registry again. A page whose address another
  project's dash has taken is filled with that project when it names no id, and stays on its own
  when it names one that is still kept.
- existing data: an entry an older binary wrote is kept by the same rule, and one written before its
  project moved to another store opens the project as it is now; an older binary's watcher still
  deletes at 15 minutes.

**DOCUMENT EDITS, decided.** Criterion 1 rewrites section 7 of docs/architecture.md, the module doc
of `registry.rs` and that of `watch_and_self_reap_on_idle`, and the docs of `should_reap_singleton`,
`DEFAULT_IDLE_MS`, `read_live` and `read_live_no_prune`, which say an entry past the idle window is
deleted; with the doc of `dash_resolve_attach` on which entries it searches; criterion 2 that doc's
rules and `dash_attach_run`'s on the two kinds of entry; and criterion 3 adds the three values to
section 5 of docs/architecture-addendum-mission-control.md, the selector and the header line to its
section 6, and this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; no new route or frame.
- Read-only over every repository and store: a read creates no store and appends no event. What this
  spec writes is the deletion of a registry entry past two days, beside the dead writers' `.tmp`
  files `read_live` removes today.
- The served page holds no fold, and inserts every string an answer holds as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE LIST: over a registry with a fresh entry, one an hour old, one of three
  days, one whose root is gone and two of one root, a dash that starts to serve deletes the third's
  file and no other, a second start none; `read_live` and `/api/instances` answer the live ones
  alone; and `read_retained` answers every other in its order, each with its name, the hour-old one
  not live, and the one whose root is gone among them; a quiet id attaches; a `--reap-on-idle` dash
  deletes nothing before its watcher's first tick; and an entry of three days stays under a window
  of four. This criterion OWNS `RETENTION_MS`, `read_retained`, the attach's search and the
  deletion.
- [ ] a test proves THE ATTACH over a real socket: a fresh id and a quiet one each open their root's
  run and graph; two ids of one root, a `Local` entry and a newer `Shared` one, answer alike, its
  local run while its configuration names no server and, once it names one that does not answer,
  that read's error and nothing of the local run; the gone root, fresh and quiet, answers 500 with
  its text on `/api/state` and the snapshot, gives the graph its unread label and makes no file; an
  entry of the dash's own root answers what a request with no id does, the dash's environment
  choosing the store of both; an unknown id answers the empty state; and while one entry's root
  never answers, another id opens at once. This criterion OWNS the attach's rules.
- [ ] a test proves THE PAGE'S PROJECT: under node each fetch and the stream carry the address's
  instance; the selector lists the projects, on a snapshot that fails too, with the root for two of
  one name; a page by an older entry's id shows its root's one option chosen; choosing one loads its
  address; on another project's page the dash's own with no entry is listed not running and its run
  provider never called, and on its own page, live by its run's beat, it is not running once that
  run cannot be read, the 500 still holding the three; a root that never answers is listed, and
  delays a snapshot and a `heartbeat` by 1 s at most; a stream's first `heartbeat` comes before its
  events, and one with another root closes the stream, empties the run and the core's session and
  fills once from a snapshot, a second such `heartbeat` and an `event` that follow it, the snapshot
  failing twice, changing nothing, on a page with no id and on one whose id is gone, while the same
  root fills nothing; the header line reads its run, a second one after a `RunStarted`, that a quiet
  project is quiet and one with no entry is not running, and a `heartbeat` that says the project is
  live again takes that away; and a project named `<img src=x onerror=alert(1)>` is text. This
  criterion OWNS the three values and their provider, which projects are listed and the check of
  their roots, the 500's body, the selector, the header line, the page's instance and the root it
  keeps.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

Unchanged readers of the registry, and what each does with an entry that is kept and not live:

| Reader | With such an entry |
|---|---|
| `instances_provider`, `/api/instances`, the old page's chips (`read_live_no_prune`) | not listed |
| the watcher's `read_live` (`watch_and_self_reap_on_idle`) | not counted live, so it keeps no dash serving |
| the watcher's `read_all`, its set of known roots | reads its root as today, with no limit; only a fresh agent marker under it counts |
| `live_driver_registrations`, the live-writer check of `rigger reset` (`src/cli/hygiene.rs`) | left out |
| `registry::write`, reading the entry it replaces | carries the old driver stamp on, which `driver_live` reads as stale |

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `dash_landing_filters_stale_instances_without_pruning_and_pins_the_wire_contract` | `tests/cli.rs` | criterion 1: its stale entry is still not listed and its file stays; its id now attaches |
| `dash_attach_to_shared_instance_never_creates_a_store_under_its_root`, `dash_attach_to_shared_instance_reads_its_own_store_not_the_dash_process_kurrentdb_conn` | `tests/cli.rs` | keep: neither root's configuration names a server, so each reads its local store |
| the tests of `read_live` and its prune | `crates/rigger-store-sqlite/src/registry.rs`, `tests/registry_periphery.rs` | criterion 1: an entry between the two bounds is not answered and not deleted |
| `a_landing_poll_racing_the_watchers_first_tick_does_not_erase_a_foreign_projects_only_route_into_known_roots`, `a_reap_on_idle_singleton_survives_a_foreign_agent_liveness_marker_whose_own_registry_entry_was_already_stale_before_the_watchers_first_poll` | `tests/cli.rs` | keep unchanged: their dash has a watcher |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 3: hands a provider of two empty lists |
| the tests that take the next frame after connecting | `tests/dash_console_stream_periphery.rs` | criterion 3: read past the opening `heartbeat`, their assertions unchanged |
| the tests of the snapshot's fields and of the `heartbeat` frame | `crates/rigger-dash/src/dash.rs`, `tests/dash_console_stream_periphery.rs` | criterion 3: gain the three values |

## Before launch (operator)

1. Spec 198 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
