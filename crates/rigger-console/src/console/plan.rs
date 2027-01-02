//! The pieces of a run as the Plan draws them (spec 326): each in its column and its row, with the pieces
//! it needs and how it stands, how far its plan is, the longest chain still to land, and how each gate last
//! ended for each. The page draws this answer and works out nothing of it. `core`, like the module above it.

use std::collections::BTreeMap;

use serde::Serialize;

use super::gates::{gates, Gates};
use super::next::{self, is_planned, units_of, Entry, Place};
use super::theater::{in_force, state_and_tag, DeclaredStage, InWorkflow, Workflow};
use super::{rejects, short_commit, RunRead};
use crate::cycle::{columns_by_needs, longest_chain};
use crate::eventstore::Event;
use crate::ledger::{is_plan_recorded, UnitIntegrated, TYPE_UNIT_INTEGRATED};
use crate::run::accounts::never_lands;

/// What [`plan`] answers of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Plan {
    /// Whether a plan is on record. Pieces may have started with none.
    pub is_recorded: bool,
    /// Whether it is still being made: a unit that plans has not landed.
    pub is_being_made: bool,
    /// The run's pieces, by id.
    pub pieces: Vec<Placed>,
    /// The longest chain of its pieces still to land. `None` of a run that has no piece.
    pub chain: Option<Chain>,
    /// How each gate last ended for each of them.
    pub gates: Gates,
}

/// The longest chain by needs of the pieces still to land, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Chain {
    /// These, each needed by the next.
    Of { pieces: Vec<String> },
    /// Pieces still to land need one another in a circle, which `at` is in.
    Circle { at: String },
    /// Every piece landed.
    AllLanded,
    /// None is still to land, and at least one is done with its work unmerged.
    NoneToLand,
}

/// A piece in its place, and how it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Placed {
    pub id: String,
    /// The pieces of the run it needs, as the plan names them.
    pub needs: Vec<String>,
    /// How many pieces stand before it on the longest chain of needs that leads to it.
    pub column: usize,
    /// Its place by id among the pieces of its column, from 0.
    pub row: usize,
    /// Where it stands, in the Theater's words ([`super::theater::Piece::state`]).
    pub state: String,
    /// The short tag of that state, by which the box is coloured.
    pub tag: &'static str,
    /// What is next of it before it starts, [`Entry::ReadyToBuild`] or [`Entry::Waits`]: none where
    /// [`next::next`] answers neither of it, and none once it started.
    pub before_start: Option<Entry>,
    /// How many of its attempts a review rejected.
    pub rejects: usize,
    /// The commit of its last landing ([`short_commit`]), while it stands landed and one is on record.
    pub commit: Option<String>,
}

/// The pieces of the current run of `read` in the stages `declared`, each of these and `progress_events`
/// as [`next::next`] takes it.
pub fn plan(
    read: &[Event],
    progress_events: &[Event],
    configured_max_retries: u32,
    declared: Vec<DeclaredStage>,
) -> Result<InWorkflow<Plan>, serde_json::Error> {
    let read = RunRead::current(read, configured_max_retries)?;
    let (stages, workflow) = in_force(&read, declared);
    let of_their_stage = stages.iter().find(|stage| stage.fans_out);
    let of_their_stage = of_their_stage.map_or(Vec::new(), |stage| stage.gates.clone());
    let declared = (workflow != Workflow::NotRecorded).then_some(of_their_stage);
    let units = units_of(&read, stages);
    let mut before_start = before_start(&read, next::of(&read, &units, progress_events)?.entries);
    let mut came = rejects_and_commits(&read.events)?;
    // Each piece with the attempt it is at.
    let attempts: BTreeMap<String, Option<u32>> = (units.into_iter())
        .filter(|(place, _)| *place == Place::Piece)
        .map(|(_, piece)| (piece.id, piece.attempt))
        .collect();
    let needs_of = |id: &String| {
        let needs = read.run.needs.get(id).into_iter().flatten();
        (needs.filter(|need| attempts.contains_key(*need)).cloned()).collect()
    };
    let needs: BTreeMap<String, Vec<String>> =
        (attempts.keys().map(|id| (id.clone(), needs_of(id)))).collect();
    let mut taken: BTreeMap<usize, usize> = BTreeMap::new();
    let pieces = (columns_by_needs(&needs, |needs| needs).into_iter())
        .map(|(id, column)| {
            let rows = taken.entry(column).or_default();
            *rows += 1;
            let (state, tag) = state_and_tag(&read, id);
            let (rejects, commit) = came.remove(id).unwrap_or_default();
            let has_commit = read.run.landed(id) && !commit.is_empty();
            Placed {
                id: id.clone(),
                needs: needs[id].clone(),
                column,
                row: *rows - 1,
                state,
                tag,
                before_start: before_start.remove(id),
                rejects,
                commit: has_commit.then_some(commit),
            }
        })
        .collect();
    let answer = Plan {
        is_recorded: is_plan_recorded(read.events.iter()),
        is_being_made: !is_planned(&read.run),
        pieces,
        chain: chain_of(&read, needs),
        gates: gates(&read, declared, &attempts)?,
    };
    Ok(InWorkflow { workflow, answer })
}

