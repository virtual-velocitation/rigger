//! Plan-critique fixtures: the widget unit a scripted planner proposes, the plan protocol a planner's task closes
//! with, what it states of the models the session host offers and the line that opens it, what a
//! re-plan's directive says of a unit's choices, what an adjudicator is told of the choices a reject
//! states and the words of it a prompt is searched for, the whole DAG
//! critique prompt, the disjoint and unknown overlap texts, the line a re-plan
//! round opens with, what a unit with no choice states and the verdict paragraph it is spelled
//! from, what is said of a re-planner's file changes, the adjudicator's reject line, the
//! records a spec-defect stop appends (spec 112, criterion 5), and the text a run's task shows the
//! way to raise a question about its spec with (spec 201), which is the conductor's own.

use rigger::conductor::{META_REPLAY_KEY, TYPE_SPEC_DEFECT};
use rigger::contextgraph::TYPE_LESSON_LEARNED;
use rigger::eventstore::Event;
use rigger::ledger::TYPE_UNIT_ESCALATED;
use rigger_conductor::prompt_surface::QUESTION_ASK;
use rigger_domain::prompt_surface::fill;

use super::QUESTION_DATA;

/// The one unit a scripted planner proposes.
pub const WIDGET_UNIT: &str = "u-widget";

/// The criterion [`WIDGET_UNIT`] serves, which the plan-critique fixtures plan against.
pub const WIDGET_CRITERION: &str = "the widget renderer is implemented";

/// What a prompt states of the models the session host offers when that list was not read.
pub const HOST_MODELS_UNREAD: &str = "The session host's list of offered models is unknown.\n";

/// What a prompt states of the models the session host offers when they are the `host_models()`
/// of the spawn fixtures.
pub const HOST_MODELS_STATED: &str = "The models the session host offers, as it states them, each \
    with its effort levels:\n\
    - model-a: \"For the hardest work\" (efforts: low, high)\n\
    - model-b: \"For quick work\" (efforts: none stated)\n";

/// The line a prompt's statement of the models the session host offers opens with, as
/// [`HOST_MODELS_STATED`] spells it.
pub fn host_models_lead() -> &'static str {
    HOST_MODELS_STATED
        .split_inclusive('\n')
        .next()
        .unwrap_or_default()
}

