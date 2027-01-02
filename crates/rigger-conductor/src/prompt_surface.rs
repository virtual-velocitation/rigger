//! The conductor's and the canary's prompt texts (spec 121, criterion 16), each one `pub const`
//! whose doc comment opens with its class: the decision and finding protocols, how to raise a
//! question about the run's spec, the planner's refine protocol, the models the session host
//! offers, the adjudicator's verdict contract, the retry, review-round and gate-evidence blocks,
//! what the attempt after an answer is told, the grounding sections and their elision notes, the DAG critique and re-plan prompts, the
//! canary's review and adjudicator prompts, and how a piece's writer records its account and what
//! its reviewers are given of it. A renderer in the `conductor` module or
//! `canary_store.rs` formats from these through `fill` wherever a const carries a `{slot}`. The
//! registry types and `fill` are `rigger_domain::prompt_surface`'s.
//! The module holds the consts and their registry, [`prompt_groups`], both pure, so it compiles
//! in every lane.

/// CONTRACT: how an agent records a decision, the `rigger_emit` call and the `DecisionMade` JSON
/// shape the conductor reads; every worker prompt carries it.
pub const EMIT_PROTOCOL: &str = "Record each decision you make by calling the rigger_emit tool \
     with type \"DecisionMade\" and data:\n{\"id\":\"<short-id>\",\"summary\":\"<one \
     line>\",\"governs\":[\"<file>\"],\"supersedes\":\"<prior-id-or-empty>\"}\n";

/// FRAMING: what a recorded decision does, after [`EMIT_PROTOCOL`].
pub const EMIT_LIVE: &str =
    "This writes it to the shared event log live, so other agents see it immediately.";

/// FRAMING: the planner's role and its refine-not-re-decompose rule.
pub const PLAN_ROLE: &str = "You are the planner. The conductor has ALREADY created one baseline \
     implement unit per acceptance criterion below - the spec is decomposed by construction. \
     Your job is to REFINE that baseline, not to re-decompose it. ";

/// CONTRACT: how a split part and a refinement name the criterion they serve, the id the
/// conductor pairs a unit with its baseline by.
pub const PLAN_SPLIT_ID_ECHO: &str = "Each part of a split echoes the split criterion's id and \
     ends its `criterion` text with an OWNS sentence naming its part.\nEach criterion below \
     is shown with a STABLE id in [brackets]. When your unit serves a criterion, your unit \
     SUPERSEDES (replaces) that criterion's baseline - it does NOT run alongside it - so identify \
     the criterion you serve by ECHOING its id: copy the id shown in brackets next to that \
     criterion into the `criterion_id` field (the brackets are display delimiters - the \
     conductor accepts the id with or without them). ";

/// FRAMING: what the conductor does with the echoed id and what a wrong one costs.
pub const PLAN_PAIRING: &str = "The conductor pairs your unit with its baseline by that id, so \
     even if you reword or truncate the criterion text in `criterion`, the correct id still \
     supersedes the one baseline (no duplicate). A wrong or missing `criterion_id` is what makes \
     your unit run as an EXTRA unit on top of the baseline (duplicated work). ";

/// CONTRACT: the units a planner proposes, one for every criterion, and what each one's
/// `criterion` field carries: the criterion word for word, then the OWNS sentence that lists
/// the unit's files.
pub const PLAN_COPY_TEXT: &str = "Propose a unit for every criterion, one you would leave as its \
     baseline included. In `criterion`, copy the criterion's text word for word, then add one \
     sentence that begins with the word OWNS and lists each file the unit changes as a \
     backticked path (in a part of a split it is the one OWNS sentence that names the part). The \
     conductor keeps that sentence only where `criterion` opens with the criterion's exact \
     words, and a unit which names no file starts with none. ";

/// FRAMING: what several units echoing one id do.
pub const PLAN_REAL_SPLIT: &str =
    "Several units echoing the SAME id (a real split) all run and replace the one baseline.\n";

/// CONTRACT: how the planner proposes a unit, the `rigger_emit` call and the `UnitProposed` JSON
/// shape the conductor harvests, `{implementer}` holding the implementer agent id, and what its
/// `run_at` states and an entry left out of it keeps.
pub const PLAN_UNIT_PROPOSED: &str = "Propose each unit by calling the rigger_emit tool \
     with type \"UnitProposed\" and data:\n{\"id\":\"<short-id>\",\"agent\":\"{implementer}\",\
     \"criterion\":\"<the spec criterion it serves>\",\"criterion_id\":\"<the id shown in \
     [brackets] next to that criterion>\",\"needs\":[\"<unit ids it depends on>\"],\
     \"run_at\":{\"<agent id>\":{\"models\":[\"<the model to run on>\",\"<the model to use when \
     the one before it is unavailable>\"],\"effort\":\"<the effort to run at>\",\"why\":\"<why, in \
     one sentence>\"}}}\n`run_at` states, by agent id, the models, the effort or both that agent \
     runs at in this unit, and why. An entry replaces that agent's earlier entry for the unit \
     whole, an agent id left out keeps its earlier entry, and an agent with no entry runs at its \
     persona's own model and effort.\n";

/// CONTRACT: the keys of a proposal's `run_at`, `{agents}` holding the agent ids of a unit the
/// fan-out template shapes; left out when it holds none.
pub const PLAN_UNIT_AGENTS: &str = "A unit's `run_at` is keyed by these agent ids: {agents}. A \
     proposal that names another `agent` keys that agent's entry by its own id.\n";

/// FRAMING: the lead-in to the models the session host offers, one [`HOST_MODEL_ROW`] each.
pub const HOST_MODELS_LEAD: &str =
    "The models the session host offers, as it states them, each with its effort levels:\n";

/// FRAMING: one model the session host offers, its `{value}`, its `{description}` and its
/// `{efforts}`, or [`HOST_MODEL_NO_EFFORTS`] where the host states none.
pub const HOST_MODEL_ROW: &str = "- {value}: \"{description}\" (efforts: {efforts})\n";

/// FRAMING: the efforts of a model the host states none for.
pub const HOST_MODEL_NO_EFFORTS: &str = "none stated";

/// FRAMING: what stands for the models when the session host's list was not read.
pub const HOST_MODELS_UNKNOWN: &str = "The session host's list of offered models is unknown.\n";

/// FRAMING: what an unmatched id does, and that every proposed unit runs the fan-out template's
/// gates.
pub const PLAN_UNMATCHED: &str = "A unit whose `criterion_id` is none of the ids below still \
     runs, but as a genuinely-new sub-unit that the conductor flags as unmatched. Every unit you \
     propose - a refinement, a split, or a new sub-unit - automatically runs the fan-out \
     template's own gates; you never need to name them.\n\n";

/// CONTRACT: the acceptance criteria a proposal echoes, `{criteria}` holding one `- [{id}]
/// {text}` line per criterion, or [`PLAN_NO_CRITERIA`] when the spec enumerates none.
pub const PLAN_CRITERIA_LEAD: &str = "The acceptance criteria to refine against (echo the [id] \
     shown next to each criterion into that unit's `criterion_id`, and copy the text word for \
     word into `criterion`):\n{criteria}";

/// FRAMING: what fills [`PLAN_CRITERIA_LEAD`]'s `{criteria}` when the spec enumerates no
/// criterion.
pub const PLAN_NO_CRITERIA: &str = "(no enumerated acceptance criteria)";

/// CONTRACT: the `upheld` list an adjudicator's verdict line carries and its shape.
pub const UPHELD_PROTOCOL: &str = " Your verdict line lists as \"upheld\":[\"<finding id>\"] \
     every finding you agree is real, a note as well as a blocking one:";

/// FRAMING: what the upheld notes become, closing [`UPHELD_PROTOCOL`]'s sentence.
pub const UPHELD_NOTES: &str = " the upheld notes are the run's notes, fixed once by the \
     workflow's check-in stage where it has one.";

/// FRAMING: the run notes block's header, printed to the check-in stage only when the run's
/// review upheld a note.
pub const RUN_NOTES_HEADER: &str = "\n\nRUN NOTES: the review of this run upheld these findings:\n";

/// FRAMING: what the check-in stage does with the run notes, closing their block.
pub const RUN_NOTES_CLOSING: &str =
    "Fix every note that is still true; leave a note that is false or already fixed.\n";

/// FRAMING: the header of what the gates a check-in starts with found, printed to its writer only
/// when one was red.
pub const RED_GATES_HEADER: &str = "\n\nRED GATES: this check-in's gates ran on the merged tree \
     before you started, and these were red:\n";

/// FRAMING: what the writer does with the red gates, closing their block.
pub const RED_GATES_CLOSING: &str = "Put right what each of them found, where it still stands; \
     they run again once you hand your work over.\n";

/// FRAMING: a re-run's task after the emit guard refused its record: the role's `{prompt}`,
/// then the refusal, `{refusal}` holding the emit tool's recorded refusal.
pub const REFUSED_RECORD_NOTE: &str =
    "{prompt}\n\nYour previous run's record was refused: {refusal}; emit it again correctly.";

