//! The count-and-byte budget rule a bounded reply is cut by: [`within_budget`], and the
//! [`Budget`] admission rule it walks by; and the one line a record's words are told on
//! ([`one_line`], [`normalize_ws`], [`unbroken`], and its first sentence, [`first_sentence`]) or a
//! list is ([`escaped_list`]); and the words of a reply without its verdict line ([`words_of`]).

use serde_json::{Map, Value};

use crate::prompt_surface::debug_escaped;

/// The longest a record's words run on one line, in bytes, before they are clipped with `...`: the line
/// names the record, and `rigger graph --show <id>` reads the whole of it.
pub const LINE_BYTES: usize = 480;

/// `s` trimmed, with every internal run of whitespace, line ends included, collapsed to a single space:
/// the one normalization. It puts a record's words on one line, and it is what the supersede match
/// compares criteria by: the planner is told to cite the criterion text VERBATIM
/// (`render_plan_protocol`), so an exact match is the contract, and normalizing both sides makes it
/// robust to incidental reflowing without loosening into fuzzy matching (a planner that PARAPHRASES a
/// criterion will not match, and is correctly treated as a new sub-unit on top of the baseline).
pub fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first sentence of `text` on one line ([`normalize_ws`]): up to and with its first `.`, `?` or
/// `!` that a space follows, however long. A text with no such mark is whole.
pub fn first_sentence(text: &str) -> String {
    let mut line = normalize_ws(text);
    let mark =
        (line.as_bytes().windows(2)).position(|two| matches!(two, [b'.' | b'?' | b'!', b' ']));
    if let Some(at) = mark {
        line.truncate(at + 1);
    }
    line
}

/// The words of `text`: its lines that are not a JSON object, as the line a verdict is read from is.
pub fn words_of(text: &str) -> String {
    let is_words = |line: &&str| serde_json::from_str::<Map<String, Value>>(line).is_err();
    let words: Vec<&str> = text.lines().filter(is_words).collect();
    words.join("\n").trim().to_string()
}

/// `text` on one line: its whitespace collapsed ([`normalize_ws`]), and clipped at [`LINE_BYTES`],
/// on a character boundary, with `...`.
pub fn one_line(text: &str) -> String {
    clipped_line(text).0
}

/// [`one_line`] of `text`, and whether its words were clipped.
pub fn clipped_line(text: &str) -> (String, bool) {
    let mut line = normalize_ws(text);
    let clipped = line.len() > LINE_BYTES;
    if clipped {
        let mut cut = LINE_BYTES - "...".len();
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push_str("...");
    }
    (line, clipped)
}

/// `text` on one line: each control character, a line break or an escape a terminal acts on among
/// them, and each of the two separators Unicode breaks a line at beside those, is a space.
pub fn unbroken(text: &str) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    text.replace(breaks, " ")
}

