use super::{contextgraph, json, Error, RunCtx, UnitTree};

impl RunCtx<'_> {
    /// Record a `LessonLearned` about `unit_name`, answering its append's outcome. `about` names
    /// what the lesson is about when given (the spec-defect stop names the spec, spec 112
    /// criterion 5); without it the lesson is about the files `wt` touched, and about the run's
    /// spec file when neither names one ([`Self::record_lesson`]). `key`, when given,
    /// records it under that replay key, so a step re-reaching the same lesson appends nothing.
    /// Every caller but two records its lesson best-effort and discards the outcome. The
    /// spec-defect stop propagates it, since its later records must never stand over a lesson that
    /// was not written, and so does the lesson on a re-planner's files, whose tree goes next.
    pub(super) fn emit_lesson(
        &self,
        wt: Option<&dyn UnitTree>,
        unit_name: &str,
        summary: &str,
        key: Option<&str>,
        about: Option<&[String]>,
    ) -> Result<(), Error> {
        // The lesson is ABOUT the files the unit touched. The conductor commits the
        // worktree before gating (§3.2, FIX 2), so a plain `git status` is clean by
        // the time a unit escalates - we use `changed_since_base` (the committed diff
        // unioned with any residual dirty files) so the lesson still names the real
        // artifact, not an empty set.
        let about: Vec<String> = match about {
            Some(about) => about.to_vec(),
            None => wt
                .and_then(|w| w.changed_since_base().ok())
                .unwrap_or_default(),
        };
        let uid = uuid::Uuid::new_v4().to_string();
        let id = format!("lesson-{unit_name}-{}", &uid[..8]);
        self.record_lesson(key, &id, summary, about)
    }

    /// Record the `LessonLearned` `id` saying `summary` about `about`, under the replay key `key`
    /// when given: the one place every lesson the conductor records takes its location
    /// (op-105-conductor-lessons-carry-a-location). An `about` that names no file names the run's
    /// spec file instead, so a file-seeded read reaches the lesson; the lesson is recorded either
    /// way, about nothing when the run's spec cannot be read, since a lost lesson costs more than
    /// a coarse location.
    pub(super) fn record_lesson(
        &self,
        key: Option<&str>,
        id: &str,
        summary: &str,
        about: Vec<String>,
    ) -> Result<(), Error> {
        let mut about: Vec<String> = about.into_iter().filter(|path| !path.is_empty()).collect();
        if about.is_empty() {
            let spec = self
                .read_current_run()
                .map(|run| crate::run::current_run_spec_path(&run))
                .unwrap_or_default();
            about.extend(Some(spec).filter(|spec| !spec.is_empty()));
        }
        let payload = json!({"id": id, "summary": summary, "about": about});
        match key {
            Some(key) => self.emit_keyed(key, contextgraph::TYPE_LESSON_LEARNED, payload),
            None => self.emit(contextgraph::TYPE_LESSON_LEARNED, payload),
        }
    }
}
