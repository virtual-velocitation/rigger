# 206: Status and the dashboard read only what they show

## Goal

`rigger status` and the dashboard are slow on a project with history, and they keep offering a run
for a pull request after its work is merged. Both are fixed where a person meets them.

## What exists today

- Every `rigger status` and every dashboard state request reads the decisions, lessons and findings
  of every earlier run (`src/cli/observe.rs:304`, `src/cli/dashboard.rs:578`, both `read_run`) to
  find the open questions about the run's spec. On this project's store that is about 34,000 rows
  and 0.3 s for each read, and the dashboard used most of a processor core through a run.
- `RunState::release_ready` (`crates/rigger-domain/src/ledger.rs:1128`) answers once every piece
  has landed. It answers the same after the run's work is merged, and while an end-of-run gate has
  not yet run.

## Constraints

- What status and the dashboard print does not change, apart from the release-ready line in the
  two cases below.
- No event type is added (`.rigger/gates/content.sh:27`).
- The mechanism is the builder's.

## Done when

The three pieces do not need each other.

- [ ] Status and the dashboard stop reading every earlier run's records.
  - On a store with earlier runs, `rigger status` and the dashboard's `/api/state` print what they
    print today, an open question from an earlier run about the run's spec included.
  - The rows one status and one state request read do not grow with the number of earlier runs'
    decisions, lessons and findings that are not questions. A test counts them.
- [ ] A run whose work is merged is not offered for a pull request.
  - Once the run's item is merged into its base, status and the dashboard print no release-ready
    line for it.
- [ ] A run with an end-of-run gate still to run is not offered for a pull request.
  - While a gate the workflow defers to the end of the run has not run, status and the dashboard
    print no release-ready line. Once it has passed, they print it.

## Out

- The conductor's own reads, which spec 190 made.
- What a question is and where it is recorded.
