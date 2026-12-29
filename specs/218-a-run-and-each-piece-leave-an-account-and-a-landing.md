# 218: A run and each piece of it leave an account, and a landing is on record

## Goal

A person who asks what a run did has the diff and the agents' sessions, and nothing written for
them. The record does not hold what a piece of work changed in plain words, what a run delivered
of its goal, or whether a run's work reached the main line and when. Every piece leaves an
account as part of its work, every run a closing account that someone other than its writer
checked, and the record says when a run's work was found on the main line. The console's "What
happened?" views read these; the wording they follow is `docs/design/console-intent.md`.

## What exists today

- A finished piece appends `UnitIntegrated` with its id and commit and nothing else
  (`crates/rigger-conductor/src/conductor.rs:6155`). Its writer's last message is free text in
  `SpawnResult.output` (`crates/rigger-domain/src/spawn.rs:896`), and its progress lines are kept
  only beside the clone, never on the record (`crates/rigger-domain/src/progress.rs:8`).
- A review's outcome is a `UnitStatus` of `reviewed` for each attempt
  (`crates/rigger-conductor/src/conductor/review.rs:675`).
- No record marks the end of a run. Done is worked out from the pieces
  (`crates/rigger-domain/src/ledger.rs:1153`), and the check-in stage leaves no summary.
- What a run set out to do is in `RunStarted.criteria`, and which piece serves which criterion in
  `UnitProposed.coverage` (`crates/rigger-domain/src/run.rs:105`,
  `crates/rigger-conductor/src/conductor.rs:3003`). Nothing says a criterion was dropped or
  changed.
- Whether a run's work is on its base is worked out from git on each read, as yes or no
  (`landed_since`, `crates/rigger-worktree-git/src/worktree.rs:4915`; `Landings::merged`,
  `src/cli/merged.rs:73`). A git error reads as no, there is no "since when", and nothing is
  recorded.
- A record of a new kind rides `DecisionMade` with one more key, as an obligation and a record of
  what an agent was told do (`crates/rigger-domain/src/obligations.rs:209`,
  `crates/rigger-domain/src/telling.rs:52`).

## Constraints

- No event type is added. All three records are a `DecisionMade` whose `summary` is the plain
  words and which carries one more key:
  - a piece's account: `account` with `of: "piece"`, `unit` (the piece's id) and `not_done` (what
    it was asked for and did not do, or empty), under its writer's stamp;
  - a run's closing account: `account` with `of: "run"`, `run` (the run's id) and `planned`,
    `delivered` and `changed` (each plain words, `changed` covering what was dropped), under its
    writer's stamp;
  - a landing: `landed` with `run`, `base` (the ref) and `commit` (the base's commit when the
    work was found there), written by rigger. The record's own time is when it was found, and
    that is the time a person is shown.
- One read in the domain answers each fact for a run: its pieces' accounts, its closing account
  with whether and by whom it was checked, and its landing as found with its time, not found, or
  cannot tell yet with when this clone's base was last brought up to date. The terminal and the
  console both use it.
- An account says what changed in what the system does, why, and what was asked for and not done,
  in sentences a person who does not read code can follow. "The system behaves as before; this
  makes X easier to change" is a proper account.
- Review reads a piece's account with its change. A reviewer's disagreement with it is a finding
  like any other.
- The closing account is written by the check-in stage, which has the goal, the plan and every
  piece's account, and is checked by that stage's own review. It is that stage's own account:
  the stage owes no other, and its hand-back is refused without it, as any piece's is. Where a
  workflow declares no check-in, a one-piece run's reviewed account serves, and any other run
  reads "no closing account was written".
- A step with no writer and no change, a review-only stage among them, owes no account.
- rigger looks for every done run not yet found, on the base that run recorded, and records the
  landing once the whole of the run's work is there.
- Work once found on the main line stays found. A squash landing counts, as it does today.
- A run from before this work reads "not recorded" for each of the three.
- The mechanism is the builder's.

## Done when

The three pieces can be built side by side.

- [ ] A piece's writer records its account before it hands the piece back, and a piece with no
  account is not integrated: the hand-back is refused, saying what is missing. Each reviewer of
  the piece is given the account with the change.
- [ ] When a run's last piece is in, its check-in records the run's closing account, and the
  record says who checked it, or that nobody did. A run that ended without one reads "no closing
  account was written".
- [ ] The first time rigger finds the whole of a done run's work on its base, it records the
  landing. Until then the run reads "not found on the main line" or "cannot tell yet", each with
  when this clone's base was last brought up to date.

## Out

- An account for each file a piece changed, and the one account of the whole system.
- The owner's own words for a goal, and checking a closing account against them.
- Any page or drawing of these facts: the console's own specs.
- The rest of what `specs/199-the-facts-of-a-run-are-on-record.md` lists: how a run ended or
  stopped, and what an agent was given.
- Accounts for work landed by hand.
