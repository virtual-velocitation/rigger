//! THE SOURCE SWEEP (spec 121, criterion 18): every production string literal of 40 or more
//! characters with a space in a crate's `prompt_surface` module is carried by a registry group.
//!
//! The sweep reads every `.rs` file under `crates/` and `src/` the shared production-boundary
//! reader keeps, each through its cut, and sweeps the files named `prompt_surface.rs`. A literal
//! (escaped, raw or byte, line continuations joined) qualifies by shape alone, and it is
//! registered when the text of a group `rigger::prompt_surface::all_groups()` returns contains
//! it. A literal outside a `prompt_surface` module is not checked.
//!
//! The suite also holds THE CHECK OF THE COMMITTED DOCUMENTS (spec 233): each document `rigger
//! docs` renders is committed as the binary built from this tree renders it. It is here because
//! the test gate runs this suite for every change to production code, templates included, and to
//! a document.

use crate::common::cli::{rendered_outputs, run_rigger_ok, temp_project};
use crate::common::fixtures::{production_files, read_text};
use crate::common::repo::{repo_root, rs_files_under};
use crate::source_audit::{is_comment_line, tokenize, RawKind};

/// The texts of the groups the registry holds.
fn group_texts() -> Vec<&'static str> {
    rigger::prompt_surface::all_groups()
        .iter()
        .map(|group| group.text)
        .collect()
}

/// The production text of every `.rs` file under the repository's `crates/` and `src/`.
fn production_tree() -> Vec<(String, String)> {
    let root = repo_root();
    production_files(&root, &rs_files_under(&root, &["crates", "src"]))
}

/// Every qualifying literal of each crate's `prompt_surface` module in the real tree is carried
/// by a registry group.
#[test]
fn every_qualifying_literal_of_a_prompt_surface_module_is_registered() {
    assert_eq!(
        sweep(&production_tree(), &group_texts()),
        Vec::<String>::new()
    );
}

/// The five registry crates each hold a `prompt_surface` module, which the sweep reads by its
/// name; each is also prompt-bearing by its own token.
#[test]
fn the_sweep_reads_every_registry_module() {
    let swept: Vec<String> = production_tree()
        .into_iter()
        .filter(|(file, text)| in_module(file) && prompt_bearing(text))
        .map(|(file, _)| file)
        .collect();
    assert_eq!(
        swept,
        [
            "crates/rigger-agent-host/src/prompt_surface.rs",
            "crates/rigger-conductor/src/prompt_surface.rs",
            "crates/rigger-domain/src/prompt_surface.rs",
            "crates/rigger-servers/src/prompt_surface.rs",
            "src/prompt_surface.rs",
        ]
    );
}

