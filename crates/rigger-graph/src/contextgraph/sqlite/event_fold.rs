//! What each event of the log means to the graph: the nodes and edges it makes, changes and ends,
//! written as SQL in the caller's transaction.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, OptionalExtension, Transaction};

use super::be;
use crate::contextgraph::{
    Error, KIND_ARCH_DECISION, KIND_ARTIFACT, KIND_CODE_ENTITY, KIND_DECISION, KIND_DESIGN_DOC,
    KIND_FILE, KIND_FINDING, KIND_HANDBOOK_RULE, KIND_LESSON, KIND_RATIONALE, REL_ABOUT,
    REL_GOVERNS, REL_RAISED, REL_SUPERSEDES, TIER_EXTRACTED, TYPE_ALIAS_DEFINED,
    TYPE_ALIAS_UNRESOLVED, TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING,
    TYPE_UNIT_INTEGRATED,
};
use crate::eventstore::{to_nanos, Event, Position};
use crate::spawn::{SpawnEvent, SpawnResult, TYPE_SPAWN_RESULT};

pub(super) fn fold_event(tx: &Transaction, e: &Event, project: &str) -> Result<(), Error> {
    // The edge's bi-temporal valid-time is when the fact became true (the event's
    // caller-supplied valid_from), not the ingest time.
    let at = to_nanos(e.valid_from);
    match e.type_.as_str() {
        TYPE_DECISION_MADE => {
            // A receipt of what an orchestrator's reader was given (spec 245) is the loop's own record
            // of itself, and no decision to look up: it folds to nothing (fold rule 8).
            if rigger_domain::telling::receipt_of(e).is_some() {
                return Ok(());
            }
            let d: crate::contextgraph::DecisionMade =
                serde_json::from_slice(&e.data).map_err(be)?;
            ensure_node(
                tx,
                &d.id,
                KIND_DECISION,
                &[("summary", &d.summary)],
                project,
            )?;
            // De-noise (spec 43): the graph models the TARGET PROJECT, not the loop's own
            // machinery, so no fold produces a KIND_AGENT node or an agent-attribution edge.
            // The acting persona (event actor) is NOT projected - the decision's CONTENT and its
            // GOVERNS edges to the code it concerns are what the graph is about. The actor stays
            // in the log for metrics and the run-tree, which read events, not this projection.
            for path in &d.governs {
                let canonical = resolve_in_tx(tx, path);
                ensure_node(tx, &canonical, KIND_ARTIFACT, &[], project)?;
                add_edge(
                    tx,
                    &d.id,
                    &canonical,
                    REL_GOVERNS,
                    at,
                    e.position,
                    project,
                    TIER_EXTRACTED,
                )?;
            }
            if let Some(superseded) = crate::contextgraph::superseded(&d.supersedes) {
                ensure_node(tx, superseded, KIND_DECISION, &[], project)?;
                add_edge(
                    tx,
                    &d.id,
                    superseded,
                    REL_SUPERSEDES,
                    at,
                    e.position,
                    project,
                    TIER_EXTRACTED,
                )?;
                // Invalidate (never delete) the governing edges the superseded decision
                // asserted - scoped to this project's edges, so a shared-backend fold never
                // touches another project's edge that happens to share the from_id.
                tx.execute(
                    "UPDATE edges SET valid_to = ?1
                     WHERE from_id = ?2 AND rel = ?3 AND valid_to IS NULL AND project = ?4",
                    params![at, superseded, REL_GOVERNS, project],
                )
                .map_err(be)?;
            }
        }
        TYPE_UNIT_INTEGRATED => {
            let u: crate::contextgraph::UnitIntegrated =
                serde_json::from_slice(&e.data).map_err(be)?;
            // De-noise (spec 43): no KIND_UNIT node is projected (a unit is run machinery). But the
            // integrate still drives disposition-expiry below - the LIFECYCLE the fold owns, which
            // reads the finding's `$.unit` string attribute (a token, never a KIND_UNIT node) and
            // is therefore unaffected by dropping the unit node.
            // Disposition-expiry (spec 25, criterion 2 - the UPHELD-AND-ADDRESSED trigger's
            // INVALIDATE half): integrating a unit ADDRESSES every finding its review upheld,
            // so those findings are now resolved. The adjudicator's earlier SpawnResult marked
            // each upheld finding-of-this-unit (disposition=upheld, unit=<this unit>); expire
            // them now through the same shared authority the discard trigger uses. A finding
            // upheld for a DIFFERENT unit, or upheld here but re-raised under a later run, carries
            // no matching mark and is untouched - keeping the invalidation run-scoped by
            // construction. Collect the marked ids deterministically (ORDER BY id) before
            // mutating so the fold order never varies.
            //
            // Corrected (spec 86 criterion 2 round 3, arch-u86c2-r2-ensure-node-merge-silently-
            // narrows-spec25-disposition-mark-erasure): a re-raise no longer clears the mark via a
            // whole-blob COALESCE-replace - `ensure_node`'s `ON CONFLICT` now `json_patch`-MERGES
            // (spec 86 criterion 2 round 2, so evidence attrs survive an unrelated structural
            // re-fold). The run-scoping guarantee above ("upheld here but re-raised under a later
            // run... carries no matching mark") still holds, but for a DIFFERENT, more fragile
            // reason: `TYPE_REVIEW_FINDING`'s own `ensure_node` call (below) unconditionally
            // re-supplies `unit` (production's `ReviewFinding.unit` defaults to an empty string) on
            // EVERY fold including a re-raise, and json_patch OVERWRITES a key the incoming attrs
            // DO mention - so the re-raise still knocks this SELECT's `unit = ?2` out of matching.
            // `disposition` itself, which that same call never mentions, is NOT cleared any more
            // (json_patch preserves a key the incoming attrs leave unmentioned) and persists on the
            // node forever after a single upheld mark - harmless today only because nothing else
            // ever reads `$.disposition` (grepped), so a re-raised finding that later integrates
            // still correctly stays LIVE (the `unit` mismatch alone already prevents this SELECT
            // from matching it). If a future change ever narrows `TYPE_REVIEW_FINDING`'s own
            // `ensure_node` attrs to drop the near-always-empty `unit` key, this protection
            // disappears silently with every gate still green - see
            // `an_upheld_mark_never_expires_the_same_finding_re_raised_before_its_unit_integrates`'s
            // own updated doc below for the regression this guards.
            let marked: Vec<String> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT id FROM nodes
                          WHERE kind = ?1
                            AND json_extract(attrs, '$.disposition') = 'upheld'
                            AND json_extract(attrs, '$.unit') = ?2
                            AND project = ?3
                          ORDER BY id",
                    )
                    .map_err(be)?;
                let ids = stmt
                    .query_map(params![KIND_FINDING, u.unit, project], |r| {
                        r.get::<_, String>(0)
                    })
                    .map_err(be)?
                    .collect::<Result<_, _>>()
                    .map_err(be)?;
                ids
            };
            for fid in &marked {
                invalidate_finding_edges(tx, fid, at, project)?;
            }
        }
        TYPE_LESSON_LEARNED => {
            let l: crate::contextgraph::LessonLearned =
                serde_json::from_slice(&e.data).map_err(be)?;
            ensure_node(tx, &l.id, KIND_LESSON, &[("summary", &l.summary)], project)?;
            for path in crate::contextgraph::locations(&l.about, &l.file) {
                let canonical = resolve_in_tx(tx, path);
                ensure_node(tx, &canonical, KIND_ARTIFACT, &[], project)?;
                add_edge(
                    tx,
                    &l.id,
                    &canonical,
                    REL_ABOUT,
                    at,
                    e.position,
                    project,
                    TIER_EXTRACTED,
                )?;
            }
        }
        TYPE_REVIEW_FINDING => {
            // A review finding the lenses / adversary raise about a unit's files:
            // the cross-agent memory the three tiers communicate THROUGH. The finding
            // node carries the summary, the reviewer (`by`), and the unit; an ABOUT
            // edge ties it to each file it concerns, its `about` list and its `file`
            // (so a later reviewer grounded on those files reaches it the same way it
            // reaches the decisions that GOVERN them). De-noise (spec 43): the reviewer's provenance is NOT projected as a
            // KIND_AGENT node or a REL_RAISED edge - that agent attribution is run
            // machinery, not the target project. The `by` reviewer stays as a node
            // ATTRIBUTE on the finding (read by consumers off the content node), and the
            // event's actor stays in the log for metrics and the run-tree.
            let f: crate::contextgraph::ReviewFinding =
                serde_json::from_slice(&e.data).map_err(be)?;
            ensure_node(
                tx,
                &f.id,
                KIND_FINDING,
                &[("summary", &f.summary), ("by", &f.by), ("unit", &f.unit)],
                project,
            )?;
            for path in crate::contextgraph::locations(&f.about, &f.file) {
                let canonical = resolve_in_tx(tx, path);
                ensure_node(tx, &canonical, KIND_ARTIFACT, &[], project)?;
                add_edge(
                    tx,
                    &f.id,
                    &canonical,
                    REL_ABOUT,
                    at,
                    e.position,
                    project,
                    TIER_EXTRACTED,
                )?;
            }
        }
        TYPE_SPAWN_RESULT => {
            // Disposition-expiry (spec 25, criterion 1 - the DISCARD trigger): an
            // adjudicator's recorded result is where a review's findings are RESOLVED. A
            // finding the adjudicator NAMES in its verdict line's `discarded` array is
            // DISCARDED, so invalidate (set valid_to, never delete - mirroring the
            // decision-supersession arm above) its RAISED / ABOUT edges; the live `subgraph`
            // filter (valid_to IS NULL) then prunes it so agents ground on LIVE findings only.
            //
            // Keying on the EXPLICIT `discarded` finding ids - a field production sets on
            // every real finding (`data.id`, stamped back into the verdict by the
            // adjudicator) - is deliberate on two counts. (1) It fires against what
            // production records: a real finding carries NO `$.unit` attr (cmd_emit / the MCP
            // server stamp only `meta.spawn`, and `ReviewFinding.unit` defaults empty), so a
            // fold keyed on `json_extract(attrs,'$.unit')` would match nothing and expire
            // nothing. (2) It never over-invalidates: the discard is NOT the complement of
            // `upheld` (56/234 adjudications approve with no `upheld` at all), so a verdict
            // that omits `upheld` never sweeps a review's still-open findings, and a reject's
            // own motivating findings stay live for the remediation unless the adjudicator
            // explicitly discarded them. The disposition is read through the single
            // `SpawnResult::adjudication` authority the review-quality metric also reads (it
            // self-gates on the adjudicator role, so a non-adjudicator result yields nothing),
            // keeping the graph and the metric on one story. An unparseable result
            // graceful-skips (mirroring the metrics fold), so one malformed event never wedges
            // a whole rebuild.
            if let Ok(res) = SpawnResult::from_event(e) {
                if let Some(adj) = res.adjudication() {
                    // Determinism (no HashMap iteration): the discarded ids through a BTreeSet,
                    // so the invalidations run in a fixed id order whatever order the verdict
                    // array listed them.
                    let discarded: BTreeSet<String> = adj.discarded.into_iter().collect();
                    for fid in &discarded {
                        // Invalidate the discarded finding's provenance (RAISED) and file
                        // (ABOUT) edges through the shared single authority below.
                        invalidate_finding_edges(tx, fid, at, project)?;
                    }
                    // Disposition-expiry (spec 25, criterion 2 - the UPHELD-AND-ADDRESSED
                    // trigger's MARK half): a finding the adjudicator UPHELD is not yet
                    // resolved - it is resolved only when the unit that owns it INTEGRATES and
                    // addresses it. So MARK each upheld finding with its disposition and the
                    // unit it belongs to (the adjudicator spawn id's unit token, the same split
                    // metrics.rs reads), and let the TYPE_UNIT_INTEGRATED arm invalidate it on
                    // integration. json_set MERGES the two keys into the finding's existing
                    // attrs so its summary / by survive - an upheld-but-not-yet-integrated
                    // finding still renders live in grounding until its unit lands. The guard
                    // `kind = KIND_FINDING` keeps a stray upheld id from stamping another node.
                    let unit = res.id.split('/').next().unwrap_or(&res.id);
                    let upheld: BTreeSet<String> = adj.upheld.into_iter().collect();
                    for fid in &upheld {
                        tx.execute(
                            "UPDATE nodes
                                SET attrs = json_set(
                                    COALESCE(attrs, '{}'), '$.disposition', 'upheld', '$.unit', ?2)
                              WHERE id = ?1 AND kind = ?3 AND project = ?4",
                            params![fid, unit, KIND_FINDING, project],
                        )
                        .map_err(be)?;
                    }
                }
            }
        }
        TYPE_ALIAS_DEFINED => {
            let a: crate::contextgraph::AliasDefined =
                serde_json::from_slice(&e.data).map_err(be)?;
            tx.execute(
                "INSERT INTO aliases (alias, canonical_id) VALUES (?1, ?2)
                 ON CONFLICT(alias) DO UPDATE SET canonical_id = excluded.canonical_id",
                params![a.alias, a.canonical],
            )
            .map_err(be)?;
        }
        TYPE_ALIAS_UNRESOLVED => {
            let a: crate::contextgraph::AliasUnresolved =
                serde_json::from_slice(&e.data).map_err(be)?;
            // Create the node and mark it unresolved for later merge (never drop).
            ensure_node(
                tx,
                &a.mention,
                KIND_ARTIFACT,
                &[("unresolved", "true")],
                project,
            )?;
        }
        // De-noise (spec 43): a run's machinery - a touched file (`FileTouched`), a gate's verdict, a
        // unit's start - is not the target project's structure, so it projects no node and no edge.
        // Those events stay in the log, where metrics and the run-tree read them, until `rigger
        // reset --runs` moves an ended run's to the episode archive. A file's own node comes from
        // the code structure folds and from the decisions and findings about it.
        _ => {}
    }
    Ok(())
}

