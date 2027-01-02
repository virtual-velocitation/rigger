//! What a use case knows of a unit's worktree without reaching it: whether its latest spawn lets it
//! be reclaimed, and the worktree adapter's error values, plain data which `rigger-worktree`
//! re-exports under its historical `worktree::Error` and `worktree::StepError` paths. The agent
//! interface's `Error` has no conversion from either: a worktree result reaches a conductor error
//! only through the conductor's one git step, which halts on a step git did not answer and passes
//! a refusal the unit's own work caused on as the stage's failure.

use crate::eventstore::Event;
use crate::spawn::SpawnEvent;

#[derive(Debug, thiserror::Error)]
#[error("worktree: {0}")]
pub struct Error(pub String);

/// How a CONTENT step failed: a git step whose refusal the unit's own work can cause - its
/// checkpoint commit, the merge of the run branch into its worktree and the acceptance of the run
/// branch's side of a conflicted path, a plan-stage landing's cherry-pick. Every other step is a
/// LIFECYCLE step, whose failure is a plain [`Error`], which converts into
/// [`StepError::Unanswered`].
#[derive(Debug, thiserror::Error)]
pub enum StepError {
    /// Git ran and refused the step (an exit status from 1 to 127: a hook's refusal, a merge
    /// refused over local changes, any error git returns rather than dies on), or rigger's own
    /// guard refused it before git ran (conflict-marker text a commit will not stage, a
    /// cherry-pick an earlier attempt left in progress): the stage's failure, as the unit's.
    #[error("worktree: {0}")]
    Refused(String),
    /// Git did not answer: it could not start, a signal ended it, or it died (an exit status of
    /// 128 or more: a lock, a corrupt object, a missing identity).
    #[error(transparent)]
    Unanswered(#[from] Error),
}

/// The spec-83 (criterion 1) worktree-fence verdict for one unit's LATEST requested spawn:
/// whether the unit's worktree may be reclaimed by the branch GC this pass runs, and the evidence
/// a log line can name so a vanished (or spared) worktree is attributable from the log
/// afterward.
///
/// A FENCE, not a replacement: a caller consults this only for a unit its OWN liveness
/// signal (the ledger's terminal read) already reads as terminal - this closes the gap where
/// that signal races ahead of a straggler spawn still working the SAME unit (a slower confirmatory
/// review lens after the deciding verdict already integrated the unit - spec 83's `u81c1`
/// observation), not a parallel or overriding notion of "unit in flight".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpawnFence {
    /// No spawn has EVER been requested for this unit - the fence has nothing to add; the
    /// caller's own liveness signal decides alone.
    NoSpawn,
    /// The unit's LATEST requested spawn has no recorded result - keep the worktree live
    /// regardless of the caller's own terminal read. A MISSING liveness marker is never
    /// reapable evidence on its own (spec 83 Design): both "no marker yet" and "a fresh
    /// marker" land here, since only a RECORDED RESULT (a real one, or the liveness fault its
    /// host records for a silent session) ever moves a spawn out of this arm.
    InFlight { spawn: String },
    /// The unit's LATEST requested spawn's result is recorded at event `position` `at` -
    /// eligible for reclaim. `hung` names whether that result is the liveness fault its host
    /// recorded ([`crate::spawn::SpawnResult::is_liveness_fault`]) rather
    /// than a worker- or courier-reported outcome, for a more specific evidence line.
    Terminal {
        spawn: String,
        at: crate::eventstore::Position,
        hung: bool,
    },
}

impl SpawnFence {
    /// Whether this verdict permits a worktree to be reclaimed this sweep: every arm does
    /// except [`SpawnFence::InFlight`] - `NoSpawn` has nothing to fence on, so the caller's
    /// own (pre-spec-83) signal governs alone, exactly as it did before this fence existed.
    pub fn permits_reclaim(&self) -> bool {
        !matches!(self, SpawnFence::InFlight { .. })
    }