/// `items` joined by `, `, each escaped ([`debug_escaped`]), so a newline in one cannot end
/// the line that lists them.
pub fn escaped_list(items: &[String]) -> String {
    items
        .iter()
        .map(|item| debug_escaped(item))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The ONE budget rule its callers share - the conductor's `DagOverlap::block`, `packet_rows`
/// and prompt sections (through `render_capped_section`), and `rigger peers` / the
/// `rigger_peers` tool (through `peers_json`) alike: walking
/// `entries` in their ranked order (newest first for a prompt section, best-ranked first for
/// peers), keep the leading ones while fewer than `verbatim_n` are kept AND the next entry's
/// `size` still fits under `budget_bytes`; the first entry that crosses either cap ends the
/// slice, so the kept prefix is the best-ranked slice the caps allow and everything after it is
/// left out. Entries are produced lazily, so nothing past
/// the cut is rendered.
pub fn within_budget<T>(
    entries: impl IntoIterator<Item = T>,
    verbatim_n: usize,
    budget_bytes: usize,
    size: impl Fn(&T) -> usize,
) -> Vec<T> {
    let mut budget = Budget::new(verbatim_n, budget_bytes);
    entries
        .into_iter()
        .take_while(|entry| budget.admit(size(entry)))
        .collect()
}

/// The ONE admission rule behind [`within_budget`] and the conductor's `packet_hunks`: an entry
/// is admitted while fewer than
/// `verbatim_n` are admitted AND its bytes fit under `budget_bytes` beside every entry admitted
/// before it. [`within_budget`] stops at the first entry it refuses; `packet_hunks` walks on.
pub struct Budget {
    verbatim_n: usize,
    budget_bytes: usize,
    kept: usize,
    used: usize,
}

impl Budget {
    /// A budget of `verbatim_n` entries and `budget_bytes`, nothing admitted yet.
    pub fn new(verbatim_n: usize, budget_bytes: usize) -> Self {
        Self {
            verbatim_n,
            budget_bytes,
            kept: 0,
            used: 0,
        }
    }

    /// Whether an entry of `bytes` fits beside the entries admitted so far, counting it in when it
    /// does.
    pub fn admit(&mut self, bytes: usize) -> bool {
        let fits = self.kept < self.verbatim_n && self.used + bytes <= self.budget_bytes;
        if fits {
            self.kept += 1;
            self.used += bytes;
        }
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::{first_sentence, within_budget, words_of};
    use std::cell::Cell;

    #[test]
    fn the_first_sentence_of_a_text_ends_at_its_first_mark_a_space_follows() {
        // (the case, the text, its first sentence)
        let rows = [
            ("empty", "", ""),
            ("blank", " \n\t ", ""),
            ("one sentence", "It draws the list.", "It draws the list."),
            ("several", " It draws.  It sorts. It counts. ", "It draws."),
            ("a full stop", "One. Two? Three!", "One."),
            ("a question mark", "One? Two! Three.", "One?"),
            ("an exclamation mark", "One! Two. Three?", "One!"),
            (
                "a mark inside a word",
                "Edit brief.rs first. Then stop.",
                "Edit brief.rs first.",
            ),
            (
                "no mark a space follows",
                "brief.rs and v1.2",
                "brief.rs and v1.2",
            ),
            (
                "a line break after a mark",
                "It draws.\nIt sorts.",
                "It draws.",
            ),
            (
                "a line break and no mark",
                "It draws\nthe list",
                "It draws the list",
            ),
        ];
        for (case, text, sentence) in rows {
            assert_eq!(first_sentence(text), sentence, "{case}");
        }
    }

    /// A reply's words are what stands beside its verdict line, paragraphs kept; a line that is no JSON object,
    /// a list among them, is words.
    #[test]
    fn the_words_of_a_reply_leave_out_its_verdict_line() {
        const LINE: &str = r#"{"verdict":"approve"}"#;
        for (text, words) in [
            (
                format!("I read it.\n\nIt holds.\n\n{LINE}\n"),
                "I read it.\n\nIt holds.",
            ),
            (LINE.to_string(), ""),
            ("It holds.\n[1]".to_string(), "It holds.\n[1]"),
        ] {
            assert_eq!(words_of(&text), words);
        }
    }

    /// One row: the entry sizes, the count cap, the byte cap, the indices kept and how many
    /// entries the walk produced.
    struct Row {
        name: &'static str,
        sizes: &'static [usize],
        verbatim_n: usize,
        budget_bytes: usize,
        kept: &'static [usize],
        produced: usize,
    }

    #[test]
    fn within_budget_keeps_the_leading_entries_its_budget_admits() {
        let rows = [
            Row {
                name: "the count cap ends the walk",
                sizes: &[1, 1, 1],
                verbatim_n: 2,
                budget_bytes: 10,
                kept: &[0, 1],
                produced: 3,
            },
            Row {
                name: "the byte cap ends the walk",
                sizes: &[4, 4, 4],
                verbatim_n: usize::MAX,
                budget_bytes: 10,
                kept: &[0, 1],
                produced: 3,
            },
            Row {
                name: "an entry that fills the byte cap to its last byte is admitted",
                sizes: &[5, 5],
                verbatim_n: usize::MAX,
                budget_bytes: 10,
                kept: &[0, 1],
                produced: 2,
            },
            Row {
                name: "the first refusal ends the walk while a later entry would fit",
                sizes: &[4, 9, 1],
                verbatim_n: usize::MAX,
                budget_bytes: 10,
                kept: &[0],
                produced: 2,
            },
        ];
        for row in rows {
            let produced = Cell::new(0);
            let entries = row.sizes.iter().enumerate().map(|(i, &size)| {
                produced.set(produced.get() + 1);
                (i, size)
            });
            let kept: Vec<usize> =
                within_budget(entries, row.verbatim_n, row.budget_bytes, |&(_, size)| size)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect();
            assert_eq!(kept, row.kept, "{}: the kept indices", row.name);
            assert_eq!(
                produced.get(),
                row.produced,
                "{}: the entries produced are the kept ones and the refused one that ended the walk, when one did",
                row.name
            );
        }
    }
}
