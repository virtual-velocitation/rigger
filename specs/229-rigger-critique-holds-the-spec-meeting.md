# 229: rigger critique holds the spec's meeting

## Goal

A spec is settled before its run by the agents who will build, test and review it, talking its
text through in one conversation on rigger's record. `rigger critique <spec>` holds that
conversation, and `rigger run` begins a run only on a text every seat has nothing to add to, or
one its author has closed over the seats that still had something.

Today the command puts the text before one critic, pass after pass, and a run launches on that
critic's verdict. The agents who do the work first read the spec inside the run. The meeting
rigger ships as a skill is held by hand and nothing asks for it: of the 36 specs written between
26 and 30 December none had one, each took one to four critic passes with the text edited
between them, and three had five or six changes to their text. The meetings held on 23 December
settled a spec in 2 to 16 turns.

This serves "A shared mind" (every seat hears the same words before work starts) and "A goal
becomes finished work" (a spec that says one thing to its builder and its tester is built once)
(`docs/vision.md`).

## What exists today

- `cmd_critique` (`src/cli/critique.rs`) spawns one critic, the persona `critic_of` names
  (`crates/rigger-domain/src/wave.rs`), again and again on one text until a pass carries no
  finding or the critic's ceiling is reached. Each pass is a spawn request and its result on the
  critique's own stream (`critique_store`), keyed on the hash of the text (`critique_hash`).
- A pass is read as finding lines marked `BLOCKING` or `NON-BLOCKING` and a verdict
  (`Critique`, `critique_findings`, `crates/rigger-domain/src/review.rs`). Each finding is copied
  to the project's record as a `ReviewFinding` (`copy_findings`).
- `rigger run` refuses a text with no exhausted critique or with an open `BLOCKING` finding
  (`RunStartCritique`, `refusal`, `src/cli/run.rs`). A finding closes when a decision that
  governs the spec names it in `resolves` (`open_findings`).
- The critic runs with read-only tools and can record nothing (`CRITIC_TOOLS`,
  `CRITIC_DENIED_TOOLS`). Its prompt is `spec_critique_prompt`, built from registered texts
  (`CRITIQUE_FRAMING` and the three beside it, `crates/rigger-domain/src/prompt_surface.rs`); it
  carries the questions already asked about the spec and the answers that stand
  (`questions::read_about`), and it voids the persona's duties that conflict with critiquing.
- A workflow names who builds, tests and reviews a piece: the agent of its fan-out stage, its
  `defaults.test_author`, and the lenses of `defaults.review`
  (`crates/rigger-domain/src/config.rs`).
- A decision that governs a spec is recorded with `rigger emit DecisionMade` and names the spec
  in `governs`. Whether a record was made at a terminal or by a spawn is one rule,
  `made_at_a_terminal` (`crates/rigger-domain/src/questions.rs`).

## Constraints

**The seats.** The seats of a spec's meeting are the workflow's own: the critic, the agent of
the fan-out stage, the declared test author and each lens of the default review panel, each
once. A workflow that names fewer has fewer seats. A workflow with no critic is refused as
today. Everything below is read with the seats the workflow names when the call or the launch is
made: a seat added since owes its turn, and a seat removed is not waited for.

**A turn.** A turn is a seat's words on one text, not a verdict: no severity, no finding line,
no approval. It is `Nothing to add.` when its words, with the blank space around them removed,
are exactly that; anything else is a remark. Where a seat has two turns on a text, its last is
the one started later.

**Owing a turn.** A seat owes a turn on a text when it has no turn on that text, when its last
turn on it was a remark, or when something that changes what it is handed was recorded after
that turn was started: another seat's remark on that text, a terminal's decision governing the
spec, a question asked about the spec or its words stated again, or an answer that stands. An
answer that does not stand, as one that says the answer is not known, changes nothing a seat is
handed and makes no seat owe a turn. What counts is what was on the record when the seat was
started, not when its words came back. A remark on the text that a cold read was not handed
counts as recorded after it, so that critic owes a second turn.

**Settled.** A text is settled at the first moment no seat owes a turn on it, reading the whole
record with the seats the workflow names now, and it stays settled whatever is recorded after
that moment. Only a change to the text opens a new one. So where a seat was added after two
others had nothing to add and a decision was recorded between, no such moment has yet been: the
two owe a turn again, for they were not handed that decision.

