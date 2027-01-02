//! What a call hands over of what is unread where its host shows only so much beside one (spec 245): how long
//! a text is as such a host measures it, and the words a page opens with or is, which the domain's tests, the
//! stores' and the binary's share. Each sentence is the product's own, filled.

use rigger_domain::prompt_surface::{fill, UNREAD_LEFT, UNREAD_TOO_LONG};

/// How long `text` is as a host measures what it shows beside a call.
pub fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// What a call is told where `count` records stay unread behind those `words` tell.
pub fn with_unread(count: usize, words: &str) -> String {
    fill(UNREAD_LEFT, &[("count", &count.to_string())]) + "\n\n" + words
}

/// What a call is told where `count` records are unread and the oldest is longer than the host shows beside
/// a call.
pub fn too_long_to_tell(count: usize) -> String {
    fill(UNREAD_TOO_LONG, &[("count", &count.to_string())])
}
