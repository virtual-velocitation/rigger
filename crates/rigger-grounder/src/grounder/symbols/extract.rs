//! Symbol extraction: the ONE function that touches tree-sitter (architecture 5.5.3). It
//! runs an INJECTED grammar's `tags` query over a source string, and in Rust over each macro
//! invocation's re-parsed token tree, and lowers the uniform tags into the parser-free
//! `FileSymbols` model. Everything downstream sees `FileSymbols` and
//! never the parser - so per-language support is a registration (unit 2), and a language
//! whose query cannot tag a definition (its grammar gives it no name node, or the upstream query
//! already holds that node as a reference) also adds a read-off here, selected by the language
//! `extract` is given.

use crate::contextgraph::query::separator_is_path;
use crate::contextgraph::{
    CODE_KIND_CONSTANT, CODE_KIND_CONSTRUCTOR, CODE_KIND_DECLARATION, CODE_KIND_FIELD,
    CODE_KIND_FUNCTION, CODE_KIND_IMPL, CODE_KIND_MACRO, CODE_KIND_METHOD, CODE_KIND_MODULE,
    CODE_KIND_OTHER, CODE_KIND_PROPERTY, CODE_KIND_STATIC, CODE_KIND_TRAIT, CODE_KIND_TYPE,
    CODE_KIND_VARIABLE, CODE_KIND_VARIANT, REF_KIND_CONST, REF_KIND_FIELD, REF_KIND_IMPL,
    REF_KIND_TYPE, REF_KIND_USE, REF_KIND_VARIANT,
};
use crate::grounder::symbols::model::{Def, FileSymbols, Kind, Lang, Qualifier, SymRef};
use rigger_domain::code_facts::{Bound, Recorded};
use rigger_domain::wave::normalize_ws;
use tree_sitter::StreamingIterator;

/// Map a grammar tag's syntax-type NAME (the name half of a `tags.scm` category, e.g.
/// "function", "method", "struct", "class", "interface", "trait", "module", "constant", "macro",
/// "static", "variant", "field", "variable", "constructor", "property") to a rigger `Kind`. Unknown names fold to `Other`,
/// so the model stays grammar-agnostic and a new grammar never forces a `Kind` variant.
fn kind_of(syntax_type: &str) -> Kind {
    match syntax_type {
        "function" => Kind::Function,
        "method" => Kind::Method,
        "struct" | "class" | "enum" | "type" | "interface" => Kind::Type,
        "trait" => Kind::Trait,
        "impl" => Kind::Impl,
        "module" | "namespace" => Kind::Module,
        "constant" => Kind::Constant,
        "macro" => Kind::Macro,
        "static" => Kind::Static,
        "variant" => Kind::Variant,
        "field" => Kind::Field,
        "variable" => Kind::Variable,
        "constructor" => Kind::Constructor,
        "property" => Kind::Property,
        _ => Kind::Other,
    }
}

/// Map a grammar tag's reference SUFFIX (the `<kind>` of a `@reference.<kind>` capture) to the
/// kind of reference it tags, spelled as the `EdgeInferred` payload spells it (spec 117,
/// CAPTURES): `class`, `type` and `interface` a type reference, `implementation` an impl,
/// `constant` a const read, `field` a field and `import` a use. `call`, `send` and every suffix
/// not named here give `None`, a call, as an unknown definition name folds to `Other` in
/// [`kind_of`].
fn ref_kind_of(suffix: &str) -> Option<&'static str> {
    match suffix {
        "class" | "type" | "interface" => Some(REF_KIND_TYPE),
        "implementation" => Some(REF_KIND_IMPL),
        "constant" => Some(REF_KIND_CONST),
        "field" => Some(REF_KIND_FIELD),
        "import" => Some(REF_KIND_USE),
        _ => None,
    }
}

/// THE NAME FILTER (spec 116): whether a definition whose leaf is `leaf` names nothing in `lang`.
/// The empty leaf names nothing in any language. `_` names nothing in Go and Rust, whose
/// grammars make it the blank identifier, which nothing can refer to; in JS, TS, Python and C#
/// `_` is an ordinary name its `_(..)` calls resolve to.
fn is_nameless(lang: Lang, leaf: &str) -> bool {
    leaf.is_empty() || (leaf == "_" && matches!(lang, Lang::Go | Lang::Rust))
}

/// A DECLARATION (spec 116): whether `node`, the own node of a function, method or constructor
/// definition, has no body. Rust's is a `function_signature_item`, a trait required fn or an
/// extern block's fn; Go's is an interface's `method_elem`, and a `function_declaration` or a
/// `method_declaration` holding no `body`; C#'s is a `method_declaration`, a
/// `destructor_declaration`, a `local_function_statement`, a `constructor_declaration`, an
/// `operator_declaration` or a `conversion_operator_declaration` holding no `body` (an interface,
/// `abstract`, `extern` or `partial` member); TS's is a `function_signature` (an ambient or
/// overload function), a `method_signature` (an interface's method) or an
/// `abstract_method_signature`. It reads the node alone, so a grammar sharing one
/// of those node types shares its rule.
fn is_declaration(node: tree_sitter::Node) -> bool {
    match node.kind() {
        "function_signature_item"
        | "method_elem"
        | "function_signature"
        | "method_signature"
        | "abstract_method_signature" => true,
        "function_declaration"
        | "method_declaration"
        | "destructor_declaration"
        | "local_function_statement"
        | "constructor_declaration"
        | "operator_declaration"
        | "conversion_operator_declaration" => node.child_by_field_name("body").is_none(),
        _ => false,
    }
}

/// A FUNCTION-VALUED FIELD (spec 116): whether `node`, the own node of a field definition, holds
/// an arrow function or a function expression as its `value`, a JS `field_definition` or a TS
/// `public_field_definition` (`act = () => {}`), which is then a method. It reads the node alone,
/// as [`is_declaration`] does, those two value types being JS's and TS's alone.
fn is_function_valued(node: tree_sitter::Node) -> bool {
    node.child_by_field_name("value")
        .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression"))
}

/// A PYTHON METHOD (spec 116): whether `node`, the own node of a definition, is a Python
/// `function_definition` whose nearest enclosing definition is a `class_definition`, the
/// statements, blocks and `decorated_definition` wrappers between them passed through; a def
/// nested in a function, a method's included, is a function. It reads the node and its
/// ancestors alone, as [`is_declaration`] reads the node.
fn is_python_method(node: tree_sitter::Node) -> bool {
    node.kind() == "function_definition"
        && std::iter::successors(node.parent(), |n| n.parent())
            .find(|n| matches!(n.kind(), "class_definition" | "function_definition"))
            .is_some_and(|n| n.kind() == "class_definition")
}

/// THE LEAF of a tagged definition (spec 116): the name its `Def` and its caller range carry,
/// read over `node`, its own node, and `name`, the slice of the source its tag names. A C#
/// `destructor_declaration` is `~` and that identifier (`~Foo`), the grammar holding the `~`
/// outside the name node; a JS or TS definition named by a `string` (`declare module "x"`, a
/// member `"a-b"`), or the `string` node itself, is the text between its quotes
/// ([`unquoted`]); every other definition's leaf is the slice itself, a private member's `#`
/// and a numeric member's digits included. It reads the node alone, as [`is_declaration`]
/// does.
fn def_leaf(node: Option<tree_sitter::Node>, name: &str) -> String {
    match node {
        Some(n) if n.kind() == "destructor_declaration" => format!("~{name}"),
        Some(n) if n.child_by_field_name("name").unwrap_or(n).kind() == "string" => {
            unquoted(name).to_string()
        }
        _ => name.to_string(),
    }
}

/// The source text between the quotes of `text`, a JS or TS string's slice, escapes undecoded:
/// its first and last character dropped, a quote each; `text` itself when it is shorter than
/// two characters.
fn unquoted(text: &str) -> &str {
    text.get(1..text.len().saturating_sub(1)).unwrap_or(text)
}

/// Whether `node` is a Rust fn the compiler registers as a procedural macro: a `function_item`
/// whose outer attribute stack holds `#[proc_macro]`, `#[proc_macro_derive(..)]` or
/// `#[proc_macro_attribute]`, wherever in the stack it sits.
fn is_proc_macro_fn(node: tree_sitter::Node, source: &[u8]) -> bool {
    node.kind() == "function_item"
        && scan_attribute_stack(
            source,
            node.prev_sibling(),
            |n| n.prev_sibling(),
            |item, s| {
                let (_, name) = named_attribute(item, s)?;
                matches!(
                    name,
                    "proc_macro" | "proc_macro_derive" | "proc_macro_attribute"
                )
                .then_some(())
            },
        )
        .is_some()
}

/// The kind a definition the query tagged `tagged` lowers to, read over `node`, its own node
/// (the deepest one spanning its range): a function, method or constructor with no body
/// ([`is_declaration`]) is a `Declaration`, a function-valued field ([`is_function_valued`]) a
/// `Method`, a Python def in a class ([`is_python_method`]) a `Method`, and in Rust a proc-macro
/// fn ([`is_proc_macro_fn`]) is a `Macro`; every other definition keeps the kind its tag names.
fn lowered_kind(lang: Lang, tagged: Kind, node: Option<tree_sitter::Node>, source: &[u8]) -> Kind {
    match tagged {
        Kind::Function | Kind::Method | Kind::Constructor if node.is_some_and(is_declaration) => {
            Kind::Declaration
        }
        Kind::Field if node.is_some_and(is_function_valued) => Kind::Method,
        Kind::Function if node.is_some_and(is_python_method) => Kind::Method,
        _ if lang == Lang::Rust && node.is_some_and(|n| is_proc_macro_fn(n, source)) => Kind::Macro,
        _ => tagged,
    }
}

/// One file's source text with the byte offset each of its lines begins at, computed once per
/// [`extract`] so a byte maps to its line by one binary search ([`Source::line`]) rather than a
/// rescan of the text per definition.
struct Source<'s> {
    text: &'s str,
    line_starts: Vec<usize>,
}

impl<'s> Source<'s> {
    fn new(text: &'s str) -> Self {
        Source {
            text,
            line_starts: line_start_offsets(text),
        }
    }

    /// The 1-based line holding the byte at `at`.
    fn line(&self, at: usize) -> u32 {
        line_of_byte(&self.line_starts, at) + 1
    }

    /// The 1-based line of the last byte of `range`, a non-empty range: [`def_of`]'s end line, and
    /// a doc span's last line ([`Source::span`]), so a comment node holding its line's `\n` ends on
    /// its own line, never the next.
    fn last_line(&self, range: &std::ops::Range<usize>) -> u32 {
        self.line(range.end - 1)
    }

    /// The doc span of the doc lines over `range`, a non-empty range: the 1-based lines of its
    /// first byte and of its last.
    fn span(&self, range: &std::ops::Range<usize>) -> (u32, u32) {
        (self.line(range.start), self.last_line(range))
    }

    /// The tree-sitter point of the byte at `at`: its 0-based line and its byte column in it.
    fn point(&self, at: usize) -> tree_sitter::Point {
        let row = line_of_byte(&self.line_starts, at) as usize;
        tree_sitter::Point {
            row,
            column: at - self.line_starts[row],
        }
    }
}

/// THE ONE CONSTRUCTOR of a `Def` (spec 119, ONE EXTENT): every tagged, read-off and impl
/// definition [`extract`] records, in every language. `line` is the 1-based line its pass gives
/// it (a tagged definition's name row, a read-off's as its reader gives it) and `end_line` the
/// 1-based line of `range`'s last byte, `range` the definition's whole byte range, never below
/// `line`; a zero-length `range` gives `line`. Its `path` is its `name` here and it has no
/// `parent` and no doc span, which [`extract`] gives it from its tag's `@doc` capture, else, in
/// Rust, its outer doc lines ([`outer_doc`]). It is built ahead of the passes over the whole file
/// that resolve the rest: `path`
/// and `parent` need every definition's range ([`def_paths`] decides containment over the whole
/// set), as `is_test` does (`test_regions`),
/// and the out-of-line module facts are read from the tree it was parsed in once every definition
/// is known
/// (only a `Module`-kind definition ever carries them; see `Def::is_out_of_line_module`).
fn def_of(
    source: &Source,
    range: std::ops::Range<usize>,
    kind: Kind,
    name: String,
    line: u32,
) -> Def {
    let end_line = if range.is_empty() {
        line
    } else {
        source.last_line(&range).max(line)
    };
    Def {
        kind,
        path: name.clone(),
        parent: None,
        name,
        line,
        end_line,
        is_test: false,
        is_out_of_line_module: false,
        path_override: None,
        enclosing_inline_module_path: None,
        doc: None,
    }
}

/// The definitions [`extract`] records over a file's reads, index-parallel: each [`Def`]; its
/// byte range (the whole construct, body included - the tag's node range, see
/// [`enclosing_defs`]) with its name and kind; and the read it came from.
#[derive(Default)]
struct RecordedDefs {
    defs: Vec<Def>,
    ranges: Vec<(std::ops::Range<usize>, String, Kind)>,
    reads: Vec<usize>,
}

impl RecordedDefs {
    /// Record `def` with its `range`, name and kind, read off the read `at_read`: the one writer
    /// of the three lists, so each holds the definition at the same index.
    fn push(&mut self, def: Def, range: (std::ops::Range<usize>, String, Kind), at_read: usize) {
        self.defs.push(def);
        self.ranges.push(range);
        self.reads.push(at_read);
    }
}

/// Record one definition the tag pass or a read-off found in the read `at_read`, `tagged` the
/// kind it names and `node` its own node, into `recorded`. THE NAME FILTER runs first: a
/// definition whose leaf names nothing in `lang` ([`is_nameless`]) is not recorded, so its range
/// is no caller range, and is returned instead with `at_read`, for [`test_regions`] to read when
/// it is test attributed; every other takes its kind lowered over its node ([`lowered_kind`])
/// and returns `None`.
fn record_def(
    lang: Lang,
    source: &Source,
    node: Option<tree_sitter::Node>,
    tagged: Kind,
    (range, name, line): ReadOff,
    at_read: usize,
    recorded: &mut RecordedDefs,
) -> Option<(std::ops::Range<usize>, usize)> {
    if is_nameless(lang, &name) {
        return Some((range, at_read));
    }
    let kind = lowered_kind(lang, tagged, node, source.text.as_bytes());
    let def = def_of(source, range.clone(), kind, name.clone(), line);
    recorded.push(def, (range, name, kind), at_read);
    None
}

/// Stage the reference `staged` at byte `pos`, into `ref_positions` and `refs` at one index: the
/// one writer of the pair, so the caller attribution and test regions that key each reference
/// on its position read the reference at the same index.
fn stage_ref(ref_positions: &mut Vec<usize>, refs: &mut Vec<SymRef>, pos: usize, staged: SymRef) {
    ref_positions.push(pos);
    refs.push(staged);
}

/// A grammar's `tags` query compiled against the grammar: what [`extract`] runs over a source.
/// Compiling is the costly step and matching the per-file one, so the registry compiles each of
/// its grammar and query pairs once per process ([`LanguageEntry::tags`]).
///
/// [`LanguageEntry::tags`]: crate::grounder::symbols::registry::LanguageEntry::tags
pub struct CompiledTags {
    language: tree_sitter::Language,
    query: tree_sitter::Query,
    /// What each of the query's captures is to the tags reading, by capture index.
    captures: Vec<Capture>,
    /// The node kinds that construct an object in the grammar, on which a `@reference.class`
    /// capture stays a call ([`Capture::Class`]).
    constructors: &'static [&'static str],
    /// The node kinds that hold a generic's type arguments in the grammar, which the leaf split
    /// leaves out with all they hold ([`CompiledTags::split_leaf`]).
    type_arguments: &'static [&'static str],
    /// Each pattern's `#within?` walks, by pattern index, in the order the pattern writes them;
    /// a pattern with none never walks (spec 137, THE PREDICATE).
    within_walks: Vec<Vec<WithinWalk>>,
}

/// The general predicate that walks: `(#within? @cap "K")`.
const WITHIN: &str = "within?";

/// The operators a tags query writes beyond the text predicates the query cursor applies itself:
/// `#within?`, compiled into [`CompiledTags::within_walks`], and `#strip!`, `#select-adjacent!`
/// and `#set-adjacent!`, which the upstream tags queries write and which are accepted and not
/// evaluated.
const KNOWN_PREDICATES: [&str; 4] = [WITHIN, "strip!", "select-adjacent!", "set-adjacent!"];

/// One `(#within? @cap "K")` of a tags query pattern: a match of the pattern stands only when
/// some ancestor of the node its `capture` names, that node excluded, is of kind `kind`
/// (spec 137, THE PREDICATE).
#[derive(Debug, PartialEq)]
struct WithinWalk {
    /// The index of the capture the walk starts from, as a match's captures carry it.
    capture: u32,
    /// The node kind an ancestor must be of, as the grammar names it.
    kind: &'static str,
}

/// The walk one `#within?` of `pattern` writes with `args`, or why no walk can mean it: its
/// arguments, read in order, are not a capture its pattern makes exactly once
/// ([`tree_sitter::Query::capture_quantifiers`]) and then a named kind of `language` that is no
/// supertype, with nothing after them.
fn within_of(
    query: &tree_sitter::Query,
    language: &tree_sitter::Language,
    pattern: usize,
    args: &[tree_sitter::QueryPredicateArg],
) -> Result<WithinWalk, String> {
    use tree_sitter::QueryPredicateArg as Arg;
    let malformed = |defect: &str| format!("#{WITHIN} takes a capture and a kind: {defect}");
    let Some(Arg::Capture(capture)) = args.first() else {
        return Err(malformed("its first argument is not a capture"));
    };
    let at = *capture as usize;
    if query.capture_quantifiers(pattern)[at] != tree_sitter::CaptureQuantifier::One {
        return Err(format!(
            "#{WITHIN} walks from @{}, which its pattern does not capture once",
            query.capture_names()[at]
        ));
    }
    let kind = match args.get(1) {
        None => return Err(malformed("it names no kind")),
        Some(Arg::Capture(_)) => return Err(malformed("its kind is a capture")),
        Some(Arg::String(kind)) => kind,
    };
    // `id_for_node_kind` gives ERROR's id for any prefix of "ERROR" and 0 for no kind, and
    // `node_kind_for_id` names 0 the end symbol `end`, so only a non-zero id whose name round-trips
    // to the kind proves the kind named.
    let id = language.id_for_node_kind(kind, true);
    let Some(named) = language
        .node_kind_for_id(id)
        .filter(|named| id != 0 && named == &&**kind)
    else {
        return Err(format!(
            "#{WITHIN} names `{kind}`, which is no named kind of the grammar"
        ));
    };
    if language.node_kind_is_supertype(id) {
        return Err(format!(
            "#{WITHIN} names the supertype `{kind}`, which no node is"
        ));
    }
    if args.len() > 2 {
        return Err(malformed("it takes no third argument"));
    }
    Ok(WithinWalk {
        capture: *capture,
        kind: named,
    })
}

/// What one capture of a tags query is to the tags reading ([`CompiledTags::tags_in`]).
enum Capture {
    /// `@name`: the node naming the tag.
    Name,
    /// `@definition.<kind>` or `@reference.<kind>`, `@reference.class` aside: the tagged node,
    /// and what its suffix makes it.
    Tagged(TagRole),
    /// `@reference.class`: the tagged node, a reference of the kind its suffix names
    /// ([`ref_kind_of`]) unless its node kind is one of the grammar's constructors
    /// ([`CompiledTags::constructors`]), where it stays a call, so `new T()` is a call of `T`
    /// (spec 117, CAPTURES).
    Class(Option<&'static str>),
    /// `@doc`: a doc comment or docstring of the match's definition, which gives it its doc span,
    /// or of the file when the match tags nothing and its walks stand ([`CompiledTags::tags_in`]).
    Doc,
    /// `@qualifier.path` (true) or `@qualifier.member` (false): the node the match's reference is
    /// qualified by, a path or a member access, in place of the qualifier its name's text writes
    /// (spec 117, CAPTURES).
    Qualifier(bool),
}

/// What a tagged node is, by the suffix of the capture tagging it: a definition of the kind a
/// `@definition.<kind>` suffix names ([`kind_of`]), or a reference of the kind a
/// `@reference.<kind>` suffix names ([`ref_kind_of`]), `None` for a call, a `@reference.class`
/// capture on a constructor node kind included ([`Capture::Class`]).
#[derive(Clone, Copy)]
enum TagRole {
    Definition(Kind),
    Reference(Option<&'static str>),
}

/// One tag a tags query yields: the tagged node's byte range widened to cover its name, the
/// name's byte range and start row, the byte range of the leaf it is named by (a reference's
/// split off its name, [`CompiledTags::split_leaf`]; a definition's its whole name), what its
/// capture makes it ([`TagRole`]), the byte range covering every `@doc` capture of its match
/// ([`covering`]), when it holds any, and a reference's qualifier, when it is written with one.
struct Tag {
    range: std::ops::Range<usize>,
    name_range: std::ops::Range<usize>,
    row: usize,
    leaf: std::ops::Range<usize>,
    role: TagRole,
    doc: Option<std::ops::Range<usize>>,
    qualifier: Option<Qualifier>,
}

/// The byte range from the earlier start of `a` and `b` to the later end: the one widening of a
/// tagged node over its name ([`Tag::range`]) and of a doc span over each doc line it holds.
fn covering(a: std::ops::Range<usize>, b: std::ops::Range<usize>) -> std::ops::Range<usize> {
    a.start.min(b.start)..a.end.max(b.end)
}

/// The text `source` holds over `gap` outside each `left_out` range inside it (in source order),
/// trimmed, and the byte that trimmed text starts at: what separates two leaves of a name's chain,
/// and the qualifier before its leaf ([`CompiledTags::split_leaf`]). `None` when nothing but
/// whitespace is left, or a piece cannot be sliced out of `source`.
fn kept_text(
    source: &str,
    gap: std::ops::Range<usize>,
    left_out: &[std::ops::Range<usize>],
) -> Option<(String, usize)> {
    let mut kept = String::new();
    let mut start = None;
    let mut at = gap.start;
    let inside = left_out
        .iter()
        .filter(|out| within(out, &gap))
        .map(|out| (out.start, out.end));
    for (until, resume) in inside.chain([(gap.end, gap.end)]) {
        let piece = source.get(at..until)?;
        if start.is_none() {
            start = piece
                .find(|c: char| !c.is_whitespace())
                .map(|at_char| at + at_char);
        }
        kept.push_str(piece);
        at = resume;
    }
    Some((kept.trim().to_string(), start?))
}

impl CompiledTags {
    /// `tags_query` compiled against `language`, each `@definition.<kind>` and
    /// `@reference.<kind>` capture keeping what its suffix names ([`TagRole`]), a
    /// `@reference.class` one on a node of a `constructors` kind a call ([`Capture::Class`]), a
    /// `@qualifier.path` or `@qualifier.member` one its reference's qualifier
    /// ([`Capture::Qualifier`]), and a reference's name split around the nodes of the
    /// `type_arguments` kinds ([`CompiledTags::split_leaf`]), and each pattern's `#within?` a
    /// [`WithinWalk`] ([`within_of`]); or an `Err` naming the tags-config step when the query is
    /// malformed, does not fit the grammar, captures what the tags reading does not read
    /// (anything but `@name`, `@doc`, `@definition.*`, `@reference.*`, `@qualifier.path` and
    /// `@qualifier.member`), writes an operator outside [`KNOWN_PREDICATES`] and the text
    /// predicates (`#set!`, `#is?` and `#is-not?` included), or writes a `#within?` no walk can
    /// mean. Each pattern's `#set!` operators are checked before its `#is?` and `#is-not?`, then
    /// its general predicates in the order the pattern writes them, and the first refusal is the
    /// one returned.
    pub fn compile(
        language: &tree_sitter::Language,
        tags_query: &str,
        constructors: &'static [&'static str],
        type_arguments: &'static [&'static str],
    ) -> Result<Self, String> {
        let refused = |why: String| format!("symbols: tags config: {why}");
        let not_taken = |operator: &str| {
            refused(format!(
                "the predicate #{operator} is not one a tags query takes: {} or a text predicate",
                KNOWN_PREDICATES.map(|known| format!("#{known}")).join(", ")
            ))
        };
        let query =
            tree_sitter::Query::new(language, tags_query).map_err(|e| refused(e.to_string()))?;
        let captures = query
            .capture_names()
            .iter()
            .map(|name| match *name {
                "name" => Ok(Capture::Name),
                "doc" => Ok(Capture::Doc),
                "qualifier.path" => Ok(Capture::Qualifier(true)),
                "qualifier.member" => Ok(Capture::Qualifier(false)),
                _ => match (
                    name.strip_prefix("definition."),
                    name.strip_prefix("reference."),
                ) {
                    (Some(kind), _) => Ok(Capture::Tagged(TagRole::Definition(kind_of(kind)))),
                    (_, Some(kind @ "class")) => Ok(Capture::Class(ref_kind_of(kind))),
                    (_, Some(kind)) => Ok(Capture::Tagged(TagRole::Reference(ref_kind_of(kind)))),
                    _ => Err(refused(format!(
                        "the capture @{name} is not one a tags query makes: @name, @doc, \
                         @definition.*, @reference.*, @qualifier.path or @qualifier.member"
                    ))),
                },
            })
            .collect::<Result<_, _>>()?;
        let within_walks = (0..query.pattern_count())
            .map(|pattern| {
                let mut properties = query
                    .property_settings(pattern)
                    .iter()
                    .map(|_| "set!")
                    .chain(query.property_predicates(pattern).iter().map(|(_, is)| {
                        if *is {
                            "is?"
                        } else {
                            "is-not?"
                        }
                    }));
                if let Some(operator) = properties.next() {
                    return Err(not_taken(operator));
                }
                query
                    .general_predicates(pattern)
                    .iter()
                    .filter_map(|predicate| match &*predicate.operator {
                        WITHIN => Some(
                            within_of(&query, language, pattern, &predicate.args).map_err(refused),
                        ),
                        operator if KNOWN_PREDICATES.contains(&operator) => None,
                        operator => Some(Err(not_taken(operator))),
                    })
                    .collect()
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            language: language.clone(),
            query,
            captures,
            constructors,
            type_arguments,
            within_walks,
        })
    }

    /// Whether `found` stands: for each [`WithinWalk`] of its pattern, some ancestor of the node
    /// its capture names, that node excluded, is of the walk's kind (spec 137, THE PREDICATE).
    /// Each walk is one descent from `root`, the root of the tree `found` matched in: a node of
    /// the kind stands it, the captured node drops it, and any other gives way to its child
    /// holding the captured node, so the root is tested and a captured root drops.
    fn walk_stands(&self, found: &tree_sitter::QueryMatch, root: tree_sitter::Node) -> bool {
        self.within_walks[found.pattern_index].iter().all(|walk| {
            found
                .nodes_for_capture_index(walk.capture)
                .next()
                .is_some_and(|captured| {
                    let mut at = Some(root);
                    while let Some(node) = at.filter(|node| *node != captured) {
                        if node.kind() == walk.kind {
                            return true;
                        }
                        at = node.child_with_descendant(captured);
                    }
                    false
                })
        })
    }

    /// THE LEAF SPLIT (spec 117, CAPTURES): the byte range of the leaf a reference's `@name` node
    /// names, and the qualifier its text writes before that leaf. A name with no named children is
    /// its own leaf, unqualified. One with named children is split only when it is an identifier
    /// chain: its named leaves, each node of a [`CompiledTags::type_arguments`] kind and each
    /// comment left out with all it holds, run from the name's start, and the text between each
    /// pair, type-argument and comment text left out, is `::` or `.` once trimmed. The last is the
    /// leaf, and the name's text before that leaf's separator, comment text left out and trimmed,
    /// its qualifier: a path for `::`, a member access for
    /// `.` (`Ns.IShape` gives `IShape` qualified by the member `Ns`, `List<IShape>` gives `List`
    /// unqualified). Any other shape is `None`, so it names no reference (`new arr[0]()`,
    /// `new a[0].b()`, `new (Box)()`).
    fn split_leaf(
        &self,
        name: tree_sitter::Node,
        source: &str,
    ) -> Option<(std::ops::Range<usize>, Option<Qualifier>)> {
        if name.named_child_count() == 0 {
            return Some((name.byte_range(), None));
        }
        let mut leaves = Vec::new();
        let mut left_out = Vec::new();
        let mut comments = Vec::new();
        self.chain_leaves(name, &mut leaves, &mut left_out, &mut comments);
        if leaves.first()?.start != name.start_byte() {
            return None;
        }
        let mut written = None;
        for pair in leaves.windows(2) {
            let (separator, at) = kept_text(source, pair[0].end..pair[1].start, &left_out)?;
            let path = separator_is_path(&separator)?;
            written = Some((at, path));
        }
        let qualifier = match written {
            Some((at, path)) => Some(Qualifier {
                name: kept_text(source, name.start_byte()..at, &comments)?.0,
                path,
            }),
            None => None,
        };
        Some((leaves.pop()?, qualifier))
    }

    /// The byte ranges of `node`'s named leaf descendants, in source order, into `leaves`, and of
    /// each descendant of a [`CompiledTags::type_arguments`] kind and each extra (a comment),
    /// whose own descendants are left out, into `left_out`, each extra into `comments` as well:
    /// the pieces [`CompiledTags::split_leaf`] reads a name's chain from.
    fn chain_leaves(
        &self,
        node: tree_sitter::Node,
        leaves: &mut Vec<std::ops::Range<usize>>,
        left_out: &mut Vec<std::ops::Range<usize>>,
        comments: &mut Vec<std::ops::Range<usize>>,
    ) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.is_extra() {
                comments.push(child.byte_range());
                left_out.push(child.byte_range());
            } else if self.type_arguments.contains(&child.kind()) {
                left_out.push(child.byte_range());
            } else if child.named_child_count() == 0 {
                leaves.push(child.byte_range());
            } else {
                self.chain_leaves(child, leaves, left_out, comments);
            }
        }
    }

    /// The tags the query yields over the tree rooted at `root`, parsed from `source`, in the
    /// order the tree-sitter tags convention yields them: a match whose captures hold a name and a
    /// definition or reference makes a tag, unless its name node holds a parse error; a tag is
    /// yielded once a later-matched name starts past its name's end, the rest in name order when
    /// the matches run out; and of the matches naming the same node, the one of the earliest
    /// pattern makes its tag, which stands in the first tag's place, so a match that comes after
    /// that node's tag was yielded still replaces it when its pattern is earlier. Within a match
    /// the last name capture names it, the last definition or reference capture is the tagged
    /// node, a `@reference.class` one a call when
    /// that node's kind is one of the [`CompiledTags::constructors`], and its `@doc` captures,
    /// read as the matcher yields them, cover its doc ([`Tag::doc`]), for every language. A
    /// reference is named by the leaf its name splits to ([`CompiledTags::split_leaf`]), a name
    /// that is no chain making no tag, and qualified by the match's last `@qualifier.path` or
    /// `@qualifier.member` capture, else by the qualifier the split reads off its name's text.
    /// A match that tags nothing, no definition and no reference captured, makes no tag: its
    /// `@doc` captures cover the file's doc, the first such match holding one giving it, which
    /// the reading returns beside the tags (spec 117, DOC FACTS). A match whose pattern's walks
    /// do not stand ([`CompiledTags::walk_stands`], over `root`) is skipped before its captures
    /// are read, so it makes no tag, gives no file doc and replaces no tag (spec 137, THE DROP).
    fn tags_in(
        &self,
        root: tree_sitter::Node,
        source: &str,
    ) -> (Vec<Tag>, Option<std::ops::Range<usize>>) {
        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(&self.query, root, source.as_bytes());
        let key = |tag: &Tag| (tag.name_range.end, tag.name_range.start);
        // The tags not yet yielded, in (name end, name start) order, and the tags yielded, in
        // yield order, each with the pattern that made it, and where each yielded tag's key sits.
        let mut queue: std::collections::VecDeque<(Tag, usize)> = Default::default();
        let mut tags: Vec<(Tag, usize)> = Vec::new();
        let mut yielded = std::collections::HashMap::new();
        let mut file_doc = None;
        loop {
            while queue.len() > 1
                && queue
                    .back()
                    .is_some_and(|(last, _)| queue[0].0.name_range.end < last.name_range.start)
            {
                if let Some(next) = queue.pop_front() {
                    yielded.insert(key(&next.0), tags.len());
                    tags.push(next);
                }
            }
            let Some(found) = matches.next() else {
                break;
            };
            if !self.walk_stands(found, root) {
                continue;
            }
            let mut name = None;
            let mut tagged = None;
            let mut doc = None;
            let mut captured = None;
            for capture in found.captures {
                match self.captures[capture.index as usize] {
                    Capture::Name => name = Some(capture.node),
                    Capture::Qualifier(path) => captured = Some((capture.node, path)),
                    Capture::Tagged(role) => tagged = Some((capture.node, role)),
                    Capture::Class(ref_kind) => {
                        let constructs = self.constructors.contains(&capture.node.kind());
                        let role = TagRole::Reference(ref_kind.filter(|_| !constructs));
                        tagged = Some((capture.node, role));
                    }
                    Capture::Doc => {
                        let line = capture.node.byte_range();
                        doc = Some(match doc.take() {
                            Some(span) => covering(span, line),
                            None => line,
                        });
                    }
                }
            }
            let Some((node, role)) = tagged else {
                file_doc = file_doc.or(doc);
                continue;
            };
            let Some(name) = name else {
                continue;
            };
            if name.has_error() {
                continue;
            }
            // A definition is named by its whole name; a reference by the leaf its name splits
            // to, qualified by a qualifier capture else by the text before that leaf, and a name
            // that is no chain names none.
            let (leaf, qualifier) = match role {
                TagRole::Definition(_) => (name.byte_range(), None),
                TagRole::Reference(_) => {
                    let Some((leaf, written)) = self.split_leaf(name, source) else {
                        continue;
                    };
                    let captured = captured.and_then(|(node, path)| {
                        Some(Qualifier {
                            name: source.get(node.byte_range())?.to_string(),
                            path,
                        })
                    });
                    (leaf, captured.or(written))
                }
            };
            let name_range = name.byte_range();
            let node_range = node.byte_range();
            let tag = Tag {
                range: covering(node_range, name_range.clone()),
                row: name.start_position().row,
                name_range,
                leaf,
                role,
                doc,
                qualifier,
            };
            // The tag already made for this name node, yielded or queued, else a new one queued.
            let made = if let Some(&at) = yielded.get(&key(&tag)) {
                &mut tags[at]
            } else {
                match queue.binary_search_by_key(&key(&tag), |(queued, _)| key(queued)) {
                    Ok(at) => &mut queue[at],
                    Err(at) => {
                        queue.insert(at, (tag, found.pattern_index));
                        continue;
                    }
                }
            };
            if made.1 > found.pattern_index {
                *made = (tag, found.pattern_index);
            }
        }
        let tags = tags.into_iter().chain(queue).map(|(tag, _)| tag).collect();
        (tags, file_doc)
    }
}

/// Extract one file's definitions and references by running the INJECTED grammar's compiled tag
/// query over `source` (5.5.3). This is the ONLY entry to tree-sitter: it parses `source` once
/// and, in Rust, re-parses each macro invocation's token tree ([`reparse_invocations`]); the
/// caller supplies the compiled grammar and query (unit 2's registry decides WHICH), and
/// everything it returns is the parser-free `FileSymbols`.
///
/// Every pass below reads each tree in turn, the file's first and then each re-parse's in the
/// order [`reparse_invocations`] gives them (spec 117, MACRO TOKEN TREES), keeping of a re-parse
/// only what lies within the byte ranges it reads ([`kept`]); every byte position is the file's,
/// so a re-parsed definition or reference takes its caller, container and test region by the
/// same position rules as the file's own, and a re-parsed definition's own node, attributes and
/// doc lines are read off the tree it came from.
///
/// A tagged definition is named by its leaf ([`def_leaf`]), in `defs` and in its caller range
/// alike, and as a caller by its path (`Def.path`, spec 119 criterion 8). A definition tag
/// whose leaf names nothing ([`is_nameless`]) makes no `Def`, and the references in its body
/// take the next enclosing definition by the caller rule, else the file. A
/// definition read off the tree by `lang` is put to that filter too, so a Go `type _ = B` makes
/// none. An impl block is not: its name is its header, `impl ..`, never empty and never `_`.
///
/// A tagged definition takes the kind its tag names, lowered once over its own node
/// ([`lowered_kind`]). What the query cannot tag is read off the parsed tree: every impl block
/// ([`impl_blocks`]) and, selected by `lang`, Rust's tuple fields ([`tuple_fields`]), Go's
/// embedded fields and type aliases ([`embedded_fields`], [`named_by_field`]) and C#'s operators,
/// conversion operators and indexers ([`named_by_field`], [`conversion_operators`],
/// [`indexers`]), JS's and TS's class fields, valueless enum members and the identifiers a
/// pattern declarator or a declaring `for .. in`/`for .. of` binds ([`class_fields`],
/// [`enum_members`], [`js_bindings`]), and Python's module-level names a pattern or a chain
/// binds, class-body names and type aliases ([`assigned_names`], [`class_body_names`],
/// [`type_aliases`]), each recorded as a tagged definition is ([`record_def`]). Every definition,
/// an impl block's included, is built by [`def_of`] from its byte range, which gives its
/// `end_line`, and takes its id path and parent from [`def_paths`].
///
/// A reference tag is a reference of the kind its capture's suffix names ([`ref_kind_of`], spec
/// 117), its `ref_kind` none for a call, a `@reference.class` tag on a constructor node kind
/// staying a call ([`Capture::Class`]), named by the bare leaf its name splits to and carrying
/// the qualifier it is written with ([`CompiledTags::split_leaf`]). A Rust tag's name is that leaf
/// already, so a Rust reference carries the qualifier the Rust rule reads off the tree around its
/// name ([`rust_qualifier`], spec 117, RUST REFERENCES) instead, and one whose path's qualifier
/// names the standard library or a primitive type stages nothing ([`excluded_qualifier`]), a
/// field a struct literal or pattern names written under the struct's name as under a path (spec
/// 117, RUST STAGES FIELD USES). A function a Rust tree passes by name ([`function_values`], spec
/// 117, RUST STAGES FUNCTION VALUES) is a call reference at its name, staged by that same rule
/// ([`rust_staged`]) after its tree's reference tags.
///
/// Rust's const reads, type references, variant uses, impl headers and the leaves a `use` imports
/// are read off the tree too ([`rust_references`], spec 117): each is a reference tagged with its
/// `ref_kind`, a variant carrying the qualifier the same rule gives it (spec 117, RUST STAGES
/// VARIANT USES), pushed after every call reference of every tree so it takes its caller and test
/// region by the same position rules, save an impl header's mention, which the impl block itself
/// encloses even inside a function (spec 117, RUST TAGS IMPL HEADERS).
///
/// Doc spans (spec 117, DOC FACTS): a definition's `@doc` capture gives it its span, and the
/// first match whose walks stand that tags nothing and holds a capture gives the file its span
/// ([`CompiledTags::tags_in`]), in every language;
/// in Rust, a definition with no capture takes its outer doc lines' ([`outer_doc`]) and a file
/// with no such match its opening inner doc lines' ([`inner_doc`]). Every other definition and
/// file has none.
///
/// A tag whose byte range cannot be sliced out of `source` (a defensive guard; the ranges the
/// tags reading yields are valid UTF-8 boundaries in practice) is skipped rather than
/// panicking, so a pathological file degrades to partial symbols, never a crash.
pub fn extract(source: &str, lang: Lang, tags: &CompiledTags) -> Result<FileSymbols, String> {
    // The parse of `source`: the tags query runs over this tree and each token tree's re-parse,
    // and the reads of what the tags cannot express (a tagged definition's own node, impl blocks,
    // tuple fields, test attributes, out-of-line module declarations) read the same trees. This
    // is the one entry to tree-sitter, so the single-parsing-authority invariant (5.5.3) holds. A
    // `Parser::set_language` or `parse` failure is defensive only: the query compiled against the
    // same language, so this path degrades to an `Err` rather than a panic without ever being
    // expected to fire in practice.
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tags.language)
        .map_err(|e| format!("symbols: parser language: {e}"))?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| "symbols: parse: tree-sitter produced no syntax tree".to_string())?;
    let root = tree.root_node();
    let text = Source::new(source);
    let bytes = source.as_bytes();
    let file_range = 0..source.len();
    let whole = std::slice::from_ref(&file_range);
    let structure = StructuralNodes::of(root, lang, whole);
    let file_uses: Vec<UseLeaf> = structure
        .uses
        .iter()
        .flat_map(|&decl| use_leaves(decl, bytes))
        .collect();
    let file_scope = Scope {
        std_imports: std_imports(&file_uses),
        aliases: use_aliases(&file_uses, bytes),
        ..Scope::default()
    };
    // Spec 117 (MACRO TOKEN TREES): every macro invocation's token tree, re-parsed, of a Rust
    // file alone, the one language whose `structure.references` are gathered; the file's tree is
    // the first read and each re-parse a read after it.
    let mut reparses = Vec::new();
    reparse_invocations(
        &mut parser,
        &structure.references,
        &file_scope,
        &text,
        &mut reparses,
    );
    let file_read = Read {
        root,
        keep: whole,
        scope: &file_scope,
        structure,
    };
    let reads: Vec<Read> = std::iter::once(file_read)
        .chain(reparses.iter().map(|reparse| {
            let root = reparse.tree.root_node();
            Read {
                root,
                keep: &reparse.keep,
                scope: &reparse.scope,
                structure: StructuralNodes::of(root, lang, &reparse.keep),
            }
        }))
        .collect();
    let mut recorded = RecordedDefs::default();
    let mut refs = Vec::new();
    // The range of each definition THE NAME FILTER drops (`record_def`), not `recorded`, with the
    // read it came from, kept for `test_regions` alone.
    let mut dropped: Vec<(std::ops::Range<usize>, usize)> = Vec::new();
    // Each reference's byte position, collected in the tag pass over every read with the
    // definitions; the enclosing definition is resolved below so the reference order the emit
    // pass depends on stays untouched.
    let mut ref_positions: Vec<usize> = Vec::new();
    let mut file_doc = None;
    for (at_read, read) in reads.iter().enumerate() {
        let (found, read_doc) = tags.tags_in(read.root, source);
        // The file's doc is the file tree's: a token tree's re-parse is never the file's head.
        if at_read == 0 {
            file_doc = read_doc;
        }
        for tag in found.into_iter().filter(|tag| kept(read.keep, &tag.range)) {
            let Some(name) = source.get(tag.leaf.start..tag.leaf.end) else {
                continue;
            };
            // 1-based line from the tag name's start row.
            let line = tag.row as u32 + 1;
            match tag.role {
                TagRole::Definition(kind) => {
                    // THE LEAF, ahead of the filter and both pushes `record_def` makes, so the
                    // name a definition is filtered by, recorded under and ranked by as a caller
                    // is one.
                    let node = read
                        .root
                        .descendant_for_byte_range(tag.range.start, tag.range.end);
                    let at = recorded.defs.len();
                    dropped.extend(record_def(
                        lang,
                        &text,
                        node,
                        kind,
                        (tag.range.clone(), def_leaf(node, name), line),
                        at_read,
                        &mut recorded,
                    ));
                    // Spec 117 (DOC FACTS): the `@doc` capture gives the definition just recorded
                    // its span; a definition the name filter drops was not recorded, so its
                    // capture gives none.
                    if let Some(def) = recorded.defs.get_mut(at) {
                        def.doc = tag.doc.map(|doc| text.span(&doc));
                    }
                }
                TagRole::Reference(ref_kind) => {
                    // A Rust reference is qualified by the Rust rule, off its name node: the Rust
                    // query's names are leaves, so its tags carry no qualifier. One whose path's
                    // qualifier names the standard library or a primitive type stages nothing.
                    let qualifier = match lang {
                        Lang::Rust => {
                            let leaf = read
                                .root
                                .descendant_for_byte_range(tag.leaf.start, tag.leaf.end);
                            let Some(qualifier) = leaf
                                .map_or(Some(None), |leaf| rust_staged(leaf, bytes, read.scope))
                            else {
                                continue;
                            };
                            qualifier
                        }
                        _ => tag.qualifier,
                    };
                    stage_ref(
                        &mut ref_positions,
                        &mut refs,
                        tag.range.start,
                        SymRef {
                            name: name.to_string(),
                            line,
                            enclosing: None,
                            is_test: false,
                            ref_kind: ref_kind.map(str::to_string),
                            qualifier,
                        },
                    );
                }
            }
        }
        // Spec 117 (RUST STAGES FUNCTION VALUES): a function passed by name is a call at its
        // site, staged as a tagged call is and after the read's; the nodes it is read from are
        // gathered for Rust alone.
        for leaf in function_values(&read.structure, bytes, read.scope) {
            let (Ok(name), Some(qualifier)) =
                (leaf.utf8_text(bytes), rust_staged(leaf, bytes, read.scope))
            else {
                continue;
            };
            stage_ref(
                &mut ref_positions,
                &mut refs,
                leaf.start_byte(),
                SymRef {
                    name: name.to_string(),
                    line: leaf.start_position().row as u32 + 1,
                    qualifier,
                    ..SymRef::default()
                },
            );
        }
    }
    // Every impl block is a definition of its own (gap 104), named by its header; the mentions its
    // header makes are Rust's tagged references below, and a reference inside one of its methods
    // still attributes to the method, the innermost function.
    for (at_read, read) in reads.iter().enumerate() {
        for block in impl_blocks(&read.structure.impls, bytes) {
            let def = def_of(
                &text,
                block.range.clone(),
                Kind::Impl,
                block.name.clone(),
                block.line,
            );
            recorded.push(def, (block.range, block.name, Kind::Impl), at_read);
        }
    }
    // Spec 117 (RUST REFERENCES): Rust's tagged references, read off the parsed trees after every
    // call reference, so each follows the untagged one of its name and site and the attribution
    // and test-region passes below cover it; an impl header's mention is noted with its impl's
    // range, to be enclosed by that impl once every definition's path is known.
    let mut impl_rows: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
    if lang == Lang::Rust {
        for read in &reads {
            for tagged in rust_references(&read.structure, bytes, read.scope) {
                if let Some(impl_range) = tagged.impl_from {
                    impl_rows.push((refs.len(), impl_range));
                }
                stage_ref(
                    &mut ref_positions,
                    &mut refs,
                    tagged.pos,
                    SymRef {
                        name: tagged.name,
                        line: text.line(tagged.pos),
                        ref_kind: Some(tagged.kind.to_string()),
                        qualifier: tagged.qualifier,
                        ..SymRef::default()
                    },
                );
            }
        }
    }
    // The definitions the language's query cannot tag are read off the trees too (spec 116), each
    // read-off giving the kind of what it finds, lowered over its own node as a tagged
    // definition's is; one whose leaf names nothing makes no definition, as a tagged one makes
    // none.
    for (at_read, read) in reads.iter().enumerate() {
        let root = read.root;
        let read_offs = match lang {
            Lang::Rust => vec![(Kind::Field, tuple_fields(root))],
            Lang::Go => vec![
                (Kind::Field, embedded_fields(root, bytes)),
                (
                    Kind::Type,
                    named_by_field(root, bytes, "type_alias", "name"),
                ),
            ],
            Lang::CSharp => vec![
                (
                    Kind::Method,
                    named_by_field(root, bytes, "operator_declaration", "operator"),
                ),
                (Kind::Method, conversion_operators(root, bytes)),
                (Kind::Method, indexers(root, bytes)),
            ],
            Lang::Js | Lang::Ts => vec![
                (Kind::Field, class_fields(root, bytes)),
                (Kind::Variant, enum_members(root, bytes)),
                (Kind::Constant, js_bindings(root, bytes)),
            ],
            Lang::Python => vec![
                (Kind::Constant, assigned_names(root, bytes, true)),
                (Kind::Field, class_body_names(root, bytes)),
                (Kind::Type, type_aliases(root, bytes)),
            ],
        };
        for (kind, found) in read_offs {
            for found in found.into_iter().filter(|found| kept(read.keep, &found.0)) {
                let node = root.descendant_for_byte_range(found.0.start, found.0.end);
                dropped.extend(record_def(
                    lang,
                    &text,
                    node,
                    kind,
                    found,
                    at_read,
                    &mut recorded,
                ));
            }
        }
    }
    let RecordedDefs {
        mut defs,
        ranges: def_ranges,
        reads: def_reads,
    } = recorded;
    // The root of the tree each definition came from, at its index.
    let def_roots: Vec<tree_sitter::Node> = def_reads.iter().map(|&at| reads[at].root).collect();
    // Spec 117 (DOC FACTS): the file takes the span of the first match whose walks stand that tags
    // nothing and holds a `@doc` capture ([`CompiledTags::tags_in`]). In Rust, a definition no
    // `@doc` capture gave a span, an impl block's and a read-off's included, takes the one its
    // outer doc lines give it ([`outer_doc`]), and a file no such match gave one takes the one its
    // opening inner doc lines give it ([`inner_doc`]).
    let file_doc = file_doc.map(|doc| text.span(&doc));
    let doc = if lang == Lang::Rust {
        for ((d, (range, _, _)), &def_root) in defs.iter_mut().zip(&def_ranges).zip(&def_roots) {
            d.doc = d
                .doc
                .or_else(|| outer_doc(def_root, range, bytes).map(|doc| text.span(&doc)));
        }
        file_doc.or_else(|| inner_doc(root, bytes).map(|doc| text.span(&doc)))
    } else {
        file_doc
    };
    // Spec 119 (IDS FOLLOW THE LANGUAGE'S PATH; CONTAINS IS STRUCTURE): each definition's id path
    // and parent, decided over every definition's range at once, so a container recorded after
    // what it holds still prefixes and parents it.
    for (d, (path, parent)) in defs
        .iter_mut()
        .zip(def_paths(&def_roots, bytes, &def_ranges))
    {
        d.path = path;
        d.parent = parent;
    }
    // Attribute each reference to its caller (`enclosing_defs`: the innermost enclosing function,
    // else the innermost enclosing definition; spec 116), named by that definition's path (spec
    // 119 criterion 8: `T::new`, never the leaf `new`). The
    // reference order is unchanged - `enclosing` is a derived per-reference attribute, never a new
    // sort key, so identical source still yields byte-identical downstream events.
    for (r, caller) in refs
        .iter_mut()
        .zip(enclosing_defs(&def_ranges, &ref_positions))
    {
        r.enclosing = caller.map(|i| defs[i].path.clone());
    }
    // Spec 86 criterion 1: mark every definition and reference that falls inside a TEST REGION -
    // every test-attributed range (`test_regions`: a definition directly annotated
    // `#[test]`/`#[cfg(test)]`, an impl block or one the name filter drops included, an extern
    // block, a test-attributed `use` or statement (spec 117), or the whole file opening
    // `#![cfg(test)]`), a definition nested inside one included.
    // Byte-range based, so it is exact regardless of which line a construct starts
    // or ends on; computed AFTER every def's range is known, so a def's own containment check can
    // see siblings and ancestors alike whatever order the tags happened to arrive in.
    // `test_regions` walks the parsed trees' `attribute_item` nodes structurally instead of
    // re-deriving attribute/comment boundaries from characters.
    let attributed: Vec<_> = def_ranges
        .iter()
        .map(|(range, _, _)| range.clone())
        .zip(def_roots.iter().copied())
        .chain(
            dropped
                .iter()
                .map(|(range, at)| (range.clone(), reads[*at].root)),
        )
        .collect();
    let gated: Vec<_> = reads
        .iter()
        .flat_map(|read| read.structure.gated.iter().copied())
        .collect();
    let regions = test_regions(bytes, root, &attributed, &gated);
    if !regions.is_empty() {
        for (d, (range, _, _)) in defs.iter_mut().zip(def_ranges.iter()) {
            d.is_test = regions.iter().any(|r| within(range, r));
        }
        for (r, &pos) in refs.iter_mut().zip(ref_positions.iter()) {
            r.is_test = regions.iter().any(|region| region.contains(&pos));
        }
    }
    // Spec 117 (RUST TAGS IMPL HEADERS): an impl header's mention is enclosed by the impl
    // definition itself, never a function enclosing the impl.
    for (at, impl_range) in impl_rows {
        refs[at].enclosing = def_ranges
            .iter()
            .position(|(range, _, _)| *range == impl_range)
            .map(|i| defs[i].path.clone());
    }
    // Round 6 (`op-u86c1-r5-close-every-remaining-test-shape` item 2): mark every `Module`-kind
    // definition that is an OUT-OF-LINE declaration (`mod name;`, no body of its own - see
    // `Def::is_out_of_line_module`'s doc for why this file's own extraction can never resolve what
    // it names, only flag that it IS one). Independent of the test-region pass above: whether the
    // declaration is ALSO test-attributed is already carried on `is_test` by that same pass (a
    // `mod_item`, in or out of line, is itself a `def_ranges` entry, so `test_regions` already
    // covers it); this only adds the "has no body" fact the events/index layer needs to act on it.
    // Round 7 (`op-u86c1-r7-out-of-line-module-resolution-follows-rust`): an out-of-line
    // declaration's own `#[path = ".."]` attribute, if any, is captured here too
    // ([`out_of_line_path_override`]) - the SAME reason as `is_out_of_line_module` itself: only
    // this file's own parsed tree carries the attribute, so the events/index layer that resolves
    // it needs it carried on the definition, not re-derived from source it no longer has.
    // A declaration re-parsed out of a token tree is read off its own re-parse, its enclosing
    // inline modules those holding its invocation ([`Scope::modules`]) and then those of its own.
    for ((d, (range, _, _)), &at) in defs.iter_mut().zip(def_ranges.iter()).zip(&def_reads) {
        if d.kind == Kind::Module {
            let read = &reads[at];
            if let Some(n) = read.root.descendant_for_byte_range(range.start, range.end) {
                d.is_out_of_line_module =
                    n.kind() == "mod_item" && n.child_by_field_name("body").is_none();
                if d.is_out_of_line_module {
                    d.path_override = out_of_line_path_override(n, bytes);
                    // Round 9 (`op-u86-c1-path-attribute-contract-is-rustc-s-and-unresolvable-
                    // never-excludes`): which enclosing INLINE modules, if any, this declaration
                    // sits nested inside - the events/index layer's module candidates need this
                    // to compute the correct directory, `#[path]` override or convention alike
                    // (`Def::enclosing_inline_module_path`'s doc).
                    d.enclosing_inline_module_path =
                        enclosing_inline_module_path(n, bytes, &read.scope.modules);
                }
            }
        }
    }
    // Spec 92 criterion 2 round 4 (review REJECT `adj-u2c2-r3-verdict-reject`, finding
    // `adv-u2c2-partial-marker-unimplemented`): whether this parse hit an ERROR node anywhere -
    // `has_error()` on `tree`'s root is true iff the tree contains a syntax-error or missing-token
    // node, the tree-sitter-native signal that the grammar could not fully parse `source`. Read off
    // the file's own `tree` alone (a token tree's re-parse holding an error is read by its
    // fallback, never a fault of the file), so a malformed file's `defs`/`refs` are carried exactly
    // as far as the parse reached, tagged as partial rather than silently presented as complete.
    let partial = root.has_error();
    Ok(FileSymbols {
        lang,
        defs,
        refs,
        partial,
        doc,
    })
}

/// The node kinds an attribute can gate that yield no definition of their own, so
/// [`test_regions`] reads each one's attribute stack itself: an extern block, a `use`, the two
/// statement kinds, a `let` and an expression statement (spec 117: a reference inside a
/// `#[cfg(test)] use ..;` or a `#[cfg(test)]` statement is test code), and a macro invocation
/// (spec 117, MACRO TOKEN TREES: what an item-level `#[cfg(test)] thread_local! { .. }`'s token
/// tree re-parses to is test code).
const GATED_NON_DEFINITIONS: [&str; 5] = [
    "foreign_mod_item",
    "use_declaration",
    "let_declaration",
    "expression_statement",
    "macro_invocation",
];

/// THE TEST REGIONS (spec 116): the byte ranges of every TEST-ATTRIBUTED range in the file
/// `source` parsed to `root`, one whose own `#[test]`/`#[cfg(..test..)]` attribute stack sits
/// directly above it ([`preceded_by_test_attribute`]): each range of `attributed`, every
/// definition's and each one THE NAME FILTER dropped (a `#[cfg(test)] const _: () = { .. }`'s
/// among them), read off the root of the tree it came from beside it (the file's, or a token
/// tree's re-parse); each `gated` node, every read tree's [`GATED_NON_DEFINITIONS`]
/// ([`StructuralNodes`]) - an extern block, a container that yields no definition, a `use` or a
/// statement (spec 117), which a reference sits in, and a macro invocation; and
/// the whole file, `0..source.len()`, when the root opens with an inner `#![cfg(test)]`
/// ([`opens_with_inner_test_attribute`]). A definition NESTED inside one of these ranges (a
/// plain helper with no attribute of its own, living inside a `#[cfg(test)] mod tests { .. }`) is
/// test code too, but it earns that status by CONTAINMENT, not by appearing in this list - the
/// caller checks containment against the ranges this returns, so a doubly-nested item is covered
/// by the SAME outer range without this function needing to recurse.
fn test_regions(
    source: &[u8],
    root: tree_sitter::Node,
    attributed: &[(std::ops::Range<usize>, tree_sitter::Node)],
    gated: &[tree_sitter::Node],
) -> Vec<std::ops::Range<usize>> {
    let mut regions: Vec<_> = attributed
        .iter()
        .filter(|(range, tree)| preceded_by_test_attribute(source, *tree, range))
        .map(|(range, _)| range.clone())
        .collect();
    regions.extend(
        gated
            .iter()
            .filter(|node| node_preceded_by_test_attribute(**node, source))
            .map(|node| node.byte_range()),
    );
    if opens_with_inner_test_attribute(root.named_child(0), source) {
        regions.push(0..source.len());
    }
    regions
}

/// Whether the definition spanning `range` is directly preceded - skipping only comment nodes
/// (`line_comment`, which covers plain `//` and doc `///`/`//!` alike, and `block_comment`) - by
/// an attribute node that GATES THE ITEM'S OWN COMPILATION on `test`: bare `#[test]`, or
/// `#[cfg(...)]` whose predicate names `test` ([`attribute_item_names_test`] /
/// [`cfg_predicate_token_tree_names_test`]). `range` is looked up in the ALREADY-PARSED tree
/// rooted at `root`, and the walk starts from the OUTERMOST node below the root whose range
/// equals it: `descendant_for_byte_range` answers the deepest such node, which for a unit
/// variant is its name child, a node with no sibling, so the lookup climbs every parent of the
/// same range and stops below the root, whose range a file of one item shares. A tagged
/// definition's range is its grammar node's; a tuple field's is its type node's, the grammar
/// giving it no node of its own. The scan walks that node's `prev_sibling()` chain: an
/// `attribute_item` (or comment) is a sibling of the item it decorates in every grammar shape
/// (a top-level item, a `mod` body, an `impl` body, a field or variant list), so this
/// generalizes to any nesting depth without a separate case for each. The walk stops at the first sibling that is neither a comment nor an `attribute_item` -
/// the boundary of the contiguous attribute/comment stack directly above the item - and every
/// attribute in that stack is inspected (not just the nearest), so `#[test]` two attributes above
/// a `#[should_panic]` still matches, and a comment between two stacked attributes never severs
/// the scan.
///
/// Round 4 (review REJECT `adj-u86c1-verdict-reject` round 3, finding
/// `sdet-u86c1-r3-embedded-slash-attribute-plus-trailing-comment-severs-scan`): this REPLACES a
/// hand-rolled LINE-based text scan that had already gone through 5 shape-specific patches (bare
/// `not(test)`/`cfg_attr` in round 1, compound `not()`/`any()` in round 2, a same-line
/// trailing-comment strip in round 2, a `#[...]`-shape-preserving guard and a `find("//")`
/// trailing-comment fallback in round 3) and STILL broke a 6th time: an ordinary
/// `#[doc = "https://..."]` attribute carrying a genuine trailing comment truncated at the URL's
/// OWN `//` instead of the comment's, failed the shape check, and severed the scan before it ever
/// reached a `#[test]` one line further up. Reading the grammar's own parsed nodes instead of
/// re-deriving attribute/string/comment boundaries from characters eliminates the whole defect
/// class by construction - a string literal's content (an embedded `//`, an embedded `]`, a
/// multi-line value) can never perturb where one node ends and the next begins, because the
/// parser already resolved that - rather than requiring a 7th, 8th, ... point patch per new shape.
///
/// Round 5 (review REJECT `adj-u86c1-verdict-reject` round 4, finding
/// `adv-u86c1-r4-inner-cfg-test-attribute-not-recognized`): an OUTER `#[cfg(test)]` (a sibling
/// BEFORE the item it gates) and an INNER `#![cfg(test)]` (the FIRST node INSIDE the item's own
/// body, gating the item that body belongs to - `mod tests { #![cfg(test)] .. }`) are two
/// grammar-distinct shapes for the identical Rust idiom. Two checks now cover both, both riding
/// the SAME shared walk ([`scan_attribute_stack`]) in opposite directions over different
/// sibling sets: `node.prev_sibling()` for an item that sits AFTER an inner attribute as a normal
/// sibling inside a shared body (e.g. a plain helper following `#![cfg(test)]` in the same `mod`'s
/// `declaration_list` - also how the pre-existing OUTER `#[cfg(test)]` shape is found, unchanged);
/// [`leading_inner_test_attribute`]'s `body.named_child(0)` / `next_named_sibling()` for the item
/// the inner attribute itself governs (e.g. the `mod` whose body the `#![cfg(test)]` opens), which
/// has no PRECEDING sibling of its own to walk - the attribute lives inside its body, never before
/// it - so the sibling walk alone can never self-attribute it. `tree-sitter-rust`'s complete set of
/// attribute-bearing node kinds is exactly `attribute_item` and `inner_attribute_item` (grepped
/// `node-types.json`; `attribute` itself is never a sibling - it is always the sole named child of
/// one of the other two), so these two checks are exhaustive.
///
/// The actual test - both directions - is [`node_preceded_by_test_attribute`].
fn preceded_by_test_attribute(
    source: &[u8],
    root: tree_sitter::Node,
    range: &std::ops::Range<usize>,
) -> bool {
    outermost_node(root, range).is_some_and(|node| node_preceded_by_test_attribute(node, source))
}

/// The OUTERMOST node below `root` spanning what `range` spans: `descendant_for_byte_range`
/// answers the deepest node holding `range`, and every parent of that same range is climbed,
/// stopping below the root, whose range a file of one item shares.
fn outermost_node<'t>(
    root: tree_sitter::Node<'t>,
    range: &std::ops::Range<usize>,
) -> Option<tree_sitter::Node<'t>> {
    let mut node = root.descendant_for_byte_range(range.start, range.end)?;
    while let Some(parent) = node
        .parent()
        .filter(|p| p.parent().is_some() && p.byte_range() == node.byte_range())
    {
        node = parent;
    }
    Some(node)
}

/// The core [`preceded_by_test_attribute`] applies once a candidate node is in hand, and
/// [`test_regions`] applies to each [`GATED_NON_DEFINITIONS`] node's own (an extern block, a
/// `use`, a statement): self-attributed test either through the node's OWN leading
/// inner attribute ([`leading_inner_test_attribute`]) or through an outer attribute stack sitting
/// as its sibling immediately before it. A tuple field's `pub` is a sibling too, between its
/// attributes and its type, so the walk first steps over a `visibility_modifier`
/// ([`stack_above`]).
fn node_preceded_by_test_attribute(node: tree_sitter::Node, source: &[u8]) -> bool {
    leading_inner_test_attribute(node, source)
        || attribute_stack_names_test(source, stack_above(node), |n| n.prev_sibling())
}

/// One impl block read off the parsed tree: its header name (`impl Trait for Type`, or
/// `impl Type` for an inherent impl, each written as in the source with its whitespace collapsed),
/// its whole byte range and its 1-based line.
struct ImplBlock {
    name: String,
    range: std::ops::Range<usize>,
    line: u32,
}

/// Each of the file's `impl_item` nodes `impls` ([`StructuralNodes`]: an impl nested in a function
/// or module included), in source order, as an [`ImplBlock`]. Keyed on the Rust grammar's own node
/// kind, so a file of any other language has none.
fn impl_blocks(impls: &[tree_sitter::Node], source: &[u8]) -> Vec<ImplBlock> {
    impls
        .iter()
        .filter_map(|&node| impl_block(node, source))
        .collect()
}

/// The nodes the structural reads of one parsed tree start from, gathered in ONE WALK of it, each
/// list in source order and holding only nodes within the byte ranges the tree is read over
/// ([`kept`]): every `use_declaration` and every `impl_item` ([`std_imports`] and
/// [`use_aliases`], [`impl_blocks`]), every [`GATED_NON_DEFINITIONS`] node ([`test_regions`]), and, for Rust, every
/// node [`rust_references`] and [`function_values`] read, a macro invocation among them
/// ([`reparse_invocations`]) - each one outside an [`OPAQUE_KINDS`] subtree, a `use_declaration`
/// read whole by its leaves and never descended.
struct StructuralNodes<'t> {
    uses: Vec<tree_sitter::Node<'t>>,
    impls: Vec<tree_sitter::Node<'t>>,
    gated: Vec<tree_sitter::Node<'t>>,
    references: Vec<tree_sitter::Node<'t>>,
}

impl<'t> StructuralNodes<'t> {
    /// The one preorder walk of the tree under `root`, `root` included, by a single cursor,
    /// gathering the nodes within `keep`.
    fn of(root: tree_sitter::Node<'t>, lang: Lang, keep: &[std::ops::Range<usize>]) -> Self {
        let mut nodes = StructuralNodes {
            uses: Vec::new(),
            impls: Vec::new(),
            gated: Vec::new(),
            references: Vec::new(),
        };
        let mut cursor = root.walk();
        let mut depth = 0usize;
        // The depth of the node whose subtree the walk is in and `references` leaves out.
        let mut unread_from: Option<usize> = None;
        loop {
            let node = cursor.node();
            let kind = node.kind();
            let read = kept(keep, &node.byte_range());
            match kind {
                "use_declaration" if read => nodes.uses.push(node),
                "impl_item" if read => nodes.impls.push(node),
                _ => {}
            }
            if read && GATED_NON_DEFINITIONS.contains(&kind) {
                nodes.gated.push(node);
            }
            if lang == Lang::Rust && unread_from.is_none() {
                let opaque = OPAQUE_KINDS.contains(&kind);
                if read && !opaque {
                    nodes.references.push(node);
                }
                if opaque || kind == "use_declaration" {
                    unread_from = Some(depth);
                }
            }
            if cursor.goto_first_child() {
                depth += 1;
                continue;
            }
            loop {
                if unread_from == Some(depth) {
                    unread_from = None;
                }
                if cursor.goto_next_sibling() {
                    break;
                }
                if !cursor.goto_parent() {
                    return nodes;
                }
                depth -= 1;
            }
        }
    }
}

/// The context one read tree's references stage with ([`rust_references`], [`rust_qualifier`],
/// [`function_values`]): the names the FILE imports from the standard library ([`std_imports`])
/// and the aliases its `use` declarations bind ([`use_aliases`]) and, for a token tree's re-parse
/// (spec 117, MACRO TOKEN TREES), its invocation's: the names of the generic parameters enclosing
/// it ([`enclosing_generics`]), the type or trait `Self` and `self` name there
/// ([`self_qualifier`]), the inline modules holding it, outermost first ([`inline_modules`]), the
/// names the bindings in scope there bind ([`bindings_at`]), and the byte ranges of its own
/// format string and of the names its named format arguments bind ([`format_arguments`]: `TEMP`
/// of `TEMP = 1`). The file's own read has the first two alone.
#[derive(Clone, Default)]
struct Scope {
    std_imports: Vec<String>,
    aliases: Vec<(String, String)>,
    generics: Vec<String>,
    owner: Option<String>,
    modules: Vec<String>,
    bindings: Vec<String>,
    format_string: Option<std::ops::Range<usize>>,
    named_arguments: Vec<std::ops::Range<usize>>,
}

impl Scope {
    /// The scope the token tree of `invocation`, a macro invocation in a tree read with this
    /// scope, is re-parsed with: the file's standard-library imports and aliases, the generic
    /// parameters enclosing `invocation` and then this scope's, the owner `Self` names at
    /// `invocation`, this scope's inline modules followed by those holding `invocation`, the
    /// names the bindings in scope at `invocation` bind and then this scope's, and the format
    /// arguments [`format_arguments`] reads off `arguments`, the argument list the token tree is
    /// read whole as, when it is.
    fn at(
        &self,
        invocation: tree_sitter::Node,
        arguments: Option<tree_sitter::Node>,
        source: &[u8],
    ) -> Scope {
        let (format_string, named_arguments) = arguments
            .map(|arguments| format_arguments(invocation, arguments, source))
            .unwrap_or_default();
        Scope {
            std_imports: self.std_imports.clone(),
            aliases: self.aliases.clone(),
            generics: enclosing_generics(invocation, source)
                .map(str::to_string)
                .chain(self.generics.iter().cloned())
                .collect(),
            owner: self_qualifier(invocation, source, self),
            modules: self
                .modules
                .iter()
                .cloned()
                .chain(inline_modules(invocation, source))
                .collect(),
            bindings: bindings_at(invocation, source)
                .into_iter()
                .chain(self.bindings.iter().cloned())
                .collect(),
            format_string,
            named_arguments,
        }
    }
}

/// One parse of a macro invocation's token tree ([`reparse_invocations`]): its tree, the byte
/// ranges of the tree that are read ([`kept`]: its tokens, and in an items parse the `;` served
/// after them, which a last item it ends holds; the rest is the wrapper the parse put around the
/// tokens), and the scope of its invocation.
struct Reparse {
    tree: tree_sitter::Tree,
    keep: Vec<std::ops::Range<usize>>,
    scope: Scope,
}

/// One tree [`extract`]'s passes read - the file's, or a [`Reparse`]'s - with the byte ranges of
/// it they read, the scope its references stage with and its [`StructuralNodes`] within them.
struct Read<'t> {
    root: tree_sitter::Node<'t>,
    keep: &'t [std::ops::Range<usize>],
    scope: &'t Scope,
    structure: StructuralNodes<'t>,
}

/// The wrapper a token run's span ([`read_tokens`]) is first re-parsed in, a call's argument
/// list: the bytes served in place of the two before it and the two after it.
const ARGUMENT_LIST: (&[u8], &[u8]) = (b"f(", b");");

/// The wrapper a token run's span is re-parsed in second, as items: nothing before it and a `;`
/// served in place of the byte after it, which ends a last item written without its own
/// (`thread_local!(static X: u8 = 0)`) and is an empty statement after one that ends already.
const ITEMS: (&[u8], &[u8]) = (b"", b";");

/// MACRO TOKEN TREES (spec 117): the parses of the token tree of every macro invocation among
/// `nodes` (a read tree's [`StructuralNodes::references`]), read with `scope`, into `out`: for
/// each invocation in order, each parse [`read_tokens`] gives of its tokens, with the scope
/// [`Scope::at`] gives it, followed by the parses of the invocations nested in it, recursively.
/// A `macro_rules!` body is a template, no macro invocation, so it is never re-parsed.
fn reparse_invocations(
    parser: &mut tree_sitter::Parser,
    nodes: &[tree_sitter::Node],
    scope: &Scope,
    source: &Source,
    out: &mut Vec<Reparse>,
) {
    for &invocation in nodes.iter().filter(|n| n.kind() == "macro_invocation") {
        let Some(token_tree) = invocation.child(invocation.child_count().saturating_sub(1)) else {
            continue;
        };
        let mut parses = Vec::new();
        let whole = read_tokens(parser, &inner_tokens(token_tree), source, &mut parses);
        // The argument list of the wrapper call `f(..);` an argument-list parse reads the run as.
        let arguments = parses.first().filter(|_| whole).and_then(|(tree, _)| {
            let call = tree.root_node().named_child(0)?.named_child(0)?;
            call.child_by_field_name("arguments")
        });
        let inner = scope.at(invocation, arguments, source.text.as_bytes());
        for (tree, keep) in parses {
            let mut nested = Vec::new();
            let structure = StructuralNodes::of(tree.root_node(), Lang::Rust, &keep);
            reparse_invocations(parser, &structure.references, &inner, source, &mut nested);
            out.push(Reparse {
                tree,
                keep,
                scope: inner.clone(),
            });
            out.extend(nested);
        }
    }
}

/// The tokens of `token_tree` inside its two delimiters, comments among them.
fn inner_tokens(token_tree: tree_sitter::Node) -> Vec<tree_sitter::Node> {
    let mut cursor = token_tree.walk();
    let tokens: Vec<_> = token_tree.children(&mut cursor).collect();
    tokens
        .get(1..tokens.len().saturating_sub(1))
        .map(<[_]>::to_vec)
        .unwrap_or_default()
}

/// THE TOKEN READ (spec 117, MACRO TOKEN TREES): the parses of `tokens`, a run of one token
/// tree's tokens, into `out`, each with the byte ranges of it that are read. None for a run of
/// comments alone or of none. Else the run's span, from its first token to its last that is no
/// comment ([`is_comment`]: a line comment would swallow the bytes served after it), re-parsed
/// as a call's argument list ([`ARGUMENT_LIST`]) when that parse holds no error, read over the
/// span; else as items ([`ITEMS`]) when that one holds none, read over the span and the `;`
/// served after it, which a last item it ends holds; else,
/// when the run holds a `,` or `:` that no subtree of the argument-list parse within
/// the span holding no error ([`error_free_within`]) holds beyond itself, the reads of each run
/// between those (the `,` of `pair::<A, B>(x)` cuts nothing); else that parse read over each
/// such subtree, but those overlapping a token tree of the run none of them holds, and the
/// reads of each such token tree's own tokens (`json!({"k": f(x)})` gives the call `f`). Whether
/// the run is read whole as a call's argument list, the one parse pushed then.
fn read_tokens(
    parser: &mut tree_sitter::Parser,
    tokens: &[tree_sitter::Node],
    source: &Source,
    out: &mut Vec<(tree_sitter::Tree, Vec<std::ops::Range<usize>>)>,
) -> bool {
    let Some(span) = tokens
        .first()
        .zip(tokens.iter().rfind(|token| !is_comment(**token)))
        .map(|(first, last)| first.start_byte()..last.end_byte())
    else {
        return false;
    };
    let clean = |tree: &tree_sitter::Tree| !tree.root_node().has_error();
    let args = reparse(parser, source, &span, ARGUMENT_LIST);
    if let Some(args) = args.as_ref().filter(|tree| clean(tree)) {
        out.push((args.clone(), vec![span]));
        return true;
    }
    // The items read ends where its parse does ([`reparse`]), past the `;` served after the span.
    let items = reparse(parser, source, &span, ITEMS).filter(clean);
    if let Some((end, items)) =
        items.and_then(|tree| Some((tree.included_ranges().last()?.end_byte, tree)))
    {
        let read = span.start..end;
        out.push((items, vec![read]));
        return false;
    }
    let Some(args) = args else {
        return false;
    };
    let mut keep = Vec::new();
    error_free_within(args.root_node(), &span, &mut keep);
    let cut = |token: &tree_sitter::Node| {
        let range = token.byte_range();
        matches!(token.kind(), "," | ":") && !keep.iter().any(|read| strictly_within(&range, read))
    };
    let runs: Vec<_> = tokens.split(cut).collect();
    if runs.len() > 1 {
        for run in runs {
            read_tokens(parser, run, source, out);
        }
        return false;
    }
    let broken: Vec<_> = tokens
        .iter()
        .filter(|token| token.kind() == "token_tree" && !kept(&keep, &token.byte_range()))
        .collect();
    keep.retain(|range| {
        !broken
            .iter()
            .any(|tree| range.start < tree.end_byte() && tree.start_byte() < range.end)
    });
    out.push((args, keep));
    for tree in broken {
        read_tokens(parser, &inner_tokens(*tree), source, out);
    }
    false
}

/// `span` of `source` re-parsed IN PLACE, every node at its file byte, line and column: the
/// parser reads `wrapper`'s opening bytes in place of the ones before `span`, the file's own over
/// `span`, and the closing bytes in place of the ones after it. `None` when `span` starts too
/// early to hold the opening, or the parser yields no tree.
fn reparse(
    parser: &mut tree_sitter::Parser,
    source: &Source,
    span: &std::ops::Range<usize>,
    (open, close): (&'static [u8], &'static [u8]),
) -> Option<tree_sitter::Tree> {
    let start = span.start.checked_sub(open.len())?;
    let end = span.end + close.len();
    let ranges: Vec<_> = [(start, span.start), (span.start, span.end), (span.end, end)]
        .into_iter()
        .filter(|(from, to)| from < to)
        .map(|(from, to)| tree_sitter::Range {
            start_byte: from,
            end_byte: to,
            start_point: source.point(from),
            end_point: source.point(to),
        })
        .collect();
    parser.set_included_ranges(&ranges).ok()?;
    let text = source.text.as_bytes();
    let mut chunk = |at: usize, _: tree_sitter::Point| -> &[u8] {
        if at < span.start {
            at.checked_sub(start)
                .and_then(|i| open.get(i..))
                .unwrap_or_default()
        } else if at < span.end {
            &text[at..span.end]
        } else {
            close.get(at - span.end..).unwrap_or_default()
        }
    };
    parser.parse_with_options(&mut chunk, None, None)
}

/// The byte ranges of the subtrees of `node` within `span` holding no error, outermost first,
/// into `keep`: `node`'s own when it is one, else those of each of its children.
fn error_free_within(
    node: tree_sitter::Node,
    span: &std::ops::Range<usize>,
    keep: &mut Vec<std::ops::Range<usize>>,
) {
    if !node.has_error() && within(&node.byte_range(), span) {
        keep.push(node.byte_range());
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        error_free_within(child, span, keep);
    }
}

/// Whether the byte range `inner` lies within `outer`, ends included.
fn within(inner: &std::ops::Range<usize>, outer: &std::ops::Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Whether the byte range `inner` lies within `outer` and is not `outer` itself.
fn strictly_within(inner: &std::ops::Range<usize>, outer: &std::ops::Range<usize>) -> bool {
    inner != outer && within(inner, outer)
}

/// Whether the byte range `range` lies within one of `keep`'s: whether a read keeps what spans it.
fn kept(keep: &[std::ops::Range<usize>], range: &std::ops::Range<usize>) -> bool {
    keep.iter().any(|read| within(range, read))
}

/// The names the `use` leaves `uses` bind from the standard library ([`UseLeaf::roots_at_std`]),
/// an alias by its alias name: a file's [`Scope::std_imports`].
fn std_imports(uses: &[UseLeaf]) -> Vec<String> {
    uses.iter()
        .filter(|leaf| leaf.roots_at_std())
        .map(|leaf| leaf.bound.clone())
        .collect()
}

/// The aliases the `use` leaves `uses` bind, each with the name it imports (`use a::B as C`
/// gives `(C, B)`): a file's [`Scope::aliases`], which [`rust_qualifier`] writes an alias
/// qualifier by.
fn use_aliases(uses: &[UseLeaf], source: &[u8]) -> Vec<(String, String)> {
    uses.iter()
        .filter_map(|leaf| {
            let imported = leaf.node.utf8_text(source).ok()?;
            (leaf.bound != imported).then(|| (leaf.bound.clone(), imported.to_string()))
        })
        .collect()
}

/// THE RUST PRELUDE (spec 117): the names a Rust file reaches with no `use` - the 2021
/// prelude's types, traits and variants at toolchain 1.95.0
/// (`library/std/src/prelude/v1.rs`, `library/core/src/prelude/v1.rs`, plus 2021's `TryFrom`,
/// `TryInto` and `FromIterator`) and the derive-macro names `Debug` and `Hash`. A project
/// definition of one of these names gets no row, save a variant written under its enum's path
/// (`Located::None`), which stages by its qualifier ([`variant_qualifier`]).
pub const RUST_PRELUDE: [&str; 43] = [
    "Copy",
    "Send",
    "Sized",
    "Sync",
    "Unpin",
    "Drop",
    "Fn",
    "FnMut",
    "FnOnce",
    "AsyncFn",
    "AsyncFnMut",
    "AsyncFnOnce",
    "Clone",
    "Eq",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "AsMut",
    "AsRef",
    "From",
    "Into",
    "Default",
    "Debug",
    "Hash",
    "DoubleEndedIterator",
    "ExactSizeIterator",
    "Extend",
    "IntoIterator",
    "Iterator",
    "Option",
    "Some",
    "None",
    "Result",
    "Ok",
    "Err",
    "ToOwned",
    "Box",
    "String",
    "ToString",
    "Vec",
    "TryFrom",
    "TryInto",
    "FromIterator",
];

/// The roots a Rust path names the standard library by: a path rooted at one stages nothing.
const STD_ROOTS: [&str; 3] = ["std", "core", "alloc"];

/// Whether the root segment `segment` names the standard library ([`STD_ROOTS`]): the one test
/// both a `use` leaf ([`UseLeaf::roots_at_std`]) and a path ([`std_named`]) read.
fn is_std_root(segment: &str) -> bool {
    STD_ROOTS.contains(&segment)
}

/// Rust's primitive types: a const or a call on a path rooted at one (`u32::MAX`, `u32::from`)
/// stages nothing.
const PRIMITIVE_TYPES: [&str; 17] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str",
];

/// Whether the root segment `segment` is a primitive type ([`PRIMITIVE_TYPES`]): the one test
/// both a const read ([`rust_references`]) and a call's path ([`excluded_qualifier`]) read.
fn is_primitive(segment: &str) -> bool {
    PRIMITIVE_TYPES.contains(&segment)
}

/// The grammar node kinds whose subtree the reference walk never enters (spec 117): a macro's
/// token tree, read by re-parse instead ([`reparse_invocations`]), a `macro_rules!` body, never
/// re-parsed, an attribute and a visibility path.
const OPAQUE_KINDS: [&str; 4] = [
    "token_tree",
    "attribute_item",
    "inner_attribute_item",
    "visibility_modifier",
];

/// The definition node kinds whose `name` is a `type_identifier` naming the definition itself,
/// never a reference to it; a generic parameter's own name is an enclosing generic parameter
/// ([`names_enclosing_generic`]).
const NAMED_TYPE_DEFINERS: [&str; 6] = [
    "struct_item",
    "enum_item",
    "union_item",
    "type_item",
    "trait_item",
    "associated_type",
];

/// The parent fields under which a Rust `identifier` is no expression read (spec 117): a
/// definition's name or alias, a pattern, a call's or macro's head (already a call reference), a
/// path's leading segments under `path` and its final segment under `name`.
const NON_READ_FIELDS: [&str; 6] = ["name", "alias", "pattern", CALL_HEAD_FIELD, "macro", "path"];

/// The parent field a Rust call's head sits under (`f` of `f(x)`, `a::f` of `a::f(x)`).
const CALL_HEAD_FIELD: &str = "function";

/// One tagged reference [`rust_references`] reads off the tree: its leaf, its byte position (its
/// line, and the caller attribution and test regions, key on it) and its kind, for an
/// impl header's mention the impl's byte range, whose definition encloses it once every
/// definition is known, and the qualifier a variant is written with ([`variant_qualifier`]),
/// every other row's none.
struct TaggedRef {
    name: String,
    pos: usize,
    kind: &'static str,
    impl_from: Option<std::ops::Range<usize>>,
    qualifier: Option<Qualifier>,
}

/// One imported leaf of a Rust `use` (spec 117): the name it binds (its alias, else the name it
/// imports), the node of the name it imports, and its path's root segment.
struct UseLeaf<'t> {
    bound: String,
    node: tree_sitter::Node<'t>,
    root: Option<String>,
}

impl UseLeaf<'_> {
    /// Whether this leaf's path roots at the standard library ([`is_std_root`]), which
    /// [`rust_references`] reads both to stage no `use` row for it and to treat the name it binds
    /// as a standard-library import.
    fn roots_at_std(&self) -> bool {
        self.root.as_deref().is_some_and(is_std_root)
    }
}

/// RUST'S TAGGED REFERENCES (spec 117, RUST REFERENCES), every one in the file the walk `structure`
/// gathered ([`StructuralNodes`]), in source order, save the impl headers' rows, which come last. A
/// CONST READ ([`is_const_read`]) is an `identifier` in expression position or in a refutable
/// pattern (never a tuple struct pattern's head, a `ref` or `mut` binding or the name a `name @`
/// binds: [`in_refutable_pattern`]), or the final identifier of a whole expression or refutable
/// pattern path (never a prefix or a call's head), spelled `^[A-Z][A-Z0-9_]*$`; and a format
/// macro's inline capture so spelled ([`format_captures`]), staged at its own bytes in the format
/// string the read of its token tree holds ([`Scope::format_string`]). A
/// TYPE REFERENCE is a `type_identifier` that is no definition's own name, nor an impl header's
/// self type or trait, or the final identifier of an expression or pattern path's `path` that
/// begins with an uppercase letter; a struct literal or pattern named `Path::Name` whose path ends
/// in an uppercase identifier stages that identifier in place of `Name`, unless `Name` is a
/// variant. A VARIANT is the final identifier of a whole expression or pattern path that is no
/// call's head ([`is_call_head`]: `InstallOutcome::AlreadyCurrent`, `Located::Many(c) =>`), or the
/// name of such a struct literal or pattern (`Kind::RejectRecurrence { n } =>`), a turbofish on
/// its path or on its name among them (`Kind::<u8>::Many { n }`, `Kind::Many::<u8> { n }`), that
/// [`variant_qualifier`] gives a qualifier, staged with that qualifier: a path's beside its path's
/// type row, a struct literal's or pattern's in place of it ([`literal_variant`]). A USE is each
/// imported leaf of a `use` ([`use_leaves`]). An IMPL HEADER stages an `impl` row of its trait,
/// when it has one, then one of its self type, each by its base name ([`base_type_identifier`]:
/// path, generics, a reference and a pointer stripped; a tuple, slice, array, `dyn` or function
/// type none, the types inside it staging as type references) with the root of that name's path
/// ([`type_root`]), carrying the impl's range; a `Box<T>` self type is `Box`, which [`excluded`]
/// holds. An attribute, a `macro_rules!` body and a visibility path stage nothing, a macro's
/// token tree stages what its re-parse reads ([`reparse_invocations`]), and no name [`excluded`]
/// under `scope` stages, save a variant, which its qualifier and root alone exclude.
fn rust_references(structure: &StructuralNodes, source: &[u8], scope: &Scope) -> Vec<TaggedRef> {
    // Each impl header's trait, when it has one, then its self type, by its base name, with the
    // impl's range: the impl loop stages them and the type pass skips them.
    let header_leaves: Vec<(tree_sitter::Node, std::ops::Range<usize>)> = structure
        .impls
        .iter()
        .flat_map(|&block| {
            let trait_leaf = block
                .child_by_field_name("trait")
                .and_then(base_type_identifier);
            trait_leaf
                .into_iter()
                .chain(impl_self_leaf(block))
                .map(move |leaf| (leaf, block.byte_range()))
        })
        .collect();
    let headers: Vec<usize> = header_leaves.iter().map(|(leaf, _)| leaf.id()).collect();
    let mut out = Vec::new();
    // `span` is the staged name's bytes: `node`'s own, but a format capture's, which has no node
    // of its own and is excluded under its format string's.
    let mut stage = |node: tree_sitter::Node,
                     span: std::ops::Range<usize>,
                     kind: &'static str,
                     root_seg: Option<&str>,
                     impl_from: Option<std::ops::Range<usize>>,
                     qualifier: Option<Qualifier>| {
        let Ok(name) = std::str::from_utf8(&source[span.clone()]) else {
            return;
        };
        // variant_qualifier already excluded a variant row by its qualifier and root alone; its
        // leaf is never tested.
        if kind == REF_KIND_VARIANT || !excluded(name, root_seg, node, source, scope) {
            out.push(TaggedRef {
                name: name.to_string(),
                pos: span.start,
                kind,
                impl_from,
                qualifier,
            });
        }
    };
    for &node in &structure.references {
        match node.kind() {
            "use_declaration" => {
                for leaf in use_leaves(node, source) {
                    if !leaf.roots_at_std() {
                        stage(
                            leaf.node,
                            leaf.node.byte_range(),
                            REF_KIND_USE,
                            None,
                            None,
                            None,
                        );
                    }
                }
            }
            "type_identifier" if !headers.contains(&node.id()) => {
                let parent = node.parent();
                if parent.is_some_and(|p| {
                    NAMED_TYPE_DEFINERS.contains(&p.kind())
                        && p.child_by_field_name("name") == Some(node)
                }) {
                    continue;
                }
                match parent.filter(|p| p.kind() == "scoped_type_identifier") {
                    Some(scoped) => {
                        let root_seg = type_root(node, source);
                        let root_seg = root_seg.as_deref();
                        let last = scoped
                            .child_by_field_name("path")
                            .and_then(final_identifier)
                            .filter(|last| {
                                is_literal_name(scoped)
                                    && begins(*last, source, char::is_ascii_uppercase)
                            });
                        match (literal_variant(scoped, source, scope), last) {
                            (Some(q), _) => stage(
                                node,
                                node.byte_range(),
                                REF_KIND_VARIANT,
                                None,
                                None,
                                Some(q),
                            ),
                            (None, Some(last)) => {
                                stage(last, last.byte_range(), REF_KIND_TYPE, root_seg, None, None)
                            }
                            (None, None) => {
                                stage(node, node.byte_range(), REF_KIND_TYPE, root_seg, None, None)
                            }
                        }
                    }
                    // A literal's generic path segment (`Kind` of `Kind::<u8>::Many { n }`) gives
                    // way to the variant its name stages.
                    None if parent
                        .filter(|g| g.kind() == "generic_type")
                        .and_then(|g| {
                            g.parent()
                                .filter(|s| s.child_by_field_name("path") == Some(g))
                        })
                        .and_then(|scoped| literal_variant(scoped, source, scope))
                        .is_some() => {}
                    None => stage(node, node.byte_range(), REF_KIND_TYPE, None, None, None),
                }
            }
            "scoped_identifier" if is_whole_expression_path(node) => {
                let path = node.child_by_field_name("path");
                let root_seg = path.and_then(|p| root_segment(p, source));
                let root_seg = root_seg.as_deref();
                if let Some(last) = path.and_then(final_identifier) {
                    if begins(last, source, char::is_ascii_uppercase)
                        && literal_variant(node, source, scope).is_none()
                    {
                        stage(last, last.byte_range(), REF_KIND_TYPE, root_seg, None, None);
                    }
                }
                let primitive = root_seg.is_some_and(is_primitive);
                if let Some(name) = node.child_by_field_name("name") {
                    if !primitive && is_const_read(node, name, source) {
                        stage(
                            name,
                            name.byte_range(),
                            REF_KIND_CONST,
                            root_seg,
                            None,
                            None,
                        );
                    }
                    if !is_call_head(node) {
                        if let Some(q) = variant_qualifier(name, source, scope) {
                            stage(
                                name,
                                name.byte_range(),
                                REF_KIND_VARIANT,
                                None,
                                None,
                                Some(q),
                            );
                        }
                    }
                }
            }
            "identifier" if is_const_read(node, node, source) => {
                stage(node, node.byte_range(), REF_KIND_CONST, None, None, None)
            }
            _ if scope.format_string == Some(node.byte_range()) => {
                for span in format_captures(node, source, &scope.named_arguments) {
                    stage(node, span, REF_KIND_CONST, None, None, None);
                }
            }
            _ => {}
        }
    }
    for (leaf, impl_range) in header_leaves {
        let root_seg = type_root(leaf, source);
        stage(
            leaf,
            leaf.byte_range(),
            REF_KIND_IMPL,
            root_seg.as_deref(),
            Some(impl_range),
            None,
        );
    }
    out
}

/// THE FORMAT MACROS (spec 117, CONST READ): each macro whose format string a capture is read
/// from, by its path's leaf, with the index of the argument that string is.
const FORMAT_MACROS: [(&str, usize); 18] = [
    ("format", 0),
    ("print", 0),
    ("println", 0),
    ("eprint", 0),
    ("eprintln", 0),
    ("panic", 0),
    ("format_args", 0),
    ("unreachable", 0),
    ("todo", 0),
    ("unimplemented", 0),
    ("write", 1),
    ("writeln", 1),
    ("assert", 1),
    ("debug_assert", 1),
    ("assert_eq", 2),
    ("assert_ne", 2),
    ("debug_assert_eq", 2),
    ("debug_assert_ne", 2),
];

/// The format arguments of `invocation` when it invokes a format macro ([`FORMAT_MACROS`]), read
/// off `arguments`, the argument list its token tree is read whole as ([`read_tokens`]), so they
/// split where a call's do (`f::<A, B>()` is one argument, `a < b` another): the byte range of its
/// format string's argument, which [`format_captures`] reads when it is one string literal, and
/// that of the left side of each assignment after it, the name a named argument binds (`TEMP` of
/// `TEMP = 1`); neither for any other macro.
fn format_arguments(
    invocation: tree_sitter::Node,
    arguments: tree_sitter::Node,
    source: &[u8],
) -> (Option<std::ops::Range<usize>>, Vec<std::ops::Range<usize>>) {
    let leaf = invocation
        .child_by_field_name("macro")
        .and_then(final_identifier)
        .and_then(|leaf| leaf.utf8_text(source).ok());
    let Some(&(_, at)) = FORMAT_MACROS.iter().find(|(name, _)| leaf == Some(*name)) else {
        return Default::default();
    };
    let mut cursor = arguments.walk();
    let mut each = arguments
        .named_children(&mut cursor)
        .filter(|argument| !is_comment(*argument));
    let string = each.nth(at).map(|string| string.byte_range());
    let named = each
        .filter(|argument| argument.kind() == "assignment_expression")
        .filter_map(|argument| argument.child_by_field_name("left"))
        .map(|name| name.byte_range())
        .collect();
    (string, named)
}

/// THE FORMAT CAPTURES (spec 117, CONST READ): the byte spans of the names the format string
/// `literal` captures inline ([`format_arguments`]): each [`inline_captures`] reads off a run of
/// its own literal text, which a string literal alone holds, raw or not (an escape sequence is no
/// such run, nor a literal inside a longer argument: `"{X}".to_owned()`), spelled as a constant
/// ([`is_const_spelled`]) and bound by none of the names `named` spans, its named arguments'.
fn format_captures(
    literal: tree_sitter::Node,
    source: &[u8],
    named: &[std::ops::Range<usize>],
) -> Vec<std::ops::Range<usize>> {
    let named: Vec<&[u8]> = named.iter().map(|name| &source[name.clone()]).collect();
    let mut cursor = literal.walk();
    let contents: Vec<_> = literal
        .children(&mut cursor)
        .filter(|c| c.kind() == "string_content")
        .collect();
    contents
        .into_iter()
        .flat_map(|content| {
            let start = content.start_byte();
            let text = content.utf8_text(source).unwrap_or_default();
            inline_captures(text)
                .into_iter()
                .map(move |span| start + span.start..start + span.end)
        })
        .filter(|span| {
            let name = &source[span.clone()];
            std::str::from_utf8(name).is_ok_and(is_const_spelled) && !named.contains(&name)
        })
        .collect()
}

/// The byte spans in `text`, a format string's literal text, of what each of its placeholders
/// CAPTURES inline (spec 117, CONST READ): a `{argument}`'s or `{argument:spec}`'s argument, its
/// trailing whitespace trimmed, and each name the `spec` writes a width or precision `NAME$` by
/// (`{:W$}`, `{:.P$}`, the `W` of `{:0W$}` past its zero flag). `{{` and `}}` escape a brace and
/// open or close no placeholder: a placeholder is read through its `}`, so a `}` reached outside
/// one is passed. A span may hold no name (`{}`, `{0}`, `{:1$}`); [`format_captures`] keeps the
/// const-spelled ones.
fn inline_captures(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], bytes.get(at + 1)) {
            (b'{', Some(b'{')) => at += 2,
            (b'{', _) => {
                let open = at + 1;
                let Some(len) = text[open..].find('}') else {
                    break;
                };
                let inner = &text[open..open + len];
                let (argument, spec) = inner.split_once(':').unwrap_or((inner, ""));
                spans.push(open..open + argument.trim_end().len());
                let spec_at = open + argument.len() + 1;
                for (dollar, _) in spec.match_indices('$') {
                    let run = spec[..dollar]
                        .bytes()
                        .rev()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                        .count();
                    // An identifier opens with no digit: `0W$` is the zero flag, then `W$`.
                    let name =
                        spec[dollar - run..dollar].trim_start_matches(|c: char| c.is_ascii_digit());
                    spans.push(spec_at + dollar - name.len()..spec_at + dollar);
                }
                at = open + len + 1;
            }
            _ => at += 1,
        }
    }
    spans
}

/// RUST STAGES FUNCTION VALUES (spec 117): the name nodes of the functions the tree `structure`
/// was gathered from passes by name, in source order, each a call at its site ([`extract`]):
/// the final identifier of a whole expression path that is read ([`is_read`]: never a call's
/// head) and begins lowercase (`.map(Store::open)`), and a bare identifier passed as a call's
/// argument (`.map(entity_block)`) that begins lowercase, that [`excluded`] under `scope` does
/// not hold and that no binding in scope binds ([`bound`]); either one written with a turbofish
/// (`.map(Store::open::<u8>)`) sits where its `generic_function` does.
fn function_values<'t>(
    structure: &StructuralNodes<'t>,
    source: &[u8],
    scope: &Scope,
) -> Vec<tree_sitter::Node<'t>> {
    let argument = |node: tree_sitter::Node<'t>| {
        let name = node.utf8_text(source).ok()?;
        let free = !excluded(name, None, node, source, scope) && !bound(name, node, source, scope);
        free.then_some(node)
    };
    structure
        .references
        .iter()
        .filter_map(|&node| match node.kind() {
            "scoped_identifier" if is_whole_expression_path(node) && is_read(written(node)) => node
                .child_by_field_name("name")
                .filter(|leaf| begins(*leaf, source, char::is_ascii_lowercase)),
            "identifier"
                if written(node)
                    .parent()
                    .is_some_and(|p| p.kind() == "arguments")
                    && begins(node, source, char::is_ascii_lowercase) =>
            {
                argument(node)
            }
            _ => None,
        })
        .collect()
}

/// Whether a binding in scope at `node` binds `name`: one of [`bindings_at`], or of the
/// invocation a re-parsed `node` was read from ([`Scope::bindings`]).
fn bound(name: &str, node: tree_sitter::Node, source: &[u8], scope: &Scope) -> bool {
    scope
        .bindings
        .iter()
        .chain(&bindings_at(node, source))
        .any(|binding| binding == name)
}

/// The names the bindings in scope at `node` bind: THE BINDING WALK ([`bound_names`] over
/// [`RUST_PATTERN_BINDINGS`]) of the patterns of each construct enclosing `node` - a function's
/// or closure's parameters, a match arm's pattern but its guard, a `for` pattern, each `let` of
/// an `if`'s or `while`'s condition, a let chain's among them, that ends before `node` starts
/// when `node` is outside the `if`'s else (an else if's condition included), and each `let` of a
/// block that ends before `node` starts.
fn bindings_at<'t>(node: tree_sitter::Node<'t>, source: &[u8]) -> Vec<String> {
    let named = |of: Option<tree_sitter::Node<'t>>| {
        of.map(|of| {
            let mut cursor = of.walk();
            of.named_children(&mut cursor).collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let mut patterns = Vec::new();
    for ancestor in std::iter::successors(node.parent(), |n| n.parent()) {
        let field = |name| ancestor.child_by_field_name(name);
        match ancestor.kind() {
            "function_item" | "closure_expression" => patterns.extend(
                named(field("parameters"))
                    .into_iter()
                    .map(|p| p.child_by_field_name("pattern").unwrap_or(p)),
            ),
            "match_arm" => patterns.extend(
                named(field("pattern"))
                    .into_iter()
                    .filter(|p| !is_match_guard(*p)),
            ),
            "for_expression" => patterns.extend(field("pattern")),
            "if_expression" | "while_expression" => {
                let condition = field("condition");
                // A let binds from its own end to the `if`'s else, or to the construct's end.
                let scope_end =
                    field("alternative").map_or(ancestor.end_byte(), |e| e.start_byte());
                patterns.extend(
                    condition
                        .into_iter()
                        .chain(named(condition))
                        .filter(|c| {
                            c.kind() == "let_condition"
                                && (c.end_byte()..scope_end).contains(&node.start_byte())
                        })
                        .filter_map(|c| c.child_by_field_name("pattern")),
                );
            }
            // A `let` is the one statement of a block that holds a `pattern` field.
            "block" => patterns.extend(
                named(Some(ancestor))
                    .into_iter()
                    .filter(|s| s.end_byte() <= node.start_byte())
                    .filter_map(|s| s.child_by_field_name("pattern")),
            ),
            _ => {}
        }
    }
    let mut names = Vec::new();
    for pattern in patterns {
        bound_names(pattern, &RUST_PATTERN_BINDINGS, source, &mut names);
    }
    names.into_iter().map(|(_, name, _)| name).collect()
}

/// Whether the leaf `name`, read at `node` under a path whose root segment is `root_seg`, stages
/// no tagged reference, nor a function value passed by its bare name ([`function_values`]) (spec
/// 117): `Self`, a name of the standard library ([`std_named`]), a
/// generic or const generic parameter of an item enclosing `node` ([`names_enclosing_generic`]),
/// and the name a named format argument binds, read at its own position
/// ([`Scope::named_arguments`]). A variant's leaf is never tested: its qualifier and root alone
/// exclude it ([`variant_qualifier`]).
fn excluded(
    name: &str,
    root_seg: Option<&str>,
    node: tree_sitter::Node,
    source: &[u8],
    scope: &Scope,
) -> bool {
    name == "Self"
        || std_named(name, root_seg, scope)
        || names_enclosing_generic(name, node, source, scope)
        || scope.named_arguments.contains(&node.byte_range())
}

/// Whether `name`, under a path whose root segment is `root_seg`, names the standard library
/// (spec 117): a [`RUST_PRELUDE`] name, a leaf the file imports from the standard library
/// ([`Scope::std_imports`], an alias by its alias name), or a path rooted at the standard library
/// ([`is_std_root`]) or at such an imported leaf; the one test both [`excluded`] and
/// [`excluded_qualifier`] read.
fn std_named(name: &str, root_seg: Option<&str>, scope: &Scope) -> bool {
    let imported = |leaf: &str| scope.std_imports.iter().any(|bound| bound == leaf);
    RUST_PRELUDE.contains(&name)
        || imported(name)
        || root_seg.is_some_and(|r| is_std_root(r) || imported(r))
}

/// Whether `name` is a generic or const generic parameter of an item enclosing `node`: one of
/// [`enclosing_generics`], or of the invocation a re-parsed `node` was read from
/// ([`Scope::generics`]).
fn names_enclosing_generic(
    name: &str,
    node: tree_sitter::Node,
    source: &[u8],
    scope: &Scope,
) -> bool {
    scope.generics.iter().any(|generic| generic == name)
        || enclosing_generics(node, source).any(|generic| generic == name)
}

/// The names of the generic and const generic parameters of the items enclosing `node`, innermost
/// first: the `type_parameter`s and `const_parameter`s of each ancestor's `type_parameters`.
fn enclosing_generics<'a>(
    node: tree_sitter::Node<'a>,
    source: &'a [u8],
) -> impl Iterator<Item = &'a str> {
    std::iter::successors(node.parent(), |n| n.parent())
        .filter_map(|n| n.child_by_field_name("type_parameters"))
        .flat_map(move |params| {
            let mut cursor = params.walk();
            let names: Vec<&str> = params
                .named_children(&mut cursor)
                .filter_map(|p| p.child_by_field_name("name"))
                .filter_map(|n| n.utf8_text(source).ok())
                .collect();
            names
        })
}

/// RUST'S QUALIFIER (spec 117, RUST REFERENCES): the qualifier a Rust reference is written
/// with, read off the parent of `leaf`, its name node. A name written under a path - a scoped
/// path's or scoped type's, or a struct literal's or pattern's field under the struct's name
/// ([`qualifying_path`]) - is qualified, as a path, by the segment before it
/// ([`path_qualifier`]); a member's name whose receiver node is exactly `self` is qualified, as a
/// member access, by the type or trait `self` names there ([`self_qualifier`]). A qualifier
/// [`excluded`] holds - a generic parameter of an item enclosing `leaf`, or a `Self` or `self`
/// whose self type names the standard library - is none, an alias the file's `use` binds is
/// written as the name it imports ([`Scope::aliases`]), and every other name is unqualified: a
/// lowercase segment, a `crate`, `self` or `super` path, and any other receiver
/// (`self.inner.open()`). A re-parsed `leaf` reads `Self`, `self`, the enclosing generics and the
/// aliases through its invocation's `scope` too. A path whose qualifier names the standard
/// library never reaches here ([`excluded_qualifier`]).
fn rust_qualifier(leaf: tree_sitter::Node, source: &[u8], scope: &Scope) -> Option<Qualifier> {
    let parent = leaf.parent()?;
    let (name, path) = match parent.kind() {
        "field_expression"
            if parent
                .child_by_field_name("value")
                .is_some_and(|receiver| receiver.kind() == "self") =>
        {
            (self_qualifier(leaf, source, scope)?, false)
        }
        _ => (path_qualifier(qualifying_path(leaf)?, source, scope)?, true),
    };
    if excluded(&name, None, leaf, source, scope) {
        return None;
    }
    let name = scope
        .aliases
        .iter()
        .find(|(alias, _)| *alias == name)
        .map_or(name, |(_, imported)| imported.clone());
    Some(Qualifier { name, path })
}

/// A Rust reference staged at `leaf`, its name node: the qualifier it is written with
/// ([`rust_qualifier`]), or `None` when it stages nothing, the qualifier of the path it is written
/// under excluded ([`excluded_qualifier`]) - the one rule a tagged call, a tagged field, a
/// function value ([`function_values`]) and a variant ([`variant_qualifier`]) all stage by.
fn rust_staged(leaf: tree_sitter::Node, source: &[u8], scope: &Scope) -> Option<Option<Qualifier>> {
    (!excluded_qualifier(leaf, source, scope)).then(|| rust_qualifier(leaf, source, scope))
}

/// AN EXCLUDED QUALIFIER (spec 117, RUST REFERENCES): whether `leaf`, a reference's name node,
/// is written under a path ([`qualifying_path`]) that stages no mention - one whose qualifier as
/// written ([`qualifier_segment`], before any alias is read) names the standard library
/// ([`std_named`]) or whose root segment ([`root_segment`]) does or is a primitive type
/// ([`is_primitive`]), whatever the case of its other segments (`Vec::new`, `std::fs::read`,
/// `u32::from`, `Range { start, end }` under `use std::ops::Range`). A `Self` and an enclosing
/// generic parameter are no such qualifier: their reference stages, as [`rust_qualifier`]
/// qualifies it.
fn excluded_qualifier(leaf: tree_sitter::Node, source: &[u8], scope: &Scope) -> bool {
    let Some(path) = qualifying_path(leaf) else {
        return false;
    };
    let root = root_segment(path, source);
    let root = root.as_deref();
    root.is_some_and(is_primitive)
        || qualifier_segment(path)
            .and_then(|segment| segment.utf8_text(source).ok())
            .is_some_and(|written| std_named(written, root, scope))
}

/// The path the Rust name node `leaf` is written under, read off its parent: a scoped path's or
/// scoped type's `path` (`E` of `E::V` and of a struct literal's `E::V { f }`), and under a
/// struct literal's or pattern's field the struct's name (`T` of `T { f }`, `T { f: v }` and
/// `T { f: p }`), which stands before the field as a scoped path's does before its name; `None`
/// under any other parent. Its callers pass a reference's name, never a field's value or
/// pattern.
fn qualifying_path(leaf: tree_sitter::Node) -> Option<tree_sitter::Node> {
    let parent = leaf.parent()?;
    match parent.kind() {
        "scoped_identifier" | "scoped_type_identifier" => parent.child_by_field_name("path"),
        "field_initializer" | "shorthand_field_initializer" => {
            parent.parent()?.parent()?.child_by_field_name("name")
        }
        "field_pattern" => parent.parent()?.child_by_field_name("type"),
        _ => None,
    }
}

/// The qualifier a `path` a name is written under ([`qualifying_path`]) writes before it
/// ([`rust_qualifier`]): its segment ([`qualifier_segment`]) when that begins uppercase
/// (`Memo::<K>::new` and `a::Memo::<K>::new` give `Memo`, `Memo::<K>::Inner::<J>::new` gives
/// `Inner`, `<T as Tr>::f` gives `Tr`, `a::Opts { f }` gives `Opts`), and `Self` by the type or
/// trait it names there ([`self_qualifier`]); `None` for a lowercase segment, a `crate`, `self` or
/// `super` path and a bracketed type naming no trait (`<T>::f`).
fn path_qualifier(path: tree_sitter::Node, source: &[u8], scope: &Scope) -> Option<String> {
    let segment = qualifier_segment(path)?;
    match segment.utf8_text(source).ok()? {
        "Self" => self_qualifier(path, source, scope),
        text => begins(segment, source, char::is_ascii_uppercase).then(|| text.to_string()),
    }
}

/// The segment a `path` a name is written under ([`qualifying_path`]) writes last before it: its
/// final segment ([`final_identifier`]), a turbofish's generic type by its type's final segment or
/// a bare type name ([`base_type_identifier`]), a struct's name by its final segment, its
/// turbofish stripped, and a qualified-self path's trait; `None` for a `crate`, `self` or `super`
/// path and a bracketed type naming no trait.
fn qualifier_segment(path: tree_sitter::Node) -> Option<tree_sitter::Node> {
    match path.kind() {
        "generic_type" | "generic_type_with_turbofish" => {
            qualifier_segment(path.child_by_field_name("type")?)
        }
        "type_identifier" | "scoped_type_identifier" => base_type_identifier(path),
        "bracketed_type" => {
            base_type_identifier(path.named_child(0)?.child_by_field_name("alias")?)
        }
        _ => final_identifier(path),
    }
}

/// The type or trait `Self` and a `self` receiver name at `node`: the self type's identifier of
/// the innermost impl or trait enclosing `node` when that is an impl ([`impl_self_leaf`], its
/// generics, path and reference stripped), else that trait's name; outside every impl and
/// trait of `node`'s tree, the one its invocation's `scope` names ([`Scope::owner`], `None` in the
/// file's own read); `None` for a self type naming no single type (`impl Tr for [u8]`).
fn self_qualifier(node: tree_sitter::Node, source: &[u8], scope: &Scope) -> Option<String> {
    let Some(owner) = std::iter::successors(node.parent(), |n| n.parent())
        .find(|n| matches!(n.kind(), "impl_item" | "trait_item"))
    else {
        return scope.owner.clone();
    };
    let named = match owner.kind() {
        "impl_item" => impl_self_leaf(owner)?,
        _ => owner.child_by_field_name("name")?,
    };
    Some(named.utf8_text(source).ok()?.to_string())
}

/// The identifier an `impl_item`'s self type names ([`base_type_identifier`]: its generics, path
/// and reference stripped), `None` for one naming no single type (`impl Tr for [u8]`): the one
/// type its header's self row stages and a `Self` or `self` inside it is qualified by.
fn impl_self_leaf(block: tree_sitter::Node) -> Option<tree_sitter::Node> {
    base_type_identifier(block.child_by_field_name("type")?)
}

/// Whether `node`, an `identifier`, a whole `scoped_identifier` or the `generic_function` a
/// turbofish writes one in ([`function_values`]), is an expression READ (spec 117): outside every
/// pattern - but a match arm's guard, its `condition`, is read - a closure's parameters, a
/// lifetime and a label, and not under a parent field of [`NON_READ_FIELDS`] (a
/// `scoped_identifier`'s segments among them: a path is read whole).
fn is_read(node: tree_sitter::Node) -> bool {
    node.parent().is_some_and(|parent| {
        let field = field_of(node);
        let pattern = match parent.kind() {
            "match_pattern" => !is_match_guard(node),
            kind => {
                is_pattern_kind(kind) || matches!(kind, "closure_parameters" | "lifetime" | "label")
            }
        };
        !pattern && !field.is_some_and(|f| NON_READ_FIELDS.contains(&f))
    })
}

/// Whether `node` is a match arm's guard: its `match_pattern`'s `condition`, an expression read
/// and never a pattern.
fn is_match_guard(node: tree_sitter::Node) -> bool {
    node.parent().is_some_and(|p| p.kind() == "match_pattern")
        && field_of(node) == Some("condition")
}

/// THE CONST READ (spec 117): whether `node`, an `identifier` or a whole `scoped_identifier` whose
/// final identifier is `leaf`, reads a constant: it is read ([`is_read`]) or sits in a refutable
/// pattern ([`in_refutable_pattern`]), and `leaf` is spelled as one ([`is_const_spelled`]).
fn is_const_read(node: tree_sitter::Node, leaf: tree_sitter::Node, source: &[u8]) -> bool {
    (is_read(node) || in_refutable_pattern(node))
        && leaf.utf8_text(source).is_ok_and(is_const_spelled)
}

/// Whether `node`, an `identifier` or a whole `scoped_identifier` no expression reads
/// ([`is_read`]), is a pattern of its own in a REFUTABLE pattern (spec 117, CONST READ), where a
/// const-spelled name is a constant matched (`REF_KIND_TYPE =>`, `Some(ONE)`, `0..=TOP`) and never
/// a binding: a match arm's pattern, an `if let`'s or `while let`'s, or a let-else's, through any
/// patterns nesting it - a guard and a `let`'s value are read, so only a pattern climbs to them.
/// A tuple struct pattern's head (`C(D)` gives `C`), a `ref` or `mut` binding and the name a
/// `name @` binds are none, nor is any name of an irrefutable pattern: a parameter's, a plain
/// `let`'s, a `for`'s or a closure's.
fn in_refutable_pattern(node: tree_sitter::Node) -> bool {
    node.parent().is_some_and(|parent| match parent.kind() {
        "match_pattern" | "let_condition" => true,
        "let_declaration" => parent.child_by_field_name("alternative").is_some(),
        "tuple_struct_pattern" if field_of(node) == Some("type") => false,
        "ref_pattern" | "mut_pattern" => false,
        "captured_pattern" if parent.named_child(0) == Some(node) => false,
        kind => is_pattern_kind(kind) && in_refutable_pattern(parent),
    })
}

/// Whether `kind` is a pattern node's kind: the Rust grammar names each `*_pattern`.
fn is_pattern_kind(kind: &str) -> bool {
    kind.ends_with("_pattern")
}

/// Whether `node`, a `scoped_identifier`, is a WHOLE expression or pattern path: no prefix of a
/// longer path, no type position (a `scoped_type_identifier`'s or `generic_type`'s path) and no
/// macro's name.
fn is_whole_expression_path(node: tree_sitter::Node) -> bool {
    node.parent().is_some_and(|p| {
        !matches!(
            p.kind(),
            "scoped_identifier" | "scoped_type_identifier" | "generic_type" | "macro_invocation"
        )
    })
}

/// Where the Rust path `node` is written: the `generic_function` a turbofish writes it in
/// (`Hop::Frontier::<u8>`), else `node` itself.
fn written(node: tree_sitter::Node) -> tree_sitter::Node {
    node.parent()
        .filter(|p| p.kind() == "generic_function")
        .unwrap_or(node)
}

/// Whether `node`, a whole `scoped_identifier`, is a call's head (`Hop::Frontier(cs)`), written
/// with a turbofish or without ([`written`]).
fn is_call_head(node: tree_sitter::Node) -> bool {
    field_of(written(node)) == Some(CALL_HEAD_FIELD)
}

/// THE RUST VARIANT RULE (spec 117, RUST REFERENCES): the qualifier a variant's name `leaf` is
/// written with, `None` when `leaf` names no variant. A variant's name begins uppercase and holds
/// a lowercase letter ([`is_variant_spelled`]: `AlreadyCurrent`, never `IO`), and the path it is
/// written under has a qualifier ([`rust_staged`]): an uppercase segment or a `Self`, as
/// [`path_qualifier`] writes it, whose path no [`excluded_qualifier`] holds. A lowercase,
/// `crate`, `self` or `super` segment, a generic parameter and a qualifier naming the standard
/// library give none, whatever `leaf` itself names (`Located::None` gives `Located`).
fn variant_qualifier(leaf: tree_sitter::Node, source: &[u8], scope: &Scope) -> Option<Qualifier> {
    if !is_variant_spelled(leaf, source) {
        return None;
    }
    rust_staged(leaf, source, scope).flatten()
}

/// The qualifier of the variant the scoped name `name` (a `scoped_type_identifier` or
/// `scoped_identifier`) stages as a struct literal's or pattern's name ([`is_literal_name`]),
/// its leaf read by [`variant_qualifier`]; `None` for a name that is no literal's or names no
/// variant. A literal's variant row stands in place of its path's type row.
fn literal_variant(name: tree_sitter::Node, source: &[u8], scope: &Scope) -> Option<Qualifier> {
    if !is_literal_name(name) {
        return None;
    }
    variant_qualifier(name.child_by_field_name("name")?, source, scope)
}

/// Whether the Rust path `name` names a struct literal or pattern, written with a turbofish
/// (`Kind::Many::<u8> { n }`) or without.
fn is_literal_name(name: tree_sitter::Node) -> bool {
    name.parent()
        .filter(|p| p.kind() == "generic_type_with_turbofish")
        .unwrap_or(name)
        .parent()
        .is_some_and(|q| matches!(q.kind(), "struct_expression" | "struct_pattern"))
}

/// The field of its parent `node` sits under, `None` for an unnamed child.
fn field_of(node: tree_sitter::Node) -> Option<&'static str> {
    let parent = node.parent()?;
    let mut cursor = parent.walk();
    let index = parent.children(&mut cursor).position(|c| c == node)?;
    parent.field_name_for_child(index as u32)
}

/// Whether `text` is spelled as a Rust constant, `^[A-Z][A-Z0-9_]*$` (the
/// `non_upper_case_globals` naming, the one per-file fact telling a const from a local).
fn is_const_spelled(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_uppercase())
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Whether `node`'s text is spelled as a Rust enum variant: it begins uppercase ([`begins`]) and
/// holds an ASCII lowercase letter, as a variant's CamelCase name does and a const's
/// SCREAMING_CASE name ([`is_const_spelled`]) never does.
fn is_variant_spelled(node: tree_sitter::Node, source: &[u8]) -> bool {
    begins(node, source, char::is_ascii_uppercase)
        && node
            .utf8_text(source)
            .is_ok_and(|t| t.chars().any(|c| c.is_ascii_lowercase()))
}

/// Whether `node`'s text begins with a character of the case `case` tests: ASCII uppercase, the
/// `non_camel_case_types` naming a type path segment carries, or ASCII lowercase, the
/// `non_snake_case` naming a function carries.
fn begins(node: tree_sitter::Node, source: &[u8], case: fn(&char) -> bool) -> bool {
    node.utf8_text(source)
        .is_ok_and(|t| t.starts_with(|c: char| case(&c)))
}

/// The final segment of a Rust path node: an `identifier` itself, a `scoped_identifier`'s
/// `name`, a `generic_type`'s type's; `None` for a `crate`, `self` or `super` path and for any
/// other node, a bare type name (`type_identifier`, which [`base_type_identifier`] reads) among
/// them.
fn final_identifier(path: tree_sitter::Node) -> Option<tree_sitter::Node> {
    match path.kind() {
        "identifier" => Some(path),
        "scoped_identifier" => path.child_by_field_name("name"),
        "generic_type" => final_identifier(path.child_by_field_name("type")?),
        _ => None,
    }
}

/// The text of a Rust path node's ROOT segment - its first: an `identifier`, a `type_identifier`,
/// `crate`, `self` or `super` itself, a scoped path's or scoped type's `path` followed down, a
/// `generic_type`'s or turbofish's type's; a scoped path with no `path` (`::name`) roots at its
/// name.
fn root_segment(path: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let mut cur = path;
    loop {
        cur = match cur.kind() {
            "scoped_identifier" | "scoped_type_identifier" => cur
                .child_by_field_name("path")
                .or_else(|| cur.child_by_field_name("name"))?,
            "generic_type" | "generic_type_with_turbofish" => cur.child_by_field_name("type")?,
            _ => return Some(cur.utf8_text(source).ok()?.to_string()),
        };
    }
}

/// The root segment ([`root_segment`]) of the path whose final segment is the Rust type name
/// `leaf`, `None` for an unqualified one: the `path` of the `scoped_type_identifier` it names.
fn type_root(leaf: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let scoped = leaf
        .parent()
        .filter(|p| p.kind() == "scoped_type_identifier")?;
    root_segment(scoped.child_by_field_name("path")?, source)
}

/// THE USE RULE (spec 117): each imported leaf of the `use_declaration` `decl`, in source order -
/// a path's final identifier, the name an alias renames (bound by the alias), and the module
/// before a `self` leaf, unless that module is `crate`, `super` or `self`; a glob imports none.
/// Each carries the root segment of its whole path.
fn use_leaves<'t>(decl: tree_sitter::Node<'t>, source: &[u8]) -> Vec<UseLeaf<'t>> {
    let mut out = Vec::new();
    if let Some(argument) = decl.child_by_field_name("argument") {
        collect_use_leaves(argument, None, None, source, &mut out);
    }
    out
}

/// [`use_leaves`]' walk over one use tree `node` under the list prefix ending in `prefix_last`,
/// the whole path rooted at `root` once a prefix gave it one.
fn collect_use_leaves<'t>(
    node: tree_sitter::Node<'t>,
    prefix_last: Option<tree_sitter::Node<'t>>,
    root: Option<String>,
    source: &[u8],
    out: &mut Vec<UseLeaf<'t>>,
) {
    let text = |n: tree_sitter::Node| n.utf8_text(source).ok().map(str::to_string);
    let mut leaf =
        |name_node: tree_sitter::Node<'t>, bound: Option<String>, root: Option<String>| {
            if let Some(name) = text(name_node) {
                out.push(UseLeaf {
                    bound: bound.unwrap_or(name),
                    node: name_node,
                    root,
                });
            }
        };
    match node.kind() {
        "identifier" => {
            let root = root.or_else(|| text(node));
            leaf(node, None, root)
        }
        "scoped_identifier" => {
            let root = root.or_else(|| root_segment(node, source));
            if let Some(name) = node
                .child_by_field_name("name")
                .filter(|n| n.kind() == "identifier")
            {
                leaf(name, None, root)
            }
        }
        "use_as_clause" => {
            let Some(path) = node.child_by_field_name("path") else {
                return;
            };
            let root = root.or_else(|| root_segment(path, source));
            let bound = node.child_by_field_name("alias").and_then(text);
            match path.kind() {
                "self" => {
                    if let Some(module) = prefix_last.filter(|n| n.kind() == "identifier") {
                        leaf(module, bound, root)
                    }
                }
                _ => {
                    if let Some(name) = final_identifier(path) {
                        leaf(name, bound, root)
                    }
                }
            }
        }
        "self" => {
            if let Some(module) = prefix_last.filter(|n| n.kind() == "identifier") {
                leaf(module, None, root)
            }
        }
        "scoped_use_list" => {
            let path = node.child_by_field_name("path");
            let root = root.or_else(|| path.and_then(|p| root_segment(p, source)));
            let last = path.and_then(final_identifier);
            if let Some(list) = node.child_by_field_name("list") {
                let mut cursor = list.walk();
                let items: Vec<_> = list.named_children(&mut cursor).collect();
                for item in items {
                    collect_use_leaves(item, last, root.clone(), source, out);
                }
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            let items: Vec<_> = node.named_children(&mut cursor).collect();
            for item in items {
                collect_use_leaves(item, prefix_last, root.clone(), source, out);
            }
        }
        _ => {}
    }
}

/// Rust's TUPLE FIELDS (spec 116): every field of every tuple struct and tuple variant under
/// `root`, in source order, as its byte range, its leaf and its 1-based line. The grammar gives
/// a tuple field no node of its own (an `ordered_field_declaration_list` holds each field's
/// attributes, visibility and type as siblings), so a field is read off its type node, whose
/// range and line it takes, and its leaf is its index among the list's types, from `0`.
fn tuple_fields(root: tree_sitter::Node) -> Vec<ReadOff> {
    let mut out = Vec::new();
    for list in nodes_of_kind(root, "ordered_field_declaration_list") {
        let mut cursor = list.walk();
        for (index, ty) in list.children_by_field_name("type", &mut cursor).enumerate() {
            out.push((
                ty.byte_range(),
                index.to_string(),
                ty.start_position().row as u32 + 1,
            ));
        }
    }
    out
}

/// Go's EMBEDDED FIELDS (spec 116): every `field_declaration` under `root` that holds no
/// `name`, in source order, as its byte range, its leaf and its 1-based line. Its leaf is the
/// name Go gives it, its type's base identifier ([`base_type_identifier`]); the upstream query
/// tags that identifier a type reference, which the field's range then encloses. A pointer
/// embed (`*T`) holds its `T` as the `type` child itself.
fn embedded_fields(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    nodes_of_kind(root, "field_declaration")
        .into_iter()
        .filter(|field| field.child_by_field_name("name").is_none())
        .filter_map(|field| {
            let leaf = base_type_identifier(field.child_by_field_name("type")?)?;
            read_off(field, leaf, source)
        })
        .collect()
}

/// The definitions a grammar names by a field its query cannot tag (spec 116): every node of
/// the grammar kind `kind` under `root` holding the field `field`, in source order, as its byte
/// range, its leaf, that field's text, and its 1-based line. Go's TYPE ALIASES are every
/// `type_alias` (`type A = B`) by its `name`, which the upstream query tags a type reference
/// the alias's range then encloses; C#'s OPERATORS are every `operator_declaration` by its
/// `operator`, the token (`+`) the grammar gives it in place of a name node.
fn named_by_field(root: tree_sitter::Node, source: &[u8], kind: &str, field: &str) -> Vec<ReadOff> {
    nodes_of_kind(root, kind)
        .into_iter()
        .filter_map(|node| read_off(node, node.child_by_field_name(field)?, source))
        .collect()
}

/// C#'s CONVERSION OPERATORS (spec 116): every `conversion_operator_declaration` under `root`,
/// in source order, as its byte range, its leaf and its 1-based line. Its leaf is its header
/// from `implicit` or `explicit` through its target type, as written with its whitespace
/// collapsed (`implicit operator int`).
fn conversion_operators(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    nodes_of_kind(root, "conversion_operator_declaration")
        .into_iter()
        .filter_map(|op| {
            let mut cursor = op.walk();
            let from = op
                .children(&mut cursor)
                .find(|c| matches!(c.kind(), "implicit" | "explicit"))?;
            let to = op.child_by_field_name("type")?;
            let header = std::str::from_utf8(source.get(from.start_byte()..to.end_byte())?).ok()?;
            Some((
                op.byte_range(),
                normalize_ws(header),
                op.start_position().row as u32 + 1,
            ))
        })
        .collect()
}

/// C#'s INDEXERS (spec 116): every `indexer_declaration` under `root`, in source order, as its
/// byte range, its leaf and its 1-based line. The grammar gives an indexer no name node; its
/// leaf is its `this` token.
fn indexers(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    nodes_of_kind(root, "indexer_declaration")
        .into_iter()
        .filter_map(|indexer| {
            let mut cursor = indexer.walk();
            let this = indexer.children(&mut cursor).find(|c| c.kind() == "this")?;
            read_off(indexer, this, source)
        })
        .collect()
}

/// JS's CLASS FIELDS (spec 116): every `field_definition` under `root`, in source order, as its
/// byte range, its leaf and its 1-based line. The grammar names a field by its `property`, read
/// as a member's name is ([`member_read_off`]); TS's class field, a `public_field_definition`
/// named by its `name`, is tagged by the TS query instead. A function-valued field lowers to a
/// method as a tagged one does ([`is_function_valued`]).
fn class_fields(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    nodes_of_kind(root, "field_definition")
        .into_iter()
        .filter_map(|field| member_read_off(field, field.child_by_field_name("property")?, source))
        .collect()
}

/// TS's VALUELESS ENUM MEMBERS (spec 116): every name an `enum_body` under `root` holds as its
/// own `name` (`enum E { A, "b-c" }`), in source order, as its byte range, its leaf and its
/// 1-based line, each read as a member's name is ([`member_read_off`]) and spanning its name
/// alone. A member with a value is an `enum_assignment`, which the TS query tags.
fn enum_members(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    let mut out = Vec::new();
    for body in nodes_of_kind(root, "enum_body") {
        let mut cursor = body.walk();
        for name in body.children_by_field_name("name", &mut cursor) {
            out.extend(member_read_off(name, name, source));
        }
    }
    out
}

/// The [`ReadOff`] of the JS or TS member `node` named by `name`, its leaf read as a tagged
/// member's is ([`def_leaf`]): a string name's text between its quotes, a private name with
/// its `#`, a numeric one as written; `None` for a computed name (`[k]`), which names nothing
/// statically.
fn member_read_off(
    node: tree_sitter::Node,
    name: tree_sitter::Node,
    source: &[u8],
) -> Option<ReadOff> {
    if name.kind() == "computed_property_name" {
        return None;
    }
    let (range, text, line) = read_off(node, name, source)?;
    Some((range, def_leaf(Some(name), &text), line))
}

/// What a destructuring pattern node binds in THE BINDING WALK (spec 116): the node itself, a
/// bare identifier; each of its named children, a nested or a rest pattern; or the one child in
/// a field, a rename's `value` or a default's `left`. A node kind a grammar's table does not list
/// binds nothing.
enum Binds {
    Itself,
    Children,
    Field(&'static str),
}

/// The JS and TS pattern node kinds and what each binds: `{a}`'s shorthand and a bare
/// identifier bind themselves; an object, an array and a rest (`...r`) pattern are walked down;
/// a rename (`{a: b}`) binds its value and a default (`{a = 1}`, `[x = 1]`) its left. An array
/// hole has no node, and a member or subscript target is unlisted, so each binds nothing.
const JS_PATTERN_BINDINGS: [(&str, Binds); 8] = [
    ("identifier", Binds::Itself),
    ("shorthand_property_identifier_pattern", Binds::Itself),
    ("object_pattern", Binds::Children),
    ("array_pattern", Binds::Children),
    ("rest_pattern", Binds::Children),
    ("pair_pattern", Binds::Field("value")),
    ("assignment_pattern", Binds::Field("left")),
    ("object_assignment_pattern", Binds::Field("left")),
];

/// The Rust pattern node kinds and what each binds (spec 117, RUST STAGES FUNCTION VALUES): a
/// bare identifier and a struct pattern's shorthand (`S { a }`) bind themselves; every other
/// pattern holding patterns is walked down. A field pattern's name (`S { a: b }`), a struct
/// pattern's type and a range pattern are unlisted kinds and bind nothing. A tuple struct
/// pattern's type is walked with it, so a bare one binds its own name (`Some` of `Some(x)`): a
/// type's name, uppercase by the `non_camel_case_types` naming, never one [`function_values`]
/// asks [`bound`] after, each of those beginning lowercase.
const RUST_PATTERN_BINDINGS: [(&str, Binds); 12] = [
    ("identifier", Binds::Itself),
    ("shorthand_field_identifier", Binds::Itself),
    ("tuple_pattern", Binds::Children),
    ("slice_pattern", Binds::Children),
    ("tuple_struct_pattern", Binds::Children),
    ("struct_pattern", Binds::Children),
    ("field_pattern", Binds::Children),
    ("ref_pattern", Binds::Children),
    ("mut_pattern", Binds::Children),
    ("reference_pattern", Binds::Children),
    ("captured_pattern", Binds::Children),
    ("or_pattern", Binds::Children),
];

/// THE BINDING WALK (spec 116): every bare identifier `pattern` binds under `table`, a
/// grammar's pattern node kinds, pushed onto `out` in source order as its own range, its text
/// and its 1-based line.
fn bound_names(
    pattern: tree_sitter::Node,
    table: &[(&str, Binds)],
    source: &[u8],
    out: &mut Vec<ReadOff>,
) {
    match table.iter().find(|(kind, _)| *kind == pattern.kind()) {
        Some((_, Binds::Itself)) => out.extend(read_off(pattern, pattern, source)),
        Some((_, Binds::Children)) => {
            let mut cursor = pattern.walk();
            let children: Vec<_> = pattern.named_children(&mut cursor).collect();
            for child in children {
                bound_names(child, table, source, out);
            }
        }
        Some((_, Binds::Field(field))) => {
            if let Some(child) = pattern.child_by_field_name(field) {
                bound_names(child, table, source, out);
            }
        }
        None => {}
    }
}

/// JS's and TS's DESTRUCTURED BINDINGS (spec 116), the binding walk's seeds: the name of every
/// `variable_declarator` named by a pattern rather than an identifier (`const {a, b: c} = o`,
/// `const [x] = f()`), and the `left` of every `for_in_statement` that declares (`for (const k of
/// m)`, a `const`, `let` or `var` `kind`), each walked by [`bound_names`] over
/// [`JS_PATTERN_BINDINGS`]. A loop with no `kind` assigns existing names and binds nothing.
fn js_bindings(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    let declared = nodes_of_kind(root, "variable_declarator")
        .into_iter()
        .filter_map(|declarator| declarator.child_by_field_name("name"))
        .filter(|name| name.kind() != "identifier");
    let looped = nodes_of_kind(root, "for_in_statement")
        .into_iter()
        .filter(|for_in| for_in.child_by_field_name("kind").is_some())
        .filter_map(|for_in| for_in.child_by_field_name("left"));
    let mut out = Vec::new();
    for seed in declared.chain(looped) {
        bound_names(seed, &JS_PATTERN_BINDINGS, source, &mut out);
    }
    out
}

/// The Python pattern node kinds and what each binds: a bare identifier binds itself; a tuple
/// (`a, b`), a parenthesized tuple (`(a, b)`), a list (`[c, d]`) and a starred (`*d`) pattern
/// are walked down. An attribute and a subscript target (`self.x`, `d[k]`) are unlisted, so
/// each binds nothing.
const PY_PATTERN_BINDINGS: [(&str, Binds); 5] = [
    ("identifier", Binds::Itself),
    ("pattern_list", Binds::Children),
    ("tuple_pattern", Binds::Children),
    ("list_pattern", Binds::Children),
    ("list_splat_pattern", Binds::Children),
];

/// Python's ASSIGNED NAMES (spec 116) in `scope`, the module or a class body, read off every
/// assignment that is a direct statement of it. An assignment of ONE target ([`single_target`])
/// names one definition spanning the whole assignment, its value included, so a call in that
/// value takes it as caller: with `tagged` true (the module) the Python query tags it a constant
/// and it is skipped here, and with `tagged` false (a class body) it is read off here with the
/// same range. Every other assignment seeds the binding walk: its targets, a chained
/// assignment's (`x = y = f()`) each one, followed down its `right` while that is an
/// assignment, so the far-right value never binds, are each walked by [`bound_names`] over
/// [`PY_PATTERN_BINDINGS`], each bound name spanning its own identifier alone.
fn assigned_names(scope: tree_sitter::Node, source: &[u8], tagged: bool) -> Vec<ReadOff> {
    let mut out = Vec::new();
    let mut cursor = scope.walk();
    let statements: Vec<_> = scope
        .named_children(&mut cursor)
        .filter(|statement| statement.kind() == "expression_statement")
        .collect();
    for statement in statements {
        let mut cursor = statement.walk();
        let assignments: Vec<_> = statement
            .named_children(&mut cursor)
            .filter(|child| child.kind() == "assignment")
            .collect();
        for assignment in assignments {
            if let Some(target) = single_target(assignment) {
                if !tagged {
                    out.extend(read_off(assignment, target, source));
                }
                continue;
            }
            let mut link = Some(assignment);
            while let Some(current) = link {
                if let Some(target) = current.child_by_field_name("left") {
                    bound_names(target, &PY_PATTERN_BINDINGS, source, &mut out);
                }
                link = current
                    .child_by_field_name("right")
                    .filter(|right| right.kind() == "assignment");
            }
        }
    }
    out
}

/// The one target of the Python `assignment` when it has one: its `left` when that is an
/// identifier and its value is absent (`w: int`) or no assignment (`z = 1`), the shape the
/// Python query tags a constant at module level; `None` for a pattern or a chained target.
fn single_target(assignment: tree_sitter::Node) -> Option<tree_sitter::Node> {
    assignment
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")
        .filter(|_| {
            assignment
                .child_by_field_name("right")
                .is_none_or(|right| right.kind() != "assignment")
        })
}

/// Python's CLASS-BODY NAMES (spec 116): the names every assignment directly in a class body
/// under `root` makes ([`assigned_names`]), a nested class's and a decorated one's included,
/// in source order: an assignment of one target its field over the whole assignment, a pattern's
/// or a chain's each bound name over its own identifier. The Python query tags none of them.
fn class_body_names(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    nodes_of_kind(root, "class_definition")
        .into_iter()
        .filter_map(|class| class.child_by_field_name("body"))
        .flat_map(|body| assigned_names(body, source, false))
        .collect()
}

/// Python's TYPE ALIASES (spec 116): every `type_alias_statement` under `root`, in source
/// order, as its byte range, its leaf and its 1-based line. Its leaf is the identifier its
/// `left` type holds, directly (`type Y = int`) or as a generic type's (`type X[T] = int` gives
/// `X`).
fn type_aliases(root: tree_sitter::Node, source: &[u8]) -> Vec<ReadOff> {
    nodes_of_kind(root, "type_alias_statement")
        .into_iter()
        .filter_map(|alias| {
            let named = alias.child_by_field_name("left")?.named_child(0)?;
            let leaf = match named.kind() {
                "generic_type" => named.named_child(0)?,
                _ => named,
            };
            read_off(alias, leaf, source)
        })
        .collect()
}

/// A definition read off the parsed tree: its byte range, its leaf and its 1-based line.
type ReadOff = (std::ops::Range<usize>, String, u32);

/// The [`ReadOff`] of the definition `node` named by the text of `leaf`; `None` when that text
/// is no UTF-8.
fn read_off(node: tree_sitter::Node, leaf: tree_sitter::Node, source: &[u8]) -> Option<ReadOff> {
    Some((
        node.byte_range(),
        leaf.utf8_text(source).ok()?.to_string(),
        node.start_position().row as u32 + 1,
    ))
}

/// Every node of the grammar kind `kind` anywhere under `root`, `root` included, in source
/// order.
fn nodes_of_kind<'t>(root: tree_sitter::Node<'t>, kind: &str) -> Vec<tree_sitter::Node<'t>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == kind {
            out.push(node);
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    out
}

/// The [`ImplBlock`] for one `impl_item` node, or `None` when its self type cannot be read (a
/// syntax-error recovery shape).
fn impl_block(node: tree_sitter::Node, source: &[u8]) -> Option<ImplBlock> {
    let (self_type, trait_name) = impl_halves(node, source)?;
    let name = match trait_name {
        Some(t) => format!("impl {t} for {self_type}"),
        None => format!("impl {self_type}"),
    };
    Some(ImplBlock {
        name,
        range: node.byte_range(),
        line: node.start_position().row as u32 + 1,
    })
}

/// The two halves of the `impl_item` `node`'s header, each as written with its whitespace
/// collapsed ([`collapsed`]): its self type and, for a trait impl, its trait; `None` when its
/// self type, or the trait it names, cannot be read (a syntax-error recovery shape).
fn impl_halves(node: tree_sitter::Node, source: &[u8]) -> Option<(String, Option<String>)> {
    let self_type = collapsed(node.child_by_field_name("type")?, source)?;
    let trait_name = match node.child_by_field_name("trait") {
        Some(t) => Some(collapsed(t, source)?),
        None => None,
    };
    Some((self_type, trait_name))
}

/// The source text of `node` with each whitespace run one space and its ends trimmed
/// ([`normalize_ws`]); `None` when that text is no UTF-8.
fn collapsed(node: tree_sitter::Node, source: &[u8]) -> Option<String> {
    Some(normalize_ws(node.utf8_text(source).ok()?))
}

/// THE PATH PASS (spec 119, IDS FOLLOW THE LANGUAGE'S PATH): each definition's id path in its
/// file, index-aligned with `def_ranges`, the ranges THE NAME FILTER leaves, so a definition it
/// drops (`const _: () = { .. }`) contributes nothing and what it held takes the next container.
/// A definition's container is the innermost definition whose range STRICTLY holds its own
/// ([`container_of`]), a range two definitions share holding nothing (Go's `const a, b = f(), g()`
/// makes siblings, and what both hold is their sibling), and a C# file-scoped namespace, whose
/// node holds only its name, holds every declaration after it. Its path is the container's
/// prefix, `::`, its leaf, `.` before a `Field` or `Property` leaf; at file level, its leaf. A
/// container's prefix is its own path, but that an impl gives its self type, or `<T as Trait>`,
/// in place of its header ([`impl_halves`]), so `impl T { fn new() }` gives `impl T` and
/// `T::new`. Two definitions take a path of their own: a Go method is `<receiver base
/// type>::<name>` ([`go_receiver`]), and a JS or TS named function, generator or class value
/// whose name is the leaf of the declarator, assignment, pair or class field holding it
/// ([`is_named_value`]) takes that container's path (`const f = function f() {}` is `f`).
///
/// Beside each path it answers the definition's PARENT (spec 119, CONTAINS IS STRUCTURE), the
/// path its `CONTAINS` comes from: its container's path, but that a named value takes its
/// container's parent, being one definition with it, and a Go method the path of its receiver
/// base type when a definition of the file sits there; `None` at file level.
///
/// Each definition's node is read off the tree it was found in, `roots` holding one per
/// definition; every range is the file's, so a definition re-parsed from a macro's token tree
/// (spec 117, MACRO TOKEN TREES) takes its container from the file's definitions around it.
fn def_paths(
    roots: &[tree_sitter::Node],
    source: &[u8],
    def_ranges: &[(std::ops::Range<usize>, String, Kind)],
) -> Vec<(String, Option<String>)> {
    let nodes: Vec<_> = def_ranges
        .iter()
        .zip(roots)
        .map(|((range, _, _), &root)| {
            outermost_node(root, range).filter(|n| n.byte_range() == *range)
        })
        .collect();
    let spans: Vec<_> = def_ranges
        .iter()
        .zip(&nodes)
        .map(|((range, _, _), node)| match node {
            Some(n) if n.kind() == "file_scoped_namespace_declaration" => range.start..source.len(),
            _ => range.clone(),
        })
        .collect();
    let containers: Vec<_> = (0..spans.len()).map(|i| container_of(&spans, i)).collect();
    // A container's span strictly holds what it contains, so the longest spans are resolved first.
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(spans[i].len()));
    let receivers: Vec<_> = nodes
        .iter()
        .map(|node| node.and_then(|n| go_receiver(n, source)))
        .collect();
    let mut paths = vec![String::new(); def_ranges.len()];
    let mut prefixes = vec![String::new(); def_ranges.len()];
    let mut parents: Vec<Option<String>> = vec![None; def_ranges.len()];
    for i in order {
        let (_, leaf, kind) = &def_ranges[i];
        let under = |prefix: Option<&str>, sep: &str, leaf: &str| match prefix {
            Some(prefix) => format!("{prefix}{sep}{leaf}"),
            None => leaf.to_string(),
        };
        let prefix = containers[i].map(|c| prefixes[c].as_str());
        let sep = if matches!(kind, Kind::Field | Kind::Property) {
            "."
        } else {
            "::"
        };
        let path = match (nodes[i], containers[i]) {
            (Some(n), Some(c)) if is_named_value(n, leaf, &def_ranges[c].1) => {
                parents[i] = parents[c].clone();
                paths[c].clone()
            }
            _ => {
                parents[i] = containers[i].map(|c| paths[c].clone());
                match &receivers[i] {
                    Some(receiver) => format!("{receiver}::{leaf}"),
                    None => under(prefix, sep, leaf),
                }
            }
        };
        let prefix_out = match nodes[i]
            .filter(|n| n.kind() == "impl_item")
            .and_then(|n| impl_halves(n, source))
        {
            Some((self_type, Some(t))) => under(prefix, "::", &format!("<{self_type} as {t}>")),
            Some((self_type, None)) => under(prefix, "::", &self_type),
            None => path.clone(),
        };
        paths[i] = path;
        prefixes[i] = prefix_out;
    }
    // A Go method's parent is the definition at its receiver type's path, which only a file-level
    // definition's path can equal, once every path is known; else the file.
    for (parent, receiver) in parents.iter_mut().zip(receivers) {
        if let Some(receiver) = receiver {
            *parent = paths.contains(&receiver).then_some(receiver);
        }
    }
    paths.into_iter().zip(parents).collect()
}

/// The index of the definition whose span STRICTLY holds span `i` of `spans` most narrowly - the
/// innermost container, a span equal to `i`'s never one - among the spans exactly one definition
/// has, a span two equal-range siblings share holding nothing; `None` at file level.
fn container_of(spans: &[std::ops::Range<usize>], i: usize) -> Option<usize> {
    let inner = &spans[i];
    spans
        .iter()
        .enumerate()
        .filter(|(_, span)| strictly_within(inner, span))
        .filter(|(_, span)| spans.iter().filter(|other| other == span).count() == 1)
        .min_by_key(|(_, span)| span.len())
        .map(|(j, _)| j)
}

/// Whether `node`, a definition named `leaf`, is a NAMED VALUE (spec 119): a JS or TS
/// `function_expression`, `generator_function` or `class` (node types no other registered grammar
/// has) that is the value of a declarator, an assignment, a pair or a class field whose
/// definition, its container, is named `leaf` too (`container_leaf`), so the two are one
/// definition at the container's path.
fn is_named_value(node: tree_sitter::Node, leaf: &str, container_leaf: &str) -> bool {
    matches!(
        node.kind(),
        "function_expression" | "generator_function" | "class"
    ) && node.parent().is_some_and(|p| {
        matches!(
            p.kind(),
            "variable_declarator"
                | "assignment_expression"
                | "pair"
                | "field_definition"
                | "public_field_definition"
        )
    }) && leaf == container_leaf
}

/// The receiver base type of `node` when it holds a `receiver`, which only a Go
/// `method_declaration` does among the registered grammars: the type of its receiver's parameter
/// by its base identifier ([`base_type_identifier`]), pointer, package qualifier and type
/// arguments stripped (`(r *pkg.T[K])` gives `T`); `None` for any other node, or a receiver naming
/// no single type.
fn go_receiver(node: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let receiver = node.child_by_field_name("receiver")?;
    let mut cursor = receiver.walk();
    let parameter = receiver
        .named_children(&mut cursor)
        .find(|c| c.kind() == "parameter_declaration")?;
    let base = base_type_identifier(parameter.child_by_field_name("type")?)?;
    Some(base.utf8_text(source).ok()?.to_string())
}

/// The identifier a type names, through its path (`a::b::T` -> `T`, Go's `pkg.T` -> `T`),
/// generic arguments (`T<U>` -> `T`, Go's `T[U]` -> `T`) and reference or pointer (`&T` -> `T`,
/// Go's `*T` -> `T`, whose grammar holds its pointee as its one named child, under no field);
/// `None` for a shape that names no single type (a tuple, a slice, a function type).
fn base_type_identifier(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    let mut cur = node;
    loop {
        cur = match cur.kind() {
            "type_identifier" => return Some(cur),
            "scoped_type_identifier" | "qualified_type" => cur.child_by_field_name("name")?,
            "generic_type" | "reference_type" => cur.child_by_field_name("type")?,
            "pointer_type" => cur
                .child_by_field_name("type")
                .or_else(|| cur.named_child(0))?,
            _ => return None,
        };
    }
}

/// Whether `node` (a definition such as a `mod_item`, `function_item`, `impl_item`, ...) is
/// self-attributed test THROUGH ITS OWN BODY: Rust's `#![..]` inner-attribute form governs the
/// item whose body it opens, not a sibling item - `mod tests { #![cfg(test)] fn helper() {} }`
/// parses `#![cfg(test)]` as the FIRST named child of the `mod`'s own `declaration_list`, never as
/// a sibling of the `mod_item` node itself, so [`preceded_by_test_attribute`]'s sibling walk (which
/// only ever looks at what comes BEFORE `node`) can never see it. Reads `node`'s `body` field
/// (present on every item kind that can carry inner attributes - `mod_item`, `function_item`,
/// `impl_item`, `trait_item`, ...; absent, hence always `false`, on a leafy definition kind such as
/// a `const_item` that has no body to open one in) and walks forward from its first named child
/// ([`opens_with_inner_test_attribute`], the file root's read too) via the SAME
/// [`scan_attribute_stack`] the sibling-before case uses, so a doc comment or a stacked
/// `#![allow(..)]` ahead of the real `#![cfg(test)]` never hides it either.
///
/// It counts INNER attributes only (spec 116): an OUTER `#[cfg(test)]` a body opens with governs
/// the member, variant, method, statement or item after it, never the body's owner, so
/// `struct S { #[cfg(test)] probe: u32, real: u32 }` keeps `S` and `real` production and only
/// `probe`, by its own sibling walk, is test code.
fn leading_inner_test_attribute(node: tree_sitter::Node, source: &[u8]) -> bool {
    let Some(body) = node.child_by_field_name("body") else {
        return false;
    };
    opens_with_inner_test_attribute(body.named_child(0), source)
}

/// Whether the leading attribute stack read forward from `first`, a body's or the file root's
/// first named child, holds an INNER attribute naming `test` (`#![cfg(test)]`); an outer
/// `#[cfg(test)]` there governs the item after it, never the body or the file. The one inner-only
/// count [`leading_inner_test_attribute`] reads at a definition's body and [`test_regions`] at
/// the root.
fn opens_with_inner_test_attribute(first: Option<tree_sitter::Node>, source: &[u8]) -> bool {
    scan_attribute_stack(
        source,
        first,
        |n| n.next_named_sibling(),
        |item, s| {
            (item.kind() == "inner_attribute_item" && attribute_item_names_test(item, s))
                .then_some(())
        },
    )
    .is_some()
}

/// Whether `node` is a Rust comment: a `//` line or a `/* */` block, doc or plain.
fn is_comment(node: tree_sitter::Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment")
}

/// The ATTRIBUTE STACK read from `first` along `advance`: each node of the contiguous run of
/// comments ([`is_comment`]) and attribute items, outer and inner (the attribute kinds of
/// [`OUTER_DOC`] and [`INNER_DOC`]), it starts, ending before the first node that is neither -
/// the boundary of the stack. The one walk shared by [`scan_attribute_stack`], read backward over
/// `prev_sibling` and forward over `next_named_sibling`, and by both doc spans, [`outer_doc`] and
/// [`inner_doc`].
fn attribute_stack<'a>(
    first: Option<tree_sitter::Node<'a>>,
    advance: impl Fn(tree_sitter::Node<'a>) -> Option<tree_sitter::Node<'a>>,
) -> impl Iterator<Item = tree_sitter::Node<'a>> {
    std::iter::successors(first, move |&node| advance(node))
        .take_while(|&node| is_comment(node) || [OUTER_DOC.1, INNER_DOC.1].contains(&node.kind()))
}

/// The node the outer attribute stack above `node` starts at, its nearest: `node`'s previous
/// sibling, or the one before that when it is a `visibility_modifier` - a tuple field's `pub`,
/// which the grammar gives as a sibling between the field's attributes and its type. The one
/// step onto the stack [`node_preceded_by_test_attribute`] and [`outer_doc`] take.
fn stack_above(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    match node.prev_sibling() {
        Some(visibility) if visibility.kind() == "visibility_modifier" => visibility.prev_sibling(),
        above => above,
    }
}

/// An item's doc lines, read above it: a comment whose `outer` doc marker field is set (`///`,
/// `/** */`) and an outer attribute item ([`is_doc_line`]), whose kind also bounds an
/// [`attribute_stack`].
const OUTER_DOC: (&str, &str) = ("outer", "attribute_item");

/// A file's doc lines, read at its opening: a comment whose `inner` doc marker field is set
/// (`//!`, `/*! */`) and an inner attribute item ([`is_doc_line`]), whose kind also bounds an
/// [`attribute_stack`].
const INNER_DOC: (&str, &str) = ("inner", "inner_attribute_item");

/// Whether `node`, a node of an attribute stack, is a Rust doc line of `(marker, attribute)`,
/// [`OUTER_DOC`] or [`INNER_DOC`]: a comment whose `marker` doc marker field is set, so `////`,
/// `/**/` and `/***/` are plain, or an attribute item of the `attribute` kind naming `doc` with a
/// string literal value, plain or raw, `#[doc = ".."]`, so `#[doc(hidden)]` and
/// `#[doc = include_str!(..)]` are none.
fn is_doc_line(node: tree_sitter::Node, source: &[u8], (marker, attribute): (&str, &str)) -> bool {
    if is_comment(node) {
        node.child_by_field_name(marker).is_some()
    } else {
        node.kind() == attribute
            && named_attribute(node, source).is_some_and(|(attribute, name)| {
                name == "doc"
                    && attribute.child_by_field_name("value").is_some_and(|value| {
                        matches!(value.kind(), "string_literal" | "raw_string_literal")
                    })
            })
    }
}

/// The byte range covering the doc lines of `side` in `stack` ([`is_doc_line`]), from the first
/// to the last, every other node between them inside it; `None` when it holds none.
fn doc_lines<'a>(
    stack: impl Iterator<Item = tree_sitter::Node<'a>>,
    source: &[u8],
    side: (&str, &str),
) -> Option<std::ops::Range<usize>> {
    stack
        .filter(|&node| is_doc_line(node, source, side))
        .map(|node| node.byte_range())
        .reduce(covering)
}

/// Spec 117 (DOC FACTS): the byte range of the Rust definition over `range`'s outer doc lines -
/// `///` lines, `/** */` blocks and `#[doc = ".."]` attributes with a string literal value
/// ([`OUTER_DOC`]) - in the attribute stack above its outermost node ([`outermost_node`],
/// [`stack_above`]); `None` when the stack holds none.
fn outer_doc(
    root: tree_sitter::Node,
    range: &std::ops::Range<usize>,
    source: &[u8],
) -> Option<std::ops::Range<usize>> {
    let node = outermost_node(root, range)?;
    doc_lines(
        attribute_stack(stack_above(node), |n| n.prev_sibling()),
        source,
        OUTER_DOC,
    )
}

/// Spec 117 (DOC FACTS): the byte range of the inner doc lines a Rust file opens with - `//!`
/// lines, `/*! */` blocks and `#![doc = ".."]` attributes with a string literal value
/// ([`INNER_DOC`]) - in the attribute stack read forward from the root's first named child;
/// `None` when the stack holds none.
fn inner_doc(root: tree_sitter::Node, source: &[u8]) -> Option<std::ops::Range<usize>> {
    doc_lines(
        attribute_stack(root.named_child(0), |n| n.next_named_sibling()),
        source,
        INNER_DOC,
    )
}

/// The attribute walk of [`preceded_by_test_attribute`] (backward over `prev_sibling`),
/// [`opens_with_inner_test_attribute`] (forward over `next_named_sibling`, from a body's or the
/// file root's first named child), [`is_proc_macro_fn`] and (round 7)
/// [`out_of_line_path_override`]: `visit` is asked of every attribute item of the
/// [`attribute_stack`] read from `first` along `advance` (not merely the nearest one), and the
/// LAST `Some` it returns wins - so a comment or an unrelated attribute sitting between two
/// stacked attributes never severs the scan, and (for [`attribute_stack_names_test`]'s
/// boolean-shaped `visit`) a match two attributes further along is never hidden by a nearer one
/// that does not match.
fn scan_attribute_stack<'a, T>(
    source: &[u8],
    first: Option<tree_sitter::Node<'a>>,
    advance: impl Fn(tree_sitter::Node<'a>) -> Option<tree_sitter::Node<'a>>,
    mut visit: impl FnMut(tree_sitter::Node<'a>, &[u8]) -> Option<T>,
) -> Option<T> {
    attribute_stack(first, advance)
        .filter(|&node| !is_comment(node))
        .filter_map(|node| visit(node, source))
        .last()
}

/// [`scan_attribute_stack`] applied to the "does any attribute in the stack gate on `test`"
/// question [`preceded_by_test_attribute`]'s sibling walk asks -
/// [`attribute_item_names_test`] is the `visit` closure, and presence-of-a-match (`Some(())`)
/// collapses to the boolean its caller wants.
fn attribute_stack_names_test<'a>(
    source: &[u8],
    first: Option<tree_sitter::Node<'a>>,
    advance: impl Fn(tree_sitter::Node<'a>) -> Option<tree_sitter::Node<'a>>,
) -> bool {
    scan_attribute_stack(source, first, advance, |n, s| {
        attribute_item_names_test(n, s).then_some(())
    })
    .is_some()
}

/// Round 7 (`op-u86c1-r7-out-of-line-module-resolution-follows-rust`): the string value of a
/// `#[path = ".."]` attribute directly governing `node` - an out-of-line `mod_item`, which (having
/// no body of its own) can never carry an INNER `#![path]` the way a test attribute can, so this
/// only ever walks the OUTER (`prev_sibling`) direction, unlike `node_preceded_by_test_attribute`'s
/// two-directional check. Reuses the SAME [`scan_attribute_stack`] walk `attribute_stack_names_test`
/// runs (never a second, hand-rolled stack scan), so a `#[cfg(test)]` and a `#[path = ".."]`
/// stacked over the same declaration in either order are both found regardless of which is nearer.
fn out_of_line_path_override(node: tree_sitter::Node, source: &[u8]) -> Option<String> {
    scan_attribute_stack(
        source,
        node.prev_sibling(),
        |n| n.prev_sibling(),
        path_attribute_value,
    )
}

/// Round 9 (`op-u86-c1-path-attribute-contract-is-rustc-s-and-unresolvable-never-excludes`): the
/// `/`-joined chain of the inline modules holding `node`, outermost first: `outer`, those holding
/// the macro invocation a re-parsed `node` was read from ([`Scope::modules`], empty in the file's
/// own read), followed by those of `node`'s own tree ([`inline_modules`]). `None` when the chain
/// is empty, `node` sitting at the file's own top level: the overwhelmingly common case.
fn enclosing_inline_module_path(
    node: tree_sitter::Node,
    source: &[u8],
    outer: &[String],
) -> Option<String> {
    let chain: Vec<String> = outer
        .iter()
        .cloned()
        .chain(inline_modules(node, source))
        .collect();
    (!chain.is_empty()).then(|| chain.join("/"))
}

/// The names of the INLINE modules holding `node` in its tree (each ancestor `mod_item` carrying a
/// `body`, `mod outer { .. }`; an out-of-line `mod outer;` holds nothing), outermost first.
fn inline_modules(node: tree_sitter::Node, source: &[u8]) -> Vec<String> {
    let mut chain: Vec<String> = std::iter::successors(node.parent(), |n| n.parent())
        .filter(|n| n.kind() == "mod_item" && n.child_by_field_name("body").is_some())
        .filter_map(|n| n.child_by_field_name("name")?.utf8_text(source).ok())
        .map(str::to_string)
        .collect();
    chain.reverse();
    chain
}

/// Whether a parsed `attribute_item` node is a `#[path = "value"]` key-value attribute - the ONLY
/// shape `path` ever takes (unlike `cfg`'s parenthesized `arguments`, `path` uses the grammar's
/// `value` field; see `tree-sitter-rust`'s own `node-types.json`, `attribute`'s `value` field) -
/// and if so, its value's text with every leading and trailing `"` trimmed. `None` for every other
/// attribute name and for a `path` attribute with no `value` (`#[path]`, `#[path(..)]`); any other
/// value is trimmed the same way, so a raw literal `r"x.rs"` gives `r"x.rs` and an escape is
/// never unescaped.
fn path_attribute_value(item: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let (attribute, name) = named_attribute(item, source)?;
    if name != "path" {
        return None;
    }
    let value = attribute.child_by_field_name("value")?;
    let text = value.utf8_text(source).ok()?;
    Some(text.trim_matches('"').to_string())
}

/// Whether a parsed `attribute_item` node (an outer `#[...]` attribute) gates the tagged item's
/// OWN COMPILATION on `test` being set - the question [`preceded_by_test_attribute`] actually
/// needs, not merely whether its text mentions the word `test` anywhere. An `attribute_item`'s
/// sole named child is an `attribute` node, whose own first named child names the attribute
/// (`test`, `cfg`, `cfg_attr`, `doc`, `allow`, ...) and whose OPTIONAL `arguments` field (present
/// only on a parenthesized attribute) is the `token_tree` this walks structurally for `cfg`. Three
/// cases, mirroring real Rust semantics:
/// - `test` (bare `#[test]`, the only shape the real attribute ever takes - it accepts no
///   arguments): always gates on test.
/// - `#[cfg(PRED)]` (name `cfg`): matches iff `PRED` [`cfg_predicate_token_tree_names_test`]s.
/// - `#[cfg_attr(PRED, ..)]` (name `cfg_attr`) and everything else (`#[allow(..)]`,
///   `#[derive(..)]`, `#[doc = ".."]`, ...): NEVER matches, regardless of what `PRED`/the args
///   name. `cfg_attr` conditionally attaches its trailing attribute(s) - it does not gate
///   compilation of the tagged item itself, so an item under `#[cfg_attr(test, derive(Debug))]`
///   is compiled unconditionally and is unambiguously product code.
fn attribute_item_names_test(item: tree_sitter::Node, source: &[u8]) -> bool {
    match named_attribute(item, source) {
        Some((_, "test")) => true,
        Some((attribute, "cfg")) => attribute
            .child_by_field_name("arguments")
            .is_some_and(|args| cfg_predicate_token_tree_names_test(args, source)),
        _ => false,
    }
}

/// The `attribute` node an attribute item (`#[..]` or `#![..]`) holds, its sole named child,
/// with the name that attribute opens with (`test`, `cfg`, `path`, `proc_macro`, ...), its own
/// first named child; `None` for an item holding neither.
fn named_attribute<'t, 's>(
    item: tree_sitter::Node<'t>,
    source: &'s [u8],
) -> Option<(tree_sitter::Node<'t>, &'s str)> {
    let attribute = item.named_child(0)?;
    let name = attribute
        .named_child(0)?
        .utf8_text(source)
        .unwrap_or_default();
    Some((attribute, name))
}

/// Whether a `#[cfg(..)]` attribute's parenthesized argument list, `tt` (a `token_tree` node,
/// e.g. the parse of `"(test)"`, `"(all(test, feature = \"x\"))"`, `"(not(test))"`,
/// `"(all(not(test), feature = \"x\"))"`, `"(any(debug_assertions, test))"`) GATES the tagged
/// item's compilation ON `test` being set. `cfg` always takes exactly ONE predicate argument, so
/// this reads the "names test" half of [`token_tree_facts`] - the "is pure test algebra" half it
/// also computes exists only so a NESTED `not(..)` can invert soundly (see
/// [`predicate_group_facts`]'s doc), and is never needed at this, the outermost, call.
fn cfg_predicate_token_tree_names_test(tt: tree_sitter::Node, source: &[u8]) -> bool {
    token_tree_facts(tt, source).0
}

/// [`predicate_group_facts`] applied to a combinator's own parenthesized `token_tree` ARGUMENT
/// (rather than an already-split GROUP): `cfg`/`not` always take exactly one predicate argument,
/// so this reads the token tree's single top-level [`comma_separated_groups`] group. `(false,
/// false)` when the token tree is empty (never test-only, and trivially pure by having nothing
/// impure in it - though this shape does not arise from any real `cfg` syntax).
fn token_tree_facts(tt: tree_sitter::Node, source: &[u8]) -> (bool, bool) {
    comma_separated_groups(tt)
        .first()
        .map(|group| predicate_group_facts(group, source))
        .unwrap_or((false, false))
}

/// Whether one comma-separated argument GROUP (a `Vec` of sibling nodes with no top-level comma
/// between them - see [`comma_separated_groups`]) inside a `cfg` predicate BOTH (a) names `test` -
/// the predicate is satisfiable only when `test` is set - and (b) is PURE test algebra - built
/// EXCLUSIVELY from `test`/`not`/`all`/`any`, naming no other cfg atom (a feature flag,
/// `target_os`, a bare `debug_assertions`, ...) anywhere in it. Computed TOGETHER in one minimal
/// recursive descent over the cfg predicate grammar `ident | not(P) | all(P, ...) | any(P, ...)`,
/// never as two separate walks over the identical shape (a round-6 review finding: an earlier
/// version of this fix shipped "names test" and "is pure" as two near-identical functions) -
/// `not(P)`'s "names test" answer can only be obtained by
/// inverting P's own "names test" answer WHEN P is ALSO pure, so the `not` arm needs both facts
/// about P at once:
/// - a bare identifier (or a `key = "value"` attribute, e.g. `feature = "x"` - the leading
///   identifier plus a non-`token_tree` value node, so the `not`/`all`/`any` match below never
///   fires) names test, and is pure, iff that LEADING identifier is EXACTLY `test` - so a
///   similarly-spelled but distinct identifier (`testing`, `test_helper`) or a value merely
///   spelled `"test"` (`feature = "test"`) never matches either fact - only the identifier the
///   parser resolved as the predicate's own name is ever compared, never a substring of an
///   unrelated string literal.
/// - `not(P)` (leading identifier `not` followed by its own `token_tree` argument) is pure iff P
///   is, and names test iff P is pure AND P does NOT name test: `not(test)` never names test
///   (`#[cfg(not(test))]` is Rust's standard idiom for the PRODUCTION-only half of a dual-cfg
///   mock construct - the item it guards compiles whenever `test` is NOT set, so it is
///   definitionally the item that SHIPS), and `not(not(test))` (double negation) DOES name test.
///   A MIXED inner predicate - `not(feature = "x")`, naming no `test` anywhere and therefore NOT
///   pure - is never inverted: `feature = "x"`'s own truth is independent of `test` altogether
///   (it can be on or off regardless of `test`), so inverting its unrelated answer would tell you
///   nothing sound about test-exclusivity; the item it guards compiles whenever `feature` is off,
///   in EITHER a test or a non-test build, so it is definitively NOT test-only (a round-6 review
///   finding: reading an earlier, un-guarded `!inner_names_test` as a general "P is not
///   itself test, so not(P) IS test" leap - sound only for a pure `test` subtree - wrongly marked
///   `#[cfg(not(feature = "x"))] fn real_client() {}`, an ordinary product function, as test code
///   and excluded it from the graph).
/// - `all(P1, .., Pn)` (every conjunct must hold to compile) names test iff ANY Pi does - one
///   conjunct requiring `test` is enough to make the WHOLE predicate satisfiable only under test
///   (`all(test, feature = "x")`), and that holds wherever the `not(test)` production-half idiom
///   sits too: `all(not(test), feature = "x")` still means "compiles whenever test is NOT set",
///   never test-only, because its `not(test)` conjunct answers `false`. Pure iff EVERY Pi is
///   (one impure conjunct is enough to make an ENCLOSING `not`'s inversion of this whole group
///   unsound, even though `all` itself never inverts anything - purity must still propagate
///   outward).
/// - `any(P1, .., Pn)` (any ONE disjunct is enough to compile) names test iff EVERY Pi does - a
///   disjunct that does not need `test` (`any(debug_assertions, test)`) gives the item a path to
///   compile with `test` unset (a debug-only helper that ships in every non-release build), so the
///   whole predicate is not test-only even though one disjunct names the `test` token. Pure iff
///   EVERY Pi is, for the same outward-propagation reason as `all`.
fn predicate_group_facts(group: &[tree_sitter::Node], source: &[u8]) -> (bool, bool) {
    let Some(head) = group.first() else {
        return (false, false);
    };
    let name = head.utf8_text(source).unwrap_or_default();
    let combinator_args = group.get(1).filter(|n| n.kind() == "token_tree");
    match (name, combinator_args) {
        ("not", Some(&args)) => {
            let (inner_names_test, inner_pure) = token_tree_facts(args, source);
            (inner_pure && !inner_names_test, inner_pure)
        }
        ("all", Some(&args)) => {
            let facts: Vec<(bool, bool)> = comma_separated_groups(args)
                .iter()
                .map(|g| predicate_group_facts(g, source))
                .collect();
            (
                facts.iter().any(|&(names_test, _)| names_test),
                facts.iter().all(|&(_, pure)| pure),
            )
        }
        ("any", Some(&args)) => {
            let facts: Vec<(bool, bool)> = comma_separated_groups(args)
                .iter()
                .map(|g| predicate_group_facts(g, source))
                .collect();
            (
                facts.iter().all(|&(names_test, _)| names_test),
                facts.iter().all(|&(_, pure)| pure),
            )
        }
        _ => {
            let is_test = name == "test";
            (is_test, is_test)
        }
    }
}

/// The DIRECT named children of a `cfg`/`not`/`all`/`any` combinator's own parenthesized
/// argument-list node, `tt` (a `token_tree`), split into its top-level comma-separated GROUPS: a
/// nested sub-predicate's own parens are already grouped into a single nested `token_tree` child
/// by the grammar itself (`not(test)` parses as the two named children `identifier("not")` and
/// `token_tree("(test)")`, never a flat run of tokens), so this needs no depth tracking of its
/// own - only a `,` directly among `tt`'s children marks a group boundary, and `,` is always
/// anonymous so it is never itself collected into a group. Every other anonymous token (`(`, `)`,
/// the `=` in a `key = "value"` argument, ...) is dropped - the named nodes on either side of it
/// are what a caller inspects. Each returned group is a `Vec` (never a single node) because a
/// `key = "value"` argument is TWO sibling named nodes (`identifier`, `string_literal`) with no
/// grouping node of their own, so `predicate_group_facts` must see both to read the leading
/// identifier.
fn comma_separated_groups(tt: tree_sitter::Node) -> Vec<Vec<tree_sitter::Node>> {
    let mut groups = Vec::new();
    let mut current = Vec::new();
    let mut cursor = tt.walk();
    for child in tt.children(&mut cursor) {
        if child.kind() == "," {
            groups.push(std::mem::take(&mut current));
        } else if child.is_named() {
            current.push(child);
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// The index in `def_ranges` of the CALLER of the reference at each of `positions`, in the order
/// `positions` gives, whose `defs` entry at that index names it by its path (spec 119 criterion
/// 8): the innermost FUNCTION-LIKE definition (`Function`, `Method`, `Constructor`, `Macro`) whose
/// byte range contains the position, else the innermost definition of any other kind that does,
/// else `None` when the position lies outside every definition (a top-level reference such as an
/// import or a module-level call), the file then being the caller. A `Declaration` is never a
/// caller: its range is skipped, so a reference in a signature takes the next enclosing
/// definition. Each definition tag carries the byte range of the WHOLE tagged construct - the
/// function body included, not just its name span - so a reference inside a body falls within its
/// definition's range. "Innermost" is the smallest containing range, so a reference in a nested
/// function attributes to the nested one, not its outer scope, while a data definition, impl,
/// trait or module nested in a function leaves its references the function's. Deterministic for
/// identical input: ties on span break on the range start, then the definition name, then the
/// first definition recorded.
///
/// ONE SWEEP over the positions in ascending order: a definition opens when the sweep reaches its
/// range's start and closes at its end, and each position takes the least open definition by that
/// order, so the attribution costs a sort and a logarithmic step per definition and reference,
/// never a scan of every definition per reference.
fn enclosing_defs(
    def_ranges: &[(std::ops::Range<usize>, String, Kind)],
    positions: &[usize],
) -> Vec<Option<usize>> {
    let order = |i: usize| {
        let (range, name, kind) = &def_ranges[i];
        let function_like = matches!(
            kind,
            Kind::Function | Kind::Method | Kind::Constructor | Kind::Macro
        );
        (
            !function_like,
            range.end - range.start,
            range.start,
            name.as_str(),
            i,
        )
    };
    let mut by_start: Vec<usize> = (0..def_ranges.len())
        .filter(|&i| {
            let (range, _, kind) = &def_ranges[i];
            *kind != Kind::Declaration && range.start < range.end
        })
        .collect();
    by_start.sort_by_key(|&i| def_ranges[i].0.start);
    let mut by_position: Vec<usize> = (0..positions.len()).collect();
    by_position.sort_by_key(|&at| positions[at]);
    let mut open = std::collections::BTreeSet::new();
    let mut closing = std::collections::BinaryHeap::new();
    let mut starts = by_start.into_iter().peekable();
    let mut callers = vec![None; positions.len()];
    for at in by_position {
        let pos = positions[at];
        while let Some(i) = starts.next_if(|&i| def_ranges[i].0.start <= pos) {
            open.insert(order(i));
            closing.push(std::cmp::Reverse((def_ranges[i].0.end, i)));
        }
        while let Some(&std::cmp::Reverse((end, i))) = closing.peek() {
            if end > pos {
                break;
            }
            closing.pop();
            open.remove(&order(i));
        }
        callers[at] = open.first().map(|&(.., i)| i);
    }
    callers
}

/// THE ONE EXTENT a `rigger graph --show` body is bounded by (spec 119, ONE EXTENT), over a
/// file's definitions `defs`, a bundled grammar's ([`extract`]) or a declared extractor's
/// answer (spec 125, THE EXTRACTOR PROTOCOL): the `recorded` definition's last line is
/// [`Recorded::widest_end`] over them, their kinds rendered through `kind_str`, the one rule the
/// code store's facts are bounded by too. `None` when no such definition sits at the line.
pub fn extent_in(defs: &[Def], recorded: Recorded) -> Option<u32> {
    recorded.widest_end(defs.iter().map(|d| Bound {
        name: &d.name,
        path: &d.path,
        kind: kind_str(d.kind),
        line: d.line,
        end_line: d.end_line,
        test: d.is_test,
    }))
}

/// The byte offset at which each 0-based line begins. `offsets[0]` is always `0`; each `\n` opens
/// the next line at the byte after it. [`Source`] holds them, so [`def_of`] maps a definition's
/// last byte to its end line.
fn line_start_offsets(source: &str) -> Vec<usize> {
    let mut offsets = vec![0usize];
    for (i, b) in source.bytes().enumerate() {
        if b == b'\n' {
            offsets.push(i + 1);
        }
    }
    offsets
}

/// The 0-based line containing byte offset `byte`, by binary search over the line-start offsets:
/// the count of line starts at or before `byte`, minus one, is that line's index.
fn line_of_byte(line_starts: &[usize], byte: usize) -> u32 {
    line_starts
        .partition_point(|&s| s <= byte)
        .saturating_sub(1) as u32
}

/// The lowercase, stable string for a rigger definition `Kind`, carried on a definition's facts
/// and the code-entity node's `kind` attr. A rigger-owned rendering, never a grammar tag.
pub(crate) fn kind_str(k: Kind) -> &'static str {
    match k {
        Kind::Function => CODE_KIND_FUNCTION,
        Kind::Method => CODE_KIND_METHOD,
        Kind::Type => CODE_KIND_TYPE,
        Kind::Trait => CODE_KIND_TRAIT,
        Kind::Impl => CODE_KIND_IMPL,
        Kind::Module => CODE_KIND_MODULE,
        Kind::Constant => CODE_KIND_CONSTANT,
        Kind::Constructor => CODE_KIND_CONSTRUCTOR,
        Kind::Macro => CODE_KIND_MACRO,
        Kind::Declaration => CODE_KIND_DECLARATION,
        Kind::Static => CODE_KIND_STATIC,
        Kind::Variant => CODE_KIND_VARIANT,
        Kind::Field => CODE_KIND_FIELD,
        Kind::Variable => CODE_KIND_VARIABLE,
        Kind::Property => CODE_KIND_PROPERTY,
        Kind::Other => CODE_KIND_OTHER,
    }
}

/// The lowercase, stable string for a rigger `Lang`, carried on a file's facts and the
/// file / entity `lang` attr.
pub(crate) fn lang_str(l: Lang) -> &'static str {
    match l {
        Lang::Rust => "rust",
        Lang::CSharp => "csharp",
        Lang::Js => "js",
        Lang::Ts => "ts",
        Lang::Go => "go",
        Lang::Python => "python",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::grounder::symbols::model::{Kind, Lang};
    use crate::symbol_index::qualifier;

    /// `query` compiled against `language` with no constructor or type-argument kinds, for a test
    /// that injects a query of its own.
    pub(crate) fn compiled(language: &tree_sitter::Language, query: &str) -> CompiledTags {
        compiled_splitting(language, query, &[])
    }

    /// `query` compiled against `language` with no constructor kinds and `type_arguments` as its
    /// type-argument kinds, for a test that injects a query of its own over a name split around
    /// them.
    pub(crate) fn compiled_splitting(
        language: &tree_sitter::Language,
        query: &str,
        type_arguments: &'static [&'static str],
    ) -> CompiledTags {
        CompiledTags::compile(language, query, &[], type_arguments).expect("the query compiles")
    }

    /// Each kind lowers to its own kind string: the eight a graph folded before the kind constants
    /// existed already holds, none renamed by reading it from a constant and none swapped for
    /// another, and the kinds spec 116 adds (the caller rule's at criterion 2, the Rust data
    /// definitions' at 6, Go's variable at 7, C#'s property at 8).
    #[test]
    fn each_kind_lowers_to_its_kind_string() {
        assert_eq!(
            [
                Kind::Constant,
                Kind::Function,
                Kind::Impl,
                Kind::Method,
                Kind::Module,
                Kind::Other,
                Kind::Trait,
                Kind::Type,
                Kind::Constructor,
                Kind::Macro,
                Kind::Declaration,
                Kind::Static,
                Kind::Variant,
                Kind::Field,
                Kind::Variable,
                Kind::Property,
            ]
            .map(kind_str),
            [
                "constant",
                "function",
                "impl",
                "method",
                "module",
                "other",
                "trait",
                "type",
                "constructor",
                "macro",
                "declaration",
                "static",
                "variant",
                "field",
                "variable",
                "property",
            ]
        );
    }

    #[test]
    fn extracts_a_rust_definition_and_a_reference() {
        let src = "fn parse(x: u8) -> u8 { x }\nfn caller() { parse(1); }\n";
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let fs = extract(
            src,
            Lang::Rust,
            &compiled(&language, tree_sitter_rust::TAGS_QUERY),
        )
        .unwrap();
        // The definition `parse` is found with its kind and 1-based line.
        assert!(fs
            .defs
            .iter()
            .any(|d| d.name == "parse" && d.kind == Kind::Function && d.line == 1));
        // The call site `parse(1)` on line 2 is a reference, not a definition.
        assert!(fs.refs.iter().any(|r| r.name == "parse" && r.line == 2));
        // The extracted file carries the language it was parsed as.
        assert_eq!(fs.lang, Lang::Rust);
    }

    /// Gap 104: the registered Rust grammar records every impl block as an `Impl` definition
    /// named by its header, stages `impl` mentions of the impl's trait and self type enclosed by
    /// that definition (the impl -> trait and impl -> type links; spec 117, RUST TAGS IMPL
    /// HEADERS), and records a path-qualified or turbofish call (`Type::open()`, `crate::m::f()`,
    /// `make::<T>()`) as a call reference like a plain one.
    #[test]
    fn rust_impl_blocks_are_definitions_linked_to_their_trait_and_type_and_path_calls_are_references(
    ) {
        let src = "\
pub trait EventStore { fn append(&self); }
pub struct Sqlite;
impl EventStore for Sqlite { fn append(&self) { helper(); } }
impl crate::store::EventStore for Kurrent { fn append(&self) {} }
impl<T> EventStore for Wrapper<T> { fn append(&self) {} }
impl Sqlite { pub fn open() -> Self { crate::sqlite::open_connection(); Sqlite } }
pub fn open_store() -> Sqlite { let s = Sqlite::open(); s.append(); make::<u8>(); s }
";
        let fs = crate::symbol_index::extracted("rs", src);
        let impls: Vec<(&str, u32)> = fs
            .defs
            .iter()
            .filter(|d| d.kind == Kind::Impl)
            .map(|d| (d.name.as_str(), d.line))
            .collect();
        assert_eq!(
            impls,
            vec![
                ("impl EventStore for Sqlite", 3),
                ("impl crate::store::EventStore for Kurrent", 4),
                ("impl EventStore for Wrapper<T>", 5),
                ("impl Sqlite", 6),
            ],
            "every impl block is a definition named by its header; got {:?}",
            fs.defs
        );
        let site = |r: &'_ SymRef| (r.name.clone(), r.line, r.enclosing.clone());
        let links: Vec<_> = fs
            .refs
            .iter()
            .filter(|r| r.ref_kind.as_deref() == Some(REF_KIND_IMPL))
            .map(site)
            .collect();
        let at = |name: &str, line, from: &str| (name.to_owned(), line, Some(from.to_owned()));
        assert_eq!(
            links,
            vec![
                at("EventStore", 3, "impl EventStore for Sqlite"),
                at("Sqlite", 3, "impl EventStore for Sqlite"),
                at("EventStore", 4, "impl crate::store::EventStore for Kurrent"),
                at("Kurrent", 4, "impl crate::store::EventStore for Kurrent"),
                at("EventStore", 5, "impl EventStore for Wrapper<T>"),
                at("Wrapper", 5, "impl EventStore for Wrapper<T>"),
                at("Sqlite", 6, "impl Sqlite"),
            ],
            "each impl links to its trait and self type once, from the impl"
        );
        let calls: Vec<_> = fs.calls().map(site).collect();
        assert_eq!(
            calls,
            vec![
                at("helper", 3, "<Sqlite as EventStore>::append"),
                at("open_connection", 6, "Sqlite::open"),
                at("open", 7, "open_store"),
                at("append", 7, "open_store"),
                at("make", 7, "open_store"),
            ],
            "a path-qualified or turbofish call is a call reference like a plain one"
        );
    }

    #[test]
    fn a_malformed_js_file_sets_partial_true_while_still_indexing_the_well_formed_part() {
        // Spec 92 criterion 2 round 4 (review REJECT `adj-u2c2-r3-verdict-reject`, finding
        // `adv-u2c2-partial-marker-unimplemented`): a JS file the grammar cannot fully parse must
        // set `FileSymbols::partial`, and its extraction must still cover as far as the parse
        // reached rather than dropping the well-formed part silently. `broken(` is left with no
        // closing paren or body, which tree-sitter recovers from via an ERROR node while still
        // parsing the earlier, well-formed `greet` function normally.
        let src = "function greet() { return 1; }\nfunction broken(\n";
        let language: tree_sitter::Language = tree_sitter_javascript::LANGUAGE.into();
        let fs = extract(
            src,
            Lang::Js,
            &compiled(&language, tree_sitter_javascript::TAGS_QUERY),
        )
        .unwrap();
        assert!(
            fs.partial,
            "a JS source containing an unrecoverable syntax error must set partial: true; got {fs:?}"
        );
        assert!(
            fs.defs.iter().any(|d| d.name == "greet"),
            "the well-formed part of a partially-malformed file must still be indexed as far as \
             the parse reached, not dropped silently; got {:?}",
            fs.defs
        );
    }

    #[test]
    fn a_well_formed_js_file_never_sets_partial() {
        // The negative case this same criterion's Done-when requires: an ordinary, fully-parseable
        // file must NEVER carry the degraded marker.
        let src = "function greet() { return 1; }\n";
        let language: tree_sitter::Language = tree_sitter_javascript::LANGUAGE.into();
        let fs = extract(
            src,
            Lang::Js,
            &compiled(&language, tree_sitter_javascript::TAGS_QUERY),
        )
        .unwrap();
        assert!(
            !fs.partial,
            "a well-formed JS file must never set partial: true; got {fs:?}"
        );
    }

    #[test]
    fn rust_grammar_kind_mapping_is_characterized() {
        // Drives the `kind_of` arms the UPSTREAM Rust query reaches and pins the real observed
        // lowering, so the mapping has actual coverage (not an eprintln probe).
        let src = "\
struct Widget;
enum State { On, Off }
trait Drawable { fn draw(&self); }
impl Drawable for Widget { fn draw(&self) {} }
const MAX: u8 = 9;
static GLOBAL: u8 = 1;
mod inner {}
macro_rules! mymac { () => {} }
fn free() {}
";
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let fs = extract(
            src,
            Lang::Rust,
            &compiled(&language, tree_sitter_rust::TAGS_QUERY),
        )
        .unwrap();
        let kind_of_def = |name: &str| fs.defs.iter().find(|d| d.name == name).map(|d| d.kind);

        // The arms the upstream query reaches: struct/enum -> Type, method -> Method,
        // module -> Module, function -> Function, macro -> Macro.
        assert_eq!(kind_of_def("Widget"), Some(Kind::Type));
        assert_eq!(kind_of_def("State"), Some(Kind::Type));
        assert_eq!(kind_of_def("draw"), Some(Kind::Method));
        assert_eq!(kind_of_def("inner"), Some(Kind::Module));
        assert_eq!(kind_of_def("free"), Some(Kind::Function));
        assert_eq!(kind_of_def("mymac"), Some(Kind::Macro));

        // The upstream `tags.scm` tags a `trait` under the "interface" category, so under it
        // `Drawable` lowers to Kind::Type; the registered `RUST_TAGS` tags it a trait instead.
        assert_eq!(kind_of_def("Drawable"), Some(Kind::Type));
        // The upstream query emits no tag for a `const` or a `static`, so under it those
        // definitions are absent; `RUST_TAGS` tags both. An `impl` block is read off the parsed
        // tree instead (gap 104) and lowers to Kind::Impl, named by its header.
        assert_eq!(kind_of_def("MAX"), None);
        assert_eq!(kind_of_def("GLOBAL"), None);
        assert_eq!(kind_of_def("impl Drawable for Widget"), Some(Kind::Impl));
        // Exactly the seven tagged definitions above plus the impl block; the impl header
        // references the `Drawable` bound it implements.
        assert_eq!(fs.defs.len(), 8);
        assert!(fs.refs.iter().any(|r| r.name == "Drawable"));
    }

    #[test]
    fn a_reference_is_attributed_to_its_enclosing_definition() {
        // Spec 37 criterion 1: the extractor attributes each reference to the INNERMOST function
        // whose body encloses it (the caller), and a reference outside every definition carries
        // none. `fn f() { G(); }` yields a `SymRef` for `G` whose `enclosing` is `f`; a top-level
        // reference belonging to no definition (the `setup!()` macro call at the end) carries
        // `None`. An impl block is a definition of its own (gap 104), so the `Draw` bound in the
        // `impl Draw for Widget` header attributes to that impl.
        let src = "\
trait Draw {}
struct Widget;
impl Draw for Widget {}
fn f() {
    G();
}
fn h() {
    G();
    G();
}
fn outer() {
    fn inner() {
        G();
    }
}
setup!();
";
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let fs = extract(
            src,
            Lang::Rust,
            &compiled(&language, tree_sitter_rust::TAGS_QUERY),
        )
        .unwrap();

        // The `Draw` bound in the `impl` header (line 3) attributes to the impl block.
        let draw = fs
            .refs
            .iter()
            .find(|r| r.name == "Draw")
            .expect("the impl-header Draw reference is extracted");
        assert_eq!(
            draw.enclosing.as_deref(),
            Some("impl Draw for Widget"),
            "an impl header's trait reference attributes to the impl it belongs to"
        );
        // The top-level `setup!()` call belongs to no definition: no caller.
        let setup = fs
            .refs
            .iter()
            .find(|r| r.name == "setup")
            .expect("the top-level setup! reference is extracted");
        assert_eq!(
            setup.enclosing, None,
            "a top-level reference outside every definition has no enclosing caller"
        );

        // The call `G()` inside `fn f` (line 5) attributes to `f`.
        let g_in_f = fs
            .refs
            .iter()
            .find(|r| r.name == "G" && r.line == 5)
            .expect("G() inside f is extracted");
        assert_eq!(
            g_in_f.enclosing.as_deref(),
            Some("f"),
            "a call inside fn f is attributed to its enclosing definition f"
        );

        // Both calls inside `fn h` (lines 8, 9) attribute to `h`.
        for line in [8, 9] {
            let g = fs
                .refs
                .iter()
                .find(|r| r.name == "G" && r.line == line)
                .unwrap_or_else(|| panic!("G() on line {line} inside h is extracted"));
            assert_eq!(
                g.enclosing.as_deref(),
                Some("h"),
                "a call inside fn h is attributed to h"
            );
        }

        // The call inside the NESTED `fn inner` (line 13) attributes to the INNERMOST function
        // `inner`, not the outer `outer` - proving innermost containment, not merely any encloser -
        // named by its path `outer::inner` (spec 119 criterion 8).
        let g_nested = fs
            .refs
            .iter()
            .find(|r| r.name == "G" && r.line == 13)
            .expect("G() inside the nested inner fn is extracted");
        assert_eq!(
            g_nested.enclosing.as_deref(),
            Some("outer::inner"),
            "a call in a nested function attributes to the innermost enclosing function"
        );
    }

    /// A REFERENCE'S CALLER IS ITS FUNCTION (spec 116 criterion 2), under `RUST_TAGS`: a fn-local
    /// trait body's references outside its methods and a fn-local inline mod's are the fn's; a
    /// call inside a method or fn nested in any of them stays that innermost function's; a
    /// file-level mod's and trait's own references stay theirs, no function enclosing them; and a
    /// top-level reference has the file, no caller. An impl header's `impl` mentions are the
    /// impl's, a fn-local impl's included (spec 117, RUST TAGS IMPL HEADERS).
    #[test]
    fn a_reference_s_caller_is_its_innermost_enclosing_function_else_definition_else_file() {
        crate::symbol_index::assert_tagged_refs(
            "rs",
            crate::caller_sources::RUST_CALLER_SOURCE,
            "\
3 impl Draw impl Draw for Widget
3 impl Widget impl Draw for Widget
6 impl Draw host::impl Draw for Local
6 impl Local host::impl Draw for Local",
            "an impl header's mentions are the impl's, a fn-local impl's included",
        );
        crate::symbol_index::assert_callers(
            "rs",
            crate::caller_sources::RUST_CALLER_SOURCE,
            &[
                (3, "paint", Some("<Widget as Draw>::draw")),
                (6, "brush", Some("host::<Local as Draw>::draw")),
                (7, "declare", Some("host")),
                (7, "measure", Some("host::Shape::area")),
                (8, "dig", Some("host::inner::deep")),
                (8, "setup", Some("host")),
                (10, "boot", Some("outer")),
                (11, "announce", Some("Top")),
                (12, "start", None),
            ],
        );
    }

    /// A CALLER IS NAMED BY ITS PATH (spec 119 criterion 8): a reference's `enclosing` is its
    /// caller's `Def.path`, never its leaf - a call in `impl T { fn new() }` is `T::new`'s and one
    /// in a Go receiver method `Recv::name`'s, as is that method's receiver type, a type reference
    /// (spec 117, CAPTURES).
    #[test]
    fn a_reference_s_enclosing_is_its_caller_s_path() {
        crate::symbol_index::assert_callers(
            "rs",
            crate::caller_sources::RUST_METHOD_CALLER_SOURCE,
            &[(3, "helper", Some("T::new"))],
        );
        crate::symbol_index::assert_callers(
            "go",
            crate::caller_sources::GO_RECEIVER_CALLER_SOURCE,
            &[(5, "helper", Some("Recv::name"))],
        );
        crate::symbol_index::assert_tagged_refs(
            "go",
            crate::caller_sources::GO_RECEIVER_CALLER_SOURCE,
            "5 type Recv Recv::name",
            "a Go receiver method's receiver type is that method's, by its path",
        );
    }

    /// Hand-built `(range, leaf, kind)` definition ranges as [`enclosing_defs`] reads them.
    fn def_ranges(
        ranges: &[(std::ops::Range<usize>, &str, Kind)],
    ) -> Vec<(std::ops::Range<usize>, String, Kind)> {
        ranges
            .iter()
            .map(|(range, leaf, kind)| (range.clone(), leaf.to_string(), *kind))
            .collect()
    }

    /// The leaf of the caller [`enclosing_defs`] picks for a lone reference at `pos` over
    /// hand-built `(range, leaf, kind)` definition ranges.
    fn caller(ranges: &[(std::ops::Range<usize>, &str, Kind)], pos: usize) -> Option<String> {
        let ranges = def_ranges(ranges);
        enclosing_defs(&ranges, &[pos])[0].map(|i| ranges[i].1.clone())
    }

    /// THE ATTRIBUTION SWEEP: references in any order, repeated ones among them, each take the
    /// caller the rule gives that reference alone, while definitions enter the sweep at their
    /// range's start and leave it at its end - nested, overlapping, identical (the first one
    /// recorded wins), empty and `Declaration` ranges among them.
    #[test]
    fn one_sweep_attributes_every_reference_as_the_rule_attributes_it_alone() {
        let ranges = def_ranges(&[
            (0..100, "file_mod", Kind::Module),
            (10..60, "outer", Kind::Function),
            (20..30, "inner", Kind::Constant),
            (25..45, "overlap", Kind::Method),
            (40..40, "empty", Kind::Function),
            (50..70, "decl", Kind::Declaration),
            (55..65, "twin", Kind::Function),
            (55..65, "twin", Kind::Function),
            (80..90, "b", Kind::Trait),
            (80..90, "a", Kind::Trait),
            (95..99, "late", Kind::Field),
        ]);
        let expected: [(usize, Option<usize>); 22] = [
            (99, Some(0)),
            (0, Some(0)),
            (40, Some(3)),
            (25, Some(3)),
            (5, Some(0)),
            (60, Some(6)),
            (100, None),
            (44, Some(3)),
            (10, Some(1)),
            (59, Some(6)),
            (55, Some(6)),
            (64, Some(6)),
            (65, Some(0)),
            (80, Some(9)),
            (25, Some(3)),
            (89, Some(9)),
            (90, Some(0)),
            (96, Some(10)),
            (9, Some(0)),
            (30, Some(3)),
            (20, Some(1)),
            (45, Some(1)),
        ];
        let positions: Vec<usize> = expected.iter().map(|(pos, _)| *pos).collect();
        let callers: Vec<Option<usize>> = expected.iter().map(|(_, caller)| *caller).collect();
        assert_eq!(enclosing_defs(&ranges, &positions), callers);
    }

    /// THE NAME FILTER DROPS A NAMELESS DEFINITION (spec 116 criterion 3), pinned per language
    /// over the hand-built leaves empty, `_` and `x`: the empty leaf is nameless in every
    /// language, `_` only in Go and Rust, whose grammars make it the blank identifier, and `x`
    /// in none.
    #[test]
    fn the_name_filter_drops_the_empty_leaf_everywhere_and_the_blank_identifier_in_go_and_rust() {
        let cases: [(Lang, [bool; 3]); 6] = [
            (Lang::Go, [true, true, false]),
            (Lang::Rust, [true, true, false]),
            (Lang::Js, [true, false, false]),
            (Lang::Ts, [true, false, false]),
            (Lang::Python, [true, false, false]),
            (Lang::CSharp, [true, false, false]),
        ];
        for (lang, dropped) in cases {
            assert_eq!(
                ["", "_", "x"].map(|leaf| is_nameless(lang, leaf)),
                dropped,
                "{lang:?}: whether the leaves empty, `_` and `x` are dropped"
            );
        }
    }

    /// The four function-like kinds, the caller rule's first choice.
    const FUNCTION_LIKE: [Kind; 4] = [Kind::Function, Kind::Method, Kind::Constructor, Kind::Macro];

    /// Every kind, a `Declaration` apart, that is a caller only when no function-like
    /// definition encloses the reference.
    const NOT_FUNCTION_LIKE: [Kind; 9] = [
        Kind::Type,
        Kind::Trait,
        Kind::Impl,
        Kind::Module,
        Kind::Constant,
        Kind::Static,
        Kind::Variant,
        Kind::Field,
        Kind::Other,
    ];

    /// The caller filter, pinned per kind over hand-built ranges: each function-like kind
    /// enclosing a reference is its caller past an inner definition of every other kind; the
    /// innermost of two function-like definitions wins; and with no function-like definition
    /// around it, the innermost definition of any kind does.
    #[test]
    fn the_caller_filter_takes_each_function_like_kind_past_an_inner_definition() {
        for outer in FUNCTION_LIKE {
            for inner in NOT_FUNCTION_LIKE {
                assert_eq!(
                    caller(&[(10..50, "outer", outer), (20..30, "inner", inner)], 25),
                    Some("outer".to_string()),
                    "{outer:?} around {inner:?}"
                );
            }
            for inner in FUNCTION_LIKE {
                assert_eq!(
                    caller(&[(10..50, "outer", outer), (20..30, "inner", inner)], 25),
                    Some("inner".to_string()),
                    "{inner:?} inside {outer:?}"
                );
            }
        }
        for outer in NOT_FUNCTION_LIKE {
            for inner in NOT_FUNCTION_LIKE {
                assert_eq!(
                    caller(&[(10..50, "outer", outer), (20..30, "inner", inner)], 25),
                    Some("inner".to_string()),
                    "{inner:?} inside {outer:?}, no function around either"
                );
            }
        }
    }

    /// A `declaration` is no caller: a reference inside its range takes the next enclosing
    /// definition, function-like first, else the file; and a definition nested in a
    /// declaration's range is still found.
    #[test]
    fn a_declaration_is_excluded_from_the_caller_ranges() {
        let decl = (20..30, "decl", Kind::Declaration);
        assert_eq!(caller(std::slice::from_ref(&decl), 25), None);
        assert_eq!(
            caller(&[(10..50, "host", Kind::Trait), decl.clone()], 25),
            Some("host".to_string())
        );
        assert_eq!(
            caller(&[(10..50, "host", Kind::Function), decl.clone()], 25),
            Some("host".to_string())
        );
        assert_eq!(
            caller(
                &[
                    (0..60, "f", Kind::Function),
                    (10..50, "host", Kind::Trait),
                    decl.clone()
                ],
                25
            ),
            Some("f".to_string())
        );
        for inner in [Kind::Constant, Kind::Function] {
            assert_eq!(
                caller(
                    &[(20..30, "decl", Kind::Declaration), (22..28, "in", inner)],
                    25
                ),
                Some("in".to_string()),
                "{inner:?} inside a declaration's range"
            );
        }
    }

    /// Within one class of definition the smallest containing range wins, a range holding its
    /// start and not its end, equal spans breaking on the lower start and identical ranges on
    /// the lesser name; no range gives no caller.
    #[test]
    fn the_innermost_containing_range_wins_and_ties_break_on_start_then_name() {
        let one = [(10..20, "f", Kind::Function)];
        assert_eq!(caller(&one, 9), None);
        assert_eq!(caller(&one, 10), Some("f".to_string()));
        assert_eq!(caller(&one, 19), Some("f".to_string()));
        assert_eq!(caller(&one, 20), None);
        assert_eq!(caller(&[], 0), None);
        for kind in [Kind::Function, Kind::Constant] {
            assert_eq!(
                caller(&[(10..19, "outer", kind), (12..14, "inner", kind)], 13),
                Some("inner".to_string()),
                "{kind:?}: the smaller span, early in its outer"
            );
            assert_eq!(
                caller(&[(10..20, "outer", kind), (18..20, "inner", kind)], 19),
                Some("inner".to_string()),
                "{kind:?}: the smaller span, at its outer's end"
            );
            assert_eq!(
                caller(&[(15..25, "a", kind), (10..20, "z", kind)], 17),
                Some("z".to_string()),
                "{kind:?}: equal spans break on the lower start, ahead of the name"
            );
            assert_eq!(
                caller(&[(10..20, "b", kind), (10..20, "a", kind)], 15),
                Some("a".to_string()),
                "{kind:?}: identical ranges break on the lesser name"
            );
        }
    }

    // THE RUST DEFINITIONS FIXTURE (spec 116 criterion 6), the one Rust file holding every Rust
    // definition type: shared with the graph build test, which folds the same text.
    use crate::rust_definition_sources::RUST_DEFINITIONS_SOURCE;

    /// RUST DEFINITIONS ARE NODES (spec 116 criterion 6): under the registered Rust query the
    /// fixture yields every definition it holds at its own kind and leaf, an aliased
    /// `extern crate` at its alias, a tuple field at its index, a trait required fn a
    /// declaration, a proc-macro fn and a `macro_rules!` macros, and a fn and a field of one
    /// leaf each their own definition in either order; no `extern crate` is an out-of-line
    /// module; and each row of Rust's DEFINITION TYPES names exactly one of them.
    #[test]
    fn every_rust_definition_type_yields_its_definition_at_its_kind() {
        let fs = crate::symbol_index::extracted("rs", RUST_DEFINITIONS_SOURCE);
        assert_eq!(
            crate::symbol_index::defs_by_line(&fs),
            vec![
                (1, "alloc", Kind::Module),
                (2, "base", Kind::Module),
                (3, "LIMIT", Kind::Constant),
                (4, "TABLE", Kind::Static),
                (5, "0", Kind::Field),
                (5, "1", Kind::Field),
                (5, "2", Kind::Field),
                (5, "Pair", Kind::Type),
                (6, "0", Kind::Field),
                (6, "Probe", Kind::Variant),
                (6, "Shape", Kind::Type),
                (6, "Struct", Kind::Variant),
                (6, "Tuple", Kind::Variant),
                (6, "Unit", Kind::Variant),
                (6, "side", Kind::Field),
                (7, "Bits", Kind::Type),
                (7, "whole", Kind::Field),
                (8, "Alias", Kind::Type),
                (9, "Canvas", Kind::Type),
                (9, "Draw", Kind::Trait),
                (9, "paint", Kind::Declaration),
                (10, "WIDTH", Kind::Constant),
                (10, "impl Pair", Kind::Impl),
                (10, "width", Kind::Method),
                (11, "shout", Kind::Macro),
                (13, "SEED", Kind::Constant),
                (13, "derive", Kind::Macro),
                (14, "CACHE", Kind::Static),
                (14, "LOCAL", Kind::Constant),
                (14, "host", Kind::Function),
                (15, "nest", Kind::Module),
                (16, "size", Kind::Function),
                (17, "Plot", Kind::Type),
                (17, "area", Kind::Field),
                (17, "size", Kind::Field),
                (17, "spy", Kind::Field),
                (18, "area", Kind::Function),
                (19, "PROBE_LIMIT", Kind::Constant),
                (20, "PROBE_TABLE", Kind::Static),
                (21, "S", Kind::Type),
                (21, "probe", Kind::Field),
                (21, "real", Kind::Field),
                (22, "A", Kind::Variant),
                (22, "B", Kind::Variant),
                (22, "E", Kind::Type),
                (23, "impl X", Kind::Impl),
                (23, "real", Kind::Method),
                (23, "t", Kind::Method),
                (24, "f", Kind::Function),
                (25, "inner", Kind::Module),
                (25, "outer", Kind::Module),
            ]
        );
        let out_of_line: Vec<&str> = fs
            .defs
            .iter()
            .filter(|d| d.is_out_of_line_module)
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(out_of_line, Vec::<&str>::new());
        crate::symbol_index::assert_one_def_per_row(
            &fs,
            &crate::grounder::symbols::registry::tests::RUST_DEFINITION_TYPES,
        );
    }

    /// RUST DEFINITIONS ARE NODES (spec 116 criterion 6), the test attribute: a `#[cfg(test)]`
    /// tuple field, unit variant, named field, const and static are each test code, as a
    /// `#[cfg(test)]` method and mod are, and nothing else is: a struct, enum, impl, fn or mod
    /// whose body opens with a test-attributed child stays production with its other members.
    #[test]
    fn a_test_attributed_rust_member_is_test_code_and_its_owner_and_siblings_stay_production() {
        let fs = crate::symbol_index::extracted("rs", RUST_DEFINITIONS_SOURCE);
        assert_eq!(
            crate::symbol_index::test_code_by_line(&fs).0,
            vec![
                (5, "2"),
                (6, "Probe"),
                (17, "spy"),
                (19, "PROBE_LIMIT"),
                (20, "PROBE_TABLE"),
                (21, "probe"),
                (22, "A"),
                (23, "t"),
                (25, "inner"),
            ]
        );
    }

    /// RUST DEFINITIONS ARE NODES (spec 116 criterion 6), the callers: a call in an item
    /// static's initializer is the static's, no function enclosing it, while a call in a const
    /// local to a fn is the fn's and one in a const local to a proc-macro fn the macro's.
    #[test]
    fn a_call_in_a_rust_data_definition_is_its_function_s_else_the_definition_s() {
        crate::symbol_index::assert_callers(
            "rs",
            RUST_DEFINITIONS_SOURCE,
            &[
                (4, "build", Some("TABLE")),
                (13, "seed", Some("derive")),
                (14, "compute", Some("host")),
            ],
        );
    }

    /// A fn under any of the three proc-macro attributes is a macro, wherever the attribute
    /// sits in the fn's attribute stack; a fn under another attribute stays a function, and a
    /// proc-macro attribute on an item that is no fn changes nothing.
    #[test]
    fn a_fn_under_a_proc_macro_attribute_is_a_macro() {
        let src = "\
#[proc_macro_derive(Shape)]
pub fn derive_shape() {}
#[proc_macro_attribute]
pub fn route() {}
#[inline]
fn plain() {}
#[proc_macro]
struct Marked;
/// Expands a call.
#[proc_macro]
// A comment inside the stack.
#[allow(dead_code)]
pub fn bang() {}
";
        let fs = crate::symbol_index::extracted("rs", src);
        assert_eq!(
            crate::symbol_index::defs_by_line(&fs),
            vec![
                (2, "derive_shape", Kind::Macro),
                (4, "route", Kind::Macro),
                (6, "plain", Kind::Function),
                (8, "Marked", Kind::Type),
                (13, "bang", Kind::Macro),
            ]
        );
    }

    crate::test_cases! {
        /// The Rust read-offs are selected by the language `extract` is given: the fixture read
        /// under the Rust grammar and query as another language makes no tuple field and leaves
        /// the proc-macro fn a function, while what the query tags stays.
        the_rust_read_offs_run_only_for_the_rust_language:
            assert_defs_read_as(
                "rs",
                RUST_DEFINITIONS_SOURCE,
                Lang::Go,
                &[5, 13],
                &[
                    (5, "Pair", Kind::Type),
                    (13, "SEED", Kind::Constant),
                    (13, "derive", Kind::Function),
                ],
            );
        /// The Go read-offs are selected by the language `extract` is given: the fixture read
        /// under the Go grammar and query as another language makes no embedded field and no
        /// alias, while what the query tags stays.
        the_go_read_offs_run_only_for_the_go_language:
            assert_defs_read_as(
                "go",
                crate::go_definition_sources::GO_DEFINITIONS_SOURCE,
                Lang::Rust,
                &[8, 9],
                &[
                    (8, "Shape", Kind::Type),
                    (8, "side", Kind::Field),
                    (8, "x", Kind::Field),
                    (8, "y", Kind::Field),
                ],
            );
        /// The C# read-offs are selected by the language `extract` is given: the fixture read
        /// under the C# grammar and query as another language makes no operator, conversion
        /// operator or indexer, while what the query tags stays, the destructor at the leaf
        /// its node gives it.
        the_csharp_read_offs_run_only_for_the_csharp_language:
            assert_defs_read_as(
                "cs",
                crate::csharp_definition_sources::CSHARP_DEFINITIONS_SOURCE,
                Lang::Rust,
                &[13, 14, 15, 16],
                &[(13, "~Foo", Kind::Method)],
            );
    }

    /// `src`, read under the grammar and query registered for `ext` as the language `lang`,
    /// holds exactly the definitions `expected` on `lines`.
    fn assert_defs_read_as(
        ext: &str,
        src: &str,
        lang: Lang,
        lines: &[u32],
        expected: &[(u32, &str, Kind)],
    ) {
        let entry = crate::symbol_index::registered(ext);
        let fs = extract(src, lang, entry.tags().unwrap()).unwrap();
        let on_lines: Vec<_> = crate::symbol_index::defs_by_line(&fs)
            .into_iter()
            .filter(|(line, _, _)| lines.contains(line))
            .collect();
        assert_eq!(on_lines, expected);
    }

    /// The attribute walk starts below the root: a file that is one mod, its range the root's
    /// own, still reads the inner attribute its body opens with, so the mod and what it holds
    /// are test code.
    #[test]
    fn a_definition_spanning_the_whole_file_is_still_read_for_its_inner_test_attribute() {
        let fs = crate::symbol_index::extracted("rs", "mod t { #![cfg(test)] fn h() {} }");
        assert_eq!(
            crate::symbol_index::test_code_by_line(&fs).0,
            vec![(1, "h"), (1, "t")]
        );
    }

    crate::test_cases! {
        /// A TEST REGION IS EVERY TEST-ATTRIBUTED RANGE (spec 116 criterion 11): a
        /// `#[cfg(test)] const _` the name filter drops makes the fn it holds and that fn's
        /// reference test, while an unattributed `const _`'s fn and a `#[cfg(unix)]` fn stay
        /// production.
        a_test_attributed_definition_the_name_filter_drops_makes_what_it_holds_test:
            assert_test_code(
                "\
#[cfg(test)]
const _: () = {
    fn helper() {
        real();
    }
};
const _: () = {
    fn kept() {
        real();
    }
};
fn real() {}
#[cfg(unix)]
fn f() {}
",
                &[(3, "helper")],
                &[(4, "real")],
            );
        /// A TEST REGION IS EVERY TEST-ATTRIBUTED RANGE (spec 116 criterion 11): a
        /// `#[cfg(test)] extern "C"` block, which yields no definition of its own, makes the
        /// fn it holds test, while an unattributed extern block's fn stays production.
        a_test_attributed_extern_block_makes_what_it_holds_test:
            assert_test_code(
                "\
#[cfg(test)]
extern \"C\" {
    fn f();
}
extern \"C\" {
    fn g();
}
",
                &[(3, "f")],
                &[],
            );
        /// A TEST REGION IS EVERY TEST-ATTRIBUTED RANGE (spec 116 criterion 11): a file opening
        /// `#![cfg(test)]` is test code whole, its second fn, its `mod x;` and every reference
        /// included, not only the item after the attribute.
        a_file_opening_an_inner_cfg_test_is_test_code_whole:
            assert_test_code(
                "\
#![cfg(test)]
fn first() {}
fn second() {
    first();
}
mod x;
",
                &[(2, "first"), (3, "second"), (6, "x")],
                &[(4, "first")],
            );
        /// A file opening an OUTER `#[cfg(test)] use x;` opens no file-wide test region: the
        /// attribute gates the `use` alone, so its own reference is test code (spec 117) while
        /// the fns after it and their references stay production.
        a_file_opening_a_test_attributed_use_keeps_its_fns_production:
            assert_test_code(
                "\
#[cfg(test)]
use x;
fn a() {}
fn b() {
    a();
}
",
                &[],
                &[(2, "x")],
            );
        /// A file opening an OUTER `#[cfg(test)] mod tests;` is no test region: the attribute
        /// makes the `mod` test alone, so the fns after it and their references stay production.
        a_file_opening_a_test_attributed_mod_declaration_keeps_its_fns_production:
            assert_test_code(
                "\
#[cfg(test)]
mod tests;
fn a() {}
fn b() {
    a();
}
",
                &[(2, "tests")],
                &[],
            );
    }

    /// The Rust source `src`, read through the registered grammar and query, marks exactly the
    /// definitions `defs` and the references `refs` test code, each as `(line, name)`.
    fn assert_test_code(src: &str, defs: &[(u32, &str)], refs: &[(u32, &str)]) {
        let fs = crate::symbol_index::extracted("rs", src);
        assert_eq!(
            crate::symbol_index::test_code_by_line(&fs),
            (defs.to_vec(), refs.to_vec())
        );
    }

    crate::test_cases! {
        /// `is_declaration` is consulted for a function, method or constructor only: a
        /// signature node an injected query tags as another kind keeps that kind.
        a_signature_node_tagged_as_no_function_keeps_its_tagged_kind:
            assert_required_fn_lowers("constant", Kind::Constant);
        /// `is_declaration` is consulted for a method as for a function: a signature node an
        /// injected query tags a method is a declaration.
        a_signature_node_tagged_a_method_is_a_declaration:
            assert_required_fn_lowers("method", Kind::Declaration);
    }

    /// A trait's one required fn, `m`, lowers to exactly one definition, of `kind`, under an
    /// injected query that tags its signature node a definition of the tag category `category`.
    fn assert_required_fn_lowers(category: &str, kind: Kind) {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let fs = extract(
            "trait T { fn m(&self); }\n",
            Lang::Rust,
            &compiled(
                &language,
                &format!(
                    "(function_signature_item name: (identifier) @name) @definition.{category}"
                ),
            ),
        )
        .unwrap();
        assert_eq!(crate::symbol_index::defs_by_line(&fs), vec![(1, "m", kind)]);
    }

    /// OF THE MATCHES NAMING ONE NODE, THE EARLIEST PATTERN MAKES ITS TAG, ONE YIELDED ALREADY
    /// INCLUDED: `f`'s plain pattern and its body pattern name one node, and the body pattern's
    /// match comes past the reference `T` its parameter names, so `f`'s tag is yielded before it.
    /// `f` is one definition, of the kind of whichever pattern each row's query puts first.
    #[test]
    fn the_earliest_pattern_names_a_node_whose_tag_was_yielded() {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let plain = "(function_item name: (identifier) @name) @definition.function";
        let body = "(function_item name: (identifier) @name body: (block (call_expression))) \
                    @definition.constant";
        let rows = [
            ("the body pattern first", [body, plain], Kind::Constant),
            ("the plain pattern first", [plain, body], Kind::Function),
        ];
        for (what, [first, second], kind) in rows {
            let query = format!("{first}\n{second}\n(type_identifier) @name @reference.type");
            let fs = extract(
                "fn f(x: T) { g() }\n",
                Lang::Rust,
                &compiled(&language, &query),
            )
            .unwrap();
            assert_eq!(
                crate::symbol_index::defs_by_line(&fs),
                vec![(1, "f", kind)],
                "{what}"
            );
        }
    }

    /// The symbols the Rust grammar extracts from `src`.
    fn rust_symbols(src: &str) -> FileSymbols {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        extract(
            src,
            Lang::Rust,
            &compiled(&language, tree_sitter_rust::TAGS_QUERY),
        )
        .unwrap()
    }

    /// Each `(name, is_test, why)` of `expected` names a definition of the Rust source `src` and
    /// whether it is marked test code; returns the extracted symbols.
    fn assert_defs_marked_test(src: &str, expected: &[(&str, bool, &str)]) -> FileSymbols {
        let fs = rust_symbols(src);
        for (name, is_test, why) in expected {
            let def = fs
                .defs
                .iter()
                .find(|d| d.name == *name)
                .unwrap_or_else(|| panic!("no def named {name:?}; got {:?}", fs.defs));
            assert_eq!(def.is_test, *is_test, "{name}: {why}");
        }
        fs
    }

    #[test]
    fn test_annotated_definitions_and_everything_nested_inside_them_are_marked_is_test() {
        // Spec 86 criterion 1's own fixture shape: product code alongside a `#[cfg(test)]` module
        // that itself holds a plain, UNATTRIBUTED helper and a `#[test]` function. A `#[test]`
        // function, a `#[cfg(test)]` module, and everything - definitions AND references - nested
        // inside either, are marked `is_test`; product code (and a reference PRODUCT code makes)
        // stays `is_test: false`.
        let src = "\
fn product() {
    helper_call();
}

#[cfg(test)]
mod tests {
    // A plain helper with NO attribute of its own - still test code, by CONTAINMENT inside the
    // cfg(test) module, not by its own annotation.
    fn helper() {
        product();
    }

    #[test]
    fn it_works() {
        helper();
    }
}
";
        let fs = assert_defs_marked_test(
            src,
            &[
                ("product", false, "product code is never test code"),
                ("tests", true, "the #[cfg(test)] module itself is test code"),
                (
                    "helper",
                    true,
                    "a plain helper with no attribute of its own is test code by CONTAINMENT \
                     inside the cfg(test) module",
                ),
                ("it_works", true, "a #[test] function is test code"),
            ],
        );

        // References: the call inside product code is not test code; the calls inside the
        // (transitively) test-scoped `helper`/`it_works` bodies are.
        let ref_is_test = |name: &str, line: u32| {
            fs.refs
                .iter()
                .find(|r| r.name == name && r.line == line)
                .unwrap_or_else(|| panic!("no ref {name:?}@{line}; got {:?}", fs.refs))
                .is_test
        };
        assert!(
            !ref_is_test("helper_call", 2),
            "a reference from product code is not test code"
        );
        assert!(
            ref_is_test("product", 10),
            "a reference from the unattributed helper nested in cfg(test) is test code"
        );
        assert!(
            ref_is_test("helper", 15),
            "a reference from the #[test] function is test code"
        );
    }

    crate::test_cases! {
        /// `#[cfg(all(test, feature = "x"))]` is the exact shape this repository's own source
        /// uses (e.g. a `#[cfg(all(test, feature = "symbols"))] mod tests` gate) - a compound
        /// predicate naming `test` as one of several conjuncts must still be recognized.
        /// Conversely a similarly-spelled but DISTINCT token (`testing`) must never
        /// false-positive: `test` is matched as a whole word, never a substring.
        cfg_predicates_naming_test_are_recognized_and_similarly_spelled_tokens_are_not:
            assert_defs_marked_test(
                "\
#[cfg(all(test, feature = \"x\"))]
fn compound_predicate() {}

#[cfg(feature = \"testing\")]
fn similarly_spelled_feature_is_not_a_test() {}

#[allow(dead_code)]
#[cfg(test)]
fn a_stacked_non_test_attribute_above_does_not_hide_the_real_one() {}
",
                &[
                    (
                        "compound_predicate",
                        true,
                        "#[cfg(all(test, ..))] names the test token as one conjunct and must match",
                    ),
                    (
                        "similarly_spelled_feature_is_not_a_test",
                        false,
                        "\"testing\" is a distinct token from \"test\" and must never false-positive",
                    ),
                    (
                        "a_stacked_non_test_attribute_above_does_not_hide_the_real_one",
                        true,
                        "every attribute in the stack is inspected, not just the one nearest the item",
                    ),
                ],
            );
        /// Round-2 regression (review REJECT adj-u86c1-verdict-reject / adv-u86c1-cfg-predicate-
        /// negation-and-cfg-attr-inverted): the token scan named `test` as a standalone word with
        /// zero cfg-predicate structure, so it wrongly folded two common, ALWAYS-product Rust
        /// idioms to `is_test: true`. `#[cfg(not(test))]` is the PRODUCTION-only half of a
        /// dual-cfg mock construct: the item it guards is definitionally the one that SHIPS
        /// (compiled whenever `test` is NOT set). `cfg_attr` never gates compilation of the
        /// tagged item itself - it only conditionally attaches the inner attribute - so the item
        /// is ALWAYS compiled regardless of what its predicate names.
        negated_and_cfg_attr_predicates_naming_test_do_not_mark_the_item_test:
            assert_defs_marked_test(
                "\
#[cfg(not(test))]
fn real_client() {}

#[cfg_attr(test, derive(Debug))]
struct RealConfig;
",
                &[
                    (
                        "real_client",
                        false,
                        "#[cfg(not(test))] guards the production half of a dual-cfg construct - \
                         never test code",
                    ),
                    (
                        "RealConfig",
                        false,
                        "cfg_attr's predicate governs the inner attribute, not the tagged item's \
                         own compilation",
                    ),
                ],
            );
        /// Round-6 mutation testing finding: `predicate_group_facts`'s `not` arm used to (in an
        /// earlier version of this fix) invert its inner predicate's answer UNCONDITIONALLY -
        /// sound only when the inner predicate is built purely from `test` (a
        /// `not(test)`/`not(not(test))`/... chain), but wrongly also applied to a `not(P)`
        /// wrapping an UNRELATED atom. `feature = "x"`'s own truth is independent of `test`
        /// altogether (on or off regardless of `test`'s value), so `not(feature = "x")` compiles
        /// whenever `feature` is OFF - in EITHER a test or a non-test build - and must never be
        /// marked test code, exactly as an item under an ordinary, un-negated
        /// `#[cfg(feature = "x")]` never is.
        a_not_wrapping_a_non_test_atom_never_marks_the_item_test: assert_defs_marked_test(
            "\
#[cfg(not(feature = \"x\"))]
fn real_client() {}

#[cfg(not(not(test)))]
fn double_negation_is_test_only() {}
",
            &[
                (
                    "real_client",
                    false,
                    "not(feature = \"x\") is independent of test altogether - never test code",
                ),
                (
                    "double_negation_is_test_only",
                    true,
                    "not(not(test)) cancels back to test-only - a PURE test predicate, so \
                     inversion is sound here and must still recognize it as test code",
                ),
            ],
        );
        /// Round-3 regression (review REJECT adj-u86c1-verdict-reject round 2, findings
        /// arch-u86c1-r2-compound-not-predicate-still-marks-product-code-test and
        /// sdet-u86c1-r2-cfg-predicate-fix-does-not-generalize-to-nested-negation-or-any): round
        /// 2's fix only special-cased a `not(..)` wrapping the WHOLE predicate. A `not(test)`
        /// nested as a sub-clause of `all(..)`, or a `test` disjunct sitting alongside a non-test
        /// one inside `any(..)`, both fell through the flat token scan and were wrongly folded to
        /// `is_test: true`, excluding real product items from the graph.
        compound_predicates_with_nested_negation_or_a_non_test_disjunct_do_not_mark_the_item_test:
            assert_defs_marked_test(
                "\
#[cfg(all(not(test), feature = \"x\"))]
fn dual_cfg_mock_production_half() {}

#[cfg(any(debug_assertions, test))]
fn debug_only_helper_that_ships_in_every_non_release_build() {}
",
                &[
                    (
                        "dual_cfg_mock_production_half",
                        false,
                        "not(test) nested inside all(..) still means the item compiles whenever \
                         test is NOT set - the production half of a dual-cfg construct, never \
                         test code",
                    ),
                    (
                        "debug_only_helper_that_ships_in_every_non_release_build",
                        false,
                        "any(debug_assertions, test) gives the item a path to compile with test \
                         unset - it is not test-only even though the predicate names the test \
                         token",
                    ),
                ],
            );
        /// Round-3 regression (review REJECT adj-u86c1-verdict-reject round 2, finding
        /// adv-u86c1-r2-trailing-comment-severs-the-attribute-stack-scan): a same-line `//`
        /// comment after the attribute's closing `]` made `strip_suffix(']')` fail on the whole
        /// line, hit the else-arm `break`, and stopped the upward scan immediately - so a
        /// `#[cfg(test)]` module with a trailing same-line comment on its own attribute was never
        /// recognized as self-attributed test, and the whole module (and everything nested inside
        /// it) leaked into the graph as ordinary product code.
        a_trailing_same_line_comment_on_a_cfg_test_attribute_does_not_sever_the_scan:
            assert_defs_marked_test(
                "\
fn product() {}

#[cfg(test)] // module gate, trailing comment
mod tests {
    fn helper() {}

    #[test]
    fn it_works() {}
}
",
                &[
                    ("product", false, "product code is never test code"),
                    (
                        "tests",
                        true,
                        "the #[cfg(test)] module is still recognized as self-attributed test \
                         despite the trailing same-line comment on its attribute",
                    ),
                    (
                        "helper",
                        true,
                        "an unattributed helper nested inside the trailing-commented cfg(test) \
                         module is test code by containment",
                    ),
                    ("it_works", true, "a #[test] function is test code"),
                ],
            );
        /// Round-5 regression (review REJECT adj-u86c1-verdict-reject round 4, finding
        /// adv-u86c1-r4-inner-cfg-test-attribute-not-recognized): `preceded_by_test_attribute`'s
        /// sibling walk matched only the OUTER `attribute_item` shape (`#[cfg(test)] mod tests {
        /// .. }`, the attribute a sibling BEFORE the mod). The equally idiomatic INNER-attribute
        /// form - `mod tests { #![cfg(test)] fn helper() {} }`, where the attribute is the FIRST
        /// node INSIDE the mod's own body instead - parses to a distinct grammar kind,
        /// `inner_attribute_item` (verified against the real parsed tree: `mod_item body:
        /// declaration_list(inner_attribute_item, function_item)`), which the match fell through
        /// to its `_ => break` arm on, silently treating both the mod and its plain nested helper
        /// as ordinary product code.
        ///
        /// Two distinct gaps, both closed here: (1) `helper` is a normal SIBLING of the inner
        /// attribute inside the mod's declaration_list, so it is caught the same way an
        /// outer-attributed item's sibling stack already was - `inner_attribute_item` added to the
        /// existing sibling-walk match arm. (2) the mod ITSELF has no preceding sibling at all (the
        /// attribute lives inside its own body, not before it), so the sibling walk alone can never
        /// self-attribute it; `leading_inner_test_attribute` closes this by checking whether the
        /// definition's own body OPENS with a test-naming inner attribute, mirroring Rust's actual
        /// semantic (an inner attribute governs the item whose body contains it).
        an_inner_cfg_test_attribute_marks_its_enclosing_module_and_the_module_marks_its_children:
            assert_defs_marked_test(
                "\
mod tests {
    #![cfg(test)]

    // A plain helper with NO attribute of its own - still test code, both by its own inner-
    // attribute-preceded sibling position AND by containment inside the now-self-attributed mod.
    fn helper() {
        product();
    }
}

fn product() {}
",
                &[
                    (
                        "tests",
                        true,
                        "a mod whose OWN body opens with #![cfg(test)] is self-attributed test \
                         code, exactly as the equivalent outer #[cfg(test)] mod form already is",
                    ),
                    (
                        "helper",
                        true,
                        "a plain helper with no attribute of its own, sitting inside a \
                         #![cfg(test)]-gated mod's body, is test code - by direct sibling \
                         position and by containment alike",
                    ),
                    ("product", false, "product code is never test code"),
                ],
            );
    }

    #[test]
    fn comma_separated_groups_keeps_a_nested_parenthesized_comma_grouped_and_splits_only_the_outer_one(
    ) {
        // Structural analogue of the round 1-3 text scan's own depth-tracking property, now
        // proven against a real parsed tree rather than a hand-rolled character loop: a comma
        // nested one level deeper than the group being split (`all(x, y)`'s own internal comma,
        // itself already isolated into a nested `token_tree` child by the grammar) must never
        // count as a split point for the OUTER group - only the comma directly among the outer
        // group's own children does. Reached by parsing `#[cfg(any(all(x, y), z))]` and reading
        // `any`'s own argument list, `"(all(x, y), z)"` - the exact shape `predicate_group_names_
        // test`'s `all`/`any` case recurses into via this same function.
        let src = "#[cfg(any(all(x, y), z))]\nfn f() {}\n";
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(src, None).unwrap();
        let root = tree.root_node();
        let attribute_item = root.named_child(0).expect("the leading attribute_item");
        let attribute = attribute_item
            .named_child(0)
            .expect("attribute_item's sole named child is the attribute node");
        let cfg_args = attribute
            .child_by_field_name("arguments")
            .expect("cfg's own parenthesized arguments");
        // cfg always has exactly one top-level group: [identifier("any"), token_tree(the rest)].
        let any_group = comma_separated_groups(cfg_args)
            .into_iter()
            .next()
            .expect("cfg(..) has exactly one top-level group");
        let any_args = any_group[1];
        assert_eq!(any_args.kind(), "token_tree", "any's own argument list");

        let groups = comma_separated_groups(any_args);
        assert_eq!(
            groups.len(),
            2,
            "\"all(x, y), z\" splits into exactly 2 top-level groups; the comma nested inside \
             all(x, y)'s own parens must never count as a split point, got {groups:?}"
        );
        assert_eq!(groups[0][0].utf8_text(src.as_bytes()).unwrap(), "all");
        assert_eq!(groups[1][0].utf8_text(src.as_bytes()).unwrap(), "z");
    }

    /// A tags query capturing what the tags reading does not read fails to compile, naming the
    /// capture: the upstream C# query's last pattern captures a bare `@module`, the reason the
    /// registry authors its own C# query.
    #[test]
    fn a_capture_the_tags_reading_does_not_read_fails_to_compile() {
        let language: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
        let msg = CompiledTags::compile(&language, tree_sitter_c_sharp::TAGS_QUERY, &[], &[])
            .err()
            .expect("a bare @module capture fails to compile");
        assert_eq!(
            msg,
            "symbols: tags config: the capture @module is not one a tags query makes: @name, \
             @doc, @definition.*, @reference.*, @qualifier.path or @qualifier.member"
        );
    }

    /// THE PREDICATE (spec 137): `compile` keeps each `#within?` of a pattern as a [`WithinWalk`]
    /// of its capture's index and its kind, in the order the pattern writes them, under the
    /// pattern's index in [`CompiledTags::within_walks`]; a pattern with none holds no walk.
    #[test]
    fn compile_keeps_each_within_as_a_walk_of_its_capture_and_kind() {
        let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
        let walk = |capture, kind| WithinWalk { capture, kind };
        // (why, the query, each pattern's walks by pattern index)
        let table: [(&str, &str, Vec<Vec<WithinWalk>>); 3] = [
            (
                "one: the second pattern's walk from @name, capture 1 after @reference.call",
                "((identifier) @reference.call @name) \
                 ((identifier) @reference.type @name (#within? @name \"type\"))",
                vec![vec![], vec![walk(1, "type")]],
            ),
            (
                "two on one pattern, from @name (capture 1) and @qualifier.member (capture 0)",
                "((attribute object: (identifier) @qualifier.member attribute: (identifier) @name) \
                 @reference.type (#within? @name \"type\") (#within? @qualifier.member \"module\"))",
                vec![vec![walk(1, "type"), walk(0, "module")]],
            ),
            (
                "none: a text predicate is no walk",
                "((identifier) @name @reference.call) \
                 ((identifier) @name @reference.type (#match? @name \"^[A-Z]\"))",
                vec![vec![], vec![]],
            ),
        ];
        for (why, query, walks) in table {
            assert_eq!(compiled(&language, query).within_walks, walks, "{why}");
        }
    }

    /// THE COMPILE CHECKS (spec 137): `compile` refuses, with its named error under the
    /// tags-config prefix, an operator a tags query does not take (a misspelt one, `#set!`,
    /// `#is?`, `#is-not?`), a `#within?` that is not a capture and a kind, one that walks from a
    /// capture its pattern does not make exactly once, and one naming no named kind of the
    /// grammar or a supertype; and compiles `#strip!`, `#select-adjacent!`, `#set-adjacent!` and a
    /// well-formed `#within?`, `"ERROR"` included. Each refusal row holds one defect.
    #[test]
    fn compile_refuses_what_no_walk_can_mean() {
        let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
        const SHAPE: &str = "symbols: tags config: #within? takes a capture and a kind:";
        let once = |capture: &str| {
            format!(
                "symbols: tags config: #within? walks from @{capture}, which its pattern does not \
                 capture once"
            )
        };
        let on_name =
            |predicates: &str| format!("((identifier) @name @reference.call {predicates})");
        let not_taken = |operator: &str| {
            format!(
                "symbols: tags config: the predicate #{operator} is not one a tags query takes: \
                 #within?, #strip!, #select-adjacent!, #set-adjacent! or a text predicate"
            )
        };
        let no_kind = |kind: &str| {
            format!(
                "symbols: tags config: #within? names `{kind}`, which is no named kind of the \
                 grammar"
            )
        };
        let in_arguments = |quantified: &str| {
            format!(
                "(call function: (identifier) @reference.call arguments: (argument_list \
                 {quantified}) (#within? @name \"module\"))"
            )
        };
        // (why, the query, the refusal or None when it compiles)
        let table: [(&str, String, Option<String>); 29] = [
            (
                "a misspelt #match?",
                on_name("(#mtach? @name \"^A\")"),
                Some(not_taken("mtach?")),
            ),
            ("#set!", on_name("(#set! k)"), Some(not_taken("set!"))),
            ("#is?", on_name("(#is? local)"), Some(not_taken("is?"))),
            (
                "#is-not?",
                on_name("(#is-not? local)"),
                Some(not_taken("is-not?")),
            ),
            (
                "a first argument that is not a capture",
                on_name("(#within? \"type\" \"type\")"),
                Some(format!("{SHAPE} its first argument is not a capture")),
            ),
            (
                "no argument at all",
                on_name("(#within?)"),
                Some(format!("{SHAPE} its first argument is not a capture")),
            ),
            (
                "a missing second argument",
                on_name("(#within? @name)"),
                Some(format!("{SHAPE} it names no kind")),
            ),
            (
                "a capture as the second argument",
                on_name("(#within? @name @name)"),
                Some(format!("{SHAPE} its kind is a capture")),
            ),
            (
                "three arguments",
                on_name("(#within? @name \"type\" \"module\")"),
                Some(format!("{SHAPE} it takes no third argument")),
            ),
            (
                "a kind the grammar lacks",
                on_name("(#within? @name \"nope\")"),
                Some(no_kind("nope")),
            ),
            (
                "the end symbol, kind 0, which node_kind_for_id names",
                on_name("(#within? @name \"end\")"),
                Some(no_kind("end")),
            ),
            (
                "a prefix of ERROR",
                on_name("(#within? @name \"ERR\")"),
                Some(no_kind("ERR")),
            ),
            (
                "the empty string",
                on_name("(#within? @name \"\")"),
                Some(no_kind("")),
            ),
            (
                "a supertype kind",
                on_name("(#within? @name \"expression\")"),
                Some(
                    "symbols: tags config: #within? names the supertype `expression`, which no \
                     node is"
                        .into(),
                ),
            ),
            (
                "a capture inside an optional group",
                in_arguments("((identifier) @name)?"),
                Some(once("name")),
            ),
            (
                "a capture repeated one or more times",
                in_arguments("(identifier)+ @name"),
                Some(once("name")),
            ),
            (
                "a capture repeated zero or more times",
                in_arguments("(identifier)* @name"),
                Some(once("name")),
            ),
            (
                "a capture only another pattern makes",
                "((identifier) @name @reference.call) ((string) @doc (#within? @name \"module\"))"
                    .into(),
                Some(once("name")),
            ),
            (
                "an optional capture other than @name, named in the refusal",
                on_name("(string)? @doc (#within? @doc \"module\")"),
                Some(once("doc")),
            ),
            (
                "a misspelt operator after a well-formed #within?",
                on_name("(#within? @name \"type\") (#mtach? @name \"^A\")"),
                Some(not_taken("mtach?")),
            ),
            (
                "a malformed #within? after a well-formed one",
                on_name("(#within? @name \"type\") (#within? @name)"),
                Some(format!("{SHAPE} it names no kind")),
            ),
            ("#strip!", on_name("(#strip! @name \"^_\")"), None),
            (
                "#select-adjacent!",
                on_name("(#select-adjacent! @name @reference.call)"),
                None,
            ),
            (
                "#set-adjacent!",
                on_name("(#set-adjacent! @name @reference.call)"),
                None,
            ),
            (
                "a well-formed #within?",
                on_name("(#within? @name \"type\")"),
                None,
            ),
            (
                "ERROR itself, a named kind",
                on_name("(#within? @name \"ERROR\")"),
                None,
            ),
            (
                "two well-formed #within? on one pattern",
                on_name("(#within? @name \"type\") (#within? @name \"module\")"),
                None,
            ),
            ("a text predicate", on_name("(#match? @name \"^A\")"), None),
            ("no predicate", on_name(""), None),
        ];
        for (why, query, refusal) in table {
            assert_eq!(
                CompiledTags::compile(&language, &query, &[], &[]).err(),
                refusal,
                "{why}"
            );
        }
    }

    /// THE PREDICATE (spec 137): `walk_stands` keeps a match when, for each walk of its pattern,
    /// some ancestor of the captured node, that node excluded and the root included, is of the
    /// walk's kind, and drops any other; a match walks only its own pattern's walks, each from the
    /// capture it names. Each row reads every match of its query over its source, in match order,
    /// as its first capture's text and whether the match stands.
    #[test]
    fn a_walk_stands_only_inside_its_kind() {
        let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let on_name = |predicates: &str| format!("((identifier) @name {predicates})");
        let in_list = on_name("(#within? @name \"list\")");
        let in_call = |predicates: &str| {
            format!(
                "(call function: (identifier) @reference.call arguments: (argument_list \
                 (identifier) @name) {predicates})"
            )
        };
        // `x` inside 199 lists inside one set inside 200 lists: the set is 200 levels above `x`,
        // and the descent from the root crosses 202 levels of no set to reach it.
        let deep = format!(
            "{}{{{}x{}}}{}\n",
            "[".repeat(200),
            "[".repeat(199),
            "]".repeat(199),
            "]".repeat(200)
        );
        // (why, the query, the source, each match's first capture text and whether it stands)
        let table = [
            (
                "the kind as the parent",
                in_list.clone(),
                "[x]\n",
                vec![("x", true)],
            ),
            (
                "the kind two hundred levels up",
                on_name("(#within? @name \"set\")"),
                deep.as_str(),
                vec![("x", true)],
            ),
            (
                "a nearer and a farther ancestor both of the kind",
                in_list.clone(),
                "[[x]]\n",
                vec![("x", true)],
            ),
            (
                "the kind as the root, which the walk tests",
                on_name("(#within? @name \"module\")"),
                "x\n",
                vec![("x", true)],
            ),
            (
                "no ancestor of the kind",
                in_list.clone(),
                "(x)\n",
                vec![("x", false)],
            ),
            (
                "each match walks its own pattern's walks: the first pattern has none",
                format!("((identifier) @name) {in_list}"),
                "(x)\n",
                vec![("x", true), ("x", false)],
            ),
            (
                "a walk from the pattern's second capture, not its first",
                in_call("(#within? @name \"argument_list\")"),
                "f(x)\n",
                vec![("f", true)],
            ),
            (
                "a walk from capture index 1, the first capture of its match",
                format!("((identifier) @reference.call) {in_list}"),
                "[x]\n",
                vec![("x", true), ("x", true)],
            ),
            (
                "two walks from two captures, each deciding alone: @reference.call's first",
                in_call("(#within? @reference.call \"list\") (#within? @name \"argument_list\")"),
                "[f(x)]\nf(x)\n",
                vec![("f", true), ("f", false)],
            ),
            (
                "two walks from two captures, each deciding alone: @name's first",
                in_call("(#within? @name \"argument_list\") (#within? @reference.call \"list\")"),
                "[f(x)]\nf(x)\n",
                vec![("f", true), ("f", false)],
            ),
            (
                "a parent of the kind spanning exactly the captured node",
                on_name("(#within? @name \"type\")"),
                "x: Box\n",
                vec![("x", false), ("Box", true)],
            ),
            (
                "a captured node of the kind with none above it",
                "((list) @name (#within? @name \"list\"))".into(),
                "[x]\n",
                vec![("[x]", false)],
            ),
            (
                "a captured root, of the kind",
                "((module) @name (#within? @name \"module\"))".into(),
                "x\n",
                vec![("x\n", false)],
            ),
            (
                "two #within? on one pattern: the second failing, the first, then both standing",
                on_name("(#within? @name \"list\") (#within? @name \"set\")"),
                "[x]\n{y}\n[{z}]\n",
                vec![("x", false), ("y", false), ("z", true)],
            ),
        ];
        for (why, query, source, verdicts) in table {
            let tags = compiled(&language, &query);
            let tree = parser.parse(source, None).unwrap();
            let root = tree.root_node();
            let mut cursor = tree_sitter::QueryCursor::new();
            let mut matches = cursor.matches(&tags.query, root, source.as_bytes());
            let mut read = Vec::new();
            while let Some(found) = matches.next() {
                let text = found.captures[0].node.utf8_text(source.as_bytes());
                read.push((text.unwrap(), tags.walk_stands(found, root)));
            }
            assert_eq!(read, verdicts, "{why}");
        }
    }

    /// THE DROP (spec 137): `tags_in` skips a match whose walk drops before its captures are
    /// read, so it makes no tag, never replaces a later pattern's tag on its name node, and gives
    /// no file doc, while a match whose walk stands makes its tag and gives its doc as before.
    /// Each row reads every tag over its source as its leaf's text and its definition kind (`None`
    /// for a reference), and the file doc as its text.
    #[test]
    fn a_dropped_match_leaves_no_trace() {
        let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let later = "((identifier) @name @reference.call)";
        let doc_in_list = "((comment) @doc (#within? @doc \"list\"))";
        // (why, the query, the source, each tag's leaf text and definition kind, the file doc)
        type Row = (
            &'static str,
            String,
            &'static str,
            Vec<(&'static str, Option<Kind>)>,
            Option<&'static str>,
        );
        let table: [Row; 6] = [
            (
                "a dropped earlier pattern and a kept later pattern naming one name node",
                format!(
                    "((identifier) @name @definition.function (#within? @name \"list\"))\n{later}"
                ),
                "[x]\ny\n",
                vec![("x", Some(Kind::Function)), ("y", None)],
                None,
            ),
            (
                "a dropped earlier pattern whose tagged node spans past its name",
                format!(
                    "((call function: (identifier) @name) @definition.function \
                     (#within? @name \"list\"))\n{later}"
                ),
                "[f(x)]\ng(y)\n",
                vec![
                    ("f", Some(Kind::Function)),
                    ("x", None),
                    ("g", None),
                    ("y", None),
                ],
                None,
            ),
            (
                "a dropped earlier pattern whose match comes after the later pattern's tag",
                format!(
                    "((call function: (identifier) @name arguments: (argument_list)) \
                     @definition.function (#within? @name \"list\"))\n{later}"
                ),
                "[f(x)]\ng(y)\n",
                vec![
                    ("f", Some(Kind::Function)),
                    ("x", None),
                    ("g", None),
                    ("y", None),
                ],
                None,
            ),
            (
                "a dropped match holding a doc capture and no tagged capture",
                doc_in_list.into(),
                "# a\nx\n",
                vec![],
                None,
            ),
            (
                "a dropped doc match ahead of a kept one, which gives the file doc",
                doc_in_list.into(),
                "# a\n[# b\n]\n",
                vec![],
                Some("# b"),
            ),
            (
                "a kept match, which makes its tag as before",
                "((identifier) @name @definition.function (#within? @name \"list\"))".into(),
                "[x]\n",
                vec![("x", Some(Kind::Function))],
                None,
            ),
        ];
        for (why, query, source, expected_tags, expected_doc) in table {
            let tags = compiled(&language, &query);
            let tree = parser.parse(source, None).unwrap();
            let (found, file_doc) = tags.tags_in(tree.root_node(), source);
            let found: Vec<_> = found
                .iter()
                .map(|tag| {
                    let kind = match tag.role {
                        TagRole::Definition(kind) => Some(kind),
                        TagRole::Reference(_) => None,
                    };
                    (&source[tag.leaf.clone()], kind)
                })
                .collect();
            assert_eq!(found, expected_tags, "{why}");
            assert_eq!(file_doc.map(|doc| &source[doc]), expected_doc, "{why}");
        }
    }

    /// THE LEAF SPLIT (spec 117, CAPTURES): a C# base type the fixture query names whole is a
    /// reference to its last leaf, qualified by the text before that leaf's separator. The text
    /// of a type-argument kind is left out of a separator and kept in a qualifier
    /// (`Outer<T>.Inner`), a comment inside the chain is left out of both (`Ns./*x*/IShape`,
    /// `Ns /* c */ . IShape`), a separator and a qualifier are read trimmed (`Ns . IShape`), and
    /// the last separator decides a path or a member access (`global::Ns.IShape`). A name whose
    /// leaves meet with no separator between them (`int[]`) is no chain and names no reference,
    /// and neither is one whose every named child is of a type-argument kind.
    #[test]
    fn a_reference_name_splits_to_its_last_leaf_and_the_qualifier_before_it() {
        let language: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
        let query = "(class_declaration (base_list (_) @name)) @reference.type";
        let member = |name: &str| Some(qualifier(name, false));
        // (the type-argument kinds the query is compiled with, the source, the references'
        // names and qualifiers)
        type Row = (
            &'static [&'static str],
            &'static str,
            Vec<(&'static str, Option<Qualifier>)>,
        );
        let table: [Row; 7] = [
            (
                &["type_argument_list"],
                "class A : Outer<T>.Inner { }\n",
                vec![("Inner", member("Outer<T>"))],
            ),
            (
                &["type_argument_list"],
                "class A : Ns . IShape { }\n",
                vec![("IShape", member("Ns"))],
            ),
            (
                &["type_argument_list"],
                "class A : Ns./*x*/IShape { }\n",
                vec![("IShape", member("Ns"))],
            ),
            (
                &["type_argument_list"],
                "class A : Ns /* c */ . IShape { }\n",
                vec![("IShape", member("Ns"))],
            ),
            (
                &["type_argument_list"],
                "class A : global::Ns.IShape { }\n",
                vec![("IShape", member("global::Ns"))],
            ),
            (&["type_argument_list"], "class A : int[] { }\n", vec![]),
            (&["identifier"], "class A : Ns.IShape { }\n", vec![]),
        ];
        for (type_arguments, source, expected) in table {
            let tags = compiled_splitting(&language, query, type_arguments);
            let symbols = extract(source, Lang::CSharp, &tags).expect("the source extracts");
            let found: Vec<(&str, Option<Qualifier>)> = symbols
                .refs
                .iter()
                .map(|r| (r.name.as_str(), r.qualifier.clone()))
                .collect();
            assert_eq!(found, expected, "{source:?} under {type_arguments:?}");
        }
    }

    /// RUST WRITES THE QUALIFIER (spec 117, RUST REFERENCES): a Rust call is qualified by the
    /// path segment before its leaf when that segment starts uppercase, generics and turbofish
    /// stripped, by the trait of a qualified-self path, and by `Self`'s enclosing impl's self
    /// type, generics stripped, or inside a trait body the trait; a call whose receiver is exactly
    /// `self` is a member access qualified by that same type or trait, the innermost impl or trait
    /// enclosing the call the one that qualifies it. A lowercase segment, a `self` or `super`
    /// path, a bracketed type naming no trait, any other receiver, an enclosing generic parameter
    /// (a blanket impl's self type among them), a self type naming no single type and a `Self`
    /// outside every impl and trait write none.
    #[test]
    fn rust_writes_the_qualifier() {
        let path = |name: &str| Some(qualifier(name, true));
        let member = |name: &str| Some(qualifier(name, false));
        // (the source, its call references' names and qualifiers in order)
        type Row = (&'static str, Vec<(&'static str, Option<Qualifier>)>);
        let table: [Row; 22] = [
            ("fn f() { Store::open(); }\n", vec![("open", path("Store"))]),
            (
                "impl<T> Store<T> { fn f() { Self::new(); } }\n",
                vec![("new", path("Store"))],
            ),
            (
                "trait CodeView { fn file(&self); fn modules(&self) { self.file(); } }\n",
                vec![("file", member("CodeView"))],
            ),
            (
                "impl Store { fn f(&self) { self.inner.open(); } }\n",
                vec![("open", None)],
            ),
            (
                "fn f() { paths::module_dir(); }\n",
                vec![("module_dir", None)],
            ),
            (
                "fn f() { Memo::<K>::new(); }\n",
                vec![("new", path("Memo"))],
            ),
            (
                "fn f() { a::Memo::<K>::new(); }\n",
                vec![("new", path("Memo"))],
            ),
            (
                "fn f() { crate::a::Memo::<K>::new(); }\n",
                vec![("new", path("Memo"))],
            ),
            (
                "fn f() { Memo::<K>::Inner::<J>::new(); }\n",
                vec![("new", path("Inner"))],
            ),
            (
                "fn f() { Store::open::<u8>(); }\n",
                vec![("open", path("Store"))],
            ),
            (
                "fn f() { crate::store::Store::open(); }\n",
                vec![("open", path("Store"))],
            ),
            (
                "fn f() { <Store as CodeView>::file(); }\n",
                vec![("file", path("CodeView"))],
            ),
            ("fn f() { <Store>::open(); }\n", vec![("open", None)]),
            (
                "fn f() { self::helper(); super::helper(); }\n",
                vec![("helper", None), ("helper", None)],
            ),
            (
                "impl Store { fn f(&self, store: Store) { self.open(); store.open(); } }\n",
                vec![("open", member("Store")), ("open", None)],
            ),
            (
                "impl CodeView for Store { fn f(&self) { Self::open(); self.file(); } }\n",
                vec![("open", path("Store")), ("file", member("Store"))],
            ),
            (
                "trait CodeView { fn new() -> Self; fn make() { Self::new(); } }\n",
                vec![("new", path("CodeView"))],
            ),
            (
                "fn f<T: Default>() { T::default(); }\n",
                vec![("default", None)],
            ),
            (
                "impl<T> CodeView for T { fn f(&self) { Self::open(); self.file(); } }\n",
                vec![("open", None), ("file", None)],
            ),
            (
                "impl CodeView for [u8] { fn f(&self) { Self::open(); self.file(); } }\n",
                vec![("open", None), ("file", None)],
            ),
            ("fn f() { Self::new(); }\n", vec![("new", None)]),
            (
                "impl Outer { fn f() { struct L; impl L { fn g(&self) { self.h(); Self::k(); } } } \
                 }\n",
                vec![("h", member("L")), ("k", path("L"))],
            ),
        ];
        for (source, expected) in table {
            let symbols = crate::symbol_index::extracted("rs", source);
            let found: Vec<(&str, Option<Qualifier>)> = symbols
                .calls()
                .map(|r| (r.name.as_str(), r.qualifier.clone()))
                .collect();
            assert_eq!(found, expected, "{source:?}");
        }
    }

    /// AN EXCLUDED QUALIFIER STAGES NOTHING (spec 117, RUST REFERENCES): a call whose path's
    /// written qualifier is a prelude name, a standard-library import or alias, or whose path is
    /// rooted at the standard library, at such an import or at a primitive type, stages no
    /// mention, a struct literal's or pattern's field under such a struct name, a scoped type
    /// under such a root, a macro's token tree and a qualified-self path's trait alike, while the
    /// macro's own call stages. An alias qualifier, a module's `self` import renamed
    /// (`{self as M}`) among them, is written as the name it imports, exclusion read on the alias
    /// as written first; a `Self` or `self` whose self type is excluded stages the call
    /// unqualified; a qualifier no exclusion holds (a qualified-self path's trait over a primitive
    /// or standard-library self type among them), an unaliased import, a module's unrenamed `self`
    /// import, a path with no written segment and a call with no path stage as before.
    #[test]
    fn an_excluded_qualifier_stages_nothing() {
        let cases = [
            (
                "a standard-library import's qualifier stages no call",
                "use std::io::Cursor;\nfn a(x: u8) {\n    Cursor::new(x);\n}\n",
                "2 def Function a to 4",
            ),
            (
                "a standard-library import's qualifier in a token tree stages no call, the macro's \
                 call stages",
                "\
use std::io::Cursor;
fn b(c: Cursor<Vec<u8>>, v: Vec<u8>) {
    assert_eq!(c, Cursor::new(v));
}
",
                "\
2 def Function b to 4
3 ref call assert_eq b",
            ),
            (
                "an alias qualifier is written as the name it imports",
                "use a::B as C;\nfn g() {\n    C::f();\n}\n",
                "\
1 ref use B -
2 def Function g to 4
3 ref call f g q B::
3 ref type C g",
            ),
            (
                "an alias qualifier in a token tree is written as the name it imports",
                "use a::B as C;\nfn g() {\n    vec![C::f()];\n}\n",
                "\
1 ref use B -
2 def Function g to 4
3 ref call f g q B::
3 ref call vec g
3 ref type C g",
            ),
            (
                "an alias's Self and self are written as the name it imports",
                "\
use a::B as C;
impl C {
    fn g(&self) {
        Self::f();
        self.h();
    }
}
",
                "\
1 ref use B -
2 def Impl impl C to 7
2 ref impl C impl C
3 def Method C::g to 6 in impl C
4 ref call f C::g q B::
5 ref call h C::g q B.",
            ),
            (
                "a prelude qualifier stages no call, a turbofish's alike",
                "\
fn h() {
    Vec::new();
    String::from(\"x\");
    Vec::<u8>::with_capacity(1);
}
",
                "1 def Function h to 5",
            ),
            (
                "a standard-library alias's qualifier stages no call: exclusion reads the alias \
                 as written",
                "use std::io::Cursor as Cur;\nfn a(x: u8) {\n    Cur::new(x);\n}\n",
                "2 def Function a to 4",
            ),
            (
                "an alias of a prelude name is written as the name it imports: exclusion reads \
                 the alias as written",
                "use a::Vec as V;\nfn v() {\n    V::new();\n}\n",
                "\
2 def Function v to 4
3 ref call new v q Vec::
3 ref type V v",
            ),
            (
                "a standard-library-rooted path stages no call, whatever the case of its segments",
                "\
fn r(p: &str) {
    std::fs::read(p);
    ::core::mem::drop(p);
    std::io::Cursor::new(p);
}
",
                "1 def Function r to 5",
            ),
            (
                "a standard-library-rooted struct stages no field, its name scoped, a turbofish or a \
                 pattern's",
                "\
fn s(r: u8, start: u8) {
    std::ops::Range { start, end: 1 };
    core::ops::Range::<u8> { start: 0, end: 1 };
    let std::ops::Range { end, .. } = r;
}
",
                "1 def Function s to 5",
            ),
            (
                "a path rooted at a standard-library import stages no call",
                "use std::io;\nfn o() {\n    io::stdout();\n    io::Cursor::new(1);\n}\n",
                "2 def Function o to 5",
            ),
            (
                "a path rooted at a primitive type stages no call",
                "fn p(x: u8) {\n    u32::from(x);\n    char::from(x);\n}\n",
                "1 def Function p to 4",
            ),
            (
                "a qualified-self path is qualified by its trait, a primitive or standard-library \
                 self type excluding nothing",
                "\
use std::io::Cursor;
fn t(x: u8) {
    <u32 as Local>::f(x);
    <Cursor as Local>::f(x);
}
",
                "\
2 def Function t to 5
3 ref call f t q Local::
3 ref type Local t
4 ref call f t q Local::
4 ref type Local t",
            ),
            (
                "a qualified-self path whose trait is excluded stages no call",
                "fn d<T: Default>() {\n    <T as Default>::default();\n}\n",
                "1 def Function d to 3",
            ),
            (
                "a module's self import is written as the module, renamed or not",
                "\
use a::B::{self};
use c::D::{self as M};
fn g() {
    B::f();
    M::f();
}
",
                "\
1 ref use B -
2 ref use D -
3 def Function g to 6
4 ref call f g q B::
4 ref type B g
5 ref call f g q D::
5 ref type M g",
            ),
            (
                "a Self and a self whose self type is excluded stage the call unqualified",
                "\
impl Local for Vec<u8> {
    fn f(&self) {
        Self::new();
        self.len();
    }
}
",
                "\
1 def Impl impl Local for Vec<u8> to 6
1 ref impl Local impl Local for Vec<u8>
2 def Method <Vec<u8> as Local>::f to 5 in impl Local for Vec<u8>
3 ref call new <Vec<u8> as Local>::f
4 ref call len <Vec<u8> as Local>::f",
            ),
            (
                "a qualifier no exclusion holds stages as before beside a standard-library import",
                "use std::io::Cursor;\nfn s() {\n    Store::open();\n}\n",
                "\
2 def Function s to 4
3 ref call open s q Store::
3 ref type Store s",
            ),
            (
                "an unaliased import's qualifier is written as itself",
                "use a::B;\nfn g() {\n    B::f();\n}\n",
                "\
1 ref use B -
2 def Function g to 4
3 ref call f g q B::
3 ref type B g",
            ),
            (
                "a path with no written segment and a call with no path stage unqualified",
                "fn q() {\n    ::f();\n    crate::g();\n    h();\n}\n",
                "\
1 def Function q to 5
2 ref call f q
3 ref call g q
4 ref call h q",
            ),
            (
                "a scoped type rooted at the standard library stages nothing, its generic \
                 segment's included",
                "fn v(x: a::B<u8>::C, y: std::x::B<u8>::C) {}\n",
                "\
1 def Function v to 1
1 ref type B v
1 ref type C v",
            ),
        ];
        for (why, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{why}");
        }
    }

    /// Spec 117, RUST STAGES FUNCTION VALUES: a function passed by name is a call at its site,
    /// qualified as a call is - a scoped path with a lowercase leaf outside a call
    /// (`.map(Store::open)`), and a bare identifier passed as a call's argument
    /// (`.map(entity_block)`) that starts lowercase, that no exclusion holds and that no binding
    /// in scope binds. A parameter, a `let`, an `if let`, a `while let` and each let of a let chain
    /// after its own value (never in an `if`'s else, an else if's condition included), a match arm
    /// (in its guard too, the guard's own names binding nothing), a `for` and a closure parameter
    /// bind, through every pattern a binding writes; a call's head stages once, and in a token
    /// tree the scope is the invocation's.
    #[test]
    fn rust_stages_function_values() {
        let cases = [
            (
                "a function passed by name is a call at its site",
                "fn a(v: u8) {\n    v.map(entity_block);\n}\n",
                "\
1 def Function a to 3
2 ref call entity_block a
2 ref call map a",
            ),
            (
                "a scoped path with a lowercase leaf outside a call is a call, qualified by its path",
                "fn b(v: u8) {\n    v.map(Store::open);\n}\n",
                "\
1 def Function b to 3
2 ref call map b
2 ref call open b q Store::
2 ref type Store b",
            ),
            (
                "a scoped path with a lowercase leaf outside every argument list is a call too",
                "fn g() -> S {\n    let h = Store::open;\n    S { f: Store::open }\n}\n",
                "\
1 def Function g to 4
1 ref type S g
2 ref call open g q Store::
2 ref type Store g
3 ref call open g q Store::
3 ref field f g q S::
3 ref type S g
3 ref type Store g",
            ),
            (
                "a parameter passed by name is no call",
                "fn c(x: u8, v: u8) {\n    v.map(x);\n}\n",
                "\
1 def Function c to 3
2 ref call map c",
            ),
            (
                "a match arm's binding passed by name is no call, the variant's own call staging",
                "\
fn d(r: u8) -> u8 {
    match r {
        Err(e) => Err(e),
        _ => r,
    }
}
",
                "\
1 def Function d to 6
3 ref call Err d",
            ),
            (
                "a let binds the names after it, never in its own value",
                "fn e(v: u8) {\n    let f = v.map(f);\n    v.map(f);\n}\n",
                "\
1 def Function e to 4
2 ref call f e
2 ref call map e
3 ref call map e",
            ),
            (
                "a closure's parameters bind in its body, typed or not",
                "fn g(v: u8) {\n    v.map(|f, h: u8| w(f, h));\n}\n",
                "\
1 def Function g to 3
2 ref call map g
2 ref call w g",
            ),
            (
                "a for pattern binds in its body",
                "fn h(v: u8) {\n    for f in v {\n        w(f);\n    }\n}\n",
                "\
1 def Function h to 5
3 ref call w h",
            ),
            (
                "an if let binds in its body",
                "fn i(v: u8) {\n    if let Some(f) = v {\n        w(f);\n    }\n}\n",
                "\
1 def Function i to 5
3 ref call w i",
            ),
            (
                "a while let binds in its body",
                "fn j(v: u8) {\n    while let Some(f) = v {\n        w(f);\n    }\n}\n",
                "\
1 def Function j to 5
3 ref call w j",
            ),
            (
                "each let of a let chain binds in its body",
                "\
fn k(v: u8) {
    if v && let Some(f) = v && let Some(g) = f {
        w(f, g);
    }
}
",
                "\
1 def Function k to 5
3 ref call w k",
            ),
            (
                "an if let and a while let bind after their own value, a let chain's let after its \
                 own and never in an earlier let's",
                "\
fn u() {
    if let Some(x) = g(x) {}
    while let Some(y) = g(y) {}
    if let Some(a) = g(b) && let Some(b) = h(a) {
        w(a, b);
    }
}
",
                "\
1 def Function u to 7
2 ref call g u
2 ref call x u
3 ref call g u
3 ref call y u
4 ref call b u
4 ref call g u
4 ref call h u
5 ref call w u",
            ),
            (
                "an if let with an else binds in its consequence",
                "fn t() {\n    if let Some(x) = g() {\n        k(x);\n    } else {}\n}\n",
                "\
1 def Function t to 5
2 ref call g t
3 ref call k t",
            ),
            (
                "an if let binds nothing in its else",
                "fn t() {\n    if let Some(x) = g() {} else {\n        k(x);\n    }\n}\n",
                "\
1 def Function t to 5
2 ref call g t
3 ref call k t
3 ref call x t",
            ),
            (
                "an if let binds nothing in an else if's condition",
                "fn t() {\n    if let Some(x) = a() {} else if let Some(y) = b(x) {}\n}\n",
                "\
1 def Function t to 3
2 ref call a t
2 ref call b t
2 ref call x t",
            ),
            (
                "a match arm's pattern binds in its guard, the guard's own names binding nothing",
                "\
fn l(r: u8) {
    match r {
        Some(f) if ok(f) => w(f),
        _ if g => w(g),
    }
}
",
                "\
1 def Function l to 6
3 ref call ok l
3 ref call w l
4 ref call g l
4 ref call w l",
            ),
            (
                "every pattern a binding writes binds its names, a field pattern's field name none",
                "\
fn m(v: u8) {
    let (S { a, b: ref c }, [d], &e, g @ Some(mut h), Ok(i) | Err(i)) = v;
    w(a, b, c, d, e, g, h, i);
}
",
                "\
1 def Function m to 4
2 ref field a m q S::
2 ref field b m q S::
2 ref type S m
3 ref call b m
3 ref call w m",
            ),
            (
                "a standard-library import, a prelude path and a primitive path stage no call",
                "\
use std::mem::take;
fn n(v: u8) {
    v.map(take);
    v.map(String::from);
    v.map(u32::from);
}
",
                "\
2 def Function n to 6
3 ref call map n
4 ref call map n
5 ref call map n",
            ),
            (
                "an uppercase name or leaf is no function value, an uppercase leaf a variant",
                "fn o(v: u8) {\n    v.map(Some);\n    v.map(Kind::Unit);\n}\n",
                "\
1 def Function o to 4
2 ref call map o
3 ref call map o
3 ref type Kind o
3 ref variant Unit o q Kind::",
            ),
            (
                "a call's head is no function value: the call stages once",
                "fn p(x: u8) {\n    Store::open(x);\n    helper(x);\n}\n",
                "\
1 def Function p to 4
2 ref call open p q Store::
2 ref type Store p
3 ref call helper p",
            ),
            (
                "a lowercase-rooted or crate path stages unqualified, as its call does",
                "fn r(v: u8) {\n    v.map(paths::module_dir);\n    v.map(crate::helper);\n}\n",
                "\
1 def Function r to 4
2 ref call map r
2 ref call module_dir r
3 ref call helper r
3 ref call map r",
            ),
            (
                "a bare name read outside a call's arguments is no function value",
                "fn s() {\n    let y = helper;\n}\n",
                "1 def Function s to 3",
            ),
            (
                "in a token tree the scope is the invocation's, a nested invocation's included",
                "\
fn t(x: u8) {
    let a = 1;
    vec![a, x, entity_block, Store::open];
    vec![vec![a]];
}
",
                "\
1 def Function t to 5
3 ref call entity_block t
3 ref call open t q Store::
3 ref call vec t
3 ref type Store t
4 ref call vec t
4 ref call vec t",
            ),
            (
                "a bare uppercase name no exclusion holds is no function value",
                "fn u(v: u8) {\n    v.map(Wrap);\n}\n",
                "\
1 def Function u to 3
2 ref call map u",
            ),
            (
                "a path's prefix is no function value, the path whole one",
                "fn y(v: u8) {\n    v.map(a::b::<u8>::c);\n}\n",
                "\
1 def Function y to 3
2 ref call c y
2 ref call map y",
            ),
            (
                "a `let` of an `if`'s block condition binds nothing in its body",
                "fn z(v: bool) {\n    if { let f = v; f } {\n        w(f);\n    }\n}\n",
                "\
1 def Function z to 5
3 ref call f z
3 ref call w z",
            ),
            (
                "a function value written with a turbofish is a call, as its call is",
                "\
fn q(v: u8) {
    v.map(Store::open::<u8>);
    v.map(helper::<u8>);
    Store::open::<u8>(v);
    helper::<u8>(v);
}
",
                "\
1 def Function q to 6
2 ref call map q
2 ref call open q q Store::
2 ref type Store q
3 ref call helper q
3 ref call map q
4 ref call open q q Store::
4 ref type Store q
5 ref call helper q",
            ),
            (
                "a `let` ending where an invocation starts binds in it",
                "fn ab(v: u8) {\n    let f = v;vec![f];\n}\n",
                "\
1 def Function ab to 3
2 ref call vec ab",
            ),
        ];
        for (why, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{why}");
        }
    }

    /// Spec 117, RUST STAGES FIELD USES: a field read or assigned without a call (`x.f`) is a
    /// `field` mention, qualified as a member by the type `self` names when its receiver is
    /// exactly `self`, and unqualified off any other receiver; a field a struct literal or pattern
    /// names (`T { f }`, `T { f: v }`, `T { ref f, f: p, .. }`) is one qualified by the struct's
    /// path - its final segment, generics stripped, and `Self` as the impl's self type. A method
    /// call stays a call alone, a tuple index and an integer field stage nothing, a struct whose
    /// name is excluded stages no field, and a token tree's field uses read as the code's do.
    #[test]
    fn rust_stages_field_uses() {
        let cases = [
            (
                "a field assigned without a call is a field mention, unqualified",
                "fn a(opts: u8, x: u8) {\n    opts.system_prompt = x;\n}\n",
                "\
1 def Function a to 3
2 ref field system_prompt a",
            ),
            (
                "a struct literal's shorthand field is a field mention qualified by the struct",
                "fn b(system_prompt: u8) {\n    SpawnOpts { system_prompt };\n}\n",
                "\
1 def Function b to 3
2 ref field system_prompt b q SpawnOpts::
2 ref type SpawnOpts b",
            ),
            (
                "a field read off self is a member field mention qualified by the impl's self type",
                "\
struct Store;
impl Store {
    fn at(&self) -> u8 {
        self.root
    }
}
",
                "\
1 def Type Store to 1
2 def Impl impl Store to 6
2 ref impl Store impl Store
3 def Method Store::at to 5 in impl Store
4 ref field root Store::at q Store.",
            ),
            (
                "a method call is a call alone, a turbofish's alike",
                "fn c(opts: u8) {\n    opts.run();\n    opts.run::<u8>();\n}\n",
                "\
1 def Function c to 4
2 ref call run c
3 ref call run c",
            ),
            (
                "a tuple index and an integer field initializer stage no field",
                "fn d(x: u8) {\n    x.0;\n    Pair { 0: x };\n}\n",
                "\
1 def Function d to 4
3 ref type Pair d",
            ),
            (
                "a struct pattern's and a struct literal's fields are qualified by the struct",
                "\
fn e() {
    let Opts { ref root, depth: d, .. } = Opts { root: 1, depth: 2 };
}
",
                "\
1 def Function e to 3
2 ref field depth e q Opts::
2 ref field depth e q Opts::
2 ref field root e q Opts::
2 ref field root e q Opts::
2 ref type Opts e
2 ref type Opts e",
            ),
            (
                "a scoped or turbofish struct name qualifies its fields by its final segment",
                "\
fn f() {
    a::Opts { root: 1 };
    Wrap::<u8> { inner: 1 };
    a::Wrap::<u8> { inner: 1 };
}
",
                "\
1 def Function f to 5
2 ref field root f q Opts::
2 ref type Opts f
3 ref field inner f q Wrap::
3 ref type Wrap f
4 ref field inner f q Wrap::",
            ),
            (
                "a Self literal's fields are qualified by the impl's self type",
                "\
struct Store;
impl Store {
    fn new() -> Self {
        Self { root: 1 }
    }
}
",
                "\
1 def Type Store to 1
2 def Impl impl Store to 6
2 ref impl Store impl Store
3 def Method Store::new to 5 in impl Store
4 ref field root Store::new q Store::",
            ),
            (
                "a struct named by a standard-library import or path stages no field",
                "\
use std::ops::Range;
fn g(r: Range<u8>) {
    Range { start: 0, end: 1 };
    std::ops::Range { start: 0, end: 1 };
    let Range { start, .. } = r;
}
",
                "2 def Function g to 6",
            ),
            (
                "a receiver chain off self qualifies the field read off self alone",
                "\
struct Store;
impl Store {
    fn at(&self) {
        self.inner.open();
        self.inner.depth;
    }
}
",
                "\
1 def Type Store to 1
2 def Impl impl Store to 7
2 ref impl Store impl Store
3 def Method Store::at to 6 in impl Store
4 ref call open Store::at
4 ref field inner Store::at q Store.
5 ref field depth Store::at
5 ref field inner Store::at q Store.",
            ),
            (
                "a field use inside a macro's token tree is read",
                "fn h(opts: u8) {\n    dbg!(opts.root);\n    vec![Opts { root: 1 }];\n}\n",
                "\
1 def Function h to 4
2 ref call dbg h
2 ref field root h
3 ref call vec h
3 ref field root h q Opts::
3 ref type Opts h",
            ),
        ];
        for (why, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{why}");
        }
    }

    /// Spec 117, RUST STAGES VARIANT USES: a scoped path outside a call whose qualifier and leaf
    /// begin uppercase and whose leaf holds a lowercase letter is a `variant` mention qualified by
    /// its path, in an expression or a pattern, passed by name or in a token tree, beside the type
    /// row its path's segment stages; a struct literal's or pattern's `E::V` is one too, a
    /// turbofish on `E` or on `V` among them, its fields qualified by `V`, in place of the type
    /// row of `E`. A call's head stays a call, a
    /// leaf holding no lowercase letter stays a const read, a lowercase qualifier stages no
    /// variant, a path in type position stages by the type rule alone, and a qualifier naming the
    /// standard library stages nothing, while a leaf sharing a prelude name, a std import's leaf
    /// or an enclosing generic parameter's name stages its variant all the same.
    #[test]
    fn rust_stages_variant_uses() {
        let cases = [
            (
                "a unit variant in an expression is a variant mention qualified by its enum",
                "fn a() {\n    let o = InstallOutcome::AlreadyCurrent;\n}\n",
                "\
1 def Function a to 3
2 ref type InstallOutcome a
2 ref variant AlreadyCurrent a q InstallOutcome::",
            ),
            (
                "a tuple variant in a pattern is a variant mention qualified by its enum",
                "\
fn b(x: u8) {
    match x {
        Located::Many(c) => c,
        _ => 0,
    };
}
",
                "\
1 def Function b to 6
3 ref type Located b
3 ref variant Many b q Located::",
            ),
            (
                "a struct variant's pattern is a variant mention, its field one of the variant, and \
                 no type",
                "\
fn c(k: u8) {
    match k {
        Kind::RejectRecurrence { n } => n,
        _ => 0,
    };
}
",
                "\
1 def Function c to 6
3 ref field n c q RejectRecurrence::
3 ref variant RejectRecurrence c q Kind::",
            ),
            (
                "a struct variant's literal is a variant mention, its field one of the variant, and \
                 no type",
                "fn d() {\n    Kind::RejectRecurrence { n: 1 };\n}\n",
                "\
1 def Function d to 3
2 ref field n d q RejectRecurrence::
2 ref variant RejectRecurrence d q Kind::",
            ),
            (
                "a generic struct variant's literal is the variant mention its plain twin is, a \
                 turbofish on the enum or on the variant",
                "fn w() {\n    Kind::<u8>::Many { n: 1 };\n    Kind::Many::<u8> { n: 1 };\n}\n",
                "\
1 def Function w to 4
2 ref field n w q Many::
2 ref variant Many w q Kind::
3 ref field n w q Many::
3 ref variant Many w q Kind::",
            ),
            (
                "a struct literal whose leaf holds no lowercase letter keeps its type row, and the \
                 segment before the leaf qualifies a longer path's variant",
                "fn k() {\n    Kind::IO { n: 1 };\n    a::Kind::Many { n: 1 };\n}\n",
                "\
1 def Function k to 4
2 ref field n k q IO::
2 ref type Kind k
3 ref field n k q Many::
3 ref variant Many k q Kind::",
            ),
            (
                "a tuple variant's construction stays a call, a turbofish's alike",
                "fn e(cs: u8) {\n    Hop::Frontier(cs);\n    Hop::Frontier::<u8>(cs);\n}\n",
                "\
1 def Function e to 4
2 ref call Frontier e q Hop::
2 ref type Hop e
3 ref call Frontier e q Hop::
3 ref type Hop e",
            ),
            (
                "a variant passed by name outside a call is a variant mention, a turbofish's alike",
                "fn f(v: u8) {\n    v.map(Hop::Frontier);\n    v.map(Hop::Frontier::<u8>);\n}\n",
                "\
1 def Function f to 4
2 ref call map f
2 ref type Hop f
2 ref variant Frontier f q Hop::
3 ref call map f
3 ref type Hop f
3 ref variant Frontier f q Hop::",
            ),
            (
                "a path in type position stages by the type rule alone, no variant",
                "trait Tr {\n    fn get(&self) -> Self::Target;\n}\n",
                "\
1 def Trait Tr to 3
2 def Declaration Tr::get to 2 in Tr
2 ref type Target Tr",
            ),
            (
                "Self's variants are qualified by the impl's self type, a literal's fields by the \
                 variant",
                "\
impl Kind {
    fn g() {
        Self::One;
        Self::Many { n: 1 };
    }
}
",
                "\
1 def Impl impl Kind to 6
1 ref impl Kind impl Kind
2 def Method Kind::g to 5 in impl Kind
3 ref variant One Kind::g q Kind::
4 ref field n Kind::g q Many::
4 ref variant Many Kind::g q Kind::",
            ),
            (
                "a leaf holding no lowercase letter is a const, a lowercase qualifier stages no \
                 variant, and the segment before the leaf qualifies a longer path",
                "\
fn h() {
    let _ = Mode::RO;
    let _ = models::Unit;
    let _ = a::Kind::Many;
}
",
                "\
1 def Function h to 5
2 ref const RO h
2 ref type Mode h
4 ref type Kind h
4 ref variant Many h q Kind::",
            ),
            (
                "a variant whose qualifier names the standard library stages nothing",
                "\
use std::cmp::Ordering;
fn i(o: Ordering) {
    match o {
        Ordering::Less => 0,
        _ => 1,
    };
    std::cmp::Ordering::Greater;
    Option::<u8>::None;
}
",
                "2 def Function i to 9",
            ),
            (
                "a variant inside a macro's token tree is read",
                "fn j() {\n    vec![InstallOutcome::AlreadyCurrent];\n}\n",
                "\
1 def Function j to 3
2 ref call vec j
2 ref type InstallOutcome j
2 ref variant AlreadyCurrent j q InstallOutcome::",
            ),
            (
                "a struct variant's pattern whose leaf is a prelude name is a variant mention in \
                 place of the type row",
                "\
fn l(s: u8) {
    match s {
        Shape::Box { w } => w,
        _ => 0,
    };
}
",
                "\
1 def Function l to 6
3 ref variant Box l q Shape::",
            ),
            (
                "a struct variant's literal whose leaf is a std import's leaf is a variant mention \
                 in place of the type row",
                "use std::fmt::Display;\nfn m() {\n    Format::Display { n: 1 };\n}\n",
                "\
2 def Function m to 4
3 ref variant Display m q Format::",
            ),
            (
                "a unit variant whose leaf is a prelude name is a variant mention",
                "fn n() {\n    let _ = Located::None;\n}\n",
                "\
1 def Function n to 3
2 ref type Located n
2 ref variant None n q Located::",
            ),
            (
                "a unit variant whose leaf names an enclosing generic parameter is a variant mention",
                "fn o<Many>() {\n    let _ = Kind::Many;\n}\n",
                "\
1 def Function o to 3
2 ref type Kind o
2 ref variant Many o q Kind::",
            ),
        ];
        for (why, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{why}");
        }
    }

    /// Spec 117, RUST TAGS IMPL HEADERS: every impl block stages an `impl` mention of its self
    /// type, and a trait impl one of its trait as well, each by its base name with its path and
    /// generics stripped, enclosed by the impl definition itself even inside a function, and no
    /// call or `type` row; a header name [`excluded`] holds (a prelude trait, a trait rooted at
    /// the standard library, a generic self type) stages none, nor does a self type with no base
    /// name (a tuple), whose own types stage by the type rule.
    #[test]
    fn rust_tags_impl_headers() {
        let cases = [
            (
                "a generic trait impl stages impl mentions of its trait and its self type",
                "impl<T> CodeView for FactsView<T> {}\n",
                "\
1 def Impl impl CodeView for FactsView<T> to 1
1 ref impl CodeView impl CodeView for FactsView<T>
1 ref impl FactsView impl CodeView for FactsView<T>",
            ),
            (
                "an inherent impl stages one impl mention of its self type",
                "impl FactsView {}\n",
                "\
1 def Impl impl FactsView to 1
1 ref impl FactsView impl FactsView",
            ),
            (
                "a function-local impl's header mentions are enclosed by the impl, not the function",
                "fn host() {\n    impl Draw for Local {}\n}\n",
                "\
1 def Function host to 3
2 def Impl host::impl Draw for Local to 2 in host
2 ref impl Draw host::impl Draw for Local
2 ref impl Local host::impl Draw for Local",
            ),
            (
                "a path-qualified header stages the leaves of its trait and its self type",
                "impl a::Draw for b::Local<u8> {}\n",
                "\
1 def Impl impl a::Draw for b::Local<u8> to 1
1 ref impl Draw impl a::Draw for b::Local<u8>
1 ref impl Local impl a::Draw for b::Local<u8>",
            ),
            (
                "a prelude trait, a std-rooted trait and a generic self type stage no impl mention",
                "\
impl Default for Shape {}
impl std::fmt::Display for Shape {}
impl<T> Draw for T {}
",
                "\
1 def Impl impl Default for Shape to 1
1 ref impl Shape impl Default for Shape
2 def Impl impl std::fmt::Display for Shape to 2
2 ref impl Shape impl std::fmt::Display for Shape
3 def Impl impl Draw for T to 3
3 ref impl Draw impl Draw for T",
            ),
            (
                "a tuple self type stages no impl mention, its types staging by the type rule",
                "impl Draw for (A, B) {}\n",
                "\
1 def Impl impl Draw for (A, B) to 1
1 ref impl Draw impl Draw for (A, B)
1 ref type A impl Draw for (A, B)
1 ref type B impl Draw for (A, B)",
            ),
        ];
        for (why, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{why}");
        }
    }

    #[test]
    fn malformed_tags_query_surfaces_as_err_not_panic() {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        // A malformed tags query must return Err from the config step, never panic, so a bad
        // registry entry degrades loudly instead of crashing the indexer.
        let msg = CompiledTags::compile(&language, "(this is not valid scm", &[], &[])
            .err()
            .expect("malformed query should be Err");
        assert!(
            msg.starts_with("symbols: tags config:"),
            "error should come from the tags-config step, got: {msg}"
        );
        // The happy path over the SAME grammar still succeeds - the Err above is the query, not
        // the language: `f` is extracted as a function definition.
        let ok = extract(
            "fn f(){}",
            Lang::Rust,
            &compiled(&language, tree_sitter_rust::TAGS_QUERY),
        )
        .expect("valid query extracts");
        assert!(ok
            .defs
            .iter()
            .any(|d| d.name == "f" && d.kind == Kind::Function));
        // The name-slice guard (`source.get(..)` -> `continue`) is a defensive arm the tags
        // mechanism never triggers for valid UTF-8 boundaries; it is exercised for its Some
        // side by every extraction here and by `extracts_a_rust_definition_and_a_reference`.
    }

    /// The `(line, end_line)` of the one definition named `name` the grammar and query registered
    /// for the extension `ext` extract from `source`, failing loudly when there is none, so an
    /// extent assertion never silently passes on a miss.
    fn extent_of(ext: &str, source: &str, name: &str) -> (u32, u32) {
        let symbols = crate::symbol_index::extracted(ext, source);
        crate::symbol_index::extents_by_line(&symbols)
            .into_iter()
            .find(|(_, _, extent_name)| *extent_name == name)
            .map(|(line, end_line, _)| (line, end_line))
            .unwrap_or_else(|| panic!("no definition named {name:?} in the extracted source"))
    }

    /// Each `(name, line, end_line, why)` of `expected` is the extent the extension `ext`'s
    /// registered grammar and query give that definition of `source`.
    fn assert_extents(ext: &str, source: &str, expected: &[(&str, u32, u32, &str)]) {
        for (name, line, end_line, why) in expected {
            assert_eq!(
                extent_of(ext, source, name),
                (*line, *end_line),
                "{name}: {why}"
            );
        }
    }

    crate::test_cases! {
        /// The exact criterion-1 OUTPUT defect the hand-rolled brace lexer re-triggered
        /// (adv-u58c1-signature-brace-early-close): a `{` ON the signature line - a struct
        /// destructuring parameter, or an `= {}` default - opens and closes a brace on that line,
        /// so a lexer that counts the FIRST `{` truncates the body to the signature alone. The
        /// grammar's OWN node range spans the whole function, so the extent covers the full body.
        extent_spans_a_destructuring_or_default_brace_signature_to_the_full_body: {
            // `config` on line 1 destructures a `Point { x, y }` param (a brace ON the
            // signature); its body runs to the closing brace on line 4.
            assert_extents(
                "rs",
                "\
fn config(Point { x, y }: Point) -> u32 {
    let sum = x + y;
    sum
}
",
                &[(
                    "config",
                    1,
                    4,
                    "the extent spans the FULL body past the signature brace, not the signature \
                     line alone",
                )],
            );
            // The `= {}` default-argument shape of the same defect: a brace that opens and closes
            // on the signature line still must not bound the body.
            assert_extents(
                "rs",
                "\
fn with_default(opts: Opts) {
    let empty = Opts {};
    use_it(empty);
}
",
                &[(
                    "with_default",
                    1,
                    4,
                    "an `= {}`/`{}` literal in the body never early-closes the extent",
                )],
            );
        };
        /// The multi-grammar face (adv-u58c1-multigrammar-mislex-confirmed): the extent authority
        /// is the grammar's own node range, so it is correct on the BRACELESS and
        /// brace-carrying-string grammars a Rust brace lexer mis-reads. Two ingested grammars
        /// beyond Rust.
        extent_generalizes_across_grammars_python_nested_def_and_js_brace_string: {
            // (a) Python (braceless): a nested `def` inside an outer `def`. A Rust lexer finds no
            // brace and falls back to the next-def-by-line, truncating the outer body at its
            // nested child; Python's block boundary is the dedent, which the grammar resolves.
            assert_extents(
                "py",
                "\
def outer(n):
    def inner(k):
        return k + 1
    total = inner(n)
    return total
",
                &[
                    (
                        "outer",
                        1,
                        5,
                        "the Python outer def spans its whole indented block past the nested \
                         inner def",
                    ),
                    (
                        "inner",
                        2,
                        3,
                        "the nested Python def is bounded by its own dedent, not the outer's tail",
                    ),
                ],
            );
            // (b) JS: a function whose body holds a single-quote string carrying a lone `{`. A
            // Rust lexer that does not treat a single-quote as a string delimiter counts that `{`
            // as a body open and over-reads into the NEXT function; the grammar knows the quote
            // is a string. The following function is a DISTINCT extent, proving `open` did not
            // swallow it.
            assert_extents(
                "js",
                "\
function open() {
    const brace = '{';
    return brace;
}
function next() {
    return 2;
}
",
                &[
                    (
                        "open",
                        1,
                        4,
                        "the JS body's single-quote `{` never over-reads the extent into the \
                         next function",
                    ),
                    ("next", 5, 7, "the following function is its own extent"),
                ],
            );
        };
    }

    #[test]
    fn extent_of_a_one_line_definition_is_a_single_line() {
        // A one-line body: its line and end line coincide. Guards the end-byte-to-line mapping on
        // the smallest construct.
        assert_eq!(extent_of("rs", "fn tiny() {}\n", "tiny"), (1, 1));
    }

    /// The `end_line` [`def_of`] gives a definition at `line` spanning `range` of `text`.
    fn end_line_of(text: &str, range: std::ops::Range<usize>, line: u32) -> u32 {
        def_of(&Source::new(text), range, Kind::Function, "f".into(), line).end_line
    }

    crate::test_cases! {
        /// A range ends on its last byte's line: `ab\ncd` ends on line 2.
        a_range_ends_on_the_line_of_its_last_byte: assert_eq!(end_line_of("ab\ncd\nef", 0..5, 1), 2);
        /// A range whose last byte is a newline ends on the line that newline closes, never the
        /// next one.
        a_range_ending_with_a_newline_ends_on_the_line_it_closes:
            assert_eq!(end_line_of("ab\ncd\n", 0..3, 1), 1);
        /// A zero-length range gives `end_line` = `line`, though the byte before it sits on a
        /// later line.
        a_zero_length_range_ends_on_its_own_line: assert_eq!(end_line_of("a\nb\nc\n", 5..5, 1), 1);
        /// An empty source gives `end_line` = `line`.
        an_empty_source_ends_on_its_own_line: assert_eq!(end_line_of("", 0..0, 3), 3);
        /// A range whose last byte sits above `line` ends on `line`, never below it.
        a_range_ending_above_its_line_ends_on_its_line: assert_eq!(end_line_of("a\nb\nc\n", 0..1, 3), 3);
    }

    crate::test_cases! {
        /// Rust: the tagged `tagged` ends on its closing brace and its `line` is its name row, below
        /// its attribute and its visibility; the read-off tuple fields `0` and `1` end on their own
        /// type's line; the impl block ends on its closing brace and its method `get` on its own
        /// line.
        every_rust_definition_ends_on_its_constructs_last_line: assert_eq!(
            crate::symbol_index::extents_by_line(&crate::symbol_index::extracted(
                "rs", "\
#[derive(Debug)]
pub struct Pair(u8, u16);

#[inline]
pub(crate)
fn tagged() {
    let _ = 1;
}

impl Pair {
    fn get(&self) {}
}
",
            )),
            [
                (2, 2, "0"),
                (2, 2, "1"),
                (2, 2, "Pair"),
                (6, 8, "tagged"),
                (10, 12, "impl Pair"),
                (11, 11, "get")
            ]
        );
        /// Go: the tagged `S` and `Run` end on their closing braces; the read-off embedded field
        /// `Base` ends on its own line.
        every_go_definition_ends_on_its_constructs_last_line: assert_eq!(
            crate::symbol_index::extents_by_line(&crate::symbol_index::extracted(
                "go", "\
package p

type S struct {
	Base
	n int
}

func Run() {
}
",
            )),
            [(3, 6, "S"), (4, 4, "Base"), (5, 5, "n"), (8, 9, "Run")]
        );
        /// Python: the decorated `tagged`'s `line` is its name row below its decorator and it ends
        /// on its block's last line; the read-off class-body name `slot` ends on its own line.
        every_python_definition_ends_on_its_constructs_last_line: assert_eq!(
            crate::symbol_index::extents_by_line(&crate::symbol_index::extracted(
                "py", "\
@decorator
def tagged():
    return 1

class K:
    slot: int
",
            )),
            [(2, 3, "tagged"), (5, 6, "K"), (6, 6, "slot")]
        );
        /// JS: the tagged class `C` and method `m` end on their closing braces; the read-off class
        /// field `f` ends on its own line.
        every_js_definition_ends_on_its_constructs_last_line: assert_eq!(
            crate::symbol_index::extents_by_line(&crate::symbol_index::extracted(
                "js", "\
class C {
  f = 1;
  m() {
    return 2;
  }
}
",
            )),
            [(1, 6, "C"), (2, 2, "f"), (3, 5, "m")]
        );
        /// TS: the decorated class `D`'s `line` is its name row below its decorator; the tagged
        /// enum `E` ends on its closing brace and its read-off member `A` on its own line.
        every_ts_definition_ends_on_its_constructs_last_line: assert_eq!(
            crate::symbol_index::extents_by_line(&crate::symbol_index::extracted(
                "ts", "\
@sealed
class D {}
enum E {
  A,
}
",
            )),
            [(2, 2, "D"), (3, 5, "E"), (4, 4, "A")]
        );
        /// C#: the attributed method `M`'s `line` is its name row below its attribute and its
        /// return type; the tagged class `K` ends on its closing brace and the read-off operator
        /// `+` on its own line.
        every_csharp_definition_ends_on_its_constructs_last_line: assert_eq!(
            crate::symbol_index::extents_by_line(&crate::symbol_index::extracted(
                "cs", "\
class K
{
    [Obsolete]
    public void
    M() { }
    public static K operator +(K a, K b) => a;
}
",
            )),
            [(1, 7, "K"), (5, 5, "M"), (6, 6, "+")]
        );
    }

    /// The last line [`extent_in`] bounds the Rust definition named `name` of kind `kind`
    /// recorded at `line` in `source` to, at no path, over the definitions [`extract`] gives under
    /// the registered Rust grammar and query.
    fn located(source: &str, name: &str, kind: Kind, line: u32) -> Option<u32> {
        let entry = crate::symbol_index::registered("rs");
        let defs = extract(source, entry.lang, entry.tags().unwrap())
            .expect("the registered query runs over the source")
            .defs;
        extent_in(
            &defs,
            Recorded {
                name,
                path: None,
                kind: kind_str(kind),
                line,
            },
        )
    }

    crate::test_cases! {
        /// Two definitions of the recorded name and kind at the recorded line bound by the wider.
        two_matches_bound_by_the_wider: assert_eq!(
            located("fn a() {} fn a() {\n}\n", "a", Kind::Function, 1),
            Some(2)
        );
        /// The bound reads the kind: a variant inside its same-named enum, both on the recorded
        /// line, bounds to the variant, never the wider enum.
        a_variant_inside_its_same_named_enum_bounds_to_the_variant: assert_eq!(
            located("enum V { V {\n    a: u8,\n},\n}\n", "V", Kind::Variant, 1),
            Some(3)
        );
        /// Two same-named definitions of other kinds at the recorded line bound nothing.
        two_other_kinds_at_the_recorded_line_bound_nothing: assert_eq!(
            located("struct g {} const g: u8 = 0;\n", "g", Kind::Function, 1),
            None
        );
        /// A `#[cfg(test)]` definition at the recorded line bounds nothing: the graph holds
        /// production code only.
        a_cfg_test_definition_bounds_nothing: assert_eq!(
            located("#[cfg(test)]\nfn x() {}\n", "x", Kind::Function, 2),
            None
        );
        /// A name no definition carries anywhere in the file bounds nothing.
        a_name_defined_nowhere_bounds_nothing: assert_eq!(
            located("fn other() {}\n", "gone", Kind::Function, 1),
            None
        );
    }

    /// Spec 119, IDS FOLLOW THE LANGUAGE'S PATH: two definitions with no byte between them, the
    /// second starting where the first ends, are siblings at file level, neither one holding the
    /// other although each holds one end of the other's range.
    #[test]
    fn adjacent_definitions_are_siblings_never_each_others_container() {
        let symbols = crate::symbol_index::extracted("rs", "fn a(){}fn b(){}\n");
        let paths: Vec<&str> = symbols.defs.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(paths, ["a", "b"], "adjacent definitions sit side by side");
    }

    /// Spec 117, RUST REFERENCES: `extract` tags a Rust const read, a type reference, a field use,
    /// a variant use, an impl header's mention and each imported leaf of a `use` with its
    /// `ref_kind`, after the call references it already records, and every name the spec excludes
    /// stages nothing. Each case is a source and the tagged references it extracts, whole
    /// ([`crate::symbol_index::assert_tagged_refs`]).
    #[test]
    fn rust_references_are_tagged_by_kind_and_every_excluded_name_stages_nothing() {
        let cases = [
            // A const read is an all-caps identifier or the final identifier of a whole expression
            // path (or refutable pattern path, or a format string's inline capture:
            // `rust_reads_pattern_and_format_constants`), a type reference a type name or an
            // uppercase path's final identifier in expression position, a `use` each imported
            // leaf; a definition's own name stages nothing.
            (
                "a const read, a type reference and a use are tagged",
                "\
use crate::store::Ledger;
pub const QUOTA_CAP: u32 = 3;
pub struct Kestrel { size: u32 }
fn read(k: Kestrel) -> u32 {
    QUOTA_CAP + Limits::DEPTH_CAP + config::SPAN_CAP
}
",
                "\
1 use Ledger -
4 type Kestrel read
5 const DEPTH_CAP read
5 type Limits read
5 const QUOTA_CAP read
5 const SPAN_CAP read",
            ),
            // A local, a generic and a const generic parameter of an enclosing item, `Self`, a
            // name the file imports from `std` (a leaf, an alias by its alias name, a path rooted
            // at an imported module), a `std::` path and a primitive-qualified const stage
            // nothing, while a project type, a field read and the impl header's mention of its
            // self type beside them do.
            (
                "locals, generics, Self, std names and primitive consts are never tagged",
                "\
use std::collections::HashMap;
use std::io::Error as IoError;
use std::fmt;
pub struct Holder<T> { item: T }
impl<T: Clone> Holder<T> {
    fn get<const N: usize>(&self, local: u32) -> Self {
        let width = local + N;
        let seen: HashMap<u8, [u8; N]> = HashMap::new();
        let fault: IoError = fail();
        let shown: std::fmt::Result = std::fmt::Result::Ok(());
        let args: fmt::Arguments = make();
        let top = u32::MAX + std::u32::MAX;
        let copy: T = self.item.clone();
        let made = Self::new();
        let kept: Plover = Plover::new();
        made
    }
}
",
                "\
5 impl Holder impl Holder<T>
13 field item Holder<T>::get
15 type Plover Holder<T>::get
15 type Plover Holder<T>::get",
            ),
            // `impl Trait for Type` stages an `impl` row of its trait and one of its self type,
            // each from the impl's own path, whether the file holds no definition of the self
            // type's leaf, one, two, or one beside a test-code twin, and no `type` row of either.
            (
                "an impl header's rows are from the impl, whatever definitions share its self type",
                "\
trait Draw {}
struct Kestrel;
impl Draw for Kestrel {}
impl Draw for Plover {}
struct Twin;
mod nest { pub struct Twin; }
impl Draw for Twin {}
struct Gizmo;
#[cfg(test)]
mod tests { struct Gizmo; }
impl Draw for Gizmo {}
",
                "\
3 impl Draw impl Draw for Kestrel
3 impl Kestrel impl Draw for Kestrel
4 impl Draw impl Draw for Plover
4 impl Plover impl Draw for Plover
7 impl Draw impl Draw for Twin
7 impl Twin impl Draw for Twin
11 impl Draw impl Draw for Gizmo
11 impl Gizmo impl Draw for Gizmo",
            ),
            // An impl header's self type is read through a reference or a pointer to its base
            // name; a slice, array, `dyn` or function self type names no single type and a `Box`
            // a prelude one, so each stages no `impl` row, the types inside it staging by the
            // type rule.
            (
                "an impl header's referenced self type stages its impl row, a wrapped one none",
                "\
impl Draw for &Kestrel {}
impl Draw for &mut Kestrel {}
impl Draw for *const Kestrel {}
impl Draw for [Kestrel] {}
impl Draw for [Kestrel; 2] {}
impl Draw for Box<Kestrel> {}
impl Draw for dyn Plover {}
impl Draw for fn() {}
",
                "\
1 impl Draw impl Draw for &Kestrel
1 impl Kestrel impl Draw for &Kestrel
2 impl Draw impl Draw for &mut Kestrel
2 impl Kestrel impl Draw for &mut Kestrel
3 impl Draw impl Draw for *const Kestrel
3 impl Kestrel impl Draw for *const Kestrel
4 impl Draw impl Draw for [Kestrel]
4 type Kestrel impl Draw for [Kestrel]
5 impl Draw impl Draw for [Kestrel; 2]
5 type Kestrel impl Draw for [Kestrel; 2]
6 impl Draw impl Draw for Box<Kestrel>
6 type Kestrel impl Draw for Box<Kestrel>
7 impl Draw impl Draw for dyn Plover
7 type Plover impl Draw for dyn Plover
8 impl Draw impl Draw for fn()",
            ),
            // A self type read through a reference or a pointer is excluded by its path's root as
            // a bare one is: a standard-library path, or one rooted at a standard-library import,
            // stages no `impl` row, while a project path's stages its own.
            (
                "an impl header's referenced standard-library self type stages no impl row",
                "\
use std::fmt;
impl Draw for &std::path::Path {}
impl Draw for &mut std::path::Path {}
impl<'a> Draw for &'a std::collections::HashMap<u8, u8> {}
impl Draw for *const std::ffi::c_void {}
impl Draw for &fmt::Formatter {}
impl Draw for *mut fmt::Formatter {}
impl Draw for &a::Local {}
",
                "\
2 impl Draw impl Draw for &std::path::Path
3 impl Draw impl Draw for &mut std::path::Path
4 impl Draw impl Draw for &'a std::collections::HashMap<u8, u8>
5 impl Draw impl Draw for *const std::ffi::c_void
6 impl Draw impl Draw for &fmt::Formatter
7 impl Draw impl Draw for *mut fmt::Formatter
8 impl Draw impl Draw for &a::Local
8 impl Local impl Draw for &a::Local",
            ),
            // A struct literal and a struct pattern stage one row of their name: a `variant` row
            // of a variant written under an uppercase path (`Enum::Variant { .. }`,
            // [`variant_qualifier`]), else a `type` row of the path's final identifier when it
            // begins with an uppercase letter, else of the name (`module::Type { .. }`); a
            // tuple-struct pattern and a unit pattern stage their path's final uppercase
            // identifier and their variant, and a const pattern stages its const read
            // ([`in_refutable_pattern`]); each field a literal names is a `field` row beside its
            // name's row.
            (
                "struct literals and patterns stage one type or variant row each, a path pattern \
                 its type and its variant",
                "\
fn f(k: Kind) {
    let a = Foo { a: 1 };
    let b = Enum::Variant { a: 1 };
    let c = module::Type { a: 1 };
    match k {
        Enum::Variant { .. } => {}
        Enum::Variant(x) => {}
        Kind::Constant => {}
        Foo { .. } => {}
        QUOTA_CAP => {}
    }
}
",
                "\
1 type Kind f
2 type Foo f
2 field a f
3 variant Variant f
3 field a f
4 type Type f
4 field a f
6 variant Variant f
7 type Enum f
7 variant Variant f
8 variant Constant f
8 type Kind f
9 type Foo f
10 const QUOTA_CAP f",
            ),
            // Each imported leaf of a `use` is a `use` row from the caller path (the file at top
            // level), `pub use` included: an alias references the name it renames and is named by
            // a later type, a glob stages nothing, a `self` leaf names the module before it, and
            // one after `crate`, `super` or `self` stages nothing.
            (
                "each imported leaf of a use is a use row",
                "\
use crate::store::{self, Ledger as Book, codec::*};
use super::{self};
pub use crate::model::Plover;
use self::local::Wren as wren;
fn f(d: Book, w: wren) {
    use crate::inner::Heron;
}
",
                "\
1 use Ledger -
1 use store -
3 use Plover -
4 use Wren -
5 type Book f
5 type wren f
6 use Heron f",
            ),
            // A const qualified by any primitive type stages nothing, a project type's does.
            (
                "every primitive-qualified const stages nothing",
                "\
fn f() -> u8 {
    u8::MAX + u16::MAX + u32::MAX + u64::MAX + u128::MAX + usize::MAX + i8::MAX + i16::MAX
        + i32::MAX + i64::MAX + i128::MAX + isize::MAX + f32::MAX + f64::MAX + bool::MAX
        + char::MAX + str::MAX + Kestrel::MAX
}
",
                "\
4 type Kestrel f
4 const MAX f",
            ),
            // A path rooted at `std`, `core` or `alloc` (a leading `::` included, a generic root
            // read through its type) or at a module the file imports from one stages nothing, in
            // a `use`, a type, an expression and an impl header's trait alike; a prelude trait
            // stages no `impl` row either, while the header's project self type stages its own.
            (
                "the standard library's roots and an imported module's stage nothing",
                "\
use core::marker::Phantom;
use alloc::rc::Rcx;
use std::fmt;
use std::collections::HashMap;
fn f(a: core::cell::Cellar, b: alloc::rc::Rcx, c: ::core::fmt::Formatter, d: fmt::Arguments) -> u32 {
    std::u32::LIMIT_CAP + HashMap::<u8, u8>::LIMIT_CAP + Kestrel::LIMIT_CAP
}
impl std::fmt::Display for Kestrel {}
impl core::ops::Add<Kestrel> for Kestrel {}
impl Clone for Kestrel {}
",
                "\
6 type Kestrel f
6 const LIMIT_CAP f
8 impl Kestrel impl std::fmt::Display for Kestrel
9 impl Kestrel impl core::ops::Add<Kestrel> for Kestrel
9 type Kestrel impl core::ops::Add<Kestrel> for Kestrel
10 impl Kestrel impl Clone for Kestrel",
            ),
            // No irrefutable pattern, call or macro head, path segment, alias, closure parameter,
            // lifetime, label, attribute, visibility path or `macro_rules!` pattern stages a const
            // read, nor a name not spelled as a const; a macro's token tree, a match guard, a
            // match arm's pattern, a digit-bearing const and a whole path's final identifier do,
            // and an uppercase segment before it is a type.
            (
                "no irrefutable, non-read or opaque position stages a const read, a match arm's \
                 pattern does",
                "\
#![doc = INNER_CAP]
#[doc = OUTER_CAP]
pub(in self::SCOPE_CAP) fn f<'LT>(x: &'LT u8, k: CAPS::Kestrel) -> u8 {
    let LOCAL_CAP = CALL_CAP() + GENF_CAP::<u8>() + MAC_CAP!(TOKEN_CAP);
    let (TUPLE_CAP, b) = (1, 2);
    let c = |CLO_CAP| 1;
    'OUTER: loop { break 'OUTER; }
    match x { y if GUARD_CAP => 1, V2_CAP => 3 }
    _HIDDEN + V2_CAP + Outer::mac!();
    CONST_TY::<u8>::new() + mods::MID_CAP::LEAF_CAP + Limits::MAKE_CAP()
}
macro_rules! m { (PAT_CAP) => {}; }
extern crate foo as ALIAS_CAP;
",
                "\
3 type Kestrel f
4 const TOKEN_CAP f
8 const GUARD_CAP f
8 const V2_CAP f
9 const V2_CAP f
10 type CONST_TY f
10 const LEAF_CAP f
10 type Limits f
10 type MID_CAP f",
            ),
            // Every type definition's own name stages nothing while a type it names does; a `use`
            // path stages no type, whatever its segments; a bare `use`, a `self` leaf after a
            // module (aliased too) and a braced top-level list each stage their leaves, and
            // `super` imports no leaf.
            (
                "a definition names itself and a use path stages its leaves alone",
                "\
use crate::Shapes::Kestrel;
use serde;
use beta::{self};
use crate::cache::{self as stash};
use {crate::alpha::Bravo, crate::charlie::Delta};
use super::super;
enum Gull { A }
union Tern { a: u8 }
type Alias = Kestrel;
trait Draw { type Assoc; }
fn f<Tp>(t: Tp, o: Outer::Inner) { Outer::Mid::<u8>::new(); }
",
                "\
1 use Kestrel -
2 use serde -
3 use beta -
4 use cache -
5 use Bravo -
5 use Delta -
9 type Kestrel Alias
11 type Inner f
11 type Mid f",
            ),
            // A struct literal and an expression path rooted at the standard library stage no
            // type of their uppercase segment, and a lowercase whole path's final identifier no
            // const; a segment before the path's last stages nothing, in an expression or a
            // type.
            (
                "a std-rooted literal or path, a lowercase leaf and a prefix segment stage nothing",
                "\
fn f(v: Outer::Inner::Leaf) {
    let a = std::cmp::Ordering::Less { a: 1 };
    let b = std::cmp::Ordering::Less;
    let c = Limits::lower;
    Outer::Inner::make();
}
",
                "\
1 type Leaf f
4 type Limits f
5 type Inner f",
            ),
            // A `use` of a standard library root bare or through a braced list imports no leaf,
            // and a `self` leaf after `super` names no module, aliased or not.
            (
                "a std root's use and a self after super import no leaf",
                "\
use core;
use std::{cmp, fmt::Write};
use super::super::{self};
use super::super::{self as up};
use crate::store::Ledger;
",
                "\
5 use Ledger -",
            ),
            // A nested use group keeps its list's prefix and root: a std root's nested leaf
            // imports nothing, a project's keeps its leaf, and a nested `self` names the module.
            (
                "a nested use group keeps its prefix and its root",
                "\
use std::{{cmp}};
use crate::{{store::Ledger}};
use beta::{{self}};
",
                "\
2 use Ledger -
3 use beta -",
            ),
        ];
        for (case, src, expected) in cases {
            crate::symbol_index::assert_tagged_refs("rs", src, expected, case);
        }
    }

    /// Spec 117, RUST REFERENCES: a tagged reference under its own `#[cfg(test)]` attribute - a
    /// top-level `use`, a `use` in a function body, a `let` and an expression statement - is test
    /// code, so no `ref_kind` event leaves the file for it.
    #[test]
    fn a_tagged_reference_under_its_own_cfg_test_attribute_is_test_code() {
        let fs = crate::symbol_index::extracted(
            "rs",
            "\
#[cfg(test)]
use crate::fixture::Ledger;
pub fn f() -> u8 {
    #[cfg(test)]
    use crate::fixture::Plover;
    #[cfg(test)]
    let k: Kestrel = KITE_CAP;
    #[cfg(test)]
    probe(LIMIT_CAP);
    WIDTH_CAP
}
",
        );
        let tagged: Vec<(&str, bool)> = fs
            .refs
            .iter()
            .filter(|r| r.ref_kind.is_some())
            .map(|r| (r.name.as_str(), r.is_test))
            .collect();
        assert_eq!(
            tagged,
            [
                ("Ledger", true),
                ("Plover", true),
                ("Kestrel", true),
                ("KITE_CAP", true),
                ("LIMIT_CAP", true),
                ("WIDTH_CAP", false),
            ]
        );
    }

    /// Spec 117, RUST REFERENCES: the tagged references follow the call references in `refs`, in
    /// source order save an impl header's mentions, which follow the rest of their read's, and one
    /// inside a test region, an impl header's mentions included, is marked test code like any
    /// reference there.
    #[test]
    fn tagged_references_follow_the_calls_in_source_order() {
        let fs = crate::symbol_index::extracted(
            "rs",
            "fn a() -> u8 { KITE }\nfn b() -> u8 { KITE + go() }\n#[cfg(test)]\nmod t { impl Draw for Kestrel {} }\n",
        );
        let refs: Vec<_> = fs
            .refs
            .iter()
            .map(|r| {
                (
                    r.name.as_str(),
                    r.enclosing.as_deref(),
                    r.ref_kind.as_deref(),
                    r.is_test,
                )
            })
            .collect();
        assert_eq!(
            refs,
            [
                ("go", Some("b"), None, false),
                ("KITE", Some("a"), Some("const"), false),
                ("KITE", Some("b"), Some("const"), false),
                ("Draw", Some("t::impl Draw for Kestrel"), Some("impl"), true),
                (
                    "Kestrel",
                    Some("t::impl Draw for Kestrel"),
                    Some("impl"),
                    true
                ),
            ]
        );
    }

    /// The definitions and references of a Rust `src`, one line each, ordered by line and then
    /// text: `<line> def <kind> <path> to <end line>`, with ` in <parent>`, ` test`, ` doc
    /// <first>-<last>`, ` out-of-line`, ` under <enclosing inline module path>` and ` at <path
    /// override>` when set; and `<line> ref <ref kind, or call> <name> <caller, or ->`, with ` q
    /// <qualifier><:: or .>` and ` test` when set.
    fn read_lines(src: &str) -> String {
        let fs = crate::symbol_index::extracted("rs", src);
        let defs = fs.defs.iter().map(|d| {
            let tail: String = [
                d.parent.as_ref().map(|p| format!(" in {p}")),
                d.is_test.then(|| " test".to_owned()),
                d.doc.map(|(first, last)| format!(" doc {first}-{last}")),
                d.is_out_of_line_module.then(|| " out-of-line".to_owned()),
                d.enclosing_inline_module_path
                    .as_ref()
                    .map(|e| format!(" under {e}")),
                d.path_override.as_ref().map(|o| format!(" at {o}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            let line = format!(
                "{} def {:?} {} to {}{tail}",
                d.line, d.kind, d.path, d.end_line
            );
            (d.line, line)
        });
        let refs = fs.refs.iter().map(|r| {
            let tail: String = [
                r.qualifier
                    .as_ref()
                    .map(|q| format!(" q {}{}", q.name, if q.path { "::" } else { "." })),
                r.is_test.then(|| " test".to_owned()),
            ]
            .into_iter()
            .flatten()
            .collect();
            let line = format!(
                "{} ref {} {} {}{tail}",
                r.line,
                r.ref_kind.as_deref().unwrap_or("call"),
                r.name,
                r.enclosing.as_deref().unwrap_or("-"),
            );
            (r.line, line)
        });
        let mut lines: Vec<(u32, String)> = defs.chain(refs).collect();
        lines.sort();
        lines
            .into_iter()
            .map(|(_, line)| line)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Spec 117, RUST READS PATTERN AND FORMAT CONSTANTS: a const-spelled name in a refutable
    /// pattern - a match arm's, an `if let`'s, a `while let`'s or a let-else's, nested in a tuple,
    /// or-, range, slice, reference or struct pattern or not - is a const read, a path's leaf
    /// (`Self::MAX`, `Mode::RO`) alike but a primitive's, while a parameter, a plain `let`, a
    /// `for`, a closure parameter, a tuple struct pattern's head and a binder's own name read
    /// none. A format string's inline capture is a const read at its own line - a placeholder's
    /// argument and each width or precision `NAME$` - read from the format argument of each format
    /// macro, its arguments split where a call's are, when that argument is one string literal,
    /// with `{{`, `}}` and escapes skipped, and a named argument's name read neither in the string
    /// nor where it is bound; a lowercase capture, a literal at another argument, a non-format
    /// macro's literal, a token tree read as no argument list and an excluded name read none.
    #[test]
    fn rust_reads_pattern_and_format_constants() {
        let cases = [
            (
                "a const in a match arm's pattern is a const read",
                "\
fn a(k: &str) -> u8 {
    match k {
        REF_KIND_TYPE => 1,
        _ => 0,
    }
}
",
                "\
1 def Function a to 6
3 ref const REF_KIND_TYPE a",
            ),
            (
                "a const in a tuple or an or-pattern is read, as a guard's is",
                "\
fn b(k: (u8, u8)) -> u8 {
    match k {
        (MIN, x) | (x, MAX) if x > LIMIT => x,
        _ => 0,
    }
}
",
                "\
1 def Function b to 6
3 ref const LIMIT b
3 ref const MAX b
3 ref const MIN b",
            ),
            (
                "a const in a range, a slice, a reference or a struct field pattern is read",
                "\
fn c(k: u8) {
    match k {
        0..=TOP | BOTTOM..=9 => 0,
        [FIRST, .., LAST] => 0,
        &S { f: FIELD } => 0,
        _ => 0,
    };
}
",
                "\
1 def Function c to 8
3 ref const BOTTOM c
3 ref const TOP c
4 ref const FIRST c
4 ref const LAST c
5 ref const FIELD c
5 ref field f c q S::
5 ref type S c",
            ),
            (
                "an if let, a while let and a let-else read a const, while a parameter, a plain let, \
                 a for and a closure parameter bind the name",
                "\
fn d(o: Option<u8>, SEVEN: u8) {
    if let Some(ONE) = o {}
    while let Some(TWO) = o {}
    let Some(THREE) = o else { return };
    let FOUR = o;
    for FIVE in [o] {}
    let _ = |SIX: u8| 0;
}
",
                "\
1 def Function d to 8
2 ref const ONE d
3 ref const TWO d
4 ref const THREE d",
            ),
            (
                "a tuple struct pattern's head and a binder's own name read no const, the patterns \
                 under them do",
                "\
fn e(k: Kind) {
    match k {
        Kind::A(B) => 0,
        C(D) => 0,
        E @ F => 0,
        (ref G, mut H) => 0,
    };
}
",
                "\
1 def Function e to 8
1 ref type Kind e
3 ref const B e
3 ref type Kind e
4 ref const D e
5 ref const F e",
            ),
            (
                "a path's const leaf in a pattern is a const read, Self's alike, a primitive's none",
                "\
impl Gauge {
    fn f(n: u8) -> u8 {
        match n {
            Self::MAX => 1,
            Mode::RO => 2,
            u8::MAX => 3,
            _ => 0,
        }
    }
}
",
                "\
1 def Impl impl Gauge to 10
1 ref impl Gauge impl Gauge
2 def Method Gauge::f to 9 in impl Gauge
4 ref const MAX Gauge::f
5 ref const RO Gauge::f
5 ref type Mode Gauge::f",
            ),
            (
                "a format string's inline capture is a const read, a lowercase capture and an \
                 escaped brace none, and assert_eq!'s compared literal is no format string",
                "\
fn g(a: u8, b: u8, out: &str) {
    format!(\"{TEMP}\");
    format!(\"{temp}\");
    format!(\"{{TEMP}}\");
    assert_eq!(a, b, \"{LIMIT}\");
    assert_eq!(out, \"{TEMP}\");
}
",
                "\
1 def Function g to 7
2 ref call format g
2 ref const TEMP g
3 ref call format g
4 ref call format g
5 ref call assert_eq g
5 ref const LIMIT g
6 ref call assert_eq g",
            ),
            (
                "each format macro reads its format string at its own argument, a path-written one \
                 alike, and vec! reads none",
                "\
fn h() {
    format!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    print!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    println!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    eprint!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    eprintln!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    panic!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    format_args!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    unreachable!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    todo!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    unimplemented!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    write!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    writeln!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    assert!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    debug_assert!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    assert_eq!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    assert_ne!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    debug_assert_eq!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    debug_assert_ne!(\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\");
    vec![\"{A0}\", \"{A1}\", \"{A2}\", \"{A3}\"];
    std::println!(\"{A0}\");
}
",
                "\
1 def Function h to 22
2 ref call format h
2 ref const A0 h
3 ref call print h
3 ref const A0 h
4 ref call println h
4 ref const A0 h
5 ref call eprint h
5 ref const A0 h
6 ref call eprintln h
6 ref const A0 h
7 ref call panic h
7 ref const A0 h
8 ref call format_args h
8 ref const A0 h
9 ref call unreachable h
9 ref const A0 h
10 ref call todo h
10 ref const A0 h
11 ref call unimplemented h
11 ref const A0 h
12 ref call write h
12 ref const A1 h
13 ref call writeln h
13 ref const A1 h
14 ref call assert h
14 ref const A1 h
15 ref call debug_assert h
15 ref const A1 h
16 ref call assert_eq h
16 ref const A2 h
17 ref call assert_ne h
17 ref const A2 h
18 ref call debug_assert_eq h
18 ref const A2 h
19 ref call debug_assert_ne h
19 ref const A2 h
20 ref call vec h
21 ref const A0 h",
            ),
            (
                "a placeholder's argument and its width and precision parameters are captures, an \
                 integer, a type, a fill and an escape none, a raw string's text all of it",
                r##"fn i() {
    format!("{A:?} {B:>5} {:W$} {:.P$} {:>1$} {0} {} {c} {D:X$.Y$} {:X} {:Z<5} {E }");
    format!("{{{TEMP}}} }}{{N}} \u{FEFF}{F} \n{G}");
    format!(r"{RAW} \u{FE}");
    format!(r#"{HASH}"#);
}
"##,
                "\
1 def Function i to 6
2 ref call format i
2 ref const A i
2 ref const B i
2 ref const D i
2 ref const E i
2 ref const P i
2 ref const W i
2 ref const X i
2 ref const Y i
3 ref call format i
3 ref const F i
3 ref const G i
3 ref const TEMP i
4 ref call format i
4 ref const FE i
4 ref const RAW i
5 ref call format i
5 ref const HASH i",
            ),
            (
                "a width parameter after the zero flag is its identifier alone, the flag's digit \
                 and a positional width none",
                r#"fn n() {
    format!("{:0W$} {:#0X$x} {:+0Y$} {:01$}", 1);
}
"#,
                "\
1 def Function n to 3
2 ref call format n
2 ref const W n
2 ref const X n
2 ref const Y n",
            ),
            (
                "an unclosed placeholder reads nothing past its brace, and an argument comparing a \
                 name binds no named argument",
                "\
fn o() {
    format!(\"{A} {B\");
    format!(\"{X} {}\", X == 1);
}
",
                "\
1 def Function o to 4
2 ref call format o
2 ref const A o
3 ref call format o
3 ref const X o
3 ref const X o",
            ),
            (
                "a width or precision name runs over the digits and underscores it holds",
                "\
fn p() {
    format!(\"{:COL_W$} {:.PREC2$}\", 1, 2);
}
",
                "\
1 def Function p to 3
2 ref call format p
2 ref const COL_W p
2 ref const PREC2 p",
            ),
            (
                "a format macro's arguments split where a call's do: a turbofish's or a cast's \
                 generic comma ends no argument, a comparison's `<` opens none, and a literal \
                 opening a longer argument is no format string",
                "\
fn q<A, B, W>(a: u8, b: u8, x: u8, y: u8) {
    assert_eq!(h::<A, B>(), \"{X}\");
    assert_eq!(f::<A, B>(), x, \"{Y}\");
    assert_eq!(x as W<A, B>, y, \"{Z}\");
    assert!(a < b, \"{X}\");
    panic!(\"{X}\".to_owned());
}
",
                "\
1 def Function q to 7
2 ref call assert_eq q
2 ref call h q
3 ref call assert_eq q
3 ref call f q
3 ref const Y q
4 ref call assert_eq q
4 ref const Z q
5 ref call assert q
5 ref const X q
6 ref call panic q
6 ref call to_owned q",
            ),
            (
                "a format macro whose token tree is read as no argument list has no format string",
                "\
fn r() {
    format!(\"{X}\", 1 2);
    format!(\"{Y}\" 1);
}
",
                "\
1 def Function r to 4
2 ref call format r
3 ref call format r",
            ),
            (
                "a named argument's name is read neither in the format string nor where it is \
                 bound, its value is, and a non-format macro's assignment stays a read",
                "\
fn j() -> String {
    my!(STATE = 1);
    format!(
        \"{TEMP} {MAX} {n}\",
        TEMP = 1,
        n = LIMIT,
    )
}
",
                "\
1 def Function j to 8
2 ref call my j
2 ref const STATE j
3 ref call format j
4 ref const MAX j
6 ref const LIMIT j",
            ),
            (
                "a capture on a multi-line format string's later line is read at that line",
                "fn k() {\n    println!(\n        \"first {A}\nsecond {B}\"\n    );\n}\n",
                "\
1 def Function k to 6
2 ref call println k
3 ref const A k
4 ref const B k",
            ),
            (
                "a capture naming a std import or an enclosing const generic stages nothing",
                "\
use std::f64::consts::PI;
fn l<const N: usize>() {
    format!(\"{PI} {N} {Self} {M}\");
}
",
                "\
2 def Function l to 4
3 ref call format l
3 ref const M l",
            ),
            (
                "a format argument that is no lone string literal reads nothing, a comment beside \
                 it aside, and a format macro nested in a token tree is read",
                "\
fn m(a: u8, ok: bool) {
    println!();
    assert!(ok);
    format!(concat!(\"{A}\", \"x\"));
    assert_eq!(a, a, /* c */ \"{B}\");
    assert_eq!(f(a, a), a, \"{C}\");
    format!(\"{D}\",);
    vec![format!(\"{E}\")];
    my!(\"{F}\");
}
",
                "\
1 def Function m to 10
2 ref call println m
3 ref call assert m
4 ref call concat m
4 ref call format m
5 ref call assert_eq m
5 ref const B m
6 ref call assert_eq m
6 ref call f m
6 ref const C m
7 ref call format m
7 ref const D m
8 ref call format m
8 ref call vec m
8 ref const E m
9 ref call my m",
            ),
        ];
        for (why, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{why}");
        }
    }

    /// Spec 117, MACRO TOKEN TREES: a macro invocation's token tree is re-parsed and read like
    /// the code around it - a call inside `vec![..]`, a constant inside `assert_eq!(..)`, a call
    /// inside `json!({"k": f(x)})` and a `static` inside `thread_local!` yield a call, a const, a
    /// call and a definition at their lines, the `static` in braces or parentheses, with or
    /// without the `;` after its last declaration and with or without a line comment after that -
    /// and a `macro_rules!` body yields nothing. A re-parsed definition takes its doc, path,
    /// parent, test flag and inline module path as the same item written outside a macro does, and
    /// a re-parsed reference stages with the invocation's generic parameters, `Self`, `self` and
    /// test region; where a row writes a plain twin beside a macro line, the two read alike.
    #[test]
    fn macro_token_trees_are_read() {
        let cases = [
            (
                "a call inside vec![..] is a call at its line",
                "fn a() {\n    let v = vec![g(1), h(2)];\n}\n",
                "\
1 def Function a to 3
2 ref call g a
2 ref call h a
2 ref call vec a",
            ),
            (
                "a constant inside assert_eq!(..) is a const read at its line",
                "fn b(c: u32) {\n    assert_eq!(c, LIMIT);\n}\n",
                "\
1 def Function b to 3
2 ref call assert_eq b
2 ref const LIMIT b",
            ),
            (
                "a call inside json!({..}) is a call though neither parse accepts the token tree",
                "fn d(x: u8) {\n    let j = json!({\"k\": f(x), \"m\": [g(x)]});\n}\n",
                "\
1 def Function d to 3
2 ref call f d
2 ref call g d
2 ref call json d",
            ),
            (
                "a call after a top-level separator neither parse accepts is a call",
                "fn s() {\n    m!(\"k\": f(1));\n}\n",
                "\
1 def Function s to 3
2 ref call f s
2 ref call m s",
            ),
            (
                "a static inside thread_local! is a definition at its line, as its plain twin is",
                "\
use std::cell::RefCell;
thread_local! {
    /// The slot.
    static SLOT: RefCell<u32> = RefCell::new(0);
}
/// The plain.
static PLAIN: RefCell<u32> = RefCell::new(0);
",
                "\
2 ref call thread_local -
4 def Static SLOT to 4 doc 3-3
7 def Static PLAIN to 7 doc 6-6",
            ),
            (
                "a static inside thread_local!(..) is a definition at its line, as its plain twin \
                 is, the calls of its const block its own, and no read of a constant of its name",
                "\
use std::cell::Cell;
const X: u8 = 1;
fn f() {
    thread_local!(static X: u8 = 0);
    static Y: u8 = 0;
}
thread_local!(static FOO: Cell<u32> = const { Cell::new(seed()) });
static PLAIN: Cell<u32> = const { Cell::new(seed()) };
fn seed() -> u32 { 1 }
",
                "\
2 def Constant X to 2
3 def Function f to 6
4 def Static f::X to 4 in f
4 ref call thread_local f
5 def Static f::Y to 5 in f
7 def Static FOO to 7
7 ref call seed FOO
7 ref call thread_local -
8 def Static PLAIN to 8
8 ref call seed PLAIN
9 def Function seed to 9",
            ),
            (
                "a last static thread_local! holds without its `;` is a definition at its line, as \
                 its plain twin is",
                "\
thread_local! {
    static A: u8 = g();
    pub static B: u8 = h()
}
pub static C: u8 = h();
",
                "\
1 ref call thread_local -
2 def Static A to 2
2 ref call g A
3 def Static B to 3
3 ref call h B
5 def Static C to 5
5 ref call h C",
            ),
            (
                "a last static before a line comment in thread_local! is a definition at its line, \
                 as its plain twin is",
                "\
thread_local! {
    static A: u8 = g();
    static B: u8 = h() // the last
}
thread_local!(static D: u8 = h() // the last
);
static C: u8 = h(); // the last
",
                "\
1 ref call thread_local -
2 def Static A to 2
2 ref call g A
3 def Static B to 3
3 ref call h B
5 def Static D to 5
5 ref call h D
5 ref call thread_local -
7 def Static C to 7
7 ref call h C",
            ),
            (
                "a macro_rules! body is a template and yields nothing",
                "macro_rules! mk {\n    ($e:expr) => { call_it($e) + CAP + vec![h(1)].len() };\n}\n",
                "1 def Macro mk to 3",
            ),
            (
                "a nested invocation is read too",
                "fn n() {\n    outer!(inner!(deep(1)), K2);\n}\n",
                "\
1 def Function n to 3
2 ref call deep n
2 ref call inner n
2 ref call outer n
2 ref const K2 n",
            ),
            (
                "a token tree's reference to an enclosing generic parameter stages nothing",
                "\
fn gen<T: Default>(w: Wrap<T>) {
    let a = Wrap::<T>::new();
    dbg!(Wrap::<T>::new());
}
",
                "\
1 def Function gen to 4
1 ref type Wrap gen
2 ref call new gen q Wrap::
2 ref type Wrap gen
3 ref call dbg gen
3 ref call new gen q Wrap::
3 ref type Wrap gen",
            ),
            (
                "a token tree's Self and self are the invocation's impl type",
                "\
struct S;
impl S {
    fn a(&self) {
        self.b();
        Self::c();
        dbg!(self.b(), Self::c());
    }
}
",
                "\
1 def Type S to 1
2 def Impl impl S to 8
2 ref impl S impl S
3 def Method S::a to 7 in impl S
4 ref call b S::a q S.
5 ref call c S::a q S::
6 ref call b S::a q S.
6 ref call c S::a q S::
6 ref call dbg S::a",
            ),
            (
                "a re-parsed definition takes the invocation's path and parent",
                "\
mod outer {
    fn host() {
        thread_local! {
            static CELL: u8 = 0;
        }
        static PLAIN: u8 = 0;
    }
}
",
                "\
1 def Module outer to 8
2 def Method outer::host to 7 in outer
3 ref call thread_local outer::host
4 def Static outer::host::CELL to 4 in outer::host
6 def Static outer::host::PLAIN to 6 in outer::host",
            ),
            (
                "a re-parsed item is test code under the invocation's or its own test attribute",
                "\
#[cfg(test)]
thread_local! {
    static T1: u8 = probe(1);
}
thread_local! {
    #[cfg(test)]
    static T2: u8 = 0;
}
items! {
    #[cfg(test)]
    use crate::fixture::Probe;
}
#[cfg(test)]
mod tests {
    fn t() {
        vec![probe(2)];
    }
}
",
                "\
2 ref call thread_local - test
3 def Static T1 to 3 test
3 ref call probe T1 test
5 ref call thread_local -
7 def Static T2 to 7 test
9 ref call items -
11 ref use Probe - test
14 def Module tests to 18 test
15 def Method tests::t to 17 in tests test
16 ref call probe tests::t test
16 ref call vec tests::t test",
            ),
            (
                "a re-parsed reference is at its own line and column, the token tree's first line \
                 and the lines after it alike",
                "fn w() {\n    m!\n    (g(1));\n    n!(\n        h(2),\n        k(3)\n    );\n}\n",
                "\
1 def Function w to 8
2 ref call m w
3 ref call g w
4 ref call n w
5 ref call h w
6 ref call k w",
            ),
            (
                "an empty token tree yields nothing",
                "fn e() {\n    m!();\n    n![];\n}\n",
                "\
1 def Function e to 4
2 ref call m e
3 ref call n e",
            ),
            (
                "a re-parsed out-of-line module is placed under the invocation's inline module",
                "\
mod plat {
    cfg_if! {
        if #[cfg(unix)] {
            mod sys;
        }
    }
    mod plain;
}
",
                "\
1 def Module plat to 8
2 ref call cfg_if plat
3 ref call cfg plat
3 ref call unix plat
4 def Module plat::sys to 4 in plat out-of-line under plat
7 def Module plat::plain to 7 in plat out-of-line under plat",
            ),
        ];
        for (case, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{case}");
        }
    }

    /// Spec 117, MACRO TOKEN TREES: a token run re-parses in place only where its wrapper's opening
    /// bytes fit before it, the argument list's two at the file's first byte and none for items,
    /// and is refused one byte short of that; the `;` the items wrapper serves after a run that
    /// ends its last item already is an empty statement.
    #[test]
    fn a_token_run_re_parses_only_where_its_wrapper_opening_fits() {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let call = "(source_file (expression_statement (call_expression function: (identifier) \
                    arguments: (arguments (identifier)))))";
        let item = "(source_file (function_item name: (identifier) parameters: (parameters) \
                    body: (block)) (empty_statement))";
        let cases = [
            ("  x", 2..3, ARGUMENT_LIST, Some(call)),
            ("  x", 1..3, ARGUMENT_LIST, None),
            ("fn f(){}", 0..8, ITEMS, Some(item)),
        ];
        for (src, span, wrapper, expected) in cases {
            let parsed = reparse(&mut parser, &Source::new(src), &span, wrapper);
            assert_eq!(
                parsed.map(|tree| tree.root_node().to_sexp()).as_deref(),
                expected,
                "{src:?} over {span:?}"
            );
        }
    }

    /// Spec 117, MACRO TOKEN TREES: the corners of the token read read as their plain twins do.
    /// An invocation nested in another's token tree has no generic parameter, impl or inline
    /// module around it in the tree it was re-parsed in, so its token tree stages with those of
    /// its outer invocation ([`Scope::at`]); an impl re-parsed out of a token tree gives its
    /// methods its self type's path, read off its re-parse ([`def_paths`]), and encloses its
    /// header's `impl` mentions, inside a function too; and what a token tree
    /// neither parse accepts holds inside a token tree its argument-list parse breaks is read
    /// once, by that token tree's own read ([`read_tokens`]), never by the outer parse as well,
    /// while one that parse holds whole is read inside it, as is a `,` or `:` it holds inside a
    /// subtree with no error, a generic argument list's, which cuts nothing.
    #[test]
    fn a_token_tree_corner_reads_as_its_plain_twin() {
        let cases = [
            (
                "a nested token tree's generic parameter stages nothing and its self is the impl's",
                "\
struct S;
impl S {
    fn a<T>(&self) {
        outer!(inner!(self.b(), Wrap::<T>::new()));
    }
}
",
                "\
1 def Type S to 1
2 def Impl impl S to 6
2 ref impl S impl S
3 def Method S::a to 5 in impl S
4 ref call b S::a q S.
4 ref call inner S::a
4 ref call new S::a q Wrap::
4 ref call outer S::a
4 ref type Wrap S::a",
            ),
            (
                "a nested token tree's out-of-line module is placed under the inline module",
                "mod plat {\n    outer! {\n        inner! { mod sys; }\n    }\n}\n",
                "\
1 def Module plat to 5
2 ref call outer plat
3 def Module plat::sys to 3 in plat out-of-line under plat
3 ref call inner plat",
            ),
            (
                "a token tree's impl gives its method its self type's path",
                "struct S;\nitems! {\n    impl S {\n        fn f() {}\n    }\n}\n",
                "\
1 def Type S to 1
2 ref call items -
3 def Impl impl S to 5
3 ref impl S impl S
4 def Method S::f to 4 in impl S",
            ),
            (
                "a fn-local token tree's trait impl header is the impl's, never the function's",
                "fn f() {\n    items! { impl Draw for Kestrel {} }\n}\n",
                "\
1 def Function f to 3
2 def Impl f::impl Draw for Kestrel to 2 in f
2 ref call items f
2 ref impl Draw f::impl Draw for Kestrel
2 ref impl Kestrel f::impl Draw for Kestrel",
            ),
            (
                "a struct inside a broken token tree is one definition with one field and one type read",
                "fn z() {\n    m!({ \"k\": struct P(Q); });\n}\n",
                "\
1 def Function z to 3
2 def Field z::P.0 to 2 in z::P
2 def Type z::P to 2 in z
2 ref call m z
2 ref type Q z",
            ),
            (
                "a token tree the broken argument-list parse holds whole is read inside it",
                "fn y() {\n    m!(S { x: K } +);\n}\n",
                "\
1 def Function y to 3
2 ref call m y
2 ref const K y
2 ref field x y q S::
2 ref type S y",
            ),
            (
                "a separator inside a subtree the broken argument-list parse holds whole cuts nothing",
                "\
fn p() {
    m!(\"k\": pair::<A, B>(x));
    m!(x => Wrap::<A, B>::new(), y => h(1));
    pair::<A, B>(x);
    Wrap::<A, B>::new();
}
",
                "\
1 def Function p to 6
2 ref call m p
2 ref call pair p
2 ref call x p
2 ref type A p
2 ref type B p
3 ref call h p
3 ref call m p
3 ref call new p q Wrap::
3 ref type A p
3 ref type B p
3 ref type Wrap p
4 ref call pair p
4 ref call x p
4 ref type A p
4 ref type B p
5 ref call new p q Wrap::
5 ref type A p
5 ref type B p
5 ref type Wrap p",
            ),
        ];
        for (case, src, expected) in cases {
            assert_eq!(read_lines(src), expected, "{case}");
        }
    }

    /// Spec 117, RUST REFERENCES: the tagged reference pass reads Rust alone, so a TypeScript type
    /// name, a `type_identifier` in its grammar too, stages no row of its own: its one row is the
    /// type reference the TypeScript query's `@reference.type` capture tags (spec 117, CAPTURES).
    #[test]
    fn the_tagged_reference_pass_reads_rust_alone() {
        crate::symbol_index::assert_tagged_refs(
            "ts",
            "let k: Kestrel = q;\n",
            "1 type Kestrel k",
            "another language's type stages nothing beyond its capture's row",
        );
    }

    /// Spec 117, RUST REFERENCES: no name of [`RUST_PRELUDE`] stages a row, imported by a `use` or
    /// named as a type, and the constant holds exactly the pinned names.
    #[test]
    fn no_rust_prelude_name_is_tagged_as_a_use_or_a_type() {
        assert_eq!(
            RUST_PRELUDE.join(" "),
            "Copy Send Sized Sync Unpin Drop Fn FnMut FnOnce AsyncFn AsyncFnMut AsyncFnOnce Clone \
             Eq Ord PartialEq PartialOrd AsMut AsRef From Into Default Debug Hash \
             DoubleEndedIterator ExactSizeIterator Extend IntoIterator Iterator Option Some None \
             Result Ok Err ToOwned Box String ToString Vec TryFrom TryInto FromIterator"
        );
        let names = RUST_PRELUDE.join(", ");
        crate::symbol_index::assert_tagged_refs(
            "rs",
            &format!(
                "use crate::prelude::{{{names}}};\nfn f(a: ({names})) {{}}\nfn g(b: Plover) {{}}\n"
            ),
            "3 type Plover g",
            "no prelude name is tagged",
        );
    }

    /// A doc span: its first and last 1-based line.
    type DocSpan = Option<(u32, u32)>;

    /// The doc span of `fs` and each of its definitions' as `(name, span)`, the definitions in
    /// line order: the one projection the doc-span tests compare whole.
    fn doc_spans(fs: &FileSymbols) -> (DocSpan, Vec<(&str, DocSpan)>) {
        let mut defs: Vec<_> = fs
            .defs
            .iter()
            .map(|d| (d.line, d.name.as_str(), d.doc))
            .collect();
        defs.sort();
        (
            fs.doc,
            defs.into_iter().map(|(_, name, doc)| (name, doc)).collect(),
        )
    }

    /// RUST DOC SPANS ARE EXTRACTED: a definition's span runs from its first outer doc line - a
    /// `///` line, a `/** */` block or a name-value `#[doc = ".."]` - to its last, the attributes
    /// and plain comments between them inside it and those before the first or after the last
    /// outside it, over a tuple field's `pub`, an enum variant's, an impl block's and a method's
    /// alike, and up to the first other node only; a file opening with inner doc lines - `//!`,
    /// `/*! */`, `#![doc = ".."]` - has its file span from the first to the last of them, an inner
    /// doc inside an item's body joining neither the file's span nor the item's; a
    /// `#[doc(hidden)]`, a doc attribute whose value is no string literal (`include_str!(..)`,
    /// `concat!(..)`), a name-value attribute not naming `doc` (`#[must_use = ".."]`), `////`,
    /// `/**/` and `/***/` is no doc line, while a raw string value is one; and under a fixture
    /// query a `@doc` capture in a definition's match gives that definition the captured span,
    /// over the rule's, while a capture in the match of a definition the extraction drops gives no
    /// other definition a span, and a capture in a match that tags nothing gives the file its
    /// span, the first such match's, over the rule's.
    #[test]
    fn rust_doc_spans_are_extracted() {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let fixture = compiled(
            &language,
            "((line_comment)* @doc . (function_item name: (identifier) @name) @definition.function)\n\
             ((line_comment)* @doc . (const_item name: (identifier) @name) @definition.constant)\n\
             ((block_comment) @doc)\n",
        );
        // (case, whether the fixture query reads the source - else the registered one does -, the
        // source, its file span, each definition's span)
        let rows = [
            (
                "doc lines around a doc(hidden) attribute",
                false,
                "/// First.\n#[doc(hidden)]\n/// Last.\npub fn f() {}\n",
                None,
                vec![("f", Some((1, 3)))],
            ),
            (
                "inner line docs after a plain comment open the file",
                false,
                "// Licence.\n//! The crate.\n//! More.\n\nfn g() {}\n",
                Some((2, 3)),
                vec![("g", None)],
            ),
            (
                "an inner doc inside a module's body",
                false,
                "//! Crate.\n\n/// M.\nmod m {\n    //! Inner.\n    fn b() {}\n}\n",
                Some((1, 1)),
                vec![("m", Some((3, 3))), ("b", None)],
            ),
            (
                "plain comments and attributes inside the span and outside it",
                false,
                "// plain\n/// A.\n// plain\n#[doc = \"B.\"]\n// trail\n#[derive(Debug)]\nstruct S;\n",
                None,
                vec![("S", Some((2, 4)))],
            ),
            (
                "an outer doc block",
                false,
                "/**\n * Block.\n */\nfn b() {}\n",
                None,
                vec![("b", Some((1, 3)))],
            ),
            (
                "no doc line",
                false,
                "#[doc(hidden)]\nfn h() {}\n////\nfn i() {}\n/**/\nfn j() {}\n/***/\nfn k() {}\n",
                None,
                vec![("h", None), ("i", None), ("j", None), ("k", None)],
            ),
            (
                "a name-value attribute not naming doc",
                false,
                "#[must_use = \"use it\"]\nfn m() {}\n",
                None,
                vec![("m", None)],
            ),
            (
                "a doc value that is no string literal",
                false,
                "#![doc = include_str!(\"../README.md\")]\n#[doc = include_str!(\"x.md\")]\nfn d() {}\n/// A.\n#[doc = concat!(\"B\", \".\")]\n/// C.\nfn e() {}\n",
                None,
                vec![("d", None), ("e", Some((4, 6)))],
            ),
            (
                "raw string doc values",
                false,
                "#![doc = r\"Crate.\"]\n#[doc = r#\"Raw.\"#]\nfn r() {}\n",
                Some((1, 1)),
                vec![("r", Some((2, 2)))],
            ),
            (
                "an inner doc attribute and block, then an item's doc",
                false,
                "#![doc = \"Crate.\"]\n/*! More. */\n/// Item.\nfn i() {}\n",
                Some((1, 2)),
                vec![("i", Some((3, 3)))],
            ),
            (
                "a tuple field, a variant, an impl block and a method",
                false,
                "/// T.\npub struct T(\n    /// Zero.\n    pub u8,\n);\n/// E.\nenum E {\n    /// A.\n    A,\n}\n/// Impl.\nimpl E {\n    /// M.\n    fn m() {}\n}\n",
                None,
                vec![
                    ("T", Some((1, 1))),
                    ("0", Some((3, 3))),
                    ("E", Some((6, 6))),
                    ("A", Some((8, 8))),
                    ("impl E", Some((11, 11))),
                    ("m", Some((13, 13))),
                ],
            ),
            (
                "a doc line above another node",
                false,
                "/// Use.\nuse x;\nfn u() {}\n",
                None,
                vec![("u", None)],
            ),
            ("an empty file", false, "", None, vec![]),
            (
                "a capture gives its definition the span",
                true,
                "// One.\n// Two.\nfn f() {}\nfn g() {}\n",
                None,
                vec![("f", Some((1, 2))), ("g", None)],
            ),
            (
                "a capture wins over the rule",
                true,
                "/// R.\n// plain\nfn r() {}\n",
                None,
                vec![("r", Some((1, 2)))],
            ),
            (
                "a dropped definition's capture",
                true,
                "fn f() {}\n// Gone.\nconst _: u8 = 0;\n",
                None,
                vec![("f", None)],
            ),
            (
                "a capture in a match that tags nothing wins over the rule",
                true,
                "/* Licence. */\n//! The crate.\nstruct S;\n",
                Some((1, 1)),
                vec![],
            ),
            (
                "the first match that tags nothing gives the file its span",
                true,
                "/* One. */\n/* Two. */\nstruct S;\n",
                Some((1, 1)),
                vec![],
            ),
        ];
        for (case, under_fixture, src, file, defs) in rows {
            let fs = if under_fixture {
                extract(src, Lang::Rust, &fixture).expect("the fixture query extracts the source")
            } else {
                crate::symbol_index::extracted("rs", src)
            };
            assert_eq!(doc_spans(&fs), (file, defs), "{case}");
        }
    }

    /// The file's doc span is its own tree's: under a fixture query whose one pattern captures a
    /// call as `@doc` in a match that tags nothing, a file whose only call sits in a macro's
    /// token tree, read by the token tree's re-parse alone, has no span, and a file with a call
    /// of its own before one in a token tree has its own call's.
    #[test]
    fn a_token_tree_re_parse_gives_the_file_no_doc_span() {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let fixture = compiled(&language, "((call_expression) @doc)\n");
        let rows = [
            ("fn f() {\n    m!(g());\n}\n", None),
            ("fn f() {\n    g();\n    m!(h());\n}\n", Some((2, 2))),
        ];
        for (src, file) in rows {
            let fs = extract(src, Lang::Rust, &fixture).expect("the fixture query extracts");
            assert_eq!(fs.doc, file, "{src:?}");
        }
    }
}