#[test]
fn a_string_literal_token_decodes_to_its_value() {
    let rows: &[(&str, &str, Option<&str>)] = &[
        ("plain", r#""plain text""#, Some("plain text")),
        ("line feed", r#""a\nb""#, Some("a\nb")),
        ("tab", r#""a\tb""#, Some("a\tb")),
        ("carriage return", r#""a\rb""#, Some("a\rb")),
        ("nul", r#""a\0b""#, Some("a\0b")),
        ("backslash", r#""a\\b""#, Some("a\\b")),
        ("double quote", r#""a\"b""#, Some("a\"b")),
        ("single quote", r#""a\'b""#, Some("a'b")),
        ("hex", r#""a\x41b""#, Some("aAb")),
        ("unicode", r#""a\u{e9}b""#, Some("a\u{e9}b")),
        (
            "unicode with an underscore",
            r#""a\u{0_e9}b""#,
            Some("a\u{e9}b"),
        ),
        ("continuation", "\"one \\\n      two\"", Some("one two")),
        (
            "crlf continuation",
            "\"one \\\r\n\r\n\ttwo\"",
            Some("one two"),
        ),
        ("a trailing backslash", "\"ab\\\"", Some("ab")),
        ("unterminated", "\"ab", None),
        ("raw", r#"r"a\nb""#, Some("a\\nb")),
        ("hashed raw", r##"r#"say "hi""#"##, Some("say \"hi\"")),
        ("byte", r#"b"a\tb""#, Some("a\tb")),
        ("byte raw", r##"br#"a\b"#"##, Some("a\\b")),
        ("char", "'a'", None),
        ("escaped char", r"'\n'", None),
        ("number", "40", None),
    ];
    for (case, token, value) in rows {
        assert_eq!(string_value(token).as_deref(), *value, "{case}");
    }
}

/// A text of exactly `chars` characters holding one space.
fn spaced(chars: usize) -> String {
    format!("a b{}", "x".repeat(chars - 3))
}

#[test]
fn a_literal_qualifies_at_forty_characters_with_a_space() {
    let rows: Vec<(&str, String, Vec<Literal>)> = vec![
        ("39 characters", format!("f(\"{}\");", spaced(39)), vec![]),
        (
            "40 characters",
            format!("f(\"{}\");", spaced(40)),
            vec![(1, spaced(40))],
        ),
        (
            "41 characters",
            format!("f(\"{}\");", spaced(41)),
            vec![(1, spaced(41))],
        ),
        (
            "40 with no space",
            format!("f(\"{}\");", "x".repeat(40)),
            vec![],
        ),
        (
            "counted decoded, an escape one character",
            format!("f(\"{}\\t\");", spaced(38)),
            vec![],
        ),
        (
            "an escape reaching 40 decoded",
            format!("f(\"{}\\t\");", spaced(39)),
            vec![(1, format!("{}\t", spaced(39)))],
        ),
        (
            "counted in characters, 39 of them in 40 bytes",
            format!("f(\"{}\\u{{e9}}\");", spaced(38)),
            vec![],
        ),
        (
            "an identifier is no literal",
            "let r = 1;".to_string(),
            vec![],
        ),
        (
            "a continuation joined",
            "f(\"the first half of it, \\\n     and the second half\");".to_string(),
            vec![(1, "the first half of it, and the second half".to_string())],
        ),
        (
            "a raw literal",
            format!("f(r#\"{}\"#);", spaced(40)),
            vec![(1, spaced(40))],
        ),
        (
            "a raw literal's CRLF line break read as LF",
            format!("f(r\"{}\r\nend\");\r\n", spaced(40)),
            vec![(1, format!("{}\nend", spaced(40)))],
        ),
        (
            "an escaped literal's CRLF line break read as LF",
            format!("f(\"{}\r\nend\");\r\n", spaced(40)),
            vec![(1, format!("{}\nend", spaced(40)))],
        ),
        (
            "a line comment",
            format!("// f(\"{}\");", spaced(40)),
            vec![],
        ),
        (
            "a block comment",
            format!("/* f(\"{}\"); */", spaced(40)),
            vec![],
        ),
        (
            "every literal, on its own line, in order",
            format!(
                "fn f() {{}}\nconst A: &str = \"{}\";\n\nconst B: &str = \"{}\";",
                spaced(40),
                spaced(45)
            ),
            vec![(2, spaced(40)), (4, spaced(45))],
        ),
    ];
    for (case, source, expected) in rows {
        assert_eq!(qualifying_literals(&source), expected, "{case}");
    }
}

#[test]
fn a_file_is_prompt_bearing_by_a_token_on_a_code_line() {
    let rows: &[(&str, bool)] = &[
        ("use crate::spawn::SpawnOpts;", true),
        ("fn host(h: &dyn SpawnHost) {}", true),
        ("use rigger::prompt_surface::all_groups;", true),
        ("let x = 1; // SpawnOpts", true),
        ("// SpawnOpts", false),
        ("    // SpawnHost", false),
        ("/// prompt_surface", false),
        ("//! SpawnOpts", false),
        ("/* SpawnOpts */", true),
        ("// SpawnOpts\nfn f() {}", false),
        ("// note\nuse crate::spawn::SpawnOpts;", true),
        ("fn f() {}", false),
        ("", false),
    ];
    for (text, expected) in rows {
        assert_eq!(prompt_bearing(text), *expected, "{text:?}");
    }
}

/// A registry group's text, as the sweep's synthetic registry.
const GROUP_TEXT: &str = "Answer with one verdict line: APPROVE or REJECT, then the reason.";
/// A qualifying literal [`GROUP_TEXT`] contains.
const CONTAINED: &str = "one verdict line: APPROVE or REJECT, then the reason";
/// A qualifying literal no group carries.
const OPERATOR_LINE: &str = "an operator reads this line and no agent ever does";
/// A file outside every `prompt_surface` module.
const OUTSIDE: &str = "src/cli/a.rs";
/// A crate's `prompt_surface` module.
const MODULE: &str = "crates/x/src/prompt_surface.rs";
/// A file whose name only ends like a module's.
const NAMED_LIKE: &str = "src/cli/my_prompt_surface.rs";

/// A source holding `literals` one per line from line 1.
fn holding(literals: &[&str]) -> String {
    literals
        .iter()
        .map(|literal| format!("const _: &str = \"{literal}\";\n"))
        .collect()
}

#[test]
fn the_sweep_reports_each_module_literal_no_group_carries() {
    let unregistered =
        |line: usize| format!("{MODULE}:{line}: {OPERATOR_LINE:?} is in no registry group");
    let outside = format!(
        "use crate::spawn::SpawnOpts;\n{}",
        holding(&[OPERATOR_LINE])
    );
    let rows = [
        (
            "a group's exact text, and a literal it contains",
            MODULE,
            holding(&[GROUP_TEXT, CONTAINED]),
            vec![],
        ),
        (
            "each literal no group carries, on its line",
            MODULE,
            holding(&[CONTAINED, OPERATOR_LINE, OPERATOR_LINE]),
            vec![unregistered(2), unregistered(3)],
        ),
        (
            "a prompt-bearing file outside every module",
            OUTSIDE,
            outside.clone(),
            vec![],
        ),
        (
            "a file only named like a module",
            NAMED_LIKE,
            outside,
            vec![],
        ),
    ];
    for (case, file, source, expected) in rows {
        assert_eq!(
            sweep(&[(file.to_string(), source)], &[GROUP_TEXT]),
            expected,
            "{case}"
        );
    }
}

// --- the sweep ---

/// The tokens whose spelling on a code line of a file's production text makes the file
/// prompt-bearing.
const TOKENS: [&str; 3] = ["SpawnOpts", "SpawnHost", "prompt_surface"];

/// The fewest characters a qualifying literal holds.
const MIN_CHARS: usize = 40;

/// A qualifying literal: the 1-based line it opens on and its decoded value.
type Literal = (usize, String);

/// Every violation of the sweep over the production `sources` against the registry's group
/// `texts`: each qualifying literal of a `prompt_surface` module that no group text contains.
fn sweep(sources: &[(String, String)], texts: &[&str]) -> Vec<String> {
    sources
        .iter()
        .filter(|(file, _)| in_module(file))
        .flat_map(|(file, text)| {
            qualifying_literals(text)
                .into_iter()
                .filter(|(_, value)| !texts.iter().any(|group| group.contains(value.as_str())))
                .map(move |(line, value)| {
                    format!("{file}:{line}: {value:?} is in no registry group")
                })
        })
        .collect()
}

/// Whether `file` is a crate's `prompt_surface` module.
fn in_module(file: &str) -> bool {
    file.rsplit('/').next() == Some("prompt_surface.rs")
}

/// Whether the production `text` spells one of [`TOKENS`] on a line whose first non-blank
/// characters are not `//`.
fn prompt_bearing(text: &str) -> bool {
    text.lines()
        .any(|line| !is_comment_line(line) && TOKENS.iter().any(|token| line.contains(token)))
}

/// Each string literal of `text` of at least [`MIN_CHARS`] characters holding a space, as the
/// 1-based line it opens on and its decoded value, in source order. Comments hold none. A CRLF
/// line break reads as LF, as rustc reads it before lexing.
fn qualifying_literals(text: &str) -> Vec<Literal> {
    let chars: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    tokenize(&chars)
        .into_iter()
        .filter(|token| token.kind == RawKind::Lit)
        .filter_map(|token| Some((token.line, string_value(&token.text)?)))
        .filter(|(_, value)| value.chars().count() >= MIN_CHARS && value.contains(' '))
        .collect()
}

/// The value of the string-literal `token` (escaped, raw, or either as bytes), or `None` for a
/// char or number literal: a raw literal's body as written, an escaped one's through
/// [`unescape`].
fn string_value(token: &str) -> Option<String> {
    let token = token.strip_prefix('b').unwrap_or(token);
    if let Some(raw) = token.strip_prefix('r') {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        return Some(raw[hashes + 1..raw.len() - 1 - hashes].to_string());
    }
    Some(unescape(token.strip_prefix('"')?.strip_suffix('"')?))
}

/// The value of an escaped literal's `body`: each escape decoded as Rust decodes it, and a line
/// continuation (a backslash ending the line) dropping the line break and the whitespace after it.
fn unescape(body: &str) -> String {
    let mut value = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => value.push('\n'),
            Some('t') => value.push('\t'),
            Some('r') => value.push('\r'),
            Some('0') => value.push('\0'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                value.push(char::from(
                    u8::from_str_radix(&hex, 16).expect("a \\x escape"),
                ));
            }
            Some('u') => {
                let hex: String = chars
                    .by_ref()
                    .skip(1)
                    .take_while(|c| *c != '}')
                    .filter(|c| *c != '_')
                    .collect();
                let code = u32::from_str_radix(&hex, 16).expect("a \\u escape");
                value.push(char::from_u32(code).expect("a scalar value"));
            }
            Some('\n' | '\r') => {
                while chars
                    .next_if(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
                    .is_some()
                {}
            }
            Some(other) => value.push(other),
            None => {}
        }
    }
    value
}

/// The built binary renders into an empty project, and each file it renders there is the one this
/// repository holds at the same path: a document that differs, or is missing, is named.
#[test]
fn every_committed_rendered_document_is_its_render() {
    let project = temp_project();
    let stale: Vec<String> = rendered_outputs(&run_rigger_ok(project.path(), &["docs"]))
        .into_iter()
        .filter(|rel| {
            let committed = std::fs::read_to_string(repo_root().join(rel)).ok();
            committed != Some(read_text(&project.path().join(rel)))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "these rendered documents differ from a fresh render or are missing: {stale:?}; run \
         `rigger docs` and commit the result"
    );
}
