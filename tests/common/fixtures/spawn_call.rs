//! What a driver is called with and the holds it writes: fixtures no conductor is named in.

use rigger::eventstore::Event;
use rigger_domain::agent::{Error, SpawnOpts};

use super::test_spawn_host;

/// A no-op emit sink for an `AgentDriver::spawn` whose emits the test does not observe.
pub fn no_emit(_: &str, _: serde_json::Value) -> Result<(), Error> {
    Ok(())
}

/// A hold by `by` of `cause` carrying `action`, the fields a held step's line names.
pub fn hold_naming(cause: &str, action: &str, by: &str) -> rigger::run::RunHeld {
    rigger::run::RunHeld {
        cause: cause.to_string(),
        action: action.to_string(),
        by: by.to_string(),
        ..Default::default()
    }
}

/// A `RunHeld` event of `cause` by `by`, every other field at its default.
pub fn held_event(cause: &str, by: &str) -> Event {
    run_held_event(&hold_naming(cause, "", by))
}

/// A `RunHeld` event carrying `body`.
pub fn run_held_event(body: &rigger::run::RunHeld) -> Event {
    body.to_event().unwrap()
}

/// A `RunReleased` event by `by`, the hold having stood `held_for_s` seconds.
pub fn released_event(by: &str, held_for_s: u64) -> Event {
    rigger::run::RunReleased {
        by: by.to_string(),
        held_for_s,
    }
    .to_event()
    .unwrap()
}

/// The spawn options of an attempt-0 implementer spawn `id` carrying a fixed persona prompt.
pub fn implementer_opts(id: &str) -> SpawnOpts {
    SpawnOpts {
        id: id.to_string(),
        attempt: 0,
        system_prompt: "You implement findings.".to_string(),
        ..SpawnOpts::new(test_spawn_host())
    }
}