/// CONTRACT: how an author session (the implementer, a speculation lane, the test author) hands
/// its work over, `{line}` holding [`AUTHOR_HANDOVER_LINE`]: the conductor checkpoints the
/// attempt only once the session's final message ends with that line, after anything else the
/// session prints, whatever its persona asks it to report.
pub const AUTHOR_HANDOVER: &str = "\n\nWhen your work is complete, end your final message with \
     this line, alone on the last line: {line}\nIt comes after everything else you print, \
     whatever your persona asks you to report: put any report above it. Write it only once the \
     work is done: a session that ends without it is treated as stopped mid-work and is run \
     again.";

/// CONTRACT: how a piece's writer (the implementer, a speculation lane) records its account before
/// it hands its work over (spec 218), ahead of [`AUTHOR_HANDOVER`], `{shape}` holding
/// [`ACCOUNT_SHAPE`], `{unit}` the piece's id and `{files}` the [`ACCOUNT_FILES`] it owes with it, if
/// any: the hand-back is refused where the session that made it recorded none.
pub const AUTHOR_ACCOUNT: &str = "\n\nBefore you hand your work over, record your account of it by \
     calling the rigger_emit tool with type \"DecisionMade\" and data:\n{\"id\":\"account-{unit}\",\
     \"summary\":\"<your account>\",{shape},\"unit\":\"{unit}\",\"not_done\":\"<what was asked and not \
     done, or empty>\"{files}}}\nYour account says, in a few plain sentences for a person who does not read \
     code, what your change does to the system as a whole and why: what is different now, never \
     which files or functions changed. \"The system behaves as before; this makes X easier to \
     change\" is an account, and so is one that says the work was already there. Your reviewers \
     read it with the change. Every hand-back needs its own: record it again in this session where \
     an earlier one stands, in the same words where nothing it says has changed. Work handed over \
     without one is not taken, and you are run again.";

/// CONTRACT: how a piece's account opens in the data [`AUTHOR_ACCOUNT`] shows, by which the
/// conductor tells a prompt that asked for one from a prompt recorded before any did.
pub const ACCOUNT_SHAPE: &str = "\"account\":{\"of\":\"piece\"";

/// CONTRACT: how the check-in records its run's closing account before it hands its work over (spec
/// 218), where [`AUTHOR_ACCOUNT`] stands for a piece's writer, `{shape}` holding [`CLOSING_SHAPE`],
/// `{run}` the run's id and `{files}` as there.
pub const CLOSING_ACCOUNT: &str = "\n\nBefore you hand your work over, record the run's closing \
     account by calling the rigger_emit tool with type \"DecisionMade\" and data:\n{\"id\":\
     \"closing-account-{run}\",\"summary\":\"<the whole run in a few sentences>\",{shape},\"run\":\
     \"{run}\",\"planned\":\"<what the run set out to do>\",\"delivered\":\"<what of it is done>\",\
     \"changed\":\"<what was changed or dropped on the way, or that nothing was>\"{files}}}\nIt says, in \
     plain sentences for a person who does not read code, what this run as a whole does to the \
     system and why, never which files or functions changed. Write it from what the run set out to \
     do, its pieces with their accounts, and what you changed yourself, and write it where you had \
     nothing to change. Where a piece wrote over the owner's correction of what a file or a part of the \
     project is for, as you were told beside that piece, or you did so yourself, it says that the run revised \
     the owner's words, on what, and what is said of it now. It is the one account you owe. Your reviewers check it, and the record says \
     who did. Every hand-back needs its own: record it again in this session where an earlier one \
     stands, in the same words where nothing it says has changed. Work handed over without one is \
     not taken, and you are run again.";

/// CONTRACT: how a run's closing account opens in the data [`CLOSING_ACCOUNT`] shows, as
/// [`ACCOUNT_SHAPE`] for a piece's.
pub const CLOSING_SHAPE: &str = "\"account\":{\"of\":\"run\"";

/// CONTRACT: how the answers open that a writer gives about the files its work changed (spec 221), in the
/// data its ask shows, by which the conductor tells a prompt that asked for them from one that did not, as
/// [`ACCOUNT_SHAPE`] tells it of the account.
pub const FILES_SHAPE: &str = "\"files\":[{\"path\":";

/// CONTRACT: the answers in the data [`AUTHOR_ACCOUNT`] and [`CLOSING_ACCOUNT`] show, in their `{files}`
/// where the writer has a tree of its own, `{shape}` holding [`FILES_SHAPE`]; [`FILES_ASK`] says what they
/// are.
pub const ACCOUNT_FILES: &str = ",{shape}\"<a file your work changed>\",\"account\":\"<what it is \
     for>\"}]";

/// CONTRACT: what a writer answers about the files its work changed (spec 221), after its ask,
/// [`AUTHOR_ACCOUNT`] or [`CLOSING_ACCOUNT`]: which files, the kinds of answer and where each fits, that one
/// about a file the owner corrected names his correction (spec 249), and that the hand-back is refused where a
/// file has none.
pub const FILES_ASK: &str = "\n\nThe account's `files` has one answer for each file your work leaves changed \
     from where its branch began, whichever session or attempt changed it, a renamed one under its new \
     path. A test, a file you deleted and one whose account says that nobody writes it need none. An \
     answer is the file's `path`, from the top of the repository, with exactly one of these:\n\
     - \"account\":\"<words>\": what the file is for, in plain words for a person who does not read \
     code;\n\
     - \"holds\":true: your change leaves the account that exists true;\n\
     - \"no_longer\":\"<words>\": which part of the account that exists no longer holds, and why;\n\
     - \"only\":\"<words>\": what you know of a file that was there before your work and has no \
     account;\n\
     - \"not_recorded\":true: you leave such a file without one;\n\
     - \"generated\":\"<words>\": nobody writes the file, in its own words that say so.\n\
     The first and the last always fit. The second and the third fit only where an account exists, and \
     the fourth and the fifth only where none does: that is the one your own run landed last, else the \
     one that stands. `rigger graph --show <path>` tells what is on record of a file. Where two accounts \
     may be the latest and none stands, write the file's account anew.\n\
     The owner may have corrected what a file is for. His words then are the account that exists, \
     unless your own run landed an account written over them. An answer about such a file carries \
     \"correction\":\"<the id of his decision>\" beside its path, which is told with his words; without it, or \
     with an id of another, your record is refused and tells you what exists. Answer for his words as for any \
     account. Where you write the file's account anew, it replaces them once it is on the main line, so say in \
     your account of your work that it revises the owner's words.\n\
     Work handed over with a file that has no answer that fits is not taken, and you are \
     run again.";

/// FRAMING: what a writer is given, after [`FILES_ASK`], of the files it was started on that have an
/// account (spec 221) or a correction by the owner (spec 249), one [`FILE_ON_RECORD`] each in `{files}`; left
/// out where none has.
pub const FILES_KNOWN: &str = "\n\nWhat is on record of the files this work starts from:\n{files}";

/// CONTRACT: what a writer may say of a group of the code, a concept or the system (spec 221), after
/// [`FILES_ASK`]: when, its shape, that it names the owner's correction as an answer does and the piece's account
/// says so, and that no hand-back is refused for want of one.
pub const PARTS_ASK: &str = "\n\nWhere your work changes what a whole part of the project is for, the \
     account says that too, under `parts` beside `files`, one entry for each such part:\n\
     \"parts\":[{\"of\":\"group\",\"member\":\"<one file, definition or document in it>\",\"account\":\"<what it is \
     for>\"}]\nA part is a group of the code (`group`), a concept (`concept`) or the system as a whole \
     (`system`, which names no member). `rigger graph --show <path>` names the group and the concepts a \
     file is in, and `rigger graph --show .` reads what the system is for. The member is an id of the \
     graph, never the number or the name of the part; of a file several concepts cite, name instead a \
     document or a definition in the one you mean. The part is taken as your tree has it by then, so a \
     file or a definition your work added may be named too, though `--show` names no part of it before it \
     lands. Where the owner corrected what the part is for, the entry carries his `correction` as an answer about \
     a file does, and your account of your work says that it revises the owner's words. Write one only \
     where what the part is for has changed or nobody has said it and your work made it so. Work handed over without one is taken, and \
     your reviewers look for one that is owed.";

/// FRAMING: what a writer is given, after [`FILES_KNOWN`], of the groups and the concepts the files it was
/// started on are in and of the system, where they have an account (spec 221) or a correction by the owner
/// (spec 249), one [`FILE_ON_RECORD`] each in `{parts}`; left out where none has.
pub const PARTS_KNOWN: &str =
    "\n\nWhat is on record of the system, and of the groups and concepts the \
     files this work starts from are in:\n{parts}";

/// FRAMING: what an agent given the decisions that govern its files is given of the owner's corrections (spec 249)
/// of those files, of the system and of the groups and concepts those files are in, one [`FILE_ON_RECORD`] each in
/// `{corrections}`; left out where none exists for its run.
pub const CORRECTIONS_KNOWN: &str =
    "\n\nWhat the owner says these files and the parts of the project they \
     are in are for. His words are a ruling: plan by them and judge by them.\n{corrections}";

/// FRAMING: what is on record of the file `{path}`, in [`FILES_KNOWN`], [`FILES_SILENT`] and
/// [`CORRECTIONS_KNOWN`]: its account, the owner's correction of it or that none stands, in `{told}`, one line each, as `rigger graph --show` gives it.
pub const FILE_ON_RECORD: &str = "- {path}\n{told}";

