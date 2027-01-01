use super::*;

/// The replay-key infix of a verdict the driver records for a `rigger gate <id>` request:
/// `{unit}/gate-verb:{gate}@{sha}#{n}` ([`gate_verb_key`]). It carries no `/gate:` substring, so
/// neither [`unit_of_gate_key`] nor any reader of a unit's own gate runs mistakes it for one.
pub(super) const GATE_VERB_INFIX: &str = "/gate-verb:";

/// The replay key of the `n`th verdict the driver records for a `rigger gate <id>` request to run
/// `gate` on commit `sha` in `unit`'s worktree: `{unit}/gate-verb:{gate}@{sha}#{n}`.
pub(super) fn gate_verb_key(unit: &str, gate: &str, sha: &str, n: u32) -> String {
    format!("{unit}{GATE_VERB_INFIX}{gate}@{sha}#{n}")
}

/// The replay-key infix of a verdict of the gates a check-in starts with, before its writer
/// (spec 310): `{unit}/first-gate:{gate}#{n}` ([`first_gate_key`]). It carries no `/gate:` substring,
/// so [`unit_of_gate_key`] never takes one for a run of an attempt's own gates.
const FIRST_GATE_INFIX: &str = "/first-gate:";

/// The replay key of the `n`th run of `gate` among the gates the check-in `unit` starts with.
fn first_gate_key(unit: &str, gate: &str, n: u32) -> String {
    format!("{unit}{FIRST_GATE_INFIX}{gate}#{n}")
}

/// The check-in whose first gates recorded the verdict under `key` ([`first_gate_key`]).
pub(super) fn unit_of_first_gate_key(key: &str) -> Option<&str> {
    key.split_once(FIRST_GATE_INFIX).map(|(unit, _)| unit)
}

/// Whether `event` is recorded under the key of a check-in's first gate ([`first_gate_key`]).
pub(super) fn is_of_a_first_gate(event: &Event) -> bool {
    (event.meta.get(META_REPLAY_KEY)).is_some_and(|key| unit_of_first_gate_key(key).is_some())
}

/// The re-verify key of the `n`th fresh run, after its first, of the gate recorded under `key`:
/// `~reverify{n}` before the attempt tail (`u/gate:g~reverify1#0`), or appended to a key with none
/// (`deferred/gate:g~reverify1`). It keeps the gate key's grammar, so [`unit_of_gate_key`] and the
/// attempt read see the same unit and attempt, while the replay-key guard sees a new key.
pub(super) fn reverify_key(key: &str, n: u32) -> String {
    match key.rfind('#') {
        Some(at) => format!("{}{REVERIFY_INFIX}{n}{}", &key[..at], &key[at..]),
        None => format!("{key}{REVERIFY_INFIX}{n}"),
    }
}

/// `dir` resolved through its symlinks, so a request names a worktree the way the driver does; a
/// path that does not resolve is kept as given.
pub(super) fn canonical_dir(dir: &str) -> std::path::PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| std::path::PathBuf::from(dir))
}

