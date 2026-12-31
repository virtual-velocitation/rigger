# 314: A launch tells of its spec's directions, and a notice of two runs leaves out list files

## Goal

Two faults of how a run hears are closed. A direction a person records for a run's spec while
the run is live reaches no session launched after it: the check-in of spec 223's run was never
handed the author's direction for it, and the change it asked for landed 71 minutes after the
run, as a second pull request. And a notice that two live runs meet names, nearly every time,
files that almost every piece adds a line to, so a notice no longer means that two pieces
collide: on 31 December seven notices in under an hour each named `src/cli/mod.rs`,
`crates/rigger-domain/src/docs.rs` or the message registry's test.

## What exists today

- A launch of a run's session is handed the questions asked about the run's spec with the
  answers that stand, and nothing of the decisions that govern the spec. `AskedDriver::spawn`
  (`crates/rigger-conductor/src/asked.rs:44`) reads the log, appends the questions, and uses
  the decisions only for a mark, `told_up_to`, the revision of the newest one (`:65`).
- A session at work is told, before a tool call, each decision the operator recorded that
  governs its run's spec, but only those recorded past the point the session began. `rulings`
  (`crates/rigger-domain/src/telling.rs:246`) takes a `DecisionMade` that no spawn stamped,
  that `governs_spec`, and that `is_untold` past `began_at` (`:252` to `:255`). Its own
  documentation gives the reason: "since no launch tells of those" (`:210`).
- So a decision recorded after a run began and before a session of it launched is in neither.
  The test `an_agent_at_work_is_given_each_answer_and_ruling_recorded_since_its_session_began`
  (`tests/telling_periphery.rs:234`) holds that the telling leaves it out.
- A spec's meeting does hand them over at each turn: `seat_prompt`
  (`crates/rigger-domain/src/review.rs:805`) lists every decision made at a terminal that
  governs the spec (`terminal_ruling`, `:554`), each as it was recorded.
- No other part of a launch's prompt selects by the spec. Its graph context is seeded from the
  files the unit's text grounds, so a decision that governs the spec file is in it only by
  chance, and a builder's prompt carries no decision at all.
- A notice that two live runs meet is sent for each pair of pieces whose criteria name the
  same file. `meetings` (`crates/rigger-domain/src/run/live.rs:206`) keeps the files both name
  (`:221`) and drops a pair that shares none (`:225`). `tell_of_meetings`
  (`crates/rigger-store-sqlite/src/message_store.rs:136`) sends one message for each pair not
  yet told, and a pair is told once, whatever it comes to share later (`:146`).
- Nothing knows a file that nearly every piece adds a line to. A workflow can list paths for
  three other purposes, the nearest being `regenerate` (`crates/rigger-domain/src/config.rs:1458`),
  and one matcher serves them (`glob_matches`, `crates/rigger-domain/src/review.rs:38`).

## Constraints

- A decision reaches a session once: from the launch that began the session where it was
  recorded at or before that launch's mark, from the telling where it was recorded past it.
- The decisions are in the full prompt a launch carries, which a new session is sent, also the
  new session a launch falls back to when the one it was to continue is gone. A session that
  is continued is sent none, old or new: the telling gives it what was recorded since its
  first session began.
- The decisions a launch hands over and its mark come from one read of the log, so a decision
  recorded during a launch is in the prompt or past the mark, never both and never neither.
- A launch hands over what the telling would: a decision recorded at a terminal, by no agent
  of a run, that governs the run's spec. Each is handed as it was recorded, in the order
  recorded, and whether one supersedes another is not read, as in the spec's meeting.
- What a launch hands over is read from the log at the launch. Nothing held in memory is this.
- A run of no spec is handed none.
- Which files a notice leaves out is the project's to say, in its workflow. No file name of
  this project is in rigger's code.
- A driver goes by the workflow of its own clone.
- A pair of pieces that shares only files the workflow lists is not told and is not recorded
  as told, so the pair is told when it comes to share another file.
- A workflow without the key behaves as today.
- No new kind of record is added.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] The full prompt of a launch of a run's session holds, whether or not a question was
  asked about the run's spec, each decision recorded at a terminal that governs that spec and
  was recorded at or before the launch's mark (`AskedDriver`, `told_up_to`), each as it was
  recorded and in the order recorded. A session that is continued is sent none of them
  (`LaunchSession`). This criterion owns what a launch is handed of the spec's decisions; what
  a session is told while it works is `rulings`' and is unchanged. A test proves that a
  decision recorded after the run began and before the check-in's session launched is in what
  that session is sent, and that one recorded past the launch is told by the telling and is
  not. Tests prove that a session resumed, or relaunched after an interruption, is sent none
  and is told once of one recorded since its first session began; that the new session of a
  launch whose session is gone is sent them; that a decision an agent of the run made is
  handed to none; that a spec with a decision and no question has it; and that a decision
  landing behind the launch's read is in the prompt or past the mark.
- [ ] A workflow lists, under the key `list_files`, globs of the files nearly every piece adds
  a line to (`Workflow`, `glob_matches`), and a notice that two live runs meet leaves out
  each file a glob of the sending driver's workflow matches: it names the other files the pair
  shares, in its words and in its labels, and a pair that shares no other file is sent no
  notice (`meetings`,
  `tell_of_meetings`). The key and the notice are landed as one piece, because the key can be
  observed only through the notice. This criterion owns which files a notice names. A test
  proves a pair that shares a listed file and another is told of the other alone, that a pair
  that shares only listed files is told nothing and is told once it shares another file, and
  that a workflow without the key sends today's notice.

## Out

- This project's own workflow listing its files. The key is set here only once the installed
  binary knows it, since a workflow with a key the binary does not know is refused: the
  author sets it, as config alone, after the binary that carries this is installed.
- Finding list files with no list, from what the record holds of the files pieces changed.
- The files `rigger status` prints for another clone's run, and what a clone listens to.
- A limit on how many decisions a launch hands over.
- A session already at work when this lands.
- The check-in's graph context, which is empty because its stage's coverage text names no
  code.