/// FRAMING: what the check-in and its reviewers are given of the run whose closing account it is (spec
/// 218): what the run set out to do in `{criteria}`, one line each or [`PLAN_NO_CRITERIA`], and one
/// [`RUN_PLAN_PIECE`] each piece of its plan in `{pieces}`, with each [`RUN_PLAN_REVISED`] of the run.
pub const RUN_PLAN: &str = "\n\nTHIS RUN, which its closing account is of, set out to do:\n\
     {criteria}Its plan's pieces, each with its writer's account:\n{pieces}";

/// FRAMING: one piece of [`RUN_PLAN`]: its id in `{unit}`, whether it landed in `{stands}`, what it
/// serves in `{serves}` and [`RUN_PLAN_ACCOUNT`] or [`RUN_PLAN_NO_ACCOUNT`] in `{account}`.
pub const RUN_PLAN_PIECE: &str = "- {unit} ({stands}), for: {serves}\n  {account}\n";

/// FRAMING: a piece's account in [`RUN_PLAN_PIECE`], its slots [`REVIEW_ACCOUNT`]'s.
pub const RUN_PLAN_ACCOUNT: &str = "{summary} Asked and not done: {not_done}";

/// FRAMING: what [`RUN_PLAN_PIECE`] says of a piece that has no account.
pub const RUN_PLAN_NO_ACCOUNT: &str = "No account of it is recorded.";

/// FRAMING: after [`RUN_PLAN_PIECE`], each account the piece `{unit}` wrote over the owner's correction of a file
/// or a part of the project (spec 249), which is `{part}`, that now exists for the run: his words in `{owners}` and
/// the account's in `{words}`; left out where the run wrote over none.
pub const RUN_PLAN_REVISED: &str =
    "  {unit} wrote over the owner's correction of {part}. His words: \
     {owners}\n  The account it wrote, which replaces them once it is on the main line: {words}\n";

/// FRAMING: the task a rerun continues an author session with after that session's last result
/// ended without its hand-over line, before [`AUTHOR_HANDOVER`].
pub const MISSED_HANDOVER: &str = "Your last result ended without the hand-over line, so rigger \
     has not taken your work. Finish the work if it is unfinished, then hand it over.";

/// FRAMING: the task a rerun continues a piece's writer's session with after it handed back with no
/// account of its work, before [`AUTHOR_ACCOUNT`].
pub const MISSED_ACCOUNT: &str = "Your last result came with no account of your work, so rigger \
     has not taken it. Finish the work if it is unfinished, record its account, then hand it over.";

/// FRAMING: the task a rerun continues a check-in's session with after it handed back with no closing
/// account of its run, before [`CLOSING_ACCOUNT`].
pub const MISSED_CLOSING_ACCOUNT: &str =
    "Your last result came with no closing account of the run, \
     so rigger has not taken it. Finish the work if it is unfinished, record the closing account, \
     then hand it over.";

/// FRAMING: the task a rerun continues a writer's session with after it handed back with its account and no
/// answer for each file it changed (spec 221), before [`FILES_SILENT`] and its ask.
pub const MISSED_ANSWERS: &str = "Your last result came with an account that does not answer for every \
     file your work changed, so rigger has not taken it. Finish the work if it is unfinished, record \
     the account again, whole, with an answer that fits for each of them, then hand it over.";

/// FRAMING: the files a writer handed back, or a builder left in its unit's meeting, with no answer that
/// fits (spec 221), one [`FILE_ON_RECORD`] each in `{files}`, [`FILE_ANSWERED_BEFORE`] after one an
/// earlier attempt answered for.
pub const FILES_SILENT: &str =
    "\n\nThese files have no answer that fits, each with what is on record \
     of it:\n{files}";

/// FRAMING: what is said of a file in [`FILES_SILENT`] that an earlier attempt of the piece answered for.
pub const FILE_ANSWERED_BEFORE: &str = "  An earlier attempt of this work answered for it, and a \
     rejected attempt's answers do not count.\n";

/// FRAMING: what a rerun is told that does not continue the session that missed its hand-over, in its fresh
/// prompt or the task an earlier attempt's session goes on with: the worktree holds that session's partial work.
pub const PRIOR_PARTIAL_WORK: &str = "\n\nA prior session on this task ended without handing \
     its work over: this worktree holds that session's partial, uncommitted work. Read it (`git \
     status`, `git diff`) and finish from it rather than starting over.";

/// FRAMING: what a writer is told after [`PRIOR_PARTIAL_WORK`] of the sessions of its attempt whose account the
/// emit guard refused for not naming what exists (spec 249), which they had not been told: each refusal of the
/// guard's in `{refusals}`, the oldest first, an empty line between two.
pub const UNTOLD_REFUSALS: &str =
    "\n\nAn account of this work was refused, for what its session had not been told. Of two refusals that \
     name one file or part, the later holds:\n{refusals}";

/// CONTRACT: the line an author's final message ends with to hand its work over, which
/// [`AUTHOR_HANDOVER`] names and the conductor's handover check reads.
pub const AUTHOR_HANDOVER_LINE: &str = "RIGGER-HANDOVER";

/// CONTRACT: the `required` list an adjudicator's reject carries on its verdict line and its
/// shape.
pub const REQUIRED_PROTOCOL: &str = " On a reject, your verdict line also lists every item the \
     next attempt must fix, as \"required\":[{\"finding\":\"<what must change>\",\"path\":\"<the \
     repo-relative file it is in>\",\"correctness\":<true for wrong code, an unmet \
     criterion, a missing test for a behaviour a criterion names or, in a meeting, a breach of the \
     engineering principles, else false>,\"pattern\":\"<the defect's shape when it recurs across \
     sites, else empty>\"}]. Where the change already held a defect when an earlier round of this \
     piece's review judged it, end its finding with \"missed in review since round <n>\", the \
     earliest such round. Look it up in the commits those rounds judged, and leave it out where you \
     cannot.";

/// CONTRACT: the `run_at` a reject may carry on its verdict line, the agent ids that key it, in
/// the `{agents}` slot, and what an entry states, replaces and leaves.
pub const NEXT_PROTOCOL: &str = " On a reject, your verdict line may also state what the unit's \
     agents run at from its next attempt on, as \"run_at\":{\"<agent id>\":{\"models\":[\"<the \
     model to run on>\",\"<the model to use when the one before it is unavailable>\"],\
     \"effort\":\"<the effort to run at>\",\"why\":\"<why, in one sentence>\"}}, keyed by these \
     agent ids: {agents}. Each entry states the models, the effort or both, and why. An entry \
     replaces that agent's earlier entry for the unit whole, an agent id left out keeps its \
     earlier entry, and an agent with no entry runs at its persona's own model and effort.";

/// FRAMING: what the attempt under review ran at, its `{choice}` holding each agent's
/// [`DAG_CHOICE`] joined by `; `, or [`DAG_NO_CHOICE`].
pub const CHOICE_THIS_ATTEMPT: &str =
    "\nWhat this attempt's agents were chosen to run at: {choice}\n";

/// FRAMING: what the harness enforces of every review tier, a lens, the adversary and the
/// adjudicator: the reviewed worktree stays as the reviewer found it.
pub const REVIEWER_DISCIPLINE: &str = " Never write to this unit's own worktree - it is the tree \
     being judged, not yours to edit. Leave the unit's worktree exactly as you found it.";

/// FRAMING: the build cache a reviewer's reproduction builds into, printed only when the
/// reviewer's spawn carries a review cache of its own.
pub const REVIEWER_BUILD_CACHE: &str = " A reproduction builds into the build cache your spawn \
     carries: your own review cache, never the cache the unit's gates use.";

/// CONTRACT: how a lens or the adversary records a finding, the `rigger_emit` call, the
/// `ReviewFinding` JSON shape and the `by` attribution, `{actor}` holding the reviewer's role.
pub const REVIEW_FINDING_PROTOCOL: &str = "Record each review finding you raise by calling the \
     rigger_emit tool with type \"ReviewFinding\" and data:\n{\"id\":\"<short-id>\",\"by\":\
     \"{actor}\",\"summary\":\"<one line>\",\"about\":[\"<file>\"]}\nThe `by` field ATTRIBUTES \
     the finding to you - keep it EXACTLY as \"{actor}\" so the review-quality metrics can \
     measure your findings' survival even when you run out-of-process (where the conductor \
     stamps no actor for you). ";

/// FRAMING: what a recorded finding does, after [`REVIEW_FINDING_PROTOCOL`].
pub const REVIEW_FINDING_LIVE: &str = "This writes the finding to the shared context graph live, \
     so the adversary, the adjudicator, and your fellow reviewers see it immediately (via \
     grounding and rigger_peers).";

/// FRAMING: the code-neighborhood grounding section's header, printed only when the section has
/// a definition.
pub const CODE_NEIGHBORHOOD_HEADER: &str =
    "Code neighborhood of these files (definitions the run extracted into the unified graph):";

/// FRAMING: the design-intent grounding section's header, printed only when the section has a
/// node.
pub const DESIGN_INTENT_HEADER: &str = "Design intent that governs these files (the handbook rule \
     that governs them, the RA/architecture section that specifies them, the load-bearing \
     decision that constrains them, and the local rationale - reached by the one graph \
     traversal):";

/// FRAMING: the decisions grounding section's header, printed only when the section has a
/// decision.
pub const DECISIONS_HEADER: &str = "Decisions that govern these files:";

