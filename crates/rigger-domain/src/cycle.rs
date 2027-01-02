//! The one cycle finder over a directed graph, which the workflow's stage graph and the def paths an
//! extractor's answer names as parents both ask, and the one order of stages by what they need, with the
//! column each has in it and the longest chain of needs.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// The node a depth-first walk meets again while it is still inside that node, when the graph has a
/// cycle: the walk starts from each of `nodes` in their order, skipping a node an earlier start
/// already walked, and steps from a node to each of its `successors` in their order; a node with
/// no successors ends its step. The walk keeps its own stack, so a deep graph read from outside
/// the process never exhausts the thread's. None when the graph has no cycle.
pub fn first_cycle<N, S>(
    nodes: impl IntoIterator<Item = N>,
    successors: impl Fn(N) -> S,
) -> Option<N>
where
    N: Copy + Eq + Hash,
    S: IntoIterator<Item = N>,
{
    // A node is `false` while the walk is inside it and `true` once every step from it is done.
    let mut walked: HashMap<N, bool> = HashMap::new();
    for start in nodes {
        if walked.contains_key(&start) {
            continue;
        }
        walked.insert(start, false);
        let mut walk = vec![(start, successors(start).into_iter())];
        while let Some((at, next)) = walk.last_mut() {
            let Some(successor) = next.next() else {
                walked.insert(*at, true);
                walk.pop();
                continue;
            };
            match walked.get(&successor) {
                Some(false) => return Some(successor),
                Some(true) => {}
                None => {
                    walked.insert(successor, false);
                    walk.push((successor, successors(successor).into_iter()));
                }
            }
        }
    }
    None
}

/// `stages` by name, each after every stage it `needs` and those of equal place by name. A need that
/// names no stage orders nothing, and stages that need one another, which have no order, come last with
/// those that wait on them.
pub fn in_order_of_needs<S>(
    stages: &BTreeMap<String, S>,
    needs: impl Fn(&S) -> &[String],
) -> Vec<(&String, &S)> {
    let mut left: BTreeMap<&String, &S> = stages.iter().collect();
    let mut ordered = Vec::new();
    while !left.is_empty() {
        let waits = |stage: &S| needs(stage).iter().any(|need| left.contains_key(need));
        let mut next: Vec<&String> = (left.iter())
            .filter(|(_, stage)| !waits(stage))
            .map(|(name, _)| *name)
            .collect();
        if next.is_empty() {
            next = left.keys().copied().collect();
        }
        ordered.extend(next.iter().filter_map(|name| left.remove_entry(*name)));
    }
    ordered
}

/// The column of each of `stages` where they are drawn by what they need: how many stand before it on the
/// longest chain of needs that leads to it, 0 for one that needs none of them. Stages that need one another,
/// and those that wait on them, have a column too ([`chains_by_needs`]).
pub fn columns_by_needs<S>(
    stages: &BTreeMap<String, S>,
    needs: impl Fn(&S) -> &[String],
) -> BTreeMap<&String, usize> {
    (chains_by_needs(stages, needs).into_iter())
        .map(|(name, chain)| (name, chain.len() - 1))
        .collect()
}

/// The longest chain of needs among `stages`, from the one that needs none of them on, and of two as long
/// the one that comes first compared name by name: empty where there is no stage. Where stages need one
/// another there is none, and the error is the one [`stage_of_a_cycle`] answers.
pub fn longest_chain<S>(
    stages: &BTreeMap<String, S>,
    needs: impl Fn(&S) -> &[String],
) -> Result<Vec<&String>, &String> {
    if let Some(stage) = stage_of_a_cycle(stages, &needs) {
        return Err(stage);
    }
    Ok(longest(chains_by_needs(stages, needs).values()))
}

/// The stage a cycle of `needs` runs through, when one does: [`first_cycle`] over `stages` in name order,
/// each stepping to the stages it needs; a need that names no stage ends its step.
pub fn stage_of_a_cycle<S>(
    stages: &BTreeMap<String, S>,
    needs: impl Fn(&S) -> &[String],
) -> Option<&String> {
    first_cycle(stages.keys(), |name| {
        stages.get(name).map_or(&[][..], &needs)
    })
}