/// The longest chain still to land of the run `read`, whose pieces are those of `needs`, each with the
/// pieces it needs. A piece is still to land until it lands or is done with its work unmerged.
fn chain_of(read: &RunRead, mut needs: BTreeMap<String, Vec<String>>) -> Option<Chain> {
    if needs.is_empty() {
        return None;
    }
    let run = &read.run;
    needs.retain(|id, _| !run.landed(id));
    if needs.is_empty() {
        return Some(Chain::AllLanded);
    }
    needs.retain(|id, _| !(run.units.get(id)).is_some_and(|unit| never_lands(&read.events, unit)));
    Some(match longest_chain(&needs, |needs| needs) {
        Err(at) => Chain::Circle { at: at.clone() },
        Ok(pieces) if pieces.is_empty() => Chain::NoneToLand,
        Ok(pieces) => Chain::Of {
            pieces: pieces.into_iter().cloned().collect(),
        },
    })
}

/// Those of `entries`, what is next in the run `read`, that say a unit which has not started is ready to
/// build or waits, by that unit.
fn before_start(read: &RunRead, entries: Vec<Entry>) -> BTreeMap<String, Entry> {
    let of_unit = entries.into_iter().filter_map(|entry| match &entry {
        Entry::ReadyToBuild { unit } | Entry::Waits { unit, .. } => Some((unit.clone(), entry)),
        _ => None,
    });
    of_unit
        .filter(|(unit, _)| !read.run.units.contains_key(unit))
        .collect()
}

/// How many attempts of each unit of the run whose records are `events` a review rejected, and the commit
/// of its last landing ([`short_commit`]), one taken back since included, empty where none is on record.
fn rejects_and_commits(
    events: &[Event],
) -> Result<BTreeMap<String, (usize, String)>, serde_json::Error> {
    let mut walk = rejects::Walk::default();
    let mut of_units: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for event in events {
        if let Some(unit) = walk.take(event)? {
            of_units.entry(unit.id.clone()).or_default().0 += 1;
        }
        if event.type_ == TYPE_UNIT_INTEGRATED {
            let landing: UnitIntegrated = serde_json::from_slice(&event.data)?;
            let commit = short_commit(&landing);
            of_units.entry(landing.id).or_default().1 = commit;
        }
    }
    Ok(of_units)
}

#[cfg(test)]
mod tests {
    use super::super::next::next;
    use super::super::next::tests::{
        answered, asked, defect, escalated, landed, paused, plan as planned, plan_without_a,
        planned as approved_then, ready, started, waits, workflow,
    };
    use super::super::theater::theater;
    use super::*;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::ledger::{
        META_CONTRADICTION, REVIEW_ONLY_NO_ARTIFACT, TYPE_DAG_RECORDED, TYPE_UNIT_FAILED,
    };
    use crate::progress::{RunStamped, SpawnLaunched};
    use crate::spawn::{SpawnEvent, SpawnResult, META_SPAWN};
    use crate::test_support::{
        a_harm, a_question, at, claiming, ended_unmerged, ev, ev_value, failed, raising,
        run_started, unit_status,
    };
    use serde_json::json;

    /// Where a piece stands: its id, the pieces it needs, its column and its row.
    type Place = (String, Vec<String>, usize, usize);

    /// The piece `id`, which needs `needs`, at `column` and `row`.
    fn placed(id: &str, needs: &[&str], column: usize, row: usize) -> Place {
        let needs = needs.iter().map(|need| need.to_string()).collect();
        (id.to_string(), needs, column, row)
    }