/// FRAMING: the lessons grounding section's header, printed only when the section has a lesson.
pub const LESSONS_HEADER: &str = "Lessons already learned about these files:";

/// FRAMING: the findings grounding section's header, printed only when the section has a
/// finding.
pub const FINDINGS_HEADER: &str = "Findings other reviewers have already raised about these files:";

/// FRAMING: the note a decisions, lessons or findings section closes with when it elides an
/// entry: `{elided}` entries of the `{noun}` kind, read back as `{recover}` ([`RECORD_RECOVERY`]).
pub const ELISION_NOTE_RECORDS: &str =
    "- (+{elided} older {noun}(s) elided to keep this prompt under budget - {recover})\n";

/// CONTRACT: how a reader reaches a decision, lesson or finding a capped surface left out: by
/// its id through the graph. The prompt sections' elision note, `rigger peers` and
/// `rigger graph --around`'s governance tail each name it.
pub const RECORD_RECOVERY: &str = "read one by id with `rigger graph --show <id>` (the \
     `rigger_graph` tool's `show`; its `around` on a file lists the ids)";

/// FRAMING: the note the code-neighborhood section closes with when it elides a definition,
/// `{elided}` of them, recovered with `{recover}` (a `GRAPH_AROUND_*` command).
pub const ELISION_NOTE_DEFINITIONS: &str = "- (+{elided} more definition(s) elided to keep this \
     prompt under budget - recover the full set with {recover})\n";

/// FRAMING: the note the design-intent section closes with when it elides a node, `{elided}` of
/// them, recovered with `{recover}` (a `GRAPH_AROUND_*` command).
pub const ELISION_NOTE_DESIGN_INTENT: &str = "- (+{elided} more design-intent node(s) elided to \
     keep this prompt under budget - recover the full set with {recover})\n";

/// CONTRACT: the recovery command an elision note names when the grounding seed is empty.
pub const GRAPH_AROUND_ANY: &str = "`rigger graph --around <file>`";

/// CONTRACT: the recovery command an elision note names for the one seed file `{seed}`.
pub const GRAPH_AROUND_ONE: &str = "`rigger graph --around {seed}`";

/// CONTRACT: the recovery command an elision note names for several seed files, `{seeds}`
/// holding them space-separated.
pub const GRAPH_AROUND_EACH: &str = "`rigger graph --around <file>` on each of: {seeds}";

/// FRAMING: the spec the run was started from, its `{path}` one that opens from where the agent
/// works; printed once in each agent's first task text, right before [`TASK_BLOCK`] where the text
/// has one, else as its first line, and never in a run started with no spec.
pub const SPEC_LINE: &str = "SPEC: {path}\n";

/// CONTRACT: how an agent raises a question about the run's spec (spec 201), the `rigger_emit`
/// call and the `DecisionMade` JSON shape the emit guard takes as a question, `{spec}` holding
/// the spec's path as a JSON string, and how it claims that one holds its piece, the shape each
/// ground is shown in (spec 202); printed once in each agent's first task text, and never in a
/// run started with no spec.
pub const QUESTION_ASK: &str = "\n\nRaise a question about this spec by calling the rigger_emit \
     tool with type \"DecisionMade\" and data:\n{\"id\":\"<new-short-id>\",\"summary\":\"<the \
     question, one line>\",\"question\":{\"spec\":{spec},\"quote\":\"<the words of the spec it is \
     about>\",\"choices\":[{\"choice\":\"<one choice>\",\"leads_to\":\"<what it leads \
     to>\"},{\"choice\":\"<another choice>\",\"leads_to\":\"<what that one leads \
     to>\"}],\"recommends\":\"<one choice>\"}}\nA question is not a finding. It \
     needs every part shown, with at least one choice; `recommends` is spelled as the `choice` it \
     recommends is; and it carries no `governs`, `supersedes` or `owed`. Where the spec says \
     nothing on a point, quote the nearest words and say in the summary that the spec is silent \
     there. A question holds no work by itself. It can claim to hold the piece you are working \
     on, by a `claim` beside its `question` that shows one of these \
     grounds:\n{\"ground\":\"contradiction\",\"texts\":[{\"quote\":\"<one \
     text>\",\"at\":\"<where it stands>\"},{\"quote\":\"<the text against \
     it>\",\"at\":\"<where that one \
     stands>\"}]}\n{\"ground\":\"contradiction\",\"forces\":\"<the words that force the change \
     to leave something broken or false>\"}\n{\"ground\":\"harm\",\"harm\":\"<the harm that \
     cannot be undone>\"}\n{\"ground\":\"unclear\",\"quote\":\"<the \
     words>\",\"readings\":[\"<one reading>\",\"<another reading>\"]}\nOnly the agents that \
     write a piece's code and tests claim unclear words on it. To claim on an open question \
     already asked, record a \"DecisionMade\" of a new `id` and that `claim`, with the question's \
     id as the claim's `question`.";

/// FRAMING: the unit's task block, its `{name}` and its criterion `{criterion}` verbatim, printed
/// only for a non-producer stage that owns a criterion.
pub const TASK_BLOCK: &str =
    "UNIT: {name}\nACCEPTANCE CRITERION (what this unit must deliver):\n{criterion}\n\n";

/// FRAMING: a re-entry after a halted spawn, naming the `{commit}` its uncommitted work was
/// captured as; printed only when a halted spawn's tree was captured.
pub const PRIOR_HALTED: &str = "A prior incarnation of this spawn was halted before it could \
     report; its uncommitted work is captured as commit {commit} on your branch. Finish and \
     report; do not start over.\n";

/// FRAMING: git's `{refusal}` of a step on the work in the tree, printed only when git refused
/// one; never under the retry header, since no check judged that work.
pub const PRIOR_REFUSED: &str = "Git refused a step on the work in your tree: {refusal}\nThat \
     work is still in your tree. Fix what git refused and carry on - do not start over.\n";

/// FRAMING: the retry header, printed only when a gate, unanswered-file, review, REQUIRED or contradiction
/// cause is set.
pub const PRIOR_RETRY_HEADER: &str =
    "Your previous attempt failed the checks below. Fix exactly these - do not start over:\n";

/// FRAMING: one failed gate's `{evidence}`, once per gate the previous attempt failed.
pub const PRIOR_GATE: &str = "Your previous attempt failed these gates: {evidence}\n";

/// FRAMING: the `{files}` the previous attempt's builder changed in the piece's meeting and never answered
/// for (spec 221), printed only when it failed on them.
pub const PRIOR_UNANSWERED: &str = "Your previous attempt never answered for what it changed in: \
     {files}. Answer for every file the piece leaves changed, since that attempt's answers do not \
     count.\n";

/// FRAMING: the review rejection's `{reason}`, printed only when review rejected.
pub const PRIOR_REVIEW: &str = "Your previous attempt was rejected by review: {reason}\n";

/// FRAMING: the lead-in to the REQUIRED items, printed only when the REQUIRED list is non-empty.
pub const PRIOR_REQUIRED_LEAD: &str = "REQUIRED - review holds the next round to each of these:\n";

/// CONTRACT: the label a REQUIRED pattern item's line opens with, its `{shape}`, before the
/// block's record sentence ([`PRIOR_PATTERN`] or [`ROUND_PATTERN`]); printed only for an item
/// with a pattern shape.
pub const PATTERN_LABEL: &str = "  PATTERN: {shape}. ";

/// CONTRACT: the audit record a REQUIRED pattern item asks for, the `DecisionMade` id `{audit}`,
/// after [`PATTERN_LABEL`]; printed only for an item with a pattern shape.
pub const PRIOR_PATTERN: &str = "Record DecisionMade `{audit}` for it.\n";

/// FRAMING: the reverted-change sentence and its `{contradiction}`, printed only on a
/// compensation re-entry.
pub const PRIOR_CONTRADICTION: &str = "A later unit's work proved your integrated change wrong; \
     your integrating commit was REVERTED off the run branch. Fix exactly this contradiction: \
     {contradiction}\n";

/// FRAMING: what opens the prompt of each agent of the attempt that follows an answer (spec 202):
/// each question that held its piece, a questions::told row each, in `{questions}`.
pub const WAITED: &str = "This piece of work waited for an answer and goes on with it. Each \
     question that held it, opening with the answer that stands:{questions}\n";

/// FRAMING: after [`WAITED`], that review had approved the piece's work as it began to wait.
pub const WAITED_APPROVED: &str = "Review had approved its work when it began to wait.\n";

/// FRAMING: after [`WAITED`], that no review had approved the piece's work as it began to wait.
pub const WAITED_NOT_APPROVED: &str = "Its work was not approved when it began to wait.\n";

/// FRAMING: after whether its work was approved, what the piece had still to repair as it began to
/// wait, a line each, in `{left}`.
pub const WAITED_LEFT: &str = "Still to repair when it began to wait:\n{left}";

/// FRAMING: the merge conflict in `{paths}` that a landing stopped at as its piece began to wait,
/// among what was still to repair.
pub const WAITED_CONFLICT: &str = "integrate conflict unresolved; still unmerged: {paths}";

/// FRAMING: in place of [`WAITED_LEFT`], that nothing was found to repair.
pub const WAITED_LEFT_NOTHING: &str =
    "No check or review had left anything to repair when it began to wait.\n";

