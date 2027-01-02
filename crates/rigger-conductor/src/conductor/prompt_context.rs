use rigger_domain::spec::{code_spans, named_file};

use super::{
    confidence_tier_radius, criterion_remainder, emit_protocol, fill, gate_evidence_block,
    is_producer, json, render_plan_protocol, review_protocol, served_criterion, task_block,
    write_capped_decisions, write_capped_findings, write_capped_lessons, write_code_neighborhood,
    write_design_intent, write_lookup_pointer, write_peers_pointer, AgentDef, BTreeSet,
    BlastRadius, Error, Graph, GroundingSlice, OpenGraph, Path, PriorFailure, ReviewRound, RunCtx,
    RunSpec, SpawnOpts, Stage, StampedRadius, Value, BLAST_RADIUS_GRAPH_DEPTH, QUESTION_ASK,
    SPEC_LINE, TYPE_BLAST_RADIUS_COMPUTED,
};

impl RunCtx<'_> {
    /// Build the SYSTEM prompt the conductor threads into every spawn: the agent's
    /// PERSONA (its role - the markdown body of its definition) followed by the built-in
    /// layer (the communication discipline among it) and the operator layer
    /// (`cfg.instructions`), exactly as [`crate::instructions::compose`] prints them, with
    /// nothing appended. Every conductor spawn site builds the system prompt here, so BOTH
    /// drivers (the cli `--system-prompt-file`, the workflow shim's `options.systemPrompt`)
    /// receive an identical prompt and cannot diverge.
    pub(super) fn build_system_prompt(&self, agent: &AgentDef) -> String {
        crate::instructions::compose(&agent.prompt, &self.cfg.instructions)
    }

    /// The grounding QUERY for a stage. A normal unit grounds on its `coverage` (now
    /// the real criterion text), falling back to its name when it has none. A PLANNER
    /// (`produces`) stage must NOT ground on its `coverage` label (the `coverage:
    /// required` bug grep-matched the word "required" in LICENSE): it decomposes the
    /// WHOLE spec, so it grounds on the spec's acceptance criteria, joined into one
    /// query. With no criteria a producer falls back to its name. This is the single
    /// source of the query, so `grounded_seed` and `build_prompt_with_failure` ground
    /// the same way.
    pub(super) fn ground_query(&self, st: &Stage) -> String {
        if is_producer(st) {
            if !self.deps.criteria.is_empty() {
                return self.deps.criteria.join(" ");
            }
            return st.name.clone();
        }
        if st.coverage.is_empty() {
            st.name.clone()
        } else {
            st.coverage.clone()
        }
    }

    /// The implementer agent id the conductor assigns each baseline unit: the fan-out
    /// implement template's `agent` (read from the ORIGINAL workflow, since the template
    /// is removed from the live `stages` once expanded). The planner is told this id so
    /// its refinements assign the same implementer. Empty when there is no template.
    pub(super) fn implementer_agent(&self) -> String {
        self.template_shape().agent
    }

    /// The planner's refine protocol, with the run's acceptance criteria, the implementer agent id,
    /// the agent ids of a unit the fan-out template shapes and the models the spawn host offers
    /// filled in. Empty for a non-producer stage.
    pub(super) fn plan_protocol(&self, st: &Stage) -> String {
        if !is_producer(st) {
            return String::new();
        }
        let unit_agents = self.cfg.workflow.unit_agent_ids(&self.template_shape());
        format!(
            "\n\n{}\n",
            render_plan_protocol(
                &self.implementer_agent(),
                &unit_agents,
                self.deps.spawn_host.offered.as_deref(),
                &self.deps.criteria,
            )
        )
    }

    /// The unit's TWO-VIEW blast radius (spec 16 unit 3, architecture 5.5.1): computed from the
    /// grounder over the unit's grounding query. The
    /// `.safe`-superset view is what every SAFETY consumer keys on: `run_wave` and
    /// `route_review_tier` (spec 16 unit 3), plus rule-6 conflict detection
    /// (`dag_unit_blast_radii`) (spec 17 unit 3, 3b) - over-inclusion is the safe error (a
    /// missed reference could co-schedule two conflicting units or route a wide/high-risk
    /// change to the light panel). It holds what the grounder finds and each file the planner
    /// named for the unit ([`named_files`](Self::named_files)). The `.safe` view is the
    /// `BlastRadiusComputed` audit's
    /// payload; the audit's `precise` is instead the actual prompt SEED
    /// ([`grounded_seed`](Self::grounded_seed)), because this radius's `.precise` - the
    /// structural rank, definers then referencers - DIVERGES from the seed (the grounder's
    /// `seed`, whose tail is the text match) (spec 17, 4b), so `record_blast_radius` records the seed the agent actually saw and
    /// `.precise` here has no production reader. `grounded_seed` stays the cheap `seed` path so the
    /// many per-unit / per-reviewer seed calls never pay for the uncapped safe walk. With no grounder
    /// configured the grounder's part is empty (`BlastRadius::default()`). On the symbols-INACTIVE
    /// path the default [`Grounder::blast_radius`](rigger_domain::grounder::Grounder::blast_radius) returns every `ground` hit's file as BOTH views,
    /// so `.safe` is the seed and the named files.
    ///
    /// Spec 29c criterion 2: when a unified graph is injected, the two views are re-derived as TWO
    /// confidence-tier filters ([`confidence_tier_radius`]) over the subgraph seeded from the
    /// grounder's structural view - `.precise` becomes the EXTRACTED sub-graph and `.safe` is
    /// UNIONED with the grounder's own safe view so it only ever WIDENS (addendum 2.4). A criterion
    /// naming no code grounds nothing there. With no graph the grounder's radius stands as it is
    /// (the fallback above).
    pub(super) fn grounded_blast_radius(&self, st: &Stage) -> BlastRadius {
        self.grounded_blast_radius_stamped(st, None).radius
    }

    /// [`grounded_blast_radius`](Self::grounded_blast_radius) with the provenance stamp of the
    /// grounder read that grounded it ([`Grounder::blast_radius_stamped`](rigger_domain::grounder::Grounder::blast_radius_stamped)), which
    /// [`record_blast_radius`](Self::record_blast_radius) records, of `unit_tree`: the worktree
    /// the unit works in when it has one, else the checkout the run lands on.
    pub(super) fn grounded_blast_radius_stamped(
        &self,
        st: &Stage,
        unit_tree: Option<&Path>,
    ) -> StampedRadius {
        self.grounded_blast_radius_at(st, unit_tree, BLAST_RADIUS_GRAPH_DEPTH)
    }

    /// [`grounded_blast_radius`](Self::grounded_blast_radius) with the graph arm expanding the seed
    /// `depth` hops; production passes [`BLAST_RADIUS_GRAPH_DEPTH`] alone. Depth 0 expands nothing:
    /// the grounder's part is the seed, the named code's files. What the grounder finds
    /// ([`grounder_radius_at`](Self::grounder_radius_at)) is joined, under any grounder and with
    /// none, by the unit's [`named_files`](Self::named_files), in the safe view alone.
    pub(super) fn grounded_blast_radius_at(
        &self,
        st: &Stage,
        unit_tree: Option<&Path>,
        depth: i64,
    ) -> StampedRadius {
        let mut stamped = self.grounder_radius_at(st, unit_tree, depth);
        for file in self.named_files(st) {
            if !stamped.radius.safe.contains(&file) {
                stamped.radius.safe.push(file);
            }
        }
        stamped
    }

    /// The files the planner named for `st`, in order: each backticked path ([`named_file`]) in what
    /// its text adds after the words of the criterion it serves ([`criterion_remainder`]), whether
    /// or not a tree holds it yet, less any the run branch's tree holds as a directory. A path
    /// anywhere else in the text names none here, and nor does a unit that serves no criterion.
    fn named_files(&self, st: &Stage) -> Vec<String> {
        let criteria = &self.deps.criteria;
        let added = served_criterion(criteria, &st.coverage, &st.criterion_id)
            .and_then(|at| criterion_remainder(&criteria[at], &st.coverage))
            .unwrap_or_default();
        code_spans(&added)
            .iter()
            .filter_map(|span| named_file(span))
            .filter(|file| self.run_branch_holds(&format!("{file}/")) != Some(true))
            .collect()
    }

    /// Whether the tree of the commit the run's checkout is at, the run branch's, holds `path`, one
    /// ending in `/` only as a directory. `None` in a run with no repository, which has no such
    /// tree.
    pub(super) fn run_branch_holds(&self, path: &str) -> Option<bool> {
        let repo = &self.deps.repo;
        (!repo.is_empty()).then(|| self.deps.trees.file_at(repo, "HEAD", path).is_some())
    }

    /// The grounder's part of [`grounded_blast_radius_at`](Self::grounded_blast_radius_at).
    ///
    /// The grounder and the graph read ONE open of the head ([`OpenGraph::head`]): a store
    /// advanced between two opens would otherwise record a radius whose graph part describes
    /// another tree than its seed and its stamp. A unit's open compares the head with the unit's
    /// own worktree ([`OpenGraph::head_in`]), so the radius describes what the unit has built so
    /// far; with no context the grounder reads its own worktree.
    fn grounder_radius_at(
        &self,
        st: &Stage,
        unit_tree: Option<&Path>,
        depth: i64,
    ) -> StampedRadius {
        let Some(grounder) = self.deps.grounder else {
            return StampedRadius::default();
        };
        let query = self.ground_query(st);
        let Some(context) = self.deps.context else {
            return grounder.blast_radius_stamped(&query);
        };
        let head = match unit_tree {
            Some(tree) => context.head_in(tree),
            None => context.head(),
        };
        let StampedRadius {
            seed,
            radius: base,
            stamp,
        } = grounder.blast_radius_stamped_over(head.as_ref().map_err(String::as_str), &query);
        let radius = match &head {
            Ok(head) => self.graph_tiered(context, head, base, depth),
            Err(_) => base,
        };
        StampedRadius {
            seed,
            radius,
            stamp,
        }
    }

    /// The grounder's radius `base` re-derived through the unified graph `context` composes over
    /// `head`, the open that grounded `base`, by its confidence tiers, expanding its structural
    /// seed `depth` hops.
    pub(super) fn graph_tiered(
        &self,
        context: &dyn OpenGraph,
        head: &rigger_domain::code_view::Head,
        base: BlastRadius,
        depth: i64,
    ) -> BlastRadius {
        // Spec 29c criterion 2: when the unified graph is present, the two-view radius is TWO
        // confidence-tier filters over the ONE subgraph (addendum 6.2) - [`confidence_tier_radius`].
        // The subgraph is seeded from the grounder's own STRUCTURAL view - the files the code a
        // criterion names resolves to - never from the prompt seed, whose whole-text match would let
        // a prose word widen the radius; a criterion naming no code keeps the empty radius.
        // `precise` becomes the EXTRACTED sub-graph (it has no production reader - the audit records
        // `grounded_seed`); `safe` is UNIONED with the grounder's safe view so it can only widen
        // (addendum 2.4). With no graph (or a graph read error) this returns the grounder radius
        // byte-for-byte.
        if base.safe.is_empty() {
            return base;
        }
        let seed = base.precise.clone();
        let sub = match context
            .open_on(head, Default::default())
            .and_then(|graph| graph.subgraph(&seed, depth))
        {
            Ok(sub) => sub,
            Err(_) => return base,
        };
        let tiers = confidence_tier_radius(&sub, &seed);
        let mut safe: BTreeSet<String> = base.safe.into_iter().collect();
        safe.extend(tiers.safe);
        BlastRadius {
            precise: tiers.precise,
            safe: safe.into_iter().collect(),
        }
    }

    /// The stage's PRECISE grounded seed: the grounder's [`Grounder::seed`](rigger_domain::grounder::Grounder::seed) of the stage's
    /// grounding query (its `coverage`/name, or the spec criteria for a planner), whole: every file
    /// it seeds reaches the prompt (whose sections render through their capped writers, with an
    /// elision note) and the gate narrowing. For the `symbols` grounder that is the code the criterion
    /// names, resolved to its definition files, before any whole-text match, which never matches
    /// test code. It is the same grounding `build_prompt` seeds the graph
    /// context from, the spawn's `blast_radius` field carries, and the blast-radius-narrowed gate
    /// loop selects on - so the side-car filters peer decisions against exactly the files the agent
    /// was grounded on. The SAFETY consumers do NOT read this precise seed: rule-6 conflict
    /// detection keys off the safe-superset view (spec 17 unit 3, 3b), alongside partitioning and
    /// tier routing. Kept on the cheap `seed` path (NOT the uncapped safe walk)
    /// because it is called per-unit and per-reviewer; unit 3's safe-superset view rides only the
    /// partition / tier / audit / rule-6-conflict consumers via
    /// [`grounded_blast_radius`](Self::grounded_blast_radius). Empty when no grounder is configured
    /// (best-effort but real, not always empty).
    pub(super) fn grounded_seed(&self, st: &Stage) -> Vec<String> {
        let gr = match self.deps.grounder {
            Some(g) => g,
            None => return Vec::new(),
        };
        gr.seed(&self.ground_query(st))
    }

    /// Record a unit's computed blast radius as a `BlastRadiusComputed` audit event (spec 16 unit
    /// 3, architecture 5.5.9), keyed per unit + `attempt` so a resumed run appends it exactly
    /// once. It rides ONLY when a STRUCTURAL grounder is active - detected by a non-empty stamp
    /// on the radius ([`Grounder::blast_radius_stamped`](rigger_domain::grounder::Grounder::blast_radius_stamped), from the same read that grounded it),
    /// the same signal that provides the provenance - so a grep /
    /// nop / no-grounder path emits nothing new and stays byte-for-byte unchanged. When
    /// structural, it is emitted on EVERY path INCLUDING the empty-radius fail-safe (the index, and
    /// so the stamp, is present even when a query grounds to nothing), so "why the full panel?" is
    /// always answerable. The payload carries the unit, both views, and the index provenance -
    /// enough to reconstruct the partition and drive the runtime
    /// parallelism-retention metric offline (`metrics::project`). It is pure audit: the
    /// context-graph projector matches no fold arm for it, so it folds to no node/edge idempotently.
    ///
    /// The recorded `precise` is the actual prompt `seed` - the grounder's `seed(query, k)` files
    /// that seed the agent, from the same read as the radius and the stamp - NOT the radius's
    /// `precise` view (spec 17, 4b). The two DIVERGE past the cap:
    /// `grounded_seed`'s fill truncates at k LINES then dedups to distinct files, while the radius's
    /// `precise` is a k-FILE structural rank, so beyond the cap the recorded files would otherwise
    /// name files the prompt was never seeded on. The same `seed` seeds the spawn and is recorded
    /// here (derive-both-from-one-pass), so the audit provenance always matches what the agent saw.
    /// The files the planner named for the unit ([`named_files`](Self::named_files)) are recorded
    /// apart, as `named`: they may stand in no tree yet, and no prompt was seeded on them, but they are
    /// files the unit names ([`metrics::named_files`](rigger_domain::metrics::named_files)), by which two clones are told that their
    /// runs meet. The `safe` view still comes from the two-view `radius`, and
    /// `metrics::project` reads only those - so recording the seed as `precise` does not perturb the
    /// retention metric.
    pub(super) fn record_blast_radius(
        &self,
        st: &Stage,
        attempt: u32,
        stamped: &StampedRadius,
    ) -> Result<(), Error> {
        let StampedRadius {
            seed,
            radius,
            stamp,
        } = stamped;
        if stamp.is_empty() {
            // Non-structural grounder (or none): no audit, no retention metric - the shipped
            // default path is byte-for-byte unchanged.
            return Ok(());
        }
        self.emit_keyed(
            &format!("{}/blast-radius#{attempt}", st.name),
            TYPE_BLAST_RADIUS_COMPUTED,
            json!({
                "id": st.name,
                "unit": st.name,
                "precise": seed,
                "named": self.named_files(st),
                "safe": radius.safe,
                "index_stamp": stamp,
                "partitioned": self.partitions_by_blast(st),
            }),
        )
    }

    /// Build the prompt of a spawn that implements nothing, working in `dir`, whose text is led by
    /// `lead` ([`Self::assemble_prompt`]): a review tier's, with what its unit waited for
    /// ([`Self::waited`]), if anything, and a re-plan's, with [`re_plan_lead`](super::re_plan_lead).
    pub(super) fn build_prompt(&self, st: &Stage, dir: &str, lead: &str) -> Result<String, Error> {
        // Every caller of `build_prompt` assembles a NON-implement prompt: the three review tiers
        // (via `build_review_prompt`) and the planner re-spawn (`re_plan`). Spec 36 trims ONLY the
        // implement stage, so `build_prompt` renders the FULL grounding slice - the review tiers and
        // the producer/planner keep the decisions/lessons/findings bulk the implement slice drops.
        self.assemble_prompt(st, dir, lead, GroundingSlice::Full)
    }

    /// The [`SPEC_LINE`] of a spawn working in `dir`, or in the run's checkout when that is empty
    /// ([`SpawnOpts::working_dir`]): the run's spec ([`SpawnHost::spec`](rigger_domain::agent::SpawnHost::spec)) by the path
    /// [`spec_path`] names it by there. With no repository the spawn works at the project's root.
    /// Empty in a run started with no spec.
    pub(super) fn spec_line(&self, dir: &str) -> String {
        let opts = SpawnOpts {
            dir: dir.to_string(),
            ..self.spawn_opts()
        };
        let Some(spec) = &opts.host.spec else {
            return String::new();
        };
        let tree = match opts.working_dir() {
            "" => spec.root.as_path(),
            tree => Path::new(tree),
        };
        fill(SPEC_LINE, &[("path", &spec_path(spec, tree))])
    }

    /// The [`QUESTION_ASK`] of this run's spawns (spec 201): how to raise a question about the
    /// spec the run was started from, by its name ([`rigger_domain::spec_path::spec_name`]). It names the spec and
    /// opens no file, so unlike [`Self::spec_line`] it reads the same in every tree. Empty in a
    /// run started with no spec.
    pub(super) fn question_ask(&self) -> String {
        let Some(spec) = &self.deps.spawn_host.spec else {
            return String::new();
        };
        let name = rigger_domain::spec_path::spec_name(&spec.root, &spec.recorded);
        fill(QUESTION_ASK, &[("spec", &Value::from(name).to_string())])
    }

    /// Build a REVIEW agent's prompt: the grounded base prompt (which already
    /// surfaces, via `graph_context`, the decisions, lessons, AND findings other
    /// reviewers raised about the unit's files) with the gate evidence of the tree in `dir`
    /// ([`Self::review_base_prompt`]), plus the [`review_protocol`] telling this
    /// reviewer to emit each finding it raises as a ReviewFinding attributed to `actor`
    /// (its ROLE token). This is how the three tiers communicate THROUGH the graph: a lens
    /// emits findings, the adversary and adjudicator (which ground after it) read them back
    /// from the graph, and a reviewer who emits its own findings feeds the next tier the
    /// same way; the `by`-carried `actor` also lets the review-quality folds attribute the
    /// finding on the out-of-process path (see [`review_protocol`]). On a later review round
    /// it ends with that round's block ([`ReviewRound::block`]). `packet` is the account of
    /// what the round judges ([`review::account_block`](super::review::account_block), a check-in's [`review::closing_block`](super::review::closing_block) and the
    /// run it is of) and its review packet ([`Self::review_packet`]), read after the gate evidence.
    pub(super) fn build_review_prompt(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        actor: &str,
        round: Option<&ReviewRound>,
        packet: &str,
    ) -> Result<String, Error> {
        // The gate evidence and the packet each end their last line; the base with neither does not.
        let base = self.review_base_prompt(st, dir, attempt, packet)?;
        let apart = if base.ends_with('\n') { "" } else { "\n\n" };
        Ok(format!(
            "{base}{apart}{}{}",
            review_protocol(actor, self.reviewer_has_build_cache(dir)?),
            round.map(ReviewRound::block).unwrap_or_default()
        ))
    }

    /// The base every review tier's prompt opens with - the lenses and the adversary through
    /// [`Self::build_review_prompt`], the adjudicator in [`Self::run_adjudicator`]: the grounded
    /// [`Self::build_prompt`], led by what the unit waited for in the `attempt` that follows an answer
    /// ([`Self::waited`]), followed by the [`gate_evidence_block`] of the commit the reviewer
    /// judges - the HEAD of `dir`, addressed by the same [`History::head`](rigger_domain::worktree::History::head) the gates'
    /// digests are ([`Self::run_gates_at`]) - read from this run's log, and the round's
    /// `packet`: the account of what it judges ([`review::account_block`](super::review::account_block)) and the change that commit makes
    /// ([`Self::review_packet`]).
    pub(super) fn review_base_prompt(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        packet: &str,
    ) -> Result<String, Error> {
        Ok(format!(
            "{}{}{packet}",
            self.build_prompt(st, dir, &self.waited(&st.name, attempt, false)?)?,
            self.review_gate_evidence(st, dir)?
        ))
    }

    /// The [`gate_evidence_block`] of the commit a review tier judges in `dir` - its HEAD,
    /// addressed by the same [`History::head`](rigger_domain::worktree::History::head) the gates' digests are
    /// ([`Self::run_gates_at`]) - read from this run's log. The one source of the block for a
    /// fresh review prompt ([`Self::review_base_prompt`]) and a resumed one
    /// ([`Self::review_resume_task`]).
    pub(super) fn review_gate_evidence(&self, st: &Stage, dir: &str) -> Result<String, Error> {
        let commit = self.deps.trees.head(dir);
        Ok(gate_evidence_block(
            &self.read_current_run()?,
            &st.name,
            &commit,
        ))
    }

    /// Build the prompt of a stage's spawn working in `dir` ([`Self::assemble_prompt`]), led by
    /// what the unit waited for ([`Self::waited`]), in the attempt that follows an answer, then by
    /// the first-class prior-failure block (spec 02 / item 3 + 5; empty on the first attempt, and
    /// on a retry it names exactly the gates that failed with their compact evidence and the
    /// adjudicator's rejection reasoning, so the next attempt addresses the specific failure
    /// instead of a blind re-grounded restart - it leads so "fix exactly these" is read ahead of
    /// the task). `attempt` is the attempt the prompt is for, which names the audit record a
    /// REQUIRED pattern item asks for ([`audit_id`](super::audit_id)).
    pub(super) fn build_prompt_with_failure(
        &self,
        st: &Stage,
        prior: &PriorFailure,
        attempt: u32,
        slice: GroundingSlice,
        dir: &str,
    ) -> Result<String, Error> {
        let waited = self.waited(&st.name, attempt, !prior.is_empty())?;
        let lead = waited + &prior.block(&st.name, attempt);
        self.assemble_prompt(st, dir, &lead, slice)
    }

    /// Assemble the prompt of a stage's spawn working in `dir`. Sections, in order: `lead`; the
    /// [`Self::spec_line`], naming the spec the run was started from; the unit's [`task_block`]
    /// (its name and verbatim acceptance criterion, for every non-producer stage that owns one -
    /// implementers and the review tiers alike); the grounding context, and after the full slice of it what
    /// the owner says those files and their parts are for ([`Self::corrections_known`]); the emit protocol; the
    /// [`Self::question_ask`], how to raise a question about that spec; and,
    /// for the producer/planner only, the refine protocol carrying every criterion. A stage with
    /// no task block reads the spec line first, ahead of `lead`.
    fn assemble_prompt(
        &self,
        st: &Stage,
        dir: &str,
        lead: &str,
        slice: GroundingSlice,
    ) -> Result<String, Error> {
        let (spec, task) = (self.spec_line(dir), task_block(st));
        let mut b = if task.is_empty() {
            format!("{spec}{lead}")
        } else {
            format!("{lead}{spec}{task}")
        };
        // Spec 29c criterion 1: structural grounding is ONE seeded traversal over the UNIFIED
        // graph, not a separate structural-grounder call stitched together with a graph read. The
        // grounder still ANSWERS the grounding query and its result SEEDS the traversal (the
        // seeding the spec retains - the grounder resolves the query to the files to start
        // from), but those refs are no longer rendered as a parallel "Relevant locations" block:
        // the code neighborhood now comes from the ONE `graph_context` traversal below, alongside
        // the decisions/findings and design-intent nodes about the SAME files. `grounded_seed`
        // derives the seed from the SAME `seed(query)` pass the spawn's blast
        // radius and audit already use, so the seed is unchanged - only the render collapses from
        // two stitched sources onto the single unified traversal.
        let seed = self.grounded_seed(st);
        b.push_str(&self.graph_context(&seed, slice));
        // What the owner says a part is for governs as his other decisions do, and it stands on the log and not in
        // the graph: which of it exists for this run is read there. A writer is given it by `files_ask`.
        if matches!(slice, GroundingSlice::Full) {
            b.push_str(&self.corrections_known(dir, &seed)?);
        }
        b.push_str(&emit_protocol());
        b.push_str(&self.question_ask());
        // A planner stage carries the refine protocol + the spec's acceptance criteria,
        // so it knows the baseline already exists and refines it, never re-decomposing.
        b.push_str(&self.plan_protocol(st));
        Ok(b)
    }

    /// The unified graph two hops around `seed` - the ONE seeded traversal every grounding
    /// render reads - or `None` with no graph, an empty seed, or a failed read. Its depth is the
    /// prompt render's own, independent of the blast radius's [`BLAST_RADIUS_GRAPH_DEPTH`].
    pub(super) fn seeded_subgraph(&self, seed: &[String]) -> Option<Graph> {
        match self.deps.context {
            Some(context) if !seed.is_empty() => context
                .open(Default::default())
                .and_then(|graph| graph.subgraph(seed, 2))
                .ok(),
            _ => None,
        }
    }

    /// The task a RESUMED review tier is sent on a later round: the findings now recorded about
    /// the unit's files (this round's earlier tiers' among them, which the session has not
    /// seen), what the owner says of those files and their parts now ([`Self::corrections_known`]), the gate evidence of the commit this round judges in `dir` (the session saw only
    /// an earlier round's), the round's `packet`, its writer's newest account ([`review::account_block`](super::review::account_block))
    /// and the change ([`Self::review_packet`]), and the round's block - its delta and REQUIRED
    /// list. The session already holds the criterion, the grounding and its review protocol.
    pub(super) fn review_resume_task(
        &self,
        st: &Stage,
        dir: &str,
        round: &ReviewRound,
        packet: &str,
    ) -> Result<String, Error> {
        let seed = self.grounded_seed(st);
        let mut b = String::new();
        if let Some(g) = self.seeded_subgraph(&seed) {
            write_capped_findings(&mut b, &g, &seed);
        }
        b.push_str(&self.corrections_known(dir, &seed)?);
        b.push_str(&self.review_gate_evidence(st, dir)?);
        b.push_str(packet);
        b.push_str(&round.block());
        Ok(b)
    }

    pub(super) fn graph_context(&self, seed: &[String], slice: GroundingSlice) -> String {
        let Some(g) = self.seeded_subgraph(seed) else {
            return String::new();
        };
        let mut b = String::new();
        // Spec 29c criterion 1: the CODE NEIGHBORHOOD the run's 29a extraction folded around the
        // touched files, rendered from the SAME `subgraph` result the decisions/lessons/findings
        // sections read below - so this ONE seeded traversal returns the code neighborhood, the
        // decisions/findings about the files, and their design-intent nodes together. This replaces
        // the separate structural-grounder "Relevant locations" block `build_prompt_with_failure`
        // used to stitch in front of the graph read.
        write_code_neighborhood(&mut b, &g, seed);
        // Spec 29c criterion 3: the DESIGN INTENT that governs the touched files - the handbook
        // rule that GOVERNS a file, the RA/architecture section that SPECIFIES it, the load-bearing
        // decision that CONSTRAINS it, and the local rationale that explains it (spec 29b) - rendered
        // from the SAME `subgraph` result as the code neighborhood and the decisions/findings below.
        // Criterion 1 proved the one traversal RETURNS these design-intent nodes; this render is the
        // deterministic design-intent grounding criterion 3 owns (d29c-c1-designintent-render-is-c3),
        // reaching the agent BY GRAPH TRAVERSAL - the grounder only seeds it. Placed with the code
        // neighborhood (both "of these files", read-first orienting context) ahead of the dev-loop
        // decisions/lessons/findings sections.
        write_design_intent(&mut b, &g, seed);
        // Spec 36 (Workstream A of the grounding-as-tool addendum): split grounding by stage HERE,
        // at the single assembly seam, AFTER the code neighborhood and design intent (which BOTH
        // slices keep - the deterministic intent layer an agent must be guaranteed to see without
        // knowing to ask). The capped decisions/lessons/findings bulk is the large, ~85%
        // recency-truncated pool; the IMPLEMENT slice replaces its push with a one-line pointer to
        // the pull tools (retrieve precisely on demand), while every OTHER spawn - the REVIEW tiers
        // and the producer/planner - keeps the FULL bulk unchanged.
        match slice {
            // The trimmed doer slice: OMIT the capped bulk, point at the lookup verbs instead. The
            // reference history stays retrievable through `rigger peers` (the best-ranked records
            // under one budget), with `rigger graph --around` (structure) and `rigger graph
            // --show` (text, any record by id) for the rest; the store keeps everything, the
            // implement prompt just stops pushing the truncated blob.
            GroundingSlice::Implement => write_peers_pointer(&mut b),
            // The full slice: every prompt slice is budgeted (Gap 15's principle, extended to all
            // sections by Gap 17): the decisions, lessons, and findings sections each render through
            // ONE shared budgeted-section writer (recent-N verbatim under a hard per-section byte
            // budget, the older remainder collapsed into a visible elision note that names the count
            // and reading an elided record by id through the graph). So no single section - not even findings, the
            // LARGER contributor on a hot file (measured ~95KiB ABOUT conductor.rs, ~187KiB ABOUT
            // main.rs, 4-8x the 24KiB decisions cap) - can blow the prompt; the store keeps the full
            // history, only the prompt slice narrows. The findings subgraph is seeded on the unit's
            // files and a ReviewFinding folds ABOUT those files, so the same traversal that returns
            // the GOVERNING decisions returns the findings too: this is the graph path by which the
            // adversary and adjudicator (grounding AFTER the lenses) retrieve the lenses' findings,
            // replacing the conductor hand-threading one agent's stdout into another's prompt.
            GroundingSlice::Full => {
                write_capped_decisions(&mut b, &g, seed);
                write_capped_lessons(&mut b, &g, seed);
                write_capped_findings(&mut b, &g, seed);
                // Spec 58: the review context (and the producer/planner) keep the full bulk AND
                // gain the three-verb lookup pointer - the fallback ledger shows reviewers grep
                // too, so every spawn's grounding names the graph verbs, not just the trimmed
                // implement slice.
                write_lookup_pointer(&mut b);
            }
        }
        b
    }
}

/// The path a spawn working in `tree` opens `spec` by: the recorded path where `tree` holds a file
/// there, whatever its text, since the tree is where an amendment to a live run's spec is
/// committed; else the absolute path of the file the run was last started from. A recorded path
/// typed absolute is looked up, and named, by its place in the project
/// ([`rigger_domain::spec_path::normalize_spec_path`]); one outside the project is in no tree.
fn spec_path(spec: &RunSpec, tree: &Path) -> String {
    rigger_domain::spec_path::normalize_spec_path(&spec.root, &spec.recorded)
        .map(|within| {
            if Path::new(&spec.recorded).is_absolute() {
                within
            } else {
                spec.recorded.clone()
            }
        })
        .filter(|path| tree.join(path).is_file())
        .unwrap_or_else(|| spec.file.display().to_string())
}
