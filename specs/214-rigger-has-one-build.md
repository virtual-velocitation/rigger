# 214: rigger has one build

## Goal

rigger can be built with its code-graph parser switched off. Nobody wants that build: the code
graph is rigger's core. Keeping the switch costs every change a second configuration to keep
compiling and a second set of code paths to keep true. The switch goes, and the code only the
switched-off build used goes with it.

## What exists today

- The `symbols` feature (`Cargo.toml`, `default = ["symbols", "store"]`) switches the parser. Two
  member manifests carry it too (`crates/rigger-grounder/Cargo.toml`,
  `crates/rigger-conductor/Cargo.toml`).
- About 470 `cfg` sites in 57 Rust files name it, and some tests exist only to check the
  switched-off build or the switch itself.
- The pure `core` build (`--no-default-features --features core`) is a different thing: the subset
  the console page runs in the browser. It has no parser today.

## Constraints

- The default build behaves as before. No test of it is removed, save one that pins what only
  the switch could cause, such as the error a build without the parser prints: it goes with the
  code it pins.
- The `core` build compiles what it compiles today: none of rigger's code that needs the parser
  is in it, and the browser build of the console's core compiles no dependency of the parser.
  The `store` feature stays.
- A build with neither `store` nor `core` has the parser, as it has the rest of the full
  surface today.
- The lane script, the workflow's gates and CI are not changed by this work: the lane that proved
  the switched-off build is removed separately.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

The second builds on the first.

- [ ] No manifest declares the `symbols` feature and no code names it. What the feature switched
  on is always built outside the `core` build, and the code and tests only the switched-off
  build compiled are removed with the tests of the switch itself.
- [ ] Every text that describes a build without the parser is brought true: the README, the
  handbook, the architecture documents and the comments in code and manifests. Dated plans,
  audits and evaluations under `docs` are records of their day and stay.

## Out

- The gates, the lane script and the CI job that ran the switched-off build.
- The `core` and `store` features.