/// FRAMING: a later review round's lead-in: the commit `{base}` the earlier round's reviewers were last
/// asked on and the `{delta}` changed since, [`DELTA_NONE`] when nothing changed.
pub const ROUND_LEAD_IN: &str = "\n\nLATER REVIEW ROUND: an earlier round's reviewers last judged \
     this unit at {base}, and it was sent back. Review the change since - it changed {delta}; the \
     REVIEW PACKET holds its commits and hunks - and whether each item that round required is now \
     fixed.\n";

/// FRAMING: what fills a changed-paths slot when the delta is empty.
pub const DELTA_NONE: &str = "nothing";

/// FRAMING: the line a later review round prints when the earlier round required no item.
pub const ROUND_REQUIRED_NONE: &str = "That round required no item.\n";

/// FRAMING: the header over the items the earlier round required, printed only when it required
/// one.
pub const ROUND_REQUIRED_HEADER: &str = "The items that round REQUIRED:\n";

/// CONTRACT: the implementer's audit record `{audit}` for a REQUIRED pattern item, after
/// [`PATTERN_LABEL`]; printed only for an item with a pattern shape.
pub const ROUND_PATTERN: &str = "The implementer's audit record is DecisionMade `{audit}`.\n";

/// CONTRACT: the rule that splits a finding outside the round's delta, and the `required` list a
/// reject names.
pub const ROUND_OUTSIDE_DELTA: &str = "A finding outside that delta blocks only as a correctness \
     defect (`\"correctness\":true`); any other finding outside it is recorded for the operator \
     and never blocks. A reject this round names every item it requires in `required`.\n";

/// FRAMING: what closes a later round's block in place of [`ROUND_OUTSIDE_DELTA`] where the unit
/// is the run's check-in, whose reject keeps every item.
pub const ROUND_CHECK_IN: &str = "Every item a reject of the check-in requires holds it back, \
     inside that delta or outside it. A reject this round names every item it requires in \
     `required`.\n";

/// FRAMING: what a check-in's adjudicator is told of the closing account, after its contract.
pub const CHECK_IN_ACCOUNT: &str = "\n\nTHIS IS THE RUN'S CHECK-IN. A closing account that is \
     wrong blocks whatever its mark: reject, and name what it must say in `required`.";

/// FRAMING: what a check-in's adjudicator is told after [`CHECK_IN_ACCOUNT`] where no other
/// reviewer went before it.
pub const CHECK_IN_ALONE: &str = " No other reviewer went before you, so there is no lens or \
     adversary finding to weigh: check the closing account against the whole run, and look \
     yourself for defects in what the check-in changed, a note's fix among them. You owe no fresh \
     hunt for defects across every piece: each piece's own review approved it.";

/// FRAMING: the header over the findings a reviewer re-driven within its round already recorded
/// that round, printed only when it recorded one.
pub const ROUND_FINDINGS_YOURS: &str =
    "\n\nYou already recorded these findings this round; each stays in the log:\n";

/// FRAMING: the adjudicator's header over every finding its round recorded, printed only when the
/// round recorded one.
pub const ROUND_FINDINGS_ALL: &str = "\n\nEvery finding recorded this round, by id:\n";

/// FRAMING: the adjudicator's row for each `{role}` of its roster that recorded no finding this
/// round, after the findings the round recorded.
pub const ROUND_NO_FINDING: &str = "- {role}: recorded no finding this round\n";

/// FRAMING: the gate evidence block's header for the `{commit}` under review, printed only when a
/// gate ran on it.
pub const GATE_EVIDENCE_HEADER: &str = "\n\nGATE EVIDENCE for the commit under review (commit \
     {commit}, which `git rev-parse HEAD` prints in the unit's worktree): every gate below \
     already ran on exactly this commit.\n";

/// FRAMING: one gate's row, its `{gate}`, its `{verdict}` and its input `{digest}`.
pub const GATE_EVIDENCE_ROW: &str = "- {gate}: {verdict} (input digest {digest})\n";

/// FRAMING: the account a piece's writer recorded with the change a review round judges (spec 218),
/// ahead of the review packet: the piece in `{unit}`, the account on one line in `{summary}` and what
/// it says was asked and not done, or [`REVIEW_ACCOUNT_ALL_DONE`], in `{not_done}`.
pub const REVIEW_ACCOUNT: &str =
    "\n\nTHE WRITER'S ACCOUNT of {unit}, recorded with the change under \
     review for a person who does not read code: {summary}\nAsked and not done, by that account: \
     {not_done}\nJudge the account with the change: where the two disagree, or it leaves out \
     something its reader would want to know, that is a finding like any other.\n";

/// FRAMING: what fills [`REVIEW_ACCOUNT`]'s `{not_done}` where the account names nothing.
pub const REVIEW_ACCOUNT_ALL_DONE: &str = "nothing.";

/// FRAMING: the closing account of its run a check-in recorded with the change a review round judges
/// (spec 218), where [`REVIEW_ACCOUNT`] stands for a piece's, ahead of the run it is of
/// ([`RUN_PLAN`]), each of its words on one line. That it says where the run revised the owner's words (spec 249)
/// is its round's to judge.
pub const REVIEW_CLOSING_ACCOUNT: &str =
    "\n\nTHE RUN'S CLOSING ACCOUNT, recorded by the check-in under \
     review for a person who does not read code: {summary}\nPlanned: {planned}\nDelivered: \
     {delivered}\nChanged or dropped: {changed}\nYour round checks it, and the record says so: where \
     it disagrees with what the run set out to do, its pieces' accounts or the change, or leaves out \
     something its reader would want to know, that is a finding. So it is where a piece, as told beside it \
     below, or the check-in itself wrote over the owner's correction of what a file or a part of the project is \
     for, and the closing account does not say that the run revised his words.\n";

/// FRAMING: what the writer of `{unit}` answered, in the account it recorded with the change a review
/// round judges, about each file that leaves changed (spec 221), one [`REVIEW_ANSWER`] each in
/// `{answers}`, after [`REVIEW_ACCOUNT`] or [`REVIEW_CLOSING_ACCOUNT`]; left out where it answered about
/// none.
pub const REVIEW_ANSWERS: &str = "\nWHAT {unit} ANSWERED OF EACH FILE IT CHANGED, and beneath an answer \
     that the account of the file still holds, or no longer does, that account; and beneath any answer given \
     over the owner's correction of the file, his words, which an account written over them replaces once it \
     is on the main line:\n{answers}Judge each with the change, as the account itself.\n";

/// FRAMING: one answer of [`REVIEW_ANSWERS`]: its file in `{path}`, the key it was given under in
/// `{key}`, its words in `{words}` and the account, or the owner's correction, it is of in `{account}`, one line
/// each, or [`REVIEW_ANSWER_UNTOLD`]; each of the last two empty where it has none.
pub const REVIEW_ANSWER: &str = "- {path} ({key}){words}\n{account}";

/// FRAMING: what stands for the account an answer of [`REVIEW_ANSWERS`] is of where nothing tells which.
pub const REVIEW_ANSWER_UNTOLD: &str = "  which account that is could not be told\n";

/// FRAMING: what a reviewer of work whose writer recorded an account is told of the parts of the project
/// (spec 221), after [`REVIEW_ANSWERS`]: to look for an account that is owed, what the writer said of any,
/// one [`REVIEW_PART`] each in `{written}`, with the owner's words beneath one written over his correction (spec
/// 249), and what is on record of the system and of the groups and the concepts the files it changed are in,
/// one [`FILE_ON_RECORD`] each in `{parts}`; [`REVIEW_PARTS_NONE`] in place of none of either.
pub const REVIEW_PARTS: &str = "\nWHAT THE PARTS OF THE PROJECT ARE FOR. Whoever changes what a group of \
     the code, a concept or the system as a whole is for writes what it is for now. Nothing was refused \
     here for want of one, so look for one that is owed: where the change makes an account below untrue, \
     or gives one of these parts another purpose, and no account of that part was written with it, that \
     is a finding like any other. Beneath an account written over the owner's correction of its part stand his \
     words, which it replaces once it is on the main line.\nWritten with the change:\n{written}On \
     record of the system, and of the groups and concepts the files it changed are in:\n{parts}";

/// FRAMING: one account of a part in [`REVIEW_PARTS`]: the piece that wrote it in `{unit}`, the part in
/// `{part}` and its words in `{words}`.
pub const REVIEW_PART: &str = "- by {unit}, of {part}: {words}\n";

/// FRAMING: what stands in [`REVIEW_PARTS`] where no account of a part was written, or none is on record.
pub const REVIEW_PARTS_NONE: &str = "- none\n";

/// FRAMING: the review packet's header: the range `{base}..{head}` a review round judges, or what a
/// piece's builder changed of it in its meeting (spec 234), read from git as it is given.
pub const REVIEW_PACKET_HEADER: &str = "\n\nREVIEW PACKET: git diff {base}..{head}; {head} is the \
     commit the gate evidence names and the one an approve lands.\n";

/// FRAMING: what stands for the packet's change, `{base}..{head}`, when git could not read it.
pub const PACKET_UNREADABLE: &str = "The change could not be read here - read it with git diff \
     {base}..{head} before you judge it.\n";

