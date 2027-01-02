//! Every crate's prompt-surface registry groups.

use rigger_domain::prompt_surface::Group;

/// Every crate's registry groups, the one enumeration: the domain's, the conductor's, the
/// driver's, the dash's, then the binary crate's, each list in its own order. The outer crates'
/// lists carry the lib's store predicate, so the `core` lane holds the domain's and the binary
/// crate's alone.
pub fn all_groups() -> Vec<&'static Group> {
    [
        rigger_domain::prompt_surface::prompt_groups(),
        #[cfg(any(feature = "store", not(feature = "core")))]
        rigger_conductor::prompt_surface::prompt_groups(),
        #[cfg(any(feature = "store", not(feature = "core")))]
        rigger_agent_host::prompt_surface::prompt_groups(),
        #[cfg(any(feature = "store", not(feature = "core")))]
        rigger_servers::prompt_surface::prompt_groups(),
        rigger::prompt_surface::prompt_groups(),
    ]
    .into_iter()
    .flatten()
    .collect()
}
