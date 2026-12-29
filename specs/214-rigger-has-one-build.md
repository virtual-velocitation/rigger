# 214: rigger has one build

## Goal

rigger can be built with its code-graph parser switched off. Nobody wants that build: the code
graph is rigger's core. Keeping the switch costs every change a second configuration to keep
compiling and a second set of code paths to keep true. The switch goes, and the code only the
switched-off build used goes with it.

## What exists today

- The `symbols` feature (`Cargo.toml`, `default = ["symbols", "store"]`) switches the parser. Three
  member manifests carry it (`crates/rigger-grounder/Cargo.toml`,
  `crates/rigger-conductor/Cargo.toml`, `crates/console-core/Cargo.toml`).
- About 470 `cfg` sites in 57 Rust files name it, and some tests exist only to check the
  switched-off build or the switch itself.
- The pure `core` build (`--no-default-features --features core`) is a different thing: the subset
  the console page runs in the browser. It has no parser today.

## Constraints

- The default build behaves as before. No test of it is removed.
- The `core` build compiles what it compiles today, and nothing the parser needs enters it. The
  `store` feature stays.
- The lane script, the workflow's gates and CI are not changed by this work: the lane that proved
  the switched-off build is removed separately.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

- [ ] No manifest declares the `symbols` feature and no code names it. What the feature switched
  on is always built outside the `core` build.
- [ ] Code and tests that only the switched-off build compiled are removed, and every text that
  describes a build without the parser is brought true (the README, the handbook and comments).

## Out

- The gates, the lane script and the CI job that ran the switched-off build.
- The `core` and `store` features.