/// The plan protocol that closes a planner's task, as the planner is served it when the models
/// the session host offers were not read ([`HOST_MODELS_UNREAD`]): the framing and contract
/// sentences, `implementer` as the agent of the `UnitProposed` shape, `agents` as the ids its
/// `run_at` is keyed by, with no sentence on them when there are none, and `criteria` as the
/// criteria block.
pub fn plan_protocol_text(implementer: &str, agents: &[&str], criteria: &str) -> String {
    let agent_ids = if agents.is_empty() {
        String::new()
    } else {
        format!(
            "A unit's `run_at` is keyed by these agent ids: {}. A proposal that names another \
             `agent` keys that agent's entry by its own id.\n",
            agents.join(", ")
        )
    };
    format!(
        "\n\nYou are the planner. The conductor has ALREADY created one baseline implement \
         unit per acceptance criterion below - the spec is decomposed by construction. Your \
         job is to REFINE that baseline, not to re-decompose it. Each part of a split \
         echoes the split criterion's id and ends its `criterion` text with an OWNS sentence \
         naming its part.\n\
         Each criterion below is shown with a STABLE id in [brackets]. When your unit serves \
         a criterion, your unit SUPERSEDES (replaces) that criterion's baseline - it does NOT \
         run alongside it - so identify the criterion you serve by ECHOING its id: copy the \
         id shown in brackets next to that criterion into the `criterion_id` field (the \
         brackets are display delimiters - the conductor accepts the id with or without \
         them). The conductor pairs your unit with its baseline by that id, so even if you \
         reword or truncate the criterion text in `criterion`, the correct id still \
         supersedes the one baseline (no duplicate). A wrong or missing `criterion_id` is \
         what makes your unit run as an EXTRA unit on top of the baseline (duplicated work). \
         Propose a unit for every criterion, one you would leave as its baseline included. In \
         `criterion`, copy the criterion's text word for word, then add one sentence that \
         begins with the word OWNS and lists each file the unit changes as a backticked path \
         (in a part of a split it is the one OWNS sentence that names the part). The conductor \
         keeps that sentence only where `criterion` opens with the criterion's exact words, \
         and a unit which names no file starts with none. Several units \
         echoing the SAME id (a real split) all run and replace the one baseline.\n\
         Propose each unit by calling the rigger_emit tool with type \"UnitProposed\" \
         and data:\n\
         {{\"id\":\"<short-id>\",\"agent\":\"{implementer}\",\"criterion\":\"<the spec criterion \
         it serves>\",\"criterion_id\":\"<the id shown in [brackets] next to that \
         criterion>\",\"needs\":[\"<unit ids it depends on>\"],\"run_at\":{{\"<agent \
         id>\":{{\"models\":[\"<the model to run on>\",\"<the model to use when the one \
         before it is unavailable>\"],\"effort\":\"<the effort to run at>\",\"why\":\"<why, \
         in one sentence>\"}}}}}}\n\
         `run_at` states, by agent id, the models, the effort or both that agent runs at in \
         this unit, and why. An entry replaces that agent's earlier entry for the unit whole, \
         an agent id left out keeps its earlier entry, and an agent with no entry runs at its \
         persona's own model and effort.\n\
         {agent_ids}\
         {HOST_MODELS_UNREAD}\
         A unit whose `criterion_id` is none of the ids below still runs, but as a \
         genuinely-new sub-unit that the conductor flags as unmatched. Every unit you propose \
         - a refinement, a split, or a new sub-unit - automatically runs the fan-out \
         template's own gates; you never need to name them.\n\n\
         The acceptance criteria to refine against (echo the [id] shown next to each \
         criterion into that unit's `criterion_id`, and copy the text word for word into \
         `criterion`):\n\
         {criteria}\n"
    )
}

/// What a re-plan's directive says each kind of re-emit does to the needs and choices its unit
/// holds, in the directive's order: one under the unit's own id, then one under a new id.
pub const REPLAN_CHOICE_RULES: [&str; 2] = [
    "its needs edges are replaced and its `run_at` is laid over the unit's. Needs left \
     out are dropped, so a re-emit that changes only `run_at` restates them. An entry \
     replaces that agent's earlier entry whole, and an agent id left out of `run_at` \
     keeps its earlier entry.",
    "A unit under a NEW id starts with only the `run_at` its own proposal states.\n\n",
];

/// The words of [`next_attempt_text`] that say a reject may state the next attempt's choice.
pub const NEXT_ATTEMPT_CHOICE: &str =
    "your verdict line may also state what the unit's agents run at";

/// The words of [`next_attempt_text`] that open what this attempt's agents run at.
pub const THIS_ATTEMPT_CHOICE: &str = "What this attempt's agents were chosen to run at:";

/// What an adjudicator told of a choice is told beside the rest of its contract: how its
/// reject states the next attempt's for the agent ids `agents`, that `choice` is this
/// attempt's, and `models`, what stands for the models the host offers.
pub fn next_attempt_text(agents: &str, choice: &str, models: &str) -> String {
    format!(
        " On a reject, {NEXT_ATTEMPT_CHOICE} from its next attempt on, as \
         \"run_at\":{{\"<agent id>\":{{\"models\":[\"<the model to run on>\",\"<the model to \
         use when the one before it is unavailable>\"],\
         \"effort\":\"<the effort to run at>\",\"why\":\"<why, in one sentence>\"}}}}, keyed \
         by these agent ids: {agents}. Each entry states the models, the effort or both, and \
         why. An entry replaces that agent's earlier entry for the unit whole, an agent id \
         left out keeps its earlier entry, and an agent with no entry runs at its persona's \
         own model and effort.\n\
         {THIS_ATTEMPT_CHOICE} {choice}\n\
         {models}"
    )
}

