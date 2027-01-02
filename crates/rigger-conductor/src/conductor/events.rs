use super::{
    contextgraph, infra_fault, keyed_events_lost, ledger, without_halt_markers, Appended, Error,
    Event, EventStore, Ordering, Refusal, RunCtx, Value, EMIT_REFUSED_MARKER, META_REPLAY_KEY,
    META_SPAWN, TYPE_BLAST_RADIUS_COMPUTED,
};
use crate::run::STREAM;

/// An event of `type_` carrying `payload`, with each `(key, value)` of `meta` whose value is
/// non-empty stamped in its metadata: the one build [`RunCtx::emit_meta`],
/// [`RunCtx::emit_agent`] and the replay-keyed [`RunCtx::keyed_event`] share.
pub(super) fn event_with_meta(
    type_: &str,
    payload: Value,
    meta: &[(&str, &str)],
) -> Result<Event, Error> {
    let mut ev = Event::new(type_, serde_json::to_vec(&payload)?);
    for (k, v) in meta {
        if !v.is_empty() {
            ev = ev.with_meta(*k, *v);
        }
    }
    Ok(ev)
}

impl RunCtx<'_> {
    pub(super) fn emit(&self, type_: &str, payload: Value) -> Result<(), Error> {
        self.emit_with_actor("", type_, payload)
    }

    /// The conductor's event-mutation authority for every event but a ledger entry: append one
    /// already-built event to the run stream and fold it into the live graph (so later agents
    /// read it). Both emit paths - the actor-tagged [`emit_with_actor`](RunCtx::emit_with_actor)
    /// and the replay-keyed [`emit_keyed`](RunCtx::emit_keyed) - route through here, so the
    /// expected-revision handling, the position stamp, and the post-append graph fold
    /// live in ONE place and can never silently diverge (finding
    /// arch-emit-keyed-dup-authority). The one other path is the ingest sink's
    /// ([`emit_keyed_batch`](RunCtx::emit_keyed_batch)): a ledger entry folds only with its batch,
    /// so the sink appends and folds it through the folding store's ledger form, stamped by the
    /// same [`stamped`](RunCtx::stamped) and its lost fold said by the same folding store.
    pub(super) fn append_and_fold(&self, ev: Event) -> Result<u64, Error> {
        // A single event is the one-event case of the batched authority, so run-id stamping, the
        // append, and the graph fold live in exactly ONE place (finding arch-emit-keyed-dup-authority
        // stays closed - no event but a ledger entry has a second append+fold path to drift). The returned position is the
        // appended log position a caller may CITE later (the content-address cache's green-verdict
        // provenance, spec 12 unit 1); the un-citing emit wrappers discard it.
        //
        // A batch may legitimately place nothing; ONE run-lifecycle event may not - no
        // content-identity policy reaches its type - so the absence is asked of
        // [`crate::eventstore::Appended::one`], the same authority every other single-event
        // append in the codebase asks, and surfaces as the lost write it is.
        let what = format!("the {} of this run on {STREAM:?}", ev.type_);
        self.append_and_fold_batch(std::slice::from_ref(&ev))?
            .one(&what)
            .map_err(infra_fault)
    }

    /// The conductor's batched event-mutation authority: append a whole slice of already-built
    /// events to the run stream in ONE append and fold them into the live graph in ONE batched
    /// fold, at the transaction cadence [`RecordFold::apply_batch`] states - spec 49's batched
    /// fold, rather than one fold per event, since the measured cold-build throughput was
    /// transaction-cadence bound. Run-id stamping is
    /// [`stamped`](RunCtx::stamped) (spec 06, unit 1), which this and the ingest sink's ledger
    /// entry both go through, and the batched append-and-fold + position assignment is
    /// the shared [`crate::ingest::FoldingStore`]'s, whose fold is the one a cold `rigger graph
    /// build` also uses, so a run's event and a cold build's batch can never fold differently.
    /// [`append_and_fold`](RunCtx::append_and_fold) is the one-event case; returns the store's own
    /// report - one slot per event handed in, `None` where nothing was written (an empty batch, or
    /// a store that recognised every event as already recorded) - never a fabricated `0`. A start or a
    /// radius of a piece among them owes a look for the runs it meets ([`RunCtx::owes_a_look`]).
    pub(super) fn append_and_fold_batch(&self, events: &[Event]) -> Result<Appended, Error> {
        if events.is_empty() {
            return Ok(Appended::default());
        }
        // Stamp the run id on every event (spec 06, unit 1) through the one stamp every event this
        // run appends takes - here and at the ingest sink's ledger entry - so
        // unit/status/gate-verdict/spec-defect events are all attributable to their run. Skipped only when the run id is empty (the pure-helper test context, which
        // appends nothing meaningful).
        let stamped: Vec<Event> = events.iter().map(|e| self.stamped(e)).collect();
        let is_of_a_piece = |e: &Event| {
            let type_ = e.type_.as_str();
            [ledger::TYPE_UNIT_STARTED, TYPE_BLAST_RADIUS_COMPUTED].contains(&type_)
        };
        // The events are on the log whatever became of the fold; a fold into a wired graph that
        // it could not make is said through the injected log, never swallowed. A run wired to no
        // graph - an offline replay's isolated re-drive - folds nothing by design and has nothing
        // to say. Both are the one folding store's, which every other writer of a verb uses too.
        let appended = self
            .deps
            .folding()
            .append(STREAM, crate::eventstore::ExpectedRevision::Any, &stamped)
            .map_err(infra_fault)?;
        // Only once it is on the log, so the look that takes the mark reads it.
        if events.iter().any(is_of_a_piece) {
            self.owes_a_look.store(true, Ordering::SeqCst);
        }
        Ok(appended)
    }

    /// `event` as this run hands it to its store: stamped with the run id, or as it is when the run
    /// id is empty, a ledger entry included. The store the run is composed over names the clone and
    /// the orchestrator beside it ([`crate::run::stamp`]).
    pub(super) fn stamped(&self, event: &Event) -> Event {
        if self.run_id.is_empty() {
            return event.clone();
        }
        event
            .clone()
            .with_meta(crate::run::META_RUN_ID, &self.run_id)
    }

    /// Emit an event, stamping the acting agent in its metadata (the DECIDED-edge source) or, with no
    /// `actor`, that it is rigger's own ([`crate::run::stamp::made_by_rigger`]), appending to the log and folding it into the live
    /// graph so later agents can read it.
    pub(super) fn emit_with_actor(
        &self,
        actor: &str,
        type_: &str,
        payload: Value,
    ) -> Result<(), Error> {
        let ev = Event::new(type_, serde_json::to_vec(&payload)?);
        let ev = match actor.is_empty() {
            true => crate::run::stamp::made_by_rigger(ev),
            false => ev.with_meta(contextgraph::META_ACTOR, actor),
        };
        self.append_and_fold(ev).map(|_| ())
    }

    /// [`emit`](RunCtx::emit) plus arbitrary EXTRA metadata (each `(key, value)` pair
    /// with a non-empty value; empties omitted, exactly as
    /// [`emit_keyed_meta`](RunCtx::emit_keyed_meta) omits them). Unlike `emit_keyed_meta`
    /// this appends UNCONDITIONALLY - it carries no replay key - so it is only for events
    /// that are already emitted at most once per reach (the review-reject `UnitFailed`,
    /// which the per-unit loop appends once per failing attempt). It exists so that
    /// [`META_WORKTREE_SHA`] can ride an un-keyed lifecycle event without a second event
    /// type, the same way `emit_keyed_meta` rides the model stamps on the keyed ones.
    pub(super) fn emit_meta(
        &self,
        type_: &str,
        payload: Value,
        extra: &[(&str, &str)],
    ) -> Result<(), Error> {
        self.append_and_fold(event_with_meta(type_, payload, extra)?)
            .map(|_| ())
    }

    /// THE AGENT EMIT: an event an agent's spawn emits through the driver's in-process emit
    /// callback - built like [`emit_meta`](RunCtx::emit_meta), stamped with who acts, `actor`
    /// ([`contextgraph::META_ACTOR`]), and its `spawn` id ([`META_SPAWN`]), then judged by the one
    /// emit guard every emit surface runs ([`Deps::check_emit`]) before it is appended, which
    /// records with each answer it gives about a file, and each account of a part of the project, which
    /// account of that existed for a writer in the tree at `dir`, the spawn's own, and the members the part
    /// has in that tree's graph. A record
    /// the guard refuses lands nothing, and the refusal is the callback's error, so it is the
    /// spawn's, marked with [`EMIT_REFUSED_MARKER`]: the implementer's attempt is charged with it,
    /// unless it says what that session could not have known, for which alone it is rerun uncharged
    /// ([`RunCtx::run_single_stage`]); a speculation lane loses on it; and every other author's spawn
    /// re-runs once told why ([`rerun_once_on_refusal`]). A store fault appending it reaches the
    /// spawn as its text alone, its [`infra_fault`] marker stripped: the agent and the driver read the
    /// store's words, and the spawn's failure is handled as the driver's own error. The callback has no word for what a
    /// claim on a question holds (spec 202): the one host that calls it reads what its agent printed
    /// once that agent has ended, so it reads no reply, and the question's own line says it.
    pub(super) fn emit_agent(
        &self,
        type_: &str,
        payload: Value,
        actor: &str,
        spawn: &str,
        dir: &str,
    ) -> Result<(), Error> {
        self.emit_agent_or(type_, payload, actor, spawn, dir, |_| ())
    }

    /// [`Self::emit_agent`], handing `refused` the guard's refusal whole, of which the spawn's error carries the
    /// words alone.
    pub(super) fn emit_agent_or(
        &self,
        type_: &str,
        payload: Value,
        actor: &str,
        spawn: &str,
        dir: &str,
        refused: impl FnOnce(Refusal),
    ) -> Result<(), Error> {
        let stamps = [(contextgraph::META_ACTOR, actor), (META_SPAWN, spawn)];
        let mut ev = event_with_meta(type_, payload, &stamps)?;
        let (line, head) = (self.line_in(dir), || self.head_in(dir));
        let judged = (self.deps.check_emit)(self.deps.store, STREAM, &mut ev, &*line, &head);
        judged.map_err(|refusal| {
            let marked = Error(format!("{EMIT_REFUSED_MARKER}{}", refusal.why));
            refused(refusal);
            marked
        })?;
        self.append_and_fold(ev)
            .map(|_| ())
            .map_err(without_halt_markers)
    }

    /// Emit an event IDEMPOTENTLY under a deterministic replay `key` (spec 04, criterion
    /// 4): if the key was already recorded in the log (a prior step emitted it) or has
    /// already been emitted this process, the event is a REPLAY and the append is
    /// skipped. Otherwise it is appended - with the key stamped in [`META_REPLAY_KEY`]
    /// metadata so a later step recognizes the replay - and folded into the live graph,
    /// exactly like [`emit`](RunCtx::emit).
    ///
    /// This is how a step re-running the conductor over recorded history re-emits no
    /// duplicate unit-lifecycle event: UnitStarted, the green/verified/reviewed
    /// statuses, and the manual-review pause all flow through here, keyed by unit +
    /// phase (+ remediation attempt where an event legitimately recurs per attempt).
    pub(super) fn emit_keyed(&self, key: &str, type_: &str, payload: Value) -> Result<(), Error> {
        self.emit_keyed_meta(key, type_, payload, &[])
    }

    /// [`emit_keyed`](RunCtx::emit_keyed) plus arbitrary EXTRA metadata stamped alongside
    /// the replay key (each `(key, value)` pair with a non-empty value; empties are
    /// omitted so the wire stays clean, exactly as [`emit_with_actor`](RunCtx::emit_with_actor)
    /// omits an empty actor). This is how a spawn's requested [`META_MODEL_ALIAS`] and
    /// worker-reported [`META_MODEL_RESOLVED`] ride the unit-lifecycle events the conductor
    /// emits for that spawn (spec 05 line 52) without a second event type: the model is
    /// audit metadata on an event that already exists, so folds/projections ignore it.
    /// The dedup guarantee is unchanged - a replayed key still appends
    /// nothing, so the extra metadata never manufactures a duplicate.
    pub(super) fn emit_keyed_meta(
        &self,
        key: &str,
        type_: &str,
        payload: Value,
        extra: &[(&str, &str)],
    ) -> Result<(), Error> {
        match self.keyed_event(key, type_, payload, extra)? {
            Some(ev) => self.append_and_fold(ev).map(|_| ()),
            None => Ok(()),
        }
    }

    /// The event [`emit_keyed_meta`](RunCtx::emit_keyed_meta) appends under replay `key`:
    /// `payload` as `type_`, with `extra` and the key stamped in its metadata - or `None` when
    /// the key is a replay. A first call CLAIMS the key, so its caller appends what it returns.
    pub(super) fn keyed_event(
        &self,
        key: &str,
        type_: &str,
        payload: Value,
        extra: &[(&str, &str)],
    ) -> Result<Option<Event>, Error> {
        // A first insert means this key is new work; a repeat means the log already
        // carries it (seeded at run start) or this process already emitted it - a
        // replay, so append nothing. Holding the lock only around the set guard lets
        // concurrent units in a wave append their own keyed events in parallel.
        if !self.replayed_keys.insert(key) {
            return Ok(None);
        }
        Ok(Some(
            event_with_meta(type_, payload, extra)?.with_meta(META_REPLAY_KEY, key),
        ))
    }

    /// Several `(key, type, payload)` replay-keyed events appended TOGETHER, in one append, so
    /// a crash never records some of them without the rest. Each is built by
    /// [`keyed_event`](RunCtx::keyed_event), so a replayed key adds nothing, and an append that
    /// wrote fewer events than it was handed is the lost write it is.
    pub(super) fn emit_keyed_together(
        &self,
        events: Vec<(String, &str, Value)>,
    ) -> Result<(), Error> {
        let mut fresh = Vec::new();
        for (key, type_, payload) in events {
            fresh.extend(self.keyed_event(&key, type_, payload, &[])?);
        }
        let written = self.append_and_fold_batch(&fresh)?.written();
        if written != fresh.len() {
            return Err(keyed_events_lost(fresh.len() - written, fresh.len()));
        }
        Ok(())
    }
}