/// Invalidate (set `valid_to`, never delete - mirroring the decision-supersession arm) the
/// RAISED (provenance, into it) and ABOUT (file, out of it) edges of a RESOLVED finding, so the
/// live `subgraph` filter (`valid_to IS NULL`) stops returning it and agents ground on LIVE
/// findings only. Guarded by `EXISTS(KIND_FINDING)` so a stray id can never expire another node
/// kind's edges. This is the single edge-invalidation authority both disposition-expiry triggers
/// (spec 25) share: the DISCARD trigger on an adjudicator's result, and the UPHELD-AND-ADDRESSED
/// trigger on a unit's integration. Only edges that currently hold (`valid_to IS NULL`) are
/// touched, so an already-invalidated edge and a later run's fresh re-raise are both left alone.
fn invalidate_finding_edges(
    tx: &Transaction,
    fid: &str,
    at: i64,
    project: &str,
) -> Result<(), Error> {
    tx.execute(
        "UPDATE edges SET valid_to = ?1
         WHERE valid_to IS NULL
           AND project = ?6
           AND ((from_id = ?2 AND rel = ?3) OR (to_id = ?2 AND rel = ?4))
           AND EXISTS (SELECT 1 FROM nodes WHERE id = ?2 AND kind = ?5 AND project = ?6)",
        params![at, fid, REL_ABOUT, REL_RAISED, KIND_FINDING, project],
    )
    .map_err(be)?;
    Ok(())
}

/// Collapse a mention onto its canonical node via the alias table; an unknown
/// mention resolves to itself.
fn resolve_in_tx(tx: &Transaction, mention: &str) -> String {
    tx.query_row(
        "SELECT canonical_id FROM aliases WHERE alias = ?1",
        [mention],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_else(|| mention.to_string())
}

pub(super) fn ensure_node(
    tx: &Transaction,
    id: &str,
    kind: &str,
    attrs: &[(&str, &str)],
    project: &str,
) -> Result<(), Error> {
    let attr_json: Option<String> = if attrs.is_empty() {
        None
    } else {
        let map: BTreeMap<&str, &str> = attrs.iter().copied().collect();
        Some(serde_json::to_string(&map).map_err(be)?)
    };
    // The project scope (spec 28) is part of the node's identity: the conflict target is
    // (id, project), so the SAME id under a DIFFERENT project is a distinct row, never an
    // upsert over another project's node.
    //
    // One kind per (id, project): a more specific kind promotes a bare KIND_ARTIFACT and a later
    // KIND_ARTIFACT never demotes it ([`settled_kind`]), so the kind is a function of the source,
    // not of log interleaving. This is the single node-mutation authority, so the reconciliation
    // lives here rather than in a second UPDATE path.
    //
    // MERGE, never whole-blob replace: `json_patch` (RFC 7396) keeps every stored key the incoming
    // attrs do not mention. A second writer shares a node with this one - the spec-25
    // disposition-expiry mark (`$.disposition`/`$.unit`, a raw `json_set` on a KIND_FINDING node
    // `TYPE_REVIEW_FINDING` also writes) - which a re-raise therefore keeps; the
    // `TYPE_UNIT_INTEGRATED` arm's doc works out why run scoping still holds. Empty incoming attrs
    // (`excluded.attrs IS NULL`) leave the stored ones untouched.
    tx.execute(
        "INSERT INTO nodes (id, kind, attrs, project) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id, project) DO UPDATE SET
             attrs = CASE
                 WHEN excluded.attrs IS NULL THEN nodes.attrs
                 ELSE json_patch(COALESCE(nodes.attrs, '{}'), excluded.attrs)
             END,
             kind = CASE
                 WHEN nodes.kind = ?5 AND excluded.kind IN (?6, ?7, ?8, ?9, ?10, ?11)
                     THEN excluded.kind
                 ELSE nodes.kind
             END",
        params![
            id,
            kind,
            attr_json,
            project,
            KIND_ARTIFACT,
            PROMOTING_KINDS[0],
            PROMOTING_KINDS[1],
            PROMOTING_KINDS[2],
            PROMOTING_KINDS[3],
            PROMOTING_KINDS[4],
            PROMOTING_KINDS[5],
        ],
    )
    .map_err(be)?;
    record_assertion(tx, id, kind, attr_json.as_deref(), project)
}

/// The specific kinds that PROMOTE a bare [`KIND_ARTIFACT`] path node ([`ensure_node`]): each
/// proves what the path is - a source file, a code entity in one (spec 101: a decision may name
/// `<file>::<path>` before or after the definition folds), or a design-intent document.
const PROMOTING_KINDS: [&str; 6] = [
    KIND_FILE,
    KIND_CODE_ENTITY,
    KIND_DESIGN_DOC,
    KIND_ARCH_DECISION,
    KIND_HANDBOOK_RULE,
    KIND_RATIONALE,
];

/// The kind a node takes from assertions of `kinds`, in order: the first one, promoted from
/// [`KIND_ARTIFACT`] by the first [`PROMOTING_KINDS`] member after it - the rule [`ensure_node`]'s
/// upsert applies one assertion at a time.
fn settled_kind<'k>(kinds: impl IntoIterator<Item = &'k str>) -> Option<&'k str> {
    kinds.into_iter().fold(None, |settled, k| match settled {
        Some(KIND_ARTIFACT) if PROMOTING_KINDS.contains(&k) => Some(k),
        None => Some(k),
        kept => kept,
    })
}

