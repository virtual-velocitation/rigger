# 198 - Every dash request has its own thread and a deadline

## Goal

The dash answers one request at a time: `serve_on` accepts a connection and calls `handle_conn` on
the same thread (`crates/rigger-dash/src/dash.rs`), and only `GET /api/console/stream` leaves it. So
one read of a store that does not answer, a project's on a dead mount or behind a server that hangs,
stops every page of every project, and nothing ends the wait.

This spec makes exactly these true, and nothing else:

1. No request holds the accept loop: each is answered on a thread of its own.
2. No request, and no poll of a stream, waits more than 5 s for a read of a project: past that it is
   refused with that reason.

OUT: which projects a request can name (spec 196); how fast a read is; ending a read that hangs; a
mount that stops answering inside a SQLite file call, which can stall every project's store reads
(THE READS); and the reads that answer no request, which wait as long as they take, as now: those of
`rigger dash --export`; those `cmd_dash` makes before it binds; and those
`watch_and_self_reap_on_idle` makes of each root it knows, so a root on a dead mount stops that
watcher, and its dash never ends itself, as today.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
e0b2095239daaf8870758bf54faed40540b0b686. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 198, 196, 97, 192, 195,
172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 198 relies on | What spec 198 changes in it |
|---|---|---|
| 95, 168, 180, 185, 188, 194 | what each reads of a project: `W`, `B`, the turn provider, `CodeSource`, the `project_mean` provider | each is called through THE READS |
| 176, 183 | the `store` value and frame, the snapshot's 500 and the page's repeated fetch | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | a wait of 5 s is held by the request's own thread |
| 3 | 2 | the other reads move onto 2's function |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| the stream's `std::thread::spawn` over an `Arc` of the run's provider | `handle_conn` | the hand-off every request now has, made in `serve_on` |
| `set_read_timeout` of 10 s, `MAX_REQUEST_HEAD` | `handle_conn` | what bounds a request's head stays |
| the providers `cmd_dash` builds, each resolving `dash_resolve_attach` itself | `src/cli/dashboard.rs` | what a read calls |
| `advance_locked`, which publishes the snapshot it built before it answers | `crates/rigger-store/src/code/advance.rs` | why a first graph build is paid once |

**THE THREADS, decided.** `serve_on` accepts a connection, starts a thread that runs `handle_conn`
on it, and accepts the next. The stream is one of these threads and starts no other. The providers
are held in `Arc`s, so each is `Send + Sync + 'static`, as the run's is at the base. At most 256
connections are open at once, streams among them; the accept loop answers one more 503 `the dash is
answering 256 requests`, and one whose thread the system refuses 503 with that error. A write that
the client takes no byte of for 10 s ends its request, as a head that does not come does today, so a
client that is gone gives its place back. A graph a request drew is freed on its thread once the
answer is written, so freeing one may slow another's read and never delays an answer. A panic on a
request's own thread closes its connection and ends no other; one in a read of a project is that
read's error (THE READS).

Answers may now arrive in another order than their requests. So on both pages whatever is drawn from
the answer to a GET is drawn from the latest request made for it alone, and an older one's answer or
failure is dropped. One function of each page makes every such fetch, on the old page by `kgLatest`,
the sequence its graph reads use already, and a later spec's fetch goes through it. The console's
snapshot is one thing asked for, whether it fills the page or takes the run's values again after a
`RunStarted` or a landing.

**THE READS, decided.** Every read made to answer a request, or a stream's poll, of anything under a
project's root, its stores, its files or its repository, and of a store its configuration names, by
any provider, now or in a later spec, goes through one function, the attach included. Today's are
the providers of the run, the graph, the state graph, the calls, the turns and the mean, 95's `W`,
168's `B` and the `CodeSource` of 185 and 194: examples of the rule and not its extent. The registry
and the page's own files are no project's.

The function makes the read on a thread of its own and waits for it. One read is out at a time for
one kind, which is one provider, and one instance id, whatever its arguments. A request with equal
arguments, a run's events compared by the run's id and the position of the last, waits for that read
and has its answer, which is as of its start; what came after it the stream sends. One with other
arguments waits for that read's end and then starts its own, or finds another out and waits again.

A request has 5 s from when its head is read, and each poll of a stream and its guard 5 s of its
own. All the reads it makes share them, side by side but for one that needs another's answer. A wait
that meets that deadline is refused, `did not answer in 5 s`, and the read goes on. Its answer goes
to whoever waits for it then, and is kept for nobody. A read whose thread panics, or that the system
refuses a thread, has ended with that error.

So a read that never returns keeps one thread, and its kind is refused for that instance after 5 s
each time, until it returns or the dash ends, while the instance's other kinds are read. One
instance has as many reads out as there are kinds, nine today, at most.

This is what a thread keeps apart: a slow or stuck read from the accept loop, from the other kinds
and instances, and from what reads no store. SQLite is not among them: it makes some file calls, as
a database opens and closes, under one lock of the whole process, so on a unix a mount that stops
answering inside one stalls the store reads of every project until that call returns or the dash is
started again. They are refused at 5 s each, and the dash goes on accepting and answers what needs
no store.

A store that needs longer than 5 s for a read is refused each time, but for a request that joins a
read about to end; that is decided, since the largest store measured answers its slowest route in
1.9 s. A read whose work persists is quick on the next request: a graph's first build publishes its
snapshot before it answers, refused or not. Where the snapshot cannot be written it is built again
each time.

**WHAT A REFUSAL ANSWERS, decided.** A refused read is that read's error, and a route answers 500
with a read's error as its text, unless the spec that owns the read has the answer stand without it.
What each says:

