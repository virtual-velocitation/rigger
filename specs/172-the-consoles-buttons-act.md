# 172 - The console's buttons act

## Goal

The dock and the Fleet inbox draw a button for each remedy (specs 175 and 192), each `disabled` with
its command as its title, so a person who sees what to do has to leave the page to do it. The dash's
action paths know their owner by a token (spec 195), and there is no action behind them.

This spec makes the ten buttons of THE GUARDED ACTIONS' table act. It makes exactly these true, and
nothing else:

1. Six perform what a rigger verb or a recorded release line performs, in the project the entry
   belongs to, and only after a confirmation that shows it: Resume unit, Emit scope decision,
   Release, Resume run, `Push pr/ head` and `Open PR`.
2. Four open what they read: Check liveness, Run finding audit, Read the lesson and Amend spec.
3. Each of the six is behind spec 195's check, and no value from a request reaches a shell or an
   option of a command.

OUT: the token, its link and its check (spec 195); stopping a run or a spawn, and any signal to a
process; any git write but the recorded push; editing a spec from the page; which buttons an entry
carries (spec 175). The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 196, 97, 192, 195, 172, 98, 177,
178, 182, 179.

**RELIES ON.**

| Spec | What spec 172 relies on | What spec 172 changes in it |
|---|---|---|
| 168 | `run_branch_at(repo, events)` | nothing |
| 175 | THE REMEDIES, `ledger::remedy_of`, `ledger::resume_command`, the dock's buttons, the files of a unit's latest round, the condition of its release-ready entry | the buttons lose `disabled` |
| 192 | the Fleet inbox's buttons | the same |
| 196, 97 | the page's instance, `read_retained`; the `ItemLanded` record | nothing |
| 195 | the check of a POST to an action path, the tab's token and its header, the line of a tab with none, that nothing a verb prints holds a token | the check's path table gains six |
| 96 | the finding audit under the Courtroom's board | nothing |
| 194 | the read of a file from a commit in its file form | that read gains a second caller |
| 185 | `CodeSource`, `GET /api/code` | the route gains the `spec` form |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | its reads are methods of 1's interface |
| 3 | 1, 2 | the page posts to 1's routes and reads 2's answers |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `cmd_resume_unit`, `cmd_release`, `cmd_emit`, `cmd_status` | `src/cli/run.rs`, `hold.rs`, `graph.rs`, `observe.rs` | the verbs an action runs, unchanged |
| `check_point`, `relaunch_a_dead_driver` | `src/cli/relaunch.rs`, called by `main` | the relaunch check that `release`, `resume-unit` and a plain `rigger status` make as they end |
| `DriverRecord::by_hand` | `src/cli/relaunch.rs` | the command line of a kept driver |
| `RunState::release_ready`, `ReleaseReady::pr_command` | `crates/rigger-domain/src/ledger.rs` | the two recorded lines |
| `subprocess::command_in`, `subprocess::git_in` | `crates/rigger-process/src/subprocess.rs` | a program run in a directory from a list of arguments; git's form drops the variables that name another repository |
| `mcpserver::peers_json` over `Sidecar::read`, which `cmd_peers` calls | `mcpserver.rs`, `crates/rigger-driver/src/sidecar.rs` | the records of `rigger peers` |

**THE GUARDED ACTIONS, decided.** A click on a button that writes or launches opens a confirmation
that shows the exact command it runs, every argument filled in, with `Run` and `Cancel`. Nothing is
performed before `Run`. After it the page toasts the answer, and the stream or the next `attention`
frame shows what was recorded. A button that reads opens its panel or view at once and writes
nothing.

Every button acts by its entry alone, the same in the dock and in the inbox: what it needs is on the
entry, its project's instance among it, and each POST and each GET it sends names that instance. An
entry's buttons are `disabled` while an action of that entry runs and enabled again when its POST
answers, whatever the answer; whether an action may run now is the route's to say, and its refusal
is toasted.