/// FRAMING: the header over the packet's commits, their `{count}`.
pub const PACKET_COMMITS_HEADER: &str = "COMMITS ({count}):\n";

/// FRAMING: one commit's row: its abbreviated `{sha}` and its `{subject}`.
pub const PACKET_COMMITS_ROW: &str = "- {sha} {subject}\n";

/// FRAMING: the row counting the `{count}` commits past the packet's row caps and the read that
/// lists them from `{base}..{head}`.
pub const PACKET_COMMITS_ELIDED: &str = "- {count} more commits past the packet's cap - list \
     them with git log --oneline {base}..{head}\n";

/// FRAMING: the header over the files the unit changed over `{range}`: their `{count}` and the
/// lines their text diffs `{added}` and `{removed}`.
pub const PACKET_FILES_HEADER: &str = "CHANGED FILES in {range} ({count}; +{added} -{removed}):\n";

/// FRAMING: a text file's row: git's `{status}` letter, its `{path}` (`old -> new` for a
/// rename) and the lines it `{added}` and `{removed}`.
pub const PACKET_FILES_ROW: &str = "- {status} {path} (+{added} -{removed})\n";

/// FRAMING: a binary file's row, among the changed files and under the hunks: git's `{status}`
/// letter and its `{path}`.
pub const PACKET_BINARY_ROW: &str = "- {status} {path} (no text diff)\n";

/// FRAMING: the row counting the `{count}` changed files past the packet's row caps and the
/// read that lists them over `{range}`.
pub const PACKET_FILES_ELIDED: &str = "- {count} more files past the packet's cap - list them \
     with git diff --stat {range}\n";

/// FRAMING: a REQUIRED item's `{path}` the round's change left untouched since `{base}`, printed
/// only on a later round.
pub const PACKET_REQUIRED_UNCHANGED: &str = "- required item path {path}: unchanged since {base}\n";

/// FRAMING: the header over the hunks the packet carries and the binary files of the round's
/// change, printed only when it carries one of either.
pub const PACKET_HUNKS_HEADER: &str = "HUNKS:\n";

/// FRAMING: the header over the files the packet's budget left out of its hunks and the read
/// that fetches each from `{base}..{head}`, printed only when it left one out.
pub const PACKET_ELIDED_HEADER: &str = "ELIDED over the packet budget - read each with git diff \
     {base}..{head} -- <path> before you judge it:\n";

/// FRAMING: one elided file's row: its `{path}` and the lines it `{added}` and `{removed}`.
pub const PACKET_ELIDED_ROW: &str = "- {path} (+{added} -{removed})\n";

/// FRAMING: the conflict-resolution task for unit `{unit}`, the conflicting `{paths}` one line
/// each, and the resolve-and-commit sentences.
pub const CONFLICT_RESOLUTION: &str = "Your unit \"{unit}\"'s change was approved and gated \
     green, but integrating it hit a real merge conflict against work another unit landed on the \
     run branch meanwhile - this is not a defect in your implementation, and no remediation \
     attempt is charged for it. The run branch has already been merged into your worktree (`git \
     merge --no-commit`) and conflict markers are left in place in exactly these \
     path(s):\n{paths}\n\nResolve the conflicts in these paths only, preserving both sides' \
     intent, `git add` each resolved path, and `git commit` to complete the merge on your CURRENT \
     branch. Do not revert, discard, or re-implement any of your PRIOR commits - they stay \
     exactly as they are; you are only completing this one merge.";

/// FRAMING: a resumed sdet-author's task, `{causes}` holding what sent the unit back; printed
/// only when a cause is set.
pub const LATER_ATTEMPT: &str = "LATER ATTEMPT: the implementer has revised this unit since \
     {causes}. Bring the periphery tests in line with that change.\n";

/// FRAMING: the review cause, the commit `{base}` the round's reviewers were last asked on and the paths
/// `{changed}` since; printed only when a review round sent the unit back.
pub const LATER_ATTEMPT_REVIEW_CAUSE: &str =
    "review sent this unit back, last judged by its reviewers at {base} - `git diff {base}..HEAD` \
     since changed {changed}";

/// FRAMING: one failed gate's `{evidence}`, once per gate the previous attempt failed.
pub const LATER_ATTEMPT_GATE_CAUSE: &str = "the previous attempt failed these gates: {evidence}";

/// FRAMING: git's `{refusal}` of a step on the previous attempt's work, printed only when git
/// refused one.
pub const LATER_ATTEMPT_REFUSED_CAUSE: &str =
    "git refused a step on the previous attempt's work: {refusal}";

/// FRAMING: the round's fact, printed only on a round whose delta changed documentation only.
pub const DOC_ONLY_ROUND: &str = "This round changed documentation only.";

/// FRAMING: the retrieval facts the implement slice prints in place of the capped sections.
pub const PEERS_POINTER: &str = "\nPrior decisions, lessons, and findings about these files are \
     not inlined here to keep this prompt precise - retrieve the ones your sub-problem needs, \
     scoped to your blast-radius files, with the lookup verbs below (the full history is \
     retained in the store and any record reads by id, not truncated into this prompt).\n";

/// FRAMING: the lookup pointer's lead-in, printed on every grounding slice.
pub const LOOKUP_LEAD_IN: &str = "\nThe knowledge graph answers lookups through four verbs: ";

/// CONTRACT: the knowledge graph's lookup verbs, each with its job, and the two worked examples.
pub const LOOKUP_VERBS: &str = "`rigger graph --lookup <term>...` (each term at once from the \
     graph, a live scan of your working tree and the project's ranked prose), `rigger graph \
     --around <file|entity>` (structure: callers, callees, neighbors), `rigger graph --show \
     <entity>` (text: definition site and body), `rigger peers <file>...` (memory: decisions, \
     findings, lessons). Who calls <name>: `rigger graph --around <name>`. Where is <name> \
     defined: `rigger graph --show <name>`.\n";

/// FRAMING: the prior plan critique's rejection, `{prior_reason}`, printed only on a re-review.
pub const DAG_PRIOR_REJECT: &str =
    "A prior plan-critique REJECTED this decomposition:\n{prior_reason}\n\n";

/// FRAMING: the re-review sentence after [`DAG_PRIOR_REJECT`], printed only when a re-plan
/// proposed a unit at the round's attempt.
pub const DAG_REVISED_SINCE_REJECT: &str =
    "The planner has since revised the DAG; re-review it below.\n\n";

/// FRAMING: the re-review sentence after [`DAG_PRIOR_REJECT`], printed only when no re-plan
/// proposed a unit at the round's attempt.
pub const DAG_UNCHANGED_SINCE_REJECT: &str = "No re-plan has proposed a unit since that \
     rejection; re-review the DAG below against it.\n\n";

/// FRAMING: what closes a [`REPLAN_LEAVINGS`] lesson cut to the plan critique's budget: how to read
/// the rest by the lesson's `{id}`.
pub const DAG_LEAVINGS_CUT: &str = "... (cut to keep this prompt under budget; read the rest \
     with `rigger graph --show {id}`)";

/// FRAMING: the plan-critique gate's task.
pub const DAG_CRITIQUE_OPENER: &str = "You are the plan-critique gate. Review the PROPOSED unit \
     DAG below - the decomposition the planner produced - BEFORE any implementer runs, and judge \
     it against the decomposition rules in your persona: the CROSS-UNIT rules that per-unit \
     review cannot see.\n\n";

/// FRAMING: the header over the proposed units.
pub const DAG_UNITS_HEADER: &str = "Proposed units:\n";

/// FRAMING: one proposed unit's row: its `{name}`, its escaped `{criterion}`, its `{needs}`, its
/// blast `{radius}`, a [`DAG_FILE_LIST`], and its `{choice}`, each agent's [`DAG_CHOICE`] joined
/// by `; `.
pub const DAG_UNIT_ROW: &str = "- `{name}`: criterion=\"{criterion}\"; needs=[{needs}]; blast \
     radius=[{radius}]; run_at=[{choice}]\n";

/// FRAMING: what one of a unit's agents was chosen to run at: its escaped `{agent}` id,
/// `{models}`, `{effort}` and `{why}`.
pub const DAG_CHOICE: &str = "{agent}: {models} at {effort} (\"{why}\")";

/// FRAMING: what fills the `{choice}` of a unit row, and of [`CHOICE_THIS_ATTEMPT`], when the
/// unit holds none, and each slot of a [`DAG_CHOICE`] its choice leaves unstated.
pub const DAG_NO_CHOICE: &str = "none stated";

/// FRAMING: what fills a unit row's `{criterion}` when the unit owns none.
pub const DAG_NO_CRITERION: &str = "(no criterion)";

/// FRAMING: what fills a unit row's `{needs}` when the unit needs none.
pub const DAG_NO_NEEDS: &str = "none";

/// FRAMING: what fills a unit row's `{radius}` when no file was grounded.
pub const DAG_NO_RADIUS: &str = "(none grounded)";

/// FRAMING: a list of files: their `{count}`, the `{files}` it names and `{more}`, which holds
/// [`DAG_FILES_MORE`] when it names fewer files than it counts, else nothing.
pub const DAG_FILE_LIST: &str = "{count} file(s): {files}{more}";

/// FRAMING: how many files, `{rest}`, a [`DAG_FILE_LIST`] counts and does not name.
pub const DAG_FILES_MORE: &str = " (+{rest} more)";