/// The longest chain of needs that leads to each of `stages`, as [`longest_chain`] tells it, the stage
/// itself its last. Each is walked once, in the order of [`in_order_of_needs`], and a need counts where it
/// was walked before, so stages that need one another, and those that wait on them, have one too.
fn chains_by_needs<S>(
    stages: &BTreeMap<String, S>,
    needs: impl Fn(&S) -> &[String],
) -> BTreeMap<&String, Vec<&String>> {
    let mut chains: BTreeMap<&String, Vec<&String>> = BTreeMap::new();
    for (name, stage) in in_order_of_needs(stages, &needs) {
        let mut chain = longest(needs(stage).iter().filter_map(|need| chains.get(need)));
        chain.push(name);
        chains.insert(name, chain);
    }
    chains
}

/// The longest of `chains`, of two as long the first compared name by name. Empty where there is none.
fn longest<'c, 'n: 'c>(chains: impl Iterator<Item = &'c Vec<&'n String>>) -> Vec<&'n String> {
    let first = chains.min_by_key(|chain| (Reverse(chain.len()), *chain));
    first.cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// THE WALK ANSWERS THE NODE IT MEETS AGAIN: over each graph's edges, walked from its starts in
    /// order, the finder answers the first node met while the walk is still inside it, and none for
    /// a graph whose every path ends, a node reached twice by two paths and an edge to a node with
    /// no edges among them.
    #[test]
    fn the_walk_answers_the_first_node_it_meets_while_still_inside_it() {
        type Row = (
            &'static str,
            &'static [&'static str],
            &'static [(&'static str, &'static str)],
            Option<&'static str>,
        );
        let rows: [Row; 9] = [
            ("no nodes", &[], &[], None),
            ("a chain", &["a", "b", "c"], &[("a", "b"), ("b", "c")], None),
            (
                "a diamond reaches one node twice",
                &["a", "b", "c", "d"],
                &[("a", "b"), ("a", "c"), ("b", "d"), ("c", "d")],
                None,
            ),
            ("an edge to a node with none", &["a"], &[("a", "x")], None),
            ("a node its own successor", &["a"], &[("a", "a")], Some("a")),
            (
                "a two-node cycle",
                &["a", "b"],
                &[("a", "b"), ("b", "a")],
                Some("a"),
            ),
            (
                "the start order decides",
                &["b", "a"],
                &[("a", "b"), ("b", "a")],
                Some("b"),
            ),
            (
                "a cycle past an ended start",
                &["a", "b", "c"],
                &[("b", "c"), ("c", "b")],
                Some("b"),
            ),
            (
                "the successor order decides",
                &["a", "b", "c"],
                &[("a", "c"), ("a", "b"), ("b", "a"), ("c", "c")],
                Some("c"),
            ),
        ];
        for (why, nodes, edges, want) in rows {
            let successors = |node: &'static str| {
                edges
                    .iter()
                    .filter(move |(from, _)| *from == node)
                    .map(|&(_, to)| to)
            };
            assert_eq!(
                first_cycle(nodes.iter().copied(), successors),
                want,
                "{why}"
            );
        }
    }

    /// THE COLUMN IS THE LONGEST CHAIN OF NEEDS BEFORE IT, whichever of its needs is named first. A need
    /// that names no stage is no part of a chain, and where stages need one another each counts what was
    /// walked before it, by name, as does one that waits on them.
    #[test]
    fn a_column_is_the_longest_chain_of_needs_walked_before_it() {
        type Row = (
            &'static str,
            &'static [(&'static str, &'static [&'static str])],
            &'static [(&'static str, usize)],
        );
        // (the case, each stage with its needs, the column of each by name)
        let cases: [Row; 9] = [
            ("none", &[], &[]),
            ("one", &[("a", &[])], &[("a", 0)]),
            (
                "a line against the names' order",
                &[("a", &["b"]), ("b", &["c"]), ("c", &[])],
                &[("a", 2), ("b", 1), ("c", 0)],
            ),
            (
                "two needs of unequal depth, the deeper named last and first",
                &[
                    ("a", &[]),
                    ("b", &[]),
                    ("c", &["b"]),
                    ("d", &["a", "c"]),
                    ("e", &["c", "a"]),
                ],
                &[("a", 0), ("b", 0), ("c", 1), ("d", 2), ("e", 2)],
            ),
            (
                "a need that names none of them",
                &[("a", &["gone"]), ("b", &["a", "gone"])],
                &[("a", 0), ("b", 1)],
            ),
            (
                "a circle, one before it and one behind it",
                &[("a", &[]), ("x", &["a", "y"]), ("y", &["x"]), ("z", &["y"])],
                &[("a", 0), ("x", 1), ("y", 2), ("z", 3)],
            ),
            (
                "a circle with one behind it that comes first by name",
                &[("after", &["x"]), ("x", &["y"]), ("y", &["x"])],
                &[("after", 0), ("x", 0), ("y", 1)],
            ),
            ("one that needs itself", &[("a", &["a"])], &[("a", 0)]),
            (
                "one need named twice",
                &[("a", &[]), ("b", &["a", "a"])],
                &[("a", 0), ("b", 1)],
            ),
        ];
        for (case, stages, want) in cases {
            let stages = graph(stages);
            let columns = columns_by_needs(&stages, |needs| needs);
            let columns: Vec<(&str, usize)> = (columns.iter())
                .map(|(name, column)| (name.as_str(), *column))
                .collect();
            assert_eq!(columns, want, "{case}");
        }
    }

    /// Each of `stages` with its needs, by name.
    fn graph(stages: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        let needs = |of: &[&str]| of.iter().map(|need| need.to_string()).collect();
        (stages.iter())
            .map(|(name, of)| (name.to_string(), needs(of)))
            .collect()
    }

    /// THE LONGEST CHAIN OF NEEDS, from the first on it to the last: of two as long the one that comes first
    /// where they part, whichever of them ends first by name, and a longer one before any that comes first.
    /// A need that names no stage is no part of one. Where stages need one another there is none, and one of
    /// them is named.
    #[test]
    fn the_longest_chain_is_the_first_of_those_as_long_or_a_stage_of_the_circle() {
        type Row = (
            &'static str,
            &'static [(&'static str, &'static [&'static str])],
            Result<&'static [&'static str], &'static str>,
        );
        // (the case, each stage with its needs, the chain or the stage a circle is met at)
        let cases: [Row; 12] = [
            ("none", &[], Ok(&[])),
            ("one", &[("a", &[])], Ok(&["a"])),
            (
                "two that need nothing",
                &[("b", &[]), ("a", &[])],
                Ok(&["a"]),
            ),
            (
                "a line against the names' order",
                &[("a", &["b"]), ("b", &["c"]), ("c", &[])],
                Ok(&["c", "b", "a"]),
            ),
            (
                "a longer one that comes later by name",
                &[
                    ("a", &[]),
                    ("b", &["a"]),
                    ("x", &[]),
                    ("y", &["x"]),
                    ("z", &["y"]),
                ],
                Ok(&["x", "y", "z"]),
            ),
            (
                "two as long that part at the last, their names compared as text",
                &[("a", &[]), ("b", &["a"]), ("c2", &["b"]), ("c10", &["b"])],
                Ok(&["a", "b", "c10"]),
            ),
            (
                "two as long that part at the first, the first of which ends last by name",
                &[("a", &[]), ("b", &[]), ("y", &["b"]), ("z", &["a"])],
                Ok(&["a", "z"]),
            ),
            (
                "two as long that part at the first and meet again, the later need named first",
                &[("a", &[]), ("b", &[]), ("z", &["b", "a"])],
                Ok(&["a", "z"]),
            ),
            (
                "a need that names none of them",
                &[("a", &["gone"]), ("b", &["a", "gone"])],
                Ok(&["a", "b"]),
            ),
            (
                "a circle, one behind it and a longer line beside it",
                &[
                    ("a", &[]),
                    ("b", &["a"]),
                    ("c", &["b"]),
                    ("d", &["c"]),
                    ("e", &["y"]),
                    ("x", &["y"]),
                    ("y", &["x"]),
                ],
                Err("y"),
            ),
            ("one that needs itself", &[("a", &["a"])], Err("a")),
            (
                "one need named twice",
                &[("a", &[]), ("b", &["a", "a"])],
                Ok(&["a", "b"]),
            ),
        ];
        for (case, stages, want) in cases {
            let stages = graph(stages);
            let chain = longest_chain(&stages, |needs| needs);
            let chain = (chain.as_ref())
                .map(|chain| chain.iter().map(|name| name.as_str()).collect::<Vec<_>>())
                .map_err(|name| name.as_str());
            assert_eq!(chain, want.map(<[&str]>::to_vec), "{case}");
        }
    }
}
