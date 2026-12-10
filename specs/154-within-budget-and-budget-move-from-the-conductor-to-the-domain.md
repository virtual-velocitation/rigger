# 154 - within_budget and Budget move from the conductor to the domain

## Goal

`within_budget` and its admission rule `Budget` live in `crates/rigger-conductor/src/conductor.rs`.
Five call sites read them: `DagOverlap::block`, `packet_rows`, `render_capped_section` and
`packet_hunks` in the conductor, and `peers_json` in `crates/rigger-dash/src/mcpserver.rs`, which
reaches into the conductor for `within_budget`. Code in `rigger-grounder`, which the conductor
depends on, cannot reach them.

This spec moves `within_budget` and `Budget` to a new `rigger_domain::reply` module with their
names, signatures and bodies as they stand, but for `Budget`, `new` and `admit` becoming `pub` and
the two doc edits WHAT GOES names, and no caller's output changes. It changes exactly these:
`crates/rigger-domain/src/reply.rs` and its `pub mod` line in `crates/rigger-domain/src/lib.rs`;
the conductor's `within_budget` and `Budget`, which go, and one import line in `conductor.rs`; the
path `peers_json` calls and its doc's link; the moved items' docs; and the table test.

OUT:

- Other capped lists, each keeping its own cut, which this spec does not move:
  `rigger_domain::contextgraph::capped`, and `search` and `cluster_detail` in
  `crates/rigger-domain/src/contextgraph/query.rs`; `DagOverlap::file_list` and `named_paths` in
  the conductor; `graph_section`, `text_section` and `held_under_limit` in
  `crates/rigger-grounder/src/lookup/budget.rs`, and the grounder's `answer` and `nearest` in
  `lookup/graph.rs`, `nearest` in `lookup/names.rs` and `search` in `lookup/prose.rs`;
  `print_around_subgraph` in `src/cli/graph.rs`; `cap_clusters` in `crates/rigger-dash/src/dash.rs`;
  `capped_neighbors`, `landmarks`, `bridges_between_districts`, `changing_right_now`,
  `argued_about_in_review` and `search` in `crates/rigger-console/src/console/map.rs`; and
  `compact` in `crates/rigger-gates-shell/src/gate.rs`. Their docs keep their words.
- The caps the five pass, which keep their homes, values and docs: `DAG_OVERLAP_BUDGET_BYTES`,
  `PACKET_ROWS_N`, `PACKET_ROWS_BYTES`, `PACKET_VERBATIM_N`, `PACKET_BUDGET_BYTES`,
  `CODE_NEIGHBORHOOD_VERBATIM_N`, `CODE_NEIGHBORHOOD_BUDGET_BYTES`, `DESIGN_INTENT_VERBATIM_N`,
  `DESIGN_INTENT_BUDGET_BYTES`, `PEERS_REPLY_BUDGET_BYTES`, and the counts and budgets
  `write_capped_section`'s callers pass. `REPLY_LIMIT` and the lookup's other budgets in
  `budget.rs` keep theirs.
- A left-out count returned beside the kept entries, a `cut` function over it, paging a list and
  printing a count line, which later specs own. Each caller keeps the left-out count it works out
  today: `DagOverlap::block` from `self.pairs.len()`, `packet_rows` from its `total` argument,
  `render_capped_section` from its own filter, and `peers_json` per kind through `kind_counts`.
- `docs/audit/core-lane-purity.json`'s `core_modules` list, which already leaves out several
  ungated domain modules; `reply.rs` is not added to it.

## Design

**THE RULE, moved.** `rigger_domain::reply::within_budget<T>(entries: impl IntoIterator<Item = T>,
verbatim_n: usize, budget_bytes: usize, size: impl Fn(&T) -> usize) -> Vec<T>`, its body as it
stands: the leading entries `Budget::new(verbatim_n, budget_bytes)` admits, ending at the first
entry it refuses. Entries are produced lazily: a caller that renders in its map renders the kept
entries and the one refused, and nothing after it.

**THE ADMISSION RULE, moved.** `Budget`, with `new(verbatim_n: usize, budget_bytes: usize) ->
Self` and `admit(&mut self, bytes: usize) -> bool`, its fields and bodies as they stand: an entry
is admitted while fewer than `verbatim_n` are admitted and the bytes already admitted plus its own
are at most `budget_bytes`, and an admitted entry is counted in. The struct, `new` and `admit`
become `pub`, since `packet_hunks` calls them from another crate; that is their one change.
`packet_hunks` is its one caller beside `within_budget`, and it walks on past a refusal.

**THE MODULE.** `pub mod reply;` sits in `crates/rigger-domain/src/lib.rs` between `quoting` and
`resolve` under no feature gate, so both feature lanes compile it, as they do `hash`, `quoting`
and `run_at`. The root crate's `src/lib.rs` re-exports none of those three, and it does not
re-export `reply`.

