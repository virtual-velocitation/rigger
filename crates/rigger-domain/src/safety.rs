//! The conductor's rails: bounded remediation that escalates rather than spinning. Every failure escalates or is bounded-retried,
//! never silently dropped and never infinite. Pure functions the conductor calls.

/// The default remediation bound before escalation.
pub const MAX_RETRIES: u32 = 3;

/// Decision after a failed unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Retry,
    Escalate,
}

/// Remediation is the outcome of remediating a failed unit.
#[derive(Clone, Copy, Debug)]
pub struct Remediation {
    pub decision: Decision,
    pub attempts: u32,
}

/// Remediate a failed unit: bounded retries, then escalation to a human. `attempts` is how many
/// attempts are counted against it now, the one that just failed included when it counts; `max`
/// is the bound (use MAX_RETRIES by default).
pub fn remediate(attempts: u32, max: u32) -> Remediation {
    let decision = if attempts >= max {
        Decision::Escalate
    } else {
        Decision::Retry
    };
    Remediation { decision, attempts }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_then_escalates() {
        assert_eq!(remediate(1, MAX_RETRIES).decision, Decision::Retry);
        assert_eq!(remediate(2, MAX_RETRIES).decision, Decision::Retry);
        assert_eq!(remediate(3, MAX_RETRIES).decision, Decision::Escalate);
    }
}