    /// THE PIECES AND WHAT EACH NEEDS at each moment of a run with planning and a closing stage, neither
    /// of which is a piece or a need of one: before a plan is recorded, while it is made, once it is, and
    /// after a second one replaced it, which changes what is needed and drops a piece, one that started
    /// standing on with no needs; with no piece in the plan; with no plan, whatever started; and with no
    /// workflow, by which no closing stage is told apart. Of an earlier run nothing counts.
    #[test]
    fn the_pieces_stand_in_their_places_at_each_moment_of_a_run() {
        let start = || run_started("r", &[]);
        let approved = || vec![start(), planned(), landed("plan"), landed("critique")];
        let then = |rest: Vec<Event>| [approved(), rest].concat();
        let only_planning = || {
            ev_value(
                TYPE_DAG_RECORDED,
                json!({"units": ["plan"], "planning": ["plan"]}),
            )
        };
        let three = || {
            vec![
                placed("a", &[], 0, 0),
                placed("b", &[], 0, 1),
                placed("c", &["a", "b"], 1, 0),
            ]
        };
        type Drawn = (bool, bool, Vec<Place>);
        let of =
            |is_recorded, is_being_made, pieces| -> Drawn { (is_recorded, is_being_made, pieces) };
        // (the moment, the records by then, the stages, what is answered)
        type Row = (&'static str, Vec<Event>, Vec<DeclaredStage>, Drawn);
        let rows: Vec<Row> = vec![
            (
                "just started",
                vec![start()],
                workflow(),
                of(false, false, vec![]),
            ),
            (
                "only the units that plan",
                vec![start(), only_planning(), started("plan")],
                workflow(),
                of(true, true, vec![]),
            ),
            (
                "a plan that holds no piece",
                vec![start(), only_planning(), landed("plan")],
                workflow(),
                of(true, false, vec![]),
            ),
            (
                "pieces planned, the critique still to land",
                vec![start(), planned(), landed("plan")],
                workflow(),
                of(true, true, three()),
            ),
            (
                "the first plan",
                then(vec![]),
                workflow(),
                of(true, false, three()),
            ),
            (
                "pieces landed, their needs as they were",
                then(vec![landed("a"), landed("b")]),
                workflow(),
                of(true, false, three()),
            ),
            (
                "a second plan",
                then(vec![plan_without_a()]),
                workflow(),
                of(
                    true,
                    false,
                    vec![placed("b", &[], 0, 0), placed("c", &["b"], 1, 0)],
                ),
            ),
            (
                "a second plan, the piece it drops started",
                then(vec![started("a"), plan_without_a()]),
                workflow(),
                of(
                    true,
                    false,
                    vec![
                        placed("a", &[], 0, 0),
                        placed("b", &[], 0, 1),
                        placed("c", &["b"], 1, 0),
                    ],
                ),
            ),
            (
                "no plan, pieces started",
                vec![start(), started("plan"), started("v"), started("u")],
                workflow(),
                of(
                    false,
                    false,
                    vec![placed("u", &[], 0, 0), placed("v", &[], 0, 1)],
                ),
            ),
            (
                "no plan, only a stage's own started",
                vec![start(), started("plan")],
                workflow(),
                of(false, false, vec![]),
            ),
            (
                "no workflow",
                then(vec![]),
                vec![],
                of(
                    true,
                    false,
                    [three(), vec![placed("checkin", &["a", "b", "c"], 2, 0)]].concat(),
                ),
            ),
            (
                "a run after another",
                then(vec![started("a"), run_started("r2", &[])]),
                workflow(),
                of(false, false, vec![]),
            ),
        ];
        for (moment, read, declared, want) in rows {
            let drawn = plan(&read, &[], 0, declared).unwrap().answer;
            let places = (drawn.pieces.into_iter())
                .map(|piece| (piece.id, piece.needs, piece.column, piece.row))
                .collect();
            let drawn = (drawn.is_recorded, drawn.is_being_made, places);
            assert_eq!(drawn, want, "{moment}");
        }
    }

    /// HOW A PIECE STANDS at each step of its life: its state in the Theater's words and by its short tag,
    /// how many of its attempts a review rejected, which neither a failure for another cause nor rigger's own
    /// refusal is, and, while it stands landed, the first 7 characters of its last landing's commit, an
    /// earlier run's where that run landed it. What befalls one piece is said of no other.
    #[test]
    fn a_box_says_how_its_piece_stands_as_the_theater_does() {
        let judged = |attempt: u32| {
            let judge = format!("a/adjudicator#{attempt}");
            vec![asked(&judge), answered(&judge), failed("a", attempt)]
        };
        let failure = |cause: &str, reason: &str| {
            let failed = json!({
                "id": "a", "attempts": 1, "attempt": 0, "cause": cause, "max_retries": 2,
                "review_reason": reason,
            });
            ev_value(TYPE_UNIT_FAILED, failed)
        };
        let landed_at =
            |commit: &str| ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "a", "commit": commit}));
        let landed_before = ev_value(
            TYPE_UNIT_INTEGRATED,
            json!({
                "id": "a", "commit": REVIEW_ONLY_NO_ARTIFACT,
                "landed_from": {"unit": "a", "run": "r0", "spec": "s", "commit": "fedcba9876"},
            }),
        );
        let taken_back = || failed("a", 0).with_meta(META_CONTRADICTION, "the list is empty");
        let begun = |rest: Vec<Vec<Event>>| [vec![started("a")], rest.concat()].concat();
        let person = "escalated (awaiting a human)";
        // (the case, what befell `a`, its state, its tag, its rejects, its commit)
        type Row = (
            &'static str,
            Vec<Event>,
            &'static str,
            &'static str,
            usize,
            Option<&'static str>,
        );
        let rows: Vec<Row> = vec![
            ("not started", vec![], "not started", "not started", 0, None),
            (
                "under way",
                begun(vec![]),
                "building (attempt 1)",
                "building",
                0,
                None,
            ),
            (
                "sent back by a review",
                begun(vec![judged(0)]),
                "reject-recurrence #1/2 (reject)",
                "reject-recurrence",
                1,
                None,
            ),
            (
                "rebuilt after a review's reject",
                begun(vec![judged(0), vec![unit_status("a", "green")]]),
                "building (attempt 2)",
                "building",
                1,
                None,
            ),
            (
                "sent back by a meeting, whose verdict line its record holds",
                begun(vec![vec![failure("reject", r#"{"verdict":"reject"}"#)]]),
                "reject-recurrence #1/2 (reject)",
                "reject-recurrence",
                1,
                None,
            ),
            (
                "refused by rigger, which no review judged",
                begun(vec![vec![failed("a", 0)]]),
                "reject-recurrence #1/2 (reject)",
                "reject-recurrence",
                0,
                None,
            ),
            (
                "failed on a gate",
                begun(vec![vec![failure("gate:fmt", "")]]),
                "reject-recurrence #1/2 (gate:fmt)",
                "reject-recurrence",
                0,
                None,
            ),
            (
                "approved after a reject",
                begun(vec![judged(0), vec![unit_status("a", "reviewed")]]),
                "approved, not yet integrated (review passed; integration pending)",
                "approved-not-integrated",
                1,
                None,
            ),
            (
                "escalated after two rejects",
                begun(vec![judged(0), judged(1), vec![escalated("a")]]),
                person,
                "escalated",
                2,
                None,
            ),
            (
                "landed",
                begun(vec![vec![landed_at("0123456789")]]),
                "integrated",
                "integrated",
                0,
                Some("0123456"),
            ),
            (
                "landed after a reject, with no commit on record",
                begun(vec![judged(0), vec![landed("a")]]),
                "integrated",
                "integrated",
                1,
                None,
            ),
            (
                "landed from an earlier run",
                vec![landed_before],
                "integrated",
                "integrated",
                0,
                Some("fedcba9"),
            ),
            (
                "its landing taken back",
                begun(vec![vec![landed_at("0123456789"), taken_back()]]),
                "reject-recurrence #1/2 (reject)",
                "reject-recurrence",
                1,
                None,
            ),
            (
                "landed again after its landing was taken back",
                begun(vec![vec![
                    landed_at("0123456789"),
                    taken_back(),
                    landed_at("89abcdef01"),
                ]]),
                "integrated",
                "integrated",
                1,
                Some("89abcde"),
            ),
        ];
        for (case, befell, state, tag, rejects, commit) in rows {
            let read = approved_then(befell);
            let pieces = plan(&read, &[], 0, workflow()).unwrap().answer.pieces;
            let stands: Vec<_> = (pieces.iter())
                .map(|of| {
                    let said = (of.state.as_str(), of.tag);
                    (of.id.as_str(), said, of.rejects, of.commit.as_deref())
                })
                .collect();
            let untouched = ("not started", "not started");
            let want = [
                ("a", (state, tag), rejects, commit),
                ("b", untouched, 0, None),
                ("c", untouched, 0, None),
            ];
            assert_eq!(stands, want, "{case}");

            let drawn = theater(&read, 0, workflow()).unwrap().answer.stages;
            let fans_out = drawn.into_iter().find(|drawn| drawn.stage.fans_out);
            let theaters: Vec<_> = (fans_out.unwrap().pieces.into_iter())
                .map(|piece| (piece.id, piece.state))
                .collect();
            let plans: Vec<_> = (pieces.into_iter())
                .map(|piece| (piece.id, piece.state))
                .collect();
            assert_eq!(plans, theaters, "{case}: the Theater's states");
        }
    }

    /// BEFORE ITS START a piece is ready to build or waits for what has not landed, in the very entry
    /// [`next`] answers of it, and is neither where that answers neither: while the plan is made, for one
    /// that waits for an answer or for a person, for one whose agent was asked for before its start was
    /// recorded, launched again after a silence stop too, and in a run that stopped on a defect of its spec
    /// or is done. One that started is neither, whatever comes next of it.
    #[test]
    fn a_piece_that_has_not_started_says_what_is_next_of_it() {
        let builder = "a/implementer#0";
        let claim = ev_value(TYPE_DECISION_MADE, claiming("c-1", "q-1", a_harm()))
            .with_meta(META_SPAWN, builder);
        let held = vec![
            ev_value(TYPE_DECISION_MADE, raising("q-1", "wait?", &a_question())),
            claim,
            escalated("a"),
        ];
        let mut stopped = SpawnResult::liveness_fault(builder, "silent", "infra")
            .to_event()
            .unwrap();
        stopped.recorded_at = at(70);
        let again = SpawnLaunched {
            spawn: builder.to_string(),
            launch: 1,
            ..SpawnLaunched::default()
        };
        let mut again = again.to_stamped_event("r").unwrap();
        again.recorded_at = at(90);
        let on_b_and_c = || vec![("b", ready("b")), ("c", waits("c", &["a", "b"]))];
        let all_landed = || vec![landed("a"), landed("b"), landed("c"), landed("checkin")];
        let at_the_end = |gate: &str| crate::test_support::verdict_at_the_end(gate, true);
        // (the case, the records, the launch records, each piece that says what is next, with its entry)
        type Row = (
            &'static str,
            Vec<Event>,
            Vec<Event>,
            Vec<(&'static str, Entry)>,
        );
        let rows: Vec<Row> = vec![
            (
                "two ready, one that waits for both",
                approved_then(vec![]),
                vec![],
                [vec![("a", ready("a"))], on_b_and_c()].concat(),
            ),
            (
                "one it needs landed",
                approved_then(vec![landed("a")]),
                vec![],
                vec![("b", ready("b")), ("c", waits("c", &["b"]))],
            ),
            (
                "all it needs landed",
                approved_then(vec![landed("a"), landed("b")]),
                vec![],
                vec![("c", ready("c"))],
            ),
            (
                "the plan still being made",
                vec![run_started("r", &[]), planned(), landed("plan")],
                vec![],
                vec![],
            ),
            (
                "held by a question",
                approved_then(held),
                vec![],
                on_b_and_c(),
            ),
            (
                "paused for a person",
                approved_then(vec![paused("a")]),
                vec![],
                on_b_and_c(),
            ),
            (
                "an agent asked for before its start is recorded",
                approved_then(vec![asked(builder)]),
                vec![],
                on_b_and_c(),
            ),
            (
                "that agent launched again after a silence stop",
                approved_then(vec![asked(builder), stopped]),
                vec![again],
                on_b_and_c(),
            ),
            (
                "started, and nobody asked for",
                approved_then(vec![started("a")]),
                vec![],
                on_b_and_c(),
            ),
            (
                "stopped on a defect of its spec",
                approved_then(vec![defect()]),
                vec![],
                vec![],
            ),
            (
                "done",
                approved_then([all_landed(), vec![at_the_end("e2e"), at_the_end("lint")]].concat()),
                vec![],
                vec![],
            ),
        ];
        for (case, read, launches, want) in rows {
            let pieces = plan(&read, &launches, 0, workflow()).unwrap().answer.pieces;
            let said: Vec<(&str, Entry)> = (pieces.iter())
                .filter_map(|piece| Some((piece.id.as_str(), piece.before_start.clone()?)))
                .collect();
            assert_eq!(said, want, "{case}");

            let next = next(&read, &launches, 0, workflow()).unwrap().answer;
            for piece in pieces.iter().filter(|piece| piece.tag == "not started") {
                let id = &piece.id;
                let is_its = |entry: &&Entry| match entry {
                    Entry::ReadyToBuild { unit } | Entry::Waits { unit, .. } => unit == id,
                    _ => false,
                };
                let of_it = next.entries.iter().find(is_its);
                assert_eq!(piece.before_start.as_ref(), of_it, "{case}: {id}, next");
            }
        }
    }

    /// THE LONGEST CHAIN STILL TO LAND at each moment of a run: a piece counts until it lands, one handed
    /// back too, and again once its landing is taken back, but not one that is done with its work unmerged,
    /// unless it was handed back after. With none to land it says whether all landed, where pieces still to
    /// land need one another which one that was met at, and of a run with no piece nothing.
    #[test]
    fn the_longest_chain_is_of_the_pieces_still_to_land() {
        let then = |rest: Vec<Event>| [vec![run_started("r", &[]), planned()], rest].concat();
        let circle = |rest: Vec<Event>| {
            let needs = json!({"u": ["y"], "x": ["y"], "y": ["x"]});
            let circle = json!({"units": ["u", "x", "y"], "needs": needs});
            let start = vec![run_started("r", &[]), ev_value(TYPE_DAG_RECORDED, circle)];
            [start, rest].concat()
        };
        let of = |pieces: &[&str]| {
            let pieces = pieces.iter().map(|id| id.to_string()).collect();
            Some(Chain::Of { pieces })
        };
        let at = |id: &str| Some(Chain::Circle { at: id.to_string() });
        let all = || vec![landed("a"), landed("b"), landed("c")];
        let unmerged = |id| vec![started(id), ended_unmerged(id, 0)];
        // (the moment, the records by then, the chain)
        let rows: Vec<(&str, Vec<Event>, Option<Chain>)> = vec![
            ("no piece", vec![run_started("r", &[])], None),
            ("none landed", then(vec![]), of(&["a", "c"])),
            ("its first landed", then(vec![landed("a")]), of(&["b", "c"])),
            ("one left", then(vec![landed("a"), landed("b")]), of(&["c"])),
            (
                "its first handed back",
                then(vec![started("a"), escalated("a")]),
                of(&["a", "c"]),
            ),
            (
                "its first ended unmerged",
                then(unmerged("a")),
                of(&["b", "c"]),
            ),
            (
                "its first handed back after it ended unmerged",
                then([unmerged("a"), vec![escalated("a")]].concat()),
                of(&["a", "c"]),
            ),
            ("every piece landed", then(all()), Some(Chain::AllLanded)),
            (
                "the last one ended unmerged, the others landed",
                then([vec![landed("a"), landed("b")], unmerged("c")].concat()),
                Some(Chain::NoneToLand),
            ),
            (
                "a landing taken back",
                then([all(), vec![failed("a", 0)]].concat()),
                of(&["a"]),
            ),
            ("a circle, one behind it", circle(vec![]), at("y")),
            (
                "a circle one of which landed",
                circle(vec![landed("y")]),
                of(&["u"]),
            ),
        ];
        for (moment, read, want) in rows {
            let answer = plan(&read, &[], 0, workflow()).unwrap().answer;
            assert_eq!(answer.chain, want, "{moment}");
        }
    }

    /// A record of the run that does not decode is the fold's own failure, never a run with no plan.
    #[test]
    fn a_plan_that_does_not_decode_is_a_failure() {
        let read = [run_started("r", &[]), ev(TYPE_DAG_RECORDED, "null")];
        let why = plan(&read, &[], 0, workflow()).unwrap_err().to_string();
        let undecoded = "invalid type: null, expected struct DagRecorded at line 1 column 4";
        assert_eq!(why, undecoded);
    }
}
