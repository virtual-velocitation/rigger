//! The pieces of a run as the Plan draws them (spec 326): each in its column and its row, with the pieces
//! it needs, how far its plan is, and the longest chain still to land. The page draws this answer and works
//! out nothing of it. `core`, like the module above it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::next::{is_planned, units_of, Place};
use super::theater::{in_force, DeclaredStage, InWorkflow};
use super::RunRead;
use crate::cycle::{columns_by_needs, longest_chain};
use crate::eventstore::Event;
use crate::ledger::is_plan_recorded;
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

/// A piece in its place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Placed {
    pub id: String,
    /// The pieces of the run it needs, as the plan names them.
    pub needs: Vec<String>,
    /// How many pieces stand before it on the longest chain of needs that leads to it.
    pub column: usize,
    /// Its place by id among the pieces of its column, from 0.
    pub row: usize,
}

/// The pieces of the current run of `read` in the stages `declared`, both as [`super::next::next`] takes
/// them.
pub fn plan(
    read: &[Event],
    configured_max_retries: u32,
    declared: Vec<DeclaredStage>,
) -> Result<InWorkflow<Plan>, serde_json::Error> {
    let read = RunRead::current(read, configured_max_retries)?;
    let (stages, workflow) = in_force(&read, declared);
    let ids: BTreeSet<String> = (units_of(&read, stages).into_iter())
        .filter(|(place, _)| *place == Place::Piece)
        .map(|(_, piece)| piece.id)
        .collect();
    let needs_of = |id: &String| {
        let needs = read.run.needs.get(id).into_iter().flatten();
        needs.filter(|need| ids.contains(*need)).cloned().collect()
    };
    let needs: BTreeMap<String, Vec<String>> =
        ids.iter().map(|id| (id.clone(), needs_of(id))).collect();
    let mut taken: BTreeMap<usize, usize> = BTreeMap::new();
    let pieces = (columns_by_needs(&needs, |needs| needs).into_iter())
        .map(|(id, column)| {
            let rows = taken.entry(column).or_default();
            *rows += 1;
            Placed {
                id: id.clone(),
                needs: needs[id].clone(),
                column,
                row: *rows - 1,
            }
        })
        .collect();
    let answer = Plan {
        is_recorded: is_plan_recorded(read.events.iter()),
        is_being_made: !is_planned(&read.run),
        pieces,
        chain: chain_of(&read, needs),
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

#[cfg(test)]
mod tests {
    use super::super::next::tests::{
        escalated, landed, plan as planned, plan_without_a, started, workflow,
    };
    use super::*;
    use crate::ledger::TYPE_DAG_RECORDED;
    use crate::test_support::{ended_unmerged, ev, ev_value, failed, run_started};
    use serde_json::json;

    /// The piece `id`, which needs `needs`, at `column` and `row`.
    fn placed(id: &str, needs: &[&str], column: usize, row: usize) -> Placed {
        Placed {
            id: id.to_string(),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            column,
            row,
        }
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
        let of = |is_recorded, is_being_made, pieces| Plan {
            is_recorded,
            is_being_made,
            pieces,
            chain: None,
        };
        // (the moment, the records by then, the stages, what is answered)
        type Row = (&'static str, Vec<Event>, Vec<DeclaredStage>, Plan);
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
            // The chain is the next test's.
            let answer = Plan {
                chain: None,
                ..plan(&read, 0, declared).unwrap().answer
            };
            assert_eq!(answer, want, "{moment}");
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
            let answer = plan(&read, 0, workflow()).unwrap().answer;
            assert_eq!(answer.chain, want, "{moment}");
        }
    }

    /// A record of the run that does not decode is the fold's own failure, never a run with no plan.
    #[test]
    fn a_plan_that_does_not_decode_is_a_failure() {
        let read = [run_started("r", &[]), ev(TYPE_DAG_RECORDED, "null")];
        let why = plan(&read, 0, workflow()).unwrap_err().to_string();
        let undecoded = "invalid type: null, expected struct DagRecorded at line 1 column 4";
        assert_eq!(why, undecoded);
    }
}