| Button | The confirmation or panel | What it performs |
|---|---|---|
| Resume unit | `rigger resume-unit <unit> --attempts <n>`, n a field that starts at 1, and THE KEPT DRIVER | `POST /api/actions/resume-unit` `{run, unit, attempts}`: that verb |
| Emit scope decision | a form of id, summary, governs and supersedes, over the `rigger emit DecisionMade '<json>'` they make, `Run` `disabled` while the id or the summary is empty | `POST /api/actions/ruling` `{run, id, summary, governs, supersedes}`: that verb |
| Release | `rigger release`, and THE KEPT DRIVER | `POST /api/actions/release` `{run}`: that verb |
| Resume run | the title, the entry's resume command; its confirmation offers `Run`, with THE KEPT DRIVER, only when that command is `rigger run <spec> --adopt <run>` alone and a record is kept, since a kept driver starts with those arguments and no other; else it shows the title to run by hand and no `Run` | `POST /api/actions/relaunch` `{run}`: `rigger status`, whose own check relaunches a dead driver |
| Push pr/ head | the first line of `pr_command` | `POST /api/actions/push` `{run}` (THE RELEASE LINES) |
| Open PR | the second line with its title and its body, two fields | `POST /api/actions/open-pr` `{run, title, body}` (THE RELEASE LINES) |
| Check liveness | a panel: the in-flight agents, the age of each beat and the run's blockers, at the head whatever the scrub position | `GET /api/state`, which holds what `rigger status --json` prints and the blockers |
| Run finding audit | the Courtroom on the entry's unit, its audit in view; for an entry of another project the page loads at that instance with that link, as a card's `Open console` does | none: spec 96's view |
| Read the lesson | a panel: the escalation text and the unit's lessons, then the peers | `GET /api/console/lesson?unit=<id>` (THE LESSON) |
| Amend spec | a panel: the entry's text, the steps `amend it, critique it, relaunch`, and the run's spec, read-only | `GET /api/code?spec` (THE SPEC FORM) |

THE KEPT DRIVER is the line `GET /api/console/driver-line` answers, the arguments of the record in
the project's step lock after `rigger`, or `no driver record kept`, under the words `and starts this
driver when none holds the run`. The six are `disabled` in a tab that holds no token (spec 195) and,
in the dock, below the head, since each acts on the run as it is now.

**AN ACTION RUNS ITS VERB, decided.** The dash writes no store and starts no driver. An action is
one short process: the running `rigger` executable with the verb's arguments, through `command_in`
in the root of the project `?instance=` names, its input closed. So the verb's own locks, refusals,
events and heartbeat are the ones a terminal gets, and a driver it relaunches is no child of the
dash, which may end with its run. Its environment is the dash's without the variables that would
make it an agent's (`SPAWN_ENV`, `STORE_FENCE_ENV`, `GATE_SOCKET_ENV`), and, for a project other
than the dash's own, without `KURRENTDB_CONN`, so each project's own configuration names its store,
as an attached read does. The answer is what the verb printed and its exit status, neither of which
holds a token, since no verb prints one (spec 195). An action ends when its own process exits,
whoever still holds its output: that output goes to a file the dash makes for it in the system's
temporary directory, read at the exit and then removed, never to a pipe a relaunched driver or a
hook's child could hold open; and the project's one action ends with it. The agents' token is in no
child's environment, so a driver that ran on it is not relaunched here, and the verb's answer says
so.

The dash defines `Actions` (`dash.rs`), implemented at the composition root
(`src/cli/dashboard.rs`): one method that runs a verb or a release line in a root, and the two reads
criterion 2 adds. A POST the check of spec 195 lets through is refused, with no process:
- 404 `no registered project is named <id>` for an `instance` no kept entry has, and spec 196's
  refusal for one whose root is gone;
- 400 unless its object has that route's fields alone, each of its type;
- 409 `the run has changed` unless `run` is the project's current run, so a confirmation acts on the
  run it showed;
- 400 for a `unit` the run's log does not name, an `attempts` that is no whole number from 1 to 100,
  and a ruling with an empty id or summary. The unit, the number and the ruling, one JSON object the
  route builds, are each one argument of the process and never text a shell reads.

An action runs on the thread its POST is answered on, so a push that waits on a network holds no
other request. One runs at a time in a project, known by its canonical root: a second answers 409
`<action> is still running`. Two dashes meet only the locks two terminals meet. Nothing ends one
early, the dash sending no signal to a process.

**THE RELEASE LINES, decided.** The route takes the run and its events from one `provider` call for
the project and refuses, running nothing: `the run is not release-ready` when `release_ready` over
the branch `run_branch_at` answers and the base spec 175's entry reads does not answer; `a deferred
gate has not passed: <gate>` while `deferred_owed` answers one; `the run's work is on its base` when
the log holds the run's `ItemLanded` record (spec 97); and `no branch <name> in this repository`
when it holds none of that name. It then runs, with no shell:
- push: the first line's arguments through `git_in`, with `GIT_TERMINAL_PROMPT=0`;
- open: the second line's through `command_in`, and `--title=<title>` and `--body=<body>` after
  them, each one argument, since `gh` run with no terminal refuses a pull request that names
  neither. The fields start as the first heading of the run's spec, by THE SPEC FORM, and the spec's
  path; an empty title answers 400. The line `rigger status` prints is unchanged.