impl RunCtx<'_> {
    /// The highest attempt at which `unit` has a recorded gate verdict in the LIVE
    /// [`gate_verdicts`](RunCtx::gate_verdicts) cache (spec 12, unit 4). The cache is keyed by
    /// [`gate_key`] (`{unit}/gate:{gate}#{attempt}`), seeded once at run start from the
    /// prior log and extended by [`emit_gate_verdict`](RunCtx::emit_gate_verdict) as this
    /// process runs gates, so unlike the attempt the unit entered at it reflects an
    /// IN-RUN unit's true attempt reach. Recovers the `{unit}` segment via [`unit_of_gate_key`]
    /// (which matches only the `/gate:` gate-RUN infix, so a `/gate-skip:` provenance key or a
    /// `deferred/gate:` key never contributes) and the attempt via [`gate_key_attempt`] (which
    /// sees through an infra rerun's `~retry{n}` suffix); returns the max over the unit's keys, or
    /// `None` when it has recorded no gate verdict yet.
    pub(super) fn gate_verdict_high_water(&self, unit: &str) -> Option<u32> {
        self.gate_verdicts
            .lock()
            .unwrap()
            .keys()
            .filter(|k| unit_of_gate_key(k) == Some(unit))
            .filter_map(|k| gate_key_attempt(k))
            .max()
    }

    /// Whether `unit`'s gates already started at `attempt` (op-105-sdet-seam-joins-the-infra-retry):
    /// the log holds the mark the lane records before their first gate ([`STATUS_CHECKS_START`]) or,
    /// where a driver that recorded none ran them, a gate verdict at this attempt
    /// ([`gate_verdict_high_water`](RunCtx::gate_verdict_high_water), every `~retry{n}` rerun
    /// included) or this attempt's [`verified_key`] stamp, which a gate-free selection records
    /// with no verdict. Gates start only once the sdet seam has returned, so a re-entered attempt
    /// (an adopting relaunch, an F3 review rerun) for which this holds never re-runs the seam over
    /// a tip its gates, `verified` and review-round start all replay from the log.
    pub(super) fn attempt_gates_started(&self, unit: &str, attempt: u32) -> bool {
        let mark = mark_key(unit, STATUS_CHECKS_START, attempt);
        self.replayed_keys.contains(&mark)
            || self.gate_verdict_high_water(unit) == Some(attempt)
            || self.replayed_keys.contains(&verified_key(unit, attempt))
    }

    /// Whether the checks an approve leads to started on `unit` at `attempt`
    /// ([`STATUS_DOOR_CHECKS_START`]). Past that start its review is over and approved, and its tree
    /// is its landing's: a re-entry restores nothing in it and commits nothing there.
    pub(super) fn door_checks_started(&self, unit: &str, attempt: u32) -> bool {
        let mark = mark_key(unit, STATUS_DOOR_CHECKS_START, attempt);
        self.replayed_keys.contains(&mark)
    }

    /// THE INTEGRATE DOOR'S CHECKS (spec 12, unit 3): the FULL gate library over stage `st`'s
    /// approved tree at `dir`, their start recorded first ([`STATUS_DOOR_CHECKS_START`]). Cheap: a
    /// gate this attempt already ran on this commit of it replays its recorded verdict, so only the
    /// gates its inner loop skipped run, and none where its builder last changed it in its meeting, which
    /// every gate ran on there (spec 234). An all-infra red is an outage, not the approved code (F3): the suite alone
    /// reruns uncharged under `infra`'s next retry ordinal, so no reviewer runs again on the tree
    /// its verdict approved, until the taxonomy's infra limit halts the step.
    pub(super) fn run_door_checks(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        infra: &mut InfraRetries,
    ) -> Result<GateOutcome, Error> {
        self.mark(&st.name, STATUS_DOOR_CHECKS_START, attempt, json!({}))?;
        self.gates_past_outages(&st.name, attempt, infra, |ordinal| {
            self.run_gates_at(st, dir, attempt, ordinal, GateSelection::Exhaustive)
        })
    }

    /// The commit the latest of the gate verdicts whose replay key `of` takes was given on, a verdict
    /// on no tree left out; empty where there is none.
    pub(super) fn last_judged(&self, of: impl Fn(&str) -> bool) -> String {
        let verdicts = self.gate_verdicts.lock().unwrap();
        let on_a_tree = (verdicts.iter()).filter(|(key, v)| of(key) && !v.commit.is_empty());
        let latest = on_a_tree.max_by_key(|(_, v)| v.position);
        latest.map(|(_, v)| v.commit.clone()).unwrap_or_default()
    }

    /// Whether the tree `wt` of the check-in `unit` holds what the driver's gates last judged of it
    /// (spec 310): nothing uncommitted, and every file as in that commit. A verdict the check-in's
    /// writer asked `rigger gate` for is none of those gates'. False where it has no tree, or no gate
    /// judged one.
    pub(super) fn is_as_last_judged(
        &self,
        unit: &str,
        wt: Option<&Worktree>,
    ) -> Result<bool, Error> {
        let judged = self.last_judged(|key| {
            ledger::scope_of_gate_record(key) == Some(unit) && !key.contains(GATE_VERB_INFIX)
        });
        let Some(wt) = wt.filter(|_| !judged.is_empty()) else {
            return Ok(false);
        };
        git_step(wt.ensure_present())?;
        Ok(git_step(wt.changed_files())?.is_empty()
            && wt.same_tree(&judged, "HEAD").unwrap_or(false))
    }

    /// Run every gate of the check-in `st` on the merged tree at `dir`, before its writer (spec 310),
    /// between the two marks that say so ([`ledger::STATUS_FIRST_CHECKS_START`]). A pass with an
    /// outage in it says nothing of the tree: it reruns uncharged under `infra`'s next retry ordinal,
    /// a red beside the outage or not, until the taxonomy's infra limit halts the step. What the last
    /// pass found is on the log for the writer's prompt ([`red_gates_block`]). What a gate leaves
    /// uncommitted, or a driver that died in a pass left, is cleared; a gate's own commit stays.
    pub(super) fn run_first_gates(
        &self,
        st: &Stage,
        wt: Option<&Worktree>,
        dir: &str,
        attempt: u32,
        infra: &mut InfraRetries,
    ) -> Result<(), Error> {
        let mark = |status: &str| {
            self.emit(
                ledger::TYPE_UNIT_STATUS,
                json!({"id": st.name, "status": status}),
            )
        };
        let clear = || {
            wt.map_or(Ok(()), |w| {
                git_step(w.ensure_present())?;
                git_step(w.restore_reviewed_sha(&worktree::head_sha_of(dir)))
            })
        };
        mark(ledger::STATUS_FIRST_CHECKS_START)?;
        loop {
            clear()?;
            let found = self.run_gates(st, dir, attempt, GateSelection::First)?;
            clear()?;
            if !self.gates_rerun(&st.name, attempt, infra, found.outage, &found)? {
                return mark(ledger::STATUS_FIRST_CHECKS_OVER);
            }
        }
    }

    /// Log a gate SKIP (spec 12, unit 3): the pass did not run `gid` for `reason` - the inner
    /// loop because its `inputs:` globs miss the unit's grounded blast radius
    /// ([`GateKey::Skip`]), the post-merge re-gate because the gate declares `post_merge: false`
    /// ([`GateKey::PostMergeSkip`]); `kind` is the skip's key. Recorded as a `GateVerdict`
    /// carrying `skipped: true` and the reason (no new event type - the skip rides the existing
    /// vocabulary), under the distinct [`gate_key`] so it never shadows the gate-RUN key
    /// the exhaustive integrate pass records, and with NO content digest so it never seeds the
    /// cache. The metrics fold excludes `skipped` verdicts exactly as it excludes the legacy
    /// per-file artifact verdicts older logs hold, so a skip is never counted as a gate pass.
    /// Keyed so a resumed run re-appends it exactly once.
    pub(super) fn emit_gate_skip(
        &self,
        kind: GateKey,
        unit: &str,
        gid: &str,
        attempt: u32,
        reason: &str,
    ) -> Result<(), Error> {
        // A skip is the same decision on every infra rerun of the attempt (its blast radius and
        // its declaration do not change), so it keys at ordinal 0 and is recorded once per attempt.
        let key = gate_key(kind, unit, attempt, 0, gid);
        {
            // Idempotency guard, identical to `emit_gate_verdict`: a re-step that already
            // recorded this skip re-appends nothing.
            if !self.replayed_keys.insert(&key) {
                return Ok(());
            }
        }
        let ev = Event::new(
            contextgraph::TYPE_GATE_VERDICT,
            serde_json::to_vec(&json!({
                "gate": gid, "pass": true, "skipped": true, "evidence": reason
            }))?,
        )
        .with_meta(META_REPLAY_KEY, &key);
        self.append_and_fold(ev)?;
        Ok(())
    }

    /// Record `row` as a gate's signed `GateVerdict` under its replay key, its content address
    /// `digest` stamped, and cache it so both the exact-key replay
    /// ([`recorded_verdict`](RunCtx::recorded_verdict) over
    /// [`gate_verdicts`](RunCtx::gate_verdicts)) and the content-address cache
    /// ([`green_digests`](RunCtx::green_digests)) can answer a later gate without re-running the
    /// command. The append and the two cache inserts are paired here so they can never drift. The
    /// row is signed under this driver's key, so this process can act on it later.
    ///
    /// `digest` is the gate's [`input_digest`] (`""` when there is no tree to address, e.g.
    /// a repo-less / worktree-less gate run - then content-addressing is simply off).
    /// `cache_hit_of` is `Some(position)` when THIS verdict is itself a content-addressed
    /// cache-hit answering from that prior green (its provenance citation), `None` for a
    /// freshly-run gate. On a GREEN with a non-empty digest the `(position, unit)` is
    /// recorded in the content cache insert-if-absent, so the earliest green for a digest
    /// stays the cited source and a red never enters the cache.
    ///
    /// Returns the recorded row's `(event id, position)`, or `None` when its key was already
    /// recorded and nothing was appended.
    pub(super) fn emit_gate_verdict(
        &self,
        row: &VerdictRow,
        digest: &str,
        cache_hit_of: Option<u64>,
    ) -> Result<Option<(String, u64)>, Error> {
        // Idempotency guard, identical to `emit_keyed_meta`: a key already recorded (seeded at
        // run start or emitted this process) is a replay - append nothing. The run_gates
        // hit-site already checks the exact-key replay before calling here, so on the live path
        // the key is always new; the guard keeps a double-call safe.
        if !self.replayed_keys.insert(row.replay_key) {
            return Ok(None);
        }
        self.record_gate_verdict(row, digest, cache_hit_of)
            .map(Some)
    }

    /// [`emit_gate_verdict`](RunCtx::emit_gate_verdict) past its replay-key guard: the caller
    /// has already claimed `row`'s key.
    pub(super) fn record_gate_verdict(
        &self,
        row: &VerdictRow,
        digest: &str,
        cache_hit_of: Option<u64>,
    ) -> Result<(String, u64), Error> {
        // `flaky` is the FlakyVerdict annotation (spec 10, unit 2, NO new event type): a gate
        // that failed then passed on a rerun is recorded as a PASS carrying `flaky: true`, a
        // pass-with-warning the ledger can surface without it demoting the ratchet. The input
        // digest and any cache-hit citation ride as metadata (spec 12: no new event type).
        let mut ev = row.event_addressed(&self.verdict_key, &self.run_id, digest);
        if let Some(pos) = cache_hit_of {
            ev = ev.with_meta(META_CACHE_HIT, pos.to_string());
        }
        let id = ev.id.clone();
        let pos = self.append_and_fold(ev)?;
        self.gate_verdicts.lock().unwrap().insert(
            row.replay_key.to_string(),
            RecordedVerdict {
                pass: row.pass,
                evidence: row.evidence.to_string(),
                id: id.clone(),
                position: pos,
                verified: true,
                commit: row.commit.to_string(),
            },
        );
        // Only a GREEN with a real content address enters the cache, and only if no earlier
        // green already claimed this digest - so the cited source is stable and a red must
        // always re-prove. A cache-hit re-emit carries the same digest, so this is a no-op for
        // it (the original green stays the source). The cited position is the one the store
        // ISSUED for this verdict.
        if row.pass && !digest.is_empty() {
            self.green_digests.record(digest, pos, row.unit);
        }
        Ok((id, pos))
    }

    /// The latest row of `key`'s re-verify chain ([`reverify_key`]) and its number, 0 for the row
    /// under `key` itself; `None` when no verdict is recorded under it.
    fn latest_verdict(&self, key: &str) -> Option<(RecordedVerdict, u32)> {
        let verdicts = self.gate_verdicts.lock().unwrap();
        let mut latest = verdicts.get(key)?;
        let mut n = 0;
        while let Some(v) = verdicts.get(&reverify_key(key, n + 1)) {
            latest = v;
            n += 1;
        }
        Some((latest.clone(), n))
    }

    /// How the exact-key replay answers the gate recorded under `key` (signed verdicts), or `None`
    /// when no verdict is recorded under it. The latest row of `key`'s re-verify chain
    /// ([`latest_verdict`](RunCtx::latest_verdict)) answers: a red is acted on as recorded, and so
    /// is a pass a settle record cites, which is history. Any other pass is the frontier and is acted
    /// on only when its MAC verifies under the live key and it gated `commit`, the commit the gate
    /// would run on now (empty when it runs on no tree); otherwise the gate runs again under the next
    /// re-verify key, so a verdict this driver cannot vouch for never decides a unit.
    ///
    /// None of them answers from before `changed_at`, where the unit's builder last changed it in its
    /// meeting ([`changed_at`](RunCtx::changed_at)): it is of an earlier commit of the attempt, so the
    /// gate runs again, its evidence then its own alone.
    pub(super) fn recorded_verdict(
        &self,
        key: &str,
        commit: &str,
        changed_at: Position,
    ) -> Option<Recorded> {
        let (latest, n) = self.latest_verdict(key)?;
        if latest.position < changed_at {
            return Some(Recorded::Rerun {
                key: reverify_key(key, n + 1),
                why: String::new(),
            });
        }
        let settled = self.settled.lock().unwrap().contains(&latest.position);
        let same_tree = latest.commit.is_empty() || commit.is_empty() || latest.commit == commit;
        if !latest.pass || settled || (latest.verified && same_tree) {
            return Some(Recorded::Act(latest));
        }
        let mut why = format!(
            "re-run: unverified recorded pass at log position {}",
            latest.position
        );
        if latest.verified {
            why.push_str(&format!(
                " (it gated commit {}, and the gate runs on {commit} now)",
                latest.commit
            ));
        }
        why.push_str("; ");
        Some(Recorded::Rerun {
            key: reverify_key(key, n + 1),
            why,
        })
    }

    /// The verdict on gate `gid` of `st`'s unit at `attempt` that an infra round before `ordinal` recorded and
    /// that still answers ([`recorded_verdict`](RunCtx::recorded_verdict)), the newest of them, once its
    /// meeting is under way (spec 234): the meeting goes on through an outage from its record, its gates'
    /// verdicts among it. A red that was itself an outage answers for nothing, and the gate is run again.
    fn stands_from_an_earlier_round(
        &self,
        st: &Stage,
        attempt: u32,
        ordinal: u32,
        gid: &str,
        commit: &str,
        changed_at: Position,
    ) -> Result<Option<Recorded>, Error> {
        if ordinal == 0 || !self.has_met(st, attempt)? {
            return Ok(None);
        }
        let mut earlier = (0..ordinal).rev().filter_map(|round| {
            let key = gate_key(GateKey::Verdict, &st.name, attempt, round, gid);
            self.recorded_verdict(&key, commit, changed_at)
        });
        Ok(earlier.find(|recorded| match recorded {
            Recorded::Act(v) if v.pass => true,
            Recorded::Act(v) => {
                self.classify_gate_failure(&v.evidence).0 != failure::FailureClass::Infra
            }
            Recorded::Rerun { .. } => false,
        }))
    }

    /// Where the builder of `st`'s unit last changed it in its meeting at `attempt` (spec 234): the place
    /// of the mark recorded before the gates ran on that commit ([`STATUS_CHECKS_START`]), which alone of
    /// the marks of that status names its attempt. 0 where it changed nothing there.
    fn changed_at(&self, st: &Stage, attempt: u32) -> Result<Position, Error> {
        if !self.meets(st) {
            return Ok(0);
        }
        let marks = self.recorded(&[ledger::TYPE_UNIT_STATUS])?;
        let changed = last_mark(&marks, &st.name, attempt, &[STATUS_CHECKS_START]);
        Ok(changed.map_or(0, |(_, mark)| mark.position))
    }

    /// Settle the gate battery `scope` (a unit, or `deferred`) just completed, or as far as it has gone on a
    /// change made in the unit's meeting ([`run_gates_at`](RunCtx::run_gates_at)) (signed verdicts):
    /// record one settle record ([`settle_record`]) citing the passes it acted on or wrote,
    /// `acted` as `(event id, position)`, that no settle record cites yet, so a later process
    /// re-reaching them replays them as history. Nothing is recorded when every one is settled.
    pub(super) fn settle_battery(&self, scope: &str, acted: &[(String, u64)]) -> Result<(), Error> {
        let fresh: Vec<&(String, u64)> = {
            let settled = self.settled.lock().unwrap();
            acted.iter().filter(|(_, p)| !settled.contains(p)).collect()
        };
        if fresh.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = fresh.iter().map(|(id, _)| id.clone()).collect();
        let record = settle_record(scope, &ids);
        let key = record
            .meta
            .get(META_REPLAY_KEY)
            .cloned()
            .unwrap_or_default();
        if self.replayed_keys.insert(&key) {
            self.append_and_fold(record)?;
        }
        self.settled
            .lock()
            .unwrap()
            .extend(fresh.iter().map(|(_, p)| *p));
        Ok(())
    }

    /// Mark `dir` as `unit`'s worktree, one a `rigger gate <id>` request may gate
    /// ([`answer_gate_request`](RunCtx::answer_gate_request)), for as long as the returned guard
    /// lives.
    pub(super) fn live_unit(&self, dir: &str, unit: &str) -> LiveUnit<'_> {
        let path = canonical_dir(dir);
        self.live_units
            .lock()
            .unwrap()
            .insert(path.clone(), unit.to_string());
        LiveUnit {
            live: &self.live_units,
            path,
        }
    }

    /// Answer a `rigger gate <id>` request (signed verdicts): run the declared gate on the
    /// committed tree of a unit worktree this run is driving now ([`gate_once`], the gate run and
    /// input resolution the driver's own gates use, under the machine-wide build budget), sign
    /// and record its verdict under that unit, and reply with it and the row's log position. A
    /// green so recorded answers the driver's own gate on that commit as a cache hit. A request
    /// naming any other directory, an undeclared gate, a dirty tree or a tree with no commit is
    /// refused with the reason, and records nothing. No lock is held while the gate runs, so the
    /// run drives on beside it.
    pub(super) fn answer_gate_request(&self, request: GateRequest) -> GateReply {
        self.gate_request(&request)
            .unwrap_or_else(|e| GateReply::Refused {
                reason: without_halt_markers(e).0,
            })
    }

    /// [`answer_gate_request`](RunCtx::answer_gate_request), its refusal as the error.
    pub(super) fn gate_request(&self, request: &GateRequest) -> Result<GateReply, Error> {
        let unit = self
            .live_units
            .lock()
            .unwrap()
            .get(&canonical_dir(&request.dir))
            .cloned()
            .ok_or_else(|| {
                Error(format!(
                    "gate: {} is not the worktree of a unit this run is driving; run `rigger \
                     gate <id>` from the unit worktree the driver handed you",
                    request.dir
                ))
            })?;
        let run = gate_once(
            self.cfg,
            self.deps.gates,
            &self.taxonomy,
            &self.deps.repo,
            &request.dir,
            &request.gate,
            self.run_base_env(),
            self.run_branch_env(),
        )?;
        // The first verb key for this commit no verdict holds yet, claimed in the one lookup.
        let key = (0..)
            .map(|n| gate_verb_key(&unit, &run.gate, &run.commit, n))
            .find(|k| self.replayed_keys.insert(k))
            .unwrap_or_default();
        let row = VerdictRow {
            replay_key: &key,
            unit: &unit,
            gate: &run.gate,
            pass: run.pass,
            flaky: run.flaky,
            evidence: &run.evidence,
            command: &run.command,
            commit: &run.commit,
        };
        let (_, position) = self.record_gate_verdict(&row, &run.digest, None)?;
        Ok(GateReply::Ran {
            gate: run.gate,
            pass: run.pass,
            commit: run.commit,
            digest: run.digest,
            evidence: run.evidence,
            position,
        })
    }

    /// Run a stage's inline gates for its `attempt`, returning whether they all passed
    /// and the compact evidence of any failure. Each gate's verdict is REPLAY-KEYED on
    /// the `(unit, attempt, gate)` coordinate (spec 04, criterion 4): the first step to
    /// reach an unrecorded gate runs its command inline and records a `GateVerdict`;
    /// every later step re-reaching that same gate REPLAYS the recorded verdict without
    /// re-running the command (so a resumed run that re-reaches a cargo gate pays its
    /// duration once, not once per step) and appends no duplicate verdict. Distinct
    /// attempts are distinct gate runs - a re-implementation must re-gate - and so is each commit the
    /// unit's builder makes in its meeting (spec 234), so only re-reaching the SAME attempt's gate on
    /// the same commit of it is a replay. Runs under retry ordinal 0; an infra
    /// rerun of a unit's gates, on its own tree or on its landed merge, and the gates a meeting
    /// runs go through [`run_gates_at`](Self::run_gates_at).
    pub(super) fn run_gates(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        selection: GateSelection,
    ) -> Result<GateOutcome, Error> {
        self.run_gates_at(st, dir, attempt, 0, selection)
    }

    /// [`run_gates`](Self::run_gates) for the stage run at `attempt` under infra retry
    /// `ordinal` (F3): the ordinal suffixes every gate key ([`gate_key`]), so an infra rerun
    /// re-runs its gates instead of replaying the reds the outage left; but once the unit's meeting is under
    /// way (spec 234) every verdict of an earlier ordinal on the same commit that was no outage stands
    /// ([`stands_from_an_earlier_round`](RunCtx::stands_from_an_earlier_round)). A gate whose guard
    /// probe fails ends the pass there as the [`probe_fault_halt`] `Err` (spec 121 criterion
    /// 19): that gate records no verdict, the gates before it keep theirs, and no gate after it
    /// runs.
    pub(super) fn run_gates_at(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        ordinal: u32,
        selection: GateSelection,
    ) -> Result<GateOutcome, Error> {
        let mut outcome = GateOutcome::green();
        // The passes this battery acts on or records, `(event id, position)`, settled once it
        // completes (signed verdicts).
        let mut acted: Vec<(String, u64)> = Vec::new();
        // Every input the attempt's gates read besides their commands, resolved ONCE through the
        // derivation `rigger gate <id>` shares ([`GateInputs::resolve`]). The POST-MERGE re-gate
        // (spec 12, unit 5 / spec 103, criterion 7) runs in its own throwaway worktree yet
        // certifies THIS unit's merged tree, so it borrows the unit's own worktree path
        // ([`Self::postmerge_unit_dir`]) for its cache and gate scratch root.
        let on_what_landed = matches!(selection, GateSelection::PostMerge | GateSelection::Tip(_));
        let postmerge_unit_dir = on_what_landed.then(|| self.postmerge_unit_dir(&st.name));
        let inputs = GateInputs::resolve(
            self.cfg,
            &self.deps.repo,
            dir,
            postmerge_unit_dir.as_deref(),
            self.run_base_env(),
            self.run_branch_env(),
        )?;
        let changed_at = self.changed_at(st, attempt)?;
        for gid in &st.gates {
            // A change made in the unit's meeting (spec 234) has each pass settled before the next gate
            // starts, so a driver that goes on from one that died at a gate, and holds another verdict key,
            // acts on those before it and runs that gate alone.
            if changed_at > 0 {
                self.settle_battery(&st.name, &acted)?;
            }
            let gc = self
                .cfg
                .workflow
                .gates
                .get(gid)
                .cloned()
                .unwrap_or_default();
            let kind = gate::parse::<gate::Kind>(&gc.kind);
            // Deferred gates are NOT run inline in the per-unit lifecycle (§4.3): they
            // are held until the run's phase boundary and run there, on the tree every piece
            // settled on (see `run_deferred_gates`), so a unit integrates on its inline Core/Elevated
            // gates without paying the expensive deferred check per unit.
            if !kind.runs_inline() {
                continue;
            }
            // The post-merge re-gate (spec 12, unit 5) keys apart from the pre-merge
            // `{unit}/gate:` verdict at the SAME `(unit, attempt)`, so it re-verifies the
            // MERGED tree under its own key instead of REPLAYING the isolation green, and one on the
            // run branch's tip names that commit in it. A check-in's
            // first gates (spec 310) run afresh on each pass, so each run takes the first key of its
            // gate the run holds no record under. Every other selection uses the canonical gate-run
            // key.
            let mut key = match selection {
                GateSelection::PostMerge => {
                    gate_key(GateKey::PostMergeVerdict, &st.name, attempt, ordinal, gid)
                }
                GateSelection::Tip(tip) => {
                    let on_tip = format!("{gid}@{tip}");
                    gate_key(
                        GateKey::PostMergeVerdict,
                        &st.name,
                        attempt,
                        ordinal,
                        &on_tip,
                    )
                }
                GateSelection::First => (0..)
                    .map(|n| first_gate_key(&st.name, gid, n))
                    .find(|key| !self.replayed_keys.contains(key))
                    .unwrap_or_default(),
                _ => gate_key(GateKey::Verdict, &st.name, attempt, ordinal, gid),
            };
            // The tree this gate begins on, after any earlier gate of the battery ran: the commit
            // its result addresses and the baseline it is judged against ([`GateStart`]).
            let start = GateStart::read(dir);
            // REPLAY a recorded verdict (spec 04, criterion 4): this gate already ran in
            // a prior step, so reuse its recorded pass/evidence and re-run NOTHING - not
            // the command, not the GateVerdict emit, not the ratchet. The recorded
            // outcome is authoritative, so the unit's verified/failed decision is
            // identical to the live run's. A recorded pass this driver cannot vouch for
            // (signed verdicts) is not replayed: the gate runs again under the next
            // re-verify key, its evidence saying why. Nor is a verdict, a red one included, from
            // before the unit's builder last changed it in its meeting (spec 234).
            // One an outage's earlier round recorded in that meeting does stand.
            let mut why_rerun = String::new();
            let mut recorded = self.recorded_verdict(&key, &start.head, changed_at);
            if recorded.is_none() && !on_what_landed {
                recorded = self.stands_from_an_earlier_round(
                    st,
                    attempt,
                    ordinal,
                    gid,
                    &start.head,
                    changed_at,
                )?;
            }
            match recorded {
                Some(Recorded::Act(v)) => {
                    if v.pass {
                        acted.push((v.id, v.position));
                    } else {
                        outcome.fail(gid, &v.evidence, self.classify_gate_failure(&v.evidence).0);
                    }
                    continue;
                }
                Some(Recorded::Rerun { key: rerun, why }) => {
                    key = rerun;
                    why_rerun = why;
                }
                None => {}
            }
            // Blast-radius gate SELECTION (spec 12, unit 3): in the implement/remediate INNER
            // LOOP, a gate whose `inputs:` globs do not intersect the unit's grounded blast
            // radius verifies nothing this change could have touched, so it is SKIPPED - logged
            // (never silent) and not run. An unscoped gate (no `inputs:`) always runs. This is
            // gated AFTER the exact-key replay above, so a re-step that already recorded this
            // gate's real verdict replays it rather than re-deciding a skip; and it uses the
            // distinct skip key, so the EXHAUSTIVE integrate pass (which selects every gate)
            // still runs the skipped gate below. `Exhaustive` skips nothing.
            if let GateSelection::Narrowed(blast_radius) = selection {
                if !gate_intersects_radius(&gc.inputs, blast_radius) {
                    let reason = format!(
                        "skipped: gate {gid:?} inputs {:?} do not intersect the unit's blast \
                         radius {blast_radius:?}; the inner loop runs only blast-radius gates \
                         (spec 12, unit 3), and the exhaustive integrate pass still runs this gate",
                        gc.inputs
                    );
                    self.emit_gate_skip(GateKey::Skip, &st.name, gid, attempt, &reason)?;
                    continue;
                }
            }
            // A gate the project declares `post_merge: false` judges only the unit's own diff,
            // which the landed tree no longer differs from: the post-merge re-gate would check
            // nothing, so it is SKIPPED and logged (never silent). Only the post-merge pass
            // skips it - the implement, remediate and integrate passes ran it on the diff before
            // the merge. The engine knows no gate by name; the declaration is the project's.
            if on_what_landed && !gc.post_merge {
                let reason = format!(
                    "skipped: gate {gid:?} declares post_merge: false, so it judges only the \
                     unit's own diff and the post-merge pass over the landed tree would check \
                     nothing; the passes before the merge still run this gate"
                );
                self.emit_gate_skip(GateKey::PostMergeSkip, &st.name, gid, attempt, &reason)?;
                continue;
            }
            // Content-addressed cache-hit (spec 12, unit 1): this gate has not run at THIS
            // (unit, attempt, gate) coordinate, but a prior GREEN verdict may already have
            // proven the SAME command over the SAME commit. If so, answer the gate as a
            // logged cache-hit citing that green's position - the command is not run and the
            // ratchet does not move, exactly like an exact-key replay - so an unchanged commit
            // re-verifies near-free. Failures never enter the cache, so a red is never
            // cache-answered (it must always re-prove). An empty digest (no worktree, or
            // tracked changes no commit records when the gate began, [`GateStart::commit`])
            // disables the hit and the gate runs fresh below.
            //
            // The digest alone decides: it addresses the HEAD commit, so a landing or a new
            // commit that changed anything this gate reads has already changed the digest, and
            // the very commit already proven green (the integrate door's re-check, or a fast-forward
            // landing whose landed commit IS the gated commit) replays here.
            //
            // Before the lookup the cache joins the verdicts appended since its last read, so a
            // green an agent's own `rigger gate <id>` recorded on this commit answers here.
            let digest = input_digest(&gc.run, start.commit());
            // The row this gate's verdict records, its outcome filled in where it is known.
            let unfilled = VerdictRow {
                replay_key: &key,
                unit: &st.name,
                gate: gid,
                pass: false,
                flaky: false,
                evidence: "",
                command: &gc.run,
                commit: &start.head,
            };
            if !digest.is_empty() {
                self.green_digests
                    .join(self.deps.store, &self.verdict_key)?;
                if let Some((pos, cached_unit)) = cached(&self.green_digests.map, &digest) {
                    let evidence = format!(
                        "{why_rerun}cache-hit: gate {gid:?} was proven green at log position \
                         {pos} (unit {cached_unit:?}) for the same command and input digest \
                         {digest}, by a verdict verified under this driver's key; not re-run"
                    );
                    let row = VerdictRow {
                        pass: true,
                        evidence: &evidence,
                        ..unfilled
                    };
                    acted.extend(self.emit_gate_verdict(&row, &digest, Some(pos))?);
                    continue;
                }
            }
            let g = Gate {
                id: gid.clone(),
                run: gc.run.clone(),
                kind,
                autonomy: gate::Autonomy::Manual,
                history: Vec::new(),
            };
            // Run the gate and fold the failure taxonomy's three-way outcome (spec 10,
            // unit 2): a clean pass; a flaky/infra failure that reran and PASSED (a
            // FlakyVerdict pass-with-warning); or a real failure (product/flaky demote,
            // infra hold). A failed guard probe is the halt instead, before any verdict.
            // A stage with no unit tree (`dir` empty) runs its gate in the run's checkout; the
            // digest, `inputs` and `start` keep the stage's own `dir`.
            let run_dir = if dir.is_empty() { &self.deps.repo } else { dir };
            let (pass, flaky, ratchet, evidence, note) =
                run_gate_with_taxonomy(self.deps.gates, &self.taxonomy, &g, run_dir, &inputs)
                    .map_err(probe_fault_halt)?;
            // A run that edited the tracked tree it began on addresses no commit: a non-pass with
            // no digest, so it answers no later gate, and no ratchet move, since it neither proves
            // nor disproves the gate.
            let (pass, flaky, ratchet, evidence, digest) = match start.refusal(dir, gid)? {
                Some(refusal) => (
                    false,
                    false,
                    GateRatchet::FailNoDemote,
                    format!("{refusal}\n{evidence}"),
                    String::new(),
                ),
                None => (pass, flaky, ratchet, evidence, digest),
            };
            // The compact gate evidence is threaded into the GateVerdict event payload
            // (item 3): a real run otherwise discarded it, so neither the ledger nor the
            // driver ever saw WHY a gate passed or failed. `flaky` rides as the
            // FlakyVerdict annotation (no new event type). Replay-keyed (and cached) so a
            // re-step replays this verdict instead of re-running; the `digest` addresses it
            // by content so a later gate over the same command + tree is a cache-hit (a
            // GREEN populates the content cache; a red records the digest but never caches). The
            // run's notes join the record after the evidence was classified, never before.
            let recorded_evidence = format!("{why_rerun}{}{note}{evidence}", start.unaddressed());
            let row = VerdictRow {
                pass,
                flaky,
                evidence: &recorded_evidence,
                ..unfilled
            };
            let recorded = self.emit_gate_verdict(&row, &digest, None)?;
            if pass {
                acted.extend(recorded);
            }
            let starts_at = self.cfg.workflow.effective_autonomy(st);
            let (promoted, demoted, autonomy) = self.record_gate(gid, kind, ratchet, starts_at);
            if promoted {
                self.emit(
                    TYPE_GATE_PROMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            } else if demoted {
                self.emit(
                    TYPE_GATE_DEMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            }
            if !pass {
                // Capture the failing gate's compact summary so the next attempt's
                // prompt names exactly which gate failed and why (item 3 / spec 02), and
                // its persistent class so an all-infra red reruns uncharged (F3).
                outcome.fail(gid, &evidence, self.classify_gate_failure(&evidence).0);
            }
        }
        // The battery completed, so the decision it feeds is next: its passes are history.
        self.settle_battery(&st.name, &acted)?;
        Ok(outcome)
    }

    /// [`classify_gate_failure`] under this run's taxonomy.
    pub(super) fn classify_gate_failure(
        &self,
        evidence: &str,
    ) -> (failure::FailureClass, u32, failure::Backoff) {
        classify_gate_failure(&self.taxonomy, evidence)
    }

    /// The ids of the deferred gates any of `stages` names, each once, in a deterministic order
    /// (stages iterate sorted by name; gates in declared order): what the run's phase boundary
    /// runs ([`run_deferred_gates`](Self::run_deferred_gates)), and what the DAG record says the
    /// run defers ([`ledger::DagRecorded`]).
    pub(super) fn deferred_gates(&self, stages: &BTreeMap<String, Stage>) -> Vec<String> {
        let mut deferred: Vec<String> = Vec::new();
        for gid in stages.values().flat_map(|st| &st.gates) {
            let kind = self.cfg.workflow.gates.get(gid).map(|gc| gc.kind.as_str());
            if !gate::parse::<gate::Kind>(kind.unwrap_or_default()).runs_inline()
                && !deferred.contains(gid)
            {
                deferred.push(gid.clone());
            }
        }
        deferred
    }

    /// Run the workflow's DEFERRED gates at the run's phase boundary (§4.3).
    ///
    /// Phase-boundary semantics: a deferred gate is held out of every unit's inline
    /// lifecycle (`run_gates` skips it via `Kind::runs_inline`) and run
    /// here, once every piece of the run is settled (`settled`). This trades per-unit cost for
    /// an end-of-run check: an expensive, whole-run gate (a full integration test, a
    /// cross-cutting lint) is not paid for each unit, and it sees the tree every piece
    /// has settled on rather than one unit's partial state.
    ///
    /// We run each deferred gate of the (possibly planner-extended) workflow
    /// ([`deferred_gates`](Self::deferred_gates)) via the gate runner in the run's checkout (`deps.repo`),
    /// where the fold of the run's record says the run still needs a pass of it
    /// ([`ledger::RunState::gates_to_pass`]): none is recorded since its last landing (spec 312).
    /// So a verdict from before that landing answers for nothing, and a gate that failed runs again at
    /// each later start, on a tree or under a command someone may have mended since. Each run emits a
    /// GateVerdict carrying its compact evidence (the same record an inline gate
    /// produces, so the ledger and graph see deferred verdicts too). A FAILING
    /// deferred gate is surfaced TRUTHFULLY: each failure emits a DeferredGateFailed event
    /// naming the gate and its evidence. The verdict alone keeps the run from done, so a driver that
    /// died between the two appends leaves no failure reported as a finished run.
    ///
    /// `settled` says whether every piece is settled
    /// ([`is_settled`](crate::run::accounts::is_settled)) and none parked or paused in this
    /// drive (spec 312). While one is not - escalated, handed back for a question, parked, paused
    /// or still to go on - no deferred gate runs and no verdict of one is recorded, since it would be
    /// of a partial tree (finding adv-deferred-replay-locks-partial-tree). A piece that ended unmerged
    /// is settled though an open question claimed since holds it: nothing of it lands. The step that settles the
    /// last piece runs each gate. A pass recorded since the last landing is replayed regardless of
    /// `settled`, so re-stepping a completed run stays idempotent.
    ///
    /// A deferred gate whose guard probe fails returns the [`probe_fault_halt`] `Err` with
    /// its marker stripped (spec 121 criterion 19), recording no verdict for that gate and
    /// running no deferred gate after it.
    pub(super) fn run_deferred_gates(
        &self,
        stages: &BTreeMap<String, Stage>,
        settled: bool,
    ) -> Result<(), Error> {
        let deferred = self.deferred_gates(stages);
        if deferred.is_empty() {
            return Ok(());
        }
        let run = ledger::project(&self.read_current_run()?).map_err(|e| Error(e.to_string()))?;
        let to_pass = run.gates_to_pass();
        // The passes this battery acts on or records, made history once it completes on the tree
        // every piece settled on (signed verdicts).
        let mut acted: Vec<(String, u64)> = Vec::new();
        for gid in &deferred {
            // The gate's pass since the last landing is REPLAYED from the log (spec 04,
            // criterion 4 - every later re-step replays it with no re-run of the typically
            // expensive whole-tree command and no duplicate GateVerdict). A gate with none runs
            // fresh, under the key after its last verdict's - but ONLY once
            // every piece is settled, so the command measures the whole tree rather than one
            // a piece is still to change. A recorded
            // pass this driver cannot vouch for (signed verdicts) runs again like a gate with
            // none, its evidence saying why.
            let first = deferred_gate_verdict_key(gid);
            let recorded = match to_pass.contains(gid.as_str()) {
                true => None,
                false => self.recorded_verdict(&first, "", 0),
            };
            let (key, why_rerun) = match recorded {
                Some(Recorded::Act(v)) => {
                    acted.push((v.id, v.position));
                    continue;
                }
                Some(Recorded::Rerun { key, why }) => (key, why),
                None => {
                    let last = self.latest_verdict(&first);
                    let key = last.map_or(first.clone(), |(_, n)| reverify_key(&first, n + 1));
                    (key, String::new())
                }
            };
            // It is to run, and a piece is not settled: record nothing and let the
            // step that settles the last piece run it.
            if !settled {
                continue;
            }
            let gc = self
                .cfg
                .workflow
                .gates
                .get(gid)
                .cloned()
                .unwrap_or_default();
            let kind = gate::parse::<gate::Kind>(&gc.kind);
            let g = Gate {
                id: gid.clone(),
                run: gc.run.clone(),
                kind,
                autonomy: gate::Autonomy::Manual,
                history: Vec::new(),
            };
            // The deferred gate runs in the run's checkout (the fully integrated tree).
            // It measures the ONE integrated tree, so its site cache is the shared
            // build cache (empty target_dir) - a per-unit cache would be wrong here
            // (Gap 19). It carries the ONE build-environment authority's declared
            // build environment (spec 65) resolved at that site cache, as every other
            // gate this run's config resolves does at its own - and
            // the same machine-wide build budget, so this phase-boundary gate waits
            // for a slot exactly like every inline gate does. It carries
            // `$RIGGER_RUN_BASE` and `$RIGGER_RUN_BRANCH` through that same `build_env`,
            // never a second copy.
            let build_env = self.build_env()?;
            // The deferred gate measures the ONE integrated tree with no unit
            // worktree (empty `target_dir`, matching `run_gates`'s own "empty target"
            // shared-cache case) - so it holds the SAME shared build-cache guard
            // every other ambient-cache gate build holds AND resolves `{build_cache}`
            // to the SAME dir that guard protects (spec 77 criterion 5). It runs for no unit, so
            // its gate scratch is empty too and the runner removes
            // `RIGGER_GATE_SCRATCH` (spec 113).
            let (cache_dir, guard) = self.shared_build_cache_paths();
            // A failed guard probe ends the run here as the halt, its marker stripped
            // through the wave halt arm's own fold so `conductor::run`'s caller reads
            // the same message as an inline halt; nothing below runs, so no deferred
            // verdict and no `DeferredGateFailed` is recorded (spec 121 criterion 19).
            let res = self
                .deps
                .gates
                .run(
                    &g,
                    &self.deps.repo,
                    "",
                    "",
                    &cache_dir,
                    &guard,
                    "",
                    &build_env,
                    &self.build_budget(),
                )
                .map_err(|fault| without_halt_markers(probe_fault_halt(fault)))?;
            // The deferred phase-boundary gate keeps its single-run semantics (no
            // taxonomy RERUN): it measures the ONE integrated tree once a start, so its
            // verdict carries no flaky annotation (a whole-tree deferred rerun is
            // out of this unit's scope). The DEMOTE-vs-HOLD decision, though, is
            // folded through the SAME single classification authority the inline
            // gate uses (self.taxonomy) - one fault earns one demotion policy
            // regardless of gate SITE.
            // The runner's dir is the run's checkout, but the deferred gate runs for no
            // unit worktree, so the digest it hands `emit_gate_verdict` stays "" (no
            // per-tree address to compute): it is NOT content-addressed by unit 1 (the owning
            // unit is empty and the cache is untouched at an empty digest). Its verdict still records normally, on no
            // commit, the run's note beside its evidence.
            let recorded_evidence = format!("{why_rerun}{}{}", res.note, res.evidence);
            let row = VerdictRow {
                replay_key: &key,
                unit: "",
                gate: gid,
                pass: res.pass,
                flaky: false,
                evidence: &recorded_evidence,
                command: &gc.run,
                commit: "",
            };
            let recorded = self.emit_gate_verdict(&row, "", None)?;
            if res.pass {
                acted.extend(recorded);
            }
            // Feed the ratchet the same way an inline gate does, so a deferred
            // gate's trust still moves on its history (its ceiling is Silent,
            // like Core). Only the fresh run feeds it; a replay must not re-emit
            // the (non-keyed) promote/demote events. A clean pass promotes; a
            // FAILURE is classified through self.taxonomy for the demote-vs-hold
            // decision ONLY (still single-run, no rerun): an `infra` class HOLDS
            // the ratchet (FailNoDemote) - an outage must never cost a deferred
            // gate its earned autonomy, exactly as at an inline gate - while a
            // product/flaky class and any UNMATCHED failure demote (FailDemote) as
            // before. Routing through the taxonomy (not a hardcoded FailDemote)
            // keeps ONE failure-classification authority across both gate sites.
            let ratchet = if res.pass {
                GateRatchet::CleanPass
            } else {
                // Classify the single deferred run (an UNMATCHED failure is a
                // plain `product` defect, exactly as the inline site resolves
                // None), then fold demote-vs-hold through the SAME single
                // authority the inline gate uses, so one fault earns one demotion
                // policy regardless of gate SITE.
                let sig = Signal::from_output(res.evidence.clone());
                let class = self
                    .taxonomy
                    .classify(&sig)
                    .map(|rule| rule.class)
                    .unwrap_or(failure::FailureClass::Product);
                GateRatchet::for_persistent_failure(class)
            };
            let starts_at = &self.cfg.workflow.defaults.autonomy;
            let (promoted, demoted, autonomy) = self.record_gate(gid, kind, ratchet, starts_at);
            if promoted {
                self.emit(
                    TYPE_GATE_PROMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            } else if demoted {
                self.emit(
                    TYPE_GATE_DEMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            }
            if !res.pass {
                // A lesson records WHY for the next run's grounding. It is
                // advisory (unlike the verdict above and the DeferredGateFailed below, which
                // gate done).
                let _ = self.emit_lesson(
                    None,
                    gid,
                    &format!(
                        "deferred gate {gid:?} failed at the phase boundary: {}",
                        res.evidence
                    ),
                    None,
                    None,
                );
                self.emit(
                    TYPE_DEFERRED_GATE_FAILED,
                    json!({"gate": gid, "evidence": res.evidence}),
                )?;
            }
        }
        // A battery over the settled tree completed, so the run's end is next: its passes are
        // history.
        if settled {
            self.settle_battery("deferred", &acted)?;
        }
        Ok(())
    }

    /// Record a gate's run on the ratchet, a newly-tracked gate starting at the autonomy
    /// `starts_at` spells (§3.2, §4.3): its stage's
    /// ([`effective_autonomy`](crate::config::Workflow::effective_autonomy)), or
    /// `defaults.autonomy` for a gate run at the phase boundary, which is no one stage's.
    ///
    /// The `ratchet` argument is the three-way outcome the failure taxonomy resolved for
    /// this gate run (spec 10, unit 2): a clean pass promotes normally; a flaky
    /// pass-with-warning and a persistent infra failure move the autonomy NOWHERE (they
    /// neither demote nor build promotion trust); a believed-real failure demotes exactly
    /// as a gate failure did before.
    pub(super) fn record_gate(
        &self,
        gid: &str,
        kind: gate::Kind,
        ratchet: GateRatchet,
        starts_at: &str,
    ) -> (bool, bool, gate::Autonomy) {
        let mut tracker = self.gate_tracker.lock().unwrap();
        let autonomy = gate::parse::<gate::Autonomy>(starts_at);
        // Carry the gate's real Kind onto the tracked gate so the ratchet honors
        // its ceiling: an Elevated gate can be promoted to AutoNotify but never
        // proposed for Silent (it always surfaces a notification a human can veto).
        let g = tracker.entry(gid.to_string()).or_insert_with(|| Gate {
            id: gid.to_string(),
            run: String::new(),
            kind,
            autonomy,
            history: Vec::new(),
        });
        // The history entry records whether the gate ultimately passed (a flaky rerun
        // pass counts as a pass for the run's evidence); the promotion/demotion below
        // then applies the class-specific ratchet effect.
        let pass = matches!(ratchet, GateRatchet::CleanPass | GateRatchet::FlakyPass);
        g.history.push(gate::HistoryEntry { pass });
        match ratchet {
            GateRatchet::CleanPass => {
                if gate::propose_promotion(g) {
                    // Promotion is PROPOSED, never auto-applied (§4.3): surface it but
                    // keep the gate at its current autonomy until a human approves. The
                    // proposed step is capped at the gate kind's ceiling.
                    let proposed = gate::next_autonomy(g);
                    g.history.clear();
                    return (true, false, proposed);
                }
                (false, false, g.autonomy)
            }
            GateRatchet::FlakyPass => {
                // A pass-with-warning (a flaky/infra MIXED rerun): it must NEVER demote
                // the ratchet, and it also builds no promotion trust - a flaky green is
                // not a clean green. Reset the clean-pass streak, leave autonomy put.
                g.history.clear();
                (false, false, g.autonomy)
            }
            GateRatchet::FailDemote => {
                // A believed-real failure (a product gate, or a flaky gate that stayed
                // red across every rerun): demote exactly as a gate failure did before.
                let (new_a, demoted) = gate::auto_demote(g, false);
                if demoted {
                    g.autonomy = new_a;
                    g.history.clear();
                    return (false, true, g.autonomy);
                }
                (false, false, g.autonomy)
            }
            GateRatchet::FailNoDemote => {
                // A persistent INFRA failure: it charges a remediation attempt like any
                // failure (the caller still treats the gate as failed), but an outage
                // must not cost the gate its earned autonomy, so it does NOT demote. The
                // pushed fail entry naturally breaks any promotion streak.
                (false, false, g.autonomy)
            }
        }
    }
}