**Closed by the author.** The author can close the meeting on a text: a terminal's decision that
governs the spec and names that text's critique (`critique-<hash>`) in `resolves`. It counts
only if every seat already had a turn on that text when it was recorded; one recorded earlier
never takes effect later, and such a close, like one that names another text's critique, is a
decision like any other. On a closed text no seat owes a turn, so a call under way starts no
further seat once the close is recorded. A closed text may run. It
reads as closed by the author, naming each seat that owed a turn when the close was recorded,
never as settled, and it stays closed whatever is recorded afterwards, a decision that
supersedes the close included: changing the text is the only way back.

**A round.** One call of `rigger critique <spec>` walks the seats once in order and asks each
whether it owes a turn now; a seat that does is started and its turn recorded before the next
is asked. No seat speaks twice in a call, and no call runs a second round: whoever called it
reads the round before the next. No call is refused because a turn is live. A session whose
call was ended can record no turn, so the next call starts that seat again; two calls at once
may make a seat speak twice.

**What a seat is handed.** The text, the seats' names, every turn of this spec's meeting so far
with who made it and on which text, every terminal decision governing the spec, and the
questions asked about the spec with the answers that stand, in the order they were recorded. The
meeting does not read whether one decision supersedes another: each is handed as it was
recorded, and a decision that should call the seats back names the spec in `governs`.
The critic's first turn on each text is a cold read: it is handed what a builder in the run
will have, the text, the terminal decisions and the questions and answers, and nothing a seat
said.

**What a seat is told.** The words a seat is started with are registered prompt texts. They say
what the `spec-meeting` skill tells a seat today: speak from your seat, say what you need that
the text does not give or what you would get wrong, answer others by name, read the code when a
fact about it matters, drop a pedantic point, give no verdict and no rewrite, and say exactly
`Nothing to add.` when that is so. They also say that in the meeting the persona's other duties
do not apply, whatever the persona says: no building, no writing tests, no running gates, no
editing, no recording, no finding lines.

**How a seat runs.** As the critic runs today: its own persona and model, the critic's read-only
tools, able to record nothing, in a session of its own for each turn.

**The record.** The meeting's record is the critique's own stream. A turn there carries its
seat, the hash of the text it was made on and the spec's path, so the turns made on an earlier
text of the same path are part of the same meeting. A spec at a new path starts a meeting with
nothing said. What a critique recorded before this lands is not a turn: a text critiqued the old
way is neither settled nor closed until its meeting is held. A run already begun is adopted as
today, with no check.

**What is added and what goes.** The author speaks by a decision that governs the spec, and by
changing the text. No command, flag, config key or event type is added. The words `BLOCKING` and
`NON-BLOCKING`, the verdict, the critic's ceiling and the `ReviewFinding` copies leave the
command and the launch check.

**Tests.** A test proves behaviour. A test that pins the words this spec changes is removed with
them, never written again to the new words, and no earlier spec is edited to match.

Hyphens, not em dashes. Nothing assumes a language, a workflow shape or an operating system.

## Done when

Each piece lands on the ones before it. The lines under a piece are what a tester checks.

- [ ] The seats of a spec's meeting are read from the workflow.
  - A function beside `critic_of` in `crates/rigger-domain/src/wave.rs` gives them in order: the
    critic, the fan-out stage's agent, the test author, then each lens.
  - A persona that fills two of those places is seated once.
  - A workflow with a critic and none of the others has one seat; one with no critic has none.
  - Until the round lands, a test is this function's only caller.
