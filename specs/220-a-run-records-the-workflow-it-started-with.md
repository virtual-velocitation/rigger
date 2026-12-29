# 220: A run records the workflow it started with

## Goal

A run is driven by the project's workflow as it stood when the run started. The record keeps only
a hash of it, so a page that draws a past run can draw only today's workflow and has to say the
run's own was not recorded. A run's start records its workflow, so a run is drawn and read with
the stages it really had.

## What exists today

- A run's start holds its id, its criteria and a hash of the workflow file and the agents'
  prompts (`RunStarted.definition`, `crates/rigger-domain/src/run.rs:105-123`). The base is
  carried beside the body as metadata, so it stays out of what a resume compares (`META_BASE`,
  `run.rs:100`).
- A stage is declared with its name, what it needs, who works it, its gates, its review panel and
  what it produces (`Stage`, `crates/rigger-domain/src/config.rs:1020-1131`).
- `rigger run --rebase-definition` records that a run goes on under a changed workflow and pins
  the new hash.

## Constraints

- No event type is added. The workflow rides the run's start as metadata named `workflow`, as
  the base does, so it never enters what a resume compares.
- What is recorded is every stage as the driver resolved it at the start: each field a stage
  declares, under the workflow file's own names, with the workflow's defaults applied wherever
  the driver applies them, the review panel a stage is reviewed with among them. Nothing is
  renamed, summed up or left out, so a reader asks the record what it would ask the file.
- The stages are ordered so that each follows the stages it needs, and by name within that.
- Every record that pins a workflow for a run already going carries the workflow the same way,
  whatever caused the pin.
- One read in the domain answers, for a run, the workflow it started with and each one a later
  pin put in force, in order, or that none was recorded. Nothing printed at the terminal changes
  here: the console's specs show it.
- No prompt text is recorded here.
- The mechanism is the builder's.

## Done when

- [ ] A run started after this work records its workflow at its start, and the read gives it back
  stage for stage, also after the project's workflow file has since changed. A run that went on
  under a changed workflow reads both, in order. A run from before this work reads "not
  recorded".

## Out

- What an agent was instructed with, and the rest of what
  `specs/199-the-facts-of-a-run-are-on-record.md` lists.
- Drawing a run's workflow: the console's own specs.