**THE FIVE CALLERS, moved by path alone.** `conductor.rs` gains `use
rigger_domain::reply::{within_budget, Budget};` among its `rigger_domain` imports, so
`DagOverlap::block`, `packet_rows`, `render_capped_section` and `packet_hunks` keep every byte of
their bodies and docs, their links to `within_budget` and `Budget` included, which the import
resolves. `peers_json` calls `rigger_domain::reply::within_budget` where it calls
`crate::conductor::within_budget`, and its doc's link to the rule takes the same path and drops
"the conductor's" before it. No caller's argument, count, reserve or signature changes:
`packet_rows` keeps `total`, and `DagOverlap::block` keeps `self.pairs.len()`.

**WHAT GOES.** The conductor's `within_budget`, `Budget` and `impl Budget`, with no re-export left
behind. The moved docs keep their words with two edits: each conductor function they link
(`render_capped_section` in `within_budget`'s, `packet_hunks` in `Budget`'s) becomes plain words,
since `rigger-domain` cannot link to a conductor function, and each opening sentence names the
callers its item has in place of every capped record surface (`within_budget`) or every capped
slice (`Budget`), since the lists OUT names keep their own cuts.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool, record field or constant, and no change to
  a prompt-surface text.
- Each of the five call sites' output keeps its bytes: each pinning test the criterion names
  passes unchanged.
- No interim tree holds an uncalled non-test function.

## Done when

- [ ] THE BUDGET RULE MOVES TO THE DOMAIN: `rigger_domain::reply` holds `within_budget` and
  `Budget`, the five call sites read them there, and the conductor holds neither. A table test
  `within_budget_keeps_the_leading_entries_its_budget_admits` in
  `crates/rigger-domain/src/reply.rs` runs `within_budget` over entries of listed sizes, produced
  through a map that counts what it produces, with `verbatim_n` unbounded unless a row names it.
  Its rows prove the count cap ends the walk (sizes 1, 1, 1 with `verbatim_n` 2 and
  `budget_bytes` 10 keep the first two), the byte cap ends it (sizes 4, 4, 4 with `budget_bytes`
  10 keep the first two) and admits an entry that fills it to its last byte (sizes 5, 5 with
  `budget_bytes` 10 keep both), and the first refusal ends it while a later entry would fit (sizes
  4, 9, 1 with `budget_bytes` 10 keep the first alone). In every row the entries produced are the
  kept ones and the refused one that ended the walk, when one did. The callers' pinning tests pass
  unchanged: `the_overlap_block_lists_each_side_by_side_pair_once_within_its_bounds` and its
  elided row, `the_review_packet_is_its_groups_on_each_branch` with its rows past
  `PACKET_ROWS_N`, `the_review_packet_keeps_required_hunks_first_then_the_smallest_under_its_caps`,
  whose rows pin `packet_hunks` walking on past a refused file,
  `decisions_prompt_injection_is_capped_under_budget_with_elision_note`,
  `the_byte_budget_cap_binds_before_the_count_on_chunky_decisions`,
  `the_code_neighborhood_byte_cap_elides_before_the_count_cap_is_reached`,
  `the_peers_reply_stays_under_one_budget_over_an_oversized_file` in
  `crates/rigger-dash/src/mcpserver.rs`, and
  `peers_of_six_hot_files_keeps_the_newest_under_the_shared_budget_through_the_cli_and_the_tool`
  in `tests/cli.rs`. Today's code fails the table test, as `rigger_domain` has no `reply`. This
  criterion OWNS `rigger_domain::reply` with `within_budget`, `Budget`, `Budget::new` and
  `Budget::admit`, its `pub mod` line, the table test, the conductor's import and the removal of
  its copies, `peers_json`'s call path and doc link, and the moved docs.

## Notes

**Corners.** An entry whose own size is over `budget_bytes` is refused and ends the walk, as today.
A caller passing `usize::MAX` as `verbatim_n` (`DagOverlap::block`, `peers_json`) is bounded by
bytes alone, as today.

**The module's name.** `reply` names the rule's widest use, the bounded reply: the later specs
that page a reply put its limit and count line beside the rule.

**Accepted as read.** The conductor's `within_budget` and `Budget` going, which the compiler proves
has no reader left, and the doc edits naming the moved items at `rigger_domain::reply`.

## Landing order

1. THE BUDGET RULE MOVES TO THE DOMAIN, in one commit: `peers_json` names the conductor's copy by
   path and that copy goes, so the module and the five call sites move together and no interim
   tree exists. The commit adds the table test beside the code it tests, which
   `red-before-green` accepts.

## Before launch (operator)

1. In one commit, write this text over
   `specs/154-within-budget-and-budget-move-from-the-conductor-to-the-domain.md` and re-pin
   `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
