//! The one stable, dependency-free hash every derived id goes through, over bytes and over a text.

/// FNV-1a/64 over `bytes`: the workspace's ONE stable, dependency-free hash (never for security).
/// Its output is identical across processes, machines, builds and releases, unlike `std`'s
/// `DefaultHasher`, so every id derived through it reproduces: a playbook's slug (the pool is a
/// reproducible projection - the same lesson text always rebuilds to the same file name), a
/// criterion's stable id, a gate's input digest, a project id derived from its remote, a registry
/// entry's file stem, a source file's content key and a coupling community's id.
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// A line-ending-normalized content hash: `"a\r\nb\r\n"` and `"a\nb\n"` hash identically, so the
/// SAME source keys the SAME entry whether it was checked out with CRLF (Windows) or LF (Unix).
/// Uses a fixed-seed FNV-1a - deliberately chosen over `DefaultHasher` (whose seed the stdlib does
/// NOT guarantee stable across builds) - so the value is a stable content key across processes,
/// builds, and machines.
pub fn content_hash(src: &str) -> String {
    let normalized = src.replace("\r\n", "\n");
    format!("{:016x}", fnv1a_64(normalized.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::{content_hash, fnv1a_64};

    /// The published FNV-1a/64 test vectors: a seed, prime or algorithm change moves every id
    /// derived from the hash, so each one is pinned.
    #[test]
    fn fnv1a_64_answers_the_published_test_vectors() {
        let rows: [(&[u8], u64); 3] = [
            (b"", 0xcbf2_9ce4_8422_2325),
            (b"a", 0xaf63_dc4c_8601_ec8c),
            (b"foobar", 0x8594_4171_f739_67e8),
        ];
        for (bytes, hash) in rows {
            assert_eq!(
                fnv1a_64(bytes),
                hash,
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn content_hash_is_line_ending_normalized() {
        assert_eq!(content_hash("a\r\nb\r\n"), content_hash("a\nb\n"));
    }

    #[test]
    fn content_hash_is_a_stable_fixed_seed_value() {
        // FNV-1a's offset basis is the hash of the empty string: pinning it catches a seed or
        // algorithm change, which would move every key derived from it across builds.
        assert_eq!(content_hash(""), "cbf29ce484222325");
        assert_ne!(content_hash("a"), content_hash("b"));
        // Known answers over bytes, so the prime and the CRLF normalization are pinned too.
        assert_eq!(content_hash("fn main() {}\n"), "355463d2db8c9b7f");
        assert_eq!(content_hash("a\r\nb\r\n"), "78ed6781f136a14e");
    }
}
