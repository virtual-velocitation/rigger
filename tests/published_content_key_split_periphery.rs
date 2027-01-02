//! Periphery (contract / API / integration) tests for the PUBLISHED content-key split:
//! `rigger::ingest::derived_key_spans`, the one parser of the `<prefix>/<file>@<hash>#<i>` form
//! a derived row of the log carries.
//!
//! These run OUTSIDE the crate, over the library's PUBLIC surface (`rigger::...`), so a consumer
//! reads the key authority's own parse instead of re-spelling the format. What the inside-out tests
//! are structurally blind to is WHERE the two parts lie: the batch identity STARTS the key and ends
//! BEFORE the `@` that begins the generation. That one byte is not cosmetic - a second spelling of
//! the format had already drifted at exactly that boundary while an `is_some()` assertion stayed
//! green over both - so the offsets are what an external test has to pin.
//!
//! Everything is compiled unconditionally, so this suite runs in BOTH feature lanes.

use rigger::ingest::derived_key_spans;

// ---------------------------------------------------------------------------
// The API edge: WHERE the published split says the two parts lie
// ---------------------------------------------------------------------------

/// THE ONE-BYTE BOUNDARY, pinned from outside the crate.
///
/// The batch identity STARTS the key and ends BEFORE the `@` that begins the generation. Both
/// halves are load-bearing and neither is provable by a test that only asks whether a split was
/// found:
///
/// - `identity.start == 0`: every key naming this batch begins with its identity;
/// - ending BEFORE the `@` is where a hand-rolled second spelling of this format had already
///   drifted. The two spellings produce identities differing by exactly one byte, both well formed,
///   and they disagree about which keys belong to a batch.
///
/// The cases below include the shapes the format is ambiguous about on purpose - a path carrying
/// the format's own `@` and `#` separators, which a real tree really produces (a version-pinned
/// vendored directory) - and a multi-byte path, because the ranges are BYTE offsets and slicing one
/// off a character boundary panics rather than answering wrongly.
#[test]
fn the_batch_identity_starts_the_key_and_ends_before_the_at_sign() {
    let cases = [
        ("gc/src/alpha.rs@h1#0", "gc/src/alpha.rs", "h1"),
        (
            "gd/specs/sample.md@deadbeef#12",
            "gd/specs/sample.md",
            "deadbeef",
        ),
        // The `<file>` span carries the format's own separators: split from the RIGHT.
        (
            "gc/src/pkg@1.2.3/lib.rs@h9#3",
            "gc/src/pkg@1.2.3/lib.rs",
            "h9",
        ),
        ("gd/a#1/b@2/c.md@cafe#7", "gd/a#1/b@2/c.md", "cafe"),
        // A multi-byte path: the returned offsets must land on character boundaries.
        (
            "gc/src/caf\u{e9}-\u{2192}.rs@h1#0",
            "gc/src/caf\u{e9}-\u{2192}.rs",
            "h1",
        ),
    ];

    for (key, identity, generation) in cases {
        let (spans_identity, spans_generation) = derived_key_spans(key)
            .unwrap_or_else(|| panic!("the key authority's own form must parse: {key}"));

        assert_eq!(
            spans_identity.start, 0,
            "the batch identity must START the key ({key}); a prefix range that does not begin at \
             0 describes no prefix, and a store cannot seek this batch's history with it"
        );
        assert_eq!(
            &key[spans_identity.clone()],
            identity,
            "the batch identity of {key} must be the whole <prefix>/<file> span"
        );
        assert!(
            key.starts_with(&key[spans_identity.clone()]),
            "every key naming this batch must BEGIN with the identity ({key}); that is the property \
             the store's range seek rests on"
        );
        assert!(
            !key[spans_identity.clone()].ends_with('@'),
            "the identity of {key} must end BEFORE the `@` that begins the generation. Ending \
             THROUGH it is the exact one-byte drift a second spelling of this format introduced"
        );
        assert_eq!(
            key.as_bytes().get(spans_identity.end).copied(),
            Some(b'@'),
            "the byte at the identity's end must be the `@` separator itself ({key})"
        );
        assert_eq!(
            spans_generation.start,
            spans_identity.end + 1,
            "the generation must begin immediately after that `@` ({key})"
        );
        assert_eq!(
            &key[spans_generation.clone()],
            generation,
            "the generation of {key} must be the content hash between the `@` and the `#<i>` tail"
        );
        assert_eq!(
            key.as_bytes().get(spans_generation.end).copied(),
            Some(b'#'),
            "the byte at the generation's end must be the `#` that starts the index tail ({key})"
        );
    }
}