/// Record the log's assertion of the node `id` as `kind` with `attrs` (identity-empty: no later
/// generation retracts it), merging `attrs` into the one it recorded before and keeping the kind
/// it settled ([`settled_kind`]).
fn record_assertion(
    tx: &Transaction,
    id: &str,
    kind: &str,
    attrs: Option<&str>,
    project: &str,
) -> Result<(), Error> {
    let recorded: Option<String> = tx
        .query_row(
            "SELECT kind FROM node_assertions
              WHERE project = ?1 AND identity = '' AND node_id = ?2",
            params![project, id],
            |r| r.get(0),
        )
        .optional()
        .map_err(be)?;
    let settled = match &recorded {
        Some(recorded) => settled_kind([recorded.as_str(), kind]).unwrap_or(kind),
        None => kind,
    };
    tx.execute(
        "INSERT INTO node_assertions (project, identity, generation, node_id, kind, attrs)
         VALUES (?1, '', '', ?2, ?3, ?4)
         ON CONFLICT (project, identity, node_id) DO UPDATE SET
             kind = excluded.kind,
             attrs = CASE
                 WHEN excluded.attrs IS NULL THEN node_assertions.attrs
                 ELSE json_patch(COALESCE(node_assertions.attrs, '{}'), excluded.attrs)
             END",
        params![project, id, settled, attrs],
    )
    .map(drop)
    .map_err(be)
}

