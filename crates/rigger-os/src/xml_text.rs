//! Text escaped for the documents rigger writes: a login entry's property list and the console's
//! page.

/// `text` as XML character data: each of `&`, `<`, `>`, `"` and `'` as its entity, which an HTML
/// page reads as the same text too.
pub fn xml_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            c => escaped.push(c),
        }
    }
    escaped
}
