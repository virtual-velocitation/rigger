//! What the replay driver's tests spawn and park.

use rigger::config::AgentDef;
use rigger::eventstore::sqlite::Store;
use rigger::spawn_store;

use super::test_request;

/// A worker on `sonnet` that reads and edits.
pub fn sonnet_worker() -> AgentDef {
    AgentDef {
        id: "worker".into(),
        model: "sonnet".into(),
        tools: ["Read", "Edit"].map(String::from).to_vec(),
        ..Default::default()
    }
}

/// Parks unit `unit`'s first `role` spawn in the current run, as the replay driver does.
pub fn park(store: &Store, unit: &str, role: &str, prompt: &str) {
    spawn_store::park_in_run(store, &test_request(unit, unit, role, 0, prompt), "", "").unwrap();
}
