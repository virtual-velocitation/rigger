# 310: The check-in runs its gates first

## Goal

When the last piece of a run is in, the run's check-in closes it: it fixes the notes the run's
review left, proves the merged tree green and writes the run's closing account. Today it does
that as a whole piece of work, with a builder, a test author, every gate and the full review
panel, even when the merged tree is already green and there is nothing to fix. Measured by the
Max seat on the four runs of 28 Dec 2026 (specs 209 to 212), that costs about 27 minutes a run.
The check-in proves the merged tree first and starts only the work that proof and the notes call
for.

## What exists today

- A check-in is a stage that needs the fan-out implement template (`is_check_in`,
  `crates/rigger-domain/src/config.rs:2090`). This project declares one at
  `.rigger/workflow.yml:272`, with seven gates (`:277`), and `rigger setup` writes one into a new
  project (`src/cli/setup.rs:2194`).
- It runs on the path every piece runs on (`run_single_stage`,
  `crates/rigger-conductor/src/conductor.rs:5320`), in this order: its builder
  (`conductor.rs:5626`), its test author (`conductor.rs:5888`), a commit of the attempt
  (`conductor.rs:6035`), its gates (`conductor.rs:6037`), its review where the gates are green
  (`conductor.rs:6103`), every gate again at the integrate door (`conductor.rs:6199`), then the
  landing.
- The builder starts whenever the stage names an agent (`conductor.rs:5626`), notes or no
  notes. Its prompt carries the notes the run's review upheld (`conductor.rs:5646`; the text at
  `crates/rigger-conductor/src/prompt_surface.rs:113`) and the ask for the closing account
  (`prompt_surface.rs:156`).
- The run's notes are every finding an adjudicator upheld on a piece that integrated
  (`run_notes`, `crates/rigger-domain/src/review.rs:762`).
- The gates run one after another (`crates/rigger-conductor/src/conductor/gates.rs:428`). A
  gate's green is recorded under its command and the commit it judged (`conductor.rs:566`), and
  a gate asked again for that command and commit by the same driver is answered from the record
  and does not run (`gates.rs:86`).
- Its first review round reads the whole run, from the run's recorded base
  (`crates/rigger-conductor/src/conductor/review.rs:293`), with the panel of
  `.rigger/workflow.yml:79`: two lenses, an adversary and an adjudicator. A stage may declare a
  panel of its own (`config.rs:1063`) and cannot turn review off.
- Spec 218 made the check-in owe the run's closing account (`closes_its_run`,
  `crates/rigger-domain/src/run/accounts.rs:187`). Its writer records it, its hand-back is
  refused without it, and the adjudicator of its review is who checked it
  (`accounts.rs:456`).
- `a_run_with_no_upheld_note_runs_its_checkin_stage_as_before`
  (`crates/rigger-conductor/src/conductor/tests.rs:3327`) pins the agents a check-in starts
  today. The handbook and the agents' own instructions say the check-in fixes the notes "once,
  before its gates" (`crates/rigger-domain/src/instructions/working-discipline.md:145`).

## Constraints

- Every run with a check-in still ends with a closing account that the check-in's writer wrote
  and its review checked, as spec 218 says. A hand-back without it is refused as today, and a
  review's refusal of the account holds the check-in back in every round, whatever else that
  round says.
- A check-in ends only with every one of its gates green on the run branch's tip as the
  check-in leaves it, and with its review's approval. Where that tip is not the commit the gates
  judged, the gates run on it, also where the check-in lands no change of its own.
- A gate is answered by its command and commit only from a green the same driver recorded. A
  gate that was red before the writer runs again after the hand-back.
- The gates run before the writer once, when the last piece comes in. An attempt after a failed
  one starts with its writer, who is answering that failure, as today.
- A driver started again before the check-in's writer was requested runs the first gates
  again. One started again after a hand-back replays what that attempt recorded, as it does for
  any piece today.
- A check-in is built by one writer, whatever racing width the workflow sets.
- A piece that is not a check-in works in the order it works in today.
- The check-in's bound on attempts counts its writer's attempts, as today.
- A note is fixed at most once, by the check-in, as today.
- A workflow that declares no review panel for its check-in has it reviewed by the panel it is
  reviewed by today.
- No new kind of record is added.

## Done when

- [ ] When a run's last piece is in, its check-in runs its gates on the merged tree before any
  agent of the check-in starts, and `rigger status` shows the check-in in its checks. The writer
  that starts next is handed the name and the output of each gate that was red, beside the run's
  notes and the ask for the closing account. The handbook and the agents' instructions say the
  order the check-in now works in.
- [ ] Where the check-in's writer hands back the tree the gates last judged, no test author
  starts, and a gate that judged that tree green is not run again: its verdict stands for the
  review and for the landing. A gate that was red on that tree runs again, and while it is red
  the attempt fails as a red gate fails one today. Where the writer changed a file, the test
  author and every gate follow as they do today.
- [ ] This project's check-in, and the one `rigger setup` writes into a new project, is reviewed
  by one reviewer. Its first round is given the whole run and the run's closing account, and a
  later round is given what a later round is given today. The record still says who checked the
  account.

## Out

- Starting the review while the gates still run.
- Running gates side by side.
- Answering a gate from a green that an earlier driver process recorded.
- A closing account that no agent writes.
- How any piece other than the check-in is built, checked or reviewed.