/// The verdict paragraph every round of the DAG critique prompt closes with: its cause contract
/// asks for `spec-ambiguity` - the cause the spec-defect stop reads, spelled here as the
/// adjudicator must write it - only on a defect in a criterion's own text no decomposition can
/// remove, and for `decomposition-conflict` on every defect a re-plan can fix and when unsure.
pub fn dag_critique_verdict_paragraph() -> String {
    "Render your final verdict as a JSON line: {\"verdict\":\"approve\"} to release the \
         fan-out, or {\"verdict\":\"reject\"} to send the decomposition back to the planner. \
         A reject's cause follows this gate's contract, which governs it over any generic cause \
         wording in your persona: \"cause\":\"spec-ambiguity\" only when the upheld defect is in \
         a criterion's own text and no decomposition can remove it (two criteria that contradict \
         under every landing order, a criterion no plan can satisfy, a demanded mitigation no \
         criterion owns); \"cause\":\"decomposition-conflict\" for every defect a re-plan can \
         fix (twin units, a missing exclusion between units, a unit owning no criterion, a \
         split the planner chose). When unsure, \"cause\":\"decomposition-conflict\"."
        .to_string()
}

/// The overlap text naming `units`, those with no file grounded, as the line lists them.
pub fn dag_unknown_overlap(units: &str) -> String {
    format!(
        "\nBlast-radius overlap (informational): no file is grounded for unit(s) {units}, so \
         nothing is known of what they share.\n"
    )
}

/// The overlap text of a DAG whose every proposed unit has a file and no two units share one.
pub const DAG_DISJOINT_OVERLAP: &str = "\nBlast-radius overlap (informational): every proposed \
    unit has a DISJOINT blast radius.\n";

/// The line a re-plan round's DAG critique prompt opens with, above the reject it quotes.
pub const DAG_PRIOR_REJECT_HEADER: &str = "A prior plan-critique REJECTED this decomposition:\n";

/// What a unit's line of the DAG critique prompt states when no choice of models and effort was
/// stated for it.
pub const NO_CHOICE_STATED: &str = "none stated";

/// [`dag_critique_prompt_stating`] over one `[id, criterion, needs, blast radius]` per unit, each
/// line stating [`NO_CHOICE_STATED`].
pub fn dag_critique_prompt(units: &[[&str; 4]], overlap: &str) -> String {
    let units: Vec<[&str; 5]> = units
        .iter()
        .map(|&[id, criterion, needs, radius]| [id, criterion, needs, radius, NO_CHOICE_STATED])
        .collect();
    dag_critique_prompt_stating(&units, overlap)
}

/// The whole DAG critique prompt of a round no reject precedes: its opener, one line per `[id,
/// criterion, needs, blast radius, choices]` of `units`, `choices` the models and effort its
/// agents were chosen to run at as the line states them, the `overlap` text and the
/// [`dag_critique_verdict_paragraph`].
pub fn dag_critique_prompt_stating(units: &[[&str; 5]], overlap: &str) -> String {
    let list: String = units
        .iter()
        .map(|[id, criterion, needs, radius, choices]| {
            format!(
                "- `{id}`: criterion={criterion:?}; needs=[{needs}]; blast radius=[{radius}]; \
                 run_at=[{choices}]\n"
            )
        })
        .collect();
    format!(
        "You are the plan-critique gate. Review the PROPOSED unit DAG below - the decomposition \
         the planner produced - BEFORE any implementer runs, and judge it against the \
         decomposition rules in your persona: the CROSS-UNIT rules that per-unit review cannot \
         see.\n\nProposed units:\n{list}{overlap}\n{}\n",
        dag_critique_verdict_paragraph()
    )
}

