//! THE TEXT SCAN FIXTURE: a file the lookup's text scan decodes before it searches, and the skip
//! line its text section states for the files it cannot search whole, shared by the lookup's own
//! scan tests and the root suite that drives a lookup through the binary. It names no crate, so
//! every lane compiles it.

/// The bytes of `text` as UTF-16LE text after its byte-order mark.
pub fn utf16le_with_bom(text: &str) -> Vec<u8> {
    [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect()
}

/// The text section's line after its scope line when a scan counts `binary` and `unreadable`
/// files it could not search whole.
pub fn skip_line(binary: usize, unreadable: usize) -> String {
    format!(
        "not searched whole: {binary} binary (the search stopped at a NUL byte), {unreadable} \
         unreadable"
    )
}