A program that asks on a window of its own, an ssh agent, holds that project's one action until it
is answered. The answer is the exit status and what the program wrote.

**THE LESSON, decided.** The route answers, for a unit the run's log names and 400 for any other:
the entry's own detail; the `cause`, `review_reason`, `refusal`, `gate_evidence` and `required` of
the unit's latest `UnitFailed`; each `LessonLearned` of the run whose id is `lesson-<unit>-` and
eight hex digits, the form `emit_lesson` records, latest first; the files of its latest round, by
spec 175's rule, with the line `rigger peers <file> ...` over them; and what `peers_json` answers
for those files, read at the project's root through `Actions`, or, with no file, `its latest round
names no file` and no record. The files come from the log and never from the request.

**THE SPEC FORM, decided.** `GET /api/code?spec` answers the whole text of the run's spec, `{path,
commit, text}`: the path `RunStarted.spec` holds, taken from the project's root when it is absolute
and under it, its `.` and `..` resolved first, at the tip of the branch `run_branch_at` answers,
through the read of spec 194's file form with its rules on a commit, a component and a text. Nothing
in the request names a path. A run with no spec answers 404 `the run has no spec`, a path outside
the root 404 `the run's spec is not in this repository`, and a file the branch does not hold spec
194's 404.

**CONSTRAINTS WALK, decided.**
- empty: a unit with no lesson shows its escalation text and `no lessons recorded for <unit>`; an
  entry with no button offers none.
- repeated: after a push that left its entry standing, `Open PR` on it acts at once; a second click
  while a confirmation is open opens nothing, and `Run` is `disabled` once clicked; a ruling under
  an id the log holds is recorded again and the later one stands, as `rigger emit` leaves it; a
  second push shows git's own answer; a unit already resumed answers the verb's refusal.
- reverted: a run a later `RunStarted` replaced between the click and `Run` answers 409.
- DROPPED: a project whose store cannot be read has an entry with no button; a unit a re-plan
  dropped answers the verb's own refusal; a run whose item `rigger reset --runs` deleted is landed
  and pushes nothing.
- concurrent: two pages of one dash acting in one project get one action and one 409; actions in two
  projects run side by side; a dash's token acts on every project it shows, being its owner's.
- crash-resume: a dash that ends with its run takes a verb or a push still running with it, as a
  closed terminal would, and a driver already relaunched lives on; a driver, an ssh helper or a
  hook's child that outlives the verb and still holds its output delays neither the answer nor the
  next action; an answer lost still shows as what the stream then holds.
- cold start: the six are drawn `disabled` until the check has answered for the tab's token; a page
  on a store that cannot be read has its buttons all the same.
- existing data: a run recorded before the escalation carried its text shows the unit's latest
  failure alone; `gh` or `git` missing from the path answers the error of starting it.