/// The halt a plan-critique spec-defect stop reports, naming the run's spec as `spec` spells it
/// and the stopping reject's upheld finding ids as `upheld` lists them, for a run with no branch of
/// its own: the one expected text the stop's tests read (the conductor's formatter pin keeps its
/// own literals).
pub fn spec_defect_halt_text(spec: &str, upheld: &str) -> String {
    format!(
        "amend the spec and relaunch: plan-critique found a spec defect in {spec} ({upheld}); \
         critique the amended spec, then start the run again"
    )
}

/// What the re-planner, the lesson on its file changes and the next round's reviewers are all
/// told of them.
pub const REPLAN_FILES_RULE: &str = "A re-planner's file changes do not land: the review tree it \
     works in is thrown away after the re-plan, commits and all, and only the records it makes \
     are kept.";

/// The lesson on the plan-critique gate that the re-planner's session `spawn` changed `files`.
pub fn leavings_lesson(spawn: &str, files: &str) -> String {
    format!(
        "{REPLAN_FILES_RULE} In the review tree of the plan-critique gate \"plan-critique\", \
         session {spawn} changed: {files}"
    )
}

/// A plan-critique adjudicator's reject line carrying `cause` and upholding `upheld`.
pub fn critique_reject(cause: &str, upheld: &[&str]) -> String {
    serde_json::json!({"verdict": "reject", "upheld": upheld, "discarded": [], "cause": cause})
        .to_string()
}

/// The `(type, replay key)` of every plan-critique spec-defect stop record in `events`, in log
/// order.
pub fn stop_records(events: &[Event]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| {
            let key = e.meta.get(META_REPLAY_KEY)?;
            key.contains("/spec-defect")
                .then(|| (e.type_.clone(), key.clone()))
        })
        .collect()
}

/// The replay key of the lesson the gate `plan-critique` records when it stops on its reject at
/// attempt 1.
pub const STOP_LESSON_KEY: &str = "plan-critique/spec-defect-lesson#1";

/// The replay key of the `SpecDefect` that stop records.
pub const STOP_SPEC_DEFECT_KEY: &str = "plan-critique/spec-defect#1";

/// The replay key of the escalation that stop records.
pub const STOP_ESCALATED_KEY: &str = "plan-critique/spec-defect-escalated#1";

/// The three records the gate `plan-critique` appends when it stops on its reject at attempt 1,
/// each once, in order: the lesson, the `SpecDefect` and the escalation, each under its key.
pub fn the_stop_records() -> Vec<(String, String)> {
    [
        (TYPE_LESSON_LEARNED, STOP_LESSON_KEY),
        (TYPE_SPEC_DEFECT, STOP_SPEC_DEFECT_KEY),
        (TYPE_UNIT_ESCALATED, STOP_ESCALATED_KEY),
    ]
    .into_iter()
    .map(|(t, k)| (t.to_string(), k.to_string()))
    .collect()
}

/// The index in `events` of the event recorded under replay `key`.
pub fn keyed_index(events: &[Event], key: &str) -> usize {
    events
        .iter()
        .position(|e| e.meta.get(META_REPLAY_KEY).map(String::as_str) == Some(key))
        .unwrap_or_else(|| panic!("no event under {key}"))
}

/// The payload of the event recorded under replay `key` in `events`.
pub fn keyed_payload(events: &[Event], key: &str) -> serde_json::Value {
    serde_json::from_slice(&events[keyed_index(events, key)].data).unwrap()
}

/// The whole text a task of a run started from `spec`, a plain relative path, shows its agent the
/// one way to raise a question about it with (spec 201).
pub fn question_ask_about(spec: &str) -> String {
    let spec = serde_json::Value::from(spec).to_string();
    fill(QUESTION_ASK, &[("spec", &spec)])
}

/// How often `task` holds the whole way to ask about `spec` ([`question_ask_about`]), and how
/// often it shows the data of any question.
pub fn ask_counts(task: &str, spec: &str) -> (usize, usize) {
    (
        task.matches(&question_ask_about(spec)).count(),
        task.matches(QUESTION_DATA).count(),
    )
}