| Read | Its spec's words | So |
|---|---|---|
| the run | 180: "an `Err` answers 500 as every `/api/*` route does" | 500 |
| turns, in the snapshot | 176: "The snapshot serves the run while only progress or turns fail, with the same `store` value" | 200 |
| the turns, in the transcript | 180: "a turn-provider `Err` answers 500" | 500 |
| the mean | 188: "a read that fails its `{error}`" | 200 |
| `W` | 95: "or the error of the read or the parse" | 200, `declaration` with that `error` and an empty `path` |
| `CodeSource` | 185: "Any other failed git read answers 500 with git's words"; 194: "Any other failed read answers 500 with git's words" | 500, the refusal's text for git's |
| `B`, which answers a name and no error | none | 500, for `/api/state`, the snapshot and `/api/code` |
| the graph, the state graph, the calls | at the base, `GraphLabel::Unread` with the reason | 200 with that label, `/api/state` with its run |

A `/api/graph` request whose graph read is refused never reads the run, which it reads to re-point a
seed no node has; it answers 200 with the unread label and an empty graph. Progress is read with the
run by one provider, so a progress store that hangs refuses the run, and one that fails keeps 176's
words. The stream's guard keeps the base's rule for an error: it opens the stream. A poll's refusal
is spec 176's `store` frame, and `heartbeat` frames go out between polls, so 5 s late at most.

The 5 s and the 256 are one value `cmd_dash` hands `serve_on`, so a test hands others.

**CONSTRAINTS WALK, decided.**
- empty: a project with no store file answers its empty run at once, which is an answer and no
  refusal; a client that connects and sends nothing holds one thread for 10 s.
- cold start: the page and its static files read no project, so they are served before a store
  exists; a first graph build past 5 s is refused once, and the next request finds it built or joins
  it.
- repeated: a page that asks again while its read hangs, at another position too, starts no second;
  two pages at one position share each poll's read.
- concurrent: two requests of one kind with other arguments are read in turn, each with its own
  answer, and two kinds side by side; a page's requests may be answered out of their order, and it
  draws the answer to the latest it made for each thing it shows.
- reverted: a store that comes back answers the request that waits for its read; a kind whose hung
  read never returns is refused for that instance until the dash starts again.
- DROPPED: a client that leaves while its read is out ends its request at the write, and the read
  ends as it would.
- crash-resume: a read whose thread panics gives its waiters `the read ended without an answer` and
  the next request starts another; the threads end with the dash, which waits for neither.
- existing data: no store, route or answer changes its form but for the 503.

**DOCUMENT EDITS, decided.** Criterion 1 corrects the module doc of `dash.rs` ("answered one at a
time on the accept loop's own thread") and the docs of `serve_on` and `handle_conn` that say the
same, and adds the rule to section 7 of docs/architecture.md; criterion 2 adds this spec's row to
the Delivery table of docs/architecture-addendum-mission-control.md.

## Global constraints

- Hyphens, never em dashes. No async runtime; no new crate dependency; no new event type or route.
- Read-only over every repository and store.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE THREADS over a real socket: while one request's provider does not return,
  one for the page, one for `/api/instances` and one for another project are each answered; a client
  that sends half a head and one that reads nothing delay no other and are ended; with a bound of
  three, a fourth connection beside three open streams gets 503 and is served once a stream closes;
  an instances provider that panics closes its own connection and the next request is served; and
  under node, over each fetch either page makes on that tree, two requests answered in the other
  order leave the later one's answer drawn, the first's failure too: on the old page a project's
  state answered after another was chosen, on the console the snapshot asked for by the first of two
  landings answered after the second's. This criterion OWNS the thread of a request, the bound on
  connections, the write's limit and each page's fetch function.
- [ ] a test proves THE READS: over the function, two equal requests make one read and both have its
  answer; two that differ in an argument are read in turn, each with its own answer; two kinds, and
  two instances, are read side by side; a request is refused at its deadline while the read goes on,
  and one that then joins has its answer; two reads in turn share one deadline; a read that hangs
  leaves one thread however many requests with other arguments follow it, each refused at its
  deadline; after a read that panics the next is made; and over a real socket the snapshot and a
  stream over a run provider that hangs answer 500 with the refusal's text and a `store` frame, its
  `heartbeat` frames going on. This criterion OWNS the function, its key and its deadline, and the
  run provider's move onto it.
- [ ] a test proves WHAT A REFUSAL ANSWERS: over a real socket each other read of the table, made to
  hang in turn, gives its route's answer as the table states, inside one deadline, while a second
  project's request is answered; with the state graph's read hung, `/api/state` asked at ten
  positions one after another answers its run and the label each time, and the snapshot answers; a
  `/api/graph` request for a node's id whose read is refused answers 200 with the label, the run
  provider never called; and an export over a slow provider is whole. This criterion OWNS the other
  providers' move onto the function and each route's answer.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 1: its providers are `Send + Sync + 'static`, and it hands the bounds |
| `an_open_stream_never_blocks_an_ordinary_request_on_another_connection`, `two_concurrent_streams_both_observe_the_same_append_without_blocking_each_other` | `tests/dash_console_stream_periphery.rs` | keep |
| `a_since_strictly_below_the_stores_floor_is_refused_but_the_floor_itself_streams` | same | keep: the guard's 410 stands |
| `a_graph_request_reads_the_polled_run_inputs_only_to_re_point_a_unit_seed`, `a_console_stream_poll_draws_no_run_graph` | `crates/rigger-dash/src/dash.rs` | keep: which provider a route calls, and how often, does not change |

## Before launch (operator)

1. Spec 194 and spec 188 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
