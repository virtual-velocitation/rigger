//! What a test asks a spawn with: the request, its host and what its agent runs at. Nothing here
//! touches a file, so the domain's tests read it too.

use rigger::eventstore::Event;
use rigger::spawn::{spawn_id, SpawnEvent, SpawnRequest, SpawnResult, META_USAGE, USAGE_COUNTS};
use rigger_domain::progress::{RunStamped, SpawnLaunched, ENDED_COMPLETED, ENDED_STOPPED};
use rigger_domain::run::{RunHeld, RunReleased};

/// A minimal request for the crate's unit tests: the deterministic id derived from `unit` +
/// `role` + `attempt` (so it cannot drift from the labels), every optional field empty.
#[cfg(test)]
pub fn test_request(
    unit: &str,
    stage: &str,
    role: &str,
    attempt: u32,
    prompt: &str,
) -> SpawnRequest {
    SpawnRequest {
        id: spawn_id(unit, role, attempt),
        unit: unit.to_string(),
        stage: stage.to_string(),
        prompt: prompt.to_string(),
        ..SpawnRequest::default()
    }
}

/// The request of the spawn `id`, of the unit its id names, every other field empty.
pub fn requested_spawn(id: &str) -> Event {
    let request = SpawnRequest {
        id: id.to_string(),
        unit: rigger_domain::spawn::unit_of(id)
            .unwrap_or_default()
            .to_string(),
        ..SpawnRequest::default()
    };
    request.to_event().unwrap()
}

/// A successful result of `id` whose `usage` holds `counts`, in the order of [`USAGE_COUNTS`].
pub fn reported_result(id: &str, counts: [u64; 4]) -> Event {
    let usage: serde_json::Map<String, serde_json::Value> = (USAGE_COUNTS.iter())
        .zip(counts)
        .map(|(key, count)| (key.to_string(), count.into()))
        .collect();
    let meta = serde_json::json!({ META_USAGE: usage });
    (SpawnResult::ok(id, "done").with_meta(meta))
        .to_event()
        .unwrap()
}

/// The records of a run in which the agent `id` was asked for, was stopped for silence while the run
/// was held, and got no answer since the run was let go, each beside the second it is made at.
pub fn stopped_for_silence(id: &str) -> Vec<(u64, Event)> {
    let fault = SpawnResult::liveness_fault(id, "silent", "infra");
    let released = RunReleased {
        held_for_s: 20,
        ..RunReleased::default()
    };
    vec![
        (50, requested_spawn(id)),
        (60, RunHeld::default().to_event().unwrap()),
        (70, fault.to_event().unwrap()),
        (80, released.to_event().unwrap()),
    ]
}

/// The launch records beside [`stopped_for_silence`]: the launch that was stopped, opened and closed,
/// then the one a later driver launched the agent `id` again by, opened and closed. The first two are
/// those on record before that, and the first three those while it works.
pub fn launched_again(id: &str) -> [(u64, Event); 4] {
    let opens = |launch| SpawnLaunched {
        spawn: id.to_string(),
        launch,
        ..SpawnLaunched::default()
    };
    let closes = |launch, ended| SpawnLaunched::closed(id, launch, "", ended, "");
    [
        (51, opens(0)),
        (71, closes(0, ENDED_STOPPED)),
        (90, opens(1)),
        (95, closes(1, ENDED_COMPLETED)),
    ]
    .map(|(second, record)| (second, record.to_stamped_event("r").unwrap()))
}

/// An operator's helper copy as its `(file, text)` under `.claude/agents/`.
pub type HelperFile<'a> = (&'a str, &'a str);

/// An operator's own copies of the two fan-out helpers: each differs from the embedded helper in
/// every field, and the `lookup` copy declares two of the three rigger tools the embedded one
/// does, in another order.
pub const OPERATOR_HELPER_COPIES: [HelperFile; 2] = [
    (
        "lookup.md",
        "---\nname: lookup\ndescription: The operator's own lookup helper.\nmodel: sonnet\n\
         tools: mcp__rigger__rigger_peers, mcp__rigger__rigger_graph, Read\n---\n\
         Answer one question about one node, the operator's way.\n",
    ),
    (
        "verify.md",
        "---\nname: verify\ndescription: The operator's own verify helper.\nmodel: haiku\n\
         tools: Read, Bash\n---\nRun one check, the operator's way.\n",
    ),
];

/// The spawn host a test's spawns carry: the one test-side spelling of the struct the production
/// resolver `hooks::resolve_spawn_host` returns, with the grep-guard off, over a checkout holding
/// exactly the [`OPERATOR_HELPER_COPIES`] and declaring no specs location, so its producer output
/// is `specs/`; a spawn that reads its helpers anywhere but the host carries the embedded text
/// instead of these copies, and a test pinning the copies goes red. The models the host offers
/// are unread and no spec is named, as that resolver leaves them. A test that needs another value
/// of a field spreads this one.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn test_spawn_host() -> rigger_domain::agent::SpawnHost {
    rigger_domain::agent::SpawnHost {
        grep_guard: false,
        helpers: OPERATOR_HELPER_COPIES
            .iter()
            .map(|(file, text)| rigger_domain::agent::HelperCopy {
                name: file.to_string(),
                text: text.to_string(),
                present: true,
            })
            .collect(),
        read_helpers: |_| Some(Vec::new()),
        producer_output: "specs/".to_string(),
        offered: None,
        spec: None,
    }
}

/// The choice `by` made, for `why`, that an agent runs at `models` and `effort`.
pub fn run_at(models: &[&str], effort: &str, why: &str, by: &str) -> rigger_domain::run_at::RunAt {
    rigger_domain::run_at::RunAt {
        models: models.iter().map(|model| model.to_string()).collect(),
        effort: effort.to_string(),
        why: why.to_string(),
        by: by.to_string(),
    }
}

/// The choice map holding each `(agent id, choice)` of `choices`.
pub fn run_at_map<'a>(
    choices: impl IntoIterator<Item = (&'a str, rigger_domain::run_at::RunAt)>,
) -> rigger_domain::run_at::RunAtMap {
    rigger_domain::run_at::RunAtMap(
        choices
            .into_iter()
            .map(|(agent, choice)| (agent.to_string(), choice))
            .collect(),
    )
}