/// FRAMING: the overlap line printed only when every proposed unit has a file grounded and no
/// two units share one.
pub const DAG_OVERLAP_DISJOINT: &str = "\nBlast-radius overlap (informational): every proposed \
     unit has a DISJOINT blast radius.\n";

/// FRAMING: the overlap line naming the proposed `{units}` that have no file grounded (a check-in
/// is not one), printed after what is known of the others' overlap, or alone when no two units
/// share a file.
pub const DAG_OVERLAP_UNKNOWN: &str =
    "\nBlast-radius overlap (informational): no file is grounded \
     for unit(s) {units}, so nothing is known of what they share.\n";

/// FRAMING: the overlap line printed when two units share a file and `needs` orders every two
/// units that do.
pub const DAG_OVERLAP_ORDERED: &str = "\nBlast-radius overlap (informational): every two \
     proposed units that share a file are ordered by `needs`, directly or through other units, so \
     no two of them run side by side.\n";

/// FRAMING: the overlap header printed when two units that share a file run side by side and
/// `partition: by-blast-radius` is in force for each unit of every such pair.
pub const DAG_OVERLAP_HEADER: &str = "\nBlast-radius overlap (informational - the partitioner \
     serializes these into sequential batches; a pair ordered by `needs`, directly or through \
     other units, is not listed):\n";

/// FRAMING: the overlap header printed instead of [`DAG_OVERLAP_HEADER`] when `partition:
/// by-blast-radius` is not in force for each unit of every such pair.
pub const DAG_OVERLAP_UNSERIALIZED_HEADER: &str = "\nBlast-radius overlap (informational - \
     `partition: by-blast-radius` is not in force for these units, so units sharing a file run \
     side by side unless one `needs` the other, directly or through other units; only the pairs \
     that run side by side are listed):\n";

/// FRAMING: the one row of the files in the blast radius of `{least}` or more of the plan's
/// `{units}` proposed units, a [`DAG_FILE_LIST`] in `{files}`, which the pair rows leave out.
pub const DAG_OVERLAP_COMMON_ROW: &str = "- in the blast radius of {least} or more of the {units} \
     proposed units, so left out of the pair rows below: {files}\n";

/// FRAMING: one pair of units that share a file and run side by side, `{a}` and `{other}`, and
/// what they both touch, `{shared}`: a [`DAG_FILE_LIST`] of the files outside the common row, or
/// [`DAG_OVERLAP_ONLY_COMMON`].
pub const DAG_OVERLAP_ROW: &str = "- units `{a}` and `{other}` both touch {shared}\n";

/// FRAMING: what fills a pair row's `{shared}` when the pair shares only files the common row
/// lists.
pub const DAG_OVERLAP_ONLY_COMMON: &str = "only files the common row lists";

/// FRAMING: the row counting the `{elided}` side-by-side pairs the overlap block's byte budget
/// leaves out.
pub const DAG_OVERLAP_ELIDED: &str = "- (+{elided} more side-by-side pair(s), sharing the fewest \
     files, elided to keep this prompt under budget)\n";

/// FRAMING: how to read what the plan critique's file lists, each naming at most `{named}` files,
/// and its overlap block leave out, printed only when they leave any out; [`LOOKUP_VERBS`]
/// follows.
pub const DAG_OVERLAP_RECOVERY: &str = "\nEach file list above names at most {named} files, those \
     the fewest proposed units hold first, and counts the rest. A unit's blast radius is grounded \
     from its criterion, so read the files a list leaves out, or the overlap of an elided pair, by \
     looking up that criterion's terms or a named file through the knowledge graph's lookup verbs: ";

/// CONTRACT: the verdict line and the cause contract a plan critique's reject follows,
/// `{spec_ambiguity}` holding the spec-ambiguity cause.
pub const DAG_CRITIQUE_CONTRACT: &str = "\nRender your final verdict as a JSON line: \
     {\"verdict\":\"approve\"} to release the fan-out, or {\"verdict\":\"reject\"} to send the \
     decomposition back to the planner. A reject's cause follows this gate's contract, which \
     governs it over any generic cause wording in your persona: \"cause\":\"{spec_ambiguity}\" \
     only when the upheld defect is in a criterion's own text and no decomposition can remove \
     it (two criteria that contradict under every landing order, a criterion no plan can \
     satisfy, a demanded mitigation no criterion owns); \"cause\":\"decomposition-conflict\" for \
     every defect a re-plan can fix (twin units, a missing exclusion between units, \
     a unit owning no criterion, a split the planner chose). When unsure, \
     \"cause\":\"decomposition-conflict\".\n";

/// FRAMING: the plan critique's rejection `{feedback}` a re-plan is led by, and the revise
/// sentence.
pub const REPLAN_LEAD: &str = "The plan-critique gate REJECTED your previous \
     decomposition:\n{feedback}\n\nRevise the unit DAG to resolve it, then re-emit your \
     UnitProposed refinements. ";

/// CONTRACT: what becomes of the files a re-planner changes in the plan-critique gate's review
/// tree, told to that re-planner, to the critics of the next round and in each
/// [`REPLAN_LEAVINGS`] lesson.
pub const REPLAN_FILES_DO_NOT_LAND: &str = "A re-planner's file changes do not land: the review \
     tree it works in is thrown away after the re-plan, commits and all, and only the records it \
     makes are kept.";

/// FRAMING: the lesson on the files a re-planner's session `{spawn}` changed in the review tree of
/// the plan-critique `{gate}`: the `{rule}`, [`REPLAN_FILES_DO_NOT_LAND`], then the `{files}`.
pub const REPLAN_LEAVINGS: &str = "{rule} In the review tree of the plan-critique gate \
     \"{gate}\", session {spawn} changed: {files}";

/// CONTRACT: how a re-plan's ids refine or replace the units an earlier pass proposed, and what
/// each does to a unit's `run_at`.
pub const REPLAN_ID_CONTRACT: &str = "To REFINE an existing unit, re-emit it under its EXACT \
     existing unit-id - the refinement UPDATES that unit in place: its criterion text, when \
     given, becomes the unit's text, its needs edges are replaced and its `run_at` is laid over \
     the unit's. Needs left out are dropped, so a re-emit that changes only `run_at` restates \
     them. An entry replaces that agent's earlier entry whole, and an agent id left out of \
     `run_at` keeps its earlier entry. The unit keeps the criterion it serves, so a re-emit \
     naming a DIFFERENT criterion keeps the unit's text; use a NEW unit-id ONLY for a genuinely \
     new or split unit. A NEW id serving a criterion replaces every unit an earlier pass \
     proposed for it that this pass does not re-emit, so re-emitting a refinement under a NEW id \
     drops the unit it meant to refine instead of refining it. A unit under a NEW id starts with \
     only the `run_at` its own proposal states.\n\n";

/// FRAMING: the canary item's framing, `{file}` naming the code under review and `{review}`
/// holding it.
pub const CANARY_REVIEW_HEADER: &str = "You are reviewing a micro-unit. The code under review is \
     the file `{file}`. Review it for defects and raise a finding about `{file}` for each one you \
     find.\n\n----- BEGIN {file} -----\n{review}\n----- END {file} -----";

/// FRAMING: what fills [`CANARY_REVIEW_HEADER`]'s `{file}` when the item has no anchor.
pub const CANARY_NO_ANCHOR: &str = "the code below";

/// FRAMING: the lead-in to the findings the canary adjudicator weighs.
pub const CANARY_FINDINGS_LEAD: &str = "\n\nThe review tiers raised these findings, in order:\n";

/// FRAMING: the line the canary adjudicator reads when no tier raised a finding.
pub const CANARY_NO_FINDINGS: &str = "(no findings were raised)\n";

/// CONTRACT: the verdict line the canary adjudicator renders, which `verdict_approves` reads.
pub const CANARY_VERDICT: &str = "\nRender your gating verdict as a single JSON line: \
     {\"verdict\":\"approve\"} to integrate, or {\"verdict\":\"reject\"} to send it back.";