/// Assert a live edge, UPSERT-LIVE (spec 40): at most one live edge per
/// `(from_id, to_id, rel, tier, project)`. Every fold arm re-asserts relationships over time - a
/// `FileTouched` refolds `agent --TOUCHES--> file` on EVERY touch, a re-run refolds `GOVERNS` /
/// `ABOUT`, and so on. A bare `INSERT ... valid_to = NULL` therefore accreted an identical live
/// row per fold, bloating the graph and the grounding slice injected into every prompt. So before
/// inserting, look for the existing LIVE edge with this exact key: if one is present, record the
/// latest assertion in place - bump `source` to the newest position, keep the EARLIEST `valid_from`
/// (the fact has held since it first became true) - and add NO row; otherwise INSERT as before.
///
/// Keyed on LIVE edges only (`valid_to IS NULL`), so it never suppresses a legitimate re-assertion
/// AFTER an invalidation: a superseded `GOVERNS` (its `valid_to` set) that is later re-asserted
/// correctly folds a NEW live edge. Dedup collapses only EXACT duplicates (identical
/// `from`/`to`/`rel`/`tier`), so it never merges two DISTINCT edges - the safe superset is
/// preserved. `max`/`min` are the scalar SQLite functions, making the update order-independent so a
/// rebuild from the log re-derives byte-identical provenance regardless of fold order. This one
/// localized change dedups every fold arm at once, without touching a single call site.
pub(super) fn add_edge(
    tx: &Transaction,
    from: &str,
    to: &str,
    rel: &str,
    at: i64,
    src: Position,
    project: &str,
    tier: &str,
) -> Result<i64, Error> {
    let live: Option<i64> = tx
        .query_row(
            "UPDATE edges SET source = max(source, ?5), valid_from = min(valid_from, ?4)
             WHERE from_id = ?1 AND to_id = ?2 AND rel = ?3 AND tier = ?7 AND project = ?6
               AND valid_to IS NULL
             RETURNING id",
            params![from, to, rel, at, src as i64, project, tier],
            |r| r.get(0),
        )
        .optional()
        .map_err(be)?;
    if let Some(id) = live {
        return Ok(id);
    }
    tx.query_row(
        "INSERT INTO edges (from_id, to_id, rel, valid_from, valid_to, source, project, tier)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7)
         RETURNING id",
        params![from, to, rel, at, src as i64, project, tier],
        |r| r.get(0),
    )
    .map_err(be)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{
        apply_decision_by, edge_projects, event_at, live_governs, node_projects,
        projection_but_ledger, raw_rows,
    };
    use super::super::Projector;
    use super::*;
    use std::time::UNIX_EPOCH;
    // Machinery kinds/rels the fold no longer projects (spec 43 de-noise): imported here because
    // only these tests - which PROVE the machinery is gone - still name them. REL_RAISED stays in
    // the module-level import (invalidate_finding_edges still references it).
    use crate::contextgraph::{
        KIND_AGENT, KIND_GATE, KIND_UNIT, META_ACTOR, REL_ASSIGNED_TO, REL_BLOCKS, REL_DECIDED,
        REL_GATED_BY, REL_TOUCHES, TYPE_FILE_TOUCHED, TYPE_GATE_VERDICT, TYPE_UNIT_STARTED,
    };
    use crate::test_support::{
        apply_decision, apply_governs_at, apply_json, edge_tier, RecordsRead,
    };

    #[test]
    fn supersession_invalidates_the_old_governing_edge() {
        let p = Projector::open(":memory:", "test").unwrap();
        apply_decision(&p, 1, "d1", "old", &["mod.rs"], "");
        apply_decision(&p, 2, "d2", "new", &["mod.rs"], "d1");
        let g = p.subgraph(&["mod.rs".to_string()], 2).unwrap();
        let governs: Vec<(&str, &str)> = g
            .edges
            .iter()
            .filter(|e| e.rel == REL_GOVERNS)
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        assert!(
            governs.contains(&("d2", "mod.rs")),
            "d2 currently governs mod.rs"
        );
        assert!(
            !governs.contains(&("d1", "mod.rs")),
            "d1's GOVERNS edge was invalidated"
        );
    }

    /// Every node as `(id, kind)`.
    type NodeKinds = Vec<(String, String)>;
    /// Every live edge as `(from, rel, to)`.
    type LiveEdges = Vec<(String, String, String)>;

    /// Every node's `(id, kind)` and every LIVE edge's `(from, rel, to)`, read straight from the
    /// tables. Unlike a seeded `subgraph`, this sees the WHOLE graph, so a test can prove a node
    /// kind or edge rel is ABSENT everywhere (a seeded neighborhood could only prove local absence).
    fn all_nodes_edges(p: &Projector) -> (NodeKinds, LiveEdges) {
        let conn = p.conn.lock().unwrap();
        let nodes = {
            let mut s = conn
                .prepare("SELECT id, kind FROM nodes ORDER BY id")
                .unwrap();
            s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let edges = {
            let mut s = conn
                .prepare(
                    "SELECT from_id, rel, to_id FROM edges
                     WHERE valid_to IS NULL ORDER BY from_id, rel, to_id",
                )
                .unwrap();
            s.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        (nodes, edges)
    }

    #[test]
    fn re_asserted_governs_folds_to_one_live_edge_with_latest_provenance() {
        // Spec 40 criterion 1 (demonstrated over the surviving GOVERNS edge after the spec 43
        // de-noise dropped the old TOUCHES machinery vehicle): every re-fold of a decision that
        // GOVERNS a file re-asserts `decision --GOVERNS--> file`, and the old bare-insert fold
        // appended a fresh live row per assertion (measured worst case: 45 identical live rows for
        // a single relationship). The upsert-live fold collapses a re-assertion into the ONE
        // existing live edge, bumping its provenance to the LATEST assertion (source) and keeping
        // the EARLIEST valid_from - so N re-assertions yield exactly ONE live edge, while a
        // DIFFERENT decision or a DIFFERENT file still folds its own distinct live edge (dedup
        // removes only EXACT (from, rel, to, tier) duplicates).
        let p = Projector::open(":memory:", "test").unwrap();

        // d1 governs src/f.rs four times (positions 10..=13; valid_from 100..=400s).
        apply_governs_at(&p, 10, "d1", "src/f.rs", 100);
        apply_governs_at(&p, 11, "d1", "src/f.rs", 200);
        apply_governs_at(&p, 12, "d1", "src/f.rs", 300);
        apply_governs_at(&p, 13, "d1", "src/f.rs", 400);

        // A DIFFERENT decision and a DIFFERENT file each fold their own distinct live edge.
        apply_governs_at(&p, 14, "d2", "src/f.rs", 500);
        apply_governs_at(&p, 15, "d1", "src/g.rs", 600);

        let f = to_nanos(UNIX_EPOCH + std::time::Duration::from_secs(100));
        let g = to_nanos(UNIX_EPOCH + std::time::Duration::from_secs(600));
        let b = to_nanos(UNIX_EPOCH + std::time::Duration::from_secs(500));
        assert_eq!(
            live_governs(&p),
            vec![
                // d1->f collapsed from FOUR folds to ONE: source = latest (13), valid_from = earliest.
                ("d1".to_string(), "src/f.rs".to_string(), 13, f),
                // a different FILE is a distinct edge, untouched by the d1->f dedup.
                ("d1".to_string(), "src/g.rs".to_string(), 15, g),
                // a different DECISION is a distinct edge, untouched by the d1->f dedup.
                ("d2".to_string(), "src/f.rs".to_string(), 14, b),
            ],
            "N re-assertions of one relationship collapse to ONE live edge (source=latest, valid_from=earliest); a different decision/file keeps its own distinct live edge"
        );
    }

    #[test]
    fn a_re_assertion_after_invalidation_folds_a_new_live_edge_dedup_keys_on_live_edges_only() {
        // Spec 40 criterion 2: the upsert-live fold keys on LIVE edges ONLY - `add_edge`'s dedup
        // UPDATE carries `AND valid_to IS NULL`. So it collapses a re-assertion into an EXISTING
        // live edge, but NEVER suppresses a legitimate re-assertion of a relationship that has since
        // been INVALIDATED. Drive the GOVERNS supersession path: d1 governs mod.rs (live), d2
        // supersedes d1 (stamping valid_to on d1's GOVERNS edge - invalidated, not deleted), then d1
        // is re-asserted. Because the one prior d1->mod.rs GOVERNS edge is invalidated, the dedup
        // UPDATE matches no live row and the fold INSERTs a NEW live edge, retained beside the dead
        // one. Were the dedup keyed on ALL edges instead of live-only, the re-assertion would be
        // swallowed into the invalidated row and no live edge would exist - the relationship would
        // be silently lost.
        //
        // The structural re-extraction variant of live-only scoping (a superseded
        // CONTAINS/REFERENCES edge re-asserted by a fresh batch) is already exercised by
        // `re_extraction_supersedes_a_files_prior_structural_edges_without_deleting_them`; the
        // GOVERNS supersession path here is the demonstration unique to this criterion. Scope is
        // strictly criterion 2 (live-only scoping): it does NOT own the TOUCHES re-assert fold
        // (criterion 1) nor the rebuild-collapse of pre-existing duplicates (criterion 3).
        let p = Projector::open(":memory:", "test").unwrap();

        // d1 governs mod.rs, then d2 supersedes d1 - stamping valid_to on d1's GOVERNS edge.
        apply_decision(&p, 1, "d1", "v1", &["mod.rs"], "");
        apply_decision(&p, 2, "d2", "v2", &[], "d1");

        // Precondition: exactly ONE d1->mod.rs GOVERNS edge exists and it is now INVALIDATED
        // (valid_to set), so NO live d1->mod.rs GOVERNS edge remains for the dedup to key on.
        let after_supersede: Vec<_> = edges_from(&p, "d1")
            .into_iter()
            .filter(|t| t.1 == REL_GOVERNS && t.0 == "mod.rs")
            .collect();
        assert_eq!(
            after_supersede.len(),
            1,
            "precondition: one d1->mod.rs GOVERNS edge after supersession; got {after_supersede:?}"
        );
        assert!(
            after_supersede[0].2.is_some(),
            "precondition: the supersession invalidated d1's GOVERNS edge (valid_to set); got {after_supersede:?}"
        );
        assert!(
            !p.subgraph(&["mod.rs".to_string()], 2)
                .unwrap()
                .edges
                .iter()
                .any(|e| e.rel == REL_GOVERNS && e.from == "d1"),
            "precondition: the invalidated edge is absent from the live view before the re-assertion"
        );

        // d1 is re-asserted at a later position - a legitimate re-assertion after invalidation.
        apply_decision(&p, 3, "d1", "v1", &["mod.rs"], "");

        // Live-only scoping: the dedup did NOT collapse the re-assertion into the dead row. A NEW
        // live edge is folded and RETAINED beside the invalidated one - exactly ONE historical +
        // ONE live d1->mod.rs GOVERNS edge.
        let after_reassert: Vec<_> = edges_from(&p, "d1")
            .into_iter()
            .filter(|t| t.1 == REL_GOVERNS && t.0 == "mod.rs")
            .collect();
        assert_eq!(
            after_reassert.len(),
            2,
            "the re-assertion folds a NEW row beside the invalidated one, not swallowed into it; got {after_reassert:?}"
        );
        assert_eq!(
            after_reassert.iter().filter(|t| t.2.is_none()).count(),
            1,
            "exactly ONE d1->mod.rs GOVERNS edge is live after the re-assertion; got {after_reassert:?}"
        );
        assert_eq!(
            after_reassert.iter().filter(|t| t.2.is_some()).count(),
            1,
            "the prior invalidated edge is retained (valid_to stamped), never overwritten; got {after_reassert:?}"
        );

        // The live view a grounding consumer reads once again shows d1 governing mod.rs - the
        // re-assertion took effect through a fresh live edge, not the suppressed dead one.
        assert!(
            p.subgraph(&["mod.rs".to_string()], 2)
                .unwrap()
                .edges
                .iter()
                .any(|e| e.rel == REL_GOVERNS && e.from == "d1" && e.to == "mod.rs"),
            "the re-asserted d1->mod.rs GOVERNS edge is LIVE in the projection"
        );
    }

    /// A RECEIPT FOLDS TO NOTHING (spec 245): what an orchestrator's reader was given is the loop's own
    /// record, so the graph holds no decision of it, while the same kind of record without rigger's
    /// mark, as `rigger emit` sends one, is a decision like any other.
    #[test]
    fn a_receipt_of_what_a_reader_was_given_folds_to_no_decision() {
        use rigger_domain::run::stamp::META_RIGGERS_OWN;
        use rigger_domain::telling::receipt;
        let p = Projector::open(":memory:", "test").unwrap();
        let entered = |position: u64| {
            let given = [("m-1".to_string(), 1)];
            let mut entered = receipt("1", "a-group", "s", &given, Vec::new());
            entered.position = position;
            entered
        };
        let mut emitted = entered(2);
        emitted.meta.remove(META_RIGGERS_OWN);
        crate::test_support::folds(&p, &[entered(1), emitted.clone()]);
        let decisions = p.nodes_of_kind(KIND_DECISION).unwrap();
        let ids: Vec<String> = decisions.into_iter().map(|node| node.id).collect();
        assert_eq!(ids, [rigger_domain::run::graph_node_id(&emitted).unwrap()]);
    }

    /// Every edge from `from`, as `(to, rel, valid_to)`, read STRAIGHT from the table - INCLUDING
    /// invalidated rows (a set `valid_to`) that the live `subgraph` filter hides. This is what lets
    /// a test prove supersede-not-delete: a superseded edge is RETAINED with `valid_to` stamped, so
    /// a historical / as-of reader still reaches it, not removed.
    fn edges_from(p: &Projector, from: &str) -> Vec<(String, String, Option<i64>)> {
        raw_rows(
            p,
            "SELECT to_id, rel, valid_to FROM edges
             WHERE from_id = ?1 ORDER BY rel, to_id, valid_from",
            [from],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?)),
        )
    }

    #[test]
    fn folding_each_episodic_type_writes_its_applied_row_and_leaves_the_projection_unchanged() {
        // Spec 107, criterion 1 (THE CLASSES ARE ONE TABLE): an episodic type is one whose fold
        // changes neither the live projection nor the fold state, `FileTouched` and `GateVerdict`
        // through their no-op arms and the rest through none. Over a graph a decision seeds,
        // folding one event of each type of `retention::EPISODIC_TYPES`, its payload naming the
        // file the decision governs, leaves every table but `applied` row for row as it stood and
        // adds exactly its own position to `applied`.
        let p = Projector::open(":memory:", "test").unwrap();
        let mut pos = 1;
        apply_decision(&p, pos, "d1", "keep", &["src/combat/hit.rs"], "");
        let seeded = projection_but_ledger(&p);
        for table in ["nodes: ", "edges: ", "node_assertions: "] {
            assert!(
                seeded.iter().any(|row| row.starts_with(table)),
                "the seeded projection holds rows of {table}so an unchanged dump proves something"
            );
        }
        for type_ in rigger_domain::retention::EPISODIC_TYPES {
            pos += 1;
            let mut applied: Vec<i64> = raw_rows(
                &p,
                "SELECT position FROM applied ORDER BY position",
                [],
                |r| r.get(0),
            );
            apply_json(
                &p,
                pos,
                type_,
                serde_json::json!({
                    "id": "e1", "unit": "u1", "by": "rust-engineer", "path": "src/combat/hit.rs",
                    "gate": "cargo test", "pass": true, "artifact": "src/combat/hit.rs",
                }),
            );
            assert_eq!(
                projection_but_ledger(&p),
                seeded,
                "folding {type_} changes no table but applied"
            );
            applied.push(i64::try_from(pos).unwrap());
            let after: Vec<i64> = raw_rows(
                &p,
                "SELECT position FROM applied ORDER BY position",
                [],
                |r| r.get(0),
            );
            assert_eq!(
                after, applied,
                "folding {type_} adds exactly its own applied row"
            );
        }
    }

    #[test]
    fn a_blast_radius_computed_event_folds_to_nothing_idempotently() {
        // spec 16 unit 3: BlastRadiusComputed is PURE AUDIT - the projector matches no fold arm
        // for it (it falls to the `_ => {}` sink), so it adds NO node and NO edge, and re-applying
        // the SAME position (a replay) stays a no-op. This is what lets the audit ride the shared
        // stream without perturbing the context graph the reviewers read.
        let p = Projector::open(":memory:", "test").unwrap();
        let payload = serde_json::json!({
            "id": "u1",
            "unit": "u1",
            "precise": ["a.rs"],
            "safe": ["a.rs", "b.rs"],
            "serialize": false,
            "index_stamp": "h/v",
        });
        let mut e = Event::new(
            crate::metrics::TYPE_BLAST_RADIUS_COMPUTED,
            serde_json::to_vec(&payload).unwrap(),
        );
        e.position = 1;
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        crate::test_support::folds(&p, std::slice::from_ref(&e)); // same position, replayed: still a no-op
        for seed in [["u1"], ["a.rs"], ["b.rs"]] {
            let g = p
                .subgraph(&seed.iter().map(|s| s.to_string()).collect::<Vec<_>>(), 2)
                .unwrap();
            assert!(
                g.nodes.is_empty() && g.edges.is_empty(),
                "a BlastRadiusComputed event folds to no node/edge; got {g:?}"
            );
        }
    }

    #[test]
    fn decision_fold_projects_no_agent_node_or_decided_edge() {
        // De-noise (spec 43): the acting persona is run machinery, not the target project, so a
        // DecisionMade - even carrying an event actor - projects NO KIND_AGENT node and NO REL_DECIDED
        // attribution edge. Its CONTENT survives: the decision node and its GOVERNS edge to the code.
        let p = Projector::open(":memory:", "test").unwrap();
        let payload = serde_json::json!({"id": "d1", "summary": "x", "governs": ["mod.rs"]});
        let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
        e.position = 1;
        e.meta.insert(META_ACTOR.to_string(), "agent-7".to_string());
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        let g = p.subgraph(&["d1".to_string()], 2).unwrap();
        // Content survives.
        assert!(
            g.nodes
                .iter()
                .any(|n| n.id == "d1" && n.kind == KIND_DECISION),
            "the decision content node survives the de-noise"
        );
        assert!(
            g.edges
                .iter()
                .any(|x| x.rel == REL_GOVERNS && x.from == "d1" && x.to == "mod.rs"),
            "the decision's GOVERNS edge to the code it concerns survives"
        );
        // Machinery is gone.
        assert!(
            !g.nodes.iter().any(|n| n.kind == KIND_AGENT),
            "no KIND_AGENT node is projected for the acting persona"
        );
        assert!(
            !g.edges.iter().any(|x| x.rel == REL_DECIDED),
            "no REL_DECIDED agent-attribution edge is projected"
        );
    }

    #[test]
    fn review_finding_creates_a_finding_node_about_each_file() {
        // A ReviewFinding folds into a KIND_FINDING node carrying its summary (and the reviewer
        // as a node ATTRIBUTE), and an ABOUT edge to each file it concerns. The finding is
        // reachable from the file it is ABOUT - the same traversal that returns the decisions
        // GOVERNING the file - so a later reviewer grounded on that file retrieves it through the
        // graph, not via hand-threaded prompts. De-noise (spec 43): the reviewer's provenance is
        // NOT projected as a KIND_AGENT node or a REL_RAISED edge (that agent attribution is run
        // machinery); the `by` reviewer remains only as the finding node's `by` attribute.
        let p = Projector::open(":memory:", "test").unwrap();
        let payload = serde_json::json!({
            "id": "f1",
            "by": "tech-lens",
            "unit": "u1",
            "summary": "the new path skips the buffer authority",
            "about": ["combat.rs"],
        });
        let mut e = Event::new(TYPE_REVIEW_FINDING, serde_json::to_vec(&payload).unwrap());
        e.position = 1;
        crate::test_support::folds(&p, std::slice::from_ref(&e));

        // Reachable from the file it is ABOUT.
        let g = p.subgraph(&["combat.rs".to_string()], 2).unwrap();
        let n = g
            .nodes
            .iter()
            .find(|n| n.id == "f1")
            .expect("the finding node is reachable from the file it is ABOUT");
        assert_eq!(n.kind, KIND_FINDING);
        assert_eq!(
            n.attrs.get("summary").map(String::as_str),
            Some("the new path skips the buffer authority")
        );
        assert_eq!(n.attrs.get("by").map(String::as_str), Some("tech-lens"));
        assert!(
            g.edges
                .iter()
                .any(|x| x.rel == REL_ABOUT && x.from == "f1" && x.to == "combat.rs"),
            "ABOUT(f1 -> combat.rs)"
        );
        // Machinery is gone: no reviewer agent node, no RAISED attribution edge.
        assert!(
            !g.nodes.iter().any(|n| n.kind == KIND_AGENT),
            "no KIND_AGENT node is projected for the reviewer"
        );
        assert!(
            !g.edges.iter().any(|x| x.rel == REL_RAISED),
            "no REL_RAISED agent-attribution edge is projected"
        );
    }

    /// A finding or lesson naming its location by `file`, with a line or without, is reached from
    /// that file's node as one naming it in `about` is (op-105-every-finding-reaches-the-graph):
    /// the fold reads the file as one more `about` reference, a cited line folding onto the file.
    #[test]
    fn a_record_naming_its_file_is_reached_from_that_files_node() {
        let p = Projector::open(":memory:", "test").unwrap();
        let events = [
            event_at(
                TYPE_REVIEW_FINDING,
                br#"{"id":"f-line","summary":"s","file":"src/combat.rs","line":12}"#,
                1,
            ),
            event_at(
                TYPE_REVIEW_FINDING,
                br#"{"id":"f-cited","summary":"s","file":"src/combat.rs:40-44"}"#,
                2,
            ),
            event_at(
                TYPE_LESSON_LEARNED,
                br#"{"id":"l-file","summary":"s","file":"src/combat.rs"}"#,
                3,
            ),
        ];
        crate::test_support::folds(&p, &events);

        let g = p.subgraph(&["src/combat.rs".to_string()], 2).unwrap();
        let mut about: Vec<&str> = g
            .edges
            .iter()
            .filter(|x| x.rel == REL_ABOUT && x.to == "src/combat.rs")
            .map(|x| x.from.as_str())
            .collect();
        about.sort_unstable();
        assert_eq!(
            about,
            ["f-cited", "f-line", "l-file"],
            "each record is ABOUT the file it names, reached from that file's node"
        );
    }

    #[test]
    fn review_finding_projects_no_raised_edge_even_with_an_event_actor() {
        // De-noise (spec 43): a ReviewFinding carrying an event actor still projects NO KIND_AGENT
        // node and NO REL_RAISED edge - the agent attribution is run machinery, dropped for both
        // the `by` reviewer and the actor override. Only the finding's CONTENT node survives.
        let p = Projector::open(":memory:", "test").unwrap();
        let payload = serde_json::json!({
            "id": "f1", "summary": "x", "about": ["a.rs"],
        });
        let mut e = Event::new(TYPE_REVIEW_FINDING, serde_json::to_vec(&payload).unwrap());
        e.position = 1;
        e.meta
            .insert(META_ACTOR.to_string(), "adversary".to_string());
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        let g = p.subgraph(&["f1".to_string()], 2).unwrap();
        assert!(
            g.nodes
                .iter()
                .any(|n| n.id == "f1" && n.kind == KIND_FINDING),
            "the finding content node survives the de-noise"
        );
        assert!(
            !g.nodes.iter().any(|n| n.kind == KIND_AGENT),
            "no KIND_AGENT node is projected for the actor"
        );
        assert!(
            !g.edges.iter().any(|x| x.rel == REL_RAISED),
            "no REL_RAISED edge is projected even when an event actor is present"
        );
    }

    /// Emit a ReviewFinding in the EXACT shape production records (the spec 11 review
    /// protocol): `{id, by, summary, about}` on the data, plus the emitting spawn's id on
    /// `meta.spawn` (the key `rigger emit` and the MCP server stamp on every real emit) -
    /// and NOTHING on `data.unit`, because a real finding never carries one. So a discard
    /// fold that keyed on a `$.unit` attr would match nothing here, exactly as it matches
    /// nothing in production; the fold must key on a field production actually sets.
    fn apply_review_finding(
        p: &Projector,
        pos: u64,
        id: &str,
        by: &str,
        spawn: &str,
        about: &[&str],
    ) {
        let payload = serde_json::json!({
            "id": id, "by": by, "summary": "x", "about": about,
        });
        let mut e = Event::new(TYPE_REVIEW_FINDING, serde_json::to_vec(&payload).unwrap())
            .with_meta(crate::spawn::META_SPAWN, spawn);
        e.position = pos;
        crate::test_support::folds(p, std::slice::from_ref(&e));
    }

    #[test]
    fn an_explicitly_discarded_finding_is_invalidated_upheld_and_undisposed_stay_live() {
        // Spec 25, criterion 1 (disposition-expiry, the DISCARD trigger): a finding the
        // adjudicator NAMES in its verdict line's `discarded` array is DISCARDED - folding
        // that adjudicator SpawnResult sets valid_to on the finding's RAISED/ABOUT edges
        // (invalidate, never delete - mirroring the decision-supersession arm), so the live
        // subgraph filter (valid_to IS NULL) stops returning it. The findings are emitted in
        // the EXACT production shape (id/by/summary/about + meta.spawn, NO data.unit), so this
        // proves the fold fires against what production actually records, not a hand-injected
        // unit attr. A finding the verdict UPHELD stays live, and so does a finding named in
        // NEITHER upheld NOR discarded: the discard keys on the explicit `discarded` array,
        // never the complement of `upheld`, so a reject's own still-open motivating findings
        // survive for the remediation to see.
        let p = Projector::open(":memory:", "test").unwrap();
        apply_review_finding(&p, 1, "f-discard", "lens:tech", "u1/lens:tech#0", &["a.rs"]);
        apply_review_finding(&p, 2, "f-upheld", "lens:sdet", "u1/lens:sdet#0", &["a.rs"]);
        apply_review_finding(&p, 3, "f-open", "lens:tech", "u1/lens:tech#0", &["a.rs"]);

        // Before the verdict, every finding is reachable from the file it is ABOUT.
        let before = p.subgraph(&["a.rs".to_string()], 2).unwrap();
        for id in ["f-discard", "f-upheld", "f-open"] {
            assert!(
                before.nodes.iter().any(|n| n.id == id),
                "{id} present before the verdict"
            );
        }

        // The adjudicator UPHOLDS f-upheld and explicitly DISCARDS f-discard; f-open is named
        // in neither - a reject's still-open motivating finding that must survive.
        let verdict = r#"{"verdict":"reject","upheld":["f-upheld"],"discarded":["f-discard"],"cause":"genuine-defect"}"#;
        let mut e = crate::spawn::SpawnResult::ok("u1/adjudicator#0", verdict)
            .to_event()
            .unwrap();
        e.position = 4;
        crate::test_support::folds(&p, std::slice::from_ref(&e));

        let after = p.subgraph(&["a.rs".to_string()], 2).unwrap();
        assert!(
            !after.nodes.iter().any(|n| n.id == "f-discard"),
            "the explicitly discarded finding is pruned from the live subgraph (its edges were invalidated)"
        );
        assert!(
            !after
                .edges
                .iter()
                .any(|x| x.from == "f-discard" || x.to == "f-discard"),
            "no live edge touches the discarded finding"
        );
        assert!(
            after.nodes.iter().any(|n| n.id == "f-upheld"),
            "the UPHELD finding stays live"
        );
        assert!(
            after.nodes.iter().any(|n| n.id == "f-open"),
            "a finding named in NEITHER upheld nor discarded stays live - the discard keys on \
             the explicit `discarded` array, never the complement of upheld"
        );
    }

    #[test]
    fn a_verdict_that_names_no_discarded_array_expires_nothing() {
        // The over-invalidation the discard MUST NOT do (spec 25 c1): the discard set is the
        // EXPLICIT `discarded` array, never the complement of `upheld`. An approve that
        // upholds one finding and names no `discarded` array expires NOTHING - every finding
        // the review raised, upheld or not, stays live. Real verdicts routinely omit `upheld`
        // entirely (56/234 adjudications approve with none), so a complement-of-upheld fold
        // would sweep a whole review here; keying on `discarded` cannot.
        let p = Projector::open(":memory:", "test").unwrap();
        apply_review_finding(&p, 1, "f-kept", "lens:tech", "u1/lens:tech#0", &["a.rs"]);
        apply_review_finding(
            &p,
            2,
            "f-also-kept",
            "lens:sdet",
            "u1/lens:sdet#0",
            &["a.rs"],
        );

        let verdict = r#"{"verdict":"approve","upheld":["f-kept"]}"#;
        let mut e = crate::spawn::SpawnResult::ok("u1/adjudicator#0", verdict)
            .to_event()
            .unwrap();
        e.position = 3;
        crate::test_support::folds(&p, std::slice::from_ref(&e));

        let after = p.subgraph(&["a.rs".to_string()], 2).unwrap();
        for id in ["f-kept", "f-also-kept"] {
            assert!(
                after.nodes.iter().any(|n| n.id == id),
                "{id} stays live - a verdict that names no `discarded` array expires nothing \
                 (the discard is never the complement of upheld)"
            );
        }
    }

    fn apply_adjudication(p: &Projector, pos: u64, spawn: &str, verdict: &str) {
        let mut e = crate::spawn::SpawnResult::ok(spawn, verdict)
            .to_event()
            .unwrap();
        e.position = pos;
        crate::test_support::folds(p, std::slice::from_ref(&e));
    }

    fn apply_unit_integrated(p: &Projector, pos: u64, unit: &str, commit: &str) {
        // Production shape: the conductor emits `{"id": <unit>, "commit": ...}` at every
        // UNIT_INTEGRATED site (the `id` key, NOT `unit`). Building it this way proves the
        // fold parses what production actually records, not a hand-tuned `unit` payload.
        apply_json(
            p,
            pos,
            TYPE_UNIT_INTEGRATED,
            serde_json::json!({"id": unit, "commit": commit}),
        );
    }

    #[test]
    fn an_upheld_finding_expires_when_its_unit_integrates_but_stays_live_until_then() {
        // Spec 25, criterion 2 (disposition-expiry, the UPHELD-AND-ADDRESSED trigger): a
        // finding the adjudicator UPHELD is RESOLVED once the unit that owns it INTEGRATES
        // (addresses it). The adjudicator's SpawnResult MARKS each upheld finding-of-unit
        // (disposition=upheld + the unit it belongs to) without invalidating; folding that
        // unit's TYPE_UNIT_INTEGRATED then sets valid_to on the marked finding's RAISED/ABOUT
        // edges, so the live subgraph filter (valid_to IS NULL) stops returning it. Two guards
        // this proves: an upheld finding whose unit has NOT integrated stays live (marking
        // alone expires nothing), and the trigger fires against the EXACT production payload -
        // the conductor emits UNIT_INTEGRATED with an `id` key, and the findings carry NO
        // `data.unit` (only the adjudicator spawn id names the unit), so a fold keyed on a
        // hand-injected `unit` attr would be vacuous here.
        let p = Projector::open(":memory:", "test").unwrap();
        // f-a is upheld for unit u1 (which will integrate); f-b is upheld for unit u2 (which
        // will NOT integrate). Emitted in production shape: id/by/summary/about + meta.spawn,
        // no data.unit. (After the spec 43 de-noise a finding carries only its ABOUT edge - the
        // RAISED agent-attribution edge is no longer projected - so integration invalidates ABOUT.)
        apply_review_finding(&p, 1, "f-a", "lens:sdet", "u1/lens:sdet#0", &["a.rs"]);
        apply_review_finding(&p, 2, "f-b", "lens:arch", "u2/lens:arch#0", &["b.rs"]);

        // Each unit's adjudicator UPHOLDS its finding. This MARKS the finding (records the
        // disposition and its owning unit, taken from the adjudicator spawn id) but must NOT
        // invalidate anything yet - the finding is not addressed until its unit integrates.
        apply_adjudication(
            &p,
            3,
            "u1/adjudicator#0",
            r#"{"verdict":"approve","upheld":["f-a"]}"#,
        );
        apply_adjudication(
            &p,
            4,
            "u2/adjudicator#0",
            r#"{"verdict":"approve","upheld":["f-b"]}"#,
        );

        // Marking alone expires nothing: both upheld findings stay live until their unit lands.
        let marked = p
            .subgraph(&["a.rs".to_string(), "b.rs".to_string()], 2)
            .unwrap();
        for id in ["f-a", "f-b"] {
            assert!(
                marked.nodes.iter().any(|n| n.id == id),
                "{id} is upheld but stays live until its unit integrates"
            );
        }

        // u1 integrates: its upheld finding f-a is now ADDRESSED and expires.
        apply_unit_integrated(&p, 5, "u1", "commitsha");

        let after = p
            .subgraph(&["a.rs".to_string(), "b.rs".to_string()], 2)
            .unwrap();
        assert!(
            !after.nodes.iter().any(|n| n.id == "f-a"),
            "the upheld finding of the INTEGRATED unit is pruned (its edges were invalidated)"
        );
        assert!(
            !after.edges.iter().any(|x| x.from == "f-a" || x.to == "f-a"),
            "no live edge touches the addressed finding"
        );
        assert!(
            after.nodes.iter().any(|n| n.id == "f-b"),
            "an upheld finding whose unit has NOT integrated stays live"
        );
        // Spec 43 criterion 3 (LIFECYCLE survives the de-noise): disposition-expiry fired above
        // even though NO KIND_UNIT node was ever created for u1 - the invalidation reads the
        // finding's `$.unit` string attribute (a token), not a unit node.
        let (nodes, _) = all_nodes_edges(&p);
        assert!(
            !nodes.iter().any(|(_, k)| k == KIND_UNIT),
            "no KIND_UNIT node is projected, yet the integrate still drove disposition-expiry"
        );
    }

    #[test]
    fn a_discard_under_run_a_never_suppresses_the_same_finding_re_raised_under_a_later_run_b() {
        // Spec 25, criterion 3 (disposition-expiry, RUN-SCOPING - the DISCARD trigger): expiry
        // is by DISPOSITION, not by run age. A finding DISCARDED under run A has its RAISED /
        // ABOUT edges invalidated (valid_to set), so it drops from the live subgraph - but
        // re-raising the SAME finding id under a LATER run B must return it LIVE again. This
        // holds by fold-position semantics, not a stored run label: invalidate_finding_edges
        // only touches edges that currently hold (valid_to IS NULL) AT FOLD TIME, and a re-raise
        // add_edges a FRESH row (valid_to NULL) that run A's already-folded discard never saw.
        // So run A's invalidation is scoped to run A's own edges and can never suppress a run B
        // re-raise. This criterion OWNS that run-scoping guarantee; it does NOT own the discard
        // trigger (criterion 1 does) - the discard here is only the disposition-under-A
        // precondition.
        let p = Projector::open(":memory:", "test").unwrap();

        // Run A raises f-x about a.rs; it is live.
        apply_review_finding(&p, 1, "f-x", "lens:tech", "u1/lens:tech#0", &["a.rs"]);
        assert!(
            p.subgraph(&["a.rs".to_string()], 2)
                .unwrap()
                .nodes
                .iter()
                .any(|n| n.id == "f-x"),
            "f-x is live after run A raises it"
        );

        // Run A's adjudicator DISCARDS f-x: its edges are invalidated, so it drops from the live
        // subgraph. (Criterion 1's trigger, used here only to set the run-A disposition.)
        apply_adjudication(
            &p,
            2,
            "u1/adjudicator#0",
            r#"{"verdict":"reject","discarded":["f-x"]}"#,
        );
        assert!(
            !p.subgraph(&["a.rs".to_string()], 2)
                .unwrap()
                .nodes
                .iter()
                .any(|n| n.id == "f-x"),
            "run A's discard invalidates f-x's edges, so it drops from the live subgraph"
        );

        // A LATER run B re-raises the SAME finding id. The re-raise appends FRESH valid_to-NULL
        // RAISED / ABOUT edges that run A's earlier discard never touched, so f-x is LIVE again -
        // run A's disposition never suppresses a run B re-raise (expiry by disposition, not run
        // age).
        apply_review_finding(&p, 3, "f-x", "lens:tech", "u1-run-b/lens:tech#0", &["a.rs"]);
        let after_b = p.subgraph(&["a.rs".to_string()], 2).unwrap();
        assert!(
            after_b.nodes.iter().any(|n| n.id == "f-x"),
            "the SAME finding re-raised under a later run B is returned LIVE by subgraph - run A's \
             discard never suppresses a B re-raise"
        );
        assert!(
            after_b
                .edges
                .iter()
                .any(|x| x.from == "f-x" || x.to == "f-x"),
            "run B's re-raise created a fresh live edge for f-x (run A's invalidation stayed \
             scoped to run A's edges)"
        );
    }

    #[test]
    fn an_upheld_mark_never_expires_the_same_finding_re_raised_before_its_unit_integrates() {
        // Spec 25, criterion 3 (disposition-expiry, RUN-SCOPING - the UPHELD-AND-ADDRESSED
        // trigger): a finding UPHELD for unit u1 under run A is MARKED (disposition=upheld,
        // unit=u1) and expires only when u1 INTEGRATES. If a LATER run B re-raises the SAME
        // finding between the mark and the integrate, that re-raise re-runs ensure_node (the
        // TYPE_REVIEW_FINDING arm's own call, which unconditionally re-supplies `unit` -
        // production's `ReviewFinding.unit` defaults to an empty string). Corrected (spec 86
        // criterion 2 round 3, arch-u86c2-r2-ensure-node-merge-silently-narrows-spec25-
        // disposition-mark-erasure): `ensure_node`'s `ON CONFLICT` no longer whole-blob-replaces
        // via COALESCE - it `json_patch`-MERGES (spec 86 criterion 2 round 2) - so this re-raise
        // does NOT clear the mark wholesale; it overwrites only the ONE key it re-supplies
        // (`unit`, back to empty), which is enough on its own to knock the marked-for-u1 SELECT's
        // `unit = ?2` out of matching (`disposition` survives untouched, unread anywhere else).
        // Either way the finding no longer matches when u1 integrates and stays LIVE, while a
        // sibling still-marked finding (never re-raised) is correctly expired. This proves run
        // A's upheld disposition never over-invalidates a run B re-raise (the cross-run
        // over-invalidation guard) - true under BOTH the old and the new `ensure_node` mechanism,
        // for two different reasons; see the `TYPE_UNIT_INTEGRATED` fold arm's own updated doc
        // for the fragility the NEW reason carries. This criterion OWNS that run-scoping
        // guarantee; it does NOT own the upheld-and-addressed trigger (criterion 2 does).
        let p = Projector::open(":memory:", "test").unwrap();

        // Run A raises two findings about a.rs, both upheld for u1: f-reraised (which run B will
        // re-raise) and f-control (which nothing re-raises), emitted in production shape.
        apply_review_finding(
            &p,
            1,
            "f-reraised",
            "lens:sdet",
            "u1/lens:sdet#0",
            &["a.rs"],
        );
        apply_review_finding(&p, 2, "f-control", "lens:arch", "u1/lens:arch#0", &["a.rs"]);
        apply_adjudication(
            &p,
            3,
            "u1/adjudicator#0",
            r#"{"verdict":"approve","upheld":["f-control","f-reraised"]}"#,
        );

        // A LATER run B re-raises ONLY f-reraised. The re-raise's ensure_node call json_patch-
        // merges its attrs, overwriting `unit` (back to empty) while leaving `disposition`
        // untouched, and appends fresh live edges.
        apply_review_finding(
            &p,
            4,
            "f-reraised",
            "lens:sdet",
            "u1-run-b/lens:sdet#0",
            &["a.rs"],
        );

        // u1 integrates: it expires only the findings STILL marked upheld-for-u1. f-control is
        // still marked and expires; f-reraised's mark was cleared by run B's re-raise, so it is
        // untouched and stays LIVE.
        apply_unit_integrated(&p, 5, "u1", "commitsha");

        let after = p.subgraph(&["a.rs".to_string()], 2).unwrap();
        assert!(
            after.nodes.iter().any(|n| n.id == "f-reraised"),
            "the finding re-raised under a later run B stays LIVE when u1 integrates - the \
             re-raise's own ensure_node call overwrote the mark's unit token, so run A's \
             disposition never over-invalidates a B re-raise"
        );
        assert!(
            after
                .edges
                .iter()
                .any(|x| x.from == "f-reraised" || x.to == "f-reraised"),
            "run B's re-raise left f-reraised with a fresh live edge"
        );
        assert!(
            !after.nodes.iter().any(|n| n.id == "f-control"),
            "the sibling upheld finding that was NEVER re-raised is correctly expired on integrate \
             - proving the integrate genuinely fires and f-reraised's survival is the run-scoping \
             effect, not a vacuous no-op"
        );
    }

    #[test]
    fn unit_started_folds_to_no_node_or_edge() {
        // De-noise (spec 43): a unit, its assigned agent, and its dependency edges are all run
        // machinery, not the target project, so a UnitStarted folds to NOTHING in the graph - no
        // KIND_UNIT node, no KIND_AGENT node, no REL_ASSIGNED_TO / REL_BLOCKS edge. The event stays
        // in the log, where the run-tree (units/stages) and metrics read it. Seeding the graph on
        // any of the ids the event named returns an empty neighborhood.
        let p = Projector::open(":memory:", "test").unwrap();
        let payload =
            serde_json::json!({"unit": "u2", "criterion": "c", "agent": "impl", "needs": ["u1"]});
        let mut e = Event::new(TYPE_UNIT_STARTED, serde_json::to_vec(&payload).unwrap());
        e.position = 1;
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        for seed in [["u2"], ["u1"], ["impl"]] {
            let g = p
                .subgraph(&seed.iter().map(|s| s.to_string()).collect::<Vec<_>>(), 2)
                .unwrap();
            assert!(
                g.nodes.is_empty() && g.edges.is_empty(),
                "a UnitStarted event folds to no node/edge; seeding {seed:?} gave {g:?}"
            );
        }
    }

    #[test]
    fn machinery_is_gone_after_folding_a_full_run() {
        // Spec 43 criterion 1 (OWNS the machinery drop): after folding a run's FileTouched,
        // UnitStarted, UnitIntegrated, GateVerdict, DecisionMade, and ReviewFinding events, the
        // projection contains NO harness machinery anywhere - no KIND_AGENT / KIND_UNIT / KIND_GATE
        // node, no REL_TOUCHES edge, and no agent-attribution edge (RAISED or DECIDED, nor the
        // ASSIGNED_TO / BLOCKS / GATED_BY machinery edges). The graph models the TARGET PROJECT
        // (its code and the design memory about it), not the loop's own bookkeeping.
        let p = Projector::open(":memory:", "test").unwrap();

        // DecisionMade with an acting agent (event actor), governing a file.
        let mut d = Event::new(
            TYPE_DECISION_MADE,
            serde_json::to_vec(&serde_json::json!({
                "id": "d1", "summary": "x", "governs": ["combat.rs"], "supersedes": ""
            }))
            .unwrap(),
        );
        d.position = 1;
        d.meta
            .insert(META_ACTOR.to_string(), "rust-engineer".to_string());
        crate::test_support::folds(&p, std::slice::from_ref(&d));

        // FileTouched (agent touches file).
        let mut ft = Event::new(
            TYPE_FILE_TOUCHED,
            serde_json::to_vec(&serde_json::json!({ "path": "combat.rs", "by": "rust-engineer" }))
                .unwrap(),
        );
        ft.position = 2;
        crate::test_support::folds(&p, std::slice::from_ref(&ft));

        // GateVerdict on the file.
        let mut gv = Event::new(
            TYPE_GATE_VERDICT,
            serde_json::to_vec(
                &serde_json::json!({ "gate": "cargo test", "pass": true, "artifact": "combat.rs" }),
            )
            .unwrap(),
        );
        gv.position = 3;
        crate::test_support::folds(&p, std::slice::from_ref(&gv));

        // UnitStarted (unit assigned to an agent, blocked by another unit).
        let mut us = Event::new(
            TYPE_UNIT_STARTED,
            serde_json::to_vec(&serde_json::json!({
                "unit": "u2", "criterion": "c", "agent": "impl", "needs": ["u1"]
            }))
            .unwrap(),
        );
        us.position = 4;
        crate::test_support::folds(&p, std::slice::from_ref(&us));

        // ReviewFinding raised by a reviewer about the file.
        let mut rf = Event::new(
            TYPE_REVIEW_FINDING,
            serde_json::to_vec(&serde_json::json!({
                "id": "f1", "by": "tech-lens", "unit": "u2", "summary": "y", "about": ["combat.rs"]
            }))
            .unwrap(),
        );
        rf.position = 5;
        crate::test_support::folds(&p, std::slice::from_ref(&rf));

        // UnitIntegrated.
        let mut ui = Event::new(
            TYPE_UNIT_INTEGRATED,
            serde_json::to_vec(&serde_json::json!({ "id": "u2", "commit": "abc" })).unwrap(),
        );
        ui.position = 6;
        crate::test_support::folds(&p, std::slice::from_ref(&ui));

        let (nodes, edges) = all_nodes_edges(&p);
        for kind in [KIND_AGENT, KIND_UNIT, KIND_GATE] {
            assert!(
                !nodes.iter().any(|(_, k)| k == kind),
                "no {kind} machinery node is projected; got nodes {nodes:?}"
            );
        }
        for rel in [
            REL_TOUCHES,
            REL_RAISED,
            REL_DECIDED,
            REL_ASSIGNED_TO,
            REL_BLOCKS,
            REL_GATED_BY,
        ] {
            assert!(
                !edges.iter().any(|(_, r, _)| r == rel),
                "no {rel} machinery edge is projected; got edges {edges:?}"
            );
        }
    }

    #[test]
    fn content_survives_the_de_noise() {
        // Spec 43 criterion 2 (OWNS content preservation): the same fold that drops machinery STILL
        // produces the KIND_DECISION / KIND_FINDING / KIND_LESSON content nodes and their edges to
        // the code they concern (GOVERNS for a decision, ABOUT for a finding and a lesson). Only the
        // agent attribution is absent. It does NOT own the machinery drop (criterion 1).
        let p = Projector::open(":memory:", "test").unwrap();
        apply_decision(&p, 1, "d1", "use the shared authority", &["combat.rs"], "");
        apply_review_finding(&p, 2, "f1", "tech-lens", "u1/tech-lens#0", &["combat.rs"]);
        let mut le = Event::new(
            TYPE_LESSON_LEARNED,
            serde_json::to_vec(
                &serde_json::json!({ "id": "l1", "summary": "z", "about": ["combat.rs"] }),
            )
            .unwrap(),
        );
        le.position = 3;
        crate::test_support::folds(&p, std::slice::from_ref(&le));

        let g = p.subgraph(&["combat.rs".to_string()], 2).unwrap();
        // Content nodes survive, reachable from the code they concern.
        assert!(
            g.nodes
                .iter()
                .any(|n| n.id == "d1" && n.kind == KIND_DECISION),
            "the decision content node survives"
        );
        assert!(
            g.nodes
                .iter()
                .any(|n| n.id == "f1" && n.kind == KIND_FINDING),
            "the finding content node survives"
        );
        assert!(
            g.nodes
                .iter()
                .any(|n| n.id == "l1" && n.kind == KIND_LESSON),
            "the lesson content node survives"
        );
        // Content edges to the code survive.
        assert!(
            g.edges
                .iter()
                .any(|e| e.rel == REL_GOVERNS && e.from == "d1" && e.to == "combat.rs"),
            "the decision's GOVERNS edge survives"
        );
        assert!(
            g.edges
                .iter()
                .any(|e| e.rel == REL_ABOUT && e.from == "f1" && e.to == "combat.rs"),
            "the finding's ABOUT edge survives"
        );
        assert!(
            g.edges
                .iter()
                .any(|e| e.rel == REL_ABOUT && e.from == "l1" && e.to == "combat.rs"),
            "the lesson's ABOUT edge survives"
        );
        // Only the agent attribution is absent.
        assert!(
            !g.nodes.iter().any(|n| n.kind == KIND_AGENT),
            "no agent attribution node survives"
        );
        assert!(
            !g.edges
                .iter()
                .any(|e| e.rel == REL_RAISED || e.rel == REL_DECIDED),
            "no agent attribution edge survives"
        );
    }

    #[test]
    fn consumers_read_the_log_not_the_dropped_machinery_nodes() {
        // Spec 43 criterion 4 (OWNS the safe-consumer guarantee): metrics folds the EVENT LOG, never
        // the graph, so dropping the unit/gate nodes cannot change what it reports. Fold a run's
        // UnitStarted + GateVerdicts into the de-noised projection AND compute metrics from the same
        // events: the graph carries NO KIND_UNIT / KIND_GATE node, yet metrics still counts the unit
        // from the log - proving the consumer never depended on the dropped nodes. It does NOT own
        // content preservation (criterion 2).
        let unit_started = {
            // Production shape: the conductor emits UnitStarted with an `id` and `agent` (metrics
            // keys on `id`), plus the `unit` the fold once read.
            let mut e = Event::new(
                TYPE_UNIT_STARTED,
                serde_json::to_vec(&serde_json::json!({
                    "id": "u1", "unit": "u1", "criterion": "c", "agent": "impl", "needs": []
                }))
                .unwrap(),
            );
            e.position = 1;
            e
        };
        let gate_pass = {
            let mut e = Event::new(
                TYPE_GATE_VERDICT,
                serde_json::to_vec(&serde_json::json!({ "gate": "cargo test", "pass": true }))
                    .unwrap(),
            );
            e.position = 2;
            e
        };
        let events = vec![unit_started, gate_pass];

        // Fold into the (de-noised) graph.
        let p = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds_each(&p, &events);
        let (nodes, _) = all_nodes_edges(&p);
        assert!(
            !nodes.iter().any(|(_, k)| k == KIND_UNIT || k == KIND_GATE),
            "the de-noised graph carries no unit/gate machinery node; got {nodes:?}"
        );

        // Metrics reads the LOG and is unaffected by the absent nodes.
        let m = crate::metrics::project(&events);
        assert_eq!(
            m.units_started, 1,
            "metrics counts the unit from the event log, not the (absent) graph node"
        );
    }

    #[test]
    fn aliases_collapse_synonyms_onto_one_node() {
        let p = Projector::open(":memory:", "test").unwrap();
        let alias = crate::test_support::alias_json("the editor", "content-editor");
        let mut ae = Event::new(TYPE_ALIAS_DEFINED, serde_json::to_vec(&alias).unwrap());
        ae.position = 1;
        crate::test_support::folds(&p, std::slice::from_ref(&ae));
        apply_decision(&p, 2, "d1", "x", &["the editor"], "");
        let g = p.subgraph(&["content-editor".to_string()], 2).unwrap();
        assert!(
            g.edges
                .iter()
                .any(|x| x.rel == REL_GOVERNS && x.from == "d1" && x.to == "content-editor"),
            "the alias must collapse 'the editor' onto 'content-editor'"
        );
        assert_eq!(
            p.resolve("the editor").unwrap().as_deref(),
            Some("content-editor")
        );
    }

    #[test]
    fn alias_unresolved_creates_a_node_marked_for_merge() {
        let p = Projector::open(":memory:", "test").unwrap();
        let payload = serde_json::json!({"mention": "some thing"});
        let mut e = Event::new(TYPE_ALIAS_UNRESOLVED, serde_json::to_vec(&payload).unwrap());
        e.position = 1;
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        let g = p.subgraph(&["some thing".to_string()], 1).unwrap();
        let n = g
            .nodes
            .iter()
            .find(|n| n.id == "some thing")
            .expect("a node is created for an unresolved mention");
        assert_eq!(n.attrs.get("unresolved").map(String::as_str), Some("true"));
    }

    #[test]
    fn edge_valid_from_is_the_event_valid_time() {
        let p = Projector::open(":memory:", "test").unwrap();
        let vf = std::time::UNIX_EPOCH + std::time::Duration::from_secs(500);
        let payload = serde_json::json!({"id": "d1", "summary": "x", "governs": ["mod.rs"]});
        let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
        e.position = 1;
        e.valid_from = vf;
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        let g = p.subgraph(&["mod.rs".to_string()], 2).unwrap();
        let edge = g.edges.iter().find(|x| x.rel == REL_GOVERNS).unwrap();
        assert_eq!(
            edge.valid_from, 500_000_000_000,
            "the edge valid_from is the event's valid_from in nanos"
        );
    }

    #[test]
    fn every_node_and_edge_carries_the_projects_scope_on_fold() {
        // Spec 28, criterion 1 (the WRITE tag): a fold of the same events under project P tags
        // EVERY resulting node and edge with P, derived from the SAME plain project string
        // `Namespaced::new` uses for the `proj-<id>-` stream prefix - threaded in through the
        // scoped `Projector::open(path, project)` constructor. This is net-new node/edge state:
        // there was no project field before, so the whole value is the tag appearing on every
        // row of a fold.
        //
        // Proven three ways: (1) under project "alpha" every node/edge row reads project=alpha;
        // (2) the SAME events folded under "beta" tag "beta", so the scope is derived from the
        // constructor, not hard-coded; (3) on ONE SHARED backend the SAME seed id d1 coexists as
        // two distinct rows (one per project) - the composite (id, project) key that makes the
        // tag genuinely isolating state, which read-isolation (c2) and rebuild-under-scope (c4)
        // rely on. On a shared backend the two projects' events occupy DISTINCT global positions
        // (the `Namespaced` decorator scopes streams over one global log), so beta folds the
        // same-shaped event at a later position - the `applied` ledger never mistakes it for an
        // already-folded event.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("graph.db");
        let shared = shared.to_str().unwrap();

        // A decision governing shared.rs, decided by agent-7: folds a decision node, an artifact
        // node (shared.rs), an agent node (agent-7), a DECIDED edge and a GOVERNS edge - every
        // node kind and both edge directions from one event.

        // (1) project "alpha": every row tagged "alpha".
        let alpha = Projector::open(shared, "alpha").unwrap();
        apply_decision_by(&alpha, 1, "d1", "x", &["shared.rs"], "agent-7");
        let a_nodes = node_projects(&alpha);
        assert!(
            a_nodes.iter().any(|(id, _)| id == "d1"),
            "the decision node was folded"
        );
        assert!(
            a_nodes.iter().all(|(_, proj)| proj == "alpha"),
            "every node carries project=alpha on fold, got {a_nodes:?}"
        );
        let a_edges = edge_projects(&alpha);
        assert!(!a_edges.is_empty(), "the fold produced edges");
        assert!(
            a_edges.iter().all(|proj| proj == "alpha"),
            "every edge carries project=alpha on fold, got {a_edges:?}"
        );

        // (2) same backend, project "beta": the SAME event (a later global position) tags "beta".
        let beta = Projector::open(shared, "beta").unwrap();
        apply_decision_by(&beta, 2, "d1", "x", &["shared.rs"], "agent-7");
        let all_nodes = node_projects(&beta);
        // (3) the SAME seed id d1 now exists under BOTH projects - two distinct rows on ONE
        // shared backend (the composite (id, project) key), never one overwriting the other.
        let d1_projects: Vec<&str> = all_nodes
            .iter()
            .filter(|(id, _)| id == "d1")
            .map(|(_, proj)| proj.as_str())
            .collect();
        assert_eq!(
            d1_projects,
            vec!["alpha", "beta"],
            "the same seed id d1 coexists as one row per project on a shared backend"
        );
        // beta genuinely tagged beta, and alpha's row is untouched by beta's fold.
        assert!(
            all_nodes
                .iter()
                .any(|(id, proj)| id == "shared.rs" && proj == "beta"),
            "beta's fold of shared.rs is tagged beta, got {all_nodes:?}"
        );
        assert!(
            all_nodes
                .iter()
                .any(|(id, proj)| id == "shared.rs" && proj == "alpha"),
            "alpha's shared.rs row is untouched by beta's fold, got {all_nodes:?}"
        );
    }

    /// A node's kind settles on its first assertion's, promoted from a bare artifact only, by
    /// the first promoting kind after it ([`settled_kind`]).
    #[test]
    fn a_nodes_kind_settles_on_its_first_assertion_promoted_only_from_a_bare_artifact() {
        let cases: [(&[&str], Option<&str>); 7] = [
            (&[], None),
            (&[KIND_ARTIFACT], Some(KIND_ARTIFACT)),
            (&[KIND_ARTIFACT, KIND_FILE], Some(KIND_FILE)),
            (
                &[KIND_ARTIFACT, KIND_ARTIFACT, KIND_CODE_ENTITY],
                Some(KIND_CODE_ENTITY),
            ),
            (&[KIND_ARTIFACT, KIND_DECISION], Some(KIND_ARTIFACT)),
            (&[KIND_FILE, KIND_ARTIFACT], Some(KIND_FILE)),
            (&[KIND_CODE_ENTITY, KIND_FILE], Some(KIND_CODE_ENTITY)),
        ];
        for (kinds, settled) in cases {
            assert_eq!(settled_kind(kinds.iter().copied()), settled, "{kinds:?}");
        }
    }

    // ---- spec 29a criterion 2: the confidence tier on folded structural edges ----

    #[test]
    fn a_dev_loop_edge_folds_at_the_extracted_tier() {
        // Every non-code dev-loop edge (DECIDED / GOVERNS / ...) is an explicit fact on the log, so
        // it folds EXTRACTED (addendum 6.2) - the tier column is universal, not code-only.
        let p = Projector::open(":memory:", "test").unwrap();
        let mut e = Event::new(
            TYPE_DECISION_MADE,
            serde_json::to_vec(
                &serde_json::json!({"id": "d1", "summary": "x", "governs": ["combat.rs"]}),
            )
            .unwrap(),
        );
        e.position = 1;
        crate::test_support::folds(&p, std::slice::from_ref(&e));
        let g = p.subgraph(&["d1".to_string()], 2).unwrap();
        assert_eq!(
            edge_tier(&g, REL_GOVERNS, "combat.rs"),
            TIER_EXTRACTED,
            "a GOVERNS dev-loop edge folds EXTRACTED"
        );
    }
}
