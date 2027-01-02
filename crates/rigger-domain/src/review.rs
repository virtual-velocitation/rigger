//! The review logic: the fail-closed verdict-line reading on the result channel (re-exported from
//! [`crate::spawn`], where every lane reads it), the risk-tiered review-depth routing, the review
//! rosters, and the two kinds of meeting. A spec's (specs 229 and 232): the record of a seat's turn on
//! the critique stream ([`turns`]), where the meeting stands on one text ([`meeting`]), and who is asked
//! next and what a seat is handed or given, the meetings there are and what the console's room shows of
//! one, its decisions with the words each was made over and the orchestrators' messages among it
//! ([`MeetingRecord`]), and those meetings as a room asked for again and again holds them
//! ([`Meetings`]). A piece's, of its reviewers and its builder (spec 234): who sits in it
//! ([`PieceRoom`]) and, read from the run's record, who is asked next, whether it has settled and what a
//! seat and the decider are given ([`PieceMeeting`]), and the meetings on the pieces of every run on record as
//! the same room holds them, with what their seats recorded ([`PieceMeetings`], spec 239). Who is asked
//! is one rule for both, the differences its inputs ([`OnText`]), and so is what is read and shown of the turns
//! ([`turns_in`], [`Turns::entries`]) and of the messages ([`messages_among`]). A meeting of
//! either kind is shown as one thing ([`MeetingShown`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde_json::Value;

use crate::agent::{self, strip_failure_marker, SPAWN_BOUND_TOOLS};
pub use crate::config::{step_adjudicator, TIER_FULL, TIER_LIGHT};
use crate::config::{ReviewPanel, ReviewStep};
use crate::contextgraph::query::referenced_id;
use crate::contextgraph::{superseded, TYPE_DECISION_MADE, TYPE_GATE_VERDICT, TYPE_REVIEW_FINDING};
use crate::eventstore::{
    record_id_of, utc, Error as StoreError, Event, EventStore, Kept, Place, Position, Revision,
    TypeSelection, META_REPLAY_KEY,
};
use crate::glob::glob_matches;
use crate::labels::{any_meets, Kind, Label};
use crate::ledger;
use crate::messages::{self, Message, Sender, Standing};
use crate::metrics::{ends_on_record, MeetingEnd, META_WORKTREE_SHA};
use crate::playbooks::fnv1a_64;
use crate::prompt_surface::{
    fill, ROOM_ANSWER, ROOM_ANSWERS, ROOM_CHANGED, ROOM_CONTRACT, ROOM_DECIDER, ROOM_FORMS,
    ROOM_FRAMING, ROOM_NEXT, ROOM_NO_REQUEST, ROOM_RECORD, ROOM_RED, ROOM_RED_ROW, ROOM_REQUESTS,
    ROOM_SILENT, ROOM_TURN, SEAT_CHANGED, SEAT_CONTRACT, SEAT_DECISION, SEAT_FORMS, SEAT_FRAMING,
    SEAT_GIVEN, SEAT_NEXT, SEAT_NO_REQUEST, SEAT_QUIET, SEAT_RECORD, SEAT_REQUEST, SEAT_REQUESTS,
    SEAT_ROSTER, SEAT_SPEC, SEAT_TURN,
};
use crate::questions::{
    self, is_about, made_at_a_terminal, recorder_of, said, stamp, Asked, Choice,
};
use crate::reply::{unbroken, words_of};
use crate::run::accounts::is_an_account;
use crate::run::live::{heard_by, runs_on_record, said_run, OnRecord, PIECE_TYPES};
use crate::run::opened::may_have_moved;
use crate::run::stamp::clone_of;
use crate::run::TYPE_RUN_STARTED;
use crate::spawn::{
    attempt_of, has_ended_lenient, is_an_adjudicators, is_an_end, latest_results_lenient,
    recorded_lenient, requests, review_step_role, spawn_id, spawn_role, spawn_turn_id, turn_of,
    unit_of, Adjudication, ReviewKind, SpawnEvent, SpawnRequest, SpawnResult, ROLE_IMPLEMENTER,
    TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};
pub use crate::spawn::{has_verdict_line, verdict_approves, VERDICT_APPROVE};
use crate::spec_path::{is_one_spec, spec_name};
use crate::telling::is_listed;

/// Whether a `high_risk_paths` entry matches a blast-radius file (spec 03 / spec 13
/// unit 4). An entry matches by literal path PREFIX (so `src/` or `src/conductor`
/// flags `src/conductor.rs`) OR by the same glob semantics gate `inputs:` use (so
/// `specs/**` or `src/*.rs` work). Either match forces the FULL review panel even for
/// a small change - the "core trait / spec file" escape hatch the size threshold alone
/// would miss.
pub fn path_is_high_risk(pattern: &str, file: &str) -> bool {
    file.starts_with(pattern) || glob_matches(pattern, file)
}

/// The review tier a unit was routed to and the OBSERVABLE inputs that decided it
/// (spec 03 "adaptive review depth", spec 13 unit 4). Returned by [`route_review_tier`]
/// so `review_unit` can both run the chosen panel and LOG the routing decision with its
/// inputs ("every routing decision logged with its inputs").
pub struct TierRouting<'a> {
    /// The panel to run - the reduced light roster or the full panel.
    pub panel: &'a crate::config::ReviewPanel,
    /// [`TIER_LIGHT`] or [`TIER_FULL`].
    pub tier: &'static str,
    /// The unit's grounded blast-radius file count (the size signal).
    pub blast_radius: usize,
    /// The low-risk size threshold in effect (`0` when no policy is configured).
    pub threshold: usize,
    /// The first blast-radius file that matched a `high_risk_paths` entry, if any.
    pub high_risk_hit: Option<String>,
    /// Whether the run branch's tree holds NONE of the blast radius: it is EMPTY - no
    /// grounder configured, or a coverage query that grounded to zero files - or every file
    /// in it is new. An absent risk signal is
    /// UNASSESSABLE, so it fails SAFE to the FULL panel (never LIGHT): the size and
    /// high-risk-path signals can say nothing about a radius with no files, and a
    /// tiers-without-a-grounder workflow must not silently downgrade every unit to
    /// light. Recorded so the routing log shows WHY the full panel ran.
    pub empty_radius: bool,
    /// Whether the unit's gates FLAPPED - it needed remediation to reach green (the
    /// spec-13 "gate outcome" signal, observed as `attempt > 0`).
    pub flapped: bool,
    /// Whether a depth policy was configured at all. `false` means every unit runs the
    /// full panel unchanged and NOTHING is logged - the shipped default.
    pub policy: bool,
}

/// Route a unit's review to the LIGHT or FULL panel by its observable risk (spec 03
/// "adaptive review depth", spec 13 unit 4 "risk-tiered review depth"). `full` is the
/// unit's effective panel; when it carries no `tiers` depth policy every unit runs it
/// unchanged (`policy: false`). Otherwise the unit runs the FULL panel if ANY high-risk
/// signal holds - a blast-radius file matches a high-risk path, the blast-radius file
/// count EXCEEDS the threshold, the gates flapped, or the run branch's tree holds none of
/// the blast radius, which `held` answers file by file - and the
/// reduced LIGHT panel only when none of them do. Every file counts toward the size and is
/// matched against the high-risk paths, held or not. A radius of new files alone is routed as
/// an EMPTY one is. The empty-radius arm is the FAIL-SAFE
/// default: an absent risk signal (no grounder configured, or a coverage query that
/// grounds to zero files) is unassessable, so it routes to FULL rather than LIGHT - the
/// size and high-risk-path signals can prove nothing about a radius with no files, and a
/// tiers-without-a-grounder workflow must never silently downgrade EVERY unit to light
/// (the safety mechanism fails SAFE, not OPEN). The size signal `blast_radius` is the
/// unit's `.safe` structural blast-radius view (spec 16 unit 3): on the STRUCTURAL
/// grounder it is the UNCAPPED structural-width superset, so `threshold` is a LIVE gate
/// over the change's true width and a `threshold >= 8` is NOT inert - any wider change
/// routes to the full panel; with `grep` or `nop`, `.safe` is the
/// grounded seed; under each it also holds the files the planner named for the unit (tune
/// the threshold to the structural-width distribution - see
/// [`ReviewDepth::threshold`](crate::config::ReviewDepth::threshold)).
/// The adjudicator and the full gate suite stay mandatory on every tier
/// (config validation forces both the light AND the full panel to name an adjudicator; the
/// gates run outside the review), so a light-routed unit still gets its gating verdict -
/// only the adversary and the extra lenses flex. Pure over the panel + signals, so it is
/// unit-tested directly.
pub fn route_review_tier<'a>(
    full: &'a crate::config::ReviewPanel,
    blast_radius: &[String],
    held: impl Fn(&str) -> bool,
    flapped: bool,
) -> TierRouting<'a> {
    // A blast radius the run branch holds nothing of fails SAFE to the full panel: no grounder
    // (or a zero-grounding coverage query) leaves the size/high-risk-path signals with nothing
    // to assess, so routing LIGHT here would let a tiers-without-a-grounder workflow
    // silently downgrade EVERY unit's review - a fail-OPEN in a safety mechanism. Full is
    // the only defensible default when risk cannot be measured.
    let empty_radius = !blast_radius.iter().any(|file| held(file));
    let depth = match full.depth() {
        None => {
            return TierRouting {
                panel: full,
                tier: TIER_FULL,
                blast_radius: blast_radius.len(),
                threshold: 0,
                high_risk_hit: None,
                empty_radius,
                flapped,
                policy: false,
            };
        }
        Some(d) => d,
    };
    let high_risk_hit = blast_radius
        .iter()
        .find(|f| {
            depth
                .high_risk_paths
                .iter()
                .any(|p| path_is_high_risk(p, f))
        })
        .cloned();
    let over_threshold = blast_radius.len() > depth.threshold;
    let full_panel = empty_radius || high_risk_hit.is_some() || over_threshold || flapped;
    let tier = if full_panel { TIER_FULL } else { TIER_LIGHT };
    TierRouting {
        panel: full.at_tier(tier),
        tier,
        blast_radius: blast_radius.len(),
        threshold: depth.threshold,
        high_risk_hit,
        empty_radius,
        flapped,
        policy: true,
    }
}

/// The verdict value that rejects. Like [`VERDICT_APPROVE`], every surface that names the word
/// reads this const instead of spelling it.
pub const VERDICT_REJECT: &str = "reject";

/// Whether an event VALUE emitted via `rigger_emit` carries an approve-shaped verdict
/// (spec 18, unit 3). Serializes the value to its one-line JSON and runs it through
/// [`verdict_approves`], so the SINGLE approve-recognition authority judges an emitted
/// verdict exactly as it judges a result-channel one - the runtime backstop cannot drift
/// from the gate it protects.
pub fn emitted_verdict_approves(v: &Value) -> bool {
    verdict_approves(&serde_json::to_string(v).unwrap_or_default())
}

/// The ALREADY-INTEGRATED unit an adjudicator's verdict names as the COMPENSATION target
/// (spec 12, unit 4): the `compensate` field (a unit id) on the last JSON verdict line that
/// carries a non-empty one, or `None`. A later unit's review that proves a PRIOR integrated
/// unit wrong names it here; the conductor then reverts that unit's integrating commit(s)
/// and re-enters it into remediation. Parsed INDEPENDENTLY of the approve/reject verdict -
/// a review may approve the CURRENT unit's own work yet still name an integrated unit as the
/// real defect source. A missing or unparseable field is simply no compensation, never a
/// silent one.
pub fn verdict_compensates(output: &str) -> Option<String> {
    for line in output.lines().rev() {
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            if let Some(target) = v.get("compensate").and_then(|x| x.as_str()) {
                let target = target.trim();
                if !target.is_empty() {
                    return Some(target.to_string());
                }
            }
        }
    }
    None
}

/// The routed review roster of the step at `index` in `steps` (spec 67, criterion 4): the role
/// token `mint` spells for every agent of every step before it, in step order (a lens step's
/// agents in declared order), each minted with its step's [`ReviewKind`] and that step's 1-based
/// ordinal among the steps of its kind. A lens step reviews independently of the others, so
/// its roster is empty. `index` may be `steps.len()`, the roster a step appended after them
/// would carry. Pure over the steps of the panel the conductor actually routed to (light or
/// full), so the driver names EXACTLY the spawns a reviewer grounds against, never a guessed
/// set.
pub fn step_roster(
    steps: &[ReviewStep],
    index: usize,
    mint: impl Fn(ReviewKind, &str, u32) -> String,
) -> Vec<String> {
    if let Some(ReviewStep::Lenses(_)) = steps.get(index) {
        return Vec::new();
    }
    let mut roster = Vec::new();
    for (earlier, step) in steps.iter().enumerate().take(index) {
        let (kind, k) = (step.kind(), step_ordinal(steps, earlier));
        roster.extend(step.agents().iter().map(|agent| mint(kind, agent, k)));
    }
    roster
}

/// The 1-based ordinal of `steps[index]` among the steps of its kind, the `k` of
/// [`review_step_role`]: a pure function of the sequence and the index, so a resumed process
/// counts what the first one counted.
pub fn step_ordinal(steps: &[ReviewStep], index: usize) -> u32 {
    let kind = steps[index].kind();
    let earlier = steps[..index].iter().filter(|step| step.kind() == kind);
    earlier.count() as u32 + 1
}

/// The adversary's routed review roster: the [`step_roster`] of an adversary step after a lens
/// step of `lenses`, so each lens agent's [`lens_role`](crate::spawn::lens_role) token, the one
/// a `ReviewFinding.by` already carries. It is [`adjudicator_roster`] with no adversary.
pub fn review_roster(lenses: &[String]) -> Vec<String> {
    adjudicator_roster(lenses, "")
}

/// The adjudicator's routed review roster: the [`step_roster`], minted by [`review_step_role`],
/// of an adjudicator step after a lens step of `lenses` and an adversary step when
/// `adversary_id` is set, so [`review_roster`]'s lens roster plus [`ROLE_ADVERSARY`](crate::spawn::ROLE_ADVERSARY) only when
/// an adversary ran - never a fabricated entry for a panel with no adversary (e.g. a reduced
/// light tier).
pub fn adjudicator_roster(lenses: &[String], adversary_id: &str) -> Vec<String> {
    let steps = ReviewPanel {
        lenses: lenses.to_vec(),
        adversary: adversary_id.to_string(),
        ..Default::default()
    }
    .steps();
    step_roster(&steps, steps.len(), review_step_role)
}

/// The tools a seat of a spec's meeting runs with, in place of its persona's own: it reads and looks
/// things up in the graph, and can neither build nor record.
pub const CRITIC_TOOLS: [&str; 5] = [
    "Read",
    "Glob",
    "mcp__rigger__rigger_graph",
    "mcp__rigger__rigger_ground",
    "mcp__rigger__rigger_peers",
];

/// Every editing tool, each with the `tool_input` field naming the path it writes: the tools a
/// spawn's write guard matches and judges by that path, and a seat of a spec's meeting is denied.
pub const EDITING_TOOLS: [(&str, &str); 4] = [
    ("Edit", "file_path"),
    ("MultiEdit", "file_path"),
    ("Write", "file_path"),
    ("NotebookEdit", "notebook_path"),
];

/// The tools a seat of a spec's meeting is denied, whatever the operator's own settings allow (a deny wins over
/// every allow source): every tool that builds, records or edits - the shell, the fan-out tools,
/// the search tool a seat reads through the graph instead, every editing tool, and the
/// recording tools of the spawn's own rigger server.
pub const CRITIC_DENIED_TOOLS: [&str; 13] = [
    "Bash",
    "Agent",
    "Task",
    "Grep",
    EDITING_TOOLS[0].0,
    EDITING_TOOLS[1].0,
    EDITING_TOOLS[2].0,
    EDITING_TOOLS[3].0,
    SPAWN_BOUND_TOOLS[0],
    SPAWN_BOUND_TOOLS[1],
    SPAWN_BOUND_TOOLS[2],
    SPAWN_BOUND_TOOLS[3],
    SPAWN_BOUND_TOOLS[4],
];

/// The prefix of a critique run's id; the hash follows it.
const CRITIQUE_RUN_PREFIX: &str = "critique-";

/// A spec text's content hash: [`fnv1a_64`] over its raw bytes, as 16 lowercase hex digits. Any
/// byte change is new text. The only place a critique hash is rendered.
pub fn critique_hash(text: &str) -> String {
    format!("{:016x}", fnv1a_64(text.as_bytes()))
}

/// The critique run (and unit) of a hash: `critique-<hash>`.
pub fn critique_unit(hash: &str) -> String {
    format!("{CRITIQUE_RUN_PREFIX}{hash}")
}

/// Whether a scratch directory name is a critique run's: `critique-` and a 16-lowercase-hex-digit
/// hash, the shape [`critique_unit`] renders.
pub fn is_critique_run(name: &str) -> bool {
    name.strip_prefix(CRITIQUE_RUN_PREFIX).is_some_and(|hash| {
        hash.len() == 16
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// The root a spec path is made relative to: the repository (`repo`, the main worktree's root)
/// when there is one, else `cwd`, the project root holding `.rigger/`.
pub fn spec_root(cwd: &Path, repo: &str) -> PathBuf {
    if repo.is_empty() {
        cwd.to_path_buf()
    } else {
        PathBuf::from(repo)
    }
}

/// The string entries of a JSON array, none when `value` is no array.
pub(crate) fn string_entries(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Whether the `DecisionMade` data `decision` governs the spec at `spec`: one of its `governs`, read
/// as the id it names ([`referenced_id`], so a citation of lines of the spec names the spec), and
/// `spec` name one spec of the project at `root` ([`is_one_spec`]).
fn governs_spec(decision: &Value, spec: &str, root: &Path) -> bool {
    string_entries(&decision["governs"])
        .any(|governed| is_one_spec(referenced_id(governed), spec, root))
}

/// The name ([`spec_name`]) of each spec the `DecisionMade` data `decision` governs as [`governs_spec`]
/// tells it, among those of whatever else it governs, in the project at `root`.
fn governed_specs<'a>(decision: &'a Value, root: &'a Path) -> impl Iterator<Item = String> + 'a {
    let governed = string_entries(&decision["governs"]);
    governed.map(|governed| spec_name(root, referenced_id(governed)))
}

/// The words of a turn of a seat that has nothing to say on what its meeting is about.
const NOTHING_TO_ADD: &str = "Nothing to add.";

/// What opens a turn that holds what follows open for the author (spec 232).
const FOR_THE_AUTHOR: &str = "For the author:";

/// What opens a turn that holds what follows open for the decider of a piece's meeting (spec 234).
const FOR_THE_DECIDER: &str = "For the decider:";

/// How many turns a seat is asked for: on one text between two decisions of the author's (spec 232),
/// and in the meeting on one attempt of a piece (spec 234).
pub const ASKS_BETWEEN_DECISIONS: usize = 8;

/// What the role token of a turn's spawn opens with, before its seat's persona id: no pass of the
/// critique, recorded under [`ROLE_ADVERSARY`](crate::spawn::ROLE_ADVERSARY) whatever its critic is called, reads as a turn.
const SEAT_ROLE_PREFIX: &str = "seat:";

/// The spawn id of a turn of the persona `seat` on the text of `hash`, `attempt` telling its turns
/// on that text apart. The turn's record is this spawn's request, its title the spec's path and its
/// roster ([`SpawnRequest::reviews`]) the seats the meeting is held with, and its result, on the
/// critique's own stream, where [`turns`] reads it.
pub fn turn_spawn_id(hash: &str, seat: &str, attempt: u32) -> String {
    let role = format!("{SEAT_ROLE_PREFIX}{seat}");
    spawn_id(&critique_unit(hash), &role, attempt)
}

/// The hash of the text and the persona id of the seat the spawn `id` is a turn of, as [`turn_spawn_id`]
/// names it, `None` where it is none.
fn seat_turn_of(id: &str) -> Option<(&str, &str)> {
    let seat = spawn_role(id).strip_prefix(SEAT_ROLE_PREFIX)?;
    Some((critiqued_hash(id)?, seat))
}

/// The types of the records a turn is made of ([`turns`]): its request and its result.
const TURN_RECORDS: &[&str] = &[TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT];

/// One turn of a meeting: the words of one seat on one text of a spec (spec 229), or on one attempt of
/// a piece (spec 234).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The seat: a spec's meeting names it by its persona id, a piece's by its role token.
    pub seat: String,
    /// The hash of the text ([`critique_hash`]); empty in a piece's meeting, which is about no text.
    pub hash: String,
    /// The log position the turn was started at: what was recorded before it, its seat was handed.
    pub started: Position,
    /// The log position its words were recorded at, or of its request where they stand ahead of it.
    pub recorded: Position,
    pub words: String,
}

/// What a turn says (spec 232), told apart by its words in [`Turn::kind`] alone, but for the builder of a
/// piece, which answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnKind {
    /// Nothing of its seat's is open, whatever that seat said before.
    Nothing,
    /// What follows its opening words is held open for the author, and no seat is asked about it.
    ForTheAuthor,
    /// The same in a piece's meeting (spec 234), held open for its decider.
    ForTheDecider,
    /// A remark, which every other seat is given, or, in a piece's meeting, its builder answers.
    Remark,
    /// What the builder of a piece says in its meeting, whatever its words ([`PieceRecord::says`]).
    Answer,
}

impl Turn {
    /// What the turn says in a spec's meeting, by its words with the blank space around them aside:
    /// exactly [`NOTHING_TO_ADD`], words that begin [`FOR_THE_AUTHOR`], or anything else, a remark. The
    /// last two hold the text open.
    pub fn kind(&self) -> TurnKind {
        self.kind_by(TurnKind::ForTheAuthor)
    }

    /// What the turn says in a meeting where one that holds its point for whoever settles what the seats
    /// cannot is a `held`, by the words that open such a one: [`TurnKind::ForTheAuthor`] in a spec's,
    /// [`TurnKind::ForTheDecider`] in a piece's.
    fn kind_by(&self, held: TurnKind) -> TurnKind {
        let opening = match held {
            TurnKind::ForTheDecider => FOR_THE_DECIDER,
            _ => FOR_THE_AUTHOR,
        };
        let words = self.words.trim();
        if words == NOTHING_TO_ADD {
            TurnKind::Nothing
        } else if words.starts_with(opening) {
            held
        } else {
            TurnKind::Remark
        }
    }

    /// Whether the turn is a remark ([`TurnKind::Remark`]).
    pub fn is_remark(&self) -> bool {
        self.kind() == TurnKind::Remark
    }
}

/// One request of a turn on the text of `hash`, whether its words came back, it failed or it is
/// still under way: the persona ids of the `seats` the meeting was then held with, and its log
/// position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub hash: String,
    pub seats: Vec<String>,
    pub at: Position,
}

/// The turns of a meeting, a spec's on every text of it, as [`turns_in`] reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turns {
    /// Every turn its seat has had, in the order their words were recorded.
    pub said: Vec<Turn>,
    /// Every request of a turn, in log order.
    pub started: Vec<Start>,
    /// Every session of a turn that ended with no words, in the order its end was recorded.
    lost: Vec<Lost>,
    /// The last request of each seat, by where it stands, where no result has ended that turn.
    unanswered: Vec<(Position, String)>,
    /// Every request of a turn, in log order, as what its seat had under way from there.
    taken: Vec<Taken>,
}

/// A turn `seat` was asked for `at` a place: where it reads now, at the first words recorded of it, else where
/// its session was lost, else, until it `has_ended`, at the last request of it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Taken {
    seat: String,
    at: Position,
    reads_at: Position,
    has_ended: bool,
}

/// The session of a turn of `seat` that ended with no words, and `why`, without the mark of its class
/// ([`strip_failure_marker`]), `recorded` where its end was.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Lost {
    seat: String,
    recorded: Position,
    why: String,
}

impl Turns {
    /// `turn` ended at `recorded`, with its words or with why it has none.
    fn end(&mut self, turn: &Turn, recorded: Position, words: Result<String, String>) {
        match words {
            Ok(words) => self.said.push(Turn {
                recorded,
                words,
                ..turn.clone()
            }),
            Err(why) => self.lost.push(Lost {
                seat: turn.seat.clone(),
                recorded,
                why: strip_failure_marker(&agent::Error(why)),
            }),
        }
    }

    /// THE TURN `seat` HAD UNDER WAY at the place `at`, by where it reads now ([`Taken::reads_at`]): the last it was
    /// asked for by then, whichever its session began with; `None` where that had ended.
    fn under_way(&self, seat: &str, at: Position) -> Option<Position> {
        let mut taken = self.taken.iter();
        let last = taken.rfind(|turn| turn.seat == seat && turn.at < at)?;
        (!last.has_ended || at < last.reads_at).then_some(last.reads_at)
    }

    /// WHAT THE ROOM SHOWS OF THE TURNS OF A MEETING, of either kind, in no order: each turn said, each
    /// session lost that `is_heard`, and each seat asked and not heard yet. Where the two kinds differ,
    /// the difference is given: `says` what a turn says, and `waited_for` the seats a meeting still open is
    /// held with, none once it has ended. `ends` are the places it ended at, and `entry` makes an entry of
    /// the record at a place.
    fn entries(
        &self,
        says: impl Fn(&Turn) -> TurnKind,
        waited_for: &[String],
        ends: &[Position],
        is_heard: impl Fn(Position) -> bool,
        entry: impl Fn(Position, Option<String>, EntryOf) -> Entry,
    ) -> Vec<Entry> {
        let said = self.said.iter().map(|turn| {
            let mut started = self.started.iter();
            let on = started.rfind(|start| start.at <= turn.recorded);
            let is_earlier = on.is_some_and(|start| start.hash != turn.hash);
            let is_late = |end: &Position| turn.started < *end && *end < turn.recorded;
            let of = EntryOf::Turn {
                says: says(turn),
                words: turn.words.clone(),
                earlier_text: is_earlier.then(|| turn.hash.clone()),
                after_the_end: ends.iter().any(is_late),
            };
            entry(turn.recorded, Some(turn.seat.clone()), of)
        });
        let lost = self.lost.iter().filter(|lost| is_heard(lost.recorded));
        let lost = lost.map(|lost| {
            let why = lost.why.clone();
            entry(
                lost.recorded,
                Some(lost.seat.clone()),
                EntryOf::Lost { why },
            )
        });
        let asked = self.unanswered.iter();
        let asked = asked.filter(|(_, seat)| waited_for.contains(seat));
        let asked = asked.map(|(at, seat)| entry(*at, Some(seat.clone()), EntryOf::Asked));
        said.chain(lost).chain(asked).collect()
    }
}

/// The turns of the meeting of the spec at `spec`, a path in the project at `root`, on whichever
/// text. `critiques` is the critique's own stream, in log order. A seat has had a turn once a result
/// with words and no error is recorded of a spawn [`turn_spawn_id`] names, requested for that path.
/// The turn starts where its id was first requested: two calls at once can request one id, and the
/// words of either then count as said with no more than the first was handed. A record that cannot
/// be read is no turn.
pub fn turns(critiques: &[Event], spec: &str, root: &Path) -> Turns {
    let spec = spec_name(root, spec);
    let starts = |request: &SpawnRequest| {
        let (hash, seat) = seat_turn_of(&request.id)?;
        let is_of_it = spec_name(root, &request.title) == spec;
        is_of_it.then(|| (seat.to_string(), hash.to_string()))
    };
    turns_in(critiques, starts, |_| true, |_| None)
}

/// The hash of the text the critique's spawn `id` is about ([`turn_spawn_id`]), `None` for any other
/// spawn.
pub fn critiqued_hash(id: &str) -> Option<&str> {
    unit_of(id)?.strip_prefix(CRITIQUE_RUN_PREFIX)
}

/// THE ONE READING OF A MEETING'S TURNS, of either kind (specs 229 and 234), among `log`, in log order:
/// those said, the sessions lost, the seats asked and not heard yet, and where each turn a seat was asked for
/// reads. Where the two kinds differ, the
/// difference is given: `starts` names the seat and the text of the turn a request starts, `None` for a
/// request that starts none of that meeting's, and `ends` whether a result ends its turn. A result that
/// stands ahead of its request, as each does where a run is driven again over its recorded results, ends
/// its turn where that is first requested: with the last words recorded ahead, or, where there are none,
/// with the last loss. Where `log` may lack a request, `unasked` names the seat of each turn of the meeting by
/// its spawn, and a turn whose request is not there starts and ends at its result.
fn turns_in<'e>(
    log: impl IntoIterator<Item = &'e Event>,
    starts: impl Fn(&SpawnRequest) -> Option<(String, String)>,
    ends: impl Fn(&SpawnResult) -> bool,
    unasked: impl Fn(&str) -> Option<String>,
) -> Turns {
    let turn_at = |at: Position, seat: String, hash: String| Turn {
        seat,
        hash,
        started: at,
        recorded: at,
        words: String::new(),
    };
    let started_by = |event: &Event| {
        let request = SpawnRequest::from_event(event).ok()?;
        let (seat, hash) = starts(&request)?;
        let turn = turn_at(event.position, seat, hash);
        Some((request.id, request.reviews, turn))
    };
    let mut first: BTreeMap<String, Turn> = BTreeMap::new();
    // The words, or why there are none, recorded with no request before them, by spawn id.
    let mut ahead: BTreeMap<String, Result<String, String>> = BTreeMap::new();
    // The last request of each seat, every request by its seat and its spawn, and the spawns that ended, each
    // where its turn reads and whether that is at words.
    let mut last: BTreeMap<String, (Position, String)> = BTreeMap::new();
    let mut asked: Vec<(Position, String, String)> = Vec::new();
    let mut ended: BTreeMap<String, (Position, bool)> = BTreeMap::new();
    let mut turns = Turns {
        said: Vec::new(),
        started: Vec::new(),
        lost: Vec::new(),
        unanswered: Vec::new(),
        taken: Vec::new(),
    };
    for event in log {
        if event.type_ == TYPE_SPAWN_REQUESTED {
            if let Some((id, seats, turn)) = started_by(event) {
                turns.started.push(Start {
                    hash: turn.hash.clone(),
                    seats,
                    at: event.position,
                });
                last.insert(turn.seat.clone(), (event.position, id.clone()));
                asked.push((event.position, turn.seat.clone(), id.clone()));
                let words = ahead.remove(&id);
                let turn = &*first.entry(id.clone()).or_insert(turn);
                if let Some(words) = words {
                    ended.insert(id, (turn.started, words.is_ok()));
                    turns.end(turn, turn.started, words);
                }
            }
        } else if event.type_ == TYPE_SPAWN_RESULT {
            let result = SpawnResult::from_event(event).ok();
            let Some(result) = result.filter(&ends) else {
                continue;
            };
            let id = result.id.clone();
            let words = result.words();
            let is_told = |(_, heard): &(Position, bool)| *heard || words.is_err();
            if !ended.get(&id).is_some_and(is_told) {
                ended.insert(id.clone(), (event.position, words.is_ok()));
            }
            if let Some(turn) = first.get(&id) {
                turns.end(turn, event.position, words);
            } else if let Some(seat) = unasked(&id) {
                let turn = turn_at(event.position, seat, String::new());
                turns.end(&turn, event.position, words);
            } else if words.is_ok() || !matches!(ahead.get(&id), Some(Ok(_))) {
                ahead.insert(id, words);
            }
        }
    }
    let unanswered = last
        .into_iter()
        .filter(|(_, (_, id))| !ended.contains_key(id));
    turns.unanswered = unanswered.map(|(seat, (at, _))| (at, seat)).collect();
    let last_asked: BTreeMap<&String, Position> =
        asked.iter().map(|(at, _, id)| (id, *at)).collect();
    let taken = asked.iter().map(|(at, seat, id)| Taken {
        seat: seat.clone(),
        at: *at,
        reads_at: ended.get(id).map_or(last_asked[id], |(at, _)| *at),
        has_ended: ended.contains_key(id),
    });
    turns.taken = taken.collect();
    turns
}

/// WHERE A SPEC'S MEETING STANDS on one text (spec 229), as [`meeting`] reads it. Every seat has had
/// a turn on a text that is settled or closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Meeting {
    /// At some moment no seat owed a turn on the text.
    Settled,
    /// Its author closed the meeting on the text while the seats `owed`, in seat order, owed a turn.
    Closed { owed: Vec<String> },
    /// The text is neither.
    Owing {
        /// The seats that owe a turn on it, in seat order.
        seats: Vec<String>,
        /// Whether every seat has had a turn on it, so that a close recorded now counts: a seat
        /// removed before it had one is waited for until a turn is started without it, which the
        /// next call does.
        all_spoke: bool,
        /// The seats that had had no turn on it when its last close was recorded, which is why that
        /// close does not count; empty where none was recorded.
        unheard_at_close: Vec<String>,
    },
}

impl Meeting {
    /// Whether the text is still open: neither settled nor closed.
    pub fn is_owing(&self) -> bool {
        matches!(self, Meeting::Owing { .. })
    }
}

/// The `DecisionMade` data `event` records at a terminal, when it governs the spec at `spec`: the
/// words of the author's that a meeting hears, and a launch and an agent at work of a run of that spec
/// ([`crate::telling`]).
pub(crate) fn terminal_ruling(event: &Event, spec: &str, root: &Path) -> Option<Value> {
    made_at_a_terminal(event).filter(|ruling| governs_spec(ruling, spec, root))
}

/// Whether a turn of `seat` on a text, which it `has_spoken` on before or not, is a cold read, handed
/// nothing a seat said: the critic's, the first of `seats`, when it has not.
fn is_cold_read(seats: &[String], seat: &str, has_spoken: bool) -> bool {
    seat == seats[0] && !has_spoken
}

/// The last of `turns`, the one started later.
fn last_started<'a>(turns: impl Iterator<Item = &'a Turn>) -> Option<&'a Turn> {
    turns.max_by_key(|turn| (turn.started, turn.recorded))
}

/// THE ONE RULE OF A MEETING (specs 232 and 234): what is recorded about one text of a spec, as
/// [`meeting`] and [`MeetingRecord::asks`] read it, or about one attempt of a piece ([`PieceMeeting`]),
/// and who owes a turn and who is asked for one, read from that. Where the two kinds of meeting differ,
/// the difference is a field here. Each reading takes the position `until` and reads what was recorded
/// before it.
struct OnText<'a> {
    /// The seats whose last words settle the meeting, in seat order: the persona ids of the seats the
    /// workflow names now, the critic first, or the role tokens of a piece's reviewers.
    seats: &'a [String],
    /// Whether the first of them reads cold ([`is_cold_read`]): a spec's critic does.
    has_cold_read: bool,
    /// The seat that waits until no other is at work or left to be asked, and then answers every remark
    /// it was not given: a piece's builder. With one, no seat is asked while any is at work, and a
    /// remark brings no other seat back. Without one, every remark is given to every other seat.
    answers: Option<&'a str>,
    /// What a turn says that holds its words for whoever settles what the seats cannot
    /// ([`Turn::kind_by`]).
    held: TurnKind,
    /// Where the count of a seat's asks starts, `None` for the start of the record.
    counted_from: Option<Position>,
    /// The turns, in the order their words were recorded.
    turns: Vec<&'a Turn>,
    /// Where each record that calls every seat back stands.
    calls: Vec<Position>,
    /// Where each decision of the author's ([`terminal_ruling`]) that names the text's critique in
    /// `resolves` stands: it closes the text when it counts. None closes a piece's meeting.
    closes: Vec<Position>,
}

impl<'a> OnText<'a> {
    /// Read the text of `hash` from the meeting's `turns`, every decision of the project's record and
    /// every question on it, as [`meeting`] takes them. The count of asks starts at the author's last
    /// decision.
    fn read(
        seats: &'a [String],
        turns: &'a Turns,
        decisions: &[Event],
        asked: &[Asked],
        spec: &str,
        root: &Path,
        hash: &str,
    ) -> Self {
        let on_text = turns.said.iter().filter(|turn| turn.hash == hash);
        let mut on = OnText {
            seats,
            has_cold_read: true,
            answers: None,
            held: TurnKind::ForTheAuthor,
            counted_from: None,
            turns: on_text.collect(),
            calls: Vec::new(),
            closes: Vec::new(),
        };
        let critique = critique_unit(hash);
        for event in decisions {
            let Some(ruling) = terminal_ruling(event, spec, root) else {
                continue;
            };
            on.calls.push(event.position);
            on.counted_from = Some(event.position);
            if string_entries(&ruling["resolves"]).any(|id| id == critique) {
                on.closes.push(event.position);
            }
        }
        for question in asked {
            let stated = question.stated.iter();
            let of_the_spec = stated.filter(|stated| is_one_spec(&stated.spec, spec, root));
            on.calls.extend(of_the_spec.map(|stated| stated.position));
            if is_about(question, spec, root) {
                let settling = question.answers.iter().filter(|answer| answer.settles());
                on.calls.extend(settling.map(|answer| answer.position));
            }
        }
        on
    }

    /// The last turn of `seat`, the one started later.
    fn last_turn(&self, seat: &str, until: Position) -> Option<&'a Turn> {
        let had = self.turns.iter().copied();
        last_started(had.filter(|turn| turn.seat == seat && turn.recorded < until))
    }

    /// Whether `last`, a turn of `seat`'s, was a cold read ([`is_cold_read`]).
    fn was_cold(&self, seat: &str, last: &Turn) -> bool {
        let has_spoken = self.last_turn(seat, last.started).is_some();
        self.has_cold_read && is_cold_read(self.seats, seat, has_spoken)
    }

    /// Whether a record that calls every seat back stands since `last`, a seat's last turn, was
    /// started.
    fn is_called(&self, last: &Turn, until: Position) -> bool {
        let since = |at: &Position| *at > last.started && *at < until;
        self.calls.iter().any(since)
    }

    /// Whether another seat's remark is on record that `seat` was not handed when `last`, its last turn,
    /// was started: any at all where it has had none, or where that turn was a cold read.
    fn has_unheard(&self, seat: &str, last: Option<&Turn>, until: Position) -> bool {
        let handed_at = last.filter(|last| !self.was_cold(seat, last));
        let unheard = |turn: &&Turn| {
            let another = turn.seat != seat && self.seats.contains(&turn.seat);
            let handed = handed_at.is_some_and(|last| turn.recorded < last.started);
            let is_remark = turn.kind_by(self.held) == TurnKind::Remark;
            another && is_remark && turn.recorded < until && !handed
        };
        self.turns.iter().any(unheard)
    }

    /// Whether something `seat` was not given when its turn `last` was started is on record: a call
    /// since, or a remark of another seat's that turn was not handed.
    fn ungiven(&self, seat: &str, last: &Turn, until: Position) -> bool {
        self.is_called(last, until) || self.has_unheard(seat, Some(last), until)
    }

    /// Whether `seat` owes a turn: it has none, its last holds the meeting open, or there is something it
    /// was not given.
    fn owes(&self, seat: &str, until: Position) -> bool {
        self.last_turn(seat, until).is_none_or(|last| {
            last.kind_by(self.held) != TurnKind::Nothing || self.ungiven(seat, last, until)
        })
    }

    /// Whether `seat` has had [`ASKS_BETWEEN_DECISIONS`] turns started since the count began.
    fn is_out_of_asks(&self, seat: &str) -> bool {
        let turns = self.turns.iter().filter(|turn| turn.seat == seat);
        let counted = turns.filter(|turn| self.counted_from.is_none_or(|at| turn.started > at));
        counted.count() >= ASKS_BETWEEN_DECISIONS
    }

    /// WHO IS ASKED NEXT, in seat order, `speaking` the seats at work. None is asked while it speaks, nor
    /// once it is out of asks ([`Self::is_out_of_asks`]). A seat with no
    /// turn, or with something it was not given that brings it back, is asked for a turn. When no seat
    /// speaks and none is left to be asked for one, the room is quiet: a seat that answers the others
    /// ([`Self::answers`]) is asked where a remark waits for it, and in a room with none each seat whose
    /// last word is a remark is asked whether anything in it still waits.
    fn asks(&self, speaking: &[String]) -> Vec<(String, Ask)> {
        let now = Position::MAX;
        if self.answers.is_some() && !speaking.is_empty() {
            return Vec::new();
        }
        let is_brought_back = |seat: &str, last: &Turn| {
            self.is_called(last, now)
                || self.answers.is_none() && self.has_unheard(seat, Some(last), now)
        };
        let ask = |seat: &String| {
            if speaking.contains(seat) || self.is_out_of_asks(seat) {
                return None;
            }
            match self.last_turn(seat, now) {
                Some(last) if !is_brought_back(seat, last) => {
                    let is_open = last.kind_by(self.held) == TurnKind::Remark;
                    (is_open && self.answers.is_none()).then_some(Ask::Quiet)
                }
                _ => Some(Ask::Turn),
            }
        };
        let asks = self.seats.iter();
        let mut asks: Vec<(String, Ask)> = asks
            .filter_map(|seat| Some((seat.clone(), ask(seat)?)))
            .collect();
        let is_quiet = speaking.is_empty() && asks.iter().all(|(_, ask)| *ask == Ask::Quiet);
        asks.retain(|(_, ask)| is_quiet || *ask == Ask::Turn);
        let answers = self.answers.filter(|seat| {
            let is_waited_for = self.has_unheard(seat, self.last_turn(seat, now), now);
            is_quiet && !self.is_out_of_asks(seat) && is_waited_for
        });
        asks.extend(answers.map(|seat| (seat.to_string(), Ask::Turn)));
        asks
    }
}

/// THE ONE READING of where the meeting of the spec at `spec`, a path in the project at `root`,
/// stands on the text of `hash`, with `seats` the persona ids of the seats the workflow names now,
/// in seat order: the critic first, so never none. `turns` are the meeting's ([`turns`]), `decisions`
/// hold every decision of the project's record, and `asked` every question on it, as
/// [`questions::asked`] folds them, since one now about another spec may have been about this one.
/// A caller that reads the turns first misses no decision or question that a later turn it counts
/// was started after.
///
/// The record is read event by event, and the first moment that settles or closes the text decides:
/// nothing recorded later undoes it, nor makes a close count that did not when it was recorded.
///
/// - A SEAT OWES A TURN when it has none on the text, when its last, the one started later, holds
///   the text open (a remark, or words for the author: [`Turn::kind`]), or when, since that one was
///   started, another seat's remark on the text was recorded, a
///   terminal's decision governing the spec ([`made_at_a_terminal`], [`governs_spec`]), a statement
///   of a question about it, or an answer to one that says something. Another seat's words for the
///   author are no remark: they put no seat in debt. The critic's first turn on a
///   text is a cold read, handed nothing a seat said, so any remark on the text counts as recorded
///   since it.
/// - THE TEXT IS SETTLED once no seat owes a turn.
/// - A CLOSE is such a decision that names the text's critique ([`critique_unit`]) in `resolves`. It
///   counts when every seat had had a turn on the text by then: each named now, and each the last
///   turn started on the text before it names ([`Start`]), so that removing a seat that had not
///   spoken makes no earlier close count. A seat no turn started before the close names is on no
///   record of it. One that does not count is a decision like any other.
pub fn meeting(
    seats: &[String],
    turns: &Turns,
    decisions: &[Event],
    asked: &[Asked],
    spec: &str,
    root: &Path,
    hash: &str,
) -> Meeting {
    let on = OnText::read(seats, turns, decisions, asked, spec, root, hash);
    let owing = |until: Position| -> Vec<String> {
        let owing = seats.iter().filter(|seat| on.owes(seat, until));
        owing.cloned().collect()
    };
    let unspoken = |until: Position| -> Vec<String> {
        let mut started = turns.started.iter();
        let held_with = started.rfind(|start| start.hash == hash && start.at < until);
        let removed = held_with
            .into_iter()
            .flat_map(|start| &start.seats)
            .filter(|seat| !seats.contains(seat));
        let seated = seats.iter().chain(removed);
        seated
            .filter(|seat| on.last_turn(seat, until).is_none())
            .cloned()
            .collect()
    };

    // Only a turn can leave no seat owing one, and only a close can close: the moments that decide.
    let turned = on.turns.iter().map(|turn| (turn.recorded, false));
    let mut moments: Vec<(Position, bool)> = turned
        .chain(on.closes.iter().map(|at| (*at, true)))
        .collect();
    moments.sort_unstable();
    let mut unheard_at_close = Vec::new();
    for (at, is_close) in moments {
        if is_close {
            unheard_at_close = unspoken(at);
            if unheard_at_close.is_empty() {
                return Meeting::Closed { owed: owing(at) };
            }
        } else if owing(at + 1).is_empty() {
            return Meeting::Settled;
        }
    }
    Meeting::Owing {
        seats: owing(Position::MAX),
        all_spoke: unspoken(Position::MAX).is_empty(),
        unheard_at_close,
    }
}

/// The `DecisionMade` data with which the author of the spec at `spec` closes the meeting on its text
/// of `hash`, as [`meeting`] reads a close.
pub fn close_decision(spec: &str, hash: &str) -> Value {
    let critique = critique_unit(hash);
    serde_json::json!({
        "id": format!("close-{critique}"),
        "summary": "The author closes the meeting on this text of the spec.",
        "governs": [spec],
        "resolves": [critique],
    })
}

/// A turn whose request is recorded ([`start_turns`]): its seat, its number, which a spec's meeting
/// tells apart by attempt and a piece's by turn, and its message.
pub type StartedTurn = (String, u32, String);

/// Start a turn of every seat asked for one, in either kind of meeting: `messages` says which seats are
/// asked as a `record` stands, each with its message, `number` the number of a seat's next turn there,
/// `request` records a turn's request, given its seat, its number and that message, and `read` reads
/// the record again, once for all the requests recorded together.
/// What was recorded before a request counts as given to the seat, so where the record read after it
/// would ask the seat with other words, that request is left as an ended call leaves one, and the seat
/// is asked anew while it is still asked. Returns the record as last read, and the turns to hold.
pub fn start_turns<R, E: From<StoreError>>(
    mut record: R,
    messages: impl Fn(&R) -> Vec<(String, String)>,
    number: impl Fn(&R, &str) -> Result<u32, StoreError>,
    mut read: impl FnMut() -> Result<R, E>,
    mut request: impl FnMut(&str, u32, &str) -> Result<(), E>,
) -> Result<(R, Vec<StartedTurn>), E> {
    let mut started: Vec<StartedTurn> = Vec::new();
    loop {
        let mut asked = messages(&record);
        started.retain(|(seat, _, message)| {
            let same = |(of, with): &(String, String)| of == seat && with == message;
            let at = asked.iter().position(same);
            at.map(|at| asked.remove(at)).is_some()
        });
        if asked.is_empty() {
            return Ok((record, started));
        }
        for (seat, message) in asked {
            let turn = number(&record, &seat)?;
            request(&seat, turn, &message)?;
            started.push((seat, turn, message));
        }
        record = read()?;
    }
}

/// How many requests `log` records whose id `is_counted`; a request that cannot be read fails the
/// count, so no turn's id is minted twice. `of` names the record in that failure.
fn count_requests(
    log: &[Event],
    of: &str,
    is_counted: impl Fn(&str) -> bool,
) -> Result<u32, StoreError> {
    let requested = requests(log).map_err(|e| {
        let why = format!("a spawn request recorded on {of} is unreadable: {e}");
        StoreError::Backend(why)
    })?;
    let counted = requested.iter().filter(|request| is_counted(&request.id));
    Ok(counted.count() as u32)
}

/// The words the turn `id` recorded on `log`, or why it recorded none ([`SpawnResult::words`]), `None` when its
/// spawn has no result.
fn spoken_on(log: &[Event], id: &str) -> Result<String, Option<String>> {
    let result = latest_results_lenient(log).remove(id);
    let result = result.and_then(|event| SpawnResult::from_event(event).ok());
    result.ok_or(None)?.words().map_err(Some)
}

/// The requests the spec at `spec`, a path in the project at `root`, answers that stand (spec 232), each
/// the place and data of the decision that records it, in log order: every one of `decisions` a terminal
/// recorded that governs the spec and holds words in its `request`, but for one that a later such
/// request supersedes.
pub fn standing_requests(decisions: &[Event], spec: &str, root: &Path) -> Vec<(Position, Value)> {
    let mut standing: Vec<(Position, Value)> = Vec::new();
    for event in decisions {
        let ruling = terminal_ruling(event, spec, root);
        let Some(request) = ruling.filter(|ruling| said(ruling, "request").is_some()) else {
            continue;
        };
        if let Some(old) = request["supersedes"].as_str().and_then(superseded) {
            standing.retain(|(_, earlier)| earlier["id"] != old);
        }
        standing.push((event.position, request));
    }
    standing
}

/// A seat's `words` as a row of a list tells them: no line of them stands where a row opens.
fn indented(words: &str) -> String {
    let words: Vec<String> = words.trim().lines().map(unbroken).collect();
    words.join("\n  ")
}

/// `rows` under `head`, and the blank line that ends the list; nothing where there is none.
fn listed(head: &str, rows: impl IntoIterator<Item = String>) -> String {
    let rows: String = rows.into_iter().collect();
    if rows.is_empty() {
        rows
    } else {
        format!("{head}{rows}\n\n")
    }
}

/// The record of one spec's meeting (spec 229) as it stood when it was read: what [`meeting`] reads,
/// and what a seat is handed. One of those [`Meetings`] shows holds of each stream what is of
/// its own spec, the orchestrators' messages about it among its decisions.
pub struct MeetingRecord {
    /// Every request and result on the critique's own stream, in log order.
    critiques: Vec<Event>,
    turns: Turns,
    /// Every decision on the project's record.
    decisions: Vec<Event>,
    /// Every question on it.
    asked: Vec<Asked>,
    spec: String,
    root: PathBuf,
}

impl MeetingRecord {
    /// Read the record of the meeting of the spec at `spec`, a path in the project at `root`:
    /// `critiques`, the critique's own store, first, then `project`, the project's, so that no
    /// decision or question a turn read here was started after is missed.
    pub fn read(
        critiques: &dyn EventStore,
        project: &dyn EventStore,
        spec: &str,
        root: &Path,
    ) -> Result<Self, StoreError> {
        let spawns = TypeSelection::Only(TURN_RECORDS);
        let critiques = critiques.read_stream_typed(crate::run::STREAM, 0, spawns)?;
        let decisions = questions::read_log(project, crate::run::STREAM)?;
        Ok(Self {
            turns: turns(&critiques, spec, root),
            asked: questions::asked(&decisions),
            critiques,
            decisions,
            spec: spec.to_string(),
            root: root.to_path_buf(),
        })
    }

    /// Where the meeting stands on the text of `hash` with the seats `seats` ([`meeting`]).
    pub fn stands(&self, seats: &[String], hash: &str) -> Meeting {
        let Self { turns, asked, .. } = self;
        let decisions = &self.decisions;
        meeting(seats, turns, decisions, asked, &self.spec, &self.root, hash)
    }

    /// The attempt the next turn of `seat` on the text of `hash` runs at: how many requests of its
    /// turns on it are recorded, one per park, for whichever path, since the id does not name it. A
    /// request that cannot be read fails the count, so an attempt id is never reused.
    pub fn next_attempt(&self, hash: &str, seat: &str) -> Result<u32, StoreError> {
        let of_the_seat = |id: &str| turn_spawn_id(hash, seat, attempt_of(id)) == id;
        count_requests(&self.critiques, "the critique stream", of_the_seat)
    }

    /// WHO IS ASKED NEXT (spec 232) on the text of `hash`, in seat order, read from the record alone but
    /// for `speaking`, the seats whose turn is under way in the call that asks. No seat is asked on a
    /// text that is settled or closed, none while it speaks, and none that has had
    /// [`ASKS_BETWEEN_DECISIONS`] turns on the text started since the author's last decision governing
    /// the spec: its last word then waits for the author. A seat with no turn on the text, or with
    /// something it was not given ([`meeting`]), is asked for a turn. When the room is quiet, no seat
    /// speaking and none left to be given anything, each seat whose last word is a remark is asked
    /// whether anything in it still waits for the author.
    pub fn asks(&self, seats: &[String], hash: &str, speaking: &[String]) -> Vec<(String, Ask)> {
        if !self.stands(seats, hash).is_owing() {
            return Vec::new();
        }
        self.on_text(seats, hash).asks(speaking)
    }

    /// What is recorded about the text of `hash`, read with the seats `seats` ([`OnText`]).
    fn on_text<'a>(&'a self, seats: &'a [String], hash: &str) -> OnText<'a> {
        let Self { turns, asked, .. } = self;
        let decisions = &self.decisions;
        OnText::read(seats, turns, decisions, asked, &self.spec, &self.root, hash)
    }

    /// Start a turn on the text of `hash` of every seat asked for one ([`start_turns`]), each at its
    /// next attempt ([`Self::next_attempt`]).
    pub fn start_turns<E: From<StoreError>>(
        self,
        hash: &str,
        messages: impl Fn(&Self) -> Vec<(String, String)>,
        read: impl FnMut() -> Result<Self, E>,
        request: impl FnMut(&str, u32, &str) -> Result<(), E>,
    ) -> Result<(Self, Vec<StartedTurn>), E> {
        let number = |record: &Self, seat: &str| record.next_attempt(hash, seat);
        start_turns(self, messages, number, read, request)
    }

    /// The author's last decision: one a terminal recorded that governs the spec
    /// ([`terminal_ruling`]), `None` where there is none.
    pub fn last_ruling(&self) -> Option<&Event> {
        self.rulings().next_back().map(|(event, _)| event)
    }

    /// WHAT THE MEETING HEARS OF ITS AUTHOR, in log order, each record beside its data: every decision a
    /// terminal recorded that governs the spec ([`terminal_ruling`]). With [`Self::asked_about_it`] it is
    /// all that a seat is told ([`Self::rows`]) and the room shows ([`Self::transcript`]) beside the turns
    /// and the messages.
    fn rulings(&self) -> impl DoubleEndedIterator<Item = (&Event, Value)> {
        let ruling = |event| Some((event, terminal_ruling(event, &self.spec, &self.root)?));
        self.decisions.iter().filter_map(ruling)
    }

    /// What it hears of questions: each asked about the spec ([`is_about`]), with its answers.
    fn asked_about_it(&self) -> impl Iterator<Item = &Asked> {
        let is_about_it = |asked: &&Asked| is_about(asked, &self.spec, &self.root);
        self.asked.iter().filter(is_about_it)
    }

    /// Whether the next turn of `seat`, one of `seats`, on the text of `hash` is a cold read
    /// ([`is_cold_read`]), which takes a session that was given nothing yet.
    pub fn reads_cold(&self, seat: &str, seats: &[String], hash: &str) -> bool {
        is_cold_read(seats, seat, self.last_word(seat, seats, hash).is_some())
    }

    /// The words of the last turn of `seat`, one of `seats`, on the text of `hash`: its last word,
    /// which waits for the author while it holds the text open. `None` where it has had no turn on it.
    pub fn last_word<'a>(&'a self, seat: &str, seats: &'a [String], hash: &str) -> Option<&'a str> {
        let last = self.on_text(seats, hash).last_turn(seat, Position::MAX);
        last.map(|turn| turn.words.as_str())
    }

    /// The words the turn `id` recorded, or why it recorded none ([`SpawnResult::words`]), `None` when its
    /// spawn has no result.
    pub fn spoken(&self, id: &str) -> Result<String, Option<String>> {
        spoken_on(&self.critiques, id)
    }

    /// The requests the spec answers that stand ([`standing_requests`]).
    pub fn standing_requests(&self) -> Vec<(Position, Value)> {
        standing_requests(&self.decisions, &self.spec, &self.root)
    }

    /// Every line of what is recorded about the spec, as `seat` is told it, in the order it was
    /// recorded: each turn on any text of the spec, each request that stands
    /// ([`Self::standing_requests`]), every other decision a terminal recorded that governs the spec,
    /// whatever has superseded it, and every question asked about it, where it was first asked, with
    /// the answer that stands.
    fn rows(&self, seat: &str) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        rows.extend(self.turns.said.iter().map(|turn| {
            let words = indented(&turn.words);
            let slots = [
                ("seat", &*turn.seat),
                ("hash", &turn.hash),
                ("words", &words),
            ];
            let own = turn.seat == seat;
            Row::at(turn.recorded, RowOf::Turn { own }, fill(SEAT_TURN, &slots))
        }));
        let requests = self.standing_requests();
        rows.extend(self.rulings().map(|(event, ruling)| {
            let ruling = ruling.to_string();
            let stands = requests.iter().any(|(at, _)| *at == event.position);
            let (of, told) = if stands {
                (RowOf::Request, SEAT_REQUEST)
            } else {
                (RowOf::Other, SEAT_DECISION)
            };
            Row::at(event.position, of, fill(told, &[("ruling", &ruling)]))
        }));
        rows.extend(self.asked_about_it().map(|asked| {
            let stated = asked.stated.iter().map(|stated| stated.position);
            let answered = asked.answers.iter().map(|answer| answer.position);
            Row {
                latest: stated.chain(answered).max().unwrap_or_default(),
                ..Row::at(
                    asked.stated[0].position,
                    RowOf::Other,
                    questions::told_row(asked),
                )
            }
        }));
        rows.sort_by_key(|row| row.at);
        rows
    }

    /// The prompt `seat`, one of `seats`, is started with on the spec's `text` (spec 229), each part a
    /// registered text ([`crate::prompt_surface`]): whose seat it is, who else is seated, how it takes
    /// its turn and the three things a turn says, the requests that stand
    /// ([`Self::standing_requests`]) or that none is on record, then
    /// what else is recorded of the meeting ([`Self::rows`]), in the order it was recorded, the
    /// quiet room's question where that is what it is asked ([`Ask::Quiet`]), and last the text
    /// verbatim. A cold read ([`Self::reads_cold`]) is handed no turn and not who is seated.
    pub fn seat_prompt(&self, seat: &str, seats: &[String], text: &str, ask: Ask) -> String {
        let is_cold = self.reads_cold(seat, seats, &critique_hash(text));
        let (requests, rows): (Vec<Row>, Vec<Row>) = (self.rows(seat).into_iter())
            .filter(|row| !is_cold || !matches!(row.of, RowOf::Turn { .. }))
            .partition(|row| row.of == RowOf::Request);

        let mut prompt = fill(SEAT_FRAMING, &[("seat", seat)]);
        if !is_cold {
            prompt += &fill(SEAT_ROSTER, &[("seats", &seats.join(", "))]);
        }
        prompt += SEAT_CONTRACT;
        prompt += &fill(SEAT_FORMS, &FORMS);
        if requests.is_empty() {
            prompt += SEAT_NO_REQUEST;
        }
        prompt += &listed(SEAT_REQUESTS, requests.into_iter().map(|row| row.text));
        prompt += &listed(SEAT_RECORD, rows.into_iter().map(|row| row.text));
        if ask == Ask::Quiet {
            prompt += &fill(SEAT_QUIET, &FORMS);
        }
        prompt + &self.whole(text)
    }

    /// The spec's `text`, whole, as a seat is given it.
    fn whole(&self, text: &str) -> String {
        let slots = [
            ("spec_path", &*self.spec),
            ("hash", &critique_hash(text)),
            ("spec_text", text),
        ];
        fill(SEAT_SPEC, &slots)
    }

    /// What `seat`, one of `seats`, is asked `ask` with on the spec's `text` (spec 232). A seat whose
    /// session is not `open`, and one that reads the text cold ([`Self::reads_cold`]), is handed the
    /// record whole ([`Self::seat_prompt`]). One whose session is open from its last turn, on whichever
    /// text, is given, in one message, what it was not given when that turn was asked for: each line
    /// recorded since ([`Self::rows`]) but its own turns, and after a cold read who is seated and every
    /// turn recorded before it too; then what it is asked, the three things a turn says and, where that
    /// turn was on another text, this one, whole.
    pub fn asking(&self, seat: &str, seats: &[String], text: &str, ask: Ask, open: bool) -> String {
        let hash = critique_hash(text);
        let of_the_seat = self.turns.said.iter().filter(|turn| turn.seat == seat);
        let is_given = open && !self.reads_cold(seat, seats, &hash);
        let Some(last) = last_started(of_the_seat).filter(|_| is_given) else {
            return self.seat_prompt(seat, seats, text, ask);
        };
        let was_cold = self.on_text(seats, &last.hash).was_cold(seat, last);
        let rows = self.rows(seat).into_iter().filter(|row| {
            if row.latest > last.started {
                row.of != RowOf::Turn { own: true }
            } else {
                was_cold && matches!(row.of, RowOf::Turn { .. })
            }
        });
        let given = listed(SEAT_GIVEN, rows.map(|row| row.text));

        let mut message = String::new();
        if was_cold {
            message += &fill(SEAT_ROSTER, &[("seats", &seats.join(", "))]);
        }
        message += &given;
        let has_changed = last.hash != hash;
        message += &match ask {
            Ask::Turn if has_changed => fill(SEAT_CHANGED, &[("hash", &hash)]),
            Ask::Turn => fill(SEAT_NEXT, &[("hash", &hash)]),
            Ask::Quiet => fill(SEAT_QUIET, &FORMS),
        };
        message += &fill(SEAT_FORMS, &FORMS);
        if has_changed {
            message += &self.whole(text);
        }
        message
    }
}

/// The words a turn's kind is read by ([`Turn::kind`]), as the texts that tell a seat of a spec's
/// meeting of them name them.
const FORMS: [(&str, &str); 2] = [("nothing", NOTHING_TO_ADD), ("author", FOR_THE_AUTHOR)];

/// What a seat is asked for (spec 232), as [`OnText::asks`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// A turn: it has none yet, or there is something it was not given.
    Turn,
    /// Whether anything in its last word, a remark, still waits for the author: what a seat with
    /// nothing left to be given is asked once the room is quiet.
    Quiet,
}

/// One line of what is recorded about a spec, as a seat is told it ([`MeetingRecord::rows`]).
struct Row {
    /// Where it stands among the others: where it was recorded, a question where it was first asked.
    at: Position,
    /// Where the last record of it stands: a question's last statement or answer.
    latest: Position,
    of: RowOf,
    text: String,
}

impl Row {
    /// A line recorded once, at `at`.
    fn at(at: Position, of: RowOf, text: String) -> Self {
        let latest = at;
        Row {
            at,
            latest,
            of,
            text,
        }
    }
}

/// What a [`Row`] tells.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowOf {
    /// A seat's turn, `own` when it is the turn of the seat that is told.
    Turn { own: bool },
    /// A request that stands.
    Request,
    /// Any other decision of the author's, or a question.
    Other,
}

/// THE REVIEWERS OF A PIECE'S MEETING (spec 234) on a panel of `steps`: the agent of every lens step and
/// every adversary step, in step order, each once at the first step that names it, beside the role token
/// that step gives it ([`review_step_role`]), under which it speaks. The adjudicator is none: it decides
/// what they cannot settle.
pub fn reviewers_of(steps: &[ReviewStep]) -> Vec<(String, String)> {
    let mut seated = BTreeSet::new();
    let mut reviewers = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        if step.adjudicator().is_some() {
            continue;
        }
        let k = step_ordinal(steps, index);
        for agent in step.agents().iter().filter(|agent| seated.insert(*agent)) {
            reviewers.push((review_step_role(step.kind(), agent, k), agent.clone()));
        }
    }
    reviewers
}

/// Who meets to review one attempt of a piece (spec 234), and what was asked for: what its meeting is
/// read with ([`Self::meeting`]). Its reviewers sit in it, and its builder under [`ROLE_IMPLEMENTER`].
pub struct PieceRoom {
    pub unit: String,
    pub attempt: u32,
    /// The role token of each reviewer ([`reviewers_of`]).
    pub reviewers: Vec<String>,
    /// The data of each request the piece's spec answers that stands ([`standing_requests`]).
    pub requests: Vec<Value>,
}

impl PieceRoom {
    /// The id of the `turn`-th turn of `seat` here ([`spawn_turn_id`]).
    pub fn turn_id(&self, seat: &str, turn: u32) -> String {
        spawn_turn_id(&self.unit, seat, self.attempt, turn)
    }

    /// Whether `id` is a turn of `seat` here.
    fn is_turn_of(&self, id: &str, seat: &str) -> bool {
        attempt_met_on(id) == Some((&self.unit, self.attempt)) && spawn_role(id) == seat
    }

    /// The meeting here as `run`, the records of the run in log order, holds it.
    pub fn meeting(&self, run: Vec<Event>) -> PieceMeeting<'_> {
        PieceMeeting {
            room: self,
            turns: turns_on(&run, &self.unit, self.attempt, true),
            run,
        }
    }
}

/// The piece and the attempt of it whose meeting the spawn `id` is a turn of ([`spawn_turn_id`]), `None`
/// where it is a turn of none.
fn attempt_met_on(id: &str) -> Option<(&str, u32)> {
    let (unit, attempt) = (unit_of(id)?, attempt_of(id));
    let spelled = spawn_turn_id(unit, spawn_role(id), attempt, turn_of(id)?);
    (spelled == id).then_some((unit, attempt))
}

/// The turns of the meeting on the piece `unit` at `attempt`, among `run`, the records of its run in log
/// order, `is_whole` where they lack none of its requests. A session its host only found silent has not ended its turn
/// ([`is_an_end`]).
fn turns_on<'e>(
    run: impl IntoIterator<Item = &'e Event>,
    unit: &str,
    attempt: u32,
    is_whole: bool,
) -> Turns {
    let seat = |id: &str| {
        let is_here = attempt_met_on(id) == Some((unit, attempt));
        is_here.then(|| spawn_role(id).to_string())
    };
    let starts = |request: &SpawnRequest| Some((seat(&request.id)?, String::new()));
    let unasked = |id: &str| seat(id).filter(|_| !is_whole);
    turns_in(run, starts, is_an_end, unasked)
}

/// The meeting on one attempt of a piece (spec 234) as it stood when the run's record was read.
pub struct PieceMeeting<'a> {
    room: &'a PieceRoom,
    run: Vec<Event>,
    turns: Turns,
}

impl PieceMeeting<'_> {
    /// The meeting as the one rule reads it ([`OnText`]): each turn of the builder's calls every reviewer
    /// back, none reads cold, and a seat's asks are counted from the attempt's first.
    fn on_record(&self) -> OnText<'_> {
        let answers = self.turns.said.iter();
        let answers = answers.filter(|turn| turn.seat == ROLE_IMPLEMENTER);
        OnText {
            seats: &self.room.reviewers,
            has_cold_read: false,
            answers: Some(ROLE_IMPLEMENTER),
            held: TurnKind::ForTheDecider,
            counted_from: None,
            turns: self.turns.said.iter().collect(),
            calls: answers.map(|turn| turn.recorded).collect(),
            closes: Vec::new(),
        }
    }

    /// The seats asked for a turn now, `speaking` those at work: every reviewer that has none or that the
    /// builder has answered since, or, once none of them is left to be asked, the builder where a remark
    /// waits for it. Nobody is asked while a seat is at work, nor a seat that has had
    /// [`ASKS_BETWEEN_DECISIONS`] turns.
    pub fn asks(&self, speaking: &[String]) -> Vec<String> {
        let asked = self.on_record().asks(speaking).into_iter();
        asked.map(|(seat, _)| seat).collect()
    }

    /// Whether `seat` may be asked for another turn in this attempt: it has had fewer than
    /// [`ASKS_BETWEEN_DECISIONS`].
    pub fn has_asks_left(&self, seat: &str) -> bool {
        !self.on_record().is_out_of_asks(seat)
    }

    /// Where the request of the last turn `seat` took stands, 0 where it has taken none: what is recorded
    /// after it, the seat was not given.
    pub fn asked_at(&self, seat: &str) -> Position {
        let had = self.on_record().last_turn(seat, Position::MAX);
        had.map_or(0, |last| last.started)
    }

    /// Whether the meeting has settled: every reviewer's last word is that it has nothing to add, said
    /// when it had been given every remark and the builder's last answer.
    pub fn is_settled(&self) -> bool {
        let on = self.on_record();
        let mut reviewers = self.room.reviewers.iter();
        reviewers.all(|seat| !on.owes(seat, Position::MAX))
    }

    /// The number of the next turn of `seat`: one past how many were requested, whatever became of them.
    /// A request that cannot be read fails it, so a turn's id is never reused.
    pub fn next_turn(&self, seat: &str) -> Result<u32, StoreError> {
        let of_the_seat = |id: &str| self.room.is_turn_of(id, seat);
        Ok(count_requests(&self.run, "the run's record", of_the_seat)? + 1)
    }

    /// The words the turn `id` recorded, or why it recorded none, `None` when its spawn has no result.
    pub fn spoken(&self, id: &str) -> Result<String, Option<String>> {
        spoken_on(&self.run, id)
    }

    /// The id of each turn asked for here that has not ended ([`has_ended_lenient`]): one under way, or one
    /// lost with nothing on record that says so.
    pub fn unended(&self) -> Vec<String> {
        let asked = recorded_lenient(&self.run).into_keys();
        let is_unended = |id: &String| {
            self.room.is_turn_of(id, spawn_role(id)) && !has_ended_lenient(&self.run, id)
        };
        asked.filter(is_unended).collect()
    }

    /// Each turn `is_told`, as a row, in the order their words were recorded.
    fn rows(&self, is_told: impl Fn(&Turn) -> bool) -> Vec<String> {
        let told = self.turns.said.iter().filter(|turn| is_told(turn));
        let row = |turn: &Turn| {
            let words = indented(&turn.words);
            fill(ROOM_TURN, &[("seat", &turn.seat), ("words", &words)])
        };
        told.map(row).collect()
    }

    /// What `seat` is told as a session of its is seated, after what its piece is now: whose seat it is and
    /// who else sits here, how it speaks, the requests that stand or that none is on record, and every
    /// word said so far, its own among them.
    pub fn opening(&self, seat: &str) -> String {
        let room = self.room;
        let seats = [room.reviewers.join(", "), ROLE_IMPLEMENTER.to_string()].join(", ");
        let slots = [("seat", seat), ("unit", &*room.unit), ("seats", &*seats)];
        let mut told = fill(ROOM_FRAMING, &slots);
        told += &if seat == ROLE_IMPLEMENTER {
            ROOM_ANSWERS.to_string()
        } else {
            ROOM_CONTRACT.to_string() + &fill(ROOM_FORMS, &ROOM_WORDS)
        };
        if room.requests.is_empty() {
            told += ROOM_NO_REQUEST;
        }
        let request = |ruling: &Value| fill(SEAT_REQUEST, &[("ruling", &ruling.to_string())]);
        told += &listed(ROOM_REQUESTS, room.requests.iter().map(request));
        told + &listed(ROOM_RECORD, self.rows(|_| true))
    }

    /// What `seat`'s open session is given to ask it for its next turn: in one message, every word of
    /// another seat's it was not given when it was last asked, then what it is asked.
    pub fn asking(&self, seat: &str) -> String {
        let since = self.asked_at(seat);
        let ungiven = |turn: &Turn| turn.seat != seat && turn.recorded > since;
        let given = listed(SEAT_GIVEN, self.rows(ungiven));
        if seat == ROLE_IMPLEMENTER {
            given + ROOM_ANSWER
        } else {
            given + ROOM_NEXT + &fill(ROOM_FORMS, &ROOM_WORDS)
        }
    }

    /// What the builder is given ahead of all else when its last change turned gates red: what each of
    /// them said, in `evidence`, and that it is the one to mend it.
    pub fn red_gates(evidence: &[String]) -> String {
        let row = |said: &String| fill(ROOM_RED_ROW, &[("said", &indented(said))]);
        listed(ROOM_RED, evidence.iter().map(row))
    }

    /// What the builder is given ahead of all else when its account has no answer for files the piece
    /// leaves changed (spec 221): that it is to record it again, whole, and `files`, what is on record of
    /// each.
    pub fn silent(files: &str) -> String {
        listed(ROOM_SILENT, [format!("\n\n{}", files.trim())])
    }

    /// What a reviewer's open session is given ahead of the builder's words when the builder has changed
    /// the piece since that seat was last asked: `change`, the gates' verdicts on the new commit and what
    /// it changes, and `account`, the piece's account where it was told again. Empty where neither is.
    pub fn changed(change: &str, account: &str) -> String {
        let told = [account.trim(), change.trim()];
        let told = told.into_iter().filter(|told| !told.is_empty());
        listed(ROOM_CHANGED, told.map(|told| format!("\n\n{told}")))
    }

    /// The whole conversation, as the decider is given it.
    pub fn conversation(&self) -> String {
        listed(ROOM_DECIDER, self.rows(|_| true))
    }
}

/// The words a turn's kind is read by ([`Turn::kind_by`]), as the texts that tell a reviewer in a piece's
/// meeting of them name them.
const ROOM_WORDS: [(&str, &str); 2] = [("nothing", NOTHING_TO_ADD), ("decider", FOR_THE_DECIDER)];

/// One thing the room shows of a meeting (specs 236 and 239): where and when its record was made, and by
/// whom, a turn's seat among them, `None` where nothing says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub at: Position,
    pub when: SystemTime,
    pub by: Option<String>,
    /// The place of the entry it leads to, the turn a seat of a piece's meeting recorded it in: where that reads
    /// now ([`Turns::under_way`]), and for the decider its ruling, or its request until it ruled. `None` for what
    /// leads to itself.
    pub made_in: Option<Position>,
    pub of: EntryOf,
}

/// What an [`Entry`] is: a message of the meeting, or a mark between them, [`EntryOf::TextChanged`] and
/// [`EntryOf::Ended`], which nobody recorded as one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryOf {
    /// A seat's turn, its words whole.
    Turn {
        says: TurnKind,
        words: String,
        /// The hash of its text, where the meeting was on another by the time it was recorded.
        earlier_text: Option<String>,
        /// Whether it was asked for before an end of the meeting and recorded after it.
        after_the_end: bool,
    },
    /// The session of a seat's turn ended with none, and `why`.
    Lost { why: String },
    /// A seat was asked for a turn, and no answer is recorded yet, or the decider for its ruling.
    Asked,
    /// The same in a meeting that was left ([`MeetingStands::Left`]), where none will be.
    NeverAnswered,
    /// A change the builder of a piece made in its meeting.
    Change(Change),
    /// What the decider of a piece ruled, its words ([`words_of_ruling`]), and whether the piece was approved by it: as the
    /// meeting ended, so a reject that held nothing back `approves`.
    Ruling { approves: bool, words: String },
    /// A decision, of the author's on a spec or of a seat or the decider of a piece; `request` holds
    /// the words of one that is a request, `answers` what it answers where it is an answer too, `closes` whether
    /// the meeting ended by it, and `open` the last words that held the text open when it was made, in seat
    /// order.
    Decision {
        id: String,
        summary: String,
        request: Option<String>,
        answers: Option<Answered>,
        closes: bool,
        open: Vec<OpenWord>,
    },
    /// An answer, `open` as a decision's, and empty for one that is not known or that hands its question to
    /// the owner, which decide nothing, and for one in a piece's meeting, of which nothing says what it settles.
    Answer {
        id: String,
        answers: Answered,
        open: Vec<OpenWord>,
    },
    /// What an orchestrator said to the others about the spec, which no seat was given, or about a file the
    /// piece names, `reply_to` the id of the message it answers.
    Message {
        id: String,
        text: String,
        reply_to: Option<String>,
    },
    /// A question about the spec, or one a seat of a piece raised, as this record states it, and whose it is to
    /// answer as of the moment shown (spec 241): whether it `is_open`, and since when it is the owner's in UTC
    /// ([`Asked::the_owners_since`]), `None` for an open one that is the orchestrator's.
    Question {
        id: String,
        summary: String,
        quote: String,
        choices: Vec<Choice>,
        recommends: String,
        is_open: bool,
        the_owners_since: Option<String>,
        /// The answer that stands, where no entry of the meeting tells it, as one given after the meeting ended.
        #[serde(skip_serializing_if = "Option::is_none")]
        answered: Option<Answered>,
    },
    /// The account of the piece, which its builder told again. It decides nothing.
    Account { id: String, summary: String },
    /// From here turns were asked for on another text, both named by their hashes.
    TextChanged { from: String, to: String },
    /// The meeting ended here: a spec's as its text was settled, or closed by its author while the seats
    /// `owed` owed a turn, and a piece's, of which nobody owes any, as [`MeetingShown::stands`] says.
    Ended { owed: Option<Vec<String>> },
}

/// What the decider said in `output` beside the line its verdict is read from ([`words_of`]), or, where it said
/// nothing else, each finding that line requires, on a line of its own.
fn words_of_ruling(output: &str) -> String {
    let words = words_of(output);
    if !words.is_empty() {
        return words;
    }
    let verdict = Adjudication::parse(output).unwrap_or_default();
    let findings = verdict.required.iter().map(|item| item.finding.trim());
    findings.collect::<Vec<_>>().join("\n")
}

/// `shown`, each thing the room shows of one meeting, in the order of the log: an end stands after the record
/// that made it, and a change of text before what was asked there. A question keeps its answer only where no
/// other entry tells it.
fn in_log_order(mut shown: Vec<Entry>) -> Vec<Entry> {
    let told = shown.iter().filter_map(|entry| match &entry.of {
        EntryOf::Answer { answers, .. } => Some(answers),
        EntryOf::Decision { answers, .. } => answers.as_ref(),
        _ => None,
    });
    let told: Vec<Answered> = told.cloned().collect();
    for entry in &mut shown {
        if let EntryOf::Question { answered, .. } = &mut entry.of {
            answered.take_if(|answer| told.contains(answer));
        }
    }
    shown.sort_by_key(|entry| {
        let rank = match entry.of {
            EntryOf::TextChanged { .. } => 0,
            EntryOf::Ended { .. } => 2,
            _ => 1,
        };
        (entry.at, rank)
    });
    shown
}

impl EntryOf {
    /// `event` as the statement of a question, which `asked` says whose it is now, `None` where it states none of
    /// those.
    fn question(event: &Event, asked: &[Asked]) -> Option<Self> {
        let stated = questions::asked(std::slice::from_ref(event)).pop()?;
        let now = asked.iter().find(|one| one.id == stated.id)?;
        let question = stated.question;
        Some(EntryOf::Question {
            id: stated.id,
            summary: stated.summary,
            quote: question.quote,
            choices: question.choices,
            recommends: question.recommends,
            is_open: now.is_open(),
            the_owners_since: now.the_owners_since().map(utc),
            answered: now.standing().map(|answer| Answered::of(&now.id, answer)),
        })
    }

    /// WHAT A SEAT OF A PIECE'S MEETING, OR ITS DECIDER, RECORDED by the decision `event` of its session's, as the
    /// room shows it: a question, an account, or else a decision, of what is listed among what peers decided
    /// ([`is_listed`]). `None` for the rest, as a claim on a question already asked and the entry of what a
    /// session was told. `asked` says whose each question is ([`Self::question`]).
    fn recorded(event: &Event, asked: &[Asked]) -> Option<Self> {
        if let Some(question) = Self::question(event, asked) {
            return Some(question);
        }
        let is_account = is_an_account(event);
        if !is_account && !is_listed(event) {
            return None;
        }
        let data = questions::payload(event)?;
        let of = |key| said(&data, key).unwrap_or_default();
        let (id, summary) = (of("id"), of("summary"));
        Some(match is_account {
            true => EntryOf::Account { id, summary },
            false => EntryOf::Decision {
                id,
                summary,
                request: None,
                answers: None,
                closes: false,
                open: Vec::new(),
            },
        })
    }

    /// Whether it is in the list of what was decided: a decision, a request and a close among them, a ruling,
    /// or an answer that settles its question.
    pub fn decides(&self) -> bool {
        match self {
            EntryOf::Decision { .. } | EntryOf::Ruling { .. } => true,
            EntryOf::Answer { answers, .. } => answers.settles,
            _ => false,
        }
    }
}

/// A change the builder of a piece made in its meeting, as the record has it: its `commit`, and not the lines
/// it changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    pub commit: String,
    /// Each gate that gave a verdict on it, once, in the order they first did.
    pub gates: Vec<GateRan>,
    /// Whether its gates are still running.
    pub running: bool,
}

impl Change {
    /// Take in `verdict`, which one of its gates gave: its last stands.
    fn checked(&mut self, verdict: &Event) {
        let Some(verdict) = verdict.decode::<Value>() else {
            return;
        };
        let said = |key: &str| verdict[key].as_str().unwrap_or_default().to_string();
        let ran = GateRan {
            gate: said("gate"),
            red: (verdict["pass"] != true).then(|| said("evidence")),
        };
        match self.gates.iter_mut().find(|other| other.gate == ran.gate) {
            Some(before) => *before = ran,
            None => self.gates.push(ran),
        }
    }

    /// The gates that are red on it, as the cause of the failure they are ([`ledger::gate_cause`]); `None`
    /// where none is.
    fn cause(&self) -> Option<String> {
        let red = self.gates.iter().filter(|ran| ran.red.is_some());
        let red: Vec<String> = red.map(|ran| ledger::gate_cause(&ran.gate)).collect();
        (!red.is_empty()).then(|| red.join(", "))
    }
}

/// A gate that ran on a [`Change`], and what it said where it is `red`, `None` where it passed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GateRan {
    pub gate: String,
    pub red: Option<String>,
}

/// The last word of `seat` when a decision was made, where it held the text open then: `at` is the place
/// of its turn. The record does not say that the decision answers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OpenWord {
    pub at: Position,
    pub seat: String,
}

/// What an answer says to the question whose id is `question`, `None` where it says that it is not
/// known, and where it hands the question to the owner, which `for_the_owner` then says why (spec 241).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Answered {
    pub question: String,
    pub says: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_the_owner: Option<String>,
    /// Whether it settles the question ([`questions::Answer::settles`]).
    #[serde(skip)]
    settles: bool,
}

impl Answered {
    /// What `answer` says to the question whose id is `question`.
    pub fn of(question: &str, answer: &questions::Answer) -> Self {
        Answered {
            question: question.to_string(),
            says: answer.form.says().map(str::to_string),
            for_the_owner: answer.form.for_the_owner().map(str::to_string),
            settles: answer.settles(),
        }
    }
}

/// Each answer to one of `asked`, by its place, with the id it is under.
fn answers_to<'a>(
    asked: impl IntoIterator<Item = &'a Asked>,
) -> BTreeMap<Position, (&'a str, Answered)> {
    let of_each = asked.into_iter().flat_map(|asked| {
        asked.answers.iter().map(|answer| {
            let answered = Answered::of(&asked.id, answer);
            (answer.position, (&*answer.id, answered))
        })
    });
    of_each.collect()
}

/// The persona id of the seat the spawn `id` is a turn of ([`seat_turn_of`]), `None` where it is none.
fn seat_of(id: &str) -> Option<&str> {
    seat_turn_of(id).map(|(_, seat)| seat)
}

/// Whether `message` is an orchestrator's own words, and none of an agent's, rigger's or the owner's.
fn is_own_words(message: &Message) -> bool {
    message.sender() == Sender::Orchestrator
}

/// The labels a message is about the spec at `spec` by: its number and its file.
fn labels_of(spec: &str) -> BTreeSet<Label> {
    let by_file = Label::new(Kind::File, spec);
    Label::of_spec(spec).into_iter().chain([by_file]).collect()
}

/// Whether `message` is one the room shows of a meeting when it was sent in mid meeting: an orchestrator's own
/// words, which have one of the labels `names` that meeting goes by, a spec's its own ([`labels_of`]) and a
/// piece's those its agents listen to ([`heard_by`]), or which answer one of `shown`, the ids of those shown
/// before it.
fn is_of_the_room(message: &Message, names: &BTreeSet<Label>, shown: &BTreeSet<String>) -> bool {
    let answers = message.act.answers();
    is_own_words(message)
        && (any_meets(&message.about, names) || answers.is_some_and(|ask| shown.contains(ask)))
}

/// Each message the room shows of the meeting that goes by the labels `names` ([`is_of_the_room`]), among
/// `in_mid_meeting`, what was recorded while that was in progress, in log order.
fn messages_among<'e>(
    in_mid_meeting: impl IntoIterator<Item = &'e Event>,
    names: &BTreeSet<Label>,
) -> Vec<(&'e Event, EntryOf)> {
    let mut shown = BTreeSet::new();
    let said = in_mid_meeting.into_iter().filter_map(|event| {
        let message = messages::message(event)?;
        if !is_of_the_room(&message, names, &shown) {
            return None;
        }
        shown.insert(message.id.clone());
        let of = EntryOf::Message {
            reply_to: message.act.answers().map(str::to_string),
            id: message.id,
            text: message.text,
        };
        Some((event, of))
    });
    said.collect()
}

/// A stretch of a meeting held on one text with the same seats: the first request `start` of it, and where
/// and how its text ended ([`MeetingRecord::end_of`]), `None` while it is open.
struct Span<'a> {
    start: &'a Start,
    end: Option<(Position, Meeting)>,
}

/// The one of `spans` a record made at `at` was made in, `None` where the meeting was not in progress then:
/// before its first request, or after the end of the text a turn had last been asked on. The record an end
/// was made by is still in it.
fn in_progress<'a, 'b>(spans: &'b [Span<'a>], at: Position) -> Option<&'b Span<'a>> {
    let last = spans.iter().rfind(|span| span.start.at < at);
    last.filter(|span| span.end.as_ref().is_none_or(|(end, _)| at <= *end))
}

/// THE ROOM'S READING (spec 236) of what a seat is handed: the meetings there are, and one of them whole.
impl MeetingRecord {
    /// Every meeting on record, by its spec's place in the project at `root`, whichever clone's call held
    /// it and however a request spells the path: one for each spec a turn was asked on. `critiques` holds
    /// every request and result of the critique's own stream and `log` every decision of the project's
    /// record, each in log order; a record holds of them the requests and results on its spec's texts, the
    /// decisions, questions and answers its meeting hears, one the owner gave in a word passed on among them,
    /// and the messages the room may show of it ([`is_of_the_room`]), whenever each was sent.
    fn each(critiques: &[Event], log: &[Event], root: &Path) -> Vec<Self> {
        let asked = questions::asked(log);

        // The specs met on each text, which is one critique run whatever path holds it.
        let mut met: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for event in critiques.iter().filter(|e| e.type_ == TYPE_SPAWN_REQUESTED) {
            let Ok(request) = SpawnRequest::from_event(event) else {
                continue;
            };
            if let (Some(_), Some(text)) = (seat_of(&request.id), unit_of(&request.id)) {
                let specs = met.entry(text.to_string()).or_default();
                specs.insert(spec_name(root, &request.title));
            }
        }
        let mut meetings: BTreeMap<String, Self> = BTreeMap::new();
        for spec in met.values().flatten() {
            let of_it = |stated: &questions::Stated| is_one_spec(&stated.spec, spec, root);
            let about_it = asked.iter().filter(|asked| asked.stated.iter().any(of_it));
            let record = || Self {
                critiques: Vec::new(),
                turns: turns(&[], spec, root),
                decisions: Vec::new(),
                asked: about_it.cloned().collect(),
                spec: spec.clone(),
                root: root.to_path_buf(),
            };
            meetings.entry(spec.clone()).or_insert_with(record);
        }

        for event in critiques {
            let spawn = record_id_of(&event.data);
            let on = spawn.and_then(|spawn| met.get(unit_of(&spawn)?));
            for spec in on.into_iter().flatten() {
                let meeting = meetings.get_mut(spec).expect("each spec met has a record");
                meeting.critiques.push(event.clone());
            }
        }
        let mut hearing: BTreeMap<Position, Vec<String>> = BTreeMap::new();
        for (spec, meeting) in &meetings {
            for asked in &meeting.asked {
                let stated = asked.stated.iter().map(|stated| stated.position);
                let answered = asked.answers.iter().map(|answer| answer.position);
                for at in stated.chain(answered) {
                    hearing.entry(at).or_default().push(spec.clone());
                }
            }
        }
        let mut messages: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for event in log {
            let asked = hearing.remove(&event.position);
            // A message governs nothing and asks nothing, and one that answers is the owner's, heard as an answer.
            if let Some(message) = messages::message(event).filter(|_| asked.is_none()) {
                for (spec, meeting) in &mut meetings {
                    let shown = messages.entry(spec.clone()).or_default();
                    if is_of_the_room(&message, &labels_of(spec), shown) {
                        shown.insert(message.id.clone());
                        meeting.decisions.push(event.clone());
                    }
                }
                continue;
            }
            let ruling = made_at_a_terminal(event);
            let governed = ruling
                .iter()
                .flat_map(|ruling| governed_specs(ruling, root));
            let asked = asked.into_iter().flatten();
            for spec in governed.chain(asked).collect::<BTreeSet<_>>() {
                if let Some(meeting) = meetings.get_mut(&spec) {
                    meeting.decisions.push(event.clone());
                }
            }
        }
        let read = meetings.into_values().map(|mut meeting| {
            meeting.turns = turns(&meeting.critiques, &meeting.spec, root);
            meeting
        });
        read.collect()
    }

    /// Whether the decision recorded at `at` is a message.
    fn holds_a_message(&self, at: Position) -> bool {
        let decision = self.decisions.iter().find(|event| event.position == at);
        decision.and_then(messages::message).is_some()
    }

    /// Whether nothing of the record was recorded after the place `at`.
    fn ends_by(&self, at: Position) -> bool {
        let lasts = [&self.critiques, &self.decisions].map(|events| events.last());
        lasts.into_iter().flatten().all(|last| last.position <= at)
    }

    /// The record as it stood once what was recorded at `at` was: what of it was recorded by then.
    fn by(&self, at: Position) -> Self {
        let by_then = |events: &[Event]| -> Vec<Event> {
            let by_then = events.iter().filter(|event| event.position <= at);
            by_then.cloned().collect()
        };
        let (critiques, decisions) = (by_then(&self.critiques), by_then(&self.decisions));
        Self {
            turns: turns(&critiques, &self.spec, &self.root),
            asked: questions::asked(&decisions),
            critiques,
            decisions,
            spec: self.spec.clone(),
            root: self.root.clone(),
        }
    }

    /// Where the meeting stands ([`Self::stands`]): on the last text a turn was asked on, with the seats
    /// that request names, whichever the workflow names now. `None` where no turn was ever asked for.
    pub fn standing(&self) -> Option<Meeting> {
        let last = self.turns.started.last()?;
        Some(self.stands(&self.seats_at(last), &last.hash))
    }

    /// The seats the meeting was held with when `start` was requested; one that names none was held
    /// with the seat it is for.
    fn seats_at(&self, start: &Start) -> Vec<String> {
        if !start.seats.is_empty() {
            return start.seats.clone();
        }
        let request = self.critiques.iter().find(|e| e.position == start.at);
        let id = request.and_then(|event| record_id_of(&event.data));
        id.iter()
            .filter_map(|id| seat_of(id))
            .map(str::to_string)
            .collect()
    }

    /// THE MOMENT THE TEXT OF `start` ENDED, held with the seats that request names, and how; `None`
    /// while it is open. [`meeting`] decides: it is asked of the record as it stood at each turn and each
    /// decision, the moments that can end a text, and since nothing recorded later undoes an end, the
    /// first of them it names one at is that moment.
    fn end_of(&self, start: &Start) -> Option<(Position, Meeting)> {
        let seats = self.seats_at(start);
        let stood = |until: Position| {
            let mut turns = self.turns.clone();
            turns.said.retain(|turn| turn.recorded <= until);
            let by_then = self
                .decisions
                .iter()
                .filter(|event| event.position <= until);
            let decisions: Vec<Event> = by_then.cloned().collect();
            let (spec, root) = (&self.spec, &self.root);
            meeting(
                &seats,
                &turns,
                &decisions,
                &self.asked,
                spec,
                root,
                &start.hash,
            )
        };
        let on_it = self
            .turns
            .said
            .iter()
            .filter(|turn| turn.hash == start.hash);
        let decided = self.decisions.iter().map(|event| event.position);
        let mut moments: Vec<Position> = on_it.map(|turn| turn.recorded).chain(decided).collect();
        moments.sort_unstable();
        let ended = moments.partition_point(|at| stood(*at).is_owing());
        moments.get(ended).map(|at| (*at, stood(*at)))
    }

    /// The meeting's spans, in order. A turn asked for on another text or with other seats begins one, and
    /// so opens again a meeting that had ended.
    fn spans(&self) -> Vec<Span<'_>> {
        let held_as_one =
            |one: &Start, next: &Start| one.hash == next.hash && one.seats == next.seats;
        let held = self.turns.started.chunk_by(held_as_one);
        held.map(|held| Span {
            start: &held[0],
            end: self.end_of(&held[0]),
        })
        .collect()
    }

    /// The last words that held the text open when the record at `at` was made, in seat order: those of the
    /// text the meeting was held on then ([`in_progress`]).
    fn open_at(&self, spans: &[Span], at: Position) -> Vec<OpenWord> {
        let Some(Span { start, .. }) = in_progress(spans, at) else {
            return Vec::new();
        };
        let seats = self.seats_at(start);
        let on = self.on_text(&seats, &start.hash);
        let last = seats.iter().filter_map(|seat| on.last_turn(seat, at));
        let open = last.filter(|turn| turn.kind() != TurnKind::Nothing);
        open.map(|turn| OpenWord {
            at: turn.recorded,
            seat: turn.seat.clone(),
        })
        .collect()
    }

    /// WHAT THE ROOM SHOWS OF THE MEETING, in the order it was recorded: every turn on any text of the
    /// spec, each session lost in mid turn, and every request, other decision, question and answer a seat
    /// is handed ([`Self::rows`]), each where it was recorded; between them where the text changed and
    /// where the meeting ended; and each orchestrator's message about the spec sent while the meeting was
    /// in progress ([`Self::messages`]), which no seat was given. While it is open, a seat whose last
    /// request has no result stands where it was asked; a request a later one of its seat's replaced is not
    /// shown. What a turn came to stands at its request where its result was recorded ahead of that. A record
    /// made after the end that is no turn is not of the meeting, unless a turn was asked for
    /// later. Nothing where no turn was ever asked for.
    pub fn transcript(&self) -> Vec<Entry> {
        let Some(last) = self.turns.started.last() else {
            return Vec::new();
        };
        let events = self.critiques.iter().chain(&self.decisions);
        let events: BTreeMap<Position, &Event> = events.map(|e| (e.position, e)).collect();
        let entry = |at: Position, by: Option<String>, of: EntryOf| Entry {
            at,
            when: events[&at].recorded_at,
            by,
            made_in: None,
            of,
        };
        let spans = self.spans();
        // An end reached once a turn was asked for in the next span ended nothing.
        let next = spans.iter().skip(1).map(|span| span.start.at);
        let next = next.map(Some).chain([None]);
        let ends = spans.iter().zip(next).filter_map(|(span, next)| {
            let end = span.end.clone();
            end.filter(|(at, _)| next.is_none_or(|next| *at < next))
        });
        let ends: Vec<(Position, Meeting)> = ends.collect();
        let end = spans.last().and_then(|span| span.end.as_ref());
        let end = end.map(|(at, _)| *at);
        let is_heard = |at: Position| end.is_none_or(|end| at <= end) || at < last.at;

        let mut shown: Vec<Entry> = Vec::new();
        for pair in self.turns.started.windows(2) {
            let [from, to] = [&pair[0], &pair[1]].map(|start| start.hash.clone());
            if from != to {
                shown.push(entry(pair[1].at, None, EntryOf::TextChanged { from, to }));
            }
        }
        let waited_for = match end {
            None => self.seats_at(last),
            Some(_) => Vec::new(),
        };
        let ended_at: Vec<Position> = ends.iter().map(|(at, _)| *at).collect();
        let of_the_turns = self
            .turns
            .entries(Turn::kind, &waited_for, &ended_at, is_heard, entry);
        shown.extend(of_the_turns);
        let heard = self.heard_of_the_author_and_questions(&spans, &ends);
        let heard = heard
            .into_iter()
            .filter(|(event, _)| is_heard(event.position))
            .chain(self.messages(&spans));
        shown.extend(heard.map(|(event, of)| entry(event.position, recorder_of(event), of)));
        shown.extend(ends.into_iter().map(|(at, stands)| {
            let owed = match stands {
                Meeting::Closed { owed } => Some(owed),
                Meeting::Settled | Meeting::Owing { .. } => None,
            };
            entry(at, None, EntryOf::Ended { owed })
        }));
        in_log_order(shown)
    }

    /// Each record of the author's and of the questions about the spec that a seat is told of
    /// ([`Self::rows`]), as the room shows it: each of [`Self::rulings`], each statement of a question
    /// about it ([`Self::asked_about_it`]) as that record states it, with whose the question is by all that
    /// the meeting's record holds of it, and each answer to one. A record that
    /// is two of them is shown once. `spans` say which last words were open when each was made
    /// ([`Self::open_at`]), and `ends` which of them closed the meeting.
    fn heard_of_the_author_and_questions(
        &self,
        spans: &[Span],
        ends: &[(Position, Meeting)],
    ) -> Vec<(&Event, EntryOf)> {
        let (spec, root) = (&self.spec, &self.root);
        let stated = self.asked_about_it().flat_map(|asked| &asked.stated);
        let of_it = stated.filter(|stated| is_one_spec(&stated.spec, spec, root));
        let stated: BTreeSet<Position> = of_it.map(|stated| stated.position).collect();
        let mut answers = answers_to(self.asked_about_it());
        let mut rulings: BTreeMap<Position, Value> = (self.rulings())
            .map(|(event, ruling)| (event.position, ruling))
            .collect();
        let shown = self.decisions.iter().filter_map(|event| {
            if stated.contains(&event.position) {
                return Some((event, EntryOf::question(event, &self.asked)?));
            }
            let answer = answers.remove(&event.position);
            let Some(ruling) = rulings.remove(&event.position) else {
                let (id, answers) = answer?;
                let of = EntryOf::Answer {
                    id: id.to_string(),
                    open: if answers.settles {
                        self.open_at(spans, event.position)
                    } else {
                        Vec::new()
                    },
                    answers,
                };
                return Some((event, of));
            };
            let of = EntryOf::Decision {
                id: said(&ruling, "id").unwrap_or_default(),
                summary: said(&ruling, "summary").unwrap_or_default(),
                request: said(&ruling, "request"),
                answers: answer.map(|(_, answers)| answers),
                closes: ends.iter().any(|(at, _)| *at == event.position),
                open: self.open_at(spans, event.position),
            };
            Some((event, of))
        });
        shown.collect()
    }

    /// Each message the room shows of the meeting ([`messages_among`]), sent while it was in progress by its
    /// `spans` ([`in_progress`]).
    fn messages(&self, spans: &[Span]) -> Vec<(&Event, EntryOf)> {
        let decisions = self.decisions.iter();
        let in_mid_meeting = decisions.filter(|event| in_progress(spans, event.position).is_some());
        messages_among(in_mid_meeting, &labels_of(&self.spec))
    }
}

/// What a meeting is on, which names it (spec 239): a spec, by its place in the project, or one attempt of a
/// piece of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum MetOn {
    Spec {
        spec: String,
    },
    Piece {
        run: String,
        piece: String,
        attempt: u32,
    },
}

/// How a meeting stands, of either kind: a spec's as [`Meeting`] has it and a piece's as [`MeetingEnd`] has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "stands", rename_all = "snake_case")]
pub enum MeetingStands {
    /// It has not ended, and may go on.
    Open,
    /// No seat had anything left to add.
    Settled,
    /// The author closed it.
    Closed,
    /// The decider approved the piece.
    Approved,
    /// The decider sent the piece back.
    SentBack,
    /// The attempt failed with no ruling, on `cause`: the one its end gives ([`MeetingEnd::Failed`]), or,
    /// where a lane's mark ended it and gives none, the gates red on its last change ([`Change::cause`]).
    /// `None` where the record gives neither.
    Failed { cause: Option<String> },
    /// It has not ended and its run can hold no more: its clone began another, or is gone.
    Left,
}

impl From<&Meeting> for MeetingStands {
    fn from(meeting: &Meeting) -> Self {
        match meeting {
            Meeting::Settled => MeetingStands::Settled,
            Meeting::Closed { .. } => MeetingStands::Closed,
            Meeting::Owing { .. } => MeetingStands::Open,
        }
    }
}

impl From<MeetingEnd> for MeetingStands {
    fn from(end: MeetingEnd) -> Self {
        match end {
            MeetingEnd::Settled => MeetingStands::Settled,
            MeetingEnd::Approved => MeetingStands::Approved,
            MeetingEnd::SentBack => MeetingStands::SentBack,
            MeetingEnd::Failed(cause) => MeetingStands::Failed { cause },
        }
    }
}

/// A place on the log, and when what stands there was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub at: Position,
    pub when: SystemTime,
}

impl From<&Event> for Moment {
    fn from(event: &Event) -> Self {
        Moment {
            at: event.position,
            when: event.recorded_at,
        }
    }
}

/// A meeting as the room shows it, of either kind: what it is on, how it stands, its `entries`, where its
/// first turn was asked for, and where it was last spoken in. One the room only lists, of a run of which not all
/// is kept ([`PieceMeetings::all_kept`]), has no entries: it began where the record first speaks of it, and if a lane's mark
/// ended it its failure names no cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeetingShown {
    pub on: MetOn,
    /// The number a person reads the attempt it is on by ([`ledger::Unit::reads_as`]), the one its piece was
    /// at when its first record was made; `None` for one on a spec.
    pub reads_as: Option<u32>,
    pub stands: MeetingStands,
    pub entries: Vec<Entry>,
    pub began: Moment,
    pub last: Moment,
}

impl MeetingShown {
    /// The meeting `record` holds on its spec, last spoken in at the last of its entries
    /// ([`MeetingRecord::transcript`]); `None` where no turn was ever asked for.
    fn on_a_spec(record: &MeetingRecord) -> Option<Self> {
        let first = record.turns.started.first()?;
        let first = record.critiques.iter().find(|e| e.position == first.at)?;
        let entries = record.transcript();
        let last = entries.last()?;
        Some(MeetingShown {
            on: MetOn::Spec {
                spec: record.spec.clone(),
            },
            reads_as: None,
            stands: MeetingStands::from(&record.standing()?),
            began: first.into(),
            last: Moment {
                at: last.at,
                when: last.when,
            },
            entries,
        })
    }

    /// [`Self::on_a_spec`] of `record`, beside it.
    fn beside(record: MeetingRecord) -> Option<(Self, MeetingRecord)> {
        Some((Self::on_a_spec(&record)?, record))
    }

    /// Whether `event`, a decision recorded since the meeting was read from `record`, changes what is shown
    /// of it: one the meeting hears, or a message the room shows of it, while it is open, and whenever it
    /// comes a record on a question of its own: stated again, which may now be about another spec, or answered
    /// or handed to the owner, which changes whose it is. Until a turn is asked for, which reads the meeting
    /// again, nothing else recorded after its end is of it.
    fn is_changed_by(&self, record: &MeetingRecord, event: &Event) -> bool {
        let MeetingRecord {
            asked, spec, root, ..
        } = record;
        let question = questions::question_on(event);
        let (is_its_own, states) = question.map_or((false, None), |(id, states)| {
            (asked.iter().any(|asked| asked.id == id), states)
        });
        if is_its_own {
            return true;
        }
        if self.stands != MeetingStands::Open {
            return false;
        }
        if let Some(message) = messages::message(event) {
            let said = self.entries.iter().filter_map(|entry| match &entry.of {
                EntryOf::Message { id, .. } => Some(id.clone()),
                _ => None,
            });
            return is_of_the_room(&message, &labels_of(spec), &said.collect());
        }
        states.is_some_and(|about| is_one_spec(&about, spec, root))
            || terminal_ruling(event, spec, root).is_some()
    }
}

/// THE MEETINGS EACH MESSAGE AND EACH QUESTION STANDS IN (spec 321): each that `meetings`, on specs, show,
/// by its id, with its place in every one that shows it, a question's the place of its newest statement there.
/// Each comes with the record it was read from. A word of the owner's that answers a question is a message that
/// a meeting shows as that answer; any other answer stands in none.
fn standing_in<'a>(
    meetings: impl IntoIterator<Item = (&'a MeetingShown, &'a MeetingRecord)>,
) -> Standing {
    let mut standing = Standing::new();
    for (meeting, record) in meetings {
        for entry in &meeting.entries {
            let id = match &entry.of {
                EntryOf::Message { id, .. } | EntryOf::Question { id, .. } => id,
                EntryOf::Answer { id, .. } if record.holds_a_message(entry.at) => id,
                _ => continue,
            };
            let stands = standing.entry(id.clone()).or_default();
            stands.insert(record.spec.clone(), entry.at);
        }
    }
    standing
}

/// Whether `event`, a request or a result of the critique's stream, is of a seat's turn.
fn is_of_a_turn(event: &Event) -> bool {
    record_id_of(&event.data).is_some_and(|id| seat_of(&id).is_some())
}

/// Whether `event`, a decision, is one the room may show of a meeting, on whichever spec or piece and begun
/// whenever: a question or an answer, a word of the owner's that answers one included, an orchestrator's own
/// message, one a terminal made that governs something, or what a seat of a piece's meeting, or its decider,
/// recorded ([`EntryOf::recorded`]).
fn may_be_heard(event: &Event) -> bool {
    if questions::question_on(event).is_some() {
        return true;
    }
    if let Some(message) = messages::message(event) {
        return is_own_words(&message);
    }
    let governs = |ruling: Value| string_entries(&ruling["governs"]).next().is_some();
    made_at_a_terminal(event).is_some_and(governs)
        || (attempt_recorded_in(event).is_some() && EntryOf::recorded(event, &[]).is_some())
}

/// THE SPECS' MEETINGS A ROOM ASKED FOR AGAIN AND AGAIN SHOWS (spec 236): what was read of the two streams they
/// are on, kept between one asking and the next, and each meeting as it was last read from that.
pub struct Meetings {
    /// Every request and result of a turn on the critique's own stream ([`is_of_a_turn`]).
    critiques: Kept,
    /// Every decision of the project's record a meeting may hear ([`may_be_heard`]): no record of another
    /// type, since the room shows nothing of what a claim holds.
    decisions: Kept,
    /// How many of each `shown` was read from.
    read_from: (usize, usize),
    shown: Vec<MeetingShown>,
    /// The record each of `shown` was read from, in their order.
    records: Vec<MeetingRecord>,
}

impl Default for Meetings {
    /// None read yet.
    fn default() -> Self {
        let (stream, decisions) = (crate::run::STREAM, &[TYPE_DECISION_MADE]);
        Meetings {
            critiques: Kept::new(stream, TURN_RECORDS, is_of_a_turn),
            decisions: Kept::new(stream, decisions, may_be_heard),
            read_from: (0, 0),
            shown: Vec::new(),
            records: Vec::new(),
        }
    }
}

impl Meetings {
    /// Every meeting on a spec of the project at `root` as the record stands now: `critiques` is the
    /// critique's own store, read first, and `project` the project's, as [`MeetingRecord::read`] takes them.
    /// Only what was recorded since the last asking is read, and the meetings are read again from what is
    /// kept only where that holds a turn, or a decision that changes what one shows
    /// ([`MeetingShown::is_changed_by`]). One that fails leaves what was shown, and the next shows what it
    /// missed.
    pub fn read(
        &mut self,
        critiques: &dyn EventStore,
        project: &dyn EventStore,
        root: &Path,
    ) -> Result<&[MeetingShown], StoreError> {
        self.critiques.read(critiques)?;
        self.decisions.read(project)?;
        let (spawns, log) = (self.critiques.events(), self.decisions.events());
        let (spawns_then, log_then) = self.read_from;
        let is_changed = |event: &Event| {
            let mut read = self.shown.iter().zip(&self.records);
            read.any(|(one, record)| one.is_changed_by(record, event))
        };
        if spawns.len() > spawns_then || log[log_then..].iter().any(is_changed) {
            let each = MeetingRecord::each(spawns, log, root).into_iter();
            let each = each.filter_map(MeetingShown::beside);
            (self.shown, self.records) = each.unzip();
        }
        self.read_from = (spawns.len(), log.len());
        Ok(&self.shown)
    }

    /// The meetings as they were last read.
    pub fn shown(&self) -> &[MeetingShown] {
        &self.shown
    }

    /// Every decision read so far that a meeting may hear, on a spec or on a piece, in log order: what
    /// [`PieceMeetings`] is read with, so none is read twice.
    pub fn heard(&self) -> &[Event] {
        self.decisions.events()
    }

    /// Where the last event read of each stream stands ([`Kept::last`]).
    pub fn last(&self) -> impl Iterator<Item = &Place> {
        self.critiques
            .last()
            .into_iter()
            .chain(self.decisions.last())
    }

    /// The meetings last read, as they stood once what was recorded at `at` was: those begun by then, and of
    /// each nothing later.
    pub fn at(&self, at: Position) -> Vec<MeetingShown> {
        let by_then = self.records.iter().map(|record| record.by(at));
        by_then
            .filter_map(|record| MeetingShown::on_a_spec(&record))
            .collect()
    }

    /// Where each message and each question stood in the meetings last read ([`standing_in`]), once what was
    /// recorded at `at` was. Only a meeting something was recorded in since is read as it stood then.
    pub fn standing_at(&self, at: Position) -> Standing {
        let read = self.shown.iter().zip(&self.records);
        let (still, since): (Vec<_>, Vec<_>) = read.partition(|(_, record)| record.ends_by(at));
        let then = since.into_iter().map(|(_, record)| record.by(at));
        let then: Vec<_> = then.filter_map(MeetingShown::beside).collect();
        standing_in(
            still
                .into_iter()
                .chain(then.iter().map(|(one, record)| (one, record))),
        )
    }
}

/// What is read of one run for its meetings (spec 239), as of the place `at`.
struct RunRecord<'a> {
    run: &'a OnRecord,
    /// Its own records, in log order, and none is later than `at`.
    own: Vec<&'a Event>,
    /// Whether they are all there is of it ([`PieceMeetings::all_kept`]), or what was read of it alone as it was
    /// opened: else not every request is among them.
    is_whole: bool,
    /// What was recorded outside every meeting on a piece, as they are.
    outside: &'a [&'a Event],
    /// Every question on record, whichever meeting it was raised in, as it is by then.
    asked: &'a [Asked],
    at: Position,
}

/// What the record of a run holds of its meeting on the piece `piece` at `attempt` (spec 239), which
/// `reads_as` the number [`MeetingShown::reads_as`] says: its records from its first turn's on, or, where its run's
/// may lack a request ([`RunRecord::is_whole`]), from the first that speaks of it on, in log order -
/// the requests and the results of its turns and of its decider, what those recorded ([`attempt_recorded_in`]),
/// the marks of its changes ([`attempt_marked`]) and the verdicts of its gates - and how and where the attempt
/// ended, `None` while it has not.
struct PieceRecord<'a> {
    of: &'a RunRecord<'a>,
    piece: String,
    attempt: u32,
    reads_as: u32,
    records: Vec<&'a Event>,
    end: Option<(MeetingEnd, Moment)>,
}

impl<'a> PieceRecord<'a> {
    /// Every meeting on a piece of the run `of` is of: one for each attempt a turn was recorded on, however
    /// often the attempt was rerun, beside, where its records may lack a request, each attempt whose review began.
    fn each(of: &'a RunRecord<'a>) -> Vec<Self> {
        let mut met: BTreeMap<(String, u32), (u32, Vec<&Event>)> = BTreeMap::new();
        // Where each piece is, as the records before the one at hand leave it.
        let mut by_then = ledger::RunState::new();
        for event in &of.own {
            let (on, is_turn) = match &*event.type_ {
                TYPE_SPAWN_REQUESTED | TYPE_SPAWN_RESULT => {
                    let id = record_id_of(&event.data).unwrap_or_default();
                    let on = attempt_sat_on(&id).map(|(piece, n)| (piece.to_string(), n));
                    (on, attempt_met_on(&id).is_some())
                }
                TYPE_GATE_VERDICT => (attempt_checked(event), false),
                TYPE_DECISION_MADE => (attempt_recorded_in(event), false),
                _ => {
                    // One that cannot be read moves no piece.
                    let _ = by_then.apply(event);
                    (attempt_marked(event), false)
                }
            };
            let Some(on) = on else {
                continue;
            };
            if (is_turn || !of.is_whole) && !met.contains_key(&on) {
                let unit = by_then.units.entry(on.0.clone()).or_default();
                met.insert(on.clone(), (unit.reads_as(), Vec::new()));
            }
            if let Some((_, records)) = met.get_mut(&on) {
                records.push(event);
            }
        }
        let mut ends = ends_on_record(of.own.iter().copied());
        let each = met.into_iter().map(|(on, (reads_as, records))| {
            let end = ends.remove(&on).map(|(end, at)| (end, at.into()));
            let (piece, attempt) = on;
            PieceRecord {
                of,
                piece,
                attempt,
                reads_as,
                records,
                end,
            }
        });
        each.collect()
    }

    /// Whether the meeting may go on: nothing has ended it, and its run stood as of the place it is read.
    fn is_open(&self) -> bool {
        self.end.is_none() && self.of.run.stood_at(self.of.at)
    }

    /// What `turn` says: the builder's answers, whatever its words, and a reviewer's is read by them.
    fn says(turn: &Turn) -> TurnKind {
        match &*turn.seat {
            ROLE_IMPLEMENTER => TurnKind::Answer,
            _ => turn.kind_by(TurnKind::ForTheDecider),
        }
    }

    /// Each change the builder made in the meeting, where its checks began: the mark recorded then, and the
    /// change with the verdicts given on it. They are those from there until the mark that every gate is green
    /// on it, or until the next change; any later one is given at the door. Its gates run until either, or until
    /// somebody is asked or the meeting is no longer open, which nothing does while they do.
    fn changes(&self) -> Vec<(&'a Event, Change)> {
        let mut changes: Vec<(&Event, Change)> = Vec::new();
        let mut is_checked = false;
        for event in &self.records {
            let last = changes.last_mut().map(|(_, change)| change);
            match &*event.type_ {
                TYPE_GATE_VERDICT => {
                    if let Some(last) = last.filter(|_| is_checked) {
                        last.checked(event);
                    }
                }
                TYPE_SPAWN_RESULT | TYPE_DECISION_MADE => {}
                of_what => {
                    if let Some(last) = last {
                        last.running = false;
                    }
                    if of_what != ledger::TYPE_UNIT_STATUS {
                        continue;
                    }
                    let mark = event.decode::<Value>().unwrap_or_default();
                    is_checked = mark["status"] == ledger::STATUS_CHECKS_START;
                    if is_checked {
                        let commit = event.meta.get(META_WORKTREE_SHA).cloned();
                        let change = Change {
                            commit: commit.unwrap_or_default(),
                            gates: Vec::new(),
                            running: self.is_open(),
                        };
                        changes.push((event, change));
                    }
                }
            }
        }
        changes
    }

    /// What the room shows of the decider, each with the record it stands at and the spawn that made it: each
    /// ruling it gave ([`SpawnResult::gives_a_ruling`]), or, until the attempt has ended, that it was asked,
    /// where it was last.
    fn decider(&self) -> Vec<(&'a Event, String, EntryOf)> {
        let results = latest_results_lenient(self.records.iter().copied());
        let rulings = results.into_values().filter_map(|event| {
            let ruling = SpawnResult::from_event(event).ok()?;
            let of = EntryOf::Ruling {
                approves: matches!(self.end, Some((MeetingEnd::Approved, _))),
                words: ruling
                    .gives_a_ruling()
                    .then(|| words_of_ruling(&ruling.output))?,
            };
            Some((event, ruling.id, of))
        });
        let mut requests = (self.records.iter()).filter(|e| e.type_ == TYPE_SPAWN_REQUESTED);
        let asked = requests.rfind(|event| {
            let id = record_id_of(&event.data);
            id.is_some_and(|id| is_an_adjudicators(&id))
        });
        let asked = asked.filter(|_| self.end.is_none()).map(|event| {
            let id = record_id_of(&event.data).unwrap_or_default();
            (*event, id, EntryOf::Asked)
        });
        rulings.chain(asked).collect()
    }

    /// The meeting as the room shows it, `None` where no turn was asked for, nor, where the records may lack a
    /// request, any has ended: each turn said, session lost and
    /// seat not heard yet as a spec's meeting has them ([`Turns::entries`]), each change with its checks
    /// ([`Self::changes`]), the decider asked or what it ruled ([`Self::decider`]), what either recorded
    /// ([`EntryOf::recorded`]), leading to the turn it was made in where that is shown, and where its attempt
    /// ended; and, of `outside`, what was recorded outside the room, the answers to the questions raised here and
    /// the messages to the piece, whose labels are `names` ([`messages_among`]). Every seat asked is waited for
    /// until the end, and what is recorded before the first turn was asked for or after the end is not of it but
    /// for a turn's words. It was last spoken in at the newest turn, loss, decision, ruling or end, and with none
    /// of those where it began. Of records that may lack a request it has no entries, since not all of it is there.
    fn shown(self, outside: &[&Event], names: &BTreeSet<Label>) -> Option<MeetingShown> {
        let is_whole = self.of.is_whole;
        let records = self.records.iter().copied();
        let turns = turns_on(records, &self.piece, self.attempt, is_whole);
        let any_ended = !(turns.said.is_empty() && turns.lost.is_empty());
        let first = match turns.started.first() {
            Some(start) if is_whole => start.at,
            None if is_whole || !any_ended => return None,
            _ => self.records[0].position,
        };
        let when = self.records.iter().map(|e| (e.position, e.recorded_at));
        let when: BTreeMap<Position, SystemTime> = when.collect();
        let entry = |at: Position, by: Option<String>, of: EntryOf| Entry {
            at,
            when: when[&at],
            by,
            made_in: None,
            of,
        };
        let recorded = |event: &Event, made_in: Option<Position>, of: EntryOf| Entry {
            at: event.position,
            when: event.recorded_at,
            by: recorder_of(event),
            made_in,
            of,
        };
        let ended_at: Vec<Position> = self.end.iter().map(|(_, end)| end.at).collect();
        let is_heard = |at| ended_at.iter().all(|end| at <= *end);
        let waited_for: Vec<String> = match self.end {
            None => (turns.unanswered.iter().map(|(_, seat)| seat.clone())).collect(),
            Some(_) => Vec::new(),
        };
        let changes = self.changes();
        let cause = changes.last().and_then(|(_, change)| change.cause());
        let mut shown = turns.entries(Self::says, &waited_for, &ended_at, is_heard, entry);
        let decider = self.decider();
        let in_mid_meeting = |event: &&&Event| first <= event.position && is_heard(event.position);
        let decisions = (self.records.iter()).filter(|event| event.type_ == TYPE_DECISION_MADE);
        let decisions: Vec<&Event> = decisions.filter(in_mid_meeting).copied().collect();
        let made_in = |event: &Event| {
            let spawn = stamp(event)?;
            if is_an_adjudicators(spawn) {
                return decider.iter().map(|(at, ..)| at.position).max();
            }
            let turn = turns.under_way(spawn_role(spawn), event.position)?;
            shown.iter().any(|entry| entry.at == turn).then_some(turn)
        };
        let heard = decisions.iter().filter_map(|event| {
            let of = EntryOf::recorded(event, self.of.asked)?;
            Some(recorded(event, made_in(event), of))
        });
        let heard: Vec<Entry> = heard.collect();
        shown.extend(heard);
        let outside: Vec<&Event> = (outside.iter()).filter(in_mid_meeting).copied().collect();
        // A question of another meeting is none of this one's, nor is an answer to it.
        let is_answer = |event: &&&Event| matches!(questions::question_on(event), Some((_, None)));
        let of_questions = decisions.iter().chain(outside.iter().filter(is_answer));
        let mut of_questions: Vec<Event> = of_questions.map(|event| (*event).clone()).collect();
        of_questions.sort_by_key(|event| event.position);
        let asked = questions::asked(&of_questions);
        let mut answers = answers_to(&asked);
        shown.extend(outside.iter().filter_map(|event| {
            let (id, answers) = answers.remove(&event.position)?;
            let of = EntryOf::Answer {
                id: id.to_string(),
                answers,
                open: Vec::new(),
            };
            Some(recorded(event, None, of))
        }));
        let messages = messages_among(outside.iter().copied(), names).into_iter();
        shown.extend(messages.map(|(event, of)| recorded(event, None, of)));
        shown.extend(changes.into_iter().map(|(at, change)| {
            let by = Some(ROLE_IMPLEMENTER.to_string());
            entry(at.position, by, EntryOf::Change(change))
        }));
        shown.extend(decider.into_iter().map(|(at, id, of)| {
            let by = Some(spawn_role(&id).to_string());
            entry(at.position, by, of)
        }));
        shown.extend(self.end.iter().map(|(_, end)| Entry {
            at: end.at,
            when: end.when,
            by: None,
            made_in: None,
            of: EntryOf::Ended { owed: None },
        }));
        let stands = match &self.end {
            None if self.is_open() => MeetingStands::Open,
            None => MeetingStands::Left,
            Some((MeetingEnd::Failed(None), _)) => MeetingStands::Failed { cause },
            Some((end, _)) => end.clone().into(),
        };
        if stands == MeetingStands::Left {
            let asked = shown.iter_mut().filter(|entry| entry.of == EntryOf::Asked);
            asked.for_each(|entry| entry.of = EntryOf::NeverAnswered);
        }
        let entries = in_log_order(shown);
        let began = Moment {
            at: first,
            when: when[&first],
        };
        let is_word = |entry: &&Entry| {
            use EntryOf::{Ended, Lost, Turn};
            matches!(entry.of, Turn { .. } | Lost { .. } | Ended { .. }) || entry.of.decides()
        };
        let last = entries.iter().rfind(is_word).map(|entry| Moment {
            at: entry.at,
            when: entry.when,
        });
        Some(MeetingShown {
            on: MetOn::Piece {
                run: self.of.run.started.run.clone(),
                piece: self.piece,
                attempt: self.attempt,
            },
            reads_as: Some(self.reads_as),
            stands,
            entries: if is_whole { entries } else { Vec::new() },
            began,
            last: last.unwrap_or(began),
        })
    }
}

/// A run as the room lists it (spec 239), by what its start names, with its meetings in the order they began:
/// never none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunShown {
    pub run: String,
    /// The spec it is on, empty where its start names none.
    pub spec: String,
    pub started: SystemTime,
    /// The folder of the clone it is of, `None` where its start names none.
    pub clone: Option<String>,
    pub meetings: Vec<MeetingShown>,
}

impl RunRecord<'_> {
    /// The run as the room lists it, `None` where it holds no meeting. What was recorded outside its meetings counts
    /// for one that never ended until its run could hold no more: until the start that ended it or, of a clone
    /// that is gone, its own last record.
    fn shown(&self) -> Option<RunShown> {
        let OnRecord { started, start, .. } = self.run;
        let named = self.own.iter().filter(|e| PIECE_TYPES.contains(&&*e.type_));
        let named: Vec<Event> = named.map(|event| (*event).clone()).collect();
        let last = self.own.last().map(|event| event.position);
        let until = self.run.followed.or(last.filter(|_| self.run.is_gone));
        let up_to = |at| self.outside.partition_point(|event| event.position <= at);
        let outside = &self.outside[up_to(start.position)..until.map_or(self.outside.len(), up_to)];
        let pieces = PieceRecord::each(self).into_iter();
        let shown = pieces.filter_map(|piece| {
            let names = heard_by(&named, &spawn_id(&piece.piece, ROLE_IMPLEMENTER, 0));
            piece.shown(outside, &names)
        });
        let mut meetings: Vec<MeetingShown> = shown.collect();
        meetings.sort_by_key(|meeting| meeting.began.at);
        (!meetings.is_empty()).then(|| RunShown {
            run: started.run.clone(),
            spec: started.spec.clone(),
            started: start.valid_from,
            clone: clone_of(start).map(|(path, _)| path.to_string()),
            meetings,
        })
    }
}

/// The meeting of either kind last spoken in, of `specs` and of `runs`, by what it is on: the one the room opens
/// where none is named.
pub fn last_spoken_in(specs: &[MeetingShown], runs: &[RunShown]) -> Option<MetOn> {
    let of_runs = runs.iter().flat_map(|run| &run.meetings);
    let last = specs.iter().chain(of_runs).max_by_key(|one| one.last.at)?;
    Some(last.on.clone())
}

/// The meeting a room is open at (spec 239): the one on `on` whole, `None` where there is none or it could not be
/// read, and why what is shown of it, if anything, may not be all of it: what keeps the archive of its run from
/// being read, or that the record lost a request of it ([`NO_LONGER_HELD`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub on: MetOn,
    pub meeting: Option<MeetingShown>,
    pub unread: Option<String>,
}

/// Why a meeting a seat was heard in cannot be shown, or not all of it, where neither the log nor an archive holds the
/// request of that.
pub const NO_LONGER_HELD: &str =
    "neither the log nor an archive beside it holds who was asked in it";

/// The piece and the attempt of it whose decider the spawn `id` is, `None` where it is no decider's.
fn attempt_decided_on(id: &str) -> Option<(&str, u32)> {
    let unit = unit_of(id).filter(|_| is_an_adjudicators(id))?;
    Some((unit, attempt_of(id)))
}

/// The piece and the attempt of it in whose meeting the spawn `id` sits, as a turn of a seat or as its decider;
/// `None` for any other.
fn attempt_sat_on(id: &str) -> Option<(&str, u32)> {
    attempt_met_on(id).or_else(|| attempt_decided_on(id))
}

/// The piece and the attempt of it in whose meeting `event` was recorded, by a session of a seat there or of its
/// decider: the one its spawn names, whichever turn that session had come to. `None` for any other record.
fn attempt_recorded_in(event: &Event) -> Option<(String, u32)> {
    let (piece, attempt) = attempt_sat_on(stamp(event)?)?;
    Some((piece.to_string(), attempt))
}

/// The piece whose own gate gave the verdict `event`, on its own tree, and the attempt it was given in: `None`
/// for one on the merged tree, one an agent asked for, a skip and a settle record, whose keys say so.
fn attempt_checked(event: &Event) -> Option<(String, u32)> {
    let key = event.meta.get(META_REPLAY_KEY)?;
    let unit = ledger::unit_of_gate_key(key)?;
    Some((unit.to_string(), ledger::gate_key_attempt(key)?))
}

/// The piece and the attempt whose gates the mark `event` says start on a change, or are all green; `None` for
/// any other record, the mark of the attempt's own checks among them, which names no attempt.
fn attempt_marked(event: &Event) -> Option<(String, u32)> {
    let is_status = event.type_ == ledger::TYPE_UNIT_STATUS;
    let said = is_status.then(|| event.decode::<Value>()).flatten()?;
    let marks = [
        ledger::STATUS_CHECKS_START,
        ledger::STATUS_REVIEW_ROUND_START,
    ];
    marks.contains(&said["status"].as_str()?).then_some(())?;
    let attempt = said["attempt"].as_u64()?.try_into().ok()?;
    Some((said["id"].as_str()?.to_string(), attempt))
}

/// Whether `event`, of a run's record, may be of a meeting on a piece of it: the request or the result of a
/// turn or of a decider, a ruling or not, since the last of its spawn's stands, the verdict of a piece's own
/// gate ([`attempt_checked`]), or any record of where a piece is or what it names.
fn may_be_of_a_piece(event: &Event) -> bool {
    match &*event.type_ {
        TYPE_SPAWN_REQUESTED | TYPE_SPAWN_RESULT => {
            record_id_of(&event.data).is_some_and(|id| attempt_sat_on(&id).is_some())
        }
        TYPE_GATE_VERDICT => attempt_checked(event).is_some(),
        _ => true,
    }
}

/// The types of the records the list is told by of any run, beside the decisions heard: no reset moves one.
const LISTED_TYPES: &[&str] = &[
    TYPE_RUN_STARTED,
    TYPE_SPAWN_RESULT,
    ledger::TYPE_UNIT_STATUS,
    ledger::TYPE_UNIT_FAILED,
];

/// The types of the other records a meeting on a piece is told by, which are read of the runs that stand, and of
/// any of which not all is kept as it is opened: those a reset moves of a run that has ended, and the last that [`heard_by`] reads.
const WHOLE_TYPES: &[&str] = &{
    let [_start, planned, started, named] = PIECE_TYPES;
    [
        TYPE_SPAWN_REQUESTED,
        TYPE_GATE_VERDICT,
        planned,
        started,
        named,
    ]
};

/// How long a run read whole is held since a meeting of it was last told whole. A window that shows one asks every
/// few seconds, and one in the background every minute or so.
const HELD_FOR: Duration = Duration::from_secs(600);

/// How long after it was read one is held of which a meeting asked for is not there, or not all of it, whoever asks:
/// somebody may mend the archive, or put it back.
const TRIED_AGAIN_AFTER: Duration = Duration::from_secs(60);

/// A run of which not all is kept ([`PieceMeetings::all_kept`]), read whole as a meeting of it was opened: its
/// records of [`WHOLE_TYPES`], and why some may be missing. What was recorded since is in [`PieceMeetings::whole`].
struct HeldRun {
    records: Vec<Event>,
    unread: Option<String>,
    /// When it was read, by the clock [`PieceMeetings::open`] is told the time of.
    read: Duration,
    /// The last moment it is held at.
    until: Duration,
}

/// THE RUNS' MEETINGS A ROOM ASKED FOR AGAIN AND AGAIN SHOWS (spec 239), beside the specs' ([`Meetings`]): of
/// every run on record the meetings on its pieces, with what was read of the runs kept between one asking and the
/// next. A run that no longer stands is listed by what no reset moves of it ([`LISTED_TYPES`]) alone, so it reads
/// the same whatever one moved and whoever reads it since, and is read whole only as a meeting of it is opened. So
/// is one that stands again whose agents' starts a reset moved while its clone was gone, which is listed by what is
/// kept of it.
pub struct PieceMeetings {
    /// Whether a reset moves records out of the record these are read of.
    is_moved_from: bool,
    /// The log's head as the last reading that succeeded found it.
    head: Option<Position>,
    /// Of each run, what it is listed by ([`LISTED_TYPES`]), the results as [`may_be_of_a_piece`] has them.
    listed: Kept,
    /// What else may be of a meeting ([`WHOLE_TYPES`]), from the revision `from` on: of the runs that stand, and
    /// of others what was recorded beside them, which none is listed by.
    whole: Kept,
    /// The first start of the first run that has stood, `None` while none has.
    from: Option<Revision>,
    /// Every run on record at the last reading, which `shown` was read from.
    runs: Vec<OnRecord>,
    /// The ids of those of which all there is is kept ([`Self::all_kept`]).
    whole_runs: BTreeSet<String>,
    /// How many of `listed`, of `whole` and of the decisions heard `shown` was read from.
    read: [usize; 3],
    shown: Vec<RunShown>,
    /// The runs read whole, by their ids, each while `whole` is read on past where it was read.
    opened: BTreeMap<String, HeldRun>,
}

impl Default for PieceMeetings {
    /// None read yet, of a record a reset moves records out of.
    fn default() -> Self {
        Self::of_a_record(true)
    }
}

impl PieceMeetings {
    /// None read yet, of a record out of which a reset moves records, or moves none.
    pub fn of_a_record(is_moved_from: bool) -> Self {
        let listed = Kept::new(crate::run::STREAM, LISTED_TYPES, may_be_of_a_piece);
        PieceMeetings {
            is_moved_from,
            head: None,
            listed,
            whole: Self::whole_from(0),
            from: None,
            runs: Vec::new(),
            whole_runs: BTreeSet::new(),
            read: [0; 3],
            shown: Vec::new(),
            opened: BTreeMap::new(),
        }
    }

    /// The records of [`WHOLE_TYPES`], none read yet, from the revision `from` on.
    fn whole_from(from: Revision) -> Kept {
        Kept::new(crate::run::STREAM, WHOLE_TYPES, may_be_of_a_piece).beginning_at(from)
    }

    /// Each run on record now, in the order they started, a clone `gone` asked by its path and host, with the
    /// meetings held in it: none that held no meeting. `project` is the project's
    /// store, and `heard` the decisions a meeting may hear, read before it ([`Meetings::heard`]). Nothing but the
    /// log's head is asked where that has not moved, unless a clone that is there again has an earlier run; else
    /// what was recorded since the last asking is read, and never an agent's start from before the first run
    /// that stands. One that fails leaves what was shown, and the next shows what it missed.
    pub fn read(
        &mut self,
        project: &dyn EventStore,
        heard: &[Event],
        gone: impl Fn(&str, &str) -> bool,
    ) -> Result<&[RunShown], StoreError> {
        let head = project.log_head()?;
        if head != self.head {
            self.listed.read_on(project)?;
        }
        let runs = runs_on_record(self.listed.events(), gone);
        let first = runs.iter().find(|run| run.stood_at(Position::MAX));
        let first = first.map(|run| run.start.revision);
        let is_earlier = |first: &Revision| self.from.is_none_or(|from| *first < from);
        if let Some(first) = first.filter(is_earlier) {
            self.whole = Self::whole_from(first);
            self.from = Some(first);
            // Nothing of it is read yet, whatever the head last found.
            self.head = None;
            // And what it held of the runs read whole may have left the log.
            self.opened.clear();
        }
        if head != self.head && self.from.is_some() {
            self.whole.read_on(project)?;
        }
        self.head = head;

        let (listed, whole) = (self.listed.events().len(), self.whole.events().len());
        let read = [listed, whole, heard.len()];
        if runs != self.runs || read != self.read {
            // What a run asked and a reset moved between two readings is not in `whole` either: where an answer to
            // that was recorded since, the run is read again.
            let since = &self.listed.events()[self.read[0]..];
            self.opened.retain(|id, held| {
                let known = since.iter().chain(self.whole.events());
                let known = known.filter(|event| said_run(event) == Some(Some(id)));
                unrequested(known.chain(&held.records)).is_empty()
            });
            self.whole_runs = self.all_kept(project, &runs)?;
            (self.runs, self.read) = (runs, read);
            self.shown = self.at(heard, Position::MAX);
        }
        Ok(&self.shown)
    }

    /// The runs as they were last read.
    pub fn shown(&self) -> &[RunShown] {
        &self.shown
    }

    /// Where the last event read that no reset moves stands ([`Kept::last`]).
    pub fn last(&self) -> Option<&Place> {
        self.listed.last()
    }

    /// Where the last event read of [`WHOLE_TYPES`] stands, or stood until a reset moved it.
    pub fn last_moved(&self) -> Option<&Place> {
        self.whole.last()
    }

    /// The runs last read, each that held a meeting by then, as they stood once what was recorded at `at` was,
    /// `heard` the decisions a meeting may hear ([`Meetings::heard`]): read from no later record, which may have
    /// replaced how a meeting had ended. A run stood then that no start had followed yet, but of a clone that is
    /// gone none did, which is said of today.
    pub fn at(&self, heard: &[Event], at: Position) -> Vec<RunShown> {
        let (mut own, outside) = self.by_run(heard, at);
        let asked = asked_by(heard, at);
        let shown = self.runs.iter().filter_map(|run| {
            let own = own.remove(&*run.started.run)?;
            let record = RunRecord {
                run,
                own,
                is_whole: self.whole_runs.contains(&run.started.run),
                outside: &outside,
                asked: &asked,
                at,
            };
            record.shown()
        });
        shown.collect()
    }

    /// The ids of those of `runs` that stand and of which a reset moved nothing out of the log of `project`
    /// ([`may_have_moved`]).
    fn all_kept(
        &self,
        project: &dyn EventStore,
        runs: &[OnRecord],
    ) -> Result<BTreeSet<String>, StoreError> {
        let mut all_kept = BTreeSet::new();
        for run in runs.iter().filter(|run| run.stood_at(Position::MAX)) {
            let may_lack =
                self.is_moved_from && may_have_moved(project, crate::run::STREAM, &run.start)?;
            if !may_lack {
                all_kept.insert(run.started.run.clone());
            }
        }
        Ok(all_kept)
    }

    /// What is kept of each run by its id, with what was `heard` in its meetings, and what was heard outside any,
    /// each in log order and none later than `at`. Of a run that no longer stands no record of [`WHOLE_TYPES`].
    fn by_run<'a>(
        &'a self,
        heard: &'a [Event],
        at: Position,
    ) -> (BTreeMap<&'a str, Vec<&'a Event>>, Vec<&'a Event>) {
        let heard = heard.iter().filter(|event| event.position <= at);
        let (inside, outside): (Vec<&Event>, Vec<&Event>) =
            heard.partition(|event| attempt_recorded_in(event).is_some());
        let stand = self.runs.iter().filter(|run| run.stood_at(Position::MAX));
        let stand: BTreeSet<&str> = stand.map(|run| &*run.started.run).collect();
        let id = |event: &'a Event| said_run(event).flatten();
        let whole = self.whole.events().iter();
        let whole = whole.filter(|event| id(event).is_some_and(|run| stand.contains(run)));
        let kept = self.listed.events().iter().chain(whole);
        let mut all: Vec<&Event> = kept.filter(|event| event.position <= at).collect();
        all.extend(inside);
        all.sort_by_key(|event| event.position);
        let mut own: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
        for event in all {
            if let Some(run) = id(event) {
                own.entry(run).or_default().push(event);
            }
        }
        (own, outside)
    }

    /// OPEN THE MEETING ON `on`, a piece's, as it stood at the place `at`, where one is given, of the runs last read,
    /// `heard` as [`Self::at`] takes it. Of a run of which not all is kept ([`Self::all_kept`]) `read` is handed the id and answers all its records,
    /// with why some may be missing. It is asked as a meeting of the run is opened, and at no later asking while that
    /// is held: [`HELD_FOR`] from the last, by `now`, the time since a moment of the caller's that stays, whichever other run is opened meanwhile, but only
    /// [`TRIED_AGAIN_AFTER`] from the read where the meeting asked for is not told whole.
    pub fn open<E>(
        &mut self,
        on: &MetOn,
        heard: &[Event],
        at: Option<Position>,
        now: Duration,
        read: impl FnOnce(&str) -> Result<(Vec<Event>, Option<String>), E>,
    ) -> Result<Opened, E> {
        self.opened.retain(|_, held| now <= held.until);
        let mut opened = Opened {
            on: on.clone(),
            meeting: None,
            unread: None,
        };
        let MetOn::Piece {
            run: id,
            piece,
            attempt,
        } = on
        else {
            return Ok(opened);
        };
        let Some(run) = self.runs.iter().find(|run| run.started.run == *id) else {
            return Ok(opened);
        };
        let here = |runs: &[RunShown]| {
            let mut met = runs.iter().flat_map(|run| &run.meetings);
            met.find(|one| one.on == *on).cloned()
        };
        if self.whole_runs.contains(id) {
            opened.meeting = match at {
                None => here(&self.shown),
                Some(at) => here(&self.at(heard, at)),
            };
            return Ok(opened);
        }
        if !self.opened.contains_key(id) {
            let (mut records, unread) = read(id)?;
            records.retain(|e| WHOLE_TYPES.contains(&&*e.type_) && may_be_of_a_piece(e));
            let held = HeldRun {
                records,
                unread,
                read: now,
                until: now + HELD_FOR,
            };
            self.opened.insert(id.clone(), held);
        }
        let held = &self.opened[id];

        let (mut own, mut outside) = self.by_run(heard, Position::MAX);
        let kept = own.remove(&**id).unwrap_or_default();
        let since = self.whole.events().iter();
        let since = since.filter(|event| said_run(event) == Some(Some(id)));
        // By where each stands, since one may be kept and have been read.
        let all = kept.into_iter().chain(&held.records).chain(since);
        let mut all: BTreeMap<Position, &Event> =
            all.map(|event| (event.position, event)).collect();
        let is_turn = |id: &str| attempt_met_on(id) == Some((&**piece, *attempt));
        let mut requests = all
            .values()
            .filter(|event| event.type_ == TYPE_SPAWN_REQUESTED);
        let is_there = requests.any(|e| record_id_of(&e.data).is_some_and(|id| is_turn(&id)));
        let lacking = unrequested(all.values().copied());
        let is_lost = lacking.iter().any(|(_, id)| is_turn(id));
        let lost = || is_lost.then(|| NO_LONGER_HELD.to_string());
        opened.unread = held.unread.clone().or_else(lost);

        let at = at.unwrap_or(Position::MAX);
        all.retain(|stands, _| *stands <= at);
        outside.retain(|event| event.position <= at);
        let asked = asked_by(heard, at);
        let record = RunRecord {
            run,
            own: all.into_values().collect(),
            is_whole: true,
            outside: &outside,
            asked: &asked,
            at,
        };
        opened.meeting = here(record.shown().as_slice());
        if let Some(held) = self.opened.get_mut(id) {
            held.until = match is_there && opened.unread.is_none() {
                true => now + HELD_FOR,
                false => held.until.min(held.read + TRIED_AGAIN_AFTER),
            };
        }
        Ok(opened)
    }
}

/// Every question `heard` holds, in log order, by what was recorded of each by the place `at`.
fn asked_by(heard: &[Event], at: Position) -> Vec<Asked> {
    questions::asked(&heard[..heard.partition_point(|event| event.position <= at)])
}

/// The results among `events` whose request is not there, each by the run it is of and the id of its spawn.
fn unrequested<'a>(events: impl Iterator<Item = &'a Event> + Clone) -> BTreeSet<(&'a str, String)> {
    let ids = |type_: &'static str| {
        let of_it = events.clone().filter(move |event| event.type_ == type_);
        of_it.filter_map(|event| Some((said_run(event).flatten()?, record_id_of(&event.data)?)))
    };
    let asked: BTreeSet<_> = ids(TYPE_SPAWN_REQUESTED).collect();
    ids(TYPE_SPAWN_RESULT)
        .filter(|one| !asked.contains(one))
        .collect()
}

/// One upheld review finding a workflow's check-in stage fixes, once its gates have run on the merged
/// tree (spec 310): the finding's id, the locations it is about (a path, or a path and line) and its
/// text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunNote {
    pub id: String,
    pub about: Vec<String>,
    pub summary: String,
}

/// The run's notes for its check-in stage: every finding id an adjudicator's verdict upheld on
/// a unit that integrated, once each in id order, with the locations and text the latest
/// `ReviewFinding` of that id recorded. A verdict is read where every driver records it: a
/// landing round's `reviewed` status evidence - an approve's, or a later round's reject that
/// converged - and a failed round's `UnitFailed` `review_reason`. An upheld id no recorded
/// finding carries has no text to fix and is left out. `events` is the current run.
pub fn run_notes(events: &[Event]) -> Result<Vec<RunNote>, serde_json::Error> {
    let state = ledger::project(events)?;
    let integrated = |unit: &str| {
        state
            .units
            .get(unit)
            .is_some_and(|u| u.status == ledger::Status::Integrated)
    };
    let mut findings: BTreeMap<String, RunNote> = BTreeMap::new();
    let mut upheld: BTreeSet<String> = BTreeSet::new();
    for event in events {
        let Some(body) = event.decode::<Value>() else {
            continue;
        };
        let id = body["id"].as_str().unwrap_or_default();
        let verdict = match event.type_.as_str() {
            TYPE_REVIEW_FINDING => {
                let note = RunNote {
                    id: id.to_string(),
                    about: string_entries(&body["about"]).map(str::to_string).collect(),
                    summary: body["summary"].as_str().unwrap_or_default().to_string(),
                };
                findings.insert(note.id.clone(), note);
                continue;
            }
            ledger::TYPE_UNIT_STATUS if body["status"] == "reviewed" => &body["evidence"]["review"],
            ledger::TYPE_UNIT_FAILED => &body["review_reason"],
            _ => continue,
        };
        if let Some(verdict) = verdict.as_str().and_then(Adjudication::parse) {
            if integrated(id) {
                upheld.extend(verdict.upheld);
            }
        }
    }
    Ok(upheld
        .into_iter()
        .filter_map(|id| findings.remove(&id))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{no_result_error, AgentFailure};
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::critique_fixtures::{ASKS_THE_AUTHOR, NOTHING, REMARK};
    use crate::event_fixtures::{
        at, ev_at, ev_value, of_run, CountedRead, HandBuiltLog, ReadCountingStore,
    };
    use crate::messages::{tests::said_by, Act, Agent, Passed};
    use crate::run::live::LiveRun;
    use crate::spawn::spawn_retry_id;
    use crate::test_support::{
        a_harm, answering, asking_about, claiming, handing_over, not_knowing, positioned,
    };
    use serde_json::json;
    use std::path::{Path, PathBuf};

    const HASH: &str = "0123456789abcdef";

    #[test]
    fn the_critique_hash_is_fnv1a_64_of_the_raw_bytes_as_sixteen_lowercase_hex_digits() {
        assert_eq!(critique_hash(""), "cbf29ce484222325");
        assert_eq!(critique_hash("a"), "af63dc4c8601ec8c");
        assert_ne!(
            critique_hash("a\n"),
            critique_hash("a"),
            "a whitespace-only edit is new text"
        );
    }

    #[test]
    fn a_critique_run_directory_is_critique_and_sixteen_lowercase_hex_digits() {
        assert!(is_critique_run("critique-0123456789abcdef"));
        for other in [
            "critique-0123456789abcde",
            "critique-0123456789abcdef0",
            "critique-0123456789ABCDEF",
            "critique-0123456789abcdeg",
            "run-0123456789abcdef",
            "0123456789abcdef",
            "critique-",
        ] {
            assert!(!is_critique_run(other), "{other:?} is not a critique run");
        }
    }

    /// The spec whose meeting the turns of the tests below are of, and another text's hash.
    const SPEC: &str = "specs/x.md";
    const OTHER_TEXT: &str = "fedcba9876543210";

    /// The persona ids of `seats`.
    fn named(seats: &[&str]) -> Vec<String> {
        seats.iter().map(|seat| seat.to_string()).collect()
    }

    /// The id of the critic's spawn of a critique held before there were turns.
    fn critique_pass_id() -> String {
        spawn_id(&critique_unit(HASH), "adversary", 0)
    }

    /// The turn `seat` took on the text of `hash`, its places the one it was started at and the one
    /// its `words` were recorded at.
    fn a_turn(
        hash: &str,
        seat: &str,
        (started, recorded): (Position, Position),
        words: &str,
    ) -> Turn {
        Turn {
            seat: seat.to_string(),
            hash: hash.to_string(),
            started,
            recorded,
            words: words.to_string(),
        }
    }

    /// The request that starts the turn `id`, of the meeting of the spec at `spec` held with
    /// `seats`.
    fn starting(id: &str, spec: &str, seats: &[&str]) -> Event {
        let request = SpawnRequest {
            id: id.to_string(),
            title: spec.to_string(),
            reviews: named(seats),
            ..SpawnRequest::default()
        };
        request.to_event().unwrap()
    }

    /// The result that records `words` as the turn `id`'s.
    fn saying(id: &str, words: &str) -> Event {
        SpawnResult::ok(id, words).to_event().unwrap()
    }

    /// [`starting`] and [`saying`] of `seat`'s `n`-th turn on the text of `hash`, in a meeting held
    /// with `seats`.
    fn turn_on(hash: &str, seats: &[&str], (seat, n): (&str, u32), words: &str) -> Vec<Event> {
        let id = turn_spawn_id(hash, seat, n);
        vec![starting(&id, SPEC, seats), saying(&id, words)]
    }

    /// The `DecisionMade` `data`, recorded at a terminal.
    fn ruled(data: Value) -> Event {
        ev_value(TYPE_DECISION_MADE, data)
    }

    /// A decision under `id` that governs `spec` and resolves `resolves`.
    fn ruling(id: &str, spec: &str, resolves: &[&str]) -> Event {
        ruled(json!({"id": id, "summary": "s", "governs": [spec], "resolves": resolves}))
    }

    /// `event` as a run's spawn records it.
    fn by_a_spawn(event: Event) -> Event {
        event.with_meta(crate::spawn::META_SPAWN, "u1/implementer#0")
    }

    /// A turn's id names its seat under a role of its own, so the pass an earlier critique recorded
    /// for a critic called `adversary` is no turn of that seat.
    #[test]
    fn a_turns_id_is_its_seats_on_the_critique_run_of_the_text() {
        assert_eq!(
            turn_spawn_id(HASH, "adversary", 2),
            "critique-0123456789abcdef/seat:adversary#2"
        );
    }

    /// WHAT A TURN SAYS (spec 232), by its words with the blank space around them aside: exactly that
    /// there is nothing to add, words that begin by addressing the author, or anything else, a
    /// remark.
    #[test]
    fn a_turn_says_nothing_or_addresses_the_author_or_is_a_remark_by_its_words_alone() {
        use TurnKind::{ForTheAuthor, Nothing, Remark};
        for (words, kind) in [
            (NOTHING, Nothing),
            ("\n  Nothing to add. \n", Nothing),
            ("Nothing to add", Remark),
            ("nothing to add.", Remark),
            ("Nothing to add. But what is a turn?", Remark),
            ("Builder: Nothing to add.", Remark),
            (ASKS_THE_AUTHOR, ForTheAuthor),
            ("\n For the author:\nwhat is a turn?", ForTheAuthor),
            ("For the author:", ForTheAuthor),
            ("For the author", Remark),
            ("for the author: what is a turn?", Remark),
            ("builder, see this. For the author: what is a turn?", Remark),
            ("", Remark),
        ] {
            let turn = a_turn(HASH, "critic", (1, 2), words);
            assert_eq!(turn.kind(), kind, "{words:?}");
            assert_eq!(turn.is_remark(), kind == Remark, "{words:?}");
        }
    }

    /// WHAT A TURN SAYS IN A PIECE'S MEETING (spec 234): as in a spec's, but that the words that hold a
    /// point open are the decider's, and words for a spec's author a remark.
    #[test]
    fn a_turn_in_a_pieces_meeting_holds_its_words_for_the_decider_and_no_author() {
        use TurnKind::{ForTheDecider, Nothing, Remark};
        for (words, kind) in [
            (NOTHING, Nothing),
            (REMARK, Remark),
            ("For the decider: it drops the last row", ForTheDecider),
            ("\n For the decider:\nit drops the last row", ForTheDecider),
            ("For the decider", Remark),
            ("for the decider: it drops the last row", Remark),
            (ASKS_THE_AUTHOR, Remark),
        ] {
            let turn = a_turn("", "lens-sdet", (1, 2), words);
            assert_eq!(turn.kind_by(ForTheDecider), kind, "{words:?}");
        }
    }

    /// THE TURNS OF A SPEC'S MEETING, on whichever text, in the order their words were recorded:
    /// each result with words and no error of a turn requested for the spec's path, started where
    /// its id was first requested. Nothing else on the critique stream is one. Beside them stands
    /// each request of a turn for that path, whatever became of it, with the seats it names.
    #[test]
    fn the_turns_of_a_meeting_are_the_words_its_seats_recorded_for_the_specs_path() {
        let id = |seat: &str, n| turn_spawn_id(HASH, seat, n);
        let seats = ["critic", "builder"];
        let failed = SpawnResult {
            output: "half a turn".to_string(),
            ..SpawnResult::failed(id("critic", 1), "the session ended")
        };
        let log = positioned(vec![
            // The pass of a critique recorded before turns were, for the same path and text.
            starting(&critique_pass_id(), SPEC, &[]),
            saying(&critique_pass_id(), "{\"verdict\":\"approve\"}"),
            starting(&id("critic", 0), SPEC, &seats),
            starting(&id("builder", 0), "./specs/x.md", &seats),
            // Another meeting's, on the same text at another path.
            starting(&id("tester", 0), "specs/y.md", &seats),
            saying(&id("tester", 0), REMARK),
            saying(&id("builder", 0), REMARK),
            saying(&id("critic", 0), " Nothing to add.\n"),
            // Ended with an error, with no words, and with nothing recorded.
            starting(&id("critic", 1), SPEC, &seats),
            failed.to_event().unwrap(),
            starting(&id("critic", 2), SPEC, &seats),
            saying(&id("critic", 2), " \n"),
            starting(&id("critic", 3), SPEC, &seats),
            // Never requested, and a request and a result that cannot be read.
            saying(&id("critic", 9), REMARK),
            ev_value(TYPE_SPAWN_REQUESTED, json!({"id": 7})),
            ev_value(TYPE_SPAWN_RESULT, json!({"output": REMARK})),
            // An earlier text of the path, its one id requested by two calls at once.
            starting(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC, &["critic"]),
            starting(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC, &seats),
            saying(&turn_spawn_id(OTHER_TEXT, "critic", 0), REMARK),
            saying(&turn_spawn_id(OTHER_TEXT, "critic", 0), NOTHING),
        ]);
        let start = |hash: &str, seats: &[&str], at| Start {
            hash: hash.to_string(),
            seats: named(seats),
            at,
        };
        let lost = |recorded, why: &str| Lost {
            seat: "critic".to_string(),
            recorded,
            why: why.to_string(),
        };
        let taken = |(at, seat, reads_at): (Position, &str, Position)| Taken {
            seat: seat.to_string(),
            at,
            reads_at,
            // The one with no result reads at its request.
            has_ended: at != 13,
        };
        let expected = Turns {
            said: vec![
                a_turn(HASH, "builder", (4, 7), REMARK),
                a_turn(HASH, "critic", (3, 8), " Nothing to add.\n"),
                a_turn(OTHER_TEXT, "critic", (17, 19), REMARK),
                a_turn(OTHER_TEXT, "critic", (17, 20), NOTHING),
            ],
            started: vec![
                start(HASH, &seats, 3),
                start(HASH, &seats, 4),
                start(HASH, &seats, 9),
                start(HASH, &seats, 11),
                start(HASH, &seats, 13),
                start(OTHER_TEXT, &["critic"], 17),
                start(OTHER_TEXT, &seats, 18),
            ],
            lost: vec![
                lost(10, "the session ended"),
                lost(12, "its session ended with no words"),
            ],
            // Each seat's last request has a result; the critic's with none is an earlier one.
            unanswered: Vec::new(),
            taken: [
                (3, "critic", 8),
                (4, "builder", 7),
                (9, "critic", 10),
                (11, "critic", 12),
                (13, "critic", 13),
                (17, "critic", 19),
                (18, "critic", 19),
            ]
            .map(taken)
            .into(),
        };
        let root = Path::new("/work/repo");
        for spec in [SPEC, "/work/repo/specs/x.md"] {
            assert_eq!(turns(&log, spec, root), expected, "read for {spec}");
        }
    }

    /// WHERE A MEETING STANDS ON A TEXT (spec 229), read from the whole record with the seats the
    /// workflow names now.
    #[test]
    fn where_a_meeting_stands_is_read_from_the_whole_record_with_the_seats_named_now() {
        const ONE: &[&str] = &["critic"];
        const TWO: &[&str] = &["critic", "builder"];
        const THREE: &[&str] = &["critic", "builder", "tester"];
        let owing = |seats: &[&str], all_spoke, unheard_at_close: &[&str]| Meeting::Owing {
            seats: named(seats),
            all_spoke,
            unheard_at_close: named(unheard_at_close),
        };
        let closed = |owed: &[&str]| Meeting::Closed { owed: named(owed) };
        // A turn in a meeting held with the first two seats, and one held with all three.
        let turn = |seat, words| turn_on(HASH, TWO, seat, words);
        let among_three = |seat, words| turn_on(HASH, THREE, seat, words);
        let critic = |words| turn(("critic", 0), words);
        let builder = |words| turn(("builder", 0), words);
        let start = |seat, n| vec![starting(&turn_spawn_id(HASH, seat, n), SPEC, TWO)];
        let said = |seat, n, words| vec![saying(&turn_spawn_id(HASH, seat, n), words)];
        // The third seat's first turn: started, and ended with an error.
        let tester = turn_spawn_id(HASH, "tester", 0);
        let tester_starts = || vec![starting(&tester, SPEC, THREE)];
        let tester_fails = || {
            let failed = SpawnResult::failed(tester.as_str(), "the session ended");
            vec![failed.to_event().unwrap()]
        };
        let decided = || vec![ruling("d-1", SPEC, &[])];
        let this_text = critique_unit(HASH);
        let close = || vec![ruling("close", SPEC, &[&this_text])];
        let asks = |spec| vec![ruled(asking_about("q-1", spec))];
        let answers = || vec![ruled(answering("a-1", "q-1", "go on"))];
        let settled = || [critic(NOTHING), builder(NOTHING)].concat();

        // (the case, the seats named now, the record in order, where the meeting stands)
        type Row<'a> = (&'a str, &'a [&'a str], Vec<Vec<Event>>, Meeting);
        let rows: Vec<Row> =
            vec![
            // WHO OWES A TURN.
            ("no turn yet", THREE, vec![], owing(THREE, false, &[])),
            (
                "a last turn that is a remark",
                TWO,
                vec![critic(REMARK), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "another seat's remark since",
                TWO,
                vec![builder(NOTHING), critic(REMARK), turn(("critic", 1), NOTHING)],
                owing(&["builder"], true, &[]),
            ),
            (
                "a terminal's decision governing the spec since",
                TWO,
                vec![critic(NOTHING), decided(), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "a question about the spec since",
                TWO,
                vec![critic(NOTHING), asks("./specs/x.md"), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "a question a run's spawn asked since",
                TWO,
                vec![
                    critic(NOTHING),
                    vec![by_a_spawn(ruled(asking_about("q-1", SPEC)))],
                    builder(NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a question's words stated again since",
                TWO,
                vec![asks(SPEC), critic(NOTHING), asks(SPEC), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "a question about the spec since, its words then stated about another",
                TWO,
                vec![
                    critic(NOTHING),
                    asks(SPEC),
                    builder(NOTHING),
                    asks("specs/y.md"),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "an answer since",
                TWO,
                vec![asks(SPEC), critic(NOTHING), answers(), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "only the others' `Nothing to add.` since",
                THREE,
                vec![critic(NOTHING), builder(NOTHING)],
                owing(&["tester"], false, &[]),
            ),
            (
                "a decision recorded once a seat was started and before its words came back",
                TWO,
                vec![
                    start("critic", 0),
                    decided(),
                    said("critic", 0, NOTHING),
                    builder(NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a decision a spawn recorded",
                TWO,
                vec![
                    critic(NOTHING),
                    vec![by_a_spawn(ruling("d-1", SPEC, &[]))],
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a turn on an earlier text of the path",
                TWO,
                vec![
                    turn_on(OTHER_TEXT, TWO, ("critic", 0), NOTHING),
                    builder(NOTHING),
                ],
                owing(ONE, false, &[]),
            ),
            (
                "a remark on an earlier text of the path",
                TWO,
                vec![
                    critic(NOTHING),
                    turn_on(OTHER_TEXT, TWO, ("builder", 0), REMARK),
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "of two turns, the one started later finished first, with nothing to add",
                TWO,
                vec![
                    start("critic", 0),
                    start("critic", 1),
                    said("critic", 1, NOTHING),
                    said("critic", 0, REMARK),
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "of two turns, the one started later finished first, with a remark",
                TWO,
                vec![
                    start("critic", 0),
                    start("critic", 1),
                    said("critic", 1, REMARK),
                    said("critic", 0, NOTHING),
                    builder(NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a pass recorded before turns were, by a critic called `adversary`",
                &["adversary"],
                vec![vec![
                    starting(&critique_pass_id(), SPEC, &[]),
                    saying(&critique_pass_id(), NOTHING),
                ]],
                owing(&["adversary"], false, &[]),
            ),
            // THE CRITIC'S FIRST TURN ON A TEXT IS A COLD READ.
            (
                "a remark its cold read was not handed",
                TWO,
                vec![
                    builder(REMARK),
                    critic(NOTHING),
                    turn(("builder", 1), NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a remark the cold read was not handed and the critic's second turn was",
                TWO,
                vec![
                    builder(REMARK),
                    critic(NOTHING),
                    turn(("builder", 1), NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a remark no cold read was handed, two of them started before either spoke",
                TWO,
                vec![
                    builder(REMARK),
                    start("critic", 0),
                    start("critic", 1),
                    said("critic", 0, NOTHING),
                    said("critic", 1, NOTHING),
                    turn(("builder", 1), NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a remark another seat's first turn was handed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            // WORDS FOR THE AUTHOR (spec 232) hold the text open for their seat and call no other.
            (
                "a last turn that addresses the author",
                TWO,
                vec![critic(ASKS_THE_AUTHOR), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "another seat's words for the author since",
                TWO,
                vec![
                    builder(NOTHING),
                    critic(ASKS_THE_AUTHOR),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "words for the author its cold read was not handed",
                TWO,
                vec![
                    builder(ASKS_THE_AUTHOR),
                    critic(NOTHING),
                    turn(("builder", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "words for the author let go of by a later turn of that seat",
                TWO,
                vec![
                    critic(ASKS_THE_AUTHOR),
                    builder(NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            // WHAT CHANGES NOTHING.
            (
                "an answer that says the answer is not known",
                TWO,
                vec![
                    asks(SPEC),
                    critic(NOTHING),
                    vec![ruled(not_knowing("a-1", "q-1"))],
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a terminal's decision that does not govern the spec",
                TWO,
                vec![
                    critic(NOTHING),
                    vec![ruling("d-1", "specs/y.md", &[&this_text])],
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a question about another spec, and its answer",
                TWO,
                vec![critic(NOTHING), asks("specs/y.md"), answers(), builder(NOTHING)],
                Meeting::Settled,
            ),
            // A SETTLED TEXT STAYS SETTLED.
            ("settled", TWO, vec![settled()], Meeting::Settled),
            (
                "settled, then a decision",
                TWO,
                vec![settled(), decided()],
                Meeting::Settled,
            ),
            (
                "settled, then a question",
                TWO,
                vec![settled(), asks(SPEC)],
                Meeting::Settled,
            ),
            (
                "settled, then a remark",
                TWO,
                vec![settled(), turn(("builder", 1), REMARK)],
                Meeting::Settled,
            ),
            (
                "settled, then its close",
                TWO,
                vec![settled(), close()],
                Meeting::Settled,
            ),
            (
                "settled, then an earlier question about another spec is stated again as its own",
                TWO,
                vec![
                    critic(NOTHING),
                    asks("specs/y.md"),
                    builder(NOTHING),
                    asks(SPEC),
                ],
                Meeting::Settled,
            ),
            // A CLOSE BY THE AUTHOR.
            (
                "closed once every seat had spoken",
                TWO,
                vec![critic(REMARK), builder(NOTHING), close()],
                closed(ONE),
            ),
            (
                "closed, then other words and a decision that supersedes the close",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    close(),
                    asks(SPEC),
                    turn(("critic", 1), NOTHING),
                    turn(("builder", 1), NOTHING),
                    vec![ruled(json!({"id": "d-2", "summary": "s", "governs": [SPEC],
                                      "supersedes": "close"}))],
                ],
                closed(ONE),
            ),
            (
                "closed with every seat owing",
                TWO,
                vec![critic(REMARK), builder(REMARK), close()],
                closed(TWO),
            ),
            (
                "closed before the last seat's first turn",
                TWO,
                vec![critic(REMARK), close(), builder(NOTHING)],
                owing(ONE, true, &["builder"]),
            ),
            (
                "closed before the last seat's first turn, then settled",
                TWO,
                vec![
                    critic(REMARK),
                    close(),
                    builder(NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "closed while the last seat's first turn was under way",
                TWO,
                vec![
                    critic(NOTHING),
                    start("builder", 0),
                    close(),
                    said("builder", 0, NOTHING),
                ],
                owing(TWO, true, &["builder"]),
            ),
            (
                "closed too early twice, the seats of the later one",
                THREE,
                vec![close(), critic(REMARK), close(), builder(NOTHING)],
                owing(&["critic", "tester"], false, &["builder", "tester"]),
            ),
            (
                "closed too early, then in time",
                TWO,
                vec![critic(REMARK), close(), builder(NOTHING), close()],
                closed(ONE),
            ),
            (
                "a close that names another text's critique",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    vec![ruling("close", SPEC, &[&critique_unit(OTHER_TEXT)])],
                ],
                owing(TWO, true, &[]),
            ),
            (
                "a close a spawn recorded",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    vec![by_a_spawn(ruling("close", SPEC, &[&this_text]))],
                ],
                owing(ONE, true, &[]),
            ),
            // A SEAT ADDED.
            (
                "a seat added once the text was settled",
                THREE,
                vec![settled()],
                owing(&["tester"], false, &[]),
            ),
            (
                "a seat added once the text was closed",
                THREE,
                vec![critic(REMARK), builder(NOTHING), close()],
                owing(THREE, false, &["tester"]),
            ),
            (
                "two seats settle a text, a decision is recorded, and a third is added and adds \
                 nothing",
                THREE,
                vec![settled(), decided(), among_three(("tester", 0), NOTHING)],
                owing(TWO, true, &[]),
            ),
            // A SEAT REMOVED.
            (
                "a seat removed is not waited for",
                TWO,
                vec![
                    among_three(("critic", 0), NOTHING),
                    among_three(("builder", 0), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a removed seat's remark puts no seat in debt",
                TWO,
                vec![
                    among_three(("critic", 0), NOTHING),
                    among_three(("tester", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "closed before a seat's first turn, which is then removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    close(),
                ],
                owing(TWO, false, &["tester"]),
            ),
            (
                "closed again once a turn was started without the seat removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    close(),
                    turn(("critic", 1), REMARK),
                    turn(("builder", 1), NOTHING),
                    close(),
                ],
                closed(ONE),
            ),
            (
                "closed once an added seat's first turn had failed, which is then removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    tester_starts(),
                    tester_fails(),
                    close(),
                ],
                owing(TWO, false, &["tester"]),
            ),
            (
                "closed while an added seat's first turn is under way, which is then removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    tester_starts(),
                    close(),
                ],
                owing(TWO, false, &["tester"]),
            ),
            (
                "closed while an added seat's first turn was under way, which is then removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    tester_starts(),
                    close(),
                    said("tester", 0, NOTHING),
                ],
                owing(TWO, true, &["tester"]),
            ),
            (
                "closed while a turn is under way that was started after a seat failed and was removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    tester_starts(),
                    tester_fails(),
                    start("critic", 1),
                    close(),
                ],
                closed(ONE),
            ),
            (
                "closed while a turn was under way that was started after a seat failed and was removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    tester_starts(),
                    tester_fails(),
                    start("critic", 1),
                    close(),
                    said("critic", 1, NOTHING),
                ],
                closed(ONE),
            ),
            (
                "closed after a turn on an earlier text, held with a seat since removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    turn_on(OTHER_TEXT, THREE, ("critic", 0), NOTHING),
                    close(),
                ],
                closed(ONE),
            ),
            (
                "closed in time, then a seat is added, speaks and is removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    close(),
                    among_three(("tester", 0), NOTHING),
                ],
                closed(ONE),
            ),
        ];
        let root = Path::new("/work/repo");
        for (case, seats, log, stands) in rows {
            let log = positioned(log.concat());
            let read = |log: &[Event]| {
                let (turns, asked) = (turns(log, SPEC, root), questions::asked(log));
                meeting(&named(seats), &turns, log, &asked, SPEC, root, HASH)
            };
            assert_eq!(read(&log), stands, "{case}");
            // Read as each record landed, nothing recorded later undoes a text that is settled or
            // closed, and only a close closes one, as it is recorded.
            let mut before = read(&[]);
            for (at, event) in (1..).zip(&log) {
                let now = read(&log[..at]);
                if !before.is_owing() {
                    assert_eq!(now, before, "{case}, at {at}");
                } else if matches!(now, Meeting::Closed { .. }) {
                    let resolves = &event.decode::<Value>().unwrap()["resolves"];
                    assert_eq!(resolves, &json!([this_text]), "{case}, closed at {at}");
                }
                before = now;
            }
        }
    }

    /// A line the owner typed passed on as his word, which answers the question `answers` where that is one.
    fn passes(answers: Option<&str>) -> Act {
        Act::Passes(Passed {
            line: "row-1".to_string(),
            at: at(1),
            answers: answers.map(str::to_string),
        })
    }

    /// The meeting's record over one log of `events`, which holds the critique's own stream and the
    /// project's, each record placed where it was recorded.
    fn recorded(events: Vec<Event>) -> MeetingRecord {
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        MeetingRecord::read(&log, &log, SPEC, Path::new("/work/repo")).unwrap()
    }

    /// WHO IS ASKED NEXT (spec 232), read from the record and from which seats are speaking: a seat
    /// with no turn on the text or with something it was not given is asked for a turn; once no seat
    /// speaks and none is left to be given anything, each seat whose last word is a remark is asked
    /// whether anything in it waits for the author; a seat that has had eight turns on the text
    /// started since the author's last decision governing the spec is not asked, and neither is one
    /// that speaks, nor any on a text that is settled or closed.
    #[test]
    fn who_is_asked_next_is_read_from_the_record_and_from_who_is_speaking() {
        const TWO: &[&str] = &["critic", "builder"];
        const THREE: &[&str] = &["critic", "builder", "tester"];
        let turn = |seat, words| turn_on(HASH, TWO, seat, words);
        let start = |seat, n| vec![starting(&turn_spawn_id(HASH, seat, n), SPEC, TWO)];
        let said = |seat, n, words| vec![saying(&turn_spawn_id(HASH, seat, n), words)];
        let decided = || vec![ruling("d-1", SPEC, &[])];
        let close = || vec![ruling("close", SPEC, &[&critique_unit(HASH)])];
        // The critic and the builder answering each other's remark, the turns `turns` of each.
        let exchange = |turns: std::ops::Range<u32>| -> Vec<Event> {
            let each = turns.map(|n| [turn(("critic", n), REMARK), turn(("builder", n), REMARK)]);
            each.flatten().flatten().collect()
        };
        // The builder remarking `times` times, the critic adding nothing to each.
        let unanswered = |times: u32| -> Vec<Event> {
            let each = (0..times).map(|n| {
                [
                    turn(("builder", n), REMARK),
                    turn(("critic", n + 1), NOTHING),
                ]
            });
            let each: Vec<Event> = each.flatten().flatten().collect();
            [turn(("critic", 0), NOTHING), each].concat()
        };
        let for_a_turn = Ask::Turn;

        // (the case, the seats, the record in order, the seats speaking, who is asked and for what)
        type Row<'a> = (
            &'a str,
            &'a [&'a str],
            Vec<Vec<Event>>,
            &'a [&'a str],
            Vec<(&'a str, Ask)>,
        );
        let rows: Vec<Row> =
            vec![
            // SOMETHING IT WAS NOT GIVEN.
            (
                "no turn yet",
                THREE,
                vec![],
                &[],
                vec![("critic", for_a_turn), ("builder", for_a_turn), ("tester", for_a_turn)],
            ),
            (
                "no turn yet, and one seat speaking",
                THREE,
                vec![start("builder", 0)],
                &["builder"],
                vec![("critic", for_a_turn), ("tester", for_a_turn)],
            ),
            (
                "a request an ended call left, its seat not speaking",
                TWO,
                vec![start("builder", 0), turn(("critic", 0), NOTHING)],
                &[],
                vec![("builder", for_a_turn)],
            ),
            (
                "a remark one seat was not given",
                TWO,
                vec![turn(("critic", 0), NOTHING), turn(("builder", 0), REMARK)],
                &[],
                vec![("critic", for_a_turn)],
            ),
            (
                "a remark the seat to be given it is still speaking under",
                TWO,
                vec![turn(("critic", 0), NOTHING), turn(("builder", 0), REMARK)],
                &["critic"],
                vec![],
            ),
            (
                "a decision recorded while a seat spoke",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    start("builder", 0),
                    decided(),
                    said("builder", 0, NOTHING),
                ],
                &[],
                vec![("critic", for_a_turn), ("builder", for_a_turn)],
            ),
            (
                "words for the author, which no seat is given",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), ASKS_THE_AUTHOR),
                ],
                &[],
                vec![],
            ),
            (
                "words for the author, then a decision of the author's",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), ASKS_THE_AUTHOR),
                    decided(),
                ],
                &[],
                vec![("critic", for_a_turn), ("builder", for_a_turn)],
            ),
            // THE QUIET ROOM.
            (
                "a last word that is a remark, every other seat given it",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), REMARK),
                    turn(("critic", 1), NOTHING),
                ],
                &[],
                vec![("builder", Ask::Quiet)],
            ),
            (
                "a last word that is a remark, another seat still speaking",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), REMARK),
                    turn(("critic", 1), NOTHING),
                    start("critic", 2),
                ],
                &["critic"],
                vec![],
            ),
            (
                "a last word that is a remark, another seat not yet given something",
                THREE,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), REMARK),
                    turn(("critic", 1), NOTHING),
                ],
                &[],
                vec![("tester", for_a_turn)],
            ),
            (
                "a remark answered by words for the author",
                TWO,
                vec![
                    turn(("critic", 0), REMARK),
                    turn(("builder", 0), ASKS_THE_AUTHOR),
                ],
                &[],
                vec![("critic", Ask::Quiet)],
            ),
            (
                "the quiet room's question answered with nothing to add",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), REMARK),
                    turn(("critic", 1), NOTHING),
                    turn(("builder", 1), NOTHING),
                ],
                &[],
                vec![],
            ),
            // EIGHT TURNS BETWEEN TWO DECISIONS OF THE AUTHOR'S.
            (
                "seven turns and eight, the eighth remark not given to the other",
                TWO,
                vec![exchange(0..7), turn(("critic", 7), REMARK)],
                &[],
                vec![("builder", for_a_turn)],
            ),
            ("eight turns each", TWO, vec![exchange(0..8)], &[], vec![]),
            (
                "eight turns each, then a decision of the author's",
                TWO,
                vec![exchange(0..8), decided()],
                &[],
                vec![("critic", for_a_turn), ("builder", for_a_turn)],
            ),
            (
                "eight turns each, the first of one seat asked for before the author's decision",
                TWO,
                vec![
                    start("critic", 0),
                    decided(),
                    said("critic", 0, REMARK),
                    turn(("builder", 0), REMARK),
                    exchange(1..8),
                ],
                &[],
                vec![("critic", for_a_turn)],
            ),
            (
                "eight turns each, then a decision a spawn recorded",
                TWO,
                vec![exchange(0..8), vec![by_a_spawn(ruling("d-1", SPEC, &[]))]],
                &[],
                vec![],
            ),
            (
                "eight turns each, then a decision that governs another spec",
                TWO,
                vec![exchange(0..8), vec![ruling("d-1", "specs/y.md", &[])]],
                &[],
                vec![],
            ),
            (
                "eight turns each on an earlier text",
                TWO,
                vec![(0..8)
                    .flat_map(|n| {
                        [
                            turn_on(OTHER_TEXT, TWO, ("critic", n), REMARK),
                            turn_on(OTHER_TEXT, TWO, ("builder", n), REMARK),
                        ]
                    })
                    .flatten()
                    .collect()],
                &[],
                vec![("critic", for_a_turn), ("builder", for_a_turn)],
            ),
            (
                "a seventh remark nobody answered, the room quiet",
                TWO,
                vec![unanswered(7)],
                &[],
                vec![("builder", Ask::Quiet)],
            ),
            (
                "an eighth remark nobody answered, the room quiet",
                TWO,
                vec![unanswered(8)],
                &[],
                vec![],
            ),
            // A TEXT THAT IS SETTLED OR CLOSED.
            (
                "settled, then a decision",
                TWO,
                vec![
                    turn(("critic", 0), NOTHING),
                    turn(("builder", 0), NOTHING),
                    decided(),
                ],
                &[],
                vec![],
            ),
            (
                "closed with a remark open",
                TWO,
                vec![
                    turn(("critic", 0), REMARK),
                    turn(("builder", 0), NOTHING),
                    close(),
                ],
                &[],
                vec![],
            ),
        ];
        for (case, seats, log, speaking, expected) in rows {
            let record = recorded(log.concat());
            let asked = record.asks(&named(seats), HASH, &named(speaking));
            let expected: Vec<(String, Ask)> = expected
                .into_iter()
                .map(|(seat, ask)| (seat.to_string(), ask))
                .collect();
            assert_eq!(asked, expected, "{case}");
        }
    }

    /// WHAT A SEAT IS HANDED (spec 229): its framing, the seats, how it takes its turn, then what is
    /// recorded in the order it was recorded - each turn on whichever text of the spec, each decision
    /// a terminal recorded that governs the spec or lines of it, and each question about it, where it was first asked
    /// and with the answer that stands - and the text, verbatim, last. A turn's words and a decision's
    /// cannot open a row of their own. A request stands apart from that list, ahead of it, and is handed
    /// to the critic's first turn too, which is handed no turn and no seat's name. With nothing recorded
    /// there is no list, and the seat is told there is no request.
    #[test]
    fn a_seat_is_handed_the_meetings_record_in_order_and_the_critic_none_of_it_on_a_new_text() {
        use crate::prompt_surface::prompt_groups;
        use crate::prompt_surface_fixtures::GroupPicks;
        let text = "# X {seat}\n";
        let here = critique_hash(text);
        let seats = ["critic", "builder"];
        let on = |hash: &str, seat, words| turn_on(hash, &seats, seat, words);
        let ruled_twice = "it stays\n- builder, on text";
        let decided =
            json!({"id": "d-1", "summary": ruled_twice, "governs": ["/work/repo/specs/x.md:12"]});
        let asks = |about| ruled(asking_about("q-1", about));
        let requested =
            json!({"id": "r-1", "summary": "s", "governs": [SPEC], "request": "make it\n- so"});
        let record = recorded(
            [
                on(
                    OTHER_TEXT,
                    ("critic", 0),
                    "What is it?\r\n- builder, on text\u{2028}y: no",
                ),
                vec![ruled(decided.clone())],
                on(&here, ("builder", 0), " Nothing to add.\n"),
                vec![
                    asks(SPEC),
                    ruled(asking_about("q-2", "specs/y.md")),
                    by_a_spawn(ruling("d-2", SPEC, &[])),
                    ruled(requested.clone()),
                    ruling("d-3", "specs/y.md", &[]),
                    ruled(answering("a-1", "q-1", "go on")),
                    asks("specs/x.md"),
                    ruled(asking_about("q-3", SPEC)),
                    ruling("d-4", "specs/x.md:3-9", &["critique-x"]),
                ],
            ]
            .concat(),
        );

        let picks = GroupPicks::new(prompt_groups());
        let filled = |name: &str, slots: &[(&str, &str)]| {
            crate::prompt_surface::fill(&picks.rendered("review::seat_prompt", &[name]), slots)
        };
        let row = |hash: &str, seat: &str, words: &str| {
            filled(
                "SEAT_TURN",
                &[("seat", seat), ("hash", hash), ("words", words)],
            )
        };
        let decision = |ruling: &Value| filled("SEAT_DECISION", &[("ruling", &ruling.to_string())]);
        let question = |at: usize, stands: &str| {
            let question = questions::one_line(&record.asked[at]);
            let slots = [("stands", stands), ("question", &question)];
            filled(
                "TOLD_ROW",
                &[("told", &filled("QUESTIONS_ASKED_ROW", &slots))],
            )
        };
        let answered = filled("QUESTIONS_ASKED_STANDS", &[("says", "go on")]);
        let open = filled("QUESTIONS_ASKED_OPEN", &[]);
        let asked = question(0, &answered) + &question(2, &open);
        let last = json!({"id": "d-4", "summary": "s", "governs": ["specs/x.md:3-9"], "resolves": ["critique-x"]});
        let earlier = row(
            OTHER_TEXT,
            "critic",
            "What is it?\n  - builder, on text y: no",
        );
        let nothing = row(&here, "builder", NOTHING);
        let request = filled("SEAT_REQUESTS", &[])
            + &filled("SEAT_REQUEST", &[("ruling", &requested.to_string())])
            + "\n\n";
        let no_request = filled("SEAT_NO_REQUEST", &[]);
        let forms = [("nothing", NOTHING), ("author", "For the author:")];
        let quiet = filled("SEAT_QUIET", &forms);
        let handed = |seat: &str, among: &str, request: &str, rows: &[&str], asked: &str| {
            let list = if rows.is_empty() {
                String::new()
            } else {
                format!("{}{}\n\n", filled("SEAT_RECORD", &[]), rows.concat())
            };
            let roster = match among {
                "" => String::new(),
                among => filled("SEAT_ROSTER", &[("seats", among)]),
            };
            let tail = [("spec_path", SPEC), ("hash", &here), ("spec_text", text)];
            [
                filled("SEAT_FRAMING", &[("seat", seat)]),
                roster,
                filled("SEAT_CONTRACT", &[]),
                filled("SEAT_FORMS", &forms),
                request.to_string(),
                list,
                asked.to_string(),
                filled("SEAT_SPEC", &tail),
            ]
            .concat()
        };
        let whole = [
            &*earlier,
            &decision(&decided),
            &nothing,
            &asked,
            &decision(&last),
        ];
        let cold = [&*decision(&decided), &asked, &decision(&last)];
        let seated = named(&seats);
        let for_a_turn = Ask::Turn;
        assert_eq!(
            record.seat_prompt("builder", &seated, text, for_a_turn),
            handed("builder", "critic, builder", &request, &whole, ""),
            "the builder"
        );
        assert_eq!(
            record.seat_prompt("builder", &seated, text, Ask::Quiet),
            handed("builder", "critic, builder", &request, &whole, &quiet),
            "the builder, asked the quiet room's question in a new session"
        );
        assert_eq!(
            record.seat_prompt("critic", &seated, text, for_a_turn),
            handed("critic", "", &request, &cold, ""),
            "the critic, which has spoken on the earlier text alone"
        );
        let swapped = named(&["builder", "critic"]);
        assert_eq!(
            record.seat_prompt("builder", &swapped, text, for_a_turn),
            handed("builder", "builder, critic", &request, &whole, ""),
            "a critic that has spoken on this text"
        );
        let nothing_said = recorded(vec![]);
        assert_eq!(
            nothing_said.seat_prompt("critic", &seated, text, for_a_turn),
            handed("critic", "", &no_request, &[], ""),
            "the first turn of a meeting"
        );

        // WHAT AN OPEN SESSION IS GIVEN (spec 232): what it was not given when its last turn on the
        // text was asked for, a request among it told as one, and then what it is asked.
        let next = filled("SEAT_NEXT", &[("hash", &here)]);
        let given = |among: &str, rows: &[&str], asked: &str| {
            let roster = match among {
                "" => String::new(),
                among => filled("SEAT_ROSTER", &[("seats", among)]),
            };
            let list = if rows.is_empty() {
                String::new()
            } else {
                format!("{}{}\n\n", filled("SEAT_GIVEN", &[]), rows.concat())
            };
            [
                roster,
                list,
                asked.to_string(),
                filled("SEAT_FORMS", &forms),
            ]
            .concat()
        };
        let requested_since = filled("SEAT_REQUEST", &[("ruling", &requested.to_string())]);
        let since = [
            &*question(0, &answered),
            &requested_since,
            &question(2, &open),
            &decision(&last),
        ];
        for (ask, asked) in [(for_a_turn, &next), (Ask::Quiet, &quiet)] {
            assert_eq!(
                record.asking("builder", &seated, text, ask, true),
                given("", &since, asked),
                "the builder's open session, asked {ask:?}"
            );
            assert_eq!(
                record.asking("builder", &seated, text, ask, false),
                record.seat_prompt("builder", &seated, text, ask),
                "the builder with no open session, asked {ask:?}"
            );
        }
        assert_eq!(
            record.asking("critic", &seated, text, for_a_turn, true),
            record.seat_prompt("critic", &seated, text, for_a_turn),
            "the critic reads a text it has not spoken on cold, whatever is open"
        );
        let spoken = recorded(
            [
                on(OTHER_TEXT, ("critic", 0), REMARK),
                on(&here, ("builder", 0), NOTHING),
                on(&here, ("critic", 0), "What is it?"),
                on(&here, ("builder", 1), NOTHING),
            ]
            .concat(),
        );
        assert_eq!(
            spoken.asking("critic", &seated, text, for_a_turn, true),
            given(
                "critic, builder",
                &[
                    &*row(OTHER_TEXT, "critic", REMARK),
                    &nothing,
                    &row(&here, "builder", NOTHING)
                ],
                &next
            ),
            "the critic after its cold read: who is seated and every turn but the one it just took"
        );
        assert_eq!(
            spoken.asking("builder", &seated, text, for_a_turn, true),
            given("", &[], &next),
            "a seat given everything already"
        );

        // A CHANGED TEXT (spec 232): a seat whose session was last asked on another text is given, there,
        // what it was not given then and the new text whole, whether or not it once spoke on it.
        let changed = |among: &str, rows: &[&str]| {
            let tail = [("spec_path", SPEC), ("hash", &here), ("spec_text", text)];
            let asked = filled("SEAT_CHANGED", &[("hash", &here)]);
            given(among, rows, &asked) + &filled("SEAT_SPEC", &tail)
        };
        let edits = || vec![ruling("d-5", SPEC, &[])];
        let edit =
            decision(&json!({"id": "d-5", "summary": "s", "governs": [SPEC], "resolves": []}));
        let on_the_old = row(OTHER_TEXT, "critic", REMARK);
        // (the case, the record in order, the seat, what its open session is given)
        let rows: Vec<(&str, Vec<Vec<Event>>, &str, String)> = vec![
            (
                "a seat idle since its turn on the earlier text",
                vec![
                    on(OTHER_TEXT, ("builder", 0), REMARK),
                    on(OTHER_TEXT, ("critic", 0), REMARK),
                    edits(),
                ],
                "builder",
                changed("", &[&*on_the_old, &edit]),
            ),
            (
                "a seat at work on the earlier text as the author decided",
                vec![
                    on(OTHER_TEXT, ("critic", 0), REMARK),
                    vec![starting(
                        &turn_spawn_id(OTHER_TEXT, "builder", 0),
                        SPEC,
                        &seats,
                    )],
                    edits(),
                    vec![saying(&turn_spawn_id(OTHER_TEXT, "builder", 0), REMARK)],
                ],
                "builder",
                changed("", &[&*edit]),
            ),
            (
                "a seat that spoke on this text before another was on the table",
                vec![
                    on(&here, ("builder", 0), NOTHING),
                    on(OTHER_TEXT, ("builder", 0), NOTHING),
                    edits(),
                ],
                "builder",
                changed("", &[&*edit]),
            ),
            (
                "the critic after its cold read of another text, this one read cold before",
                vec![
                    on(&here, ("critic", 0), NOTHING),
                    on(&here, ("builder", 0), NOTHING),
                    on(OTHER_TEXT, ("critic", 0), REMARK),
                    edits(),
                ],
                "critic",
                changed(
                    "critic, builder",
                    &[&*row(&here, "critic", NOTHING), &nothing, &edit],
                ),
            ),
        ];
        for (case, log, seat, expected) in rows {
            let record = recorded(log.concat());
            let asked = record.asking(seat, &seated, text, for_a_turn, true);
            assert_eq!(asked, expected, "{case}");
        }
    }

    /// WHO READS A TEXT COLD (spec 232): the critic alone, the first of the seats, until its first turn
    /// on that text is recorded, whatever it has said on another.
    #[test]
    fn the_critic_alone_reads_a_text_cold_until_its_first_turn_on_it_is_recorded() {
        let seats = ["critic", "builder"];
        let on = |hash, seat, words| turn_on(hash, &seats, (seat, 0), words);
        let started = starting(&turn_spawn_id(HASH, "critic", 0), SPEC, &seats);
        // (what is recorded, whether the critic's next turn on the text is cold)
        let rows = [
            ("nothing", vec![], true),
            ("another seat's turn", on(HASH, "builder", REMARK), true),
            (
                "its turn on another text",
                on(OTHER_TEXT, "critic", NOTHING),
                true,
            ),
            ("its first turn under way", vec![started], true),
            ("its first turn", on(HASH, "critic", NOTHING), false),
        ];
        for (case, log, is_cold) in rows {
            let record = recorded(log);
            assert_eq!(
                record.reads_cold("critic", &named(&seats), HASH),
                is_cold,
                "{case}"
            );
            assert!(
                !record.reads_cold("builder", &named(&seats), HASH),
                "{case}: the builder"
            );
        }
    }

    /// WHERE THE AUTHOR LAST DECIDED (spec 232): the place of the last decision a terminal recorded that
    /// governs the spec, a request, a close and one that lands behind a turn under way included; a
    /// spawn's, one on another spec and an answer to a question that governs nothing are none.
    #[test]
    fn the_authors_last_decision_is_the_last_a_terminal_recorded_that_governs_the_spec() {
        let decided = |id: &str| ruling(id, SPEC, &[]);
        let rows: Vec<(&str, Vec<Event>, Option<Position>)> = vec![
            ("nothing", vec![], None),
            ("one", vec![decided("d-1")], Some(1)),
            ("two", vec![decided("d-1"), decided("d-2")], Some(2)),
            (
                "one, then a turn",
                [
                    vec![decided("d-1")],
                    turn_on(HASH, &["critic"], ("critic", 0), REMARK),
                ]
                .concat(),
                Some(1),
            ),
            (
                "a close",
                vec![
                    decided("d-1"),
                    ruling("close", SPEC, &[&critique_unit(HASH)]),
                ],
                Some(2),
            ),
            (
                "one, then a spawn's, another spec's, and a question and its answer",
                vec![
                    decided("d-1"),
                    by_a_spawn(decided("d-2")),
                    ruling("d-3", "specs/y.md", &[]),
                    ruled(asking_about("q-1", SPEC)),
                    ruled(answering("a-1", "q-1", "go on")),
                ],
                Some(1),
            ),
        ];
        for (case, log, last) in rows {
            let record = recorded(log);
            let ruling = record.last_ruling().map(|ruling| ruling.position);
            assert_eq!(ruling, last, "{case}");
        }
    }

    /// WHICH REQUESTS STAND (spec 232): each decision a terminal recorded that governs the spec and holds
    /// words in `request`, but for one a later request about the spec supersedes. A seat, the critic on
    /// its cold read included, is handed those that stand ahead of every other decision, in the order
    /// they were recorded, and each decision once.
    #[test]
    fn every_request_stands_ahead_of_the_other_decisions_until_a_later_request_supersedes_it() {
        let decided = |id: &str, more: Value| {
            let mut data = json!({"id": id, "summary": "s", "governs": [SPEC]});
            let more = more.as_object().unwrap().clone();
            data.as_object_mut().unwrap().extend(more);
            ruled(data)
        };
        let asks = |id: &str| decided(id, json!({"request": "make it so"}));
        let replaces =
            |id: &str, old: &str| decided(id, json!({"request": "make it", "supersedes": old}));
        // (what is recorded after the plain decision `plain`, the ids a seat is handed, in order)
        let rows: Vec<(&str, Vec<Event>, &[&str])> = vec![
            ("nothing", vec![], &["plain"]),
            ("one request", vec![asks("a")], &["a", "plain"]),
            ("several", vec![asks("a"), asks("b")], &["a", "b", "plain"]),
            (
                "one a later request supersedes",
                vec![asks("a"), asks("b"), replaces("c", "a")],
                &["b", "c", "plain", "a"],
            ),
            (
                "one superseded by a request that is superseded in turn",
                vec![asks("a"), replaces("b", "a"), replaces("c", "b")],
                &["c", "plain", "a", "b"],
            ),
            (
                "one that names a request recorded after it",
                vec![replaces("a", "b"), asks("b")],
                &["a", "b", "plain"],
            ),
            (
                "one restated under its own id",
                vec![asks("a"), replaces("a", "a")],
                &["a", "plain", "a"],
            ),
            (
                "one that supersedes a plain decision",
                vec![replaces("a", "plain")],
                &["a", "plain"],
            ),
            (
                "one that supersedes nothing",
                vec![asks(""), replaces("b", "")],
                &["", "b", "plain"],
            ),
            (
                "one a plain answer supersedes",
                vec![asks("a"), decided("b", json!({"supersedes": "a"}))],
                &["a", "plain", "b"],
            ),
            (
                "one a request about another spec supersedes",
                vec![
                    asks("a"),
                    ruled(json!({"id": "b", "governs": ["specs/y.md"], "request": "x",
                        "supersedes": "a"})),
                ],
                &["a", "plain"],
            ),
            (
                "one a spawn's supersedes",
                vec![asks("a"), by_a_spawn(replaces("b", "a"))],
                &["a", "plain"],
            ),
            (
                "decisions whose request holds no words",
                vec![
                    decided("a", json!({"request": " \n"})),
                    decided("b", json!({"request": null})),
                    decided("c", json!({"request": ["make it so"]})),
                ],
                &["plain", "a", "b", "c"],
            ),
        ];
        for (case, then, expected) in rows {
            let record = recorded([vec![decided("plain", json!({}))], then].concat());
            for seat in ["critic", "builder"] {
                let seated = named(&["critic", "builder"]);
                let prompt = record.seat_prompt(seat, &seated, "# X", Ask::Turn);
                let ids = prompt.split("\"id\":\"").skip(1);
                let ids: Vec<&str> = ids.map(|rest| rest.split('"').next().unwrap()).collect();
                assert_eq!(ids, expected, "{case}: {seat}");
            }
        }
    }

    /// A TURN STARTS HANDED ALL THAT WAS RECORDED BEFORE IT (spec 229): where something the seat is to
    /// be told lands after the record was read and before the turn's request, that request is left and
    /// the seat asked again with it, and not at all once it is no longer asked. What changes nothing the
    /// seat is handed starts no second request.
    #[test]
    fn a_turn_starts_on_a_prompt_that_holds_all_that_was_recorded_before_its_request() {
        let text = "# X";
        let hash = critique_hash(text);
        let seats = ["critic", "builder"];
        let on = |seat, words| turn_on(&hash, &seats, seat, words);
        let close = || ruling("close", SPEC, &[&critique_unit(&hash)]);
        // (what lands before the first request, that, the attempts requested, the one started)
        type Row<'a> = (&'a str, Vec<Event>, &'a [u32], Option<u32>);
        let rows: Vec<Row> = vec![
            ("nothing", vec![], &[0], Some(0)),
            (
                "a decision that governs the spec",
                vec![ruling("d-1", SPEC, &[])],
                &[0, 1],
                Some(1),
            ),
            (
                "a request",
                vec![ruled(
                    json!({"id": "r-1", "governs": [SPEC], "request": "make it so"}),
                )],
                &[0, 1],
                Some(1),
            ),
            (
                "a decision that governs another",
                vec![ruling("d-1", "specs/y.md", &[])],
                &[0],
                Some(0),
            ),
            (
                "a question about the spec",
                vec![ruled(asking_about("q-1", SPEC))],
                &[0, 1],
                Some(1),
            ),
            (
                "another seat's turn",
                on(("critic", 1), NOTHING),
                &[0, 1],
                Some(1),
            ),
            (
                "its own turn, which another call started",
                on(("builder", 0), NOTHING),
                &[0],
                None,
            ),
            (
                "its own remark, and a close",
                [on(("builder", 0), REMARK), vec![close()]].concat(),
                &[0],
                None,
            ),
        ];
        for (case, landing, requested, started) in rows {
            let log = std::cell::RefCell::new(on(("critic", 0), REMARK));
            let read = || Ok::<_, StoreError>(recorded(log.borrow().clone()));
            let mut landing = Some(landing);
            let mut attempts = Vec::new();
            let request = |_: &str, attempt, _: &str| {
                let mut log = log.borrow_mut();
                log.extend(landing.take().into_iter().flatten());
                log.push(starting(
                    &turn_spawn_id(&hash, "builder", attempt),
                    SPEC,
                    &seats,
                ));
                attempts.push(attempt);
                Ok(())
            };
            let first = read().unwrap();
            let seated = named(&seats);
            let asked_with = |record: &MeetingRecord| {
                let asks = record.asks(&seated, &hash, &[]).into_iter();
                let asks = asks.filter(|(seat, _)| seat == "builder");
                let asked = asks.map(|(seat, ask)| {
                    let message = record.asking(&seat, &seated, text, ask, false);
                    (seat, message)
                });
                asked.collect()
            };
            let (now, turns) = first.start_turns(&hash, asked_with, read, request).unwrap();
            let prompt = now.seat_prompt("builder", &seated, text, Ask::Turn);
            let started = started.map(|n| ("builder".to_string(), n, prompt));
            assert_eq!(turns, Vec::from_iter(started), "{case}");
            assert_eq!(attempts, requested, "{case}");
        }
    }

    /// SEATS ASKED TOGETHER ARE ASKED OVER ONE READING (spec 232): the request of each is recorded, then the
    /// record is read once for all of them. Where that reading asks some of them with other words, each of
    /// those is asked anew over one more, and a seat asked with the same words is not.
    #[test]
    fn seats_asked_together_are_each_requested_before_the_record_is_read_again() {
        let words = |seat: &str, said: &str| (seat.to_string(), said.to_string());
        let start = |seat: &str, n, said: &str| (seat.to_string(), n, said.to_string());
        // (the case, what each reading in turn asks, the requests recorded with `None` for each reading
        // of the record, the turns started)
        let rows = [
            (
                "nothing lands between",
                vec![vec![words("critic", "a"), words("builder", "b")]],
                vec![Some(("critic", 0)), Some(("builder", 0)), None],
                vec![start("critic", 0, "a"), start("builder", 0, "b")],
            ),
            (
                "one is asked with other words",
                vec![
                    vec![words("critic", "a"), words("builder", "b")],
                    vec![words("critic", "a"), words("builder", "c")],
                ],
                vec![
                    Some(("critic", 0)),
                    Some(("builder", 0)),
                    None,
                    Some(("builder", 1)),
                    None,
                ],
                vec![start("critic", 0, "a"), start("builder", 1, "c")],
            ),
            (
                "one is asked no longer",
                vec![
                    vec![words("critic", "a"), words("builder", "b")],
                    vec![words("builder", "b")],
                ],
                vec![Some(("critic", 0)), Some(("builder", 0)), None],
                vec![start("builder", 0, "b")],
            ),
            ("none is asked", vec![vec![]], vec![], vec![]),
        ];
        for (case, asks, steps, started) in rows {
            let log = std::cell::RefCell::new(Vec::new());
            let taken = std::cell::RefCell::new(Vec::new());
            let readings = std::cell::Cell::new(0);
            let read = || {
                taken.borrow_mut().push(None);
                readings.set(readings.get() + 1);
                Ok::<_, StoreError>(recorded(log.borrow().clone()))
            };
            let request = |seat: &str, attempt, _: &str| {
                let id = turn_spawn_id(HASH, seat, attempt);
                log.borrow_mut()
                    .push(starting(&id, SPEC, &["critic", "builder"]));
                taken.borrow_mut().push(Some((seat.to_string(), attempt)));
                Ok(())
            };
            let asked_with = |_: &MeetingRecord| asks[readings.get().min(asks.len() - 1)].clone();
            let (_, turns) = recorded(Vec::new())
                .start_turns(HASH, asked_with, read, request)
                .unwrap();
            let steps: Vec<_> = steps
                .into_iter()
                .map(|step| step.map(|(seat, n): (&str, u32)| (seat.to_string(), n)))
                .collect();
            assert_eq!((turns, taken.take()), (started, steps), "{case}");
        }
    }

    /// A seat's next turn on a text runs at the number of requests of its turns on it, whatever
    /// became of them and whichever path of the spec they were for, one id parked twice counting
    /// twice; no other seat's, text's or role's request counts, nor an attempt no id spells. A
    /// request that cannot be read fails the count, so an attempt id is never reused.
    #[test]
    fn a_seats_next_attempt_is_how_many_of_its_turns_on_the_text_were_requested() {
        let of = |id: &str, spec| starting(id, spec, &["critic"]);
        let id = |seat: &str, n| turn_spawn_id(HASH, seat, n);
        let mut events = vec![
            of(&id("critic", 0), SPEC),
            of(&id("critic", 0), SPEC),
            SpawnResult::failed(id("critic", 0), "it ended")
                .to_event()
                .unwrap(),
            of(&id("critic", 2), "specs/y.md"),
            of(&id("builder", 0), SPEC),
            of(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC),
            of(&format!("critique-{HASH}/adversary#0"), SPEC),
            of(&format!("critique-{HASH}/seat:critic#03"), SPEC),
        ];
        let record = recorded(events.clone());
        for (hash, seat, expected) in [
            (HASH, "critic", 3),
            (HASH, "builder", 1),
            (HASH, "tester", 0),
            (OTHER_TEXT, "critic", 1),
            (OTHER_TEXT, "builder", 0),
        ] {
            assert_eq!(record.next_attempt(hash, seat).unwrap(), expected, "{seat}");
        }
        events.push(ev_value(
            TYPE_SPAWN_REQUESTED,
            json!({"id": id("critic", 3)}),
        ));
        let unreadable = recorded(events).next_attempt(HASH, "critic").unwrap_err();
        let expected =
            "event store: a spawn request recorded on the critique stream is unreadable: \
             missing field `unit`";
        assert!(unreadable.to_string().starts_with(expected), "{unreadable}");
    }

    /// What a turn's spawn said is its result's words; a session that ended in an error or with no
    /// words took no turn, and says why; one that recorded nothing says nothing.
    #[test]
    fn a_turns_words_are_its_results_or_why_it_has_none() {
        let id = |n| turn_spawn_id(HASH, "critic", n);
        let record = recorded(vec![
            saying(&id(0), " a remark \n"),
            SpawnResult::failed(id(1), "it ended").to_event().unwrap(),
            saying(&id(2), " \n"),
        ]);
        let rows = [
            (0, Ok(" a remark \n".to_string())),
            (1, Err(Some("it ended".to_string()))),
            (2, Err(Some("its session ended with no words".to_string()))),
            (3, Err(None)),
        ];
        for (attempt, expected) in rows {
            assert_eq!(record.spoken(&id(attempt)), expected, "attempt {attempt}");
        }
    }

    /// The builder's seat in a piece's meeting.
    const BUILDER: &str = crate::spawn::ROLE_IMPLEMENTER;

    /// The meeting of the piece `u` at its attempt 1, two lenses and an adversary its reviewers, with
    /// `requests` on record.
    fn room_of(requests: &[&Value]) -> PieceRoom {
        PieceRoom {
            unit: "u".to_string(),
            attempt: 1,
            reviewers: named(&["lens:a", "lens:b", "adversary"]),
            requests: requests.iter().map(|request| (*request).clone()).collect(),
        }
    }

    /// The request of the `n`-th turn of each of `seats` in the meeting of [`room_of`].
    fn asked_in_the_room(seats: &[&str], n: u32) -> Vec<Event> {
        let id = |seat: &&str| spawn_turn_id("u", seat, 1, n);
        let asked = seats.iter().map(|seat| starting(&id(seat), "", &[]));
        asked.collect()
    }

    /// The `n`-th turn of each seat of `says` there, all of them asked before any has spoken.
    fn exchange(n: u32, says: &[(&str, &str)]) -> Vec<Event> {
        let seats: Vec<&str> = says.iter().map(|(seat, _)| *seat).collect();
        let mut log = asked_in_the_room(&seats, n);
        let said = says.iter().map(|(seat, words)| {
            let id = spawn_turn_id("u", seat, 1, n);
            saying(&id, words)
        });
        log.extend(said);
        log
    }

    /// WHO IS ASKED IN A PIECE'S ROOM (spec 234), read from the record and from which seats are at
    /// work, and whether the meeting has settled. Nobody is asked while a seat is at work. Every
    /// reviewer is asked at once, and none again until the builder has answered; the builder is asked
    /// once a remark it was not given waits for it. A seat is asked eight times and no more. The meeting
    /// is settled once every reviewer's last word is that it has nothing to add, said when it had been
    /// given the builder's last answer.
    #[test]
    fn who_is_asked_in_a_pieces_room_is_read_from_the_record_and_from_who_is_at_work() {
        const ALL: &[&str] = &["lens:a", "lens:b", "adversary"];
        const HELD: &str = "For the decider: it drops the last row";
        let nothing_from_all = |n| {
            let says = [
                ("lens:a", NOTHING),
                ("lens:b", NOTHING),
                ("adversary", NOTHING),
            ];
            exchange(n, &says)
        };
        let one_remark = |n| {
            let says = [
                ("lens:a", REMARK),
                ("lens:b", NOTHING),
                ("adversary", NOTHING),
            ];
            exchange(n, &says)
        };
        let answer = |n| exchange(n, &[(BUILDER, "it stands")]);
        // One reviewer's remark answered `times` times.
        let kept = |times: u32| -> Vec<Event> {
            let each = (1..=times).map(|n| [one_remark(n), answer(n)].concat());
            each.flatten().collect()
        };
        let spawn = |id: &str| vec![starting(id, "", &[]), saying(id, REMARK)];
        let ended = |seat, n| {
            let failed = SpawnResult::failed(spawn_turn_id("u", seat, 1, n), "it ended");
            vec![failed.to_event().unwrap()]
        };

        // (the case, the record in order, the seats at work, who is asked, whether it is settled)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, &'a [&'a str], &'a [&'a str], bool);
        let rows: Vec<Row> = vec![
            ("nobody has spoken", vec![], &[], ALL, false),
            (
                "the turns of the builder's build, of another attempt and of another piece",
                vec![
                    spawn(&spawn_id("u", BUILDER, 1)),
                    spawn(&spawn_turn_id("u", "lens:a", 0, 1)),
                    spawn(&spawn_turn_id("v", "lens:a", 1, 1)),
                    spawn(&spawn_id("u", "lens:a", 1)),
                ],
                &[],
                ALL,
                false,
            ),
            (
                "one has spoken, the others at work",
                vec![
                    asked_in_the_room(ALL, 1),
                    vec![saying(&spawn_turn_id("u", "lens:a", 1, 1), REMARK)],
                ],
                &["lens:b", "adversary"],
                &[],
                false,
            ),
            (
                "a first turn lost, the others over",
                vec![
                    exchange(1, &[("lens:a", REMARK), ("adversary", NOTHING)]),
                    asked_in_the_room(&["lens:b"], 1),
                    ended("lens:b", 1),
                ],
                &[],
                &["lens:b"],
                false,
            ),
            (
                "every reviewer has nothing to add",
                vec![nothing_from_all(1)],
                &[],
                &[],
                true,
            ),
            ("one remark", vec![one_remark(1)], &[], &[BUILDER], false),
            (
                "words for the author, which are a remark here",
                vec![exchange(
                    1,
                    &[
                        ("lens:a", ASKS_THE_AUTHOR),
                        ("lens:b", NOTHING),
                        ("adversary", NOTHING),
                    ],
                )],
                &[],
                &[BUILDER],
                false,
            ),
            (
                "the builder at work",
                vec![one_remark(1), asked_in_the_room(&[BUILDER], 1)],
                &[BUILDER],
                &[],
                false,
            ),
            (
                "the builder's words recorded, its session not yet heard from",
                vec![one_remark(1), answer(1)],
                &[BUILDER],
                &[],
                false,
            ),
            (
                "the builder's turn lost",
                vec![
                    one_remark(1),
                    asked_in_the_room(&[BUILDER], 1),
                    ended(BUILDER, 1),
                ],
                &[],
                &[BUILDER],
                false,
            ),
            (
                "the builder has answered",
                vec![one_remark(1), answer(1)],
                &[],
                ALL,
                false,
            ),
            (
                "the builder has answered in the words of a seat with nothing to add",
                vec![one_remark(1), exchange(1, &[(BUILDER, NOTHING)])],
                &[],
                ALL,
                false,
            ),
            (
                "a turn lost after the builder's answer",
                vec![
                    one_remark(1),
                    answer(1),
                    exchange(2, &[("lens:a", NOTHING), ("lens:b", NOTHING)]),
                    asked_in_the_room(&["adversary"], 2),
                ],
                &[],
                &["adversary"],
                false,
            ),
            (
                "every reviewer has nothing to add to the answer",
                vec![one_remark(1), answer(1), nothing_from_all(2)],
                &[],
                &[],
                true,
            ),
            (
                "a point held for the decider",
                vec![exchange(
                    1,
                    &[
                        ("lens:a", HELD),
                        ("lens:b", NOTHING),
                        ("adversary", NOTHING),
                    ],
                )],
                &[],
                &[],
                false,
            ),
            (
                "a point held for the decider beside a remark",
                vec![exchange(
                    1,
                    &[("lens:a", HELD), ("lens:b", REMARK), ("adversary", NOTHING)],
                )],
                &[],
                &[BUILDER],
                false,
            ),
            ("seven remarks answered", vec![kept(7)], &[], ALL, false),
            (
                "an eighth remark, unanswered",
                vec![kept(7), one_remark(8)],
                &[],
                &[BUILDER],
                false,
            ),
            ("an eighth remark, answered", vec![kept(8)], &[], &[], false),
            (
                "a remark after the builder's eighth answer",
                vec![
                    exchange(1, &[("lens:b", NOTHING), ("adversary", NOTHING)]),
                    (1..=8).flat_map(answer).collect(),
                    exchange(2, &[("lens:b", NOTHING), ("adversary", NOTHING)]),
                    exchange(1, &[("lens:a", REMARK)]),
                ],
                &[],
                &[],
                false,
            ),
        ];
        let room = room_of(&[]);
        for (case, log, at_work, asked, settled) in rows {
            let meeting = room.meeting(positioned(log.concat()));
            assert_eq!(meeting.asks(&named(at_work)), named(asked), "{case}");
            assert_eq!(meeting.is_settled(), settled, "{case}: settled");
        }
    }

    /// A MEETING WHOSE WORDS STAND ON THE RECORD AHEAD OF ITS REQUESTS, as a re-drive of a run holds
    /// them: a turn is said once it is asked for, where it is asked for, so each seat is asked as it was,
    /// to the meeting's end. Words recorded again ahead of it are the last ones, and a turn that recorded
    /// none is still none.
    #[test]
    fn words_recorded_ahead_of_their_request_are_said_where_it_stands() {
        const ALL: &[&str] = &["lens:a", "lens:b", "adversary"];
        let of = |seat, n| spawn_turn_id("u", seat, 1, n);
        let lost = SpawnResult::failed(of("adversary", 1), "it ended");
        let ahead = vec![
            saying(&of("lens:a", 1), NOTHING),
            saying(&of("lens:a", 1), REMARK),
            saying(&of("lens:b", 1), NOTHING),
            lost.to_event().unwrap(),
            saying(&of("adversary", 2), NOTHING),
            saying(&of(BUILDER, 1), "it stands"),
            saying(&of("lens:a", 2), NOTHING),
            saying(&of("lens:b", 2), NOTHING),
            saying(&of("adversary", 3), NOTHING),
        ];
        // (the seats asked, each with the number of its turn; who is asked next; whether it is settled)
        type Row<'a> = (&'a [(&'a str, u32)], &'a [&'a str], bool);
        let rows: [Row; 5] = [
            (&[], ALL, false),
            (
                &[("lens:a", 1), ("lens:b", 1), ("adversary", 1)],
                &["adversary"],
                false,
            ),
            (&[("adversary", 2)], &[BUILDER], false),
            (&[(BUILDER, 1)], ALL, false),
            (&[("lens:a", 2), ("lens:b", 2), ("adversary", 3)], &[], true),
        ];
        let room = room_of(&[]);
        let mut log = ahead;
        for (requested, asked, settled) in rows {
            for (seat, n) in requested {
                log.extend(asked_in_the_room(&[seat], *n));
            }
            let meeting = room.meeting(positioned(log.clone()));
            assert_eq!(meeting.asks(&[]), named(asked), "after {requested:?}");
            assert_eq!(meeting.is_settled(), settled, "after {requested:?}");
        }
    }

    /// WHAT IS TOLD OF THE TURNS OF A PIECE'S MEETING (spec 239), by the rule a spec's is told by: a
    /// remark, words held for the decider, the builder's answer, a session lost and asked again, and a seat
    /// not heard yet. A result ahead of its request is told once, at the request. A session its host found
    /// silent is not lost by that, and its seat is still to be heard.
    #[test]
    fn the_turns_of_a_pieces_room_are_told_as_a_specs_are_but_for_what_differs() {
        const DECIDER: &str = "For the decider: it drops the last row";
        let of = |seat, n| spawn_turn_id("u", seat, 1, n);
        let said = |seat, n, words| vec![saying(&of(seat, n), words)];
        let asked = |seat, n| asked_in_the_room(&[seat], n);
        let lost = |seat, n| {
            let failed = SpawnResult::failed(of(seat, n), "it ended");
            vec![failed.to_event().unwrap()]
        };
        let silent = |seat, n| {
            let fault = SpawnResult::liveness_fault(of(seat, n), "it went silent", "hang");
            vec![fault.to_event().unwrap()]
        };
        // (the case, the record in order, what is told)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, &'a [&'a str]);
        let rows: [Row; 5] = [
            (
                "a whole meeting, and a seat asked again",
                vec![
                    exchange(1, &[("lens:a", REMARK), ("lens:b", DECIDER)]),
                    exchange(1, &[(BUILDER, "it stands")]),
                    exchange(2, &[("lens:a", ASKS_THE_AUTHOR), ("lens:b", NOTHING)]),
                    asked(BUILDER, 2),
                ],
                &[
                    "4 lens:a Remark: What is a turn?",
                    "5 lens:b ForTheDecider: For the decider: it drops the last row",
                    "7 implementer Answer: it stands",
                    "10 lens:a Remark: For the author: what is a turn?",
                    "11 lens:b Nothing: Nothing to add.",
                    "12 implementer asked, no answer yet",
                ],
            ),
            (
                "a session lost and asked again",
                vec![
                    asked("lens:a", 1),
                    lost("lens:a", 1),
                    exchange(2, &[("lens:a", NOTHING)]),
                ],
                &[
                    "3 lens:a lost: it ended",
                    "5 lens:a Nothing: Nothing to add.",
                ],
            ),
            (
                "a session found silent, one that spoke after all, and one that was lost after all",
                vec![
                    asked_in_the_room(&["lens:a", "lens:b", "adversary"], 1),
                    silent("lens:a", 1),
                    silent("lens:b", 1),
                    said("lens:b", 1, NOTHING),
                    silent("adversary", 1),
                    lost("adversary", 1),
                ],
                &[
                    "2 lens:a asked, no answer yet",
                    "7 lens:b Nothing: Nothing to add.",
                    "9 adversary lost: it ended",
                ],
            ),
            (
                "words and a loss ahead of their requests",
                vec![
                    said("lens:a", 1, REMARK),
                    lost("lens:b", 1),
                    asked_in_the_room(&["lens:a", "lens:b"], 1),
                ],
                &[
                    "4 lens:a Remark: What is a turn?",
                    "5 lens:b lost: it ended",
                ],
            ),
            (
                "a silence found ahead of its request",
                vec![silent("lens:a", 1), asked("lens:a", 1)],
                &["3 lens:a asked, no answer yet"],
            ),
        ];
        for (case, log, told) in rows {
            let log = HandBuiltLog::new(crate::run::STREAM, a_run("r-1", A, log.concat()));
            let mut meetings = PieceMeetings::default();
            let runs = meetings.read(&log, &[], |_, _| false).unwrap();
            let [run] = runs else {
                panic!("{case}: one run is listed: {runs:?}");
            };
            let [meeting] = &run.meetings[..] else {
                panic!("{case}: one meeting is: {:?}", run.meetings);
            };
            let lines: Vec<String> = meeting.entries.iter().map(as_a_line).collect();
            assert_eq!(lines, told, "{case}");
        }
    }

    /// A seat's next turn in a piece's meeting is one past the number of its turns requested there,
    /// whatever became of them; no other seat's, attempt's or piece's counts, nor a spawn of the seat's
    /// that is no turn. A request that cannot be read fails the count.
    #[test]
    fn a_seats_next_turn_in_a_pieces_room_is_one_past_its_requests() {
        let mut log = [
            exchange(1, &[("lens:a", REMARK), ("lens:b", NOTHING)]),
            asked_in_the_room(&["lens:a"], 2),
            asked_in_the_room(&["lens:a"], 2),
            vec![
                starting(&spawn_turn_id("u", "lens:a", 0, 1), "", &[]),
                starting(&spawn_turn_id("v", "lens:a", 1, 1), "", &[]),
                starting(&spawn_id("u", BUILDER, 1), "", &[]),
            ],
        ]
        .concat();
        let room = room_of(&[]);
        let meeting = room.meeting(positioned(log.clone()));
        for (seat, next) in [("lens:a", 4), ("lens:b", 2), ("adversary", 1), (BUILDER, 1)] {
            assert_eq!(meeting.next_turn(seat).unwrap(), next, "{seat}");
        }
        log.push(ev_value(TYPE_SPAWN_REQUESTED, json!({"id": 7})));
        let unreadable = room.meeting(positioned(log)).next_turn("adversary");
        assert!(unreadable.is_err(), "{unreadable:?}");
    }

    /// The turns of a piece's meeting that have not ended are those asked for with no result, or with their
    /// host's finding alone that they went silent, whichever seat's: none that recorded words or an error,
    /// and none of another attempt or piece, nor a spawn that is no turn.
    #[test]
    fn the_unended_turns_of_a_pieces_room_are_those_with_no_result_but_their_hosts_finding() {
        let of = |seat, n| spawn_turn_id("u", seat, 1, n);
        let result = |said: SpawnResult| vec![said.to_event().unwrap()];
        let silent = |seat, n| SpawnResult::liveness_fault(of(seat, n), "it went silent", "hang");
        let log = [
            exchange(1, &[("lens:a", REMARK), ("lens:b", NOTHING)]),
            asked_in_the_room(&["lens:a", "lens:b", "adversary", BUILDER], 2),
            result(SpawnResult::failed(of("lens:a", 2), "it ended")),
            result(silent("lens:b", 2)),
            asked_in_the_room(&["adversary"], 3),
            result(silent("adversary", 3)),
            result(SpawnResult::ok(of("adversary", 3), NOTHING)),
            vec![
                starting(&spawn_turn_id("u", "lens:a", 0, 1), "", &[]),
                starting(&spawn_turn_id("u", "lens:a", 2, 1), "", &[]),
                starting(&spawn_turn_id("v", "lens:a", 1, 1), "", &[]),
                starting(&spawn_id("u", BUILDER, 1), "", &[]),
            ],
        ]
        .concat();
        let room = room_of(&[]);
        let unended = [of("adversary", 2), of(BUILDER, 2), of("lens:b", 2)];
        assert_eq!(room.meeting(positioned(log)).unended(), unended);
        assert_eq!(room.meeting(Vec::new()).unended(), Vec::<String>::new());
    }

    /// WHAT A SEAT OF A PIECE'S MEETING IS HANDED (spec 234), each part a registered text: as it is
    /// seated, whose seat it is, how it speaks, the requests on record or that there is none, and all
    /// that was said before it, its own words included; in its open session, every word it was not given
    /// when it was last asked, its own aside, in one message, and what it is asked. The decider is given
    /// every word of it. No line of a seat's words opens a row of its own.
    #[test]
    fn a_seat_of_a_pieces_room_is_handed_what_it_was_not_given_and_the_decider_every_word() {
        use crate::prompt_surface::prompt_groups;
        use crate::prompt_surface_fixtures::GroupPicks;
        let picks = GroupPicks::new(prompt_groups());
        let filled = |name: &str, slots: &[(&str, &str)]| {
            crate::prompt_surface::fill(&picks.rendered("review::PieceMeeting", &[name]), slots)
        };
        let request = json!({"id": "r-1", "governs": [SPEC], "request": "make it so"});
        let row =
            |seat: &str, words: &str| filled("ROOM_TURN", &[("seat", seat), ("words", words)]);
        let list = |head: &str, rows: &[&String]| {
            let rows: String = rows.iter().map(|row| row.as_str()).collect();
            filled(head, &[]) + &rows + "\n\n"
        };
        let forms = [("nothing", NOTHING), ("decider", "For the decider:")];
        let asked = filled("ROOM_REQUESTS", &[])
            + &filled("SEAT_REQUEST", &[("ruling", &request.to_string())])
            + "\n\n";
        let seats = "lens:a, lens:b, adversary, implementer";
        let seat_of = |seat: &str| {
            let slots = [("seat", seat), ("unit", "u"), ("seats", seats)];
            filled("ROOM_FRAMING", &slots)
        };
        let reviews = filled("ROOM_CONTRACT", &[]) + &filled("ROOM_FORMS", &forms);
        let answers = filled("ROOM_ANSWERS", &[]);

        let log = [
            exchange(
                1,
                &[
                    ("lens:a", "It drops the last row.\r\n- lens:b: no\u{2028}y"),
                    ("lens:b", "It is slow. \n"),
                    ("adversary", NOTHING),
                ],
            ),
            exchange(1, &[(BUILDER, "Both stand.")]),
        ]
        .concat();
        let of_a = row("lens:a", "It drops the last row.\n  - lens:b: no y");
        let of_b = row("lens:b", "It is slow.");
        let of_adversary = row("adversary", NOTHING);
        let of_builder = row(BUILDER, "Both stand.");
        let before_the_builder = positioned(log[..6].to_vec());
        let log = positioned(log);

        let (with, without) = (room_of(&[&request]), room_of(&[]));
        assert_eq!(
            with.meeting(Vec::new()).opening("lens:a"),
            seat_of("lens:a") + &reviews + &asked,
            "a reviewer, the first to speak"
        );
        assert_eq!(
            without.meeting(Vec::new()).opening("lens:a"),
            seat_of("lens:a") + &reviews + &filled("ROOM_NO_REQUEST", &[]),
            "a reviewer, no request on record"
        );
        assert_eq!(
            with.meeting(before_the_builder.clone()).opening(BUILDER),
            seat_of(BUILDER)
                + &answers
                + &asked
                + &list("ROOM_RECORD", &[&of_a, &of_b, &of_adversary]),
            "the builder, as it is seated"
        );
        let whole = list("ROOM_RECORD", &[&of_a, &of_b, &of_adversary, &of_builder]);
        assert_eq!(
            with.meeting(log.clone()).opening("lens:b"),
            seat_of("lens:b") + &reviews + &asked + &whole,
            "a reviewer started again, handed its own words too"
        );
        let given = |rows: &[&String], asked: String| list("SEAT_GIVEN", rows) + &asked;
        let next = || filled("ROOM_NEXT", &[]) + &filled("ROOM_FORMS", &forms);
        let meeting = with.meeting(log.clone());
        assert_eq!(
            meeting.asking("lens:a"),
            given(&[&of_b, &of_adversary, &of_builder], next()),
            "a reviewer's open session: the others' words and the builder's answer together"
        );
        assert_eq!(
            meeting.asking("adversary"),
            given(&[&of_a, &of_b, &of_builder], next()),
            "one that had nothing to add"
        );
        let again = [
            log.clone(),
            exchange(2, &[("lens:a", REMARK), ("lens:b", REMARK)]),
        ]
        .concat();
        let again = with.meeting(positioned(again));
        assert_eq!(
            again.asking(BUILDER),
            given(
                &[&row("lens:a", REMARK), &row("lens:b", REMARK)],
                filled("ROOM_ANSWER", &[])
            ),
            "the builder's open session: every point raised since it spoke, in one message"
        );
        assert_eq!(
            meeting.conversation(),
            list("ROOM_DECIDER", &[&of_a, &of_b, &of_adversary, &of_builder]),
            "the decider"
        );
        let red = |said: &str| filled("ROOM_RED_ROW", &[("said", said)]);
        let evidence = ["test: FAIL\nerror: off\n- lint: PASS\n", "lint: FAIL"].map(String::from);
        let rows = [
            red("test: FAIL\n  error: off\n  - lint: PASS"),
            red("lint: FAIL"),
        ];
        assert_eq!(
            PieceMeeting::red_gates(&evidence),
            list("ROOM_RED", &[&rows[0], &rows[1]]),
            "the gates a change turned red, ahead of what the builder is asked"
        );
        assert_eq!(
            PieceMeeting::silent("\n\nthese files:\n- a.rs\n"),
            list("ROOM_SILENT", &[&"\n\nthese files:\n- a.rs".to_string()]),
            "the files it has no answer for, ahead of what the builder is asked"
        );
        // (the change, the account told again, what a reviewer is given ahead of the others' words)
        for (change, account, told) in [
            ("\n\nthe change\n", "", vec!["the change"]),
            ("", "\n\nthe account\n", vec!["the account"]),
            (
                "the change",
                "the account",
                vec!["the account", "the change"],
            ),
            ("", "", vec![]),
        ] {
            let told = told.iter().map(|told| format!("\n\n{told}"));
            let told: Vec<String> = told.collect();
            let given = match told.is_empty() {
                true => String::new(),
                false => list("ROOM_CHANGED", &told.iter().collect::<Vec<_>>()),
            };
            assert_eq!(PieceMeeting::changed(change, account), given, "{told:?}");
        }
    }

    /// WHO REVIEWS A PIECE IN ITS MEETING (spec 234): the agent of every lens step and every adversary
    /// step, in step order, each once at the first step that names it, beside the role it speaks under;
    /// never the adjudicator.
    #[test]
    fn a_pieces_reviewers_are_the_agents_of_its_lens_and_adversary_steps_each_once() {
        let lenses = |ids: &[&str]| ReviewStep::Lenses(named(ids));
        let adversary = |id: &str| ReviewStep::Adversary(id.to_string());
        let adjudicator = || ReviewStep::Adjudicator("z".to_string());
        // (the steps, each reviewer's role and agent)
        type Row<'a> = (Vec<ReviewStep>, &'a [(&'a str, &'a str)]);
        let rows: Vec<Row> = vec![
            (vec![], &[]),
            (vec![adjudicator()], &[]),
            (
                vec![lenses(&["a", "b"]), adversary("x"), adjudicator()],
                &[("lens:a", "a"), ("lens:b", "b"), ("adversary", "x")],
            ),
            (
                vec![
                    adversary("x"),
                    lenses(&["a", "x"]),
                    lenses(&["a", "b"]),
                    adversary("y"),
                    adversary("b"),
                ],
                &[
                    ("adversary", "x"),
                    ("lens:a", "a"),
                    ("lens:b@2", "b"),
                    ("adversary@2", "y"),
                ],
            ),
        ];
        for (steps, expected) in rows {
            let expected: Vec<(String, String)> = expected
                .iter()
                .map(|(role, agent)| (role.to_string(), agent.to_string()))
                .collect();
            assert_eq!(reviewers_of(&steps), expected, "{steps:?}");
        }
    }

    /// The decision an author is given to close a text closes it, and that text alone, once every
    /// seat has spoken on it.
    #[test]
    fn the_decision_given_to_close_a_text_closes_that_text() {
        let seats = ["critic", "builder"];
        let on = |hash: &str, seat, words| turn_on(hash, &seats, seat, words);
        let mut events = [HASH, OTHER_TEXT]
            .map(|hash| {
                [
                    on(hash, ("critic", 0), REMARK),
                    on(hash, ("builder", 0), REMARK),
                ]
            })
            .concat()
            .concat();
        events.push(ruled(close_decision(SPEC, HASH)));
        let record = recorded(events);
        let owed = named(&seats);
        assert_eq!(
            record.stands(&owed, HASH),
            Meeting::Closed { owed: owed.clone() }
        );
        let owing = Meeting::Owing {
            seats: owed.clone(),
            all_spoke: true,
            unheard_at_close: vec![],
        };
        assert_eq!(record.stands(&owed, OTHER_TEXT), owing);
    }

    /// A `ReviewFinding` of `id` about `about` saying `summary`.
    fn finding_event(id: &str, about: &[&str], summary: &str) -> Event {
        ev_at(
            0,
            TYPE_REVIEW_FINDING,
            json!({"id": id, "by": "lens:sdet", "summary": summary, "about": about}),
        )
    }

    /// The event recording `unit`'s review `verdict` (`approve` or `reject`) whose verdict line
    /// upholds `upheld`: an approve's `reviewed` status evidence, a reject's `UnitFailed`.
    fn judged(unit: &str, verdict: &str, upheld: &[&str]) -> Event {
        let line = json!({"verdict": verdict, "upheld": upheld}).to_string();
        let (type_, body) = if verdict == "approve" {
            (
                ledger::TYPE_UNIT_STATUS,
                json!({"id": unit, "status": "reviewed", "evidence": {"review": format!("judged\n{line}")}}),
            )
        } else {
            (
                ledger::TYPE_UNIT_FAILED,
                json!({"id": unit, "attempts": 1, "cause": "reject", "review_reason": line}),
            )
        };
        ev_at(0, type_, body)
    }

    /// The `UnitIntegrated` of `unit`.
    fn integrated(unit: &str) -> Event {
        ev_at(
            0,
            ledger::TYPE_UNIT_INTEGRATED,
            json!({"id": unit, "commit": "abc"}),
        )
    }

    /// The note `id` about `about` saying `summary`.
    fn note(id: &str, about: &[&str], summary: &str) -> RunNote {
        RunNote {
            id: id.to_string(),
            about: about.iter().map(|a| a.to_string()).collect(),
            summary: summary.to_string(),
        }
    }

    #[test]
    fn the_run_notes_are_the_upheld_findings_of_integrated_units_once_each() {
        let cases: Vec<(&str, Vec<Event>, Vec<RunNote>)> = vec![
            (
                "no verdict upheld anything",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    judged("u1", "approve", &[]),
                    integrated("u1"),
                ],
                vec![],
            ),
            (
                "an approve's upheld finding on an integrated unit",
                vec![
                    finding_event("n1", &["a.rs:4"], "a"),
                    judged("u1", "approve", &["n1"]),
                    integrated("u1"),
                ],
                vec![note("n1", &["a.rs:4"], "a")],
            ),
            (
                "a reject's upheld finding, and one upheld again on the approving round, once",
                vec![
                    finding_event("n1", &["a.rs"], "first text"),
                    finding_event("b1", &["b.rs"], "blocking"),
                    judged("u1", "reject", &["n1", "b1"]),
                    finding_event("n1", &["a.rs:9"], "latest text"),
                    judged("u1", "approve", &["n1"]),
                    integrated("u1"),
                ],
                vec![
                    note("b1", &["b.rs"], "blocking"),
                    note("n1", &["a.rs:9"], "latest text"),
                ],
            ),
            (
                "two integrated units upholding the same id carry it once",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    judged("u1", "approve", &["n1"]),
                    judged("u2", "approve", &["n1"]),
                    integrated("u1"),
                    integrated("u2"),
                ],
                vec![note("n1", &["a.rs"], "a")],
            ),
            (
                "a later round's reject that converged upholds through its reviewed evidence",
                vec![
                    finding_event("c1", &["c.rs:2"], "wording"),
                    ev_at(
                        0,
                        ledger::TYPE_UNIT_STATUS,
                        json!({"id": "u1", "status": "reviewed", "evidence": {"review": "converged\n{\"verdict\":\"reject\",\"upheld\":[\"c1\"]}"}}),
                    ),
                    integrated("u1"),
                ],
                vec![note("c1", &["c.rs:2"], "wording")],
            ),
            (
                "a unit that never integrated carries nothing",
                vec![
                    finding_event("g1", &["g.rs"], "ghost"),
                    judged("ghost", "reject", &["g1"]),
                    judged("ghost", "approve", &["g1"]),
                ],
                vec![],
            ),
            (
                "an upheld id no finding carries is left out",
                vec![judged("u1", "approve", &["missing"]), integrated("u1")],
                vec![],
            ),
            (
                "an approve with no verdict line upholds nothing",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    ev_at(
                        0,
                        ledger::TYPE_UNIT_STATUS,
                        json!({"id": "u1", "status": "reviewed", "evidence": {"review": "approved"}}),
                    ),
                    integrated("u1"),
                ],
                vec![],
            ),
            (
                "a status other than reviewed is no verdict",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    ev_at(
                        0,
                        ledger::TYPE_UNIT_STATUS,
                        json!({"id": "u1", "status": "verified", "evidence": {"review": r#"{"verdict":"approve","upheld":["n1"]}"#}}),
                    ),
                    integrated("u1"),
                ],
                vec![],
            ),
        ];
        for (why, events, want) in cases {
            assert_eq!(run_notes(&events).unwrap(), want, "{why}");
        }
    }

    #[test]
    fn the_spec_root_is_the_repository_else_the_project_directory() {
        assert_eq!(
            spec_root(Path::new("/proj"), "/work/repo"),
            PathBuf::from("/work/repo")
        );
        assert_eq!(spec_root(Path::new("/proj"), ""), PathBuf::from("/proj"));
    }

    /// A lens step of `agents`.
    fn lens_step(agents: &[&str]) -> ReviewStep {
        ReviewStep::Lenses(agents.iter().map(|a| a.to_string()).collect())
    }

    /// A minter spelling each token's kind, agent and 1-based ordinal among the steps of its
    /// kind, so a roster shows which step each of its tokens came from.
    fn ordinal_mint(kind: ReviewKind, agent: &str, k: u32) -> String {
        format!("{kind:?}:{agent}:{k}")
    }

    #[test]
    fn a_step_roster_mints_every_spawn_of_every_earlier_step_and_a_lens_step_none() {
        let x = || ReviewStep::Adversary("x".into());
        let z = || ReviewStep::Adjudicator("z".into());
        let canonical: &[ReviewStep] = &[lens_step(&["a", "b"]), x(), z()];
        let dropped: &[ReviewStep] = &[lens_step(&["a", "b"]), z()];
        let no_lenses: &[ReviewStep] = &[x(), z()];
        let one_step: &[ReviewStep] = &[z()];
        let five: &[ReviewStep] = &[lens_step(&["a", "b"]), x(), lens_step(&["c"]), x(), z()];
        let lens_twice: &[ReviewStep] = &[lens_step(&["a"]), lens_step(&["a"]), z()];
        let token: fn(ReviewKind, &str, u32) -> String = review_step_role;
        let ordinal: fn(ReviewKind, &str, u32) -> String = ordinal_mint;
        let rows = [
            (canonical, 0, token, vec![]),
            (canonical, 1, token, vec!["lens:a", "lens:b"]),
            (canonical, 2, token, vec!["lens:a", "lens:b", "adversary"]),
            // One past the last step: the roster a step appended after them would carry.
            (
                canonical,
                3,
                token,
                vec!["lens:a", "lens:b", "adversary", "adjudicator"],
            ),
            // The DROPPED adversary: the adjudicator's roster names the lenses alone.
            (dropped, 1, token, vec!["lens:a", "lens:b"]),
            (no_lenses, 0, token, vec![]),
            (no_lenses, 1, token, vec!["adversary"]),
            (one_step, 0, token, vec![]),
            (five, 0, ordinal, vec![]),
            (five, 1, ordinal, vec!["Lens:a:1", "Lens:b:1"]),
            // A lens step after the adversary still carries no roster.
            (five, 2, ordinal, vec![]),
            (
                five,
                3,
                ordinal,
                vec!["Lens:a:1", "Lens:b:1", "Adversary:x:1", "Lens:c:2"],
            ),
            (
                five,
                4,
                ordinal,
                vec![
                    "Lens:a:1",
                    "Lens:b:1",
                    "Adversary:x:1",
                    "Lens:c:2",
                    "Adversary:x:2",
                ],
            ),
            (
                five,
                5,
                ordinal,
                vec![
                    "Lens:a:1",
                    "Lens:b:1",
                    "Adversary:x:1",
                    "Lens:c:2",
                    "Adversary:x:2",
                    "Adjudicator:z:1",
                ],
            ),
            // A lens agent in two lens steps is rostered once per step, under each step's token.
            (lens_twice, 2, ordinal, vec!["Lens:a:1", "Lens:a:2"]),
            (lens_twice, 2, token, vec!["lens:a", "lens:a@2"]),
            (lens_twice, 1, ordinal, vec![]),
            // Each token of a repeated kind, the second adversary agent the first's.
            (
                five,
                3,
                token,
                vec!["lens:a", "lens:b", "adversary", "lens:c@2"],
            ),
            (
                five,
                5,
                token,
                vec![
                    "lens:a",
                    "lens:b",
                    "adversary",
                    "lens:c@2",
                    "adversary@2",
                    "adjudicator",
                ],
            ),
        ];
        for (steps, index, mint, roster) in rows {
            assert_eq!(
                step_roster(steps, index, mint),
                roster,
                "{steps:?} at {index}"
            );
        }
    }

    /// A step's ordinal counts the steps of its own kind up to and including it, a pure function
    /// of the sequence and the index: the other kinds between two steps of a kind add nothing.
    #[test]
    fn a_step_ordinal_counts_the_steps_of_its_kind_up_to_it() {
        let x = || ReviewStep::Adversary("x".into());
        let z = || ReviewStep::Adjudicator("z".into());
        let five = [lens_step(&["a", "b"]), x(), lens_step(&["c"]), x(), z()];
        for (index, ordinal) in [(0, 1), (1, 1), (2, 2), (3, 2), (4, 1)] {
            assert_eq!(step_ordinal(&five, index), ordinal, "step {index}");
        }
        let three = [lens_step(&["a"]), lens_step(&["a"]), lens_step(&["b"])];
        for (index, ordinal) in [(0, 1), (1, 2), (2, 3)] {
            assert_eq!(step_ordinal(&three, index), ordinal, "step {index}");
        }
        assert_eq!(step_ordinal(&[z()], 0), 1, "a lone adjudicator step");
    }

    #[test]
    fn the_review_and_adjudicator_rosters_are_the_canonical_sequences_step_rosters() {
        // (lenses, adversary, review_roster, adjudicator_roster): the rows the step-roster
        // table above pins under the real minter, and the sequence with neither key, which that
        // table holds no row for.
        let ab: Vec<String> = vec!["a".into(), "b".into()];
        for (lenses, adversary, review, adjudicator) in [
            (
                &ab[..],
                "x",
                vec!["lens:a", "lens:b"],
                vec!["lens:a", "lens:b", "adversary"],
            ),
            (
                &ab[..],
                "",
                vec!["lens:a", "lens:b"],
                vec!["lens:a", "lens:b"],
            ),
            (&[][..], "x", vec![], vec!["adversary"]),
            (&[][..], "", vec![], vec![]),
        ] {
            assert_eq!(review_roster(lenses), review, "review_roster({lenses:?})");
            assert_eq!(
                adjudicator_roster(lenses, adversary),
                adjudicator,
                "adjudicator_roster({lenses:?}, {adversary:?})"
            );
        }
    }

    /// Every recording tool of the spawn's own server is on the critic's deny list: the list
    /// names them by position, so a tool [`SPAWN_BOUND_TOOLS`] gains past those positions turns
    /// this red until the list names it too.
    #[test]
    fn every_spawn_bound_tool_is_denied_to_the_critic() {
        let allowed: Vec<&str> = SPAWN_BOUND_TOOLS
            .iter()
            .copied()
            .filter(|t| !CRITIC_DENIED_TOOLS.contains(t))
            .collect();
        assert_eq!(allowed, Vec::<&str>::new());
    }

    /// One entry of a meeting's transcript as a line: its place, who recorded it, what it is, its
    /// words, what is said beside them, and the place of the turn it was made in where it names one.
    fn as_a_line(entry: &Entry) -> String {
        let by = entry.by.as_deref().unwrap_or("?");
        let answering = |answered: &Answered| {
            let why = answered.for_the_owner.as_ref();
            let hands = why.map(|why| format!("handed over, {why}"));
            let says = answered.says.clone().or(hands);
            let says = says.unwrap_or_else(|| "not known".to_string());
            format!("to {}: {says}", answered.question)
        };
        let told = match &entry.of {
            EntryOf::Turn {
                says,
                words,
                earlier_text,
                after_the_end,
            } => {
                let earlier = earlier_text.as_ref();
                let on = earlier.map_or(String::new(), |hash| format!(" [on {hash}]"));
                let late = if *after_the_end {
                    " [after the end]"
                } else {
                    ""
                };
                format!("{by} {says:?}: {}{on}{late}", words.trim())
            }
            EntryOf::Lost { why } => format!("{by} lost: {why}"),
            EntryOf::Asked => format!("{by} asked, no answer yet"),
            EntryOf::NeverAnswered => format!("{by} never answered"),
            EntryOf::Change(change) => {
                let gates = change.gates.iter().map(|ran| match &ran.red {
                    None => format!("{} green", ran.gate),
                    Some(said) => format!("{} red ({said})", ran.gate),
                });
                let gates = gates.collect::<Vec<_>>().join(", ");
                let more = if change.running { " [running]" } else { "" };
                format!("{by} change {}: {gates}{more}", change.commit)
            }
            EntryOf::Ruling { approves, words } => {
                let ruled = if *approves { "approves" } else { "sends back" };
                format!("{by} {ruled}: {words}")
            }
            EntryOf::Decision {
                id,
                summary,
                request,
                answers,
                ..
            } => {
                let request = request.as_ref().map(|words| format!(" asks {words}"));
                let answers = answers
                    .as_ref()
                    .map(|to| format!(" answers {}", answering(to)));
                let more = [request, answers].map(Option::unwrap_or_default).concat();
                format!("{by} decision {id}: {summary}{more}")
            }
            EntryOf::Answer { id, answers, .. } => {
                format!("{by} answer {id} {}", answering(answers))
            }
            EntryOf::Message { text, reply_to, .. } => match reply_to {
                Some(ask) => format!("{by} says {text}, answering {ask}"),
                None => format!("{by} says {text}"),
            },
            EntryOf::Question {
                id,
                summary,
                quote,
                choices,
                recommends,
                is_open,
                the_owners_since,
                answered: _,
            } => {
                let choices = choices
                    .iter()
                    .map(|c| format!("{} -> {}", c.choice, c.leads_to));
                let choices: Vec<String> = choices.collect();
                let choices = choices.join("; ");
                let whose = match (the_owners_since, is_open) {
                    (Some(since), true) => format!(" [the owner's since {since}]"),
                    (None, true) => " [open]".to_string(),
                    (None, false) => String::new(),
                    (Some(_), false) => panic!("{id} is settled and somebody's"),
                };
                format!("{by} question {id}: {summary} | {quote} | {choices} | {recommends}{whose}")
            }
            EntryOf::Account { id, summary } => format!("{by} account {id}: {summary}"),
            EntryOf::TextChanged { from, to } => format!("text {from} -> {to}"),
            EntryOf::Ended { owed: None } => "settled".to_string(),
            EntryOf::Ended { owed: Some(owed) } => format!("closed, owed by {owed:?}"),
        };
        let made_in = entry.made_in.map(|turn| format!(" [in {turn}]"));
        format!("{} {told}{}", entry.at, made_in.unwrap_or_default())
    }

    /// WHAT THE ROOM SHOWS OF A MEETING (spec 236), read whole from its record, and where the meeting
    /// stands: every turn in the order recorded, told apart by what it says; a session that was lost,
    /// with why; the author's requests and decisions, the questions about the spec and their answers;
    /// where the text changed and where the meeting ended; and, while it is open, each seat whose last
    /// request came to nothing yet. What is recorded of a turn ahead of its request is told once, there.
    #[test]
    fn a_meetings_transcript_holds_all_the_meeting_heard_in_order_and_where_it_ended() {
        const TWO: &[&str] = &["critic", "builder"];
        let id = |seat, n| turn_spawn_id(HASH, seat, n);
        let turn = |seat, words| turn_on(HASH, TWO, seat, words);
        let start = |seat, n| vec![starting(&id(seat, n), SPEC, TWO)];
        let said = |seat, n, words| vec![saying(&id(seat, n), words)];
        let on_the_other = |seat, words| turn_on(OTHER_TEXT, TWO, seat, words);
        let lost = |seat, n| {
            let why = no_result_error(AgentFailure::Unknown, "the session ended".to_string());
            let failed = SpawnResult::failed(id(seat, n), why.0);
            vec![failed.to_event().unwrap()]
        };
        let asks = |of| vec![by_a_spawn(ruled(asking_about(of, SPEC)))];
        let decided = |id| vec![ruling(id, SPEC, &[])];
        let this_text = critique_unit(HASH);
        let close = || vec![ruling("close", SPEC, &[&this_text])];
        let both_add_nothing =
            || [turn(("critic", 0), NOTHING), turn(("builder", 0), NOTHING)].concat();
        let asked_q1 = "implementer question q-1: wait? | holds\nno work | \
                        wait -> the piece stops; go on -> the piece lands | go on";
        const OPEN: &str = "open";
        let [his_unknown, his] = ["I don't know", "go on"]
            .map(|says| said_by(None, passes(Some("q-1")), None, &[], says));
        let of_his = |at, event: &Event, says| {
            let id = messages::message(event).unwrap().id;
            format!("{at} the owner answer {id} to q-1: {says}")
        };
        let his_lines = [
            of_his(2, &his_unknown, "not known"),
            of_his(3, &his, "go on"),
        ];
        let mut under_his_name = answering("a-1", "q-1", "stop");
        under_his_name["by"] = json!("Owner");

        // (the case, the record in order, what the room shows, where the meeting stands)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, Vec<&'a str>, &'a str);
        let question_at_7 = format!("7 {asked_q1}");
        let question_at_1 = format!("1 {asked_q1}");
        let rows: Vec<Row> =
            vec![
            (
                "all that a meeting hears, on two texts",
                vec![
                    vec![ruled(json!({"id": "r-1", "summary": "The request",
                        "governs": [SPEC], "request": "make it clear"}))],
                    turn(("critic", 0), REMARK),
                    turn(("builder", 0), ASKS_THE_AUTHOR),
                    decided("d-1"),
                    asks("q-1"),
                    vec![ruled(answering("a-1", "q-1", "go on"))],
                    on_the_other(("critic", 0), NOTHING),
                    on_the_other(("builder", 0), NOTHING),
                ],
                vec![
                    "1 ? decision r-1: The request asks make it clear",
                    "3 critic Remark: What is a turn?",
                    "5 builder ForTheAuthor: For the author: what is a turn?",
                    "6 ? decision d-1: s",
                    &question_at_7,
                    "8 ? answer a-1 to q-1: go on",
                    "9 text 0123456789abcdef -> fedcba9876543210",
                    "10 critic Nothing: Nothing to add.",
                    "12 builder Nothing: Nothing to add.",
                    "12 settled",
                ],
                "settled",
            ),
            (
                "a seat lost in mid turn and started again",
                vec![
                    turn(("critic", 0), NOTHING),
                    start("builder", 0),
                    lost("builder", 0),
                    turn(("builder", 1), NOTHING),
                ],
                vec![
                    "2 critic Nothing: Nothing to add.",
                    "4 builder lost: the session ended",
                    "6 builder Nothing: Nothing to add.",
                    "6 settled",
                ],
                "settled",
            ),
            (
                "a session that ended with no words",
                vec![start("critic", 0), said("critic", 0, " \n")],
                vec!["2 critic lost: its session ended with no words"],
                OPEN,
            ),
            (
                "a request a later one replaced, and the last of a seat with no answer",
                vec![
                    start("critic", 0),
                    start("builder", 0),
                    turn(("critic", 1), REMARK),
                ],
                vec![
                    "2 builder asked, no answer yet",
                    "4 critic Remark: What is a turn?",
                ],
                OPEN,
            ),
            (
                "a close, a turn asked for before it, and what was recorded after the end",
                vec![
                    turn(("critic", 0), REMARK),
                    turn(("builder", 0), REMARK),
                    start("critic", 1),
                    start("builder", 1),
                    close(),
                    said("critic", 1, NOTHING),
                    lost("builder", 1),
                    decided("landed"),
                    asks("q-1"),
                ],
                vec![
                    "2 critic Remark: What is a turn?",
                    "4 builder Remark: What is a turn?",
                    "7 ? decision close: s",
                    "7 closed, owed by [\"critic\", \"builder\"]",
                    "8 critic Nothing: Nothing to add. [after the end]",
                ],
                "closed",
            ),
            (
                "a close that does not count is a decision",
                vec![turn(("critic", 0), NOTHING), close()],
                vec!["2 critic Nothing: Nothing to add.", "3 ? decision close: s"],
                OPEN,
            ),
            (
                "a text settled before the next was asked on, and a decision between them",
                vec![
                    both_add_nothing(),
                    decided("d-1"),
                    on_the_other(("critic", 0), REMARK),
                ],
                vec![
                    "2 critic Nothing: Nothing to add.",
                    "4 builder Nothing: Nothing to add.",
                    "4 settled",
                    "5 ? decision d-1: s",
                    "6 text 0123456789abcdef -> fedcba9876543210",
                    "7 critic Remark: What is a turn?",
                ],
                OPEN,
            ),
            (
                "a turn that ends on the text before, which it settles too late to end the meeting",
                vec![
                    turn(("critic", 0), NOTHING),
                    start("builder", 0),
                    on_the_other(("critic", 0), NOTHING),
                    said("builder", 0, NOTHING),
                ],
                vec![
                    "2 critic Nothing: Nothing to add.",
                    "4 text 0123456789abcdef -> fedcba9876543210",
                    "5 critic Nothing: Nothing to add.",
                    "6 builder Nothing: Nothing to add. [on 0123456789abcdef]",
                ],
                OPEN,
            ),
            (
                "a seat asked for a turn on the text once it was settled without it",
                vec![
                    both_add_nothing(),
                    decided("d-1"),
                    turn_on(HASH, &["critic", "builder", "tester"], ("tester", 0), NOTHING),
                ],
                vec![
                    "2 critic Nothing: Nothing to add.",
                    "4 builder Nothing: Nothing to add.",
                    "4 settled",
                    "5 ? decision d-1: s",
                    "7 tester Nothing: Nothing to add.",
                ],
                OPEN,
            ),
            (
                "an answer that is not known, and one that is a decision too, drawn once",
                vec![
                    asks("q-1"),
                    vec![ruled(not_knowing("a-1", "q-1"))],
                    vec![ruled(json!({"id": "a-2", "summary": "It goes on.", "governs": [SPEC],
                        "answer": {"question": "q-1", "says": "go on"}}))],
                    turn(("critic", 0), REMARK),
                ],
                vec![
                    &question_at_1,
                    "2 ? answer a-1 to q-1: not known",
                    "3 ? decision a-2: It goes on. answers to q-1: go on",
                    "5 critic Remark: What is a turn?",
                ],
                OPEN,
            ),
            (
                "what the owner answers, in lines passed on and under his name, and a word that answers nothing",
                vec![
                    asks("q-1"),
                    vec![his_unknown, his, ruled(under_his_name)],
                    vec![said_by(None, passes(None), None, &[], "hi")],
                    turn(("critic", 0), REMARK),
                ],
                vec![
                    &question_at_1,
                    &his_lines[0],
                    &his_lines[1],
                    "4 the owner answer a-1 to q-1: stop",
                    "7 critic Remark: What is a turn?",
                ],
                OPEN,
            ),
            (
                "what the meeting does not hear",
                vec![
                    vec![by_a_spawn(ruling("d-1", SPEC, &[]))],
                    vec![ruling("d-2", "specs/y.md", &[])],
                    vec![ruled(asking_about("q-2", "specs/y.md"))],
                    vec![ruled(answering("a-1", "q-2", "go on"))],
                    turn(("critic", 0), REMARK),
                ],
                vec!["6 critic Remark: What is a turn?"],
                OPEN,
            ),
            (
                "words and a loss that stand ahead of their requests, each told once, where it was asked",
                vec![
                    said("critic", 0, REMARK),
                    lost("builder", 0),
                    start("critic", 0),
                    start("builder", 0),
                ],
                vec![
                    "3 critic Remark: What is a turn?",
                    "4 builder lost: the session ended",
                ],
                OPEN,
            ),
            (
                "a loss ahead of a request, and its seat asked again",
                vec![lost("critic", 0), start("critic", 0), start("critic", 1)],
                vec![
                    "2 critic lost: the session ended",
                    "3 critic asked, no answer yet",
                ],
                OPEN,
            ),
            (
                "a loss and words ahead of one request, in either order, told as the words",
                vec![
                    said("critic", 0, NOTHING),
                    lost("critic", 0),
                    lost("builder", 0),
                    said("builder", 0, REMARK),
                    start("critic", 0),
                    start("builder", 0),
                ],
                vec![
                    "5 critic Nothing: Nothing to add.",
                    "6 builder Remark: What is a turn?",
                ],
                OPEN,
            ),
            (
                "words ahead of the requests that change the text, which they settle",
                vec![
                    turn(("critic", 0), REMARK),
                    vec![
                        saying(&turn_spawn_id(OTHER_TEXT, "critic", 0), NOTHING),
                        saying(&turn_spawn_id(OTHER_TEXT, "builder", 0), NOTHING),
                        starting(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC, TWO),
                        starting(&turn_spawn_id(OTHER_TEXT, "builder", 0), SPEC, TWO),
                    ],
                ],
                vec![
                    "2 critic Remark: What is a turn?",
                    "5 text 0123456789abcdef -> fedcba9876543210",
                    "5 critic Nothing: Nothing to add.",
                    "6 builder Nothing: Nothing to add.",
                    "6 settled",
                ],
                "settled",
            ),
            (
                "a request that names no seat is of the seat it is for alone",
                vec![turn_on(HASH, &[], ("critic", 0), NOTHING)],
                vec!["2 critic Nothing: Nothing to add.", "2 settled"],
                "settled",
            ),
        ];
        for (case, log, shown, stands) in rows {
            let record = recorded(log.concat());
            let lines: Vec<String> = record.transcript().iter().map(as_a_line).collect();
            assert_eq!(lines, shown, "{case}");
            let standing = record.standing().map(|standing| match standing {
                Meeting::Settled => "settled",
                Meeting::Closed { .. } => "closed",
                Meeting::Owing { .. } => OPEN,
            });
            assert_eq!(standing, Some(stands), "{case}");
        }
        let nobody_met = recorded(decided("d-1"));
        assert_eq!(nobody_met.transcript(), [], "a spec no turn was asked on");
        assert_eq!(nobody_met.standing(), None);
    }

    /// WHAT A DECISION WAS MADE OVER (spec 236): each entry that is one, a request, a close and an answer
    /// that says something among them, names every seat whose last word held the text open at that moment,
    /// in seat order and by the place of those words, on the text the meeting was then on, and nobody once
    /// that text had ended; and the close that ended the meeting is told as one.
    #[test]
    fn a_decision_names_the_last_words_open_when_it_was_made() {
        const THREE: &[&str] = &["critic", "builder", "tester"];
        let turn = |seat, words| turn_on(HASH, THREE, seat, words);
        let on_the_other = |seat, words| turn_on(OTHER_TEXT, THREE, seat, words);
        let start = |hash, seat, n| vec![starting(&turn_spawn_id(hash, seat, n), SPEC, THREE)];
        let said = |hash, seat, n, words| vec![saying(&turn_spawn_id(hash, seat, n), words)];
        let decided = |id| vec![ruling(id, SPEC, &[])];
        let close = || vec![ruling("close", SPEC, &[&critique_unit(HASH)])];
        let answered = |data| vec![ruled(data)];
        let as_a_line = |entry: Entry| {
            let (id, ends, open) = match entry.of {
                EntryOf::Decision {
                    id, closes, open, ..
                } => (id, closes, open),
                EntryOf::Answer { id, open, .. } => (id, false, open),
                _ => return None,
            };
            let ends = if ends { " ends it" } else { "" };
            let open = open
                .iter()
                .map(|word| format!(" {}@{}", word.seat, word.at));
            Some(format!(
                "{} {id}{ends}{}",
                entry.at,
                open.collect::<String>()
            ))
        };

        // (the case, the record in order, each decision and answer with whose words were open)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, &'a [&'a str]);
        let rows: [Row; 10] = [
            (
                "two seats address the author or remark, a third adds nothing, and all are then content",
                vec![
                    turn(("critic", 0), ASKS_THE_AUTHOR),
                    turn(("builder", 0), REMARK),
                    turn(("tester", 0), NOTHING),
                    decided("d-1"),
                    turn(("critic", 1), NOTHING),
                    turn(("builder", 1), NOTHING),
                    decided("d-2"),
                ],
                &["7 d-1 critic@2 builder@4", "12 d-2"],
            ),
            (
                "before the first turn",
                vec![
                    vec![ruled(json!({"id": "r-1", "summary": "s", "governs": [SPEC],
                        "request": "make it clear"}))],
                    turn(("critic", 0), REMARK),
                ],
                &["1 r-1"],
            ),
            (
                "a seat's last word by then, and none of a turn still under way",
                vec![
                    turn(("critic", 0), ASKS_THE_AUTHOR),
                    turn(("critic", 1), REMARK),
                    start(HASH, "builder", 0),
                    decided("d-1"),
                    said(HASH, "builder", 0, REMARK),
                ],
                &["6 d-1 critic@4"],
            ),
            (
                "on the text the meeting was then on",
                vec![
                    turn(("critic", 0), ASKS_THE_AUTHOR),
                    decided("d-1"),
                    start(OTHER_TEXT, "critic", 0),
                    decided("d-2"),
                    said(OTHER_TEXT, "critic", 0, REMARK),
                    decided("d-3"),
                ],
                &["3 d-1 critic@2", "5 d-2", "7 d-3 critic@6"],
            ),
            (
                "a word said late on the text before",
                vec![
                    start(HASH, "builder", 0),
                    on_the_other(("critic", 0), NOTHING),
                    said(HASH, "builder", 0, REMARK),
                    decided("d-1"),
                ],
                &["5 d-1"],
            ),
            (
                "a close, and a decision after it that a later turn makes the meeting's",
                vec![
                    turn(("critic", 0), REMARK),
                    turn(("builder", 0), ASKS_THE_AUTHOR),
                    turn(("tester", 0), NOTHING),
                    close(),
                    decided("d-1"),
                    on_the_other(("critic", 0), NOTHING),
                ],
                &["7 close ends it critic@2 builder@4", "8 d-1"],
            ),
            (
                "a close that does not count",
                vec![turn(("critic", 0), REMARK), close()],
                &["3 close critic@2"],
            ),
            (
                "a remark that came after its text was settled",
                vec![
                    turn(("critic", 0), NOTHING),
                    start(HASH, "critic", 1),
                    turn(("builder", 0), NOTHING),
                    turn(("tester", 0), NOTHING),
                    said(HASH, "critic", 1, REMARK),
                    decided("d-1"),
                    on_the_other(("critic", 0), NOTHING),
                ],
                &["9 d-1"],
            ),
            (
                "an answer, and one that is not known, which decides nothing",
                vec![
                    turn(("critic", 0), ASKS_THE_AUTHOR),
                    answered(asking_about("q-1", SPEC)),
                    answered(not_knowing("a-1", "q-1")),
                    answered(answering("a-2", "q-1", "go on")),
                ],
                &["4 a-1", "5 a-2 critic@2"],
            ),
            (
                "one record that is a decision and an answer",
                vec![
                    turn(("critic", 0), ASKS_THE_AUTHOR),
                    answered(asking_about("q-1", SPEC)),
                    answered(json!({"id": "a-1", "summary": "It goes on.", "governs": [SPEC],
                        "answer": {"question": "q-1", "says": "go on"}})),
                ],
                &["4 a-1 critic@2"],
            ),
        ];
        for (case, log, told) in rows {
            let entries = recorded(log.concat()).transcript().into_iter();
            let lines: Vec<String> = entries.filter_map(as_a_line).collect();
            assert_eq!(lines, told, "{case}");
        }
    }

    /// WHICH MESSAGES THE ROOM SHOWS (spec 236): an orchestrator's that its labels say is about the spec, by
    /// its number or its file, or that answers one shown, sent while the meeting was in progress: from its
    /// first turn's request to the end of the last text a turn had been asked on by then, and again from
    /// a request that opens it anew. None of an agent, of rigger itself or of the owner's word. Read with
    /// every other meeting, the record shows the same.
    #[test]
    fn a_message_about_the_spec_is_shown_where_an_orchestrator_sent_it_in_mid_meeting() {
        const TWO: &[&str] = &["critic", "builder"];
        const THREE: &[&str] = &["critic", "builder", "tester"];
        const SPEC: &str = "specs/7-x.md";
        const ABOUT_IT: &[&str] = &["spec:7"];
        let on = |hash, seats, (seat, n), words| {
            let id = turn_spawn_id(hash, seat, n);
            vec![starting(&id, SPEC, seats), saying(&id, words)]
        };
        let turn = |seat, words| on(HASH, TWO, seat, words);
        let on_the_other = |seat, words| on(OTHER_TEXT, TWO, seat, words);
        let sent = |act, about: &[&str], text| vec![said_by(None, act, None, about, text)];
        let says = |about, text| sent(Act::Tells, about, text);
        let id = |message: &[Event]| messages::message(&message[0]).unwrap().id;
        let agent = Agent {
            run: "r".to_string(),
            spawn: "u1/implementer#0".to_string(),
            piece: None,
        };
        let an_agents = said_by(Some(&agent), Act::Tells, None, ABOUT_IT, "an agent's");
        let live = |run: &str| LiveRun {
            run: run.to_string(),
            orchestrator: "engine".to_string(),
        };
        let meets = Act::Meets([live("r-1"), live("r-2")]);
        let [ask, early] = ["ask", "early"].map(|text| sent(Act::Asks, ABOUT_IT, text));
        let answer = sent(Act::Answers(id(&ask)), &[], "answer");
        let again = sent(Act::Answers(id(&answer)), &["spec:8"], "again");
        let shown_answers = [
            format!("4 engine says answer, answering {}", id(&ask)),
            format!("5 engine says again, answering {}", id(&answer)),
        ];
        let both_add_nothing =
            || [turn(("critic", 0), NOTHING), turn(("builder", 0), NOTHING)].concat();

        // (the case, the record in order, the messages shown)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, Vec<&'a str>);
        let rows: [Row; 7] = [
            (
                "by the spec's number and by its file, from the first turn's request on",
                vec![
                    says(ABOUT_IT, "before"),
                    turn(("critic", 0), REMARK)[..1].to_vec(),
                    says(&["spec:007"], "by number"),
                    turn(("critic", 0), REMARK)[1..].to_vec(),
                    says(&["tag:a", "file:./specs/7-x.md:3-9"], "by file"),
                ],
                vec!["3 engine says by number", "5 engine says by file"],
            ),
            (
                "an answer to one that is shown, whatever its labels",
                vec![turn(("critic", 0), REMARK), ask.clone(), answer, again],
                vec!["3 engine says ask", &shown_answers[0], &shown_answers[1]],
            ),
            (
                "an answer to one sent before the meeting",
                vec![
                    early.clone(),
                    turn(("critic", 0), REMARK),
                    sent(Act::Answers(id(&early)), &[], "late"),
                ],
                vec![],
            ),
            (
                "about something else, about nothing, and from no orchestrator",
                vec![
                    turn(("critic", 0), REMARK),
                    says(
                        &["spec:8", "file:specs/8-y.md", "tag:7", "topic:7"],
                        "another",
                    ),
                    says(&[], "no label"),
                    vec![an_agents],
                    sent(meets, ABOUT_IT, "rigger's own"),
                    sent(passes(None), ABOUT_IT, "the owner's word"),
                ],
                vec![],
            ),
            (
                "between two texts, and after the settlement of the second",
                vec![
                    both_add_nothing(),
                    says(ABOUT_IT, "the first is settled"),
                    on_the_other(("critic", 0), NOTHING),
                    says(ABOUT_IT, "on the second"),
                    on_the_other(("builder", 0), NOTHING),
                    says(ABOUT_IT, "the second is settled"),
                ],
                vec!["8 engine says on the second"],
            ),
            (
                "a text changed with no end, and a close",
                vec![
                    turn(("critic", 0), REMARK),
                    says(ABOUT_IT, "on the first"),
                    on_the_other(("critic", 0), NOTHING),
                    on_the_other(("builder", 0), REMARK),
                    says(ABOUT_IT, "on the second"),
                    vec![ruling("close", SPEC, &[&critique_unit(OTHER_TEXT)])],
                    says(ABOUT_IT, "closed"),
                ],
                vec!["3 engine says on the first", "8 engine says on the second"],
            ),
            (
                "a seat added after the end opens the text again until it has spoken",
                vec![
                    both_add_nothing(),
                    says(ABOUT_IT, "settled"),
                    on(HASH, THREE, ("tester", 0), REMARK),
                    says(ABOUT_IT, "opened again"),
                    on(HASH, THREE, ("tester", 1), NOTHING),
                    on(HASH, THREE, ("critic", 1), NOTHING),
                    on(HASH, THREE, ("builder", 1), NOTHING),
                    says(ABOUT_IT, "settled again"),
                ],
                vec!["8 engine says opened again"],
            ),
        ];
        let root = Path::new("/work/repo");
        for (case, log, shown) in rows {
            let log = HandBuiltLog::new(crate::run::STREAM, log.concat());
            let alone = MeetingRecord::read(&log, &log, SPEC, root).unwrap();
            let mut each = Meetings::default();
            let each = each.read(&log, &log, root).unwrap();
            for entries in [alone.transcript(), each[0].entries.clone()] {
                let messages = entries
                    .iter()
                    .filter(|e| matches!(e.of, EntryOf::Message { .. }));
                let lines: Vec<String> = messages.map(as_a_line).collect();
                assert_eq!(lines, shown, "{case}");
            }
        }
    }

    /// WHO AND WHEN: each entry says when its record was made, and who made it: a turn's seat, else the
    /// agent its stamps name, else the name it gives, else rigger for its own, else the orchestrator
    /// whose terminal it was made at, else nobody.
    #[test]
    fn an_entry_says_who_recorded_it_and_when() {
        use crate::run::stamp::{made_by_rigger, META_CLONE, META_ORCHESTRATOR};
        let decided = || ruling("d", SPEC, &[]);
        let named = || ruled(json!({"id": "d", "summary": "s", "governs": [SPEC], "by": "Mia"}));
        let at_a_terminal = |event: Event| {
            let of_the_clone = event.with_meta(META_CLONE, "/work/repo");
            of_the_clone.with_meta(META_ORCHESTRATOR, "rigger3")
        };
        let mut log = vec![
            decided(),
            named(),
            at_a_terminal(decided()),
            at_a_terminal(named()),
            at_a_terminal(made_by_rigger(decided())),
            by_a_spawn(at_a_terminal(ruled(asking_about("q", SPEC)))),
        ];
        log.extend(turn_on(HASH, &["critic"], ("critic", 0), REMARK));
        for (seconds, event) in (100..).zip(&mut log) {
            event.recorded_at = at(seconds);
        }
        let entries = recorded(log).transcript();
        let who: Vec<_> = entries.iter().map(|e| (e.by.as_deref(), e.when)).collect();
        assert_eq!(
            who,
            [
                (None, at(100)),
                (Some("Mia"), at(101)),
                (Some("rigger3"), at(102)),
                (Some("Mia"), at(103)),
                (Some("rigger"), at(104)),
                (Some("implementer"), at(105)),
                (Some("critic"), at(107)),
            ]
        );
    }

    /// WHOSE A QUESTION IS (spec 241), on each statement of it, by all the record holds by the place it is read
    /// at: the owner's since it was raised where that was at a terminal, or since it was handed to him; the
    /// orchestrator's otherwise; and nobody's once it is settled. A handing over is told with its reason, and
    /// decides nothing.
    #[test]
    fn a_question_says_whose_it_is_by_all_that_is_recorded_by_the_place_shown() {
        let agents = |id| by_a_spawn(ruled(asking_about(id, SPEC)));
        let typed = questions::raised_to_the_owner(ruled(asking_about("q-2", SPEC)));
        let mut log = vec![
            agents("q-1"),
            typed,
            agents("q-1"),
            ruled(not_knowing("a-1", "q-1")),
            ruled(handing_over("h-1", "q-1", "only he knows")),
            ruled(answering("a-2", "q-2", "go on")),
        ];
        log.extend(turn_on(HASH, &["critic"], ("critic", 0), REMARK));
        for (seconds, event) in (1..).zip(&mut log) {
            event.recorded_at = at(seconds);
        }
        let log = [log.split_off(6), log].concat();
        // The turn stands first, so the meeting is under way at each place from the third on.
        let record = recorded(log);
        let since = |seconds| (true, Some(utc(at(seconds))));
        let (open, settled) = ((true, None), (false, None));
        // (the place, whose each statement of a question is by then)
        let rows = [
            (3, vec![open.clone()]),
            (5, vec![open.clone(), since(2), open.clone()]),
            (6, vec![open.clone(), since(2), open]),
            (7, vec![since(5), since(2), since(5)]),
            (8, vec![since(5), settled, since(5)]),
        ];
        for (place, whose) in rows {
            let entries = record.by(place).transcript();
            let shown = entries.iter().filter_map(|entry| match &entry.of {
                EntryOf::Question {
                    is_open,
                    the_owners_since,
                    ..
                } => Some((*is_open, the_owners_since.clone())),
                _ => None,
            });
            assert_eq!(shown.collect::<Vec<_>>(), whose, "at {place}");
        }
        let entries = record.transcript();
        let answers = entries
            .iter()
            .filter(|entry| matches!(entry.of, EntryOf::Answer { .. }));
        let answers: Vec<_> = answers.map(|e| (as_a_line(e), e.of.decides())).collect();
        let told = |line: &str, decides| (line.to_string(), decides);
        assert_eq!(
            answers,
            [
                told("6 ? answer a-1 to q-1: not known", false),
                told("7 ? answer h-1 to q-1: handed over, only he knows", false),
                told("8 ? answer a-2 to q-2: go on", true),
            ]
        );
    }

    /// THE MEETINGS THERE ARE (spec 236): one for each spec a turn was asked on, by its place in the
    /// project however a request spells it, each read as [`MeetingRecord::read`] reads it alone, two
    /// specs of one text included. A critique held before there were turns is none.
    #[test]
    fn each_spec_a_turn_was_asked_on_is_one_meeting_read_as_it_is_read_alone() {
        const TWO: &[&str] = &["critic", "builder"];
        const Y: &str = "specs/y.md";
        let turn = |n, spec, seat, words: &str| {
            let id = turn_spawn_id(HASH, seat, n);
            vec![starting(&id, spec, TWO), saying(&id, words)]
        };
        let log = HandBuiltLog::new(
            crate::run::STREAM,
            [
                vec![starting(&critique_pass_id(), "specs/z.md", &[])],
                vec![ruling("d-x", "./specs/x.md", &[]), ruling("d-y", Y, &[])],
                vec![ruled(asking_about("q-y", Y))],
                turn(0, SPEC, "critic", REMARK),
                turn(1, Y, "critic", NOTHING),
                turn(0, "/work/repo/specs/x.md", "builder", NOTHING),
                turn(1, Y, "builder", NOTHING),
                turn_on(OTHER_TEXT, TWO, ("critic", 0), REMARK),
                vec![
                    ruled(answering("a-y", "q-y", "go on")),
                    said_by(None, passes(Some("q-y")), None, &[], "stop"),
                ],
            ]
            .concat(),
        );
        let root = Path::new("/work/repo");
        let mut each = Meetings::default();
        let each = each.read(&log, &log, root).unwrap();
        let read: Vec<_> = each.iter().map(spec_of).collect();
        assert_eq!(read, [SPEC, Y]);
        for meeting in each {
            let of = spec_of(meeting);
            let alone = MeetingRecord::read(&log, &log, of, root).unwrap();
            assert_eq!(meeting.entries, alone.transcript(), "{of}");
            let stands = alone.standing().as_ref().map(MeetingStands::from);
            assert_eq!(Some(&meeting.stands), stands.as_ref(), "{of}");
        }
        let lines: Vec<String> = each[1].entries.iter().map(as_a_line).collect();
        assert_eq!(lines[0], "3 ? decision d-y: s");
        assert_eq!(lines.last().unwrap(), "12 settled");
    }

    /// The spec `meeting` is on.
    fn spec_of(meeting: &MeetingShown) -> &str {
        let MetOn::Spec { spec } = &meeting.on else {
            panic!("a meeting on a spec: {:?}", meeting.on);
        };
        spec
    }

    /// What `meetings` show, each as its spec, whether its text is still open and its entries as lines.
    fn shown(meetings: &[MeetingShown]) -> Vec<(String, bool, Vec<String>)> {
        let one = |meeting: &MeetingShown| {
            let lines = meeting.entries.iter().map(as_a_line).collect();
            let is_open = meeting.stands == MeetingStands::Open;
            (spec_of(meeting).to_string(), is_open, lines)
        };
        meetings.iter().map(one).collect()
    }

    /// What is recorded in turn of two meetings, and of much that neither shows, each with whether the
    /// meetings are read again for it: whether it is a turn of a seat, or a record an open meeting shows or
    /// one that changes what it shows.
    fn recorded_in_turn() -> Vec<(&'static str, Event, bool)> {
        const Y: &str = "specs/7-y.md";
        let turn = |hash, seat, n| turn_spawn_id(hash, seat, n);
        let (x0, x1) = (turn(HASH, "critic", 0), turn(OTHER_TEXT, "critic", 0));
        let y0 = turn("00000000000000aa", "critic", 0);
        let said = |act, about: &[&str], text| said_by(None, act, None, about, text);
        let ask = said(Act::Asks, &["spec:7"], "ask");
        let asked = messages::message(&ask).unwrap().id;
        let agents = || by_a_spawn(ruled(asking_about("q-2", SPEC)));
        vec![
            (
                "a decision before any meeting",
                ruling("d-0", SPEC, &[]),
                false,
            ),
            ("a request", starting(&x0, SPEC, &["critic"]), true),
            ("a turn", saying(&x0, REMARK), true),
            (
                "one about something else",
                ruling("d-1", "specs/z.md", &[]),
                false,
            ),
            (
                "an agent's that governs the spec",
                by_a_spawn(ruling("d-2", SPEC, &[])),
                false,
            ),
            ("a decision", ruling("d-3", "./specs/x.md", &[]), true),
            (
                "a question about it",
                ruled(asking_about("q-1", SPEC)),
                true,
            ),
            ("an agent's question about it", agents(), true),
            ("its answer", ruled(answering("a-1", "q-1", "go on")), true),
            (
                "a word of the owner's that answers nothing",
                said(passes(None), &[], "hi"),
                false,
            ),
            (
                "one that answers its question",
                said(passes(Some("q-1")), &[], "stop"),
                true,
            ),
            (
                "another question about it",
                ruled(asking_about("q-5", SPEC)),
                true,
            ),
            (
                "a question about another",
                ruled(asking_about("q-3", Y)),
                false,
            ),
            (
                "its answer, met on by nobody",
                ruled(answering("a-3", "q-3", "go on")),
                false,
            ),
            (
                "a word of the owner's that answers it",
                said(passes(Some("q-3")), &[], "go on"),
                false,
            ),
            (
                "a question restated about another",
                ruled(asking_about("q-2", Y)),
                true,
            ),
            (
                "a message about a spec not met on",
                said(Act::Tells, &["spec:7"], "early"),
                false,
            ),
            ("another meeting", starting(&y0, Y, &["critic"]), true),
            (
                "a message with no label",
                said(Act::Tells, &[], "nothing"),
                false,
            ),
            ("a message about it", ask, true),
            (
                "an answer to that",
                said(Act::Answers(asked), &[], "yes"),
                true,
            ),
            (
                "a close",
                ruling("close", SPEC, &[&critique_unit(HASH)]),
                true,
            ),
            ("a decision after the end", ruling("d-4", SPEC, &[]), false),
            (
                "a question after the end",
                ruled(asking_about("q-4", SPEC)),
                false,
            ),
            (
                "its answer after the end",
                ruled(answering("a-4", "q-4", "go on")),
                false,
            ),
            (
                "one of the meeting's own handed to the owner after the end",
                ruled(handing_over("h-5", "q-5", "only he knows")),
                true,
            ),
            (
                "a turn that opens it again",
                starting(&x1, SPEC, &["critic"]),
                true,
            ),
            ("a turn that settles it", saying(&x1, NOTHING), true),
            ("the other's", saying(&y0, NOTHING), true),
            (
                "a message after that end",
                said(Act::Tells, &["spec:7"], "late"),
                false,
            ),
        ]
    }

    /// ASKED AGAIN AND AGAIN, the meetings held show after each record what a first reading of the whole
    /// record shows, and are read again only for what an open one shows. An asking looks up the newest of
    /// each type and reads the one record that is new, and nothing where there is none: no turn is read for a
    /// decision. At each place by then they show what a reading of the record as it stood there did, and where
    /// each message and question stood is read off what they show there.
    #[test]
    fn each_asking_reads_what_is_new_and_shows_what_a_first_reading_would() {
        let root = Path::new("/work/repo");
        let (cases, events): (Vec<_>, Vec<Event>) = (recorded_in_turn().into_iter())
            .map(|(case, event, is_read)| ((case, is_read), event))
            .unzip();
        let mut meetings = Meetings::default();
        let mut stood: Vec<Vec<(String, bool, Vec<String>)>> = vec![Vec::new()];
        for (n, (case, is_read)) in (1..).zip(cases) {
            let log = HandBuiltLog::new(crate::run::STREAM, events[..n].to_vec());
            let before = meetings.shown.as_ptr();
            let store = ReadCountingStore::new(&log);
            meetings.read(&store, &store, root).unwrap();
            let is_anew = !std::ptr::eq(before, meetings.shown.as_ptr());
            assert_eq!(
                is_anew, is_read,
                "{case}: whether the meetings are read again"
            );
            let is_spawn = events[n - 1].type_ != TYPE_DECISION_MADE;
            let read: Vec<_> = (store.reads().into_iter())
                .filter_map(|read| match read {
                    CountedRead::Typed {
                        types,
                        materialized,
                        ..
                    } => Some((
                        types.contains(&TYPE_DECISION_MADE.to_string()),
                        materialized,
                    )),
                    _ => None,
                })
                .collect();
            assert_eq!(read, [(!is_spawn, 1)], "{case}: what is read");

            let store = ReadCountingStore::new(&log);
            let again = shown(meetings.read(&store, &store, root).unwrap());
            let looked = |read: &CountedRead| matches!(read, CountedRead::LastPosition { .. });
            assert_eq!(store.reads().len(), 3, "{case}: nothing is new");
            assert!(store.reads().iter().all(looked), "{case}: nothing is new");
            let mut first = Meetings::default();
            let first = shown(first.read(&log, &log, root).unwrap());
            assert_eq!(again, first, "{case}");
            stood.push(first);

            for (at, then) in (0..).zip(&stood) {
                assert_eq!(
                    &shown(&meetings.at(at)),
                    then,
                    "{case}: as it stood at {at}"
                );
                let by_then = meetings.records.iter().map(|record| record.by(at));
                let by_then: Vec<_> = by_then.filter_map(MeetingShown::beside).collect();
                assert_eq!(
                    meetings.standing_at(at),
                    standing_in(by_then.iter().map(|(one, record)| (one, record))),
                    "{case}: where each stood at {at}"
                );
            }
        }
    }

    /// THE MEETINGS A MESSAGE STANDS IN (spec 321), in the order of their specs: both where it is about the
    /// specs of two, one where it is about one, none where it was sent before its meeting began or is no
    /// orchestrator's own; and as of an earlier place, none sent after it. A word of the owner's that answers a
    /// question stands where that answer is told, one that answers nothing in none, and nor does an answer that is
    /// no message.
    #[test]
    fn a_message_stands_in_each_meeting_that_shows_it() {
        let root = Path::new("/work/repo");
        let begun = |hash, spec| starting(&turn_spawn_id(hash, "critic", 0), spec, &["critic"]);
        let agent = Agent {
            spawn: "u1/implementer#0".to_string(),
            run: "r-1".to_string(),
            piece: None,
        };
        let says = |agent, about: &[&str]| said_by(agent, Act::Tells, None, about, "words");
        let (seven, eight) = ("specs/7-x.md", "specs/8-y.md");
        let events = vec![
            begun(HASH, eight),
            says(None, &["spec:7", "spec:8"]),
            begun(OTHER_TEXT, seven),
            says(None, &["spec:7", "spec:8"]),
            says(None, &["spec:7"]),
            says(None, &["spec:9"]),
            says(Some(&agent), &["spec:7"]),
            ruled(asking_about("q-1", seven)),
            said_by(None, passes(Some("q-1")), None, &[], "go on"),
            said_by(None, passes(None), None, &[], "hi"),
            ruled(answering("a-1", "q-1", "stop")),
        ];
        let ids: Vec<Option<String>> = events.iter().map(crate::run::graph_node_id).collect();
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let mut meetings = Meetings::default();
        meetings.read(&log, &log, root).unwrap();
        // Each stands in every meeting at its own place.
        let expected = |rows: &[(Position, &[&str])]| -> Standing {
            let rows = rows.iter().map(|(place, specs)| {
                let stands = specs.iter().map(|spec| (spec.to_string(), *place));
                let id = ids[*place as usize - 1].clone().unwrap();
                (id, stands.collect())
            });
            rows.collect()
        };
        let both = &[seven, eight];
        let now = expected(&[
            (2, &[eight]),
            (4, both),
            (5, &[seven]),
            (8, &[seven]),
            (9, &[seven]),
        ]);
        assert_eq!(meetings.standing_at(Position::MAX), now);
        let by_four = expected(&[(2, &[eight]), (4, both)]);
        assert_eq!(meetings.standing_at(4), by_four);
        assert_eq!(meetings.standing_at(3), expected(&[(2, &[eight])]));
    }

    /// WHERE A QUESTION STANDS IN THE MEETINGS (spec 321): in none before the meeting on its spec began, then at
    /// its newest statement there, as of each place; stated again about the spec of another meeting, where that
    /// shows it; and an answer to it stands in none.
    #[test]
    fn a_question_stands_at_its_newest_statement_in_each_meeting_that_shows_it() {
        let root = Path::new("/work/repo");
        let begun = |hash, spec| starting(&turn_spawn_id(hash, "critic", 0), spec, &["critic"]);
        let (seven, eight) = ("specs/7-x.md", "specs/8-y.md");
        let events = vec![
            ruled(asking_about("q-1", seven)),
            begun(HASH, seven),
            ruled(asking_about("q-1", seven)),
            begun(OTHER_TEXT, eight),
            ruled(asking_about("q-1", eight)),
            ruled(answering("a-1", "q-1", "go on")),
        ];
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let mut meetings = Meetings::default();
        meetings.read(&log, &log, root).unwrap();
        let cases: [(Position, &[(&str, Position)]); 7] = [
            (0, &[]),
            (1, &[]),
            (2, &[(seven, 1)]),
            (3, &[(seven, 3)]),
            (4, &[(seven, 3)]),
            (5, &[(eight, 5)]),
            (6, &[(eight, 5)]),
        ];
        for (at, stands) in cases {
            let stands = stands
                .iter()
                .map(|(spec, place)| (spec.to_string(), *place));
            let expected: Standing = match stands.len() {
                0 => Standing::new(),
                _ => [("q-1".to_string(), stands.collect())].into(),
            };
            assert_eq!(meetings.standing_at(at), expected, "at {at}");
        }
    }

    /// A READ THAT FAILS, at whichever of its calls, loses nothing: what was shown is kept, and the next asking
    /// shows the turn and the decision recorded before it failed.
    #[test]
    fn a_read_that_fails_keeps_what_was_shown_and_the_next_shows_all() {
        let root = Path::new("/work/repo");
        let id = turn_spawn_id(HASH, "critic", 0);
        let events = [
            starting(&id, SPEC, &["critic"]),
            saying(&id, REMARK),
            ruling("d-1", SPEC, &[]),
        ];
        let log = |n: usize| HandBuiltLog::new(crate::run::STREAM, events[..n].to_vec());
        let (one, all) = (log(1), log(3));
        let asked = ["1 critic asked, no answer yet"];
        let whole = ["2 critic Remark: ", "3 ? decision d-1: s"];
        let lines = |meetings: &[MeetingShown]| shown(meetings).remove(0).2;
        for calls in 0..5 {
            let mut meetings = Meetings::default();
            assert_eq!(lines(meetings.read(&one, &one, root).unwrap()), asked);
            let store = ReadCountingStore::new(&all).capped(calls);
            assert!(meetings.read(&store, &store, root).is_err(), "call {calls}");
            assert_eq!(lines(&meetings.shown), asked, "after call {calls} failed");
            let read = lines(meetings.read(&all, &all, root).unwrap());
            assert_eq!(
                read,
                [&format!("{}{REMARK}", whole[0]), whole[1]],
                "{calls}"
            );
        }
    }

    /// WHAT NO MEETING CAN HEAR IS NOT KEPT between askings, and is not read again either: of the critique's
    /// stream each request and result of a seat's turn is, and of the decisions each question and answer,
    /// each that a terminal made and that governs something, each orchestrator's own message, and a word of the
    /// owner's where it answers a question alone, whichever spec they are about, since a meeting on it may begin
    /// later, and what a seat of a piece's meeting or its decider recorded, but no claim and no entry of what its
    /// session was told.
    #[test]
    fn of_what_is_read_only_what_a_meeting_can_hear_is_kept() {
        let root = Path::new("/work/repo");
        let turn = turn_spawn_id(HASH, "critic", 0);
        let agent = Agent {
            spawn: "u1/implementer#0".to_string(),
            run: "r-1".to_string(),
            piece: None,
        };
        let says = |agent, act| said_by(agent, act, None, &["spec:7"], "words");
        let of_the_piece = spawn_turn_id("u", "lens:a", 1, 1);
        let decider = spawn_id("u", crate::spawn::ROLE_ADJUDICATOR, 1);
        let by = |spawn: &str, data| ruled(data).with_meta(crate::spawn::META_SPAWN, spawn);
        let of_nothing = || json!({"id": "of nothing", "summary": "s"});
        let told = json!({"session": "s", "records": [{"id": "d", "position": 1}]});
        let recorded = [
            (starting(&critique_pass_id(), SPEC, &[]), false),
            (saying(&critique_pass_id(), REMARK), false),
            (starting(&turn, SPEC, &["critic"]), true),
            (saying(&turn, REMARK), true),
            (by_a_spawn(ruling("an agent's", SPEC, &[])), false),
            (ruled(json!({"id": "of nothing", "summary": "s"})), false),
            (ruling("of another", "specs/z.md", &[]), true),
            (by_a_spawn(ruled(asking_about("q", "specs/z.md"))), true),
            (ruled(answering("a", "q", "go on")), true),
            (says(Some(&agent), Act::Tells), false),
            (says(None, passes(None)), false),
            (says(None, passes(Some("q"))), true),
            (says(None, Act::Tells), true),
            (by(&of_the_piece, of_nothing()), true),
            (by(&decider, of_nothing()), true),
            (by(&of_the_piece, claiming("c", "q", a_harm())), false),
            (by(&of_the_piece, json!({"id": "t", "told": told})), false),
        ];
        let (events, is_kept): (Vec<Event>, Vec<bool>) = recorded.into_iter().unzip();
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let mut meetings = Meetings::default();
        meetings.read(&log, &log, root).unwrap();
        let Meetings {
            critiques,
            decisions,
            ..
        } = &meetings;
        let kept: Vec<Position> = (critiques.events().iter().chain(decisions.events()))
            .map(|event| event.position)
            .collect();
        let expected = (1..).zip(is_kept).filter(|(_, is_kept)| *is_kept);
        let expected: Vec<Position> = expected.map(|(at, _)| at).collect();
        assert_eq!(kept, expected);

        let last: Vec<Position> = meetings.last().map(|(at, _)| *at).collect();
        assert_eq!(last, [4, 17], "the last read of each stream");
        let heard = meetings.heard().iter().map(|event| event.position);
        let decided: Vec<Position> = expected.into_iter().filter(|at| *at > 4).collect();
        assert_eq!(
            heard.collect::<Vec<_>>(),
            decided,
            "what the runs are read with"
        );

        let store = ReadCountingStore::new(&log);
        meetings.read(&store, &store, root).unwrap();
        let looked = |read: &CountedRead| matches!(read, CountedRead::LastPosition { .. });
        assert!(store.reads().iter().all(looked), "nothing is read again");
    }

    /// The clones the runs here are of, by path.
    const A: &str = "/work/a";
    const B: &str = "/work/b";

    /// The start of the run `run`, on [`SPEC`], of the clone at `clone`, and then `events` as it recorded them.
    fn a_run(run: &str, clone: &str, events: Vec<Event>) -> Vec<Event> {
        let start = ev_value(TYPE_RUN_STARTED, json!({"run": run, "spec": SPEC}));
        let recorded = [start].into_iter().chain(events);
        recorded.map(|event| of_run(event, run, clone)).collect()
    }

    /// The record that `status` is the piece `u`'s at its attempt `attempt`, and the one that the attempt
    /// failed on `cause`.
    fn status(status: &str, attempt: u32) -> Event {
        let data = json!({"id": "u", "status": status, "attempt": attempt});
        ev_value(ledger::TYPE_UNIT_STATUS, data)
    }
    fn failed(cause: &str, attempt: u32) -> Event {
        let data = json!({"id": "u", "attempt": attempt, "cause": cause});
        ev_value(ledger::TYPE_UNIT_FAILED, data)
    }

    /// The mark that the gates started on the builder's change `commit` in [`room_of`]'s meeting, and the one
    /// that they are green on it.
    fn changed(commit: &str) -> Event {
        status(ledger::STATUS_CHECKS_START, 1).with_meta(META_WORKTREE_SHA, commit)
    }
    fn all_green() -> Event {
        status(ledger::STATUS_REVIEW_ROUND_START, 1)
    }

    /// The verdict `gate` gave under the replay key `key`, green or, where it `said` something, red.
    fn verdict(key: &str, gate: &str, said: Option<&str>) -> Event {
        let evidence = said.unwrap_or("all is well");
        let data = json!({"gate": gate, "pass": said.is_none(), "evidence": evidence});
        ev_value(TYPE_GATE_VERDICT, data).with_meta(META_REPLAY_KEY, key)
    }

    /// The verdict of `gate` as the driver ran it on the piece at the attempt of that meeting.
    fn ran(gate: &str, said: Option<&str>) -> Event {
        verdict(&format!("u/gate:{gate}#1"), gate, said)
    }

    /// The meeting on the piece `u` at its attempt 1, as the run that recorded `events` shows it.
    fn met_by(events: Vec<Event>) -> MeetingShown {
        let log = HandBuiltLog::new(crate::run::STREAM, a_run("r-1", A, events));
        let mut heard = Meetings::default();
        heard.read(&log, &log, Path::new("/work/repo")).unwrap();
        let mut meetings = PieceMeetings::default();
        let runs = meetings.read(&log, heard.heard(), |_, _| false).unwrap();
        let mut held = runs.iter().flat_map(|run| &run.meetings);
        let met = held.find(|meeting| meeting.on == on_u("r-1", 1));
        met.expect("a turn was asked for").clone()
    }

    /// The same meeting as the room lists it once another run of its clone followed the one that recorded `events`,
    /// `None` where it lists none: the same to a dash up since that run stood as to one started once what a reset
    /// moves has left the record.
    fn listed_since(events: Vec<Event>) -> Option<MeetingShown> {
        let stood = a_run("r-1", A, events);
        let since = [stood.clone(), a_run("r-2", A, Vec::new())].concat();
        let mut moved = since.clone();
        for event in &mut moved {
            if crate::retention::EPISODIC_TYPES.contains(&&*event.type_) {
                *event = of_run(ev_value("Moved", json!({})), "r-1", A);
            }
        }
        let mut heard = Meetings::default();
        let mut listed = |meetings: &mut PieceMeetings, log: Vec<Event>| {
            let log = HandBuiltLog::new(crate::run::STREAM, log);
            heard.read(&log, &log, Path::new("/work/repo")).unwrap();
            let runs = meetings.read(&log, heard.heard(), |_, _| false).unwrap();
            runs.to_vec()
        };
        let mut up = PieceMeetings::default();
        listed(&mut up, stood);
        let told = listed(&mut up, since);
        let fresh = listed(&mut PieceMeetings::default(), moved);
        assert_eq!(told, fresh, "by a dash up all along, and one started since");
        let mut held = fresh.into_iter().flat_map(|run| run.meetings);
        held.find(|meeting| meeting.on == on_u("r-1", 1))
    }

    /// Whether anything a seat said is told of `meeting`, or that its session was lost.
    fn has_words(meeting: &MeetingShown) -> bool {
        let is_heard =
            |entry: &Entry| matches!(entry.of, EntryOf::Turn { .. } | EntryOf::Lost { .. });
        meeting.entries.iter().any(is_heard)
    }

    /// WHAT THE ROOM SHOWS OF A CHANGE THE BUILDER MADE (spec 239): where its checks began, its commit, and each
    /// gate that ran on it once, in the order they first ran, with its last verdict and what a red one said;
    /// that they run until the record says they are done, by what follows only then. No gate of another
    /// attempt or piece is among them, nor one from before the meeting, at the door, on the merged tree, of an
    /// agent's own asking, or that was skipped, and no mark of the lane's own checks is a change.
    #[test]
    fn a_change_is_told_with_the_gates_that_ran_on_it() {
        let begun = || exchange(1, &[("lens:a", REMARK)]);
        let answers = |n| exchange(n, &[(BUILDER, "it is mended")]);
        let (fine, red) = (|gate| ran(gate, None), |gate| ran(gate, Some("no")));
        let other = |key: &str| verdict(key, "other", Some("no"));
        let settles = ev_value(
            TYPE_GATE_VERDICT,
            json!({"gate": "", "pass": true, "skipped": true, "settled": ["e-1"]}),
        );
        let settles = settles.with_meta(META_REPLAY_KEY, "u/gates-settled:00");
        // (the case, what is recorded, each change told)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, &'a [&'a str]);
        let rows: [Row; 13] = [
            (
                "no gate is done yet",
                vec![begun(), vec![changed("c1")]],
                &["4 implementer change c1:  [running]"],
            ),
            (
                "one is, and another is at work",
                vec![begun(), vec![changed("c1"), fine("ok")]],
                &["4 implementer change c1: ok green [running]"],
            ),
            (
                "one is red, and the next is at work",
                vec![begun(), vec![changed("c1"), red("ok")]],
                &["4 implementer change c1: ok red (no) [running]"],
            ),
            (
                "all green",
                vec![begun(), vec![changed("c1"), fine("ok"), all_green()]],
                &["4 implementer change c1: ok green"],
            ),
            (
                "no gate is declared",
                vec![begun(), vec![changed("c1"), all_green()]],
                &["4 implementer change c1: "],
            ),
            (
                "red, and the builder is asked again",
                vec![
                    begun(),
                    vec![changed("c1"), red("ok"), fine("fmt")],
                    asked_in_the_room(&[BUILDER], 1),
                ],
                &["4 implementer change c1: ok red (no), fmt green"],
            ),
            (
                "red, and the attempt has failed",
                vec![
                    begun(),
                    vec![changed("c1"), red("ok"), failed("gate:ok", 1)],
                ],
                &["4 implementer change c1: ok red (no)"],
            ),
            (
                "red, and then green on the next",
                vec![
                    begun(),
                    vec![changed("c1"), fine("ok"), red("test")],
                    answers(1),
                    vec![changed("c2"), fine("ok"), fine("test"), all_green()],
                ],
                &[
                    "4 implementer change c1: ok green, test red (no)",
                    "9 implementer change c2: ok green, test green",
                ],
            ),
            (
                "the next made with nobody asked between",
                vec![begun(), vec![changed("c1"), red("ok"), changed("c2")]],
                &[
                    "4 implementer change c1: ok red (no)",
                    "6 implementer change c2:  [running]",
                ],
            ),
            (
                "an outage's red, and the rerun",
                vec![
                    begun(),
                    vec![
                        changed("c1"),
                        red("ok"),
                        fine("fmt"),
                        verdict("u/gate:ok#1~retry1", "ok", None),
                        all_green(),
                    ],
                ],
                &["4 implementer change c1: ok green, fmt green"],
            ),
            (
                "one that ran again once the builder was asked",
                vec![
                    begun(),
                    vec![changed("c1"), red("ok")],
                    asked_in_the_room(&[BUILDER], 1),
                    vec![verdict("u/gate:ok#1~reverify1", "ok", Some("still no"))],
                ],
                &["4 implementer change c1: ok red (still no)"],
            ),
            (
                "gates on other trees, and of others, beside its own",
                vec![
                    vec![red("early")],
                    begun(),
                    vec![
                        red("before"),
                        changed("c1"),
                        other("u/gate:other#0"),
                        other("u/gate:other#2"),
                        other("v/gate:other#1"),
                        other("u/gate-skip:other#1"),
                        other("u/gate-verb:other@c1#0"),
                        other("u/postmerge-gate:other#1"),
                        other("deferred/gate:other"),
                        fine("ok"),
                        settles,
                        all_green(),
                        red("door"),
                    ],
                ],
                &["6 implementer change c1: ok green"],
            ),
            (
                "the marks of a lane's own checks, and of another attempt's",
                vec![
                    begun(),
                    vec![
                        ev_value(
                            ledger::TYPE_UNIT_STATUS,
                            json!({"id": "u", "status": ledger::STATUS_CHECKS_START}),
                        ),
                        fine("ok"),
                        status(ledger::STATUS_CHECKS_START, 0),
                        status(ledger::STATUS_DOOR_CHECKS_START, 1),
                        fine("fmt"),
                    ],
                ],
                &[],
            ),
        ];
        for (case, events, told) in rows {
            let meeting = met_by(events.concat());
            let changes = meeting.entries.iter();
            let changes = changes.filter(|entry| matches!(entry.of, EntryOf::Change { .. }));
            assert_eq!(changes.map(as_a_line).collect::<Vec<_>>(), told, "{case}");
            assert!(!meeting
                .entries
                .iter()
                .any(|entry| { matches!(entry.of, EntryOf::Change { .. }) && entry.of.decides() }));
        }
    }

    /// WHY AN ATTEMPT FAILED that a lane's mark ended: that files were left unanswered for, where the mark names
    /// them, whatever an earlier change left red; else every gate red on its last change, and none where that
    /// change, or no change, left one red. A failure that names its cause keeps it.
    #[test]
    fn a_lane_nobody_ruled_on_failed_on_the_gates_red_on_its_last_change() {
        let unjudged = || status(ledger::STATUS_SPECULATION_UNJUDGED, 1);
        let unanswered = || {
            let data = json!({
                "id": "u", "status": ledger::STATUS_SPECULATION_UNJUDGED, "attempt": 1,
                "missing": {"files": ["change.rs"]},
            });
            ev_value(ledger::TYPE_UNIT_STATUS, data)
        };
        let red = |gate| ran(gate, Some("no"));
        // (the case, what follows the first exchange, the cause)
        let rows: [(&str, Vec<Event>, Option<&str>); 8] = [
            (
                "a file is unanswered for, and no change was checked",
                vec![unanswered()],
                Some("unanswered"),
            ),
            (
                "a file is unanswered for after a red change",
                vec![changed("c1"), red("fmt"), unanswered()],
                Some("unanswered"),
            ),
            (
                "two gates of three are red",
                vec![
                    changed("c1"),
                    red("fmt"),
                    ran("ok", None),
                    red("test"),
                    unjudged(),
                ],
                Some("gate:fmt, gate:test"),
            ),
            (
                "its last change is green",
                vec![
                    changed("c1"),
                    red("fmt"),
                    changed("c2"),
                    ran("fmt", None),
                    all_green(),
                    unjudged(),
                ],
                None,
            ),
            (
                "its last change is red otherwise than the one before",
                vec![
                    changed("c1"),
                    red("fmt"),
                    changed("c2"),
                    red("test"),
                    unjudged(),
                ],
                Some("gate:test"),
            ),
            ("nothing was changed", vec![red("fmt"), unjudged()], None),
            (
                "its group's failure follows",
                vec![
                    changed("c1"),
                    red("fmt"),
                    unjudged(),
                    failed("unanswered", 1),
                ],
                Some("gate:fmt"),
            ),
            (
                "the failure names it",
                vec![
                    changed("c1"),
                    red("fmt"),
                    red("test"),
                    failed("gate:fmt", 1),
                ],
                Some("gate:fmt"),
            ),
        ];
        for (case, events, cause) in rows {
            let meeting = met_by([exchange(1, &[("lens:a", REMARK)]), events].concat());
            let cause = cause.map(str::to_string);
            assert_eq!(meeting.stands, MeetingStands::Failed { cause }, "{case}");
        }
    }

    /// WHAT THE ROOM SHOWS OF THE DECIDER (spec 239): that it was asked, where it was last, until the attempt has
    /// ended, and what it ruled, a decision and its meeting's last word. A result that rules on nothing is not
    /// told, and a reject that held nothing back reads as the approval it became.
    #[test]
    fn the_decider_reads_as_asked_and_then_as_its_ruling() {
        let id = |retry| spawn_retry_id("u", crate::spawn::ROLE_ADJUDICATOR, 1, retry);
        let asks = |retry| starting(&id(retry), "", &[]);
        let (approve, reject) = (r#"{"verdict":"approve"}"#, r#"{"verdict":"reject"}"#);
        let blames = r#"{"verdict":"reject","cause":"infra-fault"}"#;
        let silent = SpawnResult::liveness_fault(id(0), "it went silent", "hang");
        let of_another = spawn_id("u", crate::spawn::ROLE_ADJUDICATOR, 0);
        // (the case, what follows the first exchange, what is told after it)
        let rows: [(&str, Vec<Event>, &[&str]); 9] = [
            (
                "asked",
                vec![asks(0)],
                &["4 adjudicator asked, no answer yet"],
            ),
            (
                "found silent",
                vec![asks(0), silent.to_event().unwrap()],
                &["4 adjudicator asked, no answer yet"],
            ),
            (
                "it said no verdict",
                vec![asks(0), saying(&id(0), "I cannot tell.")],
                &["4 adjudicator asked, no answer yet"],
            ),
            (
                "it blamed the infrastructure, and is asked again",
                vec![asks(0), saying(&id(0), blames), asks(3)],
                &["6 adjudicator asked, no answer yet"],
            ),
            (
                "and then rules",
                vec![
                    asks(0),
                    saying(&id(0), blames),
                    asks(3),
                    saying(&id(3), approve),
                ],
                &["7 adjudicator approves: ", "7 settled"],
            ),
            (
                "it sends the piece back",
                vec![asks(0), saying(&id(0), reject), failed("reject", 1)],
                &["5 adjudicator sends back: ", "5 settled"],
            ),
            (
                "a reject that held nothing back",
                vec![asks(0), saying(&id(0), reject), status("reviewed", 1)],
                &["5 adjudicator approves: ", "5 settled"],
            ),
            (
                "asked, and the attempt failed without it",
                vec![asks(0), failed("gate:ok", 1)],
                &["5 settled"],
            ),
            (
                "another attempt's",
                vec![starting(&of_another, "", &[]), saying(&of_another, approve)],
                &[],
            ),
        ];
        for (case, events, told) in rows {
            let meeting = met_by([exchange(1, &[("lens:a", REMARK)]), events].concat());
            let entries = &meeting.entries[1..];
            let lines: Vec<String> = entries.iter().map(as_a_line).collect();
            assert_eq!(lines, told, "{case}");
            let decides = entries.iter().filter(|entry| entry.of.decides());
            let rules = entries
                .iter()
                .filter(|entry| matches!(entry.of, EntryOf::Ruling { .. }));
            assert!(decides.eq(rules), "{case}: the ruling alone is a decision");
        }
    }

    /// A ruling that said nothing beside its verdict line is told by the findings that line requires.
    #[test]
    fn a_ruling_of_its_verdict_line_alone_is_told_by_the_findings_it_requires() {
        const LINE: &str = r#"{"verdict":"reject","required":[{"finding":"close the read"},{"finding":"name it"}]}"#;
        assert_eq!(words_of_ruling(LINE), "close the read\nname it");
        assert_eq!(words_of_ruling(&format!("Not yet.\n{LINE}")), "Not yet.");
    }

    /// WHERE WHAT A SEAT RECORDS LEADS (spec 239), where the record of its turns has a corner, and what moves the
    /// meeting's last word: to the turn that was under way, where that is drawn, by the place its words, its loss or
    /// its request stands at, and to itself otherwise. What decides something is a word; a question, an account
    /// and an answer that settles nothing are not. Nothing recorded so ends the run of a change's gates.
    #[test]
    fn a_seats_record_leads_to_the_turn_under_way_and_moves_the_last_word_where_it_decides() {
        let seat = |n| spawn_turn_id("u", "lens:a", 1, n);
        let by = |spawn: &str, data| ruled(data).with_meta(crate::spawn::META_SPAWN, spawn);
        let d = || by(&seat(1), json!({"id": "d", "summary": "s"}));
        let asks = |n| starting(&seat(n), "", &[]);
        let says = |n| saying(&seat(n), REMARK);
        let silent = || {
            let fault = SpawnResult::liveness_fault(seat(1), "it went silent", "hang");
            fault.to_event().unwrap()
        };
        let lost = || SpawnResult::failed(seat(1), "it ended").to_event().unwrap();
        let spoken = || exchange(1, &[("lens:a", REMARK)]);
        let asked_of = || by(&seat(1), asking_about("q", SPEC));
        let builder = spawn_turn_id("u", BUILDER, 1, 1);
        let of_the_piece = json!({"of": "piece", "unit": "u", "not_done": ""});
        let account = json!({"id": "account-u", "summary": "As before.", "account": of_the_piece});
        let account = || by(&builder, account.clone());
        let says_at = |place: Position| format!("{place} lens:a Remark: {REMARK}");
        let (at_3, at_4, at_5) = (says_at(3), says_at(4), says_at(5));
        let late = format!("{at_5} [after the end]");
        const QUESTION: &str = "4 lens:a question q: wait? | holds\nno work | \
            wait -> the piece stops; go on -> the piece lands | go on";
        let open = format!("{QUESTION} [open]");
        let his = format!("{QUESTION} [the owner's since {}]", utc(at(5)));
        let word = said_by(None, passes(Some("q")), None, &[], "wait");
        let word_id = messages::message(&word).unwrap().id;
        let by_his_word = format!("5 the owner answer {word_id} to q: wait");
        let hands = || Event {
            recorded_at: at(5),
            ..ruled(handing_over("h", "q", "only he knows"))
        };
        // (the case, what follows the run's start, all that is told, where it was last spoken in)
        type Row<'a> = (&'a str, Vec<Vec<Event>>, Vec<&'a str>, Position);
        let rows: [Row; 18] = [
            (
                "recorded before the first turn was asked for",
                vec![vec![d()], spoken()],
                vec![&at_4],
                4,
            ),
            (
                "a turn whose words stand ahead of its request is over there",
                vec![vec![says(1), asks(1), d()]],
                vec![&at_3, "4 lens:a decision d: s"],
                4,
            ),
            (
                "asked for again under its id, and not heard",
                vec![vec![asks(1), d(), asks(1)]],
                vec![
                    "3 lens:a decision d: s [in 4]",
                    "4 lens:a asked, no answer yet",
                ],
                3,
            ),
            (
                "and then heard, and heard once more",
                vec![vec![asks(1), d(), asks(1), says(1), says(1)]],
                vec![
                    "3 lens:a decision d: s [in 5]",
                    &at_5,
                    "6 lens:a Remark: What is a turn?",
                ],
                6,
            ),
            (
                "lost, and heard after all",
                vec![vec![asks(1), d(), lost(), says(1)]],
                vec![
                    "3 lens:a decision d: s [in 5]",
                    "4 lens:a lost: it ended",
                    &at_5,
                ],
                5,
            ),
            (
                "found silent, its turn is under way",
                vec![vec![asks(1), silent(), d()]],
                vec![
                    "2 lens:a asked, no answer yet",
                    "4 lens:a decision d: s [in 2]",
                ],
                4,
            ),
            (
                "another turn was asked for in the place of one with no end",
                vec![vec![asks(1), d(), asks(2), says(2)]],
                vec!["3 lens:a decision d: s", &at_5],
                5,
            ),
            (
                "the attempt failed with the turn under way",
                vec![vec![asks(1), d(), failed("gate:ok", 1)]],
                vec!["3 lens:a decision d: s", "4 settled"],
                4,
            ),
            (
                "and its words came after",
                vec![vec![asks(1), d(), failed("gate:ok", 1), says(1)]],
                vec!["3 lens:a decision d: s [in 5]", "4 settled", &late],
                5,
            ),
            (
                "while the gates of a change run",
                vec![spoken(), vec![changed("c1"), d(), ran("ok", None)]],
                vec![
                    &at_3,
                    "4 implementer change c1: ok green [running]",
                    "5 lens:a decision d: s",
                ],
                5,
            ),
            (
                "a question",
                vec![spoken(), vec![asked_of()]],
                vec![&at_3, &open],
                3,
            ),
            (
                "one handed to the owner",
                vec![spoken(), vec![asked_of(), hands()]],
                vec![&at_3, &his, "5 ? answer h to q: handed over, only he knows"],
                3,
            ),
            (
                "one answered once the meeting had ended",
                vec![
                    spoken(),
                    vec![asked_of(), status("meeting-settled", 1)],
                    vec![ruled(answering("a", "q", "wait"))],
                ],
                vec![&at_3, QUESTION, "5 settled"],
                5,
            ),
            (
                "one answered by a word of the owner's",
                vec![spoken(), vec![asked_of(), word]],
                vec![&at_3, QUESTION, &by_his_word],
                5,
            ),
            (
                "and an answer that settles nothing",
                vec![spoken(), vec![asked_of(), ruled(not_knowing("a", "q"))]],
                vec![&at_3, &open, "5 ? answer a to q: not known"],
                3,
            ),
            (
                "and one that settles it",
                vec![
                    spoken(),
                    vec![asked_of(), ruled(answering("a", "q", "wait"))],
                ],
                vec![&at_3, QUESTION, "5 ? answer a to q: wait"],
                5,
            ),
            (
                "a question no seat here asked, and its answer",
                vec![
                    spoken(),
                    vec![
                        ruled(asking_about("q", SPEC)),
                        ruled(answering("a", "q", "wait")),
                    ],
                ],
                vec![&at_3],
                3,
            ),
            (
                "an account",
                vec![spoken(), vec![account()]],
                vec![&at_3, "4 implementer account account-u: As before."],
                3,
            ),
        ];
        for (case, events, told, last) in rows {
            let meeting = met_by(events.concat());
            let lines: Vec<String> = meeting.entries.iter().map(as_a_line).collect();
            assert_eq!(lines, told, "{case}");
            assert_eq!(meeting.last.at, last, "{case}: its last word");
            let since = listed_since(events.concat()).map(|listed| listed.last.at);
            let expected = has_words(&meeting).then_some(last);
            assert_eq!(
                since, expected,
                "{case}: as listed once its run was followed"
            );
        }
    }

    /// A DECISION HEARD SINCE THE LAST ASKING is shown though nothing of the runs was recorded since, and is not
    /// shown as of a place before it. One of another run, whose piece and attempt share their names, is not.
    #[test]
    fn a_decision_heard_since_is_shown_in_its_own_run_and_not_before_its_place() {
        let decides = |id: &str| {
            let spawn = spawn_turn_id("u", "lens:a", 1, 1);
            let data = json!({"id": id, "summary": "s"});
            ruled(data).with_meta(crate::spawn::META_SPAWN, spawn)
        };
        let of = |run, clone| a_run(run, clone, exchange(1, &[("lens:a", REMARK)]));
        let decided = [
            of_run(decides("d-a"), "a-1", A),
            of_run(decides("d-b"), "b-1", B),
        ];
        let events = [of("a-1", A), of("b-1", B), decided.to_vec()].concat();
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let mut room = Meetings::default();
        room.read(&log, &log, Path::new("/work/repo")).unwrap();
        let heard = room.heard();
        let mut meetings = PieceMeetings::default();
        let lines = |runs: &[RunShown]| -> Vec<Vec<String>> {
            let of_each = |run: &RunShown| {
                let entries = run.meetings[0].entries.iter();
                entries.skip(1).map(as_a_line).collect()
            };
            runs.iter().map(of_each).collect()
        };
        let none = |_: &str, _: &str| false;
        let a = vec!["7 lens:a decision d-a: s".to_string()];
        let b = vec!["8 lens:a decision d-b: s".to_string()];
        for (held, shown) in [
            (0, [vec![], vec![]]),
            (1, [a.clone(), vec![]]),
            (2, [a.clone(), b]),
        ] {
            let now = meetings.read(&log, &heard[..held], none).unwrap();
            assert_eq!(lines(now), shown, "{held} heard");
        }
        assert_eq!(lines(&meetings.at(heard, 7)), [a, vec![]], "as of 7");
    }

    /// The request of the decider of [`room_of`]'s meeting and its ruling, which says `verdict`.
    fn decided(verdict: &str) -> Vec<Event> {
        let id = spawn_id("u", crate::spawn::ROLE_ADJUDICATOR, 1);
        let ruling = json!({"verdict": verdict}).to_string();
        vec![starting(&id, "", &[]), saying(&id, &ruling)]
    }

    /// The spawn of that decider ending in an error, which no ruling of it outlives.
    fn taken_back() -> Event {
        let decider = spawn_id("u", crate::spawn::ROLE_ADJUDICATOR, 1);
        let failed = SpawnResult::failed(decider, "it ended");
        failed.to_event().unwrap()
    }

    /// The name of the meeting on the piece `u` of the run `run` at `attempt`.
    fn on_u(run: &str, attempt: u32) -> MetOn {
        MetOn::Piece {
            run: run.to_string(),
            piece: "u".to_string(),
            attempt,
        }
    }

    /// HOW A PIECE'S MEETING STANDS (spec 239), where it ended and where it was last spoken in: by what
    /// ends the attempt it is on, in the place of the first record that says so, and where nothing does by
    /// its newest turn or loss, or else by its first request. What ends it asks no seat for more, so one not
    /// heard by then is not shown as asked, and words recorded after it that were asked for before say so.
    #[test]
    fn a_pieces_meeting_ends_where_its_attempt_does_and_was_last_spoken_in_at_its_newest_word() {
        use MeetingStands::{Approved, Failed, Left, Open, SentBack, Settled};
        const UNJUDGED: &str = ledger::STATUS_SPECULATION_UNJUDGED;
        let spoken = || exchange(1, &[("lens:a", NOTHING)]);
        let asked = || asked_in_the_room(&["lens:b"], 1);
        let lost = || SpawnResult::failed(spawn_turn_id("u", "lens:b", 1, 1), "it ended");
        let on = |cause: Option<&str>| Failed {
            cause: cause.map(str::to_string),
        };
        // (the case, what follows the start at 1, how it stands, where it ended, its last word)
        type Row<'a> = (
            &'a str,
            Vec<Vec<Event>>,
            MeetingStands,
            Option<Position>,
            Position,
        );
        let rows: [Row; 11] = [
            ("asked and not heard", vec![asked()], Open, None, 2),
            (
                "one heard, and another asked",
                vec![spoken(), asked()],
                Open,
                None,
                3,
            ),
            (
                "a session lost",
                vec![spoken(), asked(), vec![lost().to_event().unwrap()]],
                Open,
                None,
                5,
            ),
            (
                "checked since",
                vec![spoken(), vec![status(ledger::STATUS_CHECKS_START, 1)]],
                Open,
                None,
                3,
            ),
            (
                "another attempt's end",
                vec![spoken(), vec![failed("gate:test", 0)]],
                Open,
                None,
                3,
            ),
            (
                "a ruling whose spawn then ended in an error",
                vec![spoken(), decided("approve"), vec![taken_back()]],
                Open,
                None,
                3,
            ),
            (
                "settled, and said again at its approve",
                vec![
                    spoken(),
                    vec![status(crate::metrics::STATUS_MEETING_SETTLED, 1)],
                    vec![status("reviewed", 1)],
                ],
                Settled,
                Some(4),
                4,
            ),
            (
                "approved",
                vec![spoken(), decided("approve"), vec![status("reviewed", 1)]],
                Approved,
                Some(5),
                5,
            ),
            (
                "sent back",
                vec![spoken(), decided("reject"), vec![failed("reject", 1)]],
                SentBack,
                Some(5),
                5,
            ),
            (
                "failed on a gate",
                vec![spoken(), asked(), vec![failed("gate:test", 1)]],
                on(Some("gate:test")),
                Some(5),
                5,
            ),
            (
                "a lane that nobody ruled on",
                vec![spoken(), vec![status(UNJUDGED, 1)]],
                on(None),
                Some(4),
                4,
            ),
        ];
        for (case, events, stands, ended, last) in rows {
            let since = listed_since(events.concat()).map(|one| (one.stands, one.last.at));
            let log = HandBuiltLog::new(crate::run::STREAM, a_run("r-1", A, events.concat()));
            let mut meetings = PieceMeetings::default();
            let meeting = &meetings.read(&log, &[], |_, _| false).unwrap()[0].meetings[0];
            assert_eq!(meeting.on, on_u("r-1", 1), "{case}");
            assert_eq!(meeting.stands, stands, "{case}");
            assert_eq!(meeting.last.at, last, "{case}: its last word");
            let marks = (meeting.entries.iter())
                .filter(|entry| matches!(entry.of, EntryOf::Ended { .. }))
                .map(|entry| (entry.at, entry.by.as_deref(), entry.of.clone()));
            let mark = ended.map(|at| (at, None, EntryOf::Ended { owed: None }));
            assert_eq!(marks.collect::<Vec<_>>(), Vec::from_iter(mark), "{case}");
            let is_asked = |entry: &Entry| entry.of == EntryOf::Asked;
            assert!(
                ended.is_none() || !meeting.entries.iter().any(is_asked),
                "{case}: no seat is waited for once it has ended"
            );
            let stood = if stands == Open { Left } else { stands };
            let listed = has_words(meeting).then_some((stood, last));
            assert_eq!(since, listed, "{case}: as listed once its run was followed");
        }

        let late = [
            spoken(),
            asked(),
            vec![failed("gate:test", 1)],
            vec![saying(&spawn_turn_id("u", "lens:b", 1, 1), NOTHING)],
        ];
        let log = HandBuiltLog::new(crate::run::STREAM, a_run("r-1", A, late.concat()));
        let mut meetings = PieceMeetings::default();
        let meeting = &meetings.read(&log, &[], |_, _| false).unwrap()[0].meetings[0];
        let lines: Vec<String> = meeting.entries.iter().map(as_a_line).collect();
        let after = "6 lens:b Nothing: Nothing to add. [after the end]";
        assert_eq!(lines[1..], ["5 settled", after], "the mark, and the words");
    }

    /// AT AN EARLIER MOMENT a meeting stands as the record had it then, whatever was recorded since: an end that a
    /// later record replaced is where it was until that one, and all that is shown of the meeting is what a
    /// first reading of the record as it was then shows.
    #[test]
    fn at_an_earlier_moment_a_pieces_meeting_had_ended_as_the_record_said_by_then() {
        use MeetingStands::{Approved, Failed, Open, SentBack};
        let on_a_gate = Failed {
            cause: Some("gate:test".to_string()),
        };
        // (the case, what follows one seat heard and another asked at 4, how it stood there and at each place on)
        type Row<'a> = (&'a str, Vec<Event>, Vec<MeetingStands>);
        let rows: [Row; 3] = [
            (
                "a ruling whose spawn then ended in an error",
                [decided("approve"), vec![taken_back()]].concat(),
                vec![Open, Open, Approved, Open],
            ),
            (
                "a ruling recorded again as another",
                [decided("reject"), decided("approve")].concat(),
                vec![Open, Open, SentBack, SentBack, Approved],
            ),
            (
                "failed on a gate, and approved after all",
                vec![failed("gate:test", 1), status("reviewed", 1)],
                vec![Open, on_a_gate, Approved],
            ),
        ];
        for (case, after, stood) in rows {
            let asked = asked_in_the_room(&["lens:b"], 1);
            let events = [exchange(1, &[("lens:a", NOTHING)]), asked, after].concat();
            let events = a_run("r-1", A, events);
            let read = |held: usize| {
                let log = HandBuiltLog::new(crate::run::STREAM, events[..held].to_vec());
                let mut meetings = PieceMeetings::default();
                meetings.read(&log, &[], |_, _| false).unwrap();
                meetings
            };
            let now = read(events.len());
            let places = 4..=events.len();
            let at = |place: usize| now.at(&[], place.try_into().unwrap());
            let stands = places.clone().map(|n| at(n)[0].meetings[0].stands.clone());
            assert_eq!(stands.collect::<Vec<_>>(), stood, "{case}");
            for n in places {
                assert_eq!(at(n), read(n).at(&[], Position::MAX), "{case}: as at {n}");
            }
        }
    }

    /// THE NUMBER AN ATTEMPT'S MEETING READS AS (spec 239) is one more than the attempts counted against the
    /// piece as its first record was made, whatever was counted since: not the lane's own, nor one that an
    /// attempt which was not counted moved, nor one of another piece.
    #[test]
    fn a_pieces_meeting_reads_as_the_attempt_its_piece_was_at_as_it_began() {
        let id = |attempt| spawn_turn_id("u", "lens:a", attempt, 1);
        let asks = |attempt| starting(&id(attempt), "", &[]);
        let says = |attempt| saying(&id(attempt), REMARK);
        let failed = |piece: &str, attempts: u32, attempt: u32| {
            let data = json!({"id": piece, "attempts": attempts, "attempt": attempt});
            ev_value(ledger::TYPE_UNIT_FAILED, data)
        };
        let answered = |attempt| status(ledger::STATUS_ANSWERED, attempt);
        // (the case, what follows the run's start, each meeting's attempt and the number it reads as)
        type Row<'a> = (&'a str, Vec<Event>, &'a [(u32, u32)]);
        let rows: [Row; 7] = [
            ("the first", vec![asks(0)], &[(0, 1)]),
            (
                "failed since, and no other begun",
                vec![asks(0), says(0), failed("u", 1, 0)],
                &[(0, 1)],
            ),
            (
                "each failed before the next began",
                vec![
                    asks(0),
                    failed("u", 1, 0),
                    asks(1),
                    failed("u", 2, 1),
                    asks(2),
                ],
                &[(0, 1), (1, 2), (2, 3)],
            ),
            (
                "two lanes, and the attempt after their group failed",
                vec![asks(1), asks(0), failed("u", 1, 1), says(0), asks(2)],
                &[(1, 1), (0, 1), (2, 2)],
            ),
            (
                "the attempt an answer gave it, which is not counted, and the next",
                vec![
                    asks(0),
                    failed("u", 1, 0),
                    asks(1),
                    answered(2),
                    asks(2),
                    failed("u", 1, 2),
                    asks(3),
                ],
                &[(0, 1), (1, 2), (2, 2), (3, 2)],
            ),
            (
                "a result that stands ahead of its request and of a failure",
                vec![says(0), failed("u", 1, 1), asks(0)],
                &[(0, 1)],
            ),
            (
                "another piece's failure",
                vec![failed("v", 2, 1), asks(0)],
                &[(0, 1)],
            ),
        ];
        for (case, events, numbers) in rows {
            let log = HandBuiltLog::new(crate::run::STREAM, a_run("r-1", A, events));
            let mut meetings = PieceMeetings::default();
            let run = &meetings.read(&log, &[], |_, _| false).unwrap()[0];
            let read = run.meetings.iter();
            let read = read.map(|one| (one.on.clone(), one.reads_as));
            let expected = numbers
                .iter()
                .map(|(n, number)| (on_u("r-1", *n), Some(*number)));
            assert_eq!(read.collect::<Vec<_>>(), Vec::from_iter(expected), "{case}");
        }
    }

    /// WHICH RUNS ARE SHOWN, AND UNDER WHAT NAME (spec 239): every run on record in which a turn of a piece was
    /// asked for, the one a clone's next one followed and that of a clone that is gone among them, by its spec,
    /// its start and its clone, with a meeting for each attempt of each piece in the order they began, whatever
    /// another run calls its pieces. Not one whose piece a panel reviewed that held no meeting.
    #[test]
    fn every_run_is_shown_with_a_meeting_for_each_attempt_of_each_piece() {
        let turn = |piece: &str, attempt| {
            let id = spawn_turn_id(piece, "lens:a", attempt, 1);
            vec![starting(&id, "", &[]), saying(&id, REMARK)]
        };
        let by_steps = |piece| {
            let id = spawn_id(piece, "lens:a", 0);
            vec![starting(&id, "", &[]), saying(&id, REMARK)]
        };
        let (of_a, of_b) = (
            a_run(
                "a-2",
                A,
                [turn("v", 1), turn("u", 0), turn("v", 0)].concat(),
            ),
            a_run("b-1", B, turn("u", 0)),
        );
        let mut events = [
            a_run("a-1", A, turn("u", 0)),
            a_run("gone-1", "/work/gone", turn("u", 0)),
            a_run("panel-1", "/work/panel", by_steps("u")),
            of_a[..3].to_vec(),
            of_b,
            of_a[3..].to_vec(),
        ]
        .concat();
        for (n, event) in (100..).zip(&mut events) {
            event.valid_from = at(n);
            event.recorded_at = at(n);
        }
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let gone = |path: &str, host: &str| (path, host) == ("/work/gone", "host");
        let mut meetings = PieceMeetings::default();
        let runs = meetings.read(&log, &[], gone).unwrap();
        let named = runs.iter().map(|run| {
            let held = run.meetings.iter().map(|meeting| {
                let MetOn::Piece {
                    run,
                    piece,
                    attempt,
                } = &meeting.on
                else {
                    panic!("a meeting on a piece: {:?}", meeting.on);
                };
                (&**run, &**piece, *attempt, meeting.began.when)
            });
            let (run, clone) = (&*run.run, run.clone.as_deref());
            ((run, clone), held.collect::<Vec<_>>())
        });
        let expected = [
            (("a-1", Some(A)), vec![("a-1", "u", 0, at(102))]),
            (
                ("gone-1", Some("/work/gone")),
                vec![("gone-1", "u", 0, at(105))],
            ),
            (
                ("a-2", Some(A)),
                vec![
                    ("a-2", "v", 1, at(110)),
                    ("a-2", "u", 0, at(115)),
                    ("a-2", "v", 0, at(117)),
                ],
            ),
            (("b-1", Some(B)), vec![("b-1", "u", 0, at(113))]),
        ];
        assert_eq!(named.collect::<Vec<_>>(), expected);
        let started: Vec<_> = (runs.iter()).map(|run| (&*run.spec, run.started)).collect();
        let of_each = [100, 103, 109, 112].map(|n| (SPEC, at(n)));
        assert_eq!(started, of_each);
    }

    /// A RUN STARTED AGAIN under its own id, as one driven on from its record is, is one run: from its first
    /// start, with the turns asked for before the second.
    #[test]
    fn a_run_that_started_twice_is_shown_from_its_first_start() {
        let (first, second) = (
            exchange(1, &[("lens:a", REMARK)]),
            exchange(1, &[(BUILDER, "it stands")]),
        );
        let mut events = [a_run("r-1", A, first), a_run("r-1", A, second)].concat();
        for (n, event) in (100..).zip(&mut events) {
            event.valid_from = at(n);
        }
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let mut meetings = PieceMeetings::default();
        let runs = meetings.read(&log, &[], |_, _| false).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].started, at(100));
        let lines: Vec<String> = (runs[0].meetings[0].entries.iter())
            .map(as_a_line)
            .collect();
        let whole = [
            "3 lens:a Remark: What is a turn?",
            "6 implementer Answer: it stands",
        ];
        assert_eq!(lines, whole);
    }

    /// ASKED AGAIN AND AGAIN, the runs' meetings show after each record what a first reading of the whole
    /// record shows. An asking asks the log's head, and where that stands still nothing else; where it moved,
    /// each of its two reads hands back no more than the one record that is new: of a run that no longer stands
    /// what it is listed by alone, and no agent's start from before the first of the runs that stand. As of each
    /// place by then they show what was shown there.
    #[test]
    fn each_asking_of_the_runs_reads_what_is_new_and_shows_what_a_first_reading_would() {
        let ours = a_run(
            "a-1",
            A,
            [
                exchange(1, &[("lens:a", REMARK), ("lens:b", NOTHING)]),
                exchange(1, &[(BUILDER, "it stands")]),
                vec![changed("c1"), ran("ok", Some("no"))],
                exchange(2, &[(BUILDER, "it is mended")]),
                vec![changed("c2"), ran("ok", None), all_green()],
                exchange(2, &[("lens:a", REMARK)]),
                decided("approve"),
            ]
            .concat(),
        );
        let theirs = a_run("b-1", B, exchange(1, &[("lens:a", REMARK)]));
        let gone = a_run("gone-1", "/work/gone", exchange(1, &[("lens:a", REMARK)]));
        let other = of_run(ruling("d-1", SPEC, &[]), "a-1", A);
        let (begun, rest) = ours.split_at(4);
        let events = [&gone, begun, &theirs, &[other], rest].concat();
        let is_gone = |path: &str, _: &str| path == "/work/gone";
        let mut meetings = PieceMeetings::default();
        let mut stood: Vec<Vec<RunShown>> = vec![Vec::new()];
        for n in 1..=events.len() {
            let log = HandBuiltLog::new(crate::run::STREAM, events[..n].to_vec());
            let store = ReadCountingStore::new(&log);
            let now = meetings.read(&store, &[], is_gone).unwrap().to_vec();
            let reads = store.reads();
            assert_eq!(reads[0], CountedRead::LogHead, "{n}");
            let typed = reads[1..].iter().filter_map(|read| match read {
                CountedRead::Typed {
                    from,
                    types,
                    materialized,
                    ..
                } => Some((*from, types == LISTED_TYPES, *materialized)),
                // Whether a reset moved any of a run that stands is read from its start on.
                CountedRead::AllPage { from, .. } if *from > gone.len() as Position => None,
                _ => panic!("{n}: no other read is made: {read:?}"),
            });
            let typed: Vec<_> = typed.collect();
            let new: usize = typed.iter().map(|(.., materialized)| materialized).sum();
            let type_ = &*events[n - 1].type_;
            let is_listed = LISTED_TYPES.contains(&type_);
            // Of the run of the clone that is gone its seat's start is not read.
            let is_read = is_listed || (n > gone.len() && type_ != TYPE_DECISION_MADE);
            assert_eq!(new, usize::from(is_read), "{n}: what is read: {typed:?}");
            let listed_read = typed.iter().filter(|(_, is_listed, _)| *is_listed).count();
            assert_eq!(listed_read, 1, "{n}: what lists the runs is read once");
            let first = Revision::try_from(gone.len()).unwrap();
            let others = typed.iter().filter(|(_, is_listed, _)| !is_listed);
            let others: Vec<_> = others.map(|(from, ..)| *from).collect();
            assert_eq!(others.len(), usize::from(n > gone.len()), "{n}");
            assert!(others.iter().all(|from| *from >= first), "{n}: {others:?}");

            let store = ReadCountingStore::new(&log);
            assert_eq!(meetings.read(&store, &[], is_gone).unwrap(), now, "{n}");
            assert_eq!(store.reads(), [CountedRead::LogHead], "{n}: nothing is new");
            let mut first = PieceMeetings::default();
            assert_eq!(now, first.read(&log, &[], is_gone).unwrap(), "{n}");
            stood.push(now);
            for (at, then) in (0..).zip(&stood) {
                assert_eq!(&meetings.at(&[], at), then, "{n}: as it stood at {at}");
            }
        }
        let held: Vec<usize> = (stood.last().unwrap().iter())
            .map(|run| run.meetings[0].entries.len())
            .collect();
        assert_eq!(held, [0, 9, 1], "both runs that stand are told whole");
    }

    /// A CLONE THAT IS THERE AGAIN, whose run started before every other that stands, has its meetings told whole
    /// though nothing was recorded since; and one that goes leaves its meeting, which the list tells by a line.
    #[test]
    fn the_run_of_a_clone_that_is_there_again_is_read_and_one_that_goes_is_left() {
        use MeetingStands::{Left, Open};
        let of = |run, clone| a_run(run, clone, exchange(1, &[("lens:a", REMARK)]));
        let log = HandBuiltLog::new(crate::run::STREAM, [of("a-1", A), of("b-1", B)].concat());
        let mut meetings = PieceMeetings::default();
        // (the clones that are gone, how the meeting of each run stands and how many entries it is told with)
        let (whole, line) = ((Open, 1), (Left, 0));
        for (gone, told) in [
            (&[A][..], [&line, &whole]),
            (&[], [&whole, &whole]),
            (&[B], [&whole, &line]),
            (&[A, B], [&line, &line]),
            (&[], [&whole, &whole]),
        ] {
            let is_gone = |path: &str, _: &str| gone.contains(&path);
            let runs = meetings.read(&log, &[], is_gone).unwrap();
            let met = runs.iter().map(|run| &run.meetings[0]);
            let met: Vec<_> = met
                .map(|met| (met.stands.clone(), met.entries.len()))
                .collect();
            assert_eq!(met.iter().collect::<Vec<_>>(), told, "without {gone:?}");
        }
    }

    /// A READ OF THE RUNS THAT FAILS, at whichever of its calls, loses nothing: what was shown is kept, and the
    /// next asking shows the turn recorded before it failed.
    #[test]
    fn a_read_of_the_runs_that_fails_keeps_what_was_shown_and_the_next_shows_all() {
        let events = a_run("r-1", A, exchange(1, &[("lens:a", REMARK)]));
        let log = |n: usize| HandBuiltLog::new(crate::run::STREAM, events[..n].to_vec());
        let (asked, all) = (log(2), log(3));
        let none = |_: &str, _: &str| false;
        let lines = |runs: &[RunShown]| -> Vec<String> {
            let entries = runs[0].meetings[0].entries.iter();
            entries.map(as_a_line).collect()
        };
        for calls in 0..3 {
            let mut meetings = PieceMeetings::default();
            let first = lines(meetings.read(&asked, &[], none).unwrap());
            assert_eq!(first, ["2 lens:a asked, no answer yet"]);
            let store = ReadCountingStore::new(&all).capped(calls);
            assert!(meetings.read(&store, &[], none).is_err(), "call {calls}");
            assert_eq!(
                lines(&meetings.at(&[], 2)),
                first,
                "after call {calls} failed"
            );
            let read = lines(meetings.read(&all, &[], none).unwrap());
            assert_eq!(read, ["3 lens:a Remark: What is a turn?"], "{calls}");
        }
    }

    /// WHAT NO MEETING OF A PIECE NEEDS IS NOT KEPT between askings: of a run's requests and results each of a
    /// turn is and each of a decider, and of its gates' verdicts each that one gave on a piece's own tree. The
    /// last read of each kind is named, kept or not.
    #[test]
    fn of_what_is_read_of_a_run_only_what_a_meeting_needs_is_kept() {
        let builds = spawn_id("u", BUILDER, 1);
        let recorded = [
            (vec![starting(&builds, "", &[])], false),
            (vec![saying(&builds, "it is built")], false),
            (exchange(1, &[("lens:a", REMARK)]), true),
            (decided("approve"), true),
            (vec![status("reviewed", 1)], true),
            (vec![ran("ok", None)], true),
            (vec![verdict("u/postmerge-gate:ok#1", "ok", None)], false),
            (vec![starting(&spawn_id("v", BUILDER, 0), "", &[])], false),
        ];
        let is_kept = recorded.iter();
        let is_kept = is_kept.flat_map(|(events, is_kept)| events.iter().map(|_| *is_kept));
        let kept: Vec<Position> = (2..)
            .zip(is_kept)
            .filter_map(|(at, is_kept)| is_kept.then_some(at))
            .collect();
        let events = recorded.into_iter().flat_map(|(events, _)| events);
        let log = a_run("r-1", A, events.collect());
        let log = HandBuiltLog::new(crate::run::STREAM, log);
        let mut meetings = PieceMeetings::default();
        meetings.read(&log, &[], |_, _| false).unwrap();
        let (listed, whole) = (meetings.listed.events(), meetings.whole.events());
        let mut held: Vec<Position> = listed.iter().chain(whole).map(|e| e.position).collect();
        held.sort();
        assert_eq!(held, [&[1], &*kept].concat(), "and the start");
        let last = [meetings.last(), meetings.last_moved()].map(|last| last.unwrap().0);
        assert_eq!(
            last,
            [8, 11],
            "the last that no reset moves, and of the others"
        );
    }

    /// The turn of `lens:a` at `attempt` of the piece `u`, as it is asked for and as it says [`REMARK`].
    fn asks_at(attempt: u32) -> Event {
        starting(&spawn_turn_id("u", "lens:a", attempt, 1), "", &[])
    }
    fn says_at(attempt: u32) -> Event {
        saying(&spawn_turn_id("u", "lens:a", attempt, 1), REMARK)
    }

    /// THE LINE OF A MEETING IN A RUN THAT WAS FOLLOWED (spec 239) is told by what no reset moves: it began at the
    /// mark of its review's start, which is recorded as it is, or with none on record at its first word, and reads
    /// as the number its piece was at there, whatever was counted since; a lane that ended with nobody ruling
    /// failed, and the line names no cause. It has no entries, and no line is told of an attempt no seat of which
    /// answered, a session its host found silent among them.
    #[test]
    fn a_meeting_in_a_followed_run_is_listed_by_what_no_reset_moves() {
        use MeetingStands::{Failed, Left};
        let begins = |attempt| status(ledger::STATUS_REVIEW_ROUND_START, attempt);
        let fails = |attempts: u32, attempt: u32| {
            let data = json!({"id": "u", "attempts": attempts, "attempt": attempt});
            ev_value(ledger::TYPE_UNIT_FAILED, data)
        };
        let silent = |attempt| {
            let id = spawn_turn_id("u", "lens:a", attempt, 1);
            let fault = SpawnResult::liveness_fault(id, "it went silent", "hang");
            fault.to_event().unwrap()
        };
        let unjudged = || status(ledger::STATUS_SPECULATION_UNJUDGED, 1);
        let lost = || Failed { cause: None };
        // (the case, what follows the run's start, where its meeting began, the number it reads as, how it stands)
        type Row<'a> = (&'a str, Vec<Event>, Option<(Position, u32, MeetingStands)>);
        let rows: [Row; 8] = [
            (
                "its review's start is marked",
                vec![begins(1), asks_at(1), says_at(1)],
                Some((2, 1, Left)),
            ),
            (
                "and with no mark of it",
                vec![asks_at(1), says_at(1)],
                Some((3, 1, Left)),
            ),
            (
                "the mark of a builder's change begins none",
                vec![
                    begins(1),
                    asks_at(1),
                    says_at(1),
                    changed("c1"),
                    all_green(),
                ],
                Some((2, 1, Left)),
            ),
            (
                "an attempt was counted before",
                vec![
                    begins(0),
                    asks_at(0),
                    fails(1, 0),
                    begins(1),
                    asks_at(1),
                    says_at(1),
                ],
                Some((5, 2, Left)),
            ),
            (
                "one was counted before its first word",
                vec![begins(1), asks_at(1), fails(1, 2), says_at(1)],
                Some((2, 1, Left)),
            ),
            (
                "a lane nobody ruled on, red on its change",
                vec![
                    begins(1),
                    asks_at(1),
                    says_at(1),
                    changed("c1"),
                    ran("ok", Some("no")),
                    unjudged(),
                ],
                Some((2, 1, lost())),
            ),
            ("asked and not heard", vec![begins(1), asks_at(1)], None),
            ("found silent", vec![begins(1), asks_at(1), silent(1)], None),
        ];
        for (case, events, told) in rows {
            let listed = listed_since(events);
            let entries = listed.as_ref().map(|one| one.entries.len());
            assert_eq!(entries, told.as_ref().map(|_| 0), "{case}");
            let line = listed.map(|one| (one.began.at, one.reads_as.unwrap(), one.stands));
            assert_eq!(line, told, "{case}");
        }
    }

    /// What reads a run whole of `store` for [`PieceMeetings::open`], as the dash does, with none missing.
    fn opening<'s>(
        store: &'s dyn EventStore,
    ) -> impl Fn(&str) -> Result<(Vec<Event>, Option<String>), StoreError> + 's {
        |id| {
            let stream = crate::run::STREAM;
            let place = crate::run::opened::find_run(store, stream, id, |_, _| false)?;
            let place = place.expect("the run is on record");
            Ok((place.read(store, stream)?, None))
        }
    }

    /// WHAT IS READ FOR THE LIST, over a record with an old run of one clone that stands and ended runs of another
    /// before and after its start: the first asking reads no agent's start from before that start, though it lists
    /// each run; a second with nothing recorded between reads no event; and one after a record of another kind
    /// reads none of a meeting.
    #[test]
    fn the_list_of_every_run_reads_no_agents_start_from_before_the_first_that_stands() {
        let of = |run, clone| a_run(run, clone, exchange(1, &[("lens:a", REMARK)]));
        let begun = [
            of("a-1", A),
            of("b-1", B),
            of("a-2", A),
            a_run("a-3", A, vec![]),
        ]
        .concat();
        let progress = ev_value(
            crate::progress::TYPE_AGENT_PROGRESS,
            json!({"activity": "reads"}),
        );
        let all = [begun.clone(), vec![of_run(progress, "b-1", B)]].concat();
        let mut meetings = PieceMeetings::default();
        // (the record, the events each read hands back, by the types of it)
        let (listed, whole) = (LISTED_TYPES, WHOLE_TYPES);
        for (n, (events, read)) in [
            // Each start and each word; of b-1's run and since, the agents asked.
            (&begun, vec![(listed, 0, 7), (whole, 3, 2)]),
            (&begun, vec![]),
            (&all, vec![(listed, 10, 0), (whole, 8, 0)]),
        ]
        .into_iter()
        .enumerate()
        {
            let log = HandBuiltLog::new(crate::run::STREAM, events.clone());
            let store = ReadCountingStore::new(&log);
            let runs = meetings.read(&store, &[], |_, _| false).unwrap();
            let named: Vec<&str> = runs.iter().map(|run| &*run.run).collect();
            assert_eq!(named, ["a-1", "b-1", "a-2"], "asking {n}");
            let typed =
                |(types, from, materialized): (&[&str], Revision, usize)| CountedRead::Typed {
                    stream: crate::run::STREAM.to_string(),
                    from,
                    only: true,
                    types: types.iter().map(|type_| type_.to_string()).collect(),
                    materialized,
                };
            let expected = [CountedRead::LogHead]
                .into_iter()
                .chain(read.into_iter().map(typed));
            let mut reads = store.reads();
            // Whether a reset moved any of a run that stands is read from its start on.
            reads.retain(|read| !matches!(read, CountedRead::AllPage { from, .. } if *from > 3));
            assert_eq!(reads, expected.collect::<Vec<_>>(), "asking {n}");
        }
    }

    /// A RUN THAT NO LONGER STANDS IS READ ONCE, as a meeting of it is opened, and by no later asking: not as
    /// another window opens one of another, nor as of a place. Each is told whole, and a run that stands, a spec's
    /// meeting and a run that is not on record are read by none.
    #[test]
    fn a_run_is_read_once_as_its_meeting_is_opened_whichever_other_is_shown() {
        let of = |run, words| a_run(run, A, exchange(1, &[("lens:a", words)]));
        let events = [of("a-1", REMARK), of("a-2", NOTHING), of("a-3", REMARK)].concat();
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let store = ReadCountingStore::new(&log);
        let mut meetings = PieceMeetings::default();
        meetings.read(&store, &[], |_, _| false).unwrap();
        let (now, read) = (Duration::ZERO, opening(&store));
        let before = store.reads().len();
        let on_a_spec = MetOn::Spec {
            spec: SPEC.to_string(),
        };
        let words = |at: &str, says: &str| vec![format!("{at} lens:a {says}")];
        // (what is opened, as of where, what is told of it, whether it is read)
        let askings = [
            (
                on_u("a-1", 1),
                None,
                words("3", "Remark: What is a turn?"),
                true,
            ),
            (
                on_u("a-2", 1),
                None,
                words("6", "Nothing: Nothing to add."),
                true,
            ),
            (
                on_u("a-1", 1),
                None,
                words("3", "Remark: What is a turn?"),
                false,
            ),
            (
                on_u("a-2", 1),
                Some(5),
                words("5", "asked, no answer yet"),
                false,
            ),
            (
                on_u("a-2", 1),
                None,
                words("6", "Nothing: Nothing to add."),
                false,
            ),
            (
                on_u("a-3", 1),
                None,
                words("9", "Remark: What is a turn?"),
                false,
            ),
            (on_u("a-1", 2), None, vec![], false),
            (on_u("a-4", 1), None, vec![], false),
            (on_a_spec, None, vec![], false),
        ];
        let mut made = before;
        for (n, (on, at, told, is_read)) in askings.into_iter().enumerate() {
            let opened = meetings.open(&on, &[], at, now, &read).unwrap();
            assert_eq!((&opened.on, &opened.unread), (&on, &None), "asking {n}");
            let entries = opened.meeting.into_iter().flat_map(|one| one.entries);
            let lines: Vec<String> = entries.map(|entry| as_a_line(&entry)).collect();
            assert_eq!(lines, told, "asking {n}");
            let reads = store.reads().len();
            assert_eq!(reads > made, is_read, "asking {n}: {:?}", store.reads());
            made = reads;
        }
    }

    /// A RUN THAT STANDS WHOSE AGENTS' STARTS A RESET MOVED while its clone was gone is listed by what the log holds,
    /// each meeting open, one only asked in since among them, and is read whole once, as a meeting of it is opened:
    /// each then is as it was, and told with what is recorded since. With each start in the log it is read by none.
    #[test]
    fn a_standing_run_whose_agents_starts_a_reset_moved_is_listed_and_read_whole_as_it_is_opened() {
        let asks_b = starting(&spawn_turn_id("u", "lens:b", 1, 1), "", &[]);
        let begun = a_run("a-1", A, vec![asks_at(1), asks_b]);
        // Its first answer is from after the newest start, past which a reset moves nothing.
        let b_says = saying(&spawn_turn_id("u", "lens:b", 1, 1), NOTHING);
        let since = [says_at(1), asks_at(2), says_at(2), b_says];
        let since = since.map(|event| of_run(event, "a-1", A));
        let all = [begun, a_run("b-1", B, Vec::new()), since.to_vec()].concat();
        for (is_moved, reads) in [(true, 1), (false, 0)] {
            let mut log = all.clone();
            for event in log[1..3].iter_mut().filter(|_| is_moved) {
                *event = of_run(ev_value("Moved", json!({})), "a-1", A);
            }
            let (mut meetings, now) = (PieceMeetings::default(), Duration::ZERO);
            let whole = HandBuiltLog::new(crate::run::STREAM, all[..6].to_vec());
            let times = std::cell::Cell::new(0);
            let read = |id: &str| {
                times.set(times.get() + 1);
                opening(&whole)(id)
            };
            let b_is_asked = "3 lens:b asked, no answer yet";
            let first = vec![b_is_asked, "5 lens:a Remark: What is a turn?"];
            let second = [
                "6 lens:a asked, no answer yet",
                "7 lens:a Remark: What is a turn?",
            ];
            // (how much is recorded, the attempt opened, as of where, what is told of it)
            for (n, attempt, at, told) in [
                (6, 1, None, first.clone()),
                (6, 2, None, vec![second[0]]),
                (7, 2, None, vec![second[1]]),
                (7, 2, Some(6), vec![second[0]]),
                (
                    7,
                    1,
                    Some(3),
                    vec!["2 lens:a asked, no answer yet", b_is_asked],
                ),
                (7, 1, None, first.clone()),
                (
                    8,
                    1,
                    None,
                    vec![first[1], "8 lens:b Nothing: Nothing to add."],
                ),
            ] {
                let case = format!("moved: {is_moved}, {n} recorded, {attempt} as of {at:?}");
                let log = HandBuiltLog::new(crate::run::STREAM, log[..n].to_vec());
                let runs = meetings.read(&log, &[], |_, _| false).unwrap();
                let listed = runs.iter().flat_map(|run| &run.meetings);
                let listed: Vec<_> = listed.map(|one| (&one.on, &one.stands)).collect();
                let both = [1, 2].map(|attempt| on_u("a-1", attempt));
                let open = MeetingStands::Open;
                assert_eq!(listed, [(&both[0], &open), (&both[1], &open)], "{case}");
                let opened = meetings.open(&both[attempt - 1], &[], at, now, read);
                let opened = opened.unwrap();
                let meeting = opened.meeting.expect(&case);
                let entries: Vec<String> = meeting.entries.iter().map(as_a_line).collect();
                assert_eq!((meeting.stands, opened.unread), (open, None), "{case}");
                assert_eq!(entries, told, "{case}");
                assert_eq!(times.get(), reads, "{case}");
            }
        }
    }

    /// A RESULT AHEAD OF ITS REQUEST in a run of which no reset moved any is waited for, whether or not a start has
    /// come after: nothing is listed or read until the turn is asked for. Where one moved the request, the meeting
    /// is listed by the words.
    #[test]
    fn a_result_ahead_of_its_request_is_waited_for_where_no_reset_moved_that() {
        let ahead = a_run("a-1", A, vec![says_at(1)]);
        let asked = [ahead.clone(), vec![of_run(asks_at(1), "a-1", A)]].concat();
        let followed = [ahead.clone(), a_run("b-1", B, Vec::new())].concat();
        let gone = of_run(ev_value("Moved", json!({})), "a-1", A);
        let mut moved = followed.clone();
        moved.insert(1, gone);
        // (the record, how many entries the meeting is listed with, whether its run is read as it is opened)
        let rows = [
            (ahead, None, false),
            (asked, Some(1), false),
            (followed, None, false),
            (moved, Some(0), true),
        ];
        for (n, (events, listed, is_read)) in rows.into_iter().enumerate() {
            let log = HandBuiltLog::new(crate::run::STREAM, events);
            let mut meetings = PieceMeetings::default();
            let runs = meetings.read(&log, &[], |_, _| false).unwrap();
            let entries = runs.iter().map(|run| run.meetings[0].entries.len());
            assert_eq!(entries.collect::<Vec<_>>(), Vec::from_iter(listed), "{n}");
            let mut reads = 0;
            let read = |id: &str| {
                reads += 1;
                opening(&log)(id)
            };
            let (on, now) = (on_u("a-1", 1), Duration::ZERO);
            meetings.open(&on, &[], None, now, read).unwrap();
            assert_eq!(reads, usize::from(is_read), "{n}");
        }
    }

    /// HOW LONG A RUN READ WHOLE IS HELD: for [`HELD_FOR`] since a meeting of it was last told whole, and for
    /// [`TRIED_AGAIN_AFTER`] since it was read where one asked for could not be, whoever asks meanwhile: for a
    /// reason the read gave, or since its requests, or any word of it, were not there. Once they are it is told.
    #[test]
    fn a_run_read_whole_is_held_while_it_is_asked_for_and_one_not_all_read_is_tried_again() {
        let of = |run| a_run(run, A, exchange(1, &[("lens:a", REMARK)]));
        let log = HandBuiltLog::new(crate::run::STREAM, [of("a-1"), of("a-2")].concat());
        let (all, _) = opening(&log)("a-1").unwrap();
        let (begun, tick) = (Duration::ZERO, Duration::from_nanos(1));
        let once = |after: Duration| after + tick;
        let (why, lost) = (Some("it is damaged"), Some(NO_LONGER_HELD));
        let until_tried_again = |attempt| {
            vec![
                (attempt, TRIED_AGAIN_AFTER / 2, false),
                (attempt, TRIED_AGAIN_AFTER, false),
                (attempt, once(TRIED_AGAIN_AFTER), true),
            ]
        };
        let both = vec![
            (2, TRIED_AGAIN_AFTER / 2, false),
            (1, TRIED_AGAIN_AFTER / 2, false),
            (2, TRIED_AGAIN_AFTER, false),
            (2, once(TRIED_AGAIN_AFTER), true),
        ];
        // (whether the first read gives its records, and why some are missing, what is said of the meeting till it is
        // read again, which attempt is asked for and when since it first was, whether it is read then)
        type Row<'a> = (
            bool,
            Option<&'a str>,
            Option<&'a str>,
            Vec<(u32, Duration, bool)>,
        );
        let rows: [Row; 7] = [
            (
                true,
                None,
                None,
                vec![(1, HELD_FOR, false), (1, HELD_FOR * 2, false)],
            ),
            (
                true,
                None,
                None,
                vec![(1, HELD_FOR, false), (1, once(HELD_FOR * 2), true)],
            ),
            (false, why, why, until_tried_again(1)),
            (true, why, why, until_tried_again(1)),
            (false, None, lost, until_tried_again(1)),
            (true, None, None, until_tried_again(2)),
            (true, None, None, both),
        ];
        for (n, (is_there, unread, said, askings)) in rows.into_iter().enumerate() {
            let mut meetings = PieceMeetings::default();
            meetings.read(&log, &[], |_, _| false).unwrap();
            let (mut told, mut said) = (is_there, said);
            let first = [(askings[0].0, Duration::ZERO, true)];
            for (attempt, after, is_read) in first.into_iter().chain(askings) {
                let case = format!("{n}: {attempt} after {after:?}");
                let is_first = after.is_zero();
                if is_read && !is_first {
                    (told, said) = (true, None);
                }
                let mut reads = 0;
                let read = |_: &str| {
                    reads += 1;
                    let records = if told { all.clone() } else { Vec::new() };
                    let unread = unread.filter(|_| is_first);
                    Ok::<_, StoreError>((records, unread.map(str::to_string)))
                };
                let on = on_u("a-1", attempt);
                let opened = meetings.open(&on, &[], None, begun + after, read).unwrap();
                assert_eq!(reads, usize::from(is_read), "{case}");
                assert_eq!(opened.unread.as_deref(), said, "{case}");
                assert_eq!(opened.meeting.is_some(), told && attempt == 1, "{case}");
            }
        }
    }

    /// A RUN DRIVEN ON SINCE IT WAS READ WHOLE, and followed again, is read again, whoever held what it was.
    #[test]
    fn a_run_driven_on_and_followed_again_is_read_again() {
        let of = |run, events| a_run(run, A, events);
        let first = [
            of("a-1", exchange(1, &[("lens:a", REMARK)])),
            of("a-2", vec![]),
        ]
        .concat();
        let on_again = of("a-1", exchange(2, &[("lens:a", NOTHING)]));
        let since = [first.clone(), on_again, of("a-3", vec![])].concat();
        let mut meetings = PieceMeetings::default();
        let now = Duration::ZERO;
        for (events, turns) in [(first, 1), (since, 2)] {
            let log = HandBuiltLog::new(crate::run::STREAM, events);
            meetings.read(&log, &[], |_, _| false).unwrap();
            let on = on_u("a-1", 1);
            let opened = meetings.open(&on, &[], None, now, opening(&log)).unwrap();
            let entries = opened.meeting.map(|one| one.entries.len());
            assert_eq!(entries, Some(turns), "each turn said so far");
        }
    }

    /// THE RUN OF A CLONE THAT GOES, COMES BACK AND GOES AGAIN is told as one reading the record then does, though it
    /// was read whole and held since the clone first went: what was asked while the clone was back is not in that,
    /// whether anybody asked the room meanwhile, whether another run stands beside it, whether a reset moved its
    /// agents' starts each time, and once an earlier run's clone is back, from whose start the record is read anew.
    #[test]
    fn a_run_that_went_on_while_its_clone_was_back_is_told_whole_once_that_is_gone_again() {
        const C: &str = "/work/c";
        const D: &str = "/work/d";
        let start = |run, clone| a_run(run, clone, Vec::new());
        let of_a = |events: Vec<Event>| -> Vec<Event> {
            let events = events.into_iter();
            events.map(|event| of_run(event, "a-1", A)).collect()
        };
        let b = spawn_turn_id("u", "lens:b", 1, 1);
        let all = [
            start("c-1", C),                                        // 1
            start("b-1", B),                                        // 2
            a_run("a-1", A, vec![asks_at(1), says_at(1)]),          // 3 to 5
            start("d-1", D),                                        // 6
            of_a(vec![starting(&b, "", &[]), saying(&b, NOTHING)]), // 7, 8
            of_a(vec![asks_at(2), says_at(2)]),                     // 9, 10
            start("d-2", D),                                        // 11
        ]
        .concat();
        let lines =
            |told: &[&str]| -> Vec<String> { told.iter().map(ToString::to_string).collect() };
        let first = "5 lens:a Remark: What is a turn?";
        let went_on = [first, "8 lens:b Nothing: Nothing to add."];
        let since = "10 lens:a Remark: What is a turn?";
        // (how much is recorded, the clones of A and of C that are gone, the places a reset has moved by then, what
        // each attempt is told with)
        type Step<'a> = (usize, &'a [&'a str], &'a [usize], [&'a [&'a str]; 2]);
        let steps: [Step; 4] = [
            (6, &[A, C], &[4], [&[first], &[]]),
            (10, &[C], &[4], [&went_on, &[since]]),
            (11, &[A, C], &[4, 7, 9], [&went_on, &[since]]),
            (11, &[A], &[4, 7, 9], [&went_on, &[since]]),
        ];
        for n in 0..8 {
            let (is_moved, is_asked, b_stands) = (n & 1 == 0, n & 2 == 0, n & 4 == 0);
            let (mut up, now) = (PieceMeetings::default(), Duration::ZERO);
            for (step, (recorded, gone, moved, told)) in steps.iter().enumerate() {
                let whole = HandBuiltLog::new(crate::run::STREAM, all[..*recorded].to_vec());
                let mut log = all[..*recorded].to_vec();
                for at in moved.iter().filter(|_| is_moved) {
                    log[at - 1] = of_run(ev_value("Moved", json!({})), "a-1", A);
                }
                let log = HandBuiltLog::new(crate::run::STREAM, log);
                let is_gone = |path: &str, _: &str| {
                    path == D || gone.contains(&path) || (path == B && !b_stands)
                };
                if step == 1 && !is_asked {
                    continue;
                }
                let mut fresh = PieceMeetings::default();
                for meetings in [&mut up, &mut fresh] {
                    meetings.read(&log, &[], is_gone).unwrap();
                }
                for (attempt, told) in (1..).zip(told) {
                    let case = format!("moved {is_moved}, asked {is_asked}, b stands {b_stands}: {step}, {attempt}");
                    let on = on_u("a-1", attempt);
                    let [up, fresh] = [&mut up, &mut fresh].map(|meetings| {
                        meetings.open(&on, &[], None, now, opening(&whole)).unwrap()
                    });
                    assert_eq!(up, fresh, "{case}");
                    let entries = up.meeting.into_iter().flat_map(|one| one.entries);
                    let entries: Vec<String> = entries.map(|entry| as_a_line(&entry)).collect();
                    assert_eq!((entries, up.unread), (lines(told), None), "{case}");
                }
            }
        }
    }

    /// THE ADDRESS OF A MEETING NOBODY ANSWERED IN opens it in a run that stands whose agents' starts a reset moved
    /// while its clone was gone, by one read of the run, though nothing in the log speaks of the meeting; and of an
    /// attempt there never was it opens nothing. Of a run of which no reset has moved any nothing is read.
    #[test]
    fn a_meeting_only_the_archive_holds_is_opened_by_its_address_in_a_run_that_stands() {
        let moved = || of_run(ev_value("Moved", json!({})), "a-1", A);
        let whole = a_run("a-1", A, vec![asks_at(1)]);
        let since = vec![of_run(asks_at(2), "a-1", A)];
        let next = || a_run("b-1", B, Vec::new());
        let log = [vec![whole[0].clone(), moved()], next(), since.clone()].concat();
        let whole = [whole, next(), since].concat();
        // (the meeting opened, as of where, where its seat was asked, how often its run has been read by then)
        let askings = [
            (on_u("b-1", 1), None, None, 0),
            (on_u("a-1", 2), None, Some(4), 1),
            (on_u("a-1", 2), Some(3), None, 1),
            (on_u("a-1", 1), None, Some(2), 1),
            (on_u("a-1", 1), None, Some(2), 1),
            (on_u("a-1", 3), None, None, 1),
        ];
        let [log, whole] = [log, whole].map(|log| HandBuiltLog::new(crate::run::STREAM, log));
        let mut meetings = PieceMeetings::default();
        meetings.read(&log, &[], |_, _| false).unwrap();
        let (now, mut reads) = (Duration::ZERO, 0);
        for (n, (on, at, asked, read_by_then)) in askings.into_iter().enumerate() {
            let read = |id: &str| {
                reads += 1;
                opening(&whole)(id)
            };
            let opened = meetings.open(&on, &[], at, now, read).unwrap();
            let entries = opened.meeting.into_iter().flat_map(|one| one.entries);
            let entries: Vec<String> = entries.map(|entry| as_a_line(&entry)).collect();
            let asked = asked.map(|at| format!("{at} lens:a asked, no answer yet"));
            assert_eq!(entries, Vec::from_iter(asked), "asking {n}");
            assert_eq!((opened.unread, reads), (None, read_by_then), "asking {n}");
        }
    }

    /// WHAT IS SAID OF A MEETING THAT CANNOT BE READ, or not all of it, by what the read of its run gave: the
    /// reason that gave, whether or not the meeting is there, as what is missing is not known; that the record
    /// holds it no more, where a seat was heard whose request is not there, of all its seats or of one; and of an
    /// attempt the record never spoke of nothing. A read that fails holds nothing, and the next is made.
    #[test]
    fn a_meeting_that_cannot_be_read_says_why() {
        // Of the third attempt one seat's request is nowhere.
        let lost = saying(&spawn_turn_id("u", "lens:b", 3, 1), NOTHING);
        let heard = exchange(1, &[("lens:a", REMARK)]);
        let heard = [heard, vec![asks_at(3), says_at(3), lost]].concat();
        let next = a_run("a-2", A, Vec::new());
        let log = [a_run("a-1", A, heard), next].concat();
        let log = HandBuiltLog::new(crate::run::STREAM, log);
        let (all, _) = opening(&log)("a-1").unwrap();
        let why = Some("it is damaged");
        // (the attempt, whether its requests are read, why some are not, whether it is shown, what is said)
        let rows = [
            (1, true, None, true, None),
            (1, true, why, true, why),
            (1, false, why, false, why),
            (1, false, None, false, Some(NO_LONGER_HELD)),
            (2, false, why, false, why),
            (2, true, None, false, None),
            (3, true, None, true, Some(NO_LONGER_HELD)),
        ];
        for (n, (attempt, is_held, unread, is_shown, said)) in rows.into_iter().enumerate() {
            let mut meetings = PieceMeetings::default();
            meetings.read(&log, &[], |_, _| false).unwrap();
            let on = on_u("a-1", attempt);
            let now = Duration::ZERO;
            let fails = |_: &str| Err("the log is locked");
            let failed = meetings.open(&on, &[], None, now, fails);
            assert_eq!(failed, Err("the log is locked"), "{n}");
            let records = if is_held { all.clone() } else { Vec::new() };
            let read = |id: &str| {
                assert_eq!(id, "a-1");
                Ok::<_, &str>((records, unread.map(str::to_string)))
            };
            let opened = meetings.open(&on, &[], None, now, read).unwrap();
            assert_eq!(opened.meeting.is_some(), is_shown, "{n}");
            assert_eq!(opened.unread.as_deref(), said, "{n}");
        }
    }

    /// A MEETING THAT WAS LEFT (spec 239) is over where its run could hold no more: of a run its clone began another
    /// after, at that start, and of a clone that is gone, at the run's own last record. What was said outside the
    /// room by then is of it, and nothing later. Its seats never answered and its gates run no more. As of a place
    /// before the start that followed it the meeting was open, and as of any place left where its clone is gone.
    #[test]
    fn a_meeting_is_left_where_its_run_could_hold_no_more() {
        use MeetingStands::{Left, Open};
        let says = |text| said_by(None, Act::Tells, None, &["file:src/u.rs"], text);
        let started = json!({"id": "u", "spec_criterion": "it works"});
        let radius = json!({"id": "u", "precise": ["src/u.rs"], "safe": []});
        let (b, c) = (spawn_turn_id("u", "lens:b", 1, 1), "/work/c");
        let of_a = vec![
            ev_value(ledger::TYPE_UNIT_STARTED, started),
            ev_value(crate::metrics::TYPE_BLAST_RADIUS_COMPUTED, radius),
            asks_at(1),
            starting(&b, "", &[]),
            says_at(1),
            says("by then"),
            changed("c1"),
        ];
        let events = [
            a_run("a-1", A, of_a),
            vec![says("a word later")],
            a_run("c-1", c, Vec::new()),
            a_run("a-2", A, Vec::new()),
            vec![says("once it was followed")],
        ]
        .concat();
        // With no start after it, where a clone is gone its run's own last record is what there is to go by.
        let only = HandBuiltLog::new(crate::run::STREAM, events[..9].to_vec());
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        let mut room = Meetings::default();
        room.read(&log, &log, Path::new("/work/repo")).unwrap();
        let store = ReadCountingStore::new(&log);
        let lines = |asked: &str, until: &str, running: &str| -> Vec<String> {
            let asked = format!("5 lens:b {asked}");
            let change = format!("8 implementer change c1: {running}");
            let until = (!until.is_empty()).then(|| format!("9 engine says {until}"));
            let told = [
                &*asked,
                "6 lens:a Remark: What is a turn?",
                "7 engine says by then",
                &change,
            ];
            told.map(str::to_string).into_iter().chain(until).collect()
        };
        let (waits, never) = ("asked, no answer yet", "never answered");
        // (the clones that are gone, as of where, how it stands, what is told)
        let rows = [
            (None, None, Left, lines(never, "a word later", "")),
            (None, Some(11), Left, lines(never, "a word later", "")),
            (
                None,
                Some(10),
                Open,
                lines(waits, "a word later", " [running]"),
            ),
            (Some(A), None, Left, lines(never, "a word later", "")),
            (Some(A), Some(10), Left, lines(never, "a word later", "")),
        ];
        for (n, (gone, at, stands, told)) in rows.into_iter().enumerate() {
            let mut meetings = PieceMeetings::default();
            let is_gone = |path: &str, _: &str| Some(path) == gone;
            let heard = room.heard();
            let runs = meetings.read(&store, heard, is_gone).unwrap().to_vec();
            let runs = at.map_or(runs, |at| meetings.at(heard, at));
            assert_eq!(runs[0].meetings[0].stands, stands, "{n}: in the list");
            let (on, now) = (on_u("a-1", 1), Duration::ZERO);
            let opened = meetings.open(&on, heard, at, now, opening(&store)).unwrap();
            let meeting = opened.meeting.expect("it is told");
            let entries: Vec<String> = meeting.entries.iter().map(as_a_line).collect();
            assert_eq!((meeting.stands, entries), (stands, told), "{n}");
        }

        let mut meetings = PieceMeetings::default();
        let heard = &room.heard()[..2];
        meetings.read(&only, heard, |path, _| path == A).unwrap();
        let store = ReadCountingStore::new(&only);
        let (on, now) = (on_u("a-1", 1), Duration::ZERO);
        let opened = meetings
            .open(&on, heard, None, now, opening(&store))
            .unwrap();
        let entries = opened.meeting.unwrap().entries;
        let entries: Vec<String> = entries.iter().map(as_a_line).collect();
        assert_eq!(entries, lines(never, "", ""));
    }
}