/// The conductor's and the canary's groups by surface, each named by its renderer and listing
/// every group its render prints, a sub-renderer's and a slot-filling group's included, in
/// render order.
pub fn prompt_groups() -> &'static [rigger_domain::prompt_surface::Group] {
    rigger_domain::prompt_groups![
        "conductor::emit_protocol" => [EMIT_PROTOCOL, EMIT_LIVE],
        "conductor::render_plan_protocol" => [
            PLAN_ROLE,
            PLAN_SPLIT_ID_ECHO,
            PLAN_PAIRING,
            PLAN_COPY_TEXT,
            PLAN_REAL_SPLIT,
            PLAN_UNIT_PROPOSED,
            PLAN_UNIT_AGENTS,
            HOST_MODELS_LEAD,
            HOST_MODEL_ROW,
            HOST_MODEL_NO_EFFORTS,
            HOST_MODELS_UNKNOWN,
            PLAN_UNMATCHED,
            PLAN_CRITERIA_LEAD,
            PLAN_NO_CRITERIA,
        ],
        "conductor::adjudicator_contract" => [
            REVIEWER_DISCIPLINE,
            REVIEWER_BUILD_CACHE,
            UPHELD_PROTOCOL,
            UPHELD_NOTES,
            REQUIRED_PROTOCOL,
            NEXT_PROTOCOL,
            CHOICE_THIS_ATTEMPT,
            DAG_CHOICE,
            DAG_NO_CHOICE,
            HOST_MODELS_LEAD,
            HOST_MODEL_ROW,
            HOST_MODEL_NO_EFFORTS,
            HOST_MODELS_UNKNOWN,
        ],
        "conductor::review_protocol" => [
            REVIEW_FINDING_PROTOCOL,
            REVIEW_FINDING_LIVE,
            REVIEWER_DISCIPLINE,
            REVIEWER_BUILD_CACHE,
        ],
        "conductor::notes_block" => [RUN_NOTES_HEADER, RUN_NOTES_CLOSING],
        "conductor::red_gates_block" => [RED_GATES_HEADER, RED_GATES_CLOSING],
        "conductor::RefusedRecord::task" => [REFUSED_RECORD_NOTE],
        "conductor::RunCtx::spec_line" => [SPEC_LINE],
        "conductor::RunCtx::question_ask" => [QUESTION_ASK],
        "conductor::task_block" => [TASK_BLOCK],
        "conductor::PriorFailure::block" => [
            PRIOR_HALTED,
            PRIOR_REFUSED,
            PRIOR_RETRY_HEADER,
            PRIOR_GATE,
            PRIOR_UNANSWERED,
            PRIOR_REVIEW,
            PRIOR_REQUIRED_LEAD,
            PATTERN_LABEL,
            PRIOR_PATTERN,
            PRIOR_CONTRADICTION,
        ],
        "conductor::waited_block" => [
            WAITED,
            WAITED_APPROVED,
            WAITED_NOT_APPROVED,
            WAITED_LEFT,
            WAITED_LEFT_NOTHING,
        ],
        "conductor::stood" => [WAITED_CONFLICT],
        "conductor::ReviewRound::block" => [
            ROUND_LEAD_IN,
            DELTA_NONE,
            ROUND_REQUIRED_NONE,
            ROUND_REQUIRED_HEADER,
            PATTERN_LABEL,
            ROUND_PATTERN,
            ROUND_OUTSIDE_DELTA,
            ROUND_CHECK_IN,
        ],
        "conductor::check_in_contract" => [CHECK_IN_ACCOUNT, CHECK_IN_ALONE],
        "conductor::round_findings_block" => [ROUND_FINDINGS_YOURS, ROUND_FINDINGS_ALL, ROUND_NO_FINDING],
        "conductor::gate_evidence_block" => [GATE_EVIDENCE_HEADER, GATE_EVIDENCE_ROW],
        "conductor::account_block" => [REVIEW_ACCOUNT, REVIEW_ACCOUNT_ALL_DONE],
        "conductor::closing_block" => [REVIEW_CLOSING_ACCOUNT],
        "conductor::RunCtx::answers_block" => [REVIEW_ANSWERS, REVIEW_ANSWER, REVIEW_ANSWER_UNTOLD],
        "conductor::RunCtx::parts_block" => [
            REVIEW_PARTS,
            REVIEW_PART,
            REVIEW_PARTS_NONE,
            FILE_ON_RECORD,
        ],
        "conductor::run_plan_block" => [
            RUN_PLAN,
            PLAN_NO_CRITERIA,
            RUN_PLAN_PIECE,
            RUN_PLAN_ACCOUNT,
            REVIEW_ACCOUNT_ALL_DONE,
            RUN_PLAN_NO_ACCOUNT,
            RUN_PLAN_REVISED,
        ],
        "conductor::ReviewPacket::block" => [
            REVIEW_PACKET_HEADER,
            PACKET_UNREADABLE,
            PACKET_COMMITS_HEADER,
            PACKET_COMMITS_ROW,
            PACKET_COMMITS_ELIDED,
            PACKET_FILES_HEADER,
            PACKET_FILES_ROW,
            PACKET_BINARY_ROW,
            PACKET_FILES_ELIDED,
            PACKET_REQUIRED_UNCHANGED,
            PACKET_HUNKS_HEADER,
            PACKET_ELIDED_HEADER,
            PACKET_ELIDED_ROW,
        ],
        "conductor::conflict_resolution_prompt" => [CONFLICT_RESOLUTION],
        "conductor::later_attempt_block" => [
            LATER_ATTEMPT,
            LATER_ATTEMPT_REVIEW_CAUSE,
            DELTA_NONE,
            LATER_ATTEMPT_GATE_CAUSE,
            LATER_ATTEMPT_REFUSED_CAUSE,
        ],
        "conductor::doc_only_round" => [DOC_ONLY_ROUND],
        "conductor::author_account" => [AUTHOR_ACCOUNT, ACCOUNT_SHAPE, ACCOUNT_FILES, FILES_SHAPE],
        "conductor::closing_account" => [CLOSING_ACCOUNT, CLOSING_SHAPE, ACCOUNT_FILES, FILES_SHAPE],
        "conductor::RunCtx::files_ask" => [
            FILES_ASK,
            FILES_KNOWN,
            FILE_ON_RECORD,
            PARTS_ASK,
            PARTS_KNOWN,
        ],
        "conductor::RunCtx::corrections_known" => [CORRECTIONS_KNOWN, FILE_ON_RECORD],
        "conductor::author_handover" => [AUTHOR_HANDOVER, AUTHOR_HANDOVER_LINE],
        "conductor::resume_missed" => [
            MISSED_HANDOVER,
            MISSED_ACCOUNT,
            MISSED_CLOSING_ACCOUNT,
            MISSED_ANSWERS,
        ],
        "conductor::RunCtx::silent_block" => [FILES_SILENT, FILE_ON_RECORD, FILE_ANSWERED_BEFORE],
        "conductor::RunCtx::missed_block" => [UNTOLD_REFUSALS],
        "conductor::missed_handover_note" => [PRIOR_PARTIAL_WORK],
        "conductor::write_peers_pointer" => [PEERS_POINTER, LOOKUP_LEAD_IN, LOOKUP_VERBS],
        "conductor::write_lookup_pointer" => [LOOKUP_LEAD_IN, LOOKUP_VERBS],
        "conductor::build_dag_critique_prompt" => [
            DAG_PRIOR_REJECT,
            DAG_REVISED_SINCE_REJECT,
            DAG_UNCHANGED_SINCE_REJECT,
            REPLAN_FILES_DO_NOT_LAND,
            DAG_CRITIQUE_OPENER,
            DAG_UNITS_HEADER,
            DAG_UNIT_ROW,
            DAG_NO_CRITERION,
            DAG_NO_NEEDS,
            DAG_NO_RADIUS,
            DAG_FILE_LIST,
            DAG_FILES_MORE,
            DAG_CHOICE,
            DAG_NO_CHOICE,
            DAG_OVERLAP_DISJOINT,
            DAG_OVERLAP_UNKNOWN,
            DAG_OVERLAP_ORDERED,
            DAG_OVERLAP_HEADER,
            DAG_OVERLAP_UNSERIALIZED_HEADER,
            DAG_OVERLAP_COMMON_ROW,
            DAG_OVERLAP_ROW,
            DAG_OVERLAP_ONLY_COMMON,
            DAG_OVERLAP_ELIDED,
            DAG_OVERLAP_RECOVERY,
            LOOKUP_VERBS,
            DAG_CRITIQUE_CONTRACT,
        ],
        "conductor::re_plan_lead" => [
            REPLAN_LEAD,
            REPLAN_FILES_DO_NOT_LAND,
            REPLAN_ID_CONTRACT,
        ],
        "conductor::name_leavings" => [REPLAN_LEAVINGS],
        "conductor::re_plan_leavings" => [DAG_LEAVINGS_CUT],
        "conductor::write_code_neighborhood" => [
            CODE_NEIGHBORHOOD_HEADER,
            ELISION_NOTE_DEFINITIONS,
            GRAPH_AROUND_ONE,
            GRAPH_AROUND_EACH,
        ],
        "conductor::write_design_intent" => [
            DESIGN_INTENT_HEADER,
            ELISION_NOTE_DESIGN_INTENT,
            GRAPH_AROUND_ONE,
            GRAPH_AROUND_EACH,
        ],
        "conductor::write_capped_decisions" => [
            DECISIONS_HEADER,
            ELISION_NOTE_RECORDS,
            RECORD_RECOVERY,
        ],
        "conductor::write_capped_lessons" => [LESSONS_HEADER, ELISION_NOTE_RECORDS, RECORD_RECOVERY],
        "conductor::write_capped_findings" => [
            FINDINGS_HEADER,
            ELISION_NOTE_RECORDS,
            RECORD_RECOVERY,
        ],
        "conductor::graph_around_recovery" => [
            GRAPH_AROUND_ANY,
            GRAPH_AROUND_ONE,
            GRAPH_AROUND_EACH,
        ],
        "canary_store::review_header" => [CANARY_REVIEW_HEADER, CANARY_NO_ANCHOR],
        "canary_store::adjudicator_prompt" => [
            CANARY_REVIEW_HEADER,
            CANARY_NO_ANCHOR,
            CANARY_FINDINGS_LEAD,
            CANARY_NO_FINDINGS,
            CANARY_VERDICT,
        ],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt_surface_fixtures::registry_test;

    registry_test!(every_conductor_prompt_text_is_a_group);
}