- [ ] Whether a text is settled, closed by its author or still owed turns, and by which seats, is
  one reading of the record.
  - One function in `crates/rigger-domain/src/review.rs` takes the seats, the critique stream's
    turns for the spec's path, the decisions governing the spec, the questions asked about it
    and their answers, and a text's hash, and gives that reading: settled, or closed with the
    seats that still owed a turn, or the seats that owe a turn in seat order, and whether every
    seat has had a turn on the text; and, where a close of this text was recorded too early to
    count, the seats that had no turn on the text when it was recorded. It asks `made_at_a_terminal` what was recorded at a
    terminal.
  - Rows for owing: no turn yet; a last turn that is a remark; `Nothing to add.` then another
    seat's remark on the same text; then a terminal's decision governing the spec; then a
    question about the spec; then an answer; then only other seats' `Nothing to add.`; a
    decision recorded after a seat was started and before its words came back; a decision
    recorded by a spawn, which makes no seat owe a turn; a turn on an earlier text of the same
    path; two turns of one seat where the one started later finished first; a pass recorded
    before this spec, which is no seat's turn.
  - Rows for settled and closed: a text stays settled after a later decision, question or
    remark; a close recorded after every seat's first turn on the text counts, and later words do
    not undo it; a close recorded before the last seat's first turn never counts; a seat added
    to the workflow after a text was settled or closed owes its turn and the text is neither; a
    seat removed is not waited for; two seats settle a text, a decision is recorded, a third seat
    is added and says `Nothing to add.`, and the first two owe a turn.
  - Rows for what changes nothing: an answer that does not stand; a terminal's decision that
    does not govern the spec.
  - Until the round lands, a test is this function's only caller.
- [ ] One call of `rigger critique` holds one round, and `rigger run` begins a run only on a text
  that is settled or closed by its author. These land as one piece: built apart, no new run could
  begin between them.
  - On a text with turns owed, the call walks the seats once in order; each seat that owes a
    turn when its place comes is spawned, handed what the constraints say, and its words are
    recorded on the critique stream as its turn on that text before the next seat is asked. A
    remark by one seat makes a later seat in the same call speak, and no seat speaks twice.
  - The call prints each turn as it is recorded, then says that the text is settled, or which
    seats owe a turn and that the author answers by a decision governing the spec or by changing
    the text before calling again. Once every seat has had a turn on the text it also prints the
    exact `rigger emit DecisionMade` line that closes the meeting on it; before that it does
    not. It exits 0 either way.
  - On a settled text the call spawns nothing and says so. On a closed text it spawns nothing
    and says the author closed it and which seats still owed a turn.
  - A seat whose session ends in an error or with no words has no turn recorded; the call stops
    there with that error. A turn started with nothing recorded, as an ended call leaves it,
    does not hold the next call: it starts that seat again.
  - A new run on a text that is neither settled nor closed is refused, naming the seats that owe
    a turn and `rigger critique <spec>`; once every seat has had a turn it prints the close line
    too, and where a close was recorded too early it says the close did not count and which
    seats had not spoken. The close line, run as printed, lets the run begin.
  - A new run on a settled or closed text begins. An adopted run, a run with no spec, a workflow
    with no critic and a spec outside the repository are treated as today.
  - `cmd_critique`, `CriticHost::critique`, `RunStartCritique` and `refusal` are this piece's.
    Both ask the reading of the piece before; neither reads the record another way. With it the
    finding lines, the verdict, the ceiling, the open-finding rule, the `ReviewFinding` copies
    and the texts `spec_critique_prompt` was built from have no reader left and are removed with
    their tests.
- [ ] The skills, the handbook and the personas rigger seeds describe the command as built. This
  piece changes wording only and names no test.
  - The `spec-meeting` skill says the meeting is held by calling `rigger critique`, what a round
    prints, how the author answers and closes, and when a text is settled. Its by-hand roster,
    record file and seat texts are gone.
  - `spec-preflight`, `planning-a-spec`, `rigger-resume-a-run`, the `using-rigger` skill and the
    handbook pages no longer speak of critic passes, `BLOCKING` findings or a ceiling.
  - In the personas `rigger setup` seeds, what tells a critic to critique a spec with findings
    and a verdict is gone; what serves the plan critique stays.
  - The sources are in `crates/rigger-domain/src/docs.rs` and `src/cli/setup.rs`; the committed
    copies are what this tree's binary renders. A test that proves behaviour stays: setup
    installs each skill, a rerun writes nothing, a drifted copy is reported and refreshed, the
    documents render.

## Out

- The plan critique inside a run. It is unchanged.
- This project's own agent definitions under `.rigger/agents`. They are reworded by hand when
  the binary that holds this is installed.
- Spec 204's wider meeting: any text, a meeting inside a run, a person in a seat, questions
  tracked until answered. This builds the part a launch waits on.
- Continuing a seat's earlier session for its next turn. Each turn is a new session handed the
  record.
