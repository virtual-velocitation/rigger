# 154 - a capped list is cut by one rule in the domain

## Goal

The rule that shortens a capped list is `within_budget` and its admission rule `Budget`, in
`crates/rigger-conductor/src/conductor.rs`. Five call sites read it: `DagOverlap::block`,
`packet_rows`, `packet_hunks` and `render_capped_section` in the conductor, and `peers_json` in
`crates/rigger-dash/src/mcpserver.rs`, which reaches into the conductor for it. The lookup replies
live in `rigger-grounder`, which the conductor depends on, so they cannot reach the rule.
The rule also returns only the kept entries, so each caller counts its own total:
`DagOverlap::block` from `self.pairs`, and `packet_rows` from a `total` argument its two calls in
`ReviewPacket::block` pass beside the rows they cut.

This spec changes exactly these: a new `crates/rigger-domain/src/reply.rs` and its `pub mod` line
in `crates/rigger-domain/src/lib.rs`; `within_budget` and `Budget`, which move there as `cut` and
`Budget`; the five call sites and the docs naming the moved items; `packet_rows`' signature and
its two calls; and the table test of `cut`.

OUT: paging a list or printing a count line (each of the five passes `after` 0); the cap
constants the five call sites pass, `REPLY_LIMIT` and `PEERS_REPLY_BUDGET_BYTES`, which keep
their homes and values; the lookup's own budgets in
`crates/rigger-grounder/src/lookup/budget.rs`; `render_capped_section`'s elided count and
`peers_json`'s per-kind counts, which keep counting as they do.

## Design

**THE CUT, decided here.** `rigger_domain::reply::cut<T>(entries: impl ExactSizeIterator<Item =
T>, after: usize, most: usize, room: usize, size: impl Fn(&T) -> usize) -> Cut<T>`, with `pub
struct Cut<T> { pub shown: Vec<T>, pub total: usize }`. `total` is `entries.len()`, read before
the walk. `shown` skips the first `after` entries, then keeps the leading ones that
`Budget::new(most, room)` admits, and the first entry it refuses ends the cut. Entries are
produced lazily, as `within_budget` produces them: a caller that renders in its map renders the
skipped entries, the shown ones and the one refused, and nothing after it. Each of the five passes a
slice iterator or a map over one, so `len` is the slice's length.

**THE ADMISSION RULE, moved.** `pub struct Budget` with `pub fn new(most: usize, room: usize)`
and `pub fn admit(&mut self, bytes: usize) -> bool`, the conductor's rule as it stands: an entry
is admitted while fewer than `most` are admitted and its bytes fit under `room` beside every entry
admitted before it, and an admitted entry is counted in. `cut` stops at its first refusal;
`packet_hunks` walks on, calling `admit` per file, so it reads `Budget` and not `cut`.

**THE FIVE CALLERS, moved.**

- `DagOverlap::block`: `cut(rows, 0, usize::MAX, room, ..)` over `self.pairs`' rows; its elided
  count is the cut's `total` less its `shown` length.
- `packet_rows(rows: impl ExactSizeIterator<Item = String>, rest)`: `cut(rows, 0, PACKET_ROWS_N,
  PACKET_ROWS_BYTES, String::len)`; its left-out count is the cut's `total` less its `shown`
  length. Its `total` parameter goes, and `ReviewPacket::block`'s two calls stop passing
  `change.commits.len()` and `change.files.len()`.
- `packet_hunks`: `reply::Budget::new(PACKET_VERBATIM_N, PACKET_BUDGET_BYTES)`, its partition as
  it stands.
- `render_capped_section`: the `shown` of `cut` over its candidates' rendered lines with `after`
  0, `verbatim_n` and `budget_bytes`; its elided count stays its own filter, since a restored
  entry leaves that count and `total` does not know it.
- `peers_json`: the `shown` of `rigger_domain::reply::cut(ranked.iter(), 0, usize::MAX, ..)` under
  today's room and size; its `left_out` counts stay `kind_counts`, since the reply counts per kind.

**WHAT GOES.** The conductor's `within_budget` and `Budget`, with no re-export left behind. The
docs of `packet_rows`, `packet_hunks`, `peers_json` and the comment in `render_capped_section`
name `cut` or `Budget` at `rigger_domain::reply`. The moved docs name their callers as plain
words, since `rigger-domain` cannot link to a conductor function.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool, record field or constant, and no change to
  a prompt-surface text.
- Each of the five call sites' output keeps its bytes: each pinning test the criterion names
  passes unchanged.
- No interim tree holds an uncalled non-test function.

## Done when

- [ ] A CAPPED LIST IS CUT BY ONE RULE IN THE DOMAIN: `rigger_domain::reply` holds `cut`, `Cut`
  and `Budget`, the five call sites read them with `after` 0, and the conductor holds neither
  `within_budget` nor `Budget`. A table test `a_cut_shows_what_its_budget_admits_and_counts_every_entry`
  in `crates/rigger-domain/src/reply.rs` runs `cut` over entries of listed sizes, produced through
  a map that counts what it produces, with `most` unbounded unless a row names it. Its rows prove
  the count cap ends a cut (sizes 1, 1, 1 with `most` 2 and `room` 10 show the first two), the
  byte cap ends it (sizes 4, 4, 4 with `room` 10 show the first two), the first refusal ends it
  while a later entry would fit (sizes 4, 9, 1 with `room` 10 show the first alone), `after` skips
  before the caps apply (sizes 4, 4, 4 with `after` 1 and `room` 8 show the second and third), and
  an `after` past the end shows none. In every row `total` is the number of entries, and the
  entries produced are the skipped ones, the shown ones and the refused one that ended the cut,
  when one did. The callers' pinning tests pass unchanged:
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
  criterion OWNS `rigger_domain::reply` with `cut`, `Cut`, `Budget`, `Budget::new` and
  `Budget::admit`, the table test, the five call sites' reads, `packet_rows`' lost `total`
  parameter and `DagOverlap::block`'s elided count read from `total`.

## Notes

**Corners.** An entry whose own size is over `room` is refused and ends a cut, as today. An
`after` past the end shows none and keeps `total`. A skipped entry is produced but never sized;
every caller here passes `after` 0, so none is skipped. A caller passing `usize::MAX` as `most`
(`DagOverlap::block`, `peers_json`) is bounded by bytes alone, as today. `cut` reads `len` from
the iterator it is given, and `ExactSizeIterator` is the bound that makes that the count of
entries; a caller with a filtered list collects it first.

**Accepted as read.** The conductor's `within_budget` and `Budget` going, which the compiler
proves has no reader left, and the doc edits naming the moved items at `rigger_domain::reply`.

**OUT of scope.** These keep their words: the cap constants'
docs; the doc of `render_capped_section`, which names no moved item.

## Landing order

1. A CAPPED LIST IS CUT BY ONE RULE IN THE DOMAIN, in one commit: `peers_json` names the
   conductor's copy by path and that copy goes, so the module and the five call sites move
   together and no interim tree exists.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
