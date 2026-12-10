# 154 - within_budget and Budget move from the conductor to the domain

## Goal

`within_budget` and its admission rule `Budget` live in `crates/rigger-conductor/src/conductor.rs`.
Five call sites read them: `DagOverlap::block`, `packet_rows`, `render_capped_section` and
`packet_hunks` in the conductor, and `peers_json` in `crates/rigger-dash/src/mcpserver.rs`, which
reaches into the conductor for them. Code in `rigger-grounder`, which the conductor depends on,
cannot reach them. `within_budget` returns only the entries it keeps, so the two callers that print
a left-out count work it out themselves: `DagOverlap::block` from `self.pairs.len()`, and
`packet_rows` from a `total` argument its two calls in `ReviewPacket::block` pass beside the rows.

This spec moves `within_budget` and `Budget` to a new `rigger_domain::reply` module, and
`within_budget` also returns how many entries follow the ones it keeps. It changes exactly these:
`crates/rigger-domain/src/reply.rs` and its `pub mod` line in `crates/rigger-domain/src/lib.rs`;
the conductor's `within_budget` and `Budget`, which go; the five call sites and the docs naming the
moved items; `packet_rows`' signature and its two calls; and the table test.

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
- Paging a list, and printing a count line.
- `render_capped_section`'s elided count and doc, and `peers_json`'s per-kind counts, which keep
  counting as they do.
- `docs/audit/core-lane-purity.json`'s `core_modules` list, which already leaves out several
  ungated domain modules; `reply.rs` is not added to it.

## Design

**THE RULE, moved.** `rigger_domain::reply::within_budget<T>(entries: impl
ExactSizeIterator<Item = T>, verbatim_n: usize, budget_bytes: usize, size: impl Fn(&T) -> usize)
-> (Vec<T>, usize)`: the leading entries `Budget::new(verbatim_n, budget_bytes)` admits, ending at
the first entry it refuses, and how many entries follow the last one kept, which is
`entries.len()`, read before the walk, less the kept length. Entries are produced lazily, as
today: a caller that renders in its map renders the kept entries and the one refused, and nothing
after it. Each of the four callers of `within_budget` passes a slice iterator or a map over one,
so `len` is the slice's length.

**THE ADMISSION RULE, moved.** `pub struct Budget` with `pub fn new(verbatim_n: usize,
budget_bytes: usize)` and `pub fn admit(&mut self, bytes: usize) -> bool`, the conductor's rule as
it stands: an entry is admitted while fewer than `verbatim_n` are admitted and the bytes already
admitted plus its own are at most `budget_bytes`, and an admitted entry is counted in.
`packet_hunks` is its one caller beside `within_budget`: it walks on past a refusal, calling
`admit` per file.

**THE FIVE CALLERS, moved.**

- `DagOverlap::block`: its elided count is the count `within_budget` returns. It keeps
  `self.pairs.len()` for the elided row's byte reserve, which is sized before the cut runs.
- `packet_rows(rows: impl ExactSizeIterator<Item = String>, rest)`: its left-out count is the
  count `within_budget` returns. Its `total` parameter goes, and `ReviewPacket::block`'s two calls
  stop passing `change.commits.len()` and `change.files.len()`, which `ReviewPacket::block` still
  reads for its two headers.
- `render_capped_section` and `peers_json`: each reads the kept entries and not the count.
  `render_capped_section`'s elided count stays its own filter, since a restored entry leaves it,
  and `peers_json`'s `left_out` counts stay `kind_counts`, since the reply counts per kind.
- `packet_hunks`: `rigger_domain::reply::Budget::new(PACKET_VERBATIM_N, PACKET_BUDGET_BYTES)`, its
  partition as it stands.

**WHAT GOES.** The conductor's `within_budget` and `Budget`, with no re-export left behind. The
docs of `packet_rows`, `packet_hunks` and `peers_json` and the comment in `render_capped_section`
name `within_budget` or `Budget` at `rigger_domain::reply` and call it the rule those callers
share, not a rule of every capped list. The moved docs name their callers as plain words, since
`rigger-domain` cannot link to a conductor function, and speak of those callers alone.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool, record field or constant, and no change to
  a prompt-surface text.
- Each of the five call sites' output keeps its bytes: each pinning test the criterion names
  passes unchanged.
- No interim tree holds an uncalled non-test function.

## Done when

- [ ] THE BUDGET RULE MOVES TO THE DOMAIN AND COUNTS WHAT IT LEAVES OUT: `rigger_domain::reply`
  holds `within_budget` and `Budget`, the five call sites read them there, and the conductor holds
  neither. A table test `within_budget_keeps_what_its_budget_admits_and_counts_the_rest` in
  `crates/rigger-domain/src/reply.rs` runs `within_budget` over entries of listed sizes, produced
  through a map that counts what it produces, with `verbatim_n` unbounded unless a row names it.
  Its rows prove the count cap ends a cut (sizes 1, 1, 1 with `verbatim_n` 2 and `budget_bytes` 10
  keep the first two and count 1 left out), the byte cap ends it (sizes 4, 4, 4 with
  `budget_bytes` 10 keep the first two and count 1), an entry that fills the budget to its last
  byte is kept (sizes 5, 5 with `budget_bytes` 10 keep both and count 0), and the first refusal
  ends it while a later entry would fit (sizes 4, 9, 1 with `budget_bytes` 10 keep the first alone
  and count 2). In every row the entries produced are the kept ones and the refused one that ended
  the cut, when one did. The callers' pinning tests pass unchanged:
  `the_overlap_block_lists_each_side_by_side_pair_once_within_its_bounds` and its elided row,
  `the_review_packet_is_its_groups_on_each_branch` with its rows past `PACKET_ROWS_N`,
  `the_review_packet_keeps_required_hunks_first_then_the_smallest_under_its_caps`, whose rows pin
  `packet_hunks` walking on past a refused file,
  `decisions_prompt_injection_is_capped_under_budget_with_elision_note`,
  `the_byte_budget_cap_binds_before_the_count_on_chunky_decisions`,
  `the_code_neighborhood_byte_cap_elides_before_the_count_cap_is_reached`,
  `the_peers_reply_stays_under_one_budget_over_an_oversized_file` in
  `crates/rigger-dash/src/mcpserver.rs`, and
  `peers_of_six_hot_files_keeps_the_newest_under_the_shared_budget_through_the_cli_and_the_tool`
  in `tests/cli.rs`. Today's code fails the table test, as `rigger_domain` has no `reply`. This
  criterion OWNS `rigger_domain::reply` with `within_budget`, `Budget`, `Budget::new` and
  `Budget::admit`, the table test, the five call sites' reads, `packet_rows`' lost `total`
  parameter, and the left-out counts `DagOverlap::block` and `packet_rows` read from
  `within_budget`.

## Notes

**Corners.** An entry whose own size is over `budget_bytes` is refused and ends the cut, as today.
A caller passing `usize::MAX` as `verbatim_n` (`DagOverlap::block`, `peers_json`) is bounded by
bytes alone, as today. `within_budget` reads `len` from the iterator it is given, and
`ExactSizeIterator` is the bound that makes that the count of entries; a caller with a filtered
list collects it first.

**Accepted as read.** The conductor's `within_budget` and `Budget` going, which the compiler proves
has no reader left, and the doc edits naming the moved items at `rigger_domain::reply`.

## Landing order

1. THE BUDGET RULE MOVES TO THE DOMAIN AND COUNTS WHAT IT LEAVES OUT, in one commit: `peers_json`
   names the conductor's copy by path and that copy goes, so the module and the five call sites
   move together and no interim tree exists.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
