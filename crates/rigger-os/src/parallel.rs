//! How many threads a parallel walk on this machine runs on.

/// The default worker width for a parallel walk: one worker per logical core, falling back to
/// a single worker when the machine's parallelism cannot be queried. This is the ONE place the
/// default width is decided, so every walk that does not name a width agrees on it. The width never
/// changes a walk's OUTPUT (the map is index-preserving) - only how fast it is produced.
pub fn default_workers() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::default_workers;

    #[test]
    fn default_workers_is_at_least_one() {
        // A walk that does not name a width must always get a usable pool - at least one worker even
        // when the machine's parallelism cannot be queried, so the walk never degrades to zero work.
        assert!(default_workers() >= 1, "the default pool is never empty");
    }
}