    /// The human-readable evidence line named in a sweep's log output for `unit`, so a
    /// worktree's vanish (or its being spared) is attributable from the log after the fact.
    pub fn evidence(&self, unit: &str) -> String {
        match self {
            SpawnFence::NoSpawn => format!("unit {unit:?}: no spawn ever recorded for it"),
            SpawnFence::InFlight { spawn } => {
                format!(
                    "unit {unit:?}: latest spawn {spawn:?} is in flight (no recorded result yet)"
                )
            }
            SpawnFence::Terminal {
                spawn,
                at,
                hung: false,
            } => {
                format!(
                    "unit {unit:?}: latest spawn {spawn:?} terminal (result recorded at position {at})"
                )
            }
            SpawnFence::Terminal {
                spawn,
                at,
                hung: true,
            } => {
                format!(
                    "unit {unit:?}: latest spawn {spawn:?} hung past its max_wall_clock \
                     (its liveness fault was recorded at position {at})"
                )
            }
        }
    }
}

/// Classify `unit`'s LATEST requested spawn (spec 83, criterion 1): the one whose liveness
/// governs whether a worktree candidate the caller already reads as terminal may actually be
/// reclaimed. "Latest" is by REQUEST ORDER in `events` (the last
/// [`crate::spawn::TYPE_SPAWN_REQUESTED`] whose [`crate::spawn::SpawnRequest::unit`] matches) -
/// a unit accumulates one spawn per role per attempt (implementer, reviewer, adversary, ...),
/// and it is the most recently dispatched one that can still be working while an earlier one
/// already answered.
///
/// `events` should already be scoped to the run the caller cares about (e.g.
/// [`crate::run::current_run`]) - an unscoped slice risks matching a PRIOR run's
/// identically-named unit's already-resolved spawn as "the latest", which would wrongly
/// permit a reclaim this fence exists to prevent. Reuses [`crate::spawn::recorded`] /
/// [`crate::spawn::latest_result_event`] (the SAME spawn-request/result authority every other
/// liveness reader folds) rather than re-deriving a second notion of "answered".
pub fn spawn_fence(events: &[Event], unit: &str) -> SpawnFence {
    let mut latest: Option<crate::spawn::SpawnRequest> = None;
    for e in events {
        if e.type_ == crate::spawn::TYPE_SPAWN_REQUESTED {
            if let Ok(req) = crate::spawn::SpawnRequest::from_event(e) {
                if req.unit == unit {
                    latest = Some(req);
                }
            }
        }
    }
    let Some(req) = latest else {
        return SpawnFence::NoSpawn;
    };
    match crate::spawn::latest_result_event(events, &req.id) {
        // The latest result event for this id, at the position it sits at - the one later-wins
        // pick `result_of` reads too.
        Ok(Some(event)) => SpawnFence::Terminal {
            spawn: req.id,
            at: event.position,
            hung: crate::spawn::SpawnResult::from_event(event).is_ok_and(|r| r.is_liveness_fault()),
        },
        // A malformed result body degrades identically to "no result yet" - the same
        // conservative direction `result_of`'s own callers already take on decode failure.
        _ => SpawnFence::InFlight { spawn: req.id },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::{SpawnRequest, SpawnResult};
    use crate::test_support::{positioned, test_request};

    /// A request of `unit` for `role` at `attempt`.
    fn request(unit: &str, role: &str, attempt: u32) -> SpawnRequest {
        test_request(unit, unit, role, attempt, "task")
    }

    /// The event `of` is recorded as.
    fn event(of: &impl SpawnEvent) -> Event {
        of.to_event().unwrap()
    }

    #[test]
    fn spawn_fence_is_no_spawn_when_the_unit_has_never_requested_one() {
        assert_eq!(spawn_fence(&[], "ghost-unit"), SpawnFence::NoSpawn);
        assert!(SpawnFence::NoSpawn.permits_reclaim());
    }

    #[test]
    fn spawn_fence_is_in_flight_when_the_latest_spawn_has_no_recorded_result() {
        let req = request("u1", "implementer", 0);
        let fence = spawn_fence(&positioned(vec![event(&req)]), "u1");
        assert_eq!(
            fence,
            SpawnFence::InFlight {
                spawn: req.id.clone()
            }
        );
        assert!(
            !fence.permits_reclaim(),
            "an in-flight latest spawn must NOT permit a reclaim"
        );
        assert!(fence.evidence("u1").contains(&req.id));
    }

    #[test]
    fn spawn_fence_is_terminal_at_the_results_position_once_a_real_result_lands() {
        let req = request("u2", "implementer", 0);
        let fence = spawn_fence(
            &positioned(vec![event(&req), event(&SpawnResult::ok(&req.id, "done"))]),
            "u2",
        );
        assert_eq!(
            fence,
            SpawnFence::Terminal {
                spawn: req.id.clone(),
                at: 2,
                hung: false,
            }
        );
        assert!(fence.permits_reclaim());
        let ev = fence.evidence("u2");
        assert!(ev.contains(&req.id) && ev.contains('2'));
    }

    #[test]
    fn spawn_fence_is_terminal_at_the_position_of_its_spawns_latest_result() {
        let req = request("u5", "implementer", 0);
        let real = SpawnResult::ok(&req.id, "done");
        let fault = SpawnResult::liveness_fault(&req.id, "stale marker", "infra");
        // (case, the log, the position in it of the result the fence reads as the one that ended
        // the spawn)
        let rows: [(&str, Vec<Event>, u64); 2] = [
            // A decoy AFTER the real result reuses the SAME id in a DIFFERENT event type (a
            // re-parked `SpawnRequested`, unrealistic in production but constructible directly
            // on the log) - its JSON body still decodes successfully as a `SpawnResult` (both
            // share the `id` field, and `SpawnResult`'s other fields all default), so the pick
            // must match on TYPE *and* id, or the wrong-typed decoy's LATER position (or no
            // position at all) would leak into the evidence instead of the real result's.
            (
                "a later request reusing the id is no result",
                vec![event(&req), event(&real), event(&req)],
                2,
            ),
            (
                "a real result recorded after a liveness fault supersedes it, hang and position",
                vec![event(&req), event(&fault), event(&real)],
                3,
            ),
        ];
        for (case, events, at) in rows {
            assert_eq!(
                spawn_fence(&positioned(events), "u5"),
                SpawnFence::Terminal {
                    spawn: req.id.clone(),
                    at,
                    hung: false,
                },
                "{case}"
            );
        }
    }

    #[test]
    fn spawn_fence_names_a_liveness_fault_result_as_hung() {
        let mut req = request("u3", "implementer", 0);
        req.max_wall_clock = Some(60);
        let fault = SpawnResult::liveness_fault(&req.id, "stale marker", "infra");
        let fence = spawn_fence(&positioned(vec![event(&req), event(&fault)]), "u3");
        assert_eq!(
            fence,
            SpawnFence::Terminal {
                spawn: req.id.clone(),
                at: 2,
                hung: true,
            }
        );
        assert!(
            fence.permits_reclaim(),
            "a hung latest spawn IS reclaimable"
        );
        assert!(fence.evidence("u3").contains("hung"));
    }

    #[test]
    fn spawn_fence_tracks_only_the_units_latest_spawn_across_roles_and_attempts() {
        // Two roles for the SAME unit: the implementer already answered (attempt 0), but the
        // review-tier spawn requested AFTER it (attempt 1, a distinct role) has not - the
        // fence must follow the LATEST request, not the first one, keeping the worktree live.
        let first = request("u4", "implementer", 0);
        let answer = SpawnResult::ok(&first.id, "done");
        let review = request("u4", "adversary", 1);
        assert_eq!(
            spawn_fence(
                &positioned(vec![event(&first), event(&answer), event(&review)]),
                "u4"
            ),
            SpawnFence::InFlight {
                spawn: review.id.clone()
            },
            "the LATEST spawn (the still-unanswered review) governs, not the answered implementer"
        );
    }

    #[test]
    fn spawn_fence_scoped_out_of_a_prior_run_never_sees_its_resolved_spawn() {
        // A prior run's unit shared the same slug and its spawn is long resolved; an
        // UNSCOPED read would wrongly see it as terminal. Scoping to the current run (as
        // the conductor's branch GC does) must show `NoSpawn` instead - the current run
        // never requested anything for this unit.
        let prior = request("reused-slug", "implementer", 0);
        let mut events = vec![event(&prior), event(&SpawnResult::ok(&prior.id, "done"))];
        events.push(Event::new(
            crate::run::TYPE_RUN_STARTED,
            br#"{"run":"r2","criteria":["c"]}"#.to_vec(),
        ));
        let events = positioned(events);
        let scoped = crate::run::current_run(&events);
        assert_eq!(spawn_fence(&scoped, "reused-slug"), SpawnFence::NoSpawn);
    }
}