**DOCUMENT EDITS, decided.** Criterion 1 rewrites docs/architecture-addendum-mission-control.md
section 7 to THE GUARDED ACTIONS, section 5's `/api/actions/*` lines to the six routes, and section
9's write bullet and Invariant 4 to the same set, keeping no stop and no signal; and adds this
spec's row to the Delivery table. It also corrects each text that calls the dash read-only: the
served line and the 405's words in `dash.rs` with its module doc and `route`'s, the usage entry in
`src/main.rs`, `docs/architecture.md` and `src/cli/setup.rs`. Criterion 2 adds the three read routes
to section 5, and criterion 3 strikes its sentence that the console does not read `/api/state`.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Every write is a verb's own process or a recorded release line, started through `Actions`. No
  process is stopped or signalled.
- The served page holds no fold, and inserts every string an answer holds as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves AN ACTION RUNS ITS VERB and THE RELEASE LINES: over two fixture projects, one
  attached and on a store of its own while the dash's environment names another, each of the four
  verb routes records in that project's store what its verb records there and answers its text, a
  refusal among them, and a driver a relaunch starts outlives the dash, a child that holds the
  verb's output past its exit delaying no answer and no second action; `push` leaves
  `pr/<stem>-<run>` on a bare remote and `open-pr` hands a `gh` stub the second line's arguments and
  a title and a body that open with `--`; a run not release-ready, one with a deferred gate owed,
  one whose work is on its base and one with no branch each refuse and run nothing; an unknown
  project, another run's id, an unknown unit, `--help` as a unit, `attempts` of 0 and 101, a POST
  with no token to each of the six and a body with a field too many or one of a wrong type each get
  their status and start no process; a GET is answered while an action waits, and a second action
  there gets 409. This criterion OWNS the six action routes and `Actions`' first method.
- [ ] a test proves THE LESSON, THE SPEC FORM and THE KEPT DRIVER: over a log the conductor's own
  `emit_lesson` wrote, the lesson route answers the text, the failure, the lessons of `u1` and none
  of `u1-b`, the files and the records `rigger peers` prints for them there, none for a unit whose
  round names no file, and 400 for a unit the run does not name; the spec form answers the file at
  the branch's tip while the checkout holds another text, a path recorded as `./specs/x.md` among
  them, and its 404s for no spec, a path outside the root, `../x` and a file the branch lacks; and
  the driver line answers the kept record's and the text of none. This criterion OWNS the three read
  routes and `Actions`' two reads.
- [ ] a test proves THE GUARDED ACTIONS on the page: under node every button of the table is drawn
  enabled in the dock and the inbox of a tab that holds the token, and the six `disabled` below the
  head; in one that holds none the six are `disabled` and the four act, and a 403 to an action
  brings that back; each of the six opens its confirmation with its command filled in, Resume run
  with no `Run` for a done run that owes a deferred gate, for one with a unit in review, for a
  changed definition and with no record kept, sends nothing until `Run`, posts once, to the entry's
  project with the run it showed, and toasts the answer, its entry's buttons `disabled` until then
  and enabled after, with no new frame; each of the four opens its panel or view, for an entry of
  another project over that project's answers and for the audit at its address, and posts nothing;
  and a lesson, a spec and a program's output holding `<img src=x onerror=alert(1)>` are text. This
  criterion OWNS the confirmations, the panels and the buttons' enabled state.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `a_post_over_a_real_socket_is_refused_without_touching_the_store`, `the_graph_route_is_read_only_a_non_get_is_405` | `crates/rigger-dash/src/dash.rs` | keep: neither path is an action path; the first hands an `Actions` that fails when called |
| `no_mutating_endpoint_exists` | `crates/rigger-dash/src/dash.rs` | criterion 1: `route` itself answers no write |
| the test of the served line | same | criterion 1: it loses `read-only` |
| the tests of `resume-unit`, `release`, `emit` and the relaunch check | `tests/escalation_resume_periphery.rs`, `src/cli/` | keep: no verb changes |
| specs 175's and 192's tests that a button is `disabled` | where those specs put them | criterion 3: read `disabled` in a tab with no token |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 1: hands an `Actions` that fails when called |

## Before launch (operator)

1. Specs 194 and 195 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
