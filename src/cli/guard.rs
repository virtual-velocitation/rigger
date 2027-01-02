use super::{
    conductor, handed_stamp, instruction_layer_root, over_the_run_store_at, progress,
    refresh_registry_entry, relaunch, require_store_dir, runscope, session_run_id, session_spawn,
    untold_messages_in_time, IfMoved, Namespaced, Path, PathBuf, Res, Site, Store,
    GREP_GUARD_MESSAGE, RIGGER_DIR,
};
use rigger::conductor::TreeDuty;
use rigger::gate::is_variable_name;
use rigger::prompt_surface::{
    GREP_GUARD_CAT_WAITS, GUARD_WRITE_DENY, GUARD_WRITE_NO_ROOT, GUARD_WRITE_PAYLOAD_UNREADABLE,
    GUARD_WRITE_ROOT_EMPTY, GUARD_WRITE_ROOT_MISSING, GUARD_WRITE_ROOT_RELATIVE,
    GUARD_WRITE_STDERR_PREFIX, GUARD_WRITE_UNKNOWN_ARG, STOP_HOOK_HELD, STOP_HOOK_UNCOMMITTED,
    TELL_HOOK_MESSAGES, TELL_HOOK_OPERATOR, TELL_HOOK_OPERATOR_AND_MESSAGES,
    TELL_HOOK_ORCHESTRATORS, TELL_HOOK_OWNER, TELL_HOOK_OWNER_AND_ORCHESTRATORS, TELL_HOOK_REFUSAL,
    TELL_HOOK_REFUSED,
};
use rigger_domain::prompt_surface::{debug_escaped, fill};
use rigger_domain::telling::{self, Due, Hearer};

/// A `rigger grep-guard` decision: pass the tool call through untouched, or block it with the
/// reason shown to the agent (the graph-first lookup's stated message, spec 92 criterion 4, or
/// that a `cat` has nothing to read, spec 228). There is deliberately no "allow with a rewritten
/// input" decision: Claude Code runs every matching PreToolUse hook in parallel on the ORIGINAL tool input and keeps
/// whichever hook's `updatedInput` arrives last, so a rewrite of ours can be silently
/// overwritten by a sibling rewriting hook (the `rtk` rewriter turns `grep x` into
/// `rtk grep x` from the same original text) - lesson-u101c2r3-grep-guard-literal-not-stripped.
#[derive(Debug, PartialEq, Eq)]
enum GuardDecision {
    Allow,
    Deny(String),
}

impl GuardDecision {
    /// The PreToolUse hook stdout for this decision: `{}` for an allow (no opinion, no
    /// rewrite), a `hookSpecificOutput` deny verdict carrying the reason otherwise.
    fn hook_output(&self) -> serde_json::Value {
        match self {
            Self::Allow => serde_json::json!({}),
            Self::Deny(reason) => serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason,
                }
            }),
        }
    }
}

/// The escape-hatch marker: a word inside a trailing shell comment (`grep x src # --literal`).
/// The shell discards the comment before any command runs, so the marker never reaches grep
/// no matter which hook's rewrite of the command wins - the hatch needs no rewrite at all.
const LITERAL_MARKER: &str = "--literal";

/// The pure decision core of `rigger grep-guard`: given the PreToolUse tool name and its raw
/// `tool_input`, decide whether this call passes through untouched or is denied, for one of two
/// reasons.
///
/// A search for a name bounces toward the graph's combined lookup (`rigger_graph` `lookup`; spec
/// 92, criterion 4, HOOK SCOPE amendment d-spec92-hook-no-target-axis). It has NO target axis - a
/// shell command's real search target is undecidable from its text alone (`..`, `*`, `~`, `$(pwd)`, a
/// redirection, a symlink all defeat a path-based guess) - so every `Grep` tool call and
/// every `Bash` command that searches for a name ([`invokes_name_search`]: a `grep`, `git grep`
/// or `rg`, or a `sed` or `awk` pattern search) is denied inside a rigger project, with no
/// path/target ever inspected. A [`LITERAL_MARKER`] in a shell comment of a `Bash` `grep` command is its sole, deliberate escape hatch (Design's
/// CONSTRAINTS WALK: "a literal-text lookup - `--literal` passes the hook"); a bare
/// `--literal` argv word is denied like any other grep, because it would reach grep itself
/// (`unrecognized option '--literal'`) whenever a sibling hook's rewrite wins. The built-in
/// `Grep` tool has no comment slot, so a genuinely literal search through it runs as a `Bash`
/// grep instead - the stated message names exactly that path.
///
/// A `Bash` command holding a `cat` that names no file and is given no input is refused, since
/// the `cat` would wait on the session's own ([`Commands`] says which `cat` that is; spec 228),
/// whatever its comments say.
///
/// Pure (no I/O), so the decision is unit-testable against synthesized hook payloads without
/// spawning a real hook process.
fn grep_guard_decision(tool_name: &str, tool_input: &serde_json::Value) -> GuardDecision {
    match tool_name {
        "Grep" => GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string()),
        "Bash" => {
            let command = tool_input
                .get("command")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let words = shell_words(command);
            if invokes_name_search(&words.argv)
                && !words.comments.iter().any(|w| w == LITERAL_MARKER)
            {
                GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string())
            } else if a_cat_waits(command) {
                GuardDecision::Deny(GREP_GUARD_CAT_WAITS.to_string())
            } else {
                GuardDecision::Allow
            }
        }
        _ => GuardDecision::Allow,
    }
}

/// A Bash command line split the way a real shell splits it: `argv` holds every word a
/// command could receive, `comments` every whitespace-separated word inside a `#` comment
/// (text the shell discards before anything runs).
#[derive(Default)]
struct ShellWords {
    argv: Vec<String>,
    comments: Vec<String>,
}

/// The characters that, beside whitespace, end a shell word outside any quote.
const SHELL_OPERATORS: &str = "|;&()<>";

/// Splits a Bash command line into real shell WORDS, each resolved to what a real shell would
/// pass as argv, in ONE coherent walk ([`ShellWalk`]) that tracks quote state and finds word
/// boundaries in the same scan (reject-fix round 5: sdet-u92c4r4-backslash-newline-continuation-still-bypasses-
/// the-guard - splitting on delimiters first let a line continuation split one command name
/// into two dead fragments). Outside any quote, whitespace and the metacharacters that can
/// fuse two commands (or a command and a redirected path) with no whitespace between them -
/// [`SHELL_OPERATORS`], a backtick and `$` - end the current word (reject-fixes
/// adj-u92c4r2-verdict-reject-shell-metachar-bypass and sdet-u92c4r5-redirect-metachar-fuses-
/// guarded-path-first-segment; spec 92's HOOK SCOPE amendment names `; | & ( ) < >`
/// verbatim). Single quotes bracket a LITERAL run; double quotes bracket a run where only
/// `\\`, `\"`, `` \` ``, `\$` and a line continuation are escapes; outside any quote a
/// backslash escapes the very next character literally, except a backslash-newline, which
/// vanishes with no separator exactly as a real shell removes it. Quoting can open and close
/// more than once within one word - `g''rep`, `"grep"`, `'grep'` and `gr\ep` all resolve to
/// `grep`. An unquoted `#` opens a comment only where it begins a word right after whitespace,
/// one of [`SHELL_OPERATORS`], or the start of the line - never after `$` (`$#` is a parameter) or
/// inside a word (`a#b`) - so a `#` can never hide a real invocation; the comment runs to the
/// next newline and its words land in `comments`, never `argv`. Quote state is coarse by the
/// same design this guard already accepts: a quote inside a double-quoted substitution or a
/// here-document's body opens or closes like any other, the rare false positive the comment marker exists to pass through.
fn shell_words(command: &str) -> ShellWords {
    ShellWalk::over(command, false).words
}

/// Whether one command of a Bash command line is a `cat` that would wait on the session's own
/// input ([`Commands`]). It is said of no line that leaves a quote, a substitution, a parenthesis
/// or a construct open, since such a line does not parse.
fn a_cat_waits(command: &str) -> bool {
    let mut walk = ShellWalk::over(command, true);
    walk.end_command_word();
    walk.open.is_empty() && walk.commands.finish()
}

/// The one walk of a Bash command line's quotes, line continuations and comments, in either of two
/// readings. The flat one splits it into the [`ShellWords`] a name search is looked for in. The
/// `nested` one also follows what stands inside what - substitutions, parentheses, here-document
/// bodies - and hands [`Commands`] each word, redirection and separator outside all of them.
struct ShellWalk<'a> {
    nested: bool,
    chars: std::str::Chars<'a>,
    /// The character before the one being read.
    prev: Option<char>,
    /// The text of the word being read.
    current: String,
    /// What stands open, outermost first, each by the character that closes it: the quote being
    /// read, and in the nested reading whatever holds it. A `$'` stands as `$`, and the inner
    /// parenthesis of a `((`, where `<<` shifts, as `(`.
    open: Vec<char>,
    words: ShellWords,
    /// In the nested reading, the word outside everything `open`: `None` before it begins, then
    /// whether `current` holds its whole text, which it does not once an expansion or a glob is in it.
    word: Option<bool>,
    /// In the nested reading, the here-documents whose bodies follow the line being read, each its
    /// delimiter and whether its lines lose their leading tabs.
    bodies: Vec<(String, bool)>,
    commands: Commands,
}

impl<'a> ShellWalk<'a> {
    /// The walk of the whole of `command`, `nested` or flat.
    fn over(command: &'a str, nested: bool) -> Self {
        let mut walk = ShellWalk {
            nested,
            chars: command.chars(),
            prev: None,
            current: String::new(),
            open: Vec::new(),
            words: ShellWords::default(),
            word: None,
            bodies: Vec::new(),
            commands: Commands::default(),
        };
        while let Some(c) = walk.chars.next() {
            walk.step(c);
        }
        if !nested {
            walk.end_argv_word();
        }
        walk
    }

    /// Reads the character `c`, just taken from `chars`.
    fn step(&mut self, c: char) {
        let prev = self.prev.replace(c);
        let next = self.chars.clone().next();
        let inside = self.open.last().copied();
        if c == '\\' && next == Some('\n') && inside != Some('\'') {
            self.chars.next();
            return;
        }
        if c == '#'
            && matches!(inside, None | Some(')' | '`'))
            && prev.is_none_or(|p| p.is_whitespace() || SHELL_OPERATORS.contains(p))
        {
            return self.comment();
        }
        let ends_word = c.is_whitespace() || SHELL_OPERATORS.contains(c);
        if inside.is_none() && !ends_word {
            self.word.get_or_insert(true);
        }
        match (inside, c) {
            (Some('\'' | '$'), '\'') | (Some('"'), '"') => {
                self.open.pop();
            }
            (Some('\''), _) => self.current.push(c),
            (Some('"'), '\\') if !matches!(next, Some('\\' | '"' | '$' | '`')) => {
                self.current.push(c);
            }
            (_, '\\') => self.current.extend(self.chars.next()),
            (_, '$' | '`') if self.nested && inside != Some('$') => {
                self.expansion(c, next, inside);
            }
            (Some('"' | '$'), _) => self.current.push(c),
            // Inside a double-quoted `${ }` a single quote is a character like any other.
            (Some('}'), '\'') if self.open.contains(&'"') => {}
            (_, '"' | '\'') => self.open.push(c),
            _ if !self.nested && (ends_word || matches!(c, '$' | '`')) => self.end_argv_word(),
            (Some('}'), '}') => {
                self.open.pop();
            }
            (Some('}'), _) => {}
            _ if ends_word => self.operator(c, prev, next, inside),
            _ => {
                if inside.is_none() && "*?[".contains(c) {
                    self.word = Some(false);
                }
                self.current.push(c);
            }
        }
    }

    /// Passes over the comment a `#` just opened, up to its newline.
    fn comment(&mut self) {
        let rest = self.chars.as_str();
        let comment = rest.split('\n').next().unwrap_or(rest);
        self.chars = rest[comment.len()..].chars();
        let words = comment.split_whitespace().map(str::to_string);
        self.words.comments.extend(words);
    }

    /// Ends the `argv` word being read, if one is.
    fn end_argv_word(&mut self) {
        if !self.current.is_empty() {
            self.words.argv.push(std::mem::take(&mut self.current));
        }
    }

    /// Hands [`Commands`] the word being read outside everything `open`, if one is.
    fn end_command_word(&mut self) {
        let text = std::mem::take(&mut self.current);
        if let Some(known) = self.word.take() {
            self.commands.word(known.then_some(&text));
        }
    }

    /// Reads a `$` or a backtick, whose expansion leaves the text of the word it stands in unknown.
    fn expansion(&mut self, c: char, next: Option<char>, inside: Option<char>) {
        self.word = self.word.map(|_| false);
        let closer = match (c, next) {
            ('`', _) if inside == Some('`') => {
                self.open.pop();
                return;
            }
            ('`', _) => {
                self.open.push('`');
                return;
            }
            (_, Some('(')) => ')',
            (_, Some('{')) => '}',
            (_, Some('\'')) if inside != Some('"') => '$',
            _ => return,
        };
        self.prev = self.chars.next();
        self.open.push(closer);
    }

    /// Reads whitespace or one of [`SHELL_OPERATORS`] outside any quote.
    fn operator(&mut self, c: char, prev: Option<char>, next: Option<char>, inside: Option<char>) {
        let outermost = inside.is_none();
        // The digits right before a redirection are the descriptor it redirects, not a word.
        let descriptor = matches!(c, '<' | '>')
            && self.word == Some(true)
            && prev.is_some_and(|p| p.is_ascii_digit())
            && self.current.chars().all(|d| d.is_ascii_digit());
        let input = if descriptor {
            self.current.chars().all(|d| d == '0')
        } else {
            c == '<'
        };
        // A parenthesis right after `name=`, `<` or `>` stands in the word: an array, or a process
        // substitution.
        let in_word = c == '(' && (self.word == Some(false) || self.current.ends_with('='));
        if in_word {
            self.word = self.word.map(|_| false);
        } else if outermost {
            if descriptor {
                self.word = None;
            }
            self.end_command_word();
        }
        match c {
            '(' => {
                if outermost && !in_word {
                    self.commands.parenthesis();
                }
                self.open.push(if prev == Some('(') { '(' } else { ')' });
            }
            ')' if outermost => self.commands.end_pattern(),
            ')' if inside != Some('`') => {
                self.open.pop();
            }
            '<' if self.chars.as_str().starts_with("<<") => {
                self.prev = self.chars.nth(1);
                if outermost {
                    self.commands.redirect(input);
                }
            }
            '<' if next == Some('<') && !self.open.contains(&'(') => {
                self.prev = self.chars.next();
                self.bodies
                    .push(here_document_delimiter(self.chars.as_str()));
                if outermost {
                    self.commands.redirect(input);
                }
            }
            '\n' if inside != Some('(') => {
                if outermost {
                    self.commands.end_line();
                }
                for (delimiter, tabs) in std::mem::take(&mut self.bodies) {
                    let rest = after_here_document(self.chars.as_str(), &delimiter, tabs);
                    self.chars = rest.chars();
                }
            }
            _ if !outermost => {}
            '<' | '>' if next == Some('(') => self.word = Some(false),
            '<' | '>' => {
                if matches!(next, Some('&' | '>' | '|')) {
                    self.prev = self.chars.next();
                }
                self.commands.redirect(input);
            }
            '&' | '|' if next == Some(c) => {
                self.prev = self.chars.next();
                self.commands.end(End::AndOr);
            }
            '|' => {
                if next == Some('&') {
                    self.prev = self.chars.next();
                }
                self.commands.end(End::Pipe);
            }
            // `&>` redirects the output.
            '&' if next != Some('>') => self.commands.end(End::Background),
            ';' => self.commands.end(End::List),
            _ => {}
        }
    }
}

/// The delimiter of the here-document whose `<<` stands right before `text`, its quotes removed,
/// and whether a `-` after the operator strips the leading tabs of its lines.
///
/// shortcut: a quoted delimiter holding a blank is read up to the blank, so its body runs to the
/// end of the text and no `cat` after it is seen; read the quotes should agents write such a one.
fn here_document_delimiter(text: &str) -> (String, bool) {
    let (text, tabs) = match text.strip_prefix('-') {
        Some(text) => (text, true),
        None => (text, false),
    };
    let word = text
        .trim_start_matches([' ', '\t'])
        .split(|c: char| c.is_whitespace() || SHELL_OPERATORS.contains(c))
        .next()
        .unwrap_or_default();
    (word.replace(['\'', '"', '\\'], ""), tabs)
}

/// What follows the here-document body `text` begins with: what stands after its `delimiter` on
/// the line that holds it alone, or with the `)` of a substitution around it. A body with no such
/// line runs to the end of `text`, as a shell reads it.
fn after_here_document<'a>(text: &'a str, delimiter: &str, tabs: bool) -> &'a str {
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        end += line.len();
        let line = if tabs {
            line.trim_start_matches('\t')
        } else {
            line
        };
        if let Some(after) = line.strip_prefix(delimiter) {
            if after.is_empty() || after.starts_with(['\n', ')']) {
                return &text[end - after.len()..];
            }
        }
    }
    ""
}

/// The commands of one Bash line, read for a `cat` that would wait on the session's own input: one
/// that names no file, has no pipe into it and no redirection of its input, a here-document or a
/// here-string included. Only what is sure to wait counts, so a `cat` passes where an operand is
/// not shown as text, where a construct around it (a group, a subshell, a loop, a condition, a
/// function) may feed it, where it runs in the background, and after what may give the line
/// another input or another `cat`. Each command is judged as if the line reaches it, a `cat` after
/// an `exit` or a `||` included, and what a sourced file or an `eval` does to the input is not seen.
#[derive(Default)]
struct Commands {
    command: ShellCommand,
    /// The word that closes each construct standing open, outermost first.
    constructs: Vec<&'static str>,
    /// Whether a later `cat` may read another input than the session's, or be another command.
    unsure: bool,
    /// Whether the and-or list being read holds a `cat` that waits, unless a `&` ends the list.
    held: bool,
    waits: bool,
}

/// One command of a line, as far as it has been read.
#[derive(Default)]
struct ShellCommand {
    reading: Reading,
    /// Whether anything of it has been read.
    begun: bool,
    /// Whether a pipe feeds it.
    piped: bool,
    /// Whether a redirection replaces its input.
    input: bool,
    /// Whether the next word is what a redirection names.
    target: bool,
}

/// What the words of a command read so far make of it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Reading {
    /// Its name is still to come.
    #[default]
    Name,
    /// A `cat` that names no file so far.
    Cat,
    /// That `cat` after its `--`, where a word with a leading dash is a file.
    CatOperands,
    /// An `exec` and nothing after it, whose redirections are the shell's own from then on.
    Exec,
    /// Any other command, or a `cat` that names a file or reads nothing.
    Other,
}

/// What ends a command.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// A `;`, a newline or the end of the text.
    List,
    /// A `&&` or a `||`.
    AndOr,
    Pipe,
    /// A `&`.
    Background,
}

impl Commands {
    /// Reads one word, `None` when the command line does not show its text.
    fn word(&mut self, word: Option<&str>) {
        self.command.begun = true;
        if std::mem::take(&mut self.command.target) {
            return;
        }
        self.command.reading = match (self.command.reading, word) {
            (Reading::Name, Some(word)) => self.name(word),
            (Reading::Cat, Some("--")) | (Reading::CatOperands, Some("-")) => Reading::CatOperands,
            (Reading::Cat, Some("--help" | "--version")) => Reading::Other,
            (Reading::Cat, Some(option)) if option.starts_with('-') => Reading::Cat,
            _ => Reading::Other,
        };
    }

    /// Reads `word` where a command's name may stand: a word that opens, continues or closes a
    /// construct, an assignment before the name, or the name.
    fn name(&mut self, word: &str) -> Reading {
        let (closer, then) = match word {
            "{" => ("}", Reading::Name),
            "if" => ("fi", Reading::Name),
            "while" | "until" => ("done", Reading::Name),
            "for" | "select" => ("done", Reading::Other),
            "case" => ("esac", Reading::Other),
            "do" | "then" | "else" | "elif" | "!" | "time" => return Reading::Name,
            "cat" | "/bin/cat" | "/usr/bin/cat" => return Reading::Cat,
            "exec" => return Reading::Exec,
            "function" | "coproc" => {
                self.unsure = true;
                return Reading::Other;
            }
            _ if self.constructs.last() == Some(&word) => {
                self.constructs.pop();
                return Reading::Name;
            }
            _ => {
                let assigns = word
                    .split_once('=')
                    .is_some_and(|(name, _)| is_variable_name(name));
                return if assigns {
                    Reading::Name
                } else {
                    Reading::Other
                };
            }
        };
        self.constructs.push(closer);
        then
    }

    /// Reads a redirection, whose target is the next word, of the command's `input` or not.
    fn redirect(&mut self, input: bool) {
        self.command.begun = true;
        self.command.input |= input;
        self.command.target = true;
    }

    /// Reads a parenthesis and what it holds: a subshell, or after a name a function's own, which
    /// the function's body follows.
    fn parenthesis(&mut self) {
        self.unsure |= self.command.reading == Reading::Cat;
        self.command.begun = true;
        self.command.reading = Reading::Name;
    }

    /// Reads a `)` that nothing opened: the end of a `case` pattern, or a line that does not parse.
    fn end_pattern(&mut self) {
        if self.constructs.last() == Some(&"esac") {
            self.command.reading = Reading::Name;
        } else {
            self.does_not_parse();
        }
    }

    /// The line does not parse, which stands as a construct that no word closes.
    fn does_not_parse(&mut self) {
        self.constructs.push(")");
    }

    /// Ends the command being read.
    fn end(&mut self, by: End) {
        let next = ShellCommand {
            piped: by == End::Pipe,
            ..ShellCommand::default()
        };
        let ended = std::mem::replace(&mut self.command, next);
        let fed = ended.piped || ended.input;
        self.unsure |= ended.reading == Reading::Exec && ended.input;
        if !self.constructs.is_empty() {
            return;
        }
        if ended.target || !ended.begun {
            self.does_not_parse();
        }
        let cat = matches!(ended.reading, Reading::Cat | Reading::CatOperands);
        self.held |= cat && !fed && !self.unsure;
        match by {
            End::List => self.waits |= std::mem::take(&mut self.held),
            End::Background => self.held = false,
            End::AndOr | End::Pipe => {}
        }
    }

    /// Reads a newline or the end of the text, which ends a command that has begun; after a `|`, a
    /// `&&` or a `||` the command is still to come.
    fn end_line(&mut self) {
        if self.command.begun {
            self.end(End::List);
        }
    }

    /// Ends the text: whether it parses and one of its commands is a `cat` that waits.
    fn finish(&mut self) -> bool {
        self.end_line();
        self.waits && self.constructs.is_empty()
    }
}

/// The PATH BASENAME of one [`shell_words`] word - the substring after its last `/`, or the
/// whole word when it has none - the same notion a shell uses to resolve a command name
/// regardless of how it was invoked (reject-fix round 5,
/// adv-u92c4-r4-path-qualified-grep-bypasses-command-check: `/usr/bin/grep`, `./grep` and
/// `bin/grep` all name the binary a bare `grep` does). Comparing the basename for equality,
/// never a substring, keeps `zgrep` or `--grep-something` out: only the literal command names
/// [`invokes_name_search`] lists match.
fn word_basename(word: &str) -> &str {
    match word.rsplit_once('/') {
        Some((_, base)) => base,
        None => word,
    }
}

/// Whether one command line's [`shell_words`] argv searches for a name: a `grep` (a `git grep`
/// among them, its `grep` word matching wherever it falls in the argv), an `rg`, a `sed` whose
/// script selects lines by a pattern address, or an `awk` whose program matches a pattern. A
/// `sed` that reads a line range or edits, and an `awk` that prints fields or ranges over line
/// numbers, look for nothing and pass, as does a script read from a file, which the command line
/// does not show.
fn invokes_name_search(argv: &[String]) -> bool {
    argv.iter().enumerate().any(|(i, word)| {
        let after = &argv[i + 1..];
        match word_basename(word) {
            "grep" | "rg" => true,
            "sed" => inline_scripts(after, &["-l"])
                .iter()
                .any(|s| sed_selects_by_pattern(s)),
            "awk" | "gawk" | "mawk" | "nawk" => inline_scripts(after, &["-F", "-v"])
                .iter()
                .any(|p| awk_matches_a_pattern(p)),
            _ => false,
        }
    })
}

/// The inline scripts a `sed` or `awk` runs, read from the words after its name: every `-e` or
/// `--expression=` value, else the first word that is neither an option nor the value of one of
/// `valued` (the options that take a separate value). Empty when the script comes from a file
/// (`-f`, `--file`).
fn inline_scripts<'a>(after: &'a [String], valued: &[&str]) -> Vec<&'a str> {
    let mut scripts = Vec::new();
    let mut words = after.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "-f" | "--file" => return Vec::new(),
            _ if word.starts_with("--file=") => return Vec::new(),
            "-e" | "--expression" => scripts.extend(words.next()),
            _ if word.starts_with("--expression=") => {
                scripts.push(&word["--expression=".len()..]);
            }
            _ if valued.contains(&word) => {
                words.next();
            }
            _ if word.starts_with('-') => {}
            _ => {
                if scripts.is_empty() {
                    scripts.push(word);
                }
                break;
            }
        }
    }
    scripts
}

/// Whether a `sed` script selects lines by a pattern: one of its `;`- or newline-separated
/// commands is addressed by a `/re/` or `\cREc` pattern, alone or as the second address of a
/// line range (`10,/re/`). A line range (`1,40p`), a substitution (`s/a/b/`) and a last-line
/// address (`$p`) select by no pattern.
fn sed_selects_by_pattern(script: &str) -> bool {
    script.split([';', '\n']).any(|command| {
        let line_address = |c: char| c.is_ascii_digit() || c == '$';
        let rest = command.trim_start().trim_start_matches(line_address);
        let rest = rest.strip_prefix(',').unwrap_or(rest);
        rest.starts_with('/') || rest.starts_with('\\')
    })
}

/// Whether an `awk` program matches a pattern: its pattern (the text before the first action
/// brace) holds a `/re/`, or the program uses the `~` match operator, `match(` or `index(`. A
/// program that prints fields or ranges over line numbers matches none.
fn awk_matches_a_pattern(program: &str) -> bool {
    let pattern = program.split('{').next().unwrap_or("");
    pattern.contains('/')
        || program.contains('~')
        || program.contains("match(")
        || program.contains("index(")
}

/// `rigger grep-guard`: the command the installed PreToolUse hook runs (see
/// [`install_lookup_hook`]). Reads ONE Claude Code PreToolUse payload as JSON on stdin
/// (`{"tool_name", "tool_input"}`), writes a `hookSpecificOutput.permissionDecision`
/// verdict to stdout only to deny (an allow is the empty object `{}` - no opinion, no
/// rewrite: see [`GuardDecision`]), and always exits 0 - a hook's own exit code is a SEPARATE failure channel from its JSON decision, so this
/// command reports "deny" through the JSON body alone, never a nonzero exit (a transport
/// hiccup stays tellable apart from a deliberate block). Inert outside a rigger project (no
/// [`RIGGER_DIR`] in the project governing the directory it runs in, [`instruction_layer_root`],
/// so below the root it judges as at the root) - malformed or unreadable stdin degrades to an
/// allow rather than erroring, so the hook never blocks a tool call it failed to understand; git
/// refusing inside a repository is an error, through the exit code. This command does no I/O
/// beyond stdin/stdout and the [`RIGGER_DIR`] check: since the hook has no target axis
/// (d-spec92-hook-no-target-axis), the pure [`grep_guard_decision`] needs no resolved project
/// root to decide against.
pub(crate) fn cmd_grep_guard(_args: &[String]) -> Res {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)?;
    let decision = if !instruction_layer_root(&Site::here())?
        .join(RIGGER_DIR)
        .is_dir()
    {
        GuardDecision::Allow
    } else {
        let payload: serde_json::Value =
            serde_json::from_str(input.trim()).unwrap_or_else(|_| serde_json::json!({}));
        let tool_name = payload
            .get("tool_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let tool_input = payload
            .get("tool_input")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        grep_guard_decision(tool_name, &tool_input)
    };
    println!("{}", decision.hook_output());
    Ok(())
}

/// Parse `rigger guard-write`'s own args: one or more `--root <dir>`, in the order given
/// (the deny reason names the FIRST one, so order is meaningful, not just a set). At least
/// one is required - a guard installed with no root would silently allow every write, the
/// opposite of THE WRITE GUARD's contract, so a misconfigured host fails loudly at argument
/// parse time rather than silently passing every future tool call. Every root must be
/// absolute: the guard resolves a root lexically, never against the session's cwd, so a
/// relative root such as `.` would resolve to the empty path every target starts with and
/// admit every write.
fn parse_guard_write_roots(args: &[String]) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut roots = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                let dir = args.get(i + 1).ok_or(GUARD_WRITE_ROOT_MISSING)?;
                if dir.is_empty() {
                    return Err(GUARD_WRITE_ROOT_EMPTY.into());
                }
                if !Path::new(dir).is_absolute() {
                    return Err(
                        fill(GUARD_WRITE_ROOT_RELATIVE, &[("dir", &debug_escaped(dir))]).into(),
                    );
                }
                roots.push(dir.clone());
                i += 2;
            }
            other => {
                return Err(fill(GUARD_WRITE_UNKNOWN_ARG, &[("arg", &debug_escaped(other))]).into())
            }
        }
    }
    if roots.is_empty() {
        return Err(GUARD_WRITE_NO_ROOT.into());
    }
    Ok(roots)
}

/// THE WRITE GUARD's target axis (spec 104 criterion 4): what an incoming `PreToolUse`
/// call means for the guard's decision. THE GUARD DENIES BY DEFAULT
/// (op-104-write-guard-deny-by-default-complete-audit): `NotCovered` (Allow) is returned
/// ONLY when the top-level payload is a JSON object whose `tool_name` is an actual string
/// naming a tool outside the editing tools this guard matches - nothing this guard protects,
/// so it is allowed rather than guessed at. Every OTHER shape - an unparseable or non-object
/// top-level payload, an absent or non-string `tool_name`, and (for a covered tool) an
/// absent/non-object `tool_input` or an absent/non-string target field - is
/// `TargetUnreadable`, denied exactly like a resolved target outside every root, never
/// folded into the same Allow as `NotCovered`: this guard's entire purpose is containment,
/// so a payload it cannot positively classify as a covered write inside a root is not
/// evidence of safety, it is evidence the guard cannot see what the call would do.
/// `Target` carries the raw string to resolve and check against the configured roots.
#[derive(Debug, PartialEq, Eq)]
enum WriteTarget {
    NotCovered,
    TargetUnreadable,
    Target(String),
}

/// THE WRITE GUARD's target axis (spec 104 criterion 4): the path an editing tool's call would
/// touch, read from the `tool_input` field [`rigger::review::EDITING_TOOLS`] names for that
/// tool: `file_path` for `Edit`/`MultiEdit`/`Write`, `notebook_path` for `NotebookEdit`. Assumes
/// `tool_name` was already confirmed to come from a JSON object's own string field -
/// [`guard_write_read_target`] owns that classification; this function only decides the
/// covered-vs-not-covered axis and the target-field axis underneath it.
/// `WriteTarget::NotCovered` for every other tool name (the installed hook's own matcher
/// already scopes calls to the editing tools). `WriteTarget::TargetUnreadable` for a covered
/// tool whose `tool_input` lacks the expected key, or carries it as a non-string (or whose
/// `tool_input` is itself not a JSON object at all - indexing a non-object by a string key
/// already yields `None`, so that shape falls into the same arm) - this guard's entire
/// purpose is containment, so a payload it cannot read is denied, never folded into the
/// same outcome as a tool it does not cover.
fn guard_write_target(tool_name: &str, tool_input: &serde_json::Value) -> WriteTarget {
    let Some(&(_, key)) = rigger::review::EDITING_TOOLS
        .iter()
        .find(|(tool, _)| *tool == tool_name)
    else {
        return WriteTarget::NotCovered;
    };
    match tool_input.get(key).and_then(serde_json::Value::as_str) {
        Some(raw) => WriteTarget::Target(raw.to_string()),
        None => WriteTarget::TargetUnreadable,
    }
}

/// THE GUARD DENIES BY DEFAULT (op-104-write-guard-deny-by-default-complete-audit): decide
/// [`WriteTarget`] and the payload's own `cwd` from ONE whole parsed PreToolUse JSON
/// `Value`, owning every shape question [`guard_write_target`] itself never sees. A
/// top-level value that is not a JSON object (an array, `null`, a bare string, number, or
/// bool - reachable when `serde_json::from_str` itself still succeeds, so the caller's own
/// parse-`Err` arm never fires) is `TargetUnreadable`. `tool_name` absent or not a string
/// is ALSO `TargetUnreadable`, never defaulted to `""` (a default that used to read as a
/// real, deliberate "other tool" and fall into `NotCovered` = Allow - the exact fail-open
/// this function exists to close). Only once the payload is confirmed to be an object
/// carrying `tool_name` as a real string does `guard_write_target` ever run, so
/// `WriteTarget::NotCovered` is reachable through exactly one door: a string `tool_name`
/// this guard does not cover. `tool_input`'s own absence still defaults to an empty object
/// (safe: fed through `guard_write_target`, an empty object cannot supply a covered tool's
/// target field either, so it still resolves to `TargetUnreadable`, never a bypass).
fn guard_write_read_target(payload: &serde_json::Value) -> (WriteTarget, String) {
    let obj = match payload.as_object() {
        Some(obj) => obj,
        None => return (WriteTarget::TargetUnreadable, String::new()),
    };
    let tool_name = match obj.get("tool_name").and_then(serde_json::Value::as_str) {
        Some(name) => name,
        None => return (WriteTarget::TargetUnreadable, String::new()),
    };
    let tool_input = obj
        .get("tool_input")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let cwd = obj
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    (guard_write_target(tool_name, &tool_input), cwd)
}

/// Resolve one path component's symlink chain against `result` (the caller's
/// already-resolved prefix), pushing the resolved target back through the SAME walk
/// (mutual recursion with [`resolve_lexical_realpath`]) so a symlink that itself points
/// through another symlink, or ends in more `..`, keeps resolving left to right exactly as
/// a real `realpath` would. `budget` bounds total hops against a symlink cycle; once spent,
/// any further component is kept lexically (unresolved) rather than looping forever.
fn resolve_lexical_realpath(path: &Path, budget: &mut u32) -> PathBuf {
    let mut result = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::RootDir => result.push(std::path::MAIN_SEPARATOR.to_string()),
            std::path::Component::Prefix(_) | std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                result.pop();
            }
            std::path::Component::Normal(part) => {
                result.push(part);
                if *budget == 0 {
                    continue;
                }
                if let Ok(link) = std::fs::read_link(&result) {
                    *budget -= 1;
                    let joined = if link.is_absolute() {
                        link
                    } else {
                        result
                            .parent()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR.to_string()))
                            .join(&link)
                    };
                    result = resolve_lexical_realpath(&joined, budget);
                }
            }
        }
    }
    result
}

/// One symlink-hop budget for [`resolve_lexical_realpath`] - generous enough for any real
/// tree, small enough that a symlink cycle on disk cannot hang the guard.
const SYMLINK_RESOLVE_BUDGET: u32 = 40;

/// Resolve `raw` (an editing tool's target, absolute or relative) against `cwd`
/// (the PreToolUse payload's OWN reported `cwd` - never this process's, so the decision is
/// correct no matter where the host happens to run the hook command from) into an
/// absolute, symlink-resolved path - WITHOUT requiring the target to exist, unlike
/// `std::fs::canonicalize` (a `Write` routinely creates a brand new file). Every existing
/// ancestor's symlinks are resolved left to right exactly as a real `realpath` would, so a
/// `..` that walks back out through an escaping symlink lands where the symlink actually
/// points, not where the raw text alone suggests - THE WRITE GUARD's stated "relative
/// paths against the hook's cwd, `..`, symlinks" in one pass. A relative `raw` with an
/// empty `cwd` (a malformed or absent payload field) resolves to a bare relative path,
/// which cannot lie under any absolute root - the safe default is deny, never allow.
fn resolve_write_target(cwd: &str, raw: &str) -> PathBuf {
    let raw_path = Path::new(raw);
    let base = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        Path::new(cwd).join(raw_path)
    };
    let mut budget = SYMLINK_RESOLVE_BUDGET;
    resolve_lexical_realpath(&base, &mut budget)
}

/// Whether `target` (already resolved by [`resolve_write_target`]) lies under `root`.
/// `root` is resolved through the SAME symlink-aware walk (never a second, divergent
/// containment rule), so a root that is itself reached through a symlink still compares
/// correctly. Equal to `root` counts as under it.
fn write_target_under_root(target: &Path, root: &str) -> bool {
    let mut budget = SYMLINK_RESOLVE_BUDGET;
    let resolved_root = resolve_lexical_realpath(Path::new(root), &mut budget);
    target.starts_with(&resolved_root)
}

/// The shared "outside every root" verdict, naming the FIRST root (`roots` is never
/// empty - [`parse_guard_write_roots`] enforces that before [`guard_write_decision`] is
/// ever called). Used both for a target actually resolved outside every root and for
/// `WriteTarget::TargetUnreadable` - the fail-safe default is deny, never allow, and both
/// cases read identically to whatever consumes the decision.
fn guard_write_deny_outside_first_root(roots: &[String]) -> GuardDecision {
    let first_root = roots.first().map(String::as_str).unwrap_or("");
    GuardDecision::Deny(fill(GUARD_WRITE_DENY, &[("root", first_root)]))
}

/// THE WRITE GUARD's pure decision core (spec 104 criterion 4): a target outside every
/// root is denied naming the FIRST root; a covered tool whose target this guard could not
/// read (`WriteTarget::TargetUnreadable`) is denied the SAME way, never allowed - a
/// malformed payload for a tool this guard covers is not evidence of safety, it is
/// evidence the guard cannot see what the call would do; `WriteTarget::NotCovered` (a tool
/// this guard does not cover) is always allowed. Reuses [`GuardDecision`] - the SAME
/// verdict type `rigger grep-guard` reports through, never a second parallel one.
fn guard_write_decision(roots: &[String], cwd: &str, target: WriteTarget) -> GuardDecision {
    let raw = match target {
        WriteTarget::NotCovered => return GuardDecision::Allow,
        WriteTarget::TargetUnreadable => return guard_write_deny_outside_first_root(roots),
        WriteTarget::Target(raw) => raw,
    };
    let resolved = resolve_write_target(cwd, &raw);
    if roots
        .iter()
        .any(|root| write_target_under_root(&resolved, root))
    {
        GuardDecision::Allow
    } else {
        guard_write_deny_outside_first_root(roots)
    }
}

/// Claude Code's own documented `PreToolUse` hook contract (the same contract
/// [`cmd_grep_guard`]'s doc comment states): exit code 2 is the ONE BLOCKING exit - the
/// tool call is stopped and stderr is fed back as the reason. Every other nonzero exit is
/// NON-blocking: Claude Code merely surfaces it and lets the tool call through anyway.
/// `rigger guard-write` IS the security containment boundary (unlike the advisory
/// `rigger grep-guard`, which always exits 0 by design), so a transport or configuration
/// failure here - unreadable stdin, no `--root` at all, a dangling `--root` flag - exits
/// THIS code, never the generic exit-1 path every other `rigger` command error takes: exit
/// 1 would silently allow every subsequent write for the rest of the spawn's life
/// (op-104-write-guard-deny-by-default-complete-audit).
const GUARD_WRITE_BLOCKING_EXIT_CODE: i32 = 2;

/// `reason` as `rigger guard-write` prints it on stderr before an exit-2 refusal: after
/// [`GUARD_WRITE_STDERR_PREFIX`].
fn guard_write_stderr(reason: &str) -> String {
    format!("{GUARD_WRITE_STDERR_PREFIX}{reason}")
}

/// The refusal of a PreToolUse payload stdin could not yield, naming the read's `error`.
fn guard_write_payload_unreadable(error: &str) -> String {
    fill(GUARD_WRITE_PAYLOAD_UNREADABLE, &[("error", error)])
}

/// Refuse a `rigger guard-write` invocation: print `reason` on stderr as [`guard_write_stderr`]
/// renders it and exit [`GUARD_WRITE_BLOCKING_EXIT_CODE`], the one blocking exit.
fn guard_write_block(reason: &str) -> ! {
    eprintln!("{}", guard_write_stderr(reason));
    std::process::exit(GUARD_WRITE_BLOCKING_EXIT_CODE);
}

/// `rigger guard-write --root <dir> [--root <dir> ...]`: THE WRITE GUARD (spec 104
/// criterion 4) - the `PreToolUse` command hook for the editing tools the host
/// injects into a launched agent's settings. Reads ONE PreToolUse payload
/// as JSON on stdin (`{"tool_name","tool_input","cwd"}`) and allows a target under one of
/// `roots`, denying every other - absolute, relative, `..`, symlink-escaping - with the
/// reason naming the first root. THE GUARD DENIES BY DEFAULT
/// (op-104-write-guard-deny-by-default-complete-audit): every payload shape this guard
/// cannot positively classify as a covered tool writing to a resolvable target - an
/// unparseable top-level payload, one that parses but is not a JSON object, an absent or
/// non-string `tool_name`, or (for a covered tool) an absent/non-object `tool_input` or an
/// absent/non-string target field, all owned by [`guard_write_read_target`] - denies
/// naming the first root exactly like a resolved out-of-root target, never a silent fold
/// into an empty (Allow) object: this guard cannot tell whether a payload shape it could
/// not read was a covered tool writing outside every root, so it denies rather than
/// guesses. It reads no store: every fact the decision needs travels on argv or stdin,
/// exactly like [`cmd_grep_guard`]'s own pure/no-store discipline. A well-formed
/// invocation always exits 0 - the verdict rides in the JSON body - but a transport or
/// configuration failure (unreadable stdin, no usable `--root`) exits
/// [`GUARD_WRITE_BLOCKING_EXIT_CODE`] directly with the reason on stderr, never the
/// generic exit-1 every other `rigger` command error takes and never a silent 0: unlike
/// `cmd_grep_guard` (advisory; a missed block is merely a missed reminder), this guard IS
/// the containment boundary, so a transport failure that read as non-blocking would
/// silently allow every write for the rest of the spawn's life.
pub(crate) fn cmd_guard_write(args: &[String]) -> Res {
    let roots = parse_guard_write_roots(args).unwrap_or_else(|e| guard_write_block(&e.to_string()));

    let mut input = String::new();
    if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input) {
        guard_write_block(&guard_write_payload_unreadable(&e.to_string()));
    }
    let (target, cwd) = match serde_json::from_str::<serde_json::Value>(input.trim()) {
        Ok(payload) => guard_write_read_target(&payload),
        Err(_) => (WriteTarget::TargetUnreadable, String::new()),
    };
    let decision = guard_write_decision(&roots, &cwd, target);

    println!("{}", decision.hook_output());
    Ok(())
}

/// `rigger hook <subcommand>` - the shared namespace for hook commands the per-spawn
/// `--settings` JSON installs ([`cmd_hook_stop_failure`], [`cmd_hook_stop`] and [`cmd_hook_tell`],
/// which `rigger setup` installs in the operator's own settings too;
/// `guard-write` predates this namespace and keeps its own top-level command name for compatibility).
pub(crate) fn cmd_hook(args: &[String]) -> Res {
    match args.first().map(String::as_str) {
        Some("stop-failure") => cmd_hook_stop_failure(&args[1..]),
        Some("stop") => cmd_hook_stop(&args[1..]),
        Some("tell") => cmd_hook_tell(),
        Some(other) => Err(format!(
            "hook: unknown subcommand {other:?}: rigger hook stop-failure --spawn <id> --class \
             <category> | rigger hook stop --spawn <id> --dir <dir> (--branch <branch> | \
             --own-commits <output>) | rigger hook tell"
        )
        .into()),
        None => Err(
            "hook: expected a subcommand: rigger hook stop-failure --spawn <id> --class \
             <category> | rigger hook stop --spawn <id> --dir <dir> (--branch <branch> | \
             --own-commits <output>) | rigger hook tell"
                .into(),
        ),
    }
}

/// `rigger hook stop-failure --spawn <id> --class <category>`: THE HOOKS' `StopFailure`
/// family - command AND record halves both (spec 104 criterion 5, Design: "criterion 5's,
/// command, record and injection both"). The installed hook runs
/// this the moment a turn ends on `category`, so FAILURE CLASS's first-priority source
/// ([`rigger::progress::latest_stop_failure_class`]) survives even when the stream's own
/// last line is lost. `--class` must name one of [`conductor::AgentFailure`]'s known
/// categories - every command this crate itself installs always does, so an unrecognized
/// value here means a stale or hand-edited settings file, and this refuses loudly rather
/// than silently recording a category [`conductor::AgentFailure::from_category`] would
/// degrade to `unknown` at classification time anyway. Routed through [`require_store_dir`]
/// like every other courier ([`cmd_progress`]'s own doc), so a worker running it from a
/// nested worktree records into the project's real store, never a misfiled one. It says what it
/// recorded on stderr, never stdout: the host reads a hook's stdout as JSON, so stdout carries
/// nothing.
fn cmd_hook_stop_failure(args: &[String]) -> Res {
    let mut spawn_id: Option<String> = None;
    let mut class: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spawn" => {
                let v = args
                    .get(i + 1)
                    .ok_or("hook stop-failure: --spawn expects a value")?;
                spawn_id = Some(v.clone());
                i += 2;
            }
            "--class" => {
                let v = args
                    .get(i + 1)
                    .ok_or("hook stop-failure: --class expects a value")?;
                class = Some(v.clone());
                i += 2;
            }
            other => {
                return Err(format!(
                    "hook stop-failure: unknown argument {other:?}: rigger hook stop-failure \
                     --spawn <id> --class <category>"
                )
                .into());
            }
        }
    }
    let spawn_id = spawn_id.ok_or("hook stop-failure: --spawn is required")?;
    let class = class.ok_or("hook stop-failure: --class is required")?;
    if spawn_id.trim().is_empty() {
        return Err("hook stop-failure: --spawn must be non-empty".into());
    }
    if !conductor::AgentFailure::CATEGORIES
        .iter()
        .any(|c| c.as_str() == class)
    {
        let known: Vec<&str> = conductor::AgentFailure::CATEGORIES
            .iter()
            .map(|c| c.as_str())
            .collect();
        return Err(format!(
            "hook stop-failure: unrecognized --class {class:?}; known categories: {}",
            known.join(", ")
        )
        .into());
    }

    let (loc, selection) = require_store_dir(IfMoved::Leave)?;
    refresh_registry_entry(&loc, &selection);
    let stamp = handed_stamp();
    let run_id = over_the_run_store_at(&loc, &selection, |store| {
        session_run_id(stamp.as_ref(), store)
    })?;
    let prog_backend = Store::open(&loc.file("progress.db"))?;
    let prog_store = Namespaced::new(&prog_backend, &loc.identity()?).stamped(stamp);
    let pos = rigger::progress_store::record_stop_failure(
        &prog_store,
        &run_id,
        &progress::StopFailure {
            spawn: spawn_id.clone(),
            class: class.clone(),
        },
    )?;
    eprintln!("stop-failure recorded for {spawn_id} (class {class}, position {pos})");
    Ok(())
}

/// `rigger hook tell`: a session's `PreToolUse` hook for every tool, which gives the session, before the
/// call runs and so by its result, what it is to be told ([`what_is_due`]): an agent of a run what the
/// operator recorded since its session began (spec 211) and what others said and decided since about its
/// piece's files (spec 225), an orchestrator what those of the project's other clones said (spec 216), what agents of runs
/// did (spec 225) and what the owner typed in another clone (spec 227), in the output [`tell_output`]
/// composes. It tells, and never judges the call: whatever it cannot read is said on stderr, and the call
/// goes ahead with exit 0.
fn cmd_hook_tell() -> Res {
    let due = what_is_due().unwrap_or_else(|e| {
        eprintln!("rigger hook tell: {e}; the call goes ahead");
        None
    });
    println!("{}", tell_output(due));
    Ok(())
}

/// What a session is to be told.
struct Telling {
    words: String,
    /// The records the words tell of, by id.
    ids: Vec<String>,
    /// Whose they are, as [`TELL_HOOK_REFUSED`] says it.
    said: &'static str,
}

/// What the session whose tool call the payload on stdin describes is to be told, recorded as told;
/// `None` when nothing is. Nothing for a call a helper of the session makes (`agent_id`), whose words
/// would reach the helper alone. The session is an agent's where its environment names a spawn
/// ([`session_spawn`]), which is told of [`due_at_work`], and otherwise the
/// orchestrator's own, which is given each message this clone was not given
/// ([`untold_messages_in_time`]), unless it runs inside a run all the same
/// ([`relaunch::inside_a_run`]).
fn what_is_due() -> Result<Option<Telling>, Box<dyn std::error::Error>> {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)?;
    let payload: serde_json::Value = serde_json::from_str(input.trim())?;
    if !payload["agent_id"].is_null() {
        return Ok(None);
    }
    if let Some(spawn) = session_spawn(None) {
        let due = due_at_work(&spawn)?.unwrap_or_default();
        let of_others = due.iter().filter(|due| due.is_of_others()).count();
        let said = [
            TELL_HOOK_OPERATOR,
            TELL_HOOK_MESSAGES,
            TELL_HOOK_OPERATOR_AND_MESSAGES,
        ];
        return Ok((!due.is_empty()).then(|| Telling {
            words: telling::words(&due),
            said: whose(of_others, due.len(), said),
            ids: due.into_iter().map(|due| due.id).collect(),
        }));
    }
    if relaunch::inside_a_run() {
        return Ok(None);
    }
    let untold = untold_messages_in_time()?;
    let owners = untold.iter().filter(|m| m.is_the_owners()).count();
    let said = [
        TELL_HOOK_ORCHESTRATORS,
        TELL_HOOK_OWNER,
        TELL_HOOK_OWNER_AND_ORCHESTRATORS,
    ];
    Ok((!untold.is_empty()).then(|| Telling {
        words: rigger::messages::words(&untold),
        said: whose(owners, untold.len(), said),
        ids: untold.into_iter().map(|message| message.id).collect(),
    }))
}

/// Which of three texts says whose `of` records are, `some` of them of one kind: the first where none is of
/// it, the second where each is, and the third otherwise.
fn whose(some: usize, of: usize, [none, each, both]: [&'static str; 3]) -> &'static str {
    match some {
        0 => none,
        some if some == of => each,
        _ => both,
    }
}

/// What the session at work of `spawn` is to be told, recorded as told ([`rigger::run_store::tell`]), so a
/// file whose record moved, which could not keep that, is refused ([`IfMoved::Refuse`]): what the operator
/// recorded for its run's spec, and each message, and each decision of an agent of another piece, about a file
/// its piece names ([`runscope::live::heard_by`]). `None` for a spawn with no session at work
/// ([`rigger::progress_store::at_work`]). `rigger hook tell` tells it and `rigger say --read` prints it, so
/// what either gave the other does not.
///
/// The run is read once, its start with what says each piece's files, so a call with nothing to be told
/// costs one read of it, small beside the run.
///
/// It folds the entry it appends into no graph: a fold waits on another writer of the graph for longer
/// than the host waits for this hook, and once the entry is on the log no later call has the words. In
/// a project set up, the next record of the run a writer folds takes the entry with it
/// ([`Projector::catch_up`](rigger::contextgraph::sqlite::Projector::catch_up)).
pub(super) fn due_at_work(spawn: &str) -> Result<Option<Vec<Due>>, Box<dyn std::error::Error>> {
    let (loc, selection) = require_store_dir(IfMoved::Refuse)?;
    over_the_run_store_at(&loc, &selection, |store| {
        let types = &runscope::live::PIECE_TYPES;
        let run = runscope::read::read_current_run_typed(store, conductor::STREAM, types)?;
        let run_id = runscope::current_run_id(&run).unwrap_or_default();
        let prog_backend = Store::open(&loc.file("progress.db"))?;
        let prog_store = Namespaced::new(&prog_backend, &loc.identity()?);
        let Some(at) = rigger::progress_store::at_work(&prog_store, &run_id, spawn)? else {
            return Ok(None);
        };
        let hearer = Hearer {
            spawn,
            run: &run_id,
            at: &at,
            spec: &runscope::current_run_spec_path(&run),
            root: &PathBuf::from(loc.repo_root()),
            listens: runscope::live::heard_by(&run, spawn),
        };
        Ok(Some(rigger::run_store::tell(store, &hearer)?))
    })
}

/// The hook's stdout telling the session of `due`: `{}` when nothing is. The words are added beside
/// the call's result, whether it runs left to the host's usual permission, while they are no longer
/// than the host adds whole ([`rigger::hooks::ADDED_CONTEXT_CAP`]). Longer ones refuse the call,
/// since a refusal's reason reaches the session whole whatever its length, and name each record
/// beside it: of two hooks refusing one call the session is shown the reason of the one that
/// answered last, and what a hook adds always reaches it.
fn tell_output(due: Option<Telling>) -> serde_json::Value {
    let Some(Telling { words, ids, said }) = due else {
        return GuardDecision::Allow.hook_output();
    };
    if words.encode_utf16().count() <= rigger::hooks::ADDED_CONTEXT_CAP {
        return serde_json::json!({
            "hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": words}
        });
    }
    let refusal = fill(TELL_HOOK_REFUSAL, &[("words", &words)]);
    let mut output = GuardDecision::Deny(refusal).hook_output();
    output["hookSpecificOutput"]["additionalContext"] = fill(
        TELL_HOOK_REFUSED,
        &[("said", said), ("ids", &ids.join(", "))],
    )
    .into();
    output
}

/// What `rigger hook stop` asks about: the spawn whose session is stopping, its tree, and what the
/// conductor takes from that tree once the session ends.
#[derive(Debug, PartialEq, Eq)]
struct StopCheck {
    spawn: String,
    dir: String,
    duty: TreeDuty,
}

/// The error of `rigger hook stop` arguments that do not name the spawn, its tree and one duty.
const STOP_ARGS_REQUIRED: &str = "--spawn and --dir are required, with exactly one of --branch \
                                  <branch> and --own-commits <output>";

/// `rigger hook stop --spawn <id> --dir <dir> (--branch <branch> | --own-commits <output>)`: a
/// writing session's `Stop` hook, which Claude Code runs when the session's agent has finished
/// responding. It asks, read-only, whether the tree is one the conductor's next step on it takes:
/// with `--branch`, whether committing it onto that branch, or the merge after, would be refused
/// ([`rigger::worktree::checkpoint_refusals`], the reads the conductor's own commit and merge
/// refuse on); with `--own-commits`, a producer's tree the conductor lands only the commits of,
/// whether it holds work of the stage's output, the directory `<output>` names, outside a commit
/// ([`rigger::worktree::own_commits_refusals`], the plan landing's own scope, which the conductor
/// asks again once the session has ended; work outside the output never lands, so it holds
/// nothing up alone). When it is not, the hook holds the session from stopping by
/// printing Claude Code's `{"decision": "block", "reason": ...}` with the reason
/// [`stop_hook_reason`] gives, so the session that left the tree so fixes it before it ends. It
/// changes nothing in the tree: git runs with optional locks off, so not even a status read
/// rewrites the index.
///
/// It is bounded and never wedges a session: it holds a session at most
/// [`progress::STOP_HOLD_BOUND`] times, counted from its own `stop held` progress lines since the
/// spawn's latest launch ([`rigger::progress_store::stop_holds`]) - Claude Code's
/// `stop_hook_active` says only that the session is already continuing after a hold, so the count
/// is read from the record and `stop_hook_active` is recorded beside it. Past the bound the stop is
/// allowed and a progress line records that the refusal stands, for the conductor's own handling
/// to meet: a checkpoint's refusal, or a producer's work of its output outside a commit, which
/// fails its attempt. Every
/// other way it can end allows the stop with exit 0: an argument it does not know,
/// a store or tree it cannot read (each written to stderr, and to a progress line where the store
/// opened). It writes a `stop check` line before it reads the tree, naming the host's bound
/// ([`rigger::hooks::STOP_HOOK_TIMEOUT_SECS`]), so a check that ran out of time is on record too.
fn cmd_hook_stop(args: &[String]) -> Res {
    std::env::set_var("GIT_OPTIONAL_LOCKS", "0");
    let mut input = String::new();
    let active = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)
        .ok()
        .and_then(|_| serde_json::from_str::<serde_json::Value>(input.trim()).ok())
        .and_then(|payload| payload["stop_hook_active"].as_bool())
        .unwrap_or(false);
    let held = parse_hook_stop_args(args).and_then(|check| hold_the_stop(&check, active));
    match held {
        Ok(Some(reason)) => {
            println!(
                "{}",
                serde_json::json!({"decision": "block", "reason": reason})
            );
        }
        Ok(None) => {}
        Err(e) => eprintln!("rigger hook stop: {e}; the stop is allowed"),
    }
    Ok(())
}

/// `rigger hook stop`'s arguments: `--spawn` and `--dir`, each with a non-empty value, and the
/// tree's duty, exactly one of `--branch` and `--own-commits`, each with a non-empty value: the
/// branch the conductor commits the tree onto, or the producer's output.
fn parse_hook_stop_args(args: &[String]) -> Result<StopCheck, Box<dyn std::error::Error>> {
    let (mut spawn, mut dir, mut branch, mut output) = (None, None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--spawn" => &mut spawn,
            "--dir" => &mut dir,
            "--branch" => &mut branch,
            "--own-commits" => &mut output,
            other => return Err(format!("unknown argument {other:?}").into()),
        };
        match rest.next().filter(|value| !value.trim().is_empty()) {
            Some(value) => *slot = Some(value.clone()),
            None => return Err(format!("{flag} expects a non-empty value").into()),
        }
    }
    let duty = match (branch, output) {
        (Some(branch), None) => TreeDuty::Checkpoint { branch },
        (None, Some(output)) => TreeDuty::OwnCommits { output },
        _ => return Err(STOP_ARGS_REQUIRED.into()),
    };
    match (spawn, dir) {
        (Some(spawn), Some(dir)) => Ok(StopCheck { spawn, dir, duty }),
        _ => Err(STOP_ARGS_REQUIRED.into()),
    }
}

/// The reason to hold `check`'s session from stopping, or `None` to allow the stop, each outcome
/// recorded as a progress line of the spawn (see [`cmd_hook_stop`]); `active` is Claude Code's
/// `stop_hook_active`. A store that cannot be opened is an error with no line; a tree that cannot
/// be read is an error with its line.
fn hold_the_stop(
    check: &StopCheck,
    active: bool,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    // What the check line names the duty by, the allowance's words when nothing refuses, and the
    // reason's text and branch.
    let (asked, allowed, template, branch) = match &check.duty {
        // The conductor takes nothing from such a tree, so nothing in it holds the stop.
        TreeDuty::None => return Ok(None),
        TreeDuty::Checkpoint { branch } => (
            format!("on {branch}"),
            "nothing refuses the checkpoint".to_string(),
            STOP_HOOK_HELD,
            branch.as_str(),
        ),
        TreeDuty::OwnCommits { output } => (
            "for its own commits".to_string(),
            format!("no work in {output} is left outside a commit"),
            STOP_HOOK_UNCOMMITTED,
            "",
        ),
    };
    let (loc, selection) = require_store_dir(IfMoved::Leave)?;
    refresh_registry_entry(&loc, &selection);
    let stamp = handed_stamp();
    let run_id = over_the_run_store_at(&loc, &selection, |store| {
        session_run_id(stamp.as_ref(), store)
    })?;
    let prog_backend = Store::open(&loc.file("progress.db"))?;
    let prog_store = Namespaced::new(&prog_backend, &loc.identity()?).stamped(stamp);
    let record = |activity: String| {
        rigger::progress_store::record(&prog_store, &run_id, &check.spawn, &activity)
    };
    let continuing = if active {
        ", continuing after a hold"
    } else {
        ""
    };
    // The host cancels a hook past its bound and the stop proceeds, so this line is the one trace
    // such a check leaves: it names the bound and where it is set.
    let bound = rigger::hooks::STOP_HOOK_TIMEOUT_SECS;
    record(format!(
        "{} {} {asked}{continuing}; an outcome line follows, or the host cancelled the check at \
         its {bound} s bound (STOP_HOOK_TIMEOUT_SECS) and allowed the stop",
        progress::STOP_CHECK_PREFIX,
        check.dir
    ))?;
    let outcome = rigger::progress_store::stop_holds(&prog_store, &run_id, &check.spawn)
        .map_err(|e| e.to_string())
        .and_then(|holds| {
            match &check.duty {
                TreeDuty::Checkpoint { branch } => {
                    rigger::worktree::checkpoint_refusals(&check.dir, branch)
                }
                TreeDuty::OwnCommits { output } => {
                    rigger::worktree::own_commits_refusals(&check.dir, output)
                }
                TreeDuty::None => Ok(Vec::new()),
            }
            .map(|refusals| (holds, refusals))
            .map_err(|e| e.to_string())
        });
    let (holds, refusals) = match outcome {
        Ok(read) => read,
        Err(e) => {
            record(format!(
                "{}: the check could not read: {e}",
                progress::STOP_ALLOWED_PREFIX
            ))?;
            return Err(e.into());
        }
    };
    let Some(first) = refusals.first() else {
        record(format!("{}: {allowed}", progress::STOP_ALLOWED_PREFIX))?;
        return Ok(None);
    };
    let bound = progress::STOP_HOLD_BOUND;
    if holds >= bound {
        record(format!(
            "{} with the refusal standing after {bound} holds: {first}",
            progress::STOP_ALLOWED_PREFIX
        ))?;
        return Ok(None);
    }
    record(format!(
        "{} ({} of {bound}): {first}",
        progress::STOP_HELD_PREFIX,
        holds + 1
    ))?;
    Ok(Some(stop_hook_reason(
        template,
        &refusals,
        &check.dir,
        &rigger::worktree::tree_status(&check.dir),
        branch,
    )))
}

/// The stop hook's reason `template` - [`STOP_HOOK_HELD`] for a tree the conductor commits onto
/// `branch`, [`STOP_HOOK_UNCOMMITTED`] for one it lands only the commits of - over the `refusals`
/// of the tree at `dir` and its `status`.
fn stop_hook_reason(
    template: &str,
    refusals: &[String],
    dir: &str,
    status: &str,
    branch: &str,
) -> String {
    fill(
        template,
        &[
            ("refusals", &refusals.join("\n")),
            ("dir", dir),
            ("status", status),
            ("branch", branch),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::super::{Event, EventStore, ExpectedRevision, Stamp};
    use super::*;
    use crate::prompt_surface_fixtures::{assert_renders, GroupPicks};

    /// The pure decision core, d-spec92-hook-no-target-axis (spec 92's Design amended after
    /// round 5 to retire the guarded-tree apparatus): a `Bash` `grep` invocation is denied
    /// with the stated message NO MATTER WHAT it targets - a guarded tree from the old rule
    /// (`src/`), a tree that rule never covered (`docs/`), a single unrelated file
    /// (`README.md`), the whole-project convention (`.`), an ancestor (`..`), or an absolute
    /// path nowhere near this project - because the hook inspects only whether the command
    /// INVOKES grep, never what it points at. The SAME command ending in the `# --literal`
    /// comment passes for every one of those targets too, untouched.
    #[test]
    fn grep_guard_decision_denies_every_bash_grep_target_and_passes_literal() {
        for target in [
            "src/",
            "docs/",
            "README.md",
            ".",
            "..",
            "/unrelated/absolute/path",
        ] {
            let command = format!("grep -rn foo {target}");
            let decision = grep_guard_decision("Bash", &serde_json::json!({"command": command}));
            match decision {
                GuardDecision::Deny(msg) => assert_eq!(msg, GREP_GUARD_MESSAGE),
                other => panic!("grep targeting {target:?} must be denied, got {other:?}"),
            }

            assert_literal_grep_passes(&format!("grep -rn foo {target} # --literal"));
        }
    }

    /// A `Bash` command that is not a `grep` invocation at all - even one that merely
    /// mentions "grep" inside another word, like `zgrep` - is never bounced: the guard
    /// matches the literal command name only, per its own stated scope.
    #[test]
    fn grep_guard_decision_allows_non_grep_bash_commands() {
        assert_eq!(
            grep_guard_decision("Bash", &serde_json::json!({"command": "ls src/"})),
            GuardDecision::Allow
        );
        assert_eq!(
            grep_guard_decision(
                "Bash",
                &serde_json::json!({"command": "zgrep foo src/a.gz"}),
            ),
            GuardDecision::Allow,
            "zgrep is a different tool than the literal `grep` this hook names"
        );
    }

    /// A `tool` call whose input sets `key` to each of `values` is denied with the guard's own
    /// message (`why` says what the case proves).
    fn assert_grep_guard_denies(tool: &str, key: &str, values: &[&str], why: &str) {
        for value in values {
            assert_eq!(
                grep_guard_decision(tool, &serde_json::json!({ key: value })),
                GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string()),
                "{why}: {value:?}"
            );
        }
    }

    rigger::test_cases! {
        /// The built-in `Grep` tool call is denied for EVERY `path` (d-spec92-hook-no-target-axis:
        /// no target axis survives - a guarded tree from the old rule, a tree it never covered,
        /// an omitted path defaulting to the cwd, an absolute path nowhere near this project),
        /// and carries no `--literal` escape hatch of its own - the built-in tool has no comment
        /// slot for it, so a genuinely literal search runs as a `Bash` grep ending in the
        /// `# --literal` comment instead.
        grep_guard_decision_denies_every_grep_tool_path: assert_grep_guard_denies(
            "Grep",
            "path",
            &[
                "src/",
                "docs/",
                "",
                "/unrelated/absolute/path",
                "..",
            ],
            "the hook has no target axis, so a Grep of any path must be denied",
        );
        /// Reject-fix (adj-u92c4r2-verdict-reject-shell-metachar-bypass /
        /// adv-u92c4r2-command-invokes-grep-tokenizes-on-whitespace-only): a `grep` invocation
        /// fused to an adjacent command with NO surrounding whitespace - via a pipe `|`, a
        /// semicolon `;`, an `&`, a `$( )` command substitution, or a backtick - must be denied
        /// exactly like the spaced form already is. Before that fix the invocation check split
        /// on whitespace only, so a fused metacharacter hid the literal word `grep` from the scan
        /// entirely; this proof survives d-spec92-hook-no-target-axis unchanged, since detecting
        /// the invocation (not its target) is still exactly what the tokenizer must get right.
        grep_guard_decision_denies_a_shell_metacharacter_fused_grep: assert_grep_guard_denies(
            "Bash",
            "command",
            &[
                "cat src/main.rs|grep pattern",
                "true;grep pattern src/main.rs",
                "if $(grep -q pattern src/main.rs); then echo yes; fi",
                "grep pattern src/main.rs&",
                "echo hi&&grep pattern src/main.rs",
                "echo `grep pattern src/main.rs`",
            ],
            "a grep fused to an adjacent command via a shell metacharacter must still be denied",
        );
        /// Reject-fix (sdet-u92c4r5-redirect-metachar-fuses-guarded-path-first-segment): `<` and
        /// `>` must end a shell word exactly like `;`/`|`/`&`/`(`/`)` already do - spec 92's HOOK
        /// SCOPE amendment names `; | & ( ) < >` verbatim. This still matters after
        /// d-spec92-hook-no-target-axis: a redirection fused directly to the command name with no
        /// whitespace (`grep<file.txt`, a real shell equivalent of `grep <file.txt`) would
        /// otherwise merge into one word neither equal to nor ending in the bare basename `grep`,
        /// hiding the invocation from the invocation check entirely - independent of what the
        /// command targets.
        grep_guard_decision_denies_a_redirect_metacharacter_fused_grep: assert_grep_guard_denies(
            "Bash",
            "command",
            &[
                "grep<file.txt pattern",
                "grep>out.txt pattern file.txt",
                "true;grep pattern <file.txt",
            ],
            "a grep fused to < or > with no surrounding whitespace must still be denied",
        );
        /// Reject-fix (adv-u92c4r3-quoted-or-escaped-grep-still-bypasses-the-guard): a `grep` word
        /// wrapped in double quotes, wrapped in single quotes, split by a backslash escape, or split
        /// by an EMPTY quoted run in the middle of the word - four ordinary shell idioms a real shell
        /// resolves to the plain word `grep`, none of them adversarial - must all still be denied.
        grep_guard_decision_denies_a_quoted_or_escaped_grep: assert_grep_guard_denies(
            "Bash",
            "command",
            &[
                r#""grep" pattern src/main.rs"#,
                "'grep' pattern src/main.rs",
                r"gr\ep pattern src/main.rs",
                "g''rep pattern src/main.rs",
            ],
            "a quoted or escaped grep must still be denied",
        );
        /// Reject-fix (adv-u92c4-r4-path-qualified-grep-bypasses-command-check): a path-qualified
        /// spelling of the same binary - `/usr/bin/grep`, `./grep`, a relative `bin/grep` - is the
        /// same command a bare `grep` names, so it must be denied exactly like the bare form already
        /// is.
        grep_guard_decision_denies_a_path_qualified_grep: assert_grep_guard_denies(
            "Bash",
            "command",
            &[
                "/usr/bin/grep pattern src/main.rs",
                "./grep pattern src/main.rs",
                "bin/grep pattern src/main.rs",
            ],
            "a path-qualified grep must still be denied",
        );
    }

    /// A tool other than `Grep`/`Bash` is never touched by this hook.
    #[test]
    fn grep_guard_decision_ignores_other_tools() {
        assert_eq!(
            grep_guard_decision("Read", &serde_json::json!({"file_path": "src/main.rs"})),
            GuardDecision::Allow
        );
    }

    /// `command` - a grep carrying the `# --literal` comment escape hatch - passes the guard
    /// untouched.
    fn assert_literal_grep_passes(command: &str) {
        assert_eq!(
            grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
            GuardDecision::Allow,
            "a grep ending in the # --literal comment must pass: {command:?}"
        );
    }

    rigger::test_cases! {
        /// The SAME fused shapes with the `# --literal` comment added must still pass through,
        /// proving the escape hatch survives the tokenizer rather than becoming unreachable once
        /// fusion is detected.
        grep_guard_decision_literal_survives_a_shell_metacharacter_fused_grep: assert_literal_grep_passes(
            "true;grep pattern src/main.rs # --literal",
        );
    }

    rigger::test_cases! {
        /// The same redirect-fused shape with the `# --literal` comment added must still pass.
        grep_guard_decision_literal_survives_a_redirect_metacharacter_fused_grep: assert_literal_grep_passes(
            "grep pattern <src/main.rs # --literal",
        );
        /// A quoted grep with the `# --literal` comment must still pass - the escape hatch
        /// survives quote/escape normalization.
        grep_guard_decision_literal_survives_a_quoted_grep: assert_literal_grep_passes(
            r#""grep" pattern src/main.rs # --literal"#,
        );
    }

    /// Reject-fix (sdet-u92c4r4-backslash-newline-continuation-still-bypasses-the-guard): a
    /// backslash immediately followed by a newline is an ordinary shell line continuation - it
    /// vanishes with NO separator, joining what looks like two words into one, exactly as a real
    /// shell does before word splitting ever runs.
    #[test]
    fn grep_guard_decision_denies_a_grep_split_by_a_line_continuation() {
        assert_eq!(
            grep_guard_decision(
                "Bash",
                &serde_json::json!({"command": "gr\\\nep pattern src/main.rs"}),
            ),
            GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string()),
            "a backslash-newline line continuation splitting `grep` must still be denied"
        );
    }

    rigger::test_cases! {
        /// The same line-continuation shape with the `# --literal` comment added must still pass.
        grep_guard_decision_literal_survives_a_line_continuation_split_grep: assert_literal_grep_passes(
            "gr\\\nep pattern src/main.rs # --literal",
        );
    }

    /// The same path-qualified shapes with the `# --literal` comment added must still pass.
    #[test]
    fn grep_guard_decision_literal_survives_a_path_qualified_grep() {
        for command in [
            "/usr/bin/grep pattern src/main.rs # --literal",
            "./grep pattern src/main.rs # --literal",
            "bin/grep pattern src/main.rs # --literal",
        ] {
            assert_literal_grep_passes(command);
        }
    }

    /// Lesson lesson-u101c2r3-grep-guard-literal-not-stripped: Claude Code runs every matching
    /// PreToolUse hook in parallel on the ORIGINAL tool input and keeps whichever hook's
    /// `updatedInput` arrives last, so a sibling rewriting hook (the `rtk` rewriter turns
    /// `grep --literal x` into `rtk grep --literal x`) can overwrite a stripped command and the
    /// marker reaches the real grep (`unrecognized option '--literal'`). The escape hatch must
    /// therefore never depend on a rewrite winning that race: the marker lives in a trailing
    /// shell comment the shell itself discards, the guard passes that command through with no
    /// rewrite at all, and a bare `--literal` argv word - which would reach grep whenever a
    /// sibling hook's rewrite wins - is denied with the hint that names the working spelling.
    #[test]
    fn grep_guard_decision_passes_a_literal_comment_without_depending_on_a_rewrite() {
        for command in [
            "grep -n foo src/cli/guard.rs  # --literal",
            "grep -rn foo src | head -5 # --literal",
            "true;grep pattern src/main.rs # --literal",
            "rtk grep -n foo src # --literal",
            "grep -n foo src #   --literal",
        ] {
            assert_eq!(
                grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                GuardDecision::Allow,
                "a grep carrying the marker in a trailing comment passes untouched: {command:?}"
            );
        }
        for command in [
            "grep --literal -n foo src/cli/guard.rs",
            "grep -rn --literal foo src | head -5",
            "grep -n foo src/cli/guard.rs --literal",
            r#""grep" "--literal" pattern src/main.rs"#,
        ] {
            assert_eq!(
                grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string()),
                "a bare --literal argv word would reach grep when a sibling hook's rewrite \
                 wins, so it is denied with the hint: {command:?}"
            );
        }
        assert!(
            GREP_GUARD_MESSAGE.contains("# --literal"),
            "the hint must name the comment spelling that survives any sibling rewrite"
        );
    }

    /// A shell comment is inert: `grep` inside one is not an invocation, and a `#` that does
    /// not begin a word (`$#`, `a#b`) opens no comment, so it can never hide a real grep.
    #[test]
    fn grep_guard_decision_reads_shell_comments_as_inert_and_only_at_a_word_start() {
        assert_eq!(
            grep_guard_decision(
                "Bash",
                &serde_json::json!({"command": "ls src # grep later"})
            ),
            GuardDecision::Allow,
            "a grep named only inside a comment is not an invocation"
        );
        for command in [
            "echo $# ; grep foo src",
            "echo a#b; grep foo src",
            "echo '# --literal'; grep foo src",
            "echo \\# --literal; grep foo src",
            "echo hi # note\ngrep foo src",
        ] {
            assert_eq!(
                grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string()),
                "a # that opens no comment, or a comment ended by its newline, must not hide \
                 the grep: {command:?}"
            );
        }
    }

    /// A `sed` or `awk` whose script selects lines by a pattern is a name search exactly like a
    /// grep, so it is denied unless it carries the `# --literal` comment; one that reads a line
    /// range, edits, or prints fields searches for nothing and passes.
    #[test]
    fn grep_guard_decision_treats_a_sed_or_awk_pattern_search_as_a_grep() {
        let deny = GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string());
        let rows = [
            ("sed -n '/fn spawn_config_args/p' src/a.rs", &deny),
            ("sed -n '/start/,/end/p' src/a.rs", &deny),
            ("sed -n '10,/end/p' src/a.rs", &deny),
            ("sed -n -e '/needle/=' src/a.rs", &deny),
            ("sed -n --expression='/needle/p' src/a.rs", &deny),
            (r"sed -n '\%needle%p' src/a.rs", &deny),
            ("cat src/a.rs | /bin/sed -n '/needle/p'", &deny),
            ("awk '/needle/' src/a.rs", &deny),
            ("awk -F: '/needle/ {print $1}' src/a.rs", &deny),
            ("awk '$0 ~ \"needle\"' src/a.rs", &deny),
            ("gawk 'match($0, /needle/)' src/a.rs", &deny),
            ("sed -n '1,40p' src/a.rs", &GuardDecision::Allow),
            ("sed -n 12p src/a.rs", &GuardDecision::Allow),
            ("sed -i 's/old/new/' src/a.rs", &GuardDecision::Allow),
            ("awk '{print $1}' src/a.rs", &GuardDecision::Allow),
            ("awk 'NR>=10 && NR<=20' src/a.rs", &GuardDecision::Allow),
            ("awk -f prog.awk src/a.rs", &GuardDecision::Allow),
            (
                "sed -n '/needle/p' src/a.rs # --literal",
                &GuardDecision::Allow,
            ),
            ("awk '/needle/' src/a.rs # --literal", &GuardDecision::Allow),
        ];
        for (command, expected) in rows {
            assert_eq!(
                &grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                expected,
                "{command:?}"
            );
        }
    }

    /// An `rg` and a `git grep` are name searches exactly like a grep, whatever their path or
    /// options, so each is denied with the message that names the graph call unless it carries
    /// the `# --literal` comment; a git command that is not `grep` passes.
    #[test]
    fn grep_guard_decision_treats_rg_and_git_grep_as_a_grep() {
        let deny = GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string());
        let rows = [
            ("rg spawn_config_args src/", &deny),
            ("rg -n 'fn spawn_config_args' .", &deny),
            ("/usr/bin/rg needle", &deny),
            ("cat src/a.rs | rg needle", &deny),
            ("git grep -n spawn_config_args", &deny),
            ("git -C ../other grep needle -- src", &deny),
            ("rg needle src/ # --literal", &GuardDecision::Allow),
            ("git grep -n needle # --literal", &GuardDecision::Allow),
            ("git log --oneline -3", &GuardDecision::Allow),
        ];
        for (command, expected) in rows {
            assert_eq!(
                &grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                expected,
                "{command:?}"
            );
        }
    }

    /// A `cat` that names no file and is given no input is refused with its own text wherever it
    /// stands as a command of its own in the line, and `# --literal`, which answers the name search
    /// alone, does not let it through. It passes where it names a file, is fed, has an operand the
    /// command line does not show as text, stands inside a construct that may feed it, or is text
    /// itself, and so does a command the guard cannot parse.
    #[test]
    fn grep_guard_decision_refuses_a_cat_with_nothing_to_read() {
        let refused = [
            // The shape seen to hang sessions, whole and as its first line alone.
            "cat > /dev/null; python3 - <<'E'\nprint(1)\nE",
            "cat > /dev/null; python3 - <<'E'",
            // Options, `-` and redirections of the output name no file.
            "cat",
            "cat -",
            "cat -n",
            "cat --",
            "cat -- -",
            "cat - -",
            "cat >/dev/null",
            "cat 2>/dev/null",
            "cat 2>&1 >>out",
            "cat &>out",
            "cat >| out",
            "cat > $F",
            "cat > \"$F\"",
            "> out cat",
            // An input of another descriptor feeds nothing.
            "cat 3<f",
            "cat 10<f",
            "cat 01<f",
            // Any spelling of the command.
            "/bin/cat",
            "/usr/bin/cat -n",
            "\\cat",
            "\"cat\"",
            "c''at",
            "ca\\\nt",
            "LC_ALL=C cat",
            "_x1=2 cat",
            "! cat",
            "time cat",
            // Wherever the command stands in the line.
            "cat | wc -l",
            "cat |& wc -l",
            "echo a; cat",
            "echo a && cat",
            "echo a || cat",
            "echo a\ncat",
            "echo a & cat",
            "a | b; cat",
            "a | b && cat",
            "a | b\ncat",
            "a | (b)\ncat",
            "cat; echo a",
            "cat && echo a",
            "cat\necho a &",
            "cat > out # why",
            // After constructs, quotes, substitutions and here-documents, each read to its end.
            "{ { x; } }; cat",
            "if a; then b; elif c; then d; else e; fi; cat",
            "for f in a b; do x; done\ncat",
            "while a; do if b; then c; fi; done; cat",
            "case $x in a|b) y;; (c) z;; esac; cat",
            "f() { x; }; cat",
            "(x); cat",
            "((x = 1 << 3))\ncat",
            "echo $((1 << 3))\ncat",
            "a=(x y); cat",
            "echo 'it'; cat",
            "echo $'it\\'s'; cat",
            "echo \"a \\\" b\"; cat",
            "echo \"$(basename \"$f\" ')')\"; cat",
            "echo \"${x:-it's}\"; cat",
            "echo ${x:-'}'} ${#x} $#; cat",
            "echo `x 'a'`; cat",
            "x=$(y # it's )\n); cat",
            "tee <<E\nit's\nE\ncat",
            "tee <<E # it's\nx\nE\ncat",
            "tee <<-'E'\n\tit's\n\tE\ncat",
            "tee <<A <<\"B\"\nB\nit's\nA\nit's\nB\ncat",
            "x \"$(tee <<'E'\nit's \"\nE\n)\"; cat",
            "x=$(tee <<E\nit's\nE); cat",
            "wc <<<x\ncat",
            // `# --literal` answers the name search alone.
            "cat # --literal",
            "cat > /dev/null; grep x src # --literal",
        ];
        let passed = [
            // It names a file.
            "cat f",
            "cat -n f",
            "cat f -",
            "cat - f",
            "cat -- -n",
            "cat 2",
            "cat \"2\">f",
            "cat ''",
            "cat ~/f",
            "cat > out f",
            "cat --help",
            "cat --version",
            // An operand the command line does not show as text.
            "cat $F",
            "cat \"$F\"",
            "cat ${F:-a b}",
            "cat $(ls)",
            "cat `ls`",
            "cat *",
            "cat ?",
            "cat [a]",
            "cat $'f'",
            "cat <(ls)",
            "cat -n \"$(ls \"a b\")\"",
            // It is fed.
            "a | cat",
            "a |& cat",
            "a|cat > out",
            "a |\ncat",
            "a | # why\n\ncat",
            "(a) | cat",
            "{ a; } | cat",
            "a | cat | wc -l",
            "cat < f",
            "< f cat",
            "cat<f",
            "cat 0<f",
            "cat 00<f",
            "cat <&3",
            "cat <> f",
            "cat < <(ls)",
            "cat <<<x",
            "cat <<'E'\nx\nE",
            "cat <<-E > out\n\tx\n\tE",
            "<<E cat\nx\nE",
            // A construct around it may feed it, whatever the construct is given.
            "a | { cat; }",
            "{ cat; } < f",
            "{\ncat\n}",
            "(cat)",
            "( x; cat )",
            "while read l; do cat; done < f",
            "until a; do cat; done",
            "for f in a; do\ncat\ndone",
            "if a; then cat; fi",
            "case $x in a) cat;; esac",
            "f() { cat; }",
            "f ()\n{\ncat\n}",
            "function f {\ncat\n}",
            "coproc {\ncat\n}",
            "x=$(cat)",
            "x=\"$(y; cat)\"",
            "x=`cat`",
            "tee >(cat)",
            // Its input may be another by then, or is closed, or it may be no `cat` at all.
            "exec < f; cat",
            "{ exec < f; }; cat",
            "cat &",
            "cat > out & wait",
            "cat | wc -l &",
            "cat && echo a &",
            "cat() { x; }; cat",
            "function cat { x; }; cat",
            // Another command that names it.
            "ls | xargs cat",
            "xargs cat",
            "bat",
            "./cat",
            "= cat",
            "a/b=c cat",
            "1x=2 cat",
            "echo cat",
            "[[ a && cat ]]",
            // It is text.
            "echo 'x; cat'",
            "echo \"x\ncat\n\"",
            "echo \"$(echo \"x; cat\")\"",
            "ls # cat\n",
            "ls # x; cat",
            "tee <<E\ncat\nE",
            "tee <<'E'\ncat\nE",
            "tee <<\"E\"\ncat\nE",
            "tee <<-E\n\tcat\n\tE",
            "tee << E\ncat\nE1\n E\ncat",
            "x \"$(tee <<'E'\n\"\ncat\n\"\nE\n)\"",
            // It does not parse.
            "cat; echo 'x",
            "cat; echo \"x",
            "cat; echo $(x",
            "cat; { x",
            "cat; if x",
            "cat; x)",
            "cat |",
            "cat &&",
            "cat >",
            "cat;; x",
            "cat; | x",
            // A `case` pattern in a substitution reads as its end, so the line does not parse.
            "x=$(case a in a) cat;; esac)",
            "",
        ];
        let deny = GuardDecision::Deny(GREP_GUARD_CAT_WAITS.to_string());
        let rows = refused
            .map(|command| (command, &deny))
            .into_iter()
            .chain(passed.map(|command| (command, &GuardDecision::Allow)));
        for (command, expected) in rows {
            assert_eq!(
                &grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                expected,
                "{command:?}"
            );
        }
    }

    /// The name search reads a line flat, beside the judging of a `cat`: the words of a
    /// here-document's body are read, a quote left open in the body holds what follows it, and a
    /// quote inside a quoted substitution closes the outer one. Where a command both searches and
    /// holds a `cat` with nothing to read, the search is answered first.
    #[test]
    fn grep_guard_decision_answers_a_search_first_and_reads_it_flat() {
        let deny = GuardDecision::Deny(GREP_GUARD_MESSAGE.to_string());
        let rows = [
            ("cat > /dev/null; grep x src", &deny),
            ("bash <<'E'\ngrep x src\nE", &deny),
            ("echo \"$(printf \"a grep b\")\"", &deny),
            (
                "bash <<'E'\ngrep x src # --literal\nE",
                &GuardDecision::Allow,
            ),
            ("tee f <<'E'\nit's\nE\ngrep x src", &GuardDecision::Allow),
        ];
        for (command, expected) in rows {
            assert_eq!(
                &grep_guard_decision("Bash", &serde_json::json!({ "command": command })),
                expected,
                "{command:?}"
            );
        }
    }

    /// A path-qualified spelling of a DIFFERENT command (not `grep`) must still be allowed - the
    /// basename comparison must not become a substring match.
    #[test]
    fn grep_guard_decision_allows_a_path_qualified_non_grep_command() {
        assert_eq!(
            grep_guard_decision(
                "Bash",
                &serde_json::json!({"command": "/usr/bin/zgrep pattern src/main.rs"}),
            ),
            GuardDecision::Allow,
            "a path-qualified different command must not be treated as grep"
        );
    }

    // ---- rigger guard-write (spec 104 criterion 4, THE WRITE GUARD) ----

    #[test]
    fn guard_write_target_reads_edit_multiedit_and_write_file_path() {
        for tool in ["Edit", "MultiEdit", "Write"] {
            assert_eq!(
                guard_write_target(tool, &serde_json::json!({"file_path": "src/main.rs"})),
                WriteTarget::Target("src/main.rs".to_string()),
                "{tool} must read tool_input.file_path"
            );
        }
    }

    #[test]
    fn guard_write_target_reads_notebook_edit_notebook_path() {
        assert_eq!(
            guard_write_target(
                "NotebookEdit",
                &serde_json::json!({"notebook_path": "nb.ipynb"})
            ),
            WriteTarget::Target("nb.ipynb".to_string())
        );
    }

    #[test]
    fn guard_write_target_ignores_every_other_tool() {
        for tool in ["Read", "Bash", "Grep", ""] {
            assert_eq!(
                guard_write_target(tool, &serde_json::json!({"file_path": "src/main.rs"})),
                WriteTarget::NotCovered,
                "{tool:?} carries no target this guard covers"
            );
        }
    }

    /// The defect this type exists to close: a COVERED tool name must never fold a
    /// missing or non-string field into the SAME outcome as a tool this guard does not
    /// cover - each is a distinct, distinguishable `WriteTarget` variant.
    #[test]
    fn guard_write_target_reports_target_unreadable_for_a_covered_tool_missing_the_field() {
        for tool in ["Edit", "MultiEdit", "Write", "NotebookEdit"] {
            assert_eq!(
                guard_write_target(tool, &serde_json::json!({})),
                WriteTarget::TargetUnreadable,
                "{tool} with no path field at all must be TargetUnreadable, never NotCovered \
                 or a silently-allowed target"
            );
        }
    }

    #[test]
    fn guard_write_target_reports_target_unreadable_for_a_non_string_field() {
        assert_eq!(
            guard_write_target("Write", &serde_json::json!({"file_path": 42})),
            WriteTarget::TargetUnreadable,
            "a non-string file_path must be TargetUnreadable, never read as if absent-and-allowed"
        );
        assert_eq!(
            guard_write_target(
                "NotebookEdit",
                &serde_json::json!({"notebook_path": ["a", "b"]})
            ),
            WriteTarget::TargetUnreadable,
            "a non-string notebook_path must be TargetUnreadable"
        );
    }

    // ---- guard_write_read_target (THE GUARD DENIES BY DEFAULT,
    // op-104-write-guard-deny-by-default-complete-audit): the payload-shape axis
    // guard_write_target itself never sees - everything OTHER than a JSON object whose
    // tool_name is a real string must deny (TargetUnreadable), never fall through to
    // guard_write_target's own NotCovered = Allow arm. ----

    #[test]
    fn guard_write_read_target_denies_a_non_object_top_level_value() {
        for payload in [
            serde_json::json!([1, 2, 3]),
            serde_json::json!(null),
            serde_json::json!("hello"),
            serde_json::json!(42),
            serde_json::json!(true),
        ] {
            assert_eq!(
                guard_write_read_target(&payload),
                (WriteTarget::TargetUnreadable, String::new()),
                "a top-level JSON value that parses but is not an object must be \
                 TargetUnreadable, never silently defaulted into NotCovered/Allow: {payload}"
            );
        }
    }

    #[test]
    fn guard_write_read_target_denies_an_absent_or_non_string_tool_name() {
        // The returned cwd is irrelevant once the target itself is TargetUnreadable -
        // guard_write_decision never resolves a path for that arm - so this asserts only
        // the WriteTarget half against a `..` matcher, never the exact cwd string.
        assert!(
            matches!(
                guard_write_read_target(&serde_json::json!({
                    "cwd": "/root",
                    "tool_input": {"file_path": "/outside/x.txt"},
                })),
                (WriteTarget::TargetUnreadable, _)
            ),
            "an absent tool_name must be TargetUnreadable, never defaulted to \"\" and read \
            as a real (uncovered) tool"
        );
        assert!(
            matches!(
                guard_write_read_target(&serde_json::json!({
                    "tool_name": 42,
                    "cwd": "/root",
                    "tool_input": {"file_path": "/outside/x.txt"},
                })),
                (WriteTarget::TargetUnreadable, _)
            ),
            "a non-string tool_name must be TargetUnreadable"
        );
    }

    #[test]
    fn guard_write_read_target_reaches_not_covered_only_through_a_real_string_tool_name() {
        assert_eq!(
            guard_write_read_target(&serde_json::json!({
                "tool_name": "Bash",
                "cwd": "/root",
                "tool_input": {"command": "ls"},
            })),
            (WriteTarget::NotCovered, "/root".to_string()),
            "a genuine string tool_name outside the editing tools is the ONE door to NotCovered"
        );
    }

    #[test]
    fn guard_write_read_target_denies_a_covered_tool_with_missing_or_non_object_tool_input() {
        assert_eq!(
            guard_write_read_target(&serde_json::json!({"tool_name": "Write", "cwd": "/root"})),
            (WriteTarget::TargetUnreadable, "/root".to_string()),
            "tool_input absent entirely for a covered tool must be TargetUnreadable"
        );
        assert_eq!(
            guard_write_read_target(&serde_json::json!({
                "tool_name": "Write",
                "cwd": "/root",
                "tool_input": "not-an-object",
            })),
            (WriteTarget::TargetUnreadable, "/root".to_string()),
            "tool_input present but not a JSON object must be TargetUnreadable"
        );
    }

    #[test]
    fn guard_write_read_target_reads_a_well_formed_covered_payload() {
        assert_eq!(
            guard_write_read_target(&serde_json::json!({
                "tool_name": "Write",
                "cwd": "/root",
                "tool_input": {"file_path": "notes.txt"},
            })),
            (
                WriteTarget::Target("notes.txt".to_string()),
                "/root".to_string()
            )
        );
    }

    #[test]
    fn guard_write_read_target_defaults_an_absent_cwd_to_empty() {
        assert_eq!(
            guard_write_read_target(&serde_json::json!({
                "tool_name": "Write",
                "tool_input": {"file_path": "notes.txt"},
            })),
            (WriteTarget::Target("notes.txt".to_string()), String::new())
        );
    }

    #[test]
    fn resolve_write_target_passes_an_absolute_path_through() {
        let dir = tempfile::tempdir().unwrap();
        // Canonicalize the fixture's own path up front: `resolve_write_target` resolves
        // symlinks in whatever ancestors already exist, so if the OS temp dir itself is
        // reached through one, the un-canonicalized `dir.path()` would not textually match
        // the function's own (correct) output - an environment quirk, not a logic bug.
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let want = real.join("f.txt");
        assert_eq!(
            resolve_write_target("/somewhere/else", want.to_str().unwrap()),
            want
        );
    }

    /// `raw`, resolved against a real tempdir cwd, lands on `expected` under that cwd.
    fn assert_resolves_under_cwd(raw: &str, expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let cwd = real.to_str().unwrap();
        assert_eq!(resolve_write_target(cwd, raw), real.join(expected));
    }

    rigger::test_cases! {
        resolve_write_target_joins_a_relative_path_onto_cwd: assert_resolves_under_cwd("sub/f.txt", "sub/f.txt");
        resolve_write_target_normalizes_dot_and_dot_dot: assert_resolves_under_cwd("./a/../b.txt", "b.txt");
    }

    #[test]
    fn resolve_write_target_walks_dot_dot_past_the_process_root_without_panicking() {
        // A relative target with more `..` than the resolved path has components must not
        // panic (`PathBuf::pop()` is a documented no-op once there is no parent) - it
        // bottoms out at the filesystem root and keeps resolving from there. Synthetic,
        // guaranteed-nonexistent names so no real symlink on the test machine can interfere
        // with the assertion.
        let resolved =
            resolve_write_target("/", "../../../nonexistent-guard-write-probe-dir/leaf.txt");
        assert_eq!(
            resolved,
            Path::new("/nonexistent-guard-write-probe-dir/leaf.txt")
        );
    }

    // Unix only: the symlink is made by std's unix call.
    #[cfg(unix)]
    #[test]
    fn resolve_write_target_follows_a_symlinked_ancestor_directory() {
        // A root-relative `..` that walks back out through an ancestor symlink must land
        // where the symlink actually points, not where the raw text suggests.
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let workspace = base.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let link = workspace.join("escape");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();

        let resolved = resolve_write_target(workspace.to_str().unwrap(), "escape/secret.txt");
        let want = std::fs::canonicalize(outside.path())
            .unwrap()
            .join("secret.txt");
        assert_eq!(
            resolved, want,
            "must resolve through the symlink, landing outside workspace"
        );
    }

    #[test]
    fn write_target_under_root_rejects_a_sibling_whose_name_merely_shares_a_prefix() {
        // A component-aware comparison, not a raw string prefix: "/root-extra" must NOT
        // count as under "/root".
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let mut sibling_name = real.file_name().unwrap().to_os_string();
        sibling_name.push("-extra");
        let sibling = real.with_file_name(sibling_name);
        assert!(
            !write_target_under_root(&sibling, real.to_str().unwrap()),
            "a sibling whose name merely starts with the root's own last component must \
             not be treated as inside it"
        );
    }

    #[test]
    fn write_target_under_root_treats_equal_as_under() {
        let dir = tempfile::tempdir().unwrap();
        // Canonicalize the fixture path itself (not just what the function resolves) so
        // this assertion is robust on a machine where the OS temp dir is itself reached
        // through a symlink - both sides of the comparison must start from the same real
        // path, or the test would fail on environment quirks unrelated to the guard's logic.
        let real = std::fs::canonicalize(dir.path()).unwrap();
        assert!(write_target_under_root(&real, real.to_str().unwrap()));
    }

    #[test]
    fn write_target_under_root_accepts_a_descendant_and_rejects_a_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let root = real.to_str().unwrap();
        assert!(write_target_under_root(&real.join("a/b.txt"), root));

        let sibling = tempfile::tempdir().unwrap();
        let sibling_real = std::fs::canonicalize(sibling.path()).unwrap();
        assert!(!write_target_under_root(&sibling_real.join("b.txt"), root));
    }

    #[test]
    fn guard_write_decision_allows_a_target_under_any_configured_root() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let roots = vec![
            first.path().to_str().unwrap().to_string(),
            second.path().to_str().unwrap().to_string(),
        ];
        let target = second.path().join("scratch/out.txt");
        assert_eq!(
            guard_write_decision(
                &roots,
                "/irrelevant",
                WriteTarget::Target(target.to_str().unwrap().to_string())
            ),
            GuardDecision::Allow,
            "a target under the SECOND root must still be allowed"
        );
    }

    #[test]
    fn guard_write_decision_denies_outside_every_root_naming_the_first() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let roots = vec![
            first.path().to_str().unwrap().to_string(),
            second.path().to_str().unwrap().to_string(),
        ];
        let target = outside.path().join("f.txt");
        let decision = guard_write_decision(
            &roots,
            "/irrelevant",
            WriteTarget::Target(target.to_str().unwrap().to_string()),
        );
        assert_eq!(
            decision,
            GuardDecision::Deny(format!(
                "write target is outside the allowed root: {}",
                first.path().to_str().unwrap()
            ))
        );
    }

    #[test]
    fn guard_write_decision_denies_a_dot_dot_escape() {
        let root = tempfile::tempdir().unwrap();
        let inside = root.path().join("inside");
        std::fs::create_dir_all(&inside).unwrap();
        let roots = vec![root.path().to_str().unwrap().to_string()];
        let decision = guard_write_decision(
            &roots,
            inside.to_str().unwrap(),
            WriteTarget::Target("../../outside.txt".to_string()),
        );
        assert!(matches!(decision, GuardDecision::Deny(_)), "{decision:?}");
    }

    #[test]
    fn guard_write_decision_allows_a_tool_this_guard_does_not_cover() {
        let roots = vec!["/some/root".to_string()];
        assert_eq!(
            guard_write_decision(&roots, "/cwd", WriteTarget::NotCovered),
            GuardDecision::Allow
        );
    }

    /// The fix this criterion's prior round was rejected for missing: a covered tool whose
    /// target this guard could not read must be DENIED, naming the first root exactly as a
    /// resolved out-of-root target is - never folded into the same Allow as `NotCovered`.
    #[test]
    fn guard_write_decision_denies_target_unreadable_naming_the_first_root() {
        let roots = vec!["/first/root".to_string(), "/second/root".to_string()];
        assert_eq!(
            guard_write_decision(&roots, "/cwd", WriteTarget::TargetUnreadable),
            GuardDecision::Deny(
                "write target is outside the allowed root: /first/root".to_string()
            ),
            "an unreadable target for a covered tool must deny naming the FIRST root, the \
             fail-safe default, never allow"
        );
    }

    #[test]
    fn parse_guard_write_roots_collects_every_root_in_order() {
        let args: Vec<String> = ["--root", "/a", "--root", "/b"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_guard_write_roots(&args).unwrap(),
            vec!["/a".to_string(), "/b".to_string()]
        );
    }

    /// A root that is empty or relative is refused wherever it stands among the roots: the
    /// guard resolves a root lexically, never against the session's cwd, so a relative root
    /// such as `.` would resolve to the empty path every target starts with and admit every
    /// write.
    #[test]
    fn parse_guard_write_roots_refuses_an_empty_or_relative_root() {
        // (the root after an absolute one, the whole error text)
        let rows = [
            ("", "guard-write: --root expects a non-empty directory"),
            (
                ".",
                "guard-write: --root expects an absolute directory, got \".\"",
            ),
            (
                "..",
                "guard-write: --root expects an absolute directory, got \"..\"",
            ),
            (
                "sub/dir",
                "guard-write: --root expects an absolute directory, got \"sub/dir\"",
            ),
            (
                "a\"b\\c",
                "guard-write: --root expects an absolute directory, got \"a\\\"b\\\\c\"",
            ),
        ];
        for (root, error) in rows {
            let args: Vec<String> = ["--root", "/a", "--root", root]
                .iter()
                .map(|s| s.to_string())
                .collect();
            assert_eq!(
                parse_guard_write_roots(&args).map_err(|e| e.to_string()),
                Err(error.to_string()),
                "--root {root:?}"
            );
        }
    }

    #[test]
    fn parse_guard_write_roots_requires_at_least_one() {
        assert!(parse_guard_write_roots(&[]).is_err());
    }

    #[test]
    fn parse_guard_write_roots_rejects_a_dangling_flag() {
        let args = vec!["--root".to_string()];
        assert!(parse_guard_write_roots(&args).is_err());
    }

    /// An unknown argument is named in the refusal as its `Debug` form prints it, its quotes and
    /// backslashes escaped.
    #[test]
    fn parse_guard_write_roots_rejects_an_unknown_argument() {
        // (the first argument, the whole error text)
        let rows = [
            (
                "--spawn",
                "guard-write: unknown argument \"--spawn\": rigger guard-write --root <dir>...",
            ),
            (
                "a\"b\\c",
                "guard-write: unknown argument \"a\\\"b\\\\c\": rigger guard-write --root <dir>...",
            ),
        ];
        for (arg, error) in rows {
            let args = vec![arg.to_string(), "x".to_string()];
            assert_eq!(
                parse_guard_write_roots(&args).map_err(|e| e.to_string()),
                Err(error.to_string()),
                "{arg:?}"
            );
        }
    }

    /// Spec 121, criterion 16: `rigger grep-guard`'s deny reason is one of its surface's
    /// groups on each deny branch, and nothing on the allow branch.
    #[test]
    fn the_grep_guard_reason_is_its_group_on_each_branch() {
        let picks = GroupPicks::new(rigger::prompt_surface::prompt_groups());
        let rows: [(&str, &str, serde_json::Value, &[&str]); 4] = [
            (
                "the Grep tool",
                "Grep",
                serde_json::json!({}),
                &["GREP_GUARD_MESSAGE"],
            ),
            (
                "a Bash grep",
                "Bash",
                serde_json::json!({"command": "grep x src"}),
                &["GREP_GUARD_MESSAGE"],
            ),
            (
                "a Bash cat with nothing to read",
                "Bash",
                serde_json::json!({"command": "cat > /dev/null"}),
                &["GREP_GUARD_CAT_WAITS"],
            ),
            (
                "a Bash grep ending in the literal comment",
                "Bash",
                serde_json::json!({"command": "grep x src # --literal"}),
                &[],
            ),
        ];
        for (case, tool, input, names) in rows {
            let render = match grep_guard_decision(tool, &input) {
                GuardDecision::Deny(reason) => reason,
                GuardDecision::Allow => String::new(),
            };
            assert_renders(
                case,
                &render,
                &picks.rendered("guard::grep_guard_decision", names),
            );
        }
    }

    /// Spec 121, criterion 16: `rigger guard-write`'s deny reason is its one group with the first
    /// root in `{root}`, and with an empty `{root}` over no root at all.
    #[test]
    fn the_guard_write_deny_reason_is_its_group_on_each_branch() {
        let group = GroupPicks::new(rigger::prompt_surface::prompt_groups()).rendered(
            "guard::guard_write_deny_outside_first_root",
            &["GUARD_WRITE_DENY"],
        );
        let rows: [(&str, &[&str], String); 2] = [
            (
                "the first of two roots",
                &["{root}", "/second"],
                group.clone(),
            ),
            ("no root", &[], fill(&group, &[("root", "")])),
        ];
        for (case, roots, expected) in rows {
            let roots: Vec<String> = roots.iter().map(|r| r.to_string()).collect();
            let render = match guard_write_deny_outside_first_root(&roots) {
                GuardDecision::Deny(reason) => reason,
                GuardDecision::Allow => String::new(),
            };
            assert_renders(case, &render, &expected);
        }
    }

    /// Spec 121, criterion 16: each exit-2 refusal of `rigger guard-write` prints its surface's
    /// prefix group then its own reason group: each argument refusal over the `{dir}` and
    /// `{arg}` slot values, and the unreadable payload over `{error}`.
    #[test]
    fn the_guard_write_refusals_are_their_groups_on_each_branch() {
        let picks = GroupPicks::new(rigger::prompt_surface::prompt_groups());
        let refused = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            guard_write_stderr(
                &parse_guard_write_roots(&args)
                    .expect_err("the arguments are refused")
                    .to_string(),
            )
        };
        let rows: [(&str, String, &str); 6] = [
            (
                "a dangling --root",
                refused(&["--root"]),
                "GUARD_WRITE_ROOT_MISSING",
            ),
            (
                "an empty root",
                refused(&["--root", ""]),
                "GUARD_WRITE_ROOT_EMPTY",
            ),
            (
                "a relative root",
                refused(&["--root", "{dir}"]),
                "GUARD_WRITE_ROOT_RELATIVE",
            ),
            (
                "an unknown argument",
                refused(&["{arg}"]),
                "GUARD_WRITE_UNKNOWN_ARG",
            ),
            ("no argument", refused(&[]), "GUARD_WRITE_NO_ROOT"),
            (
                "an unreadable payload",
                guard_write_stderr(&guard_write_payload_unreadable("{error}")),
                "GUARD_WRITE_PAYLOAD_UNREADABLE",
            ),
        ];
        for (case, render, reason) in rows {
            assert_renders(
                case,
                &render,
                &picks.rendered(
                    "guard::cmd_guard_write",
                    &["GUARD_WRITE_STDERR_PREFIX", reason],
                ),
            );
        }
    }

    /// `rigger hook stop`'s reason is one pick of its group over the refusals, the tree, its
    /// status and, for a checkpointed tree, its branch: over the slots' own names each template
    /// is its pick itself, and two refusals stand one to a line.
    #[test]
    fn the_stop_hook_reason_is_its_group() {
        let picks = GroupPicks::new(rigger::prompt_surface::prompt_groups());
        let held = picks.rendered("guard::stop_hook_reason", &["STOP_HOOK_HELD"]);
        let uncommitted = picks.rendered("guard::stop_hook_reason", &["STOP_HOOK_UNCOMMITTED"]);
        let filled = |group: &str, refusals: &str| {
            fill(
                group,
                &[
                    ("refusals", refusals),
                    ("dir", "/wt"),
                    ("status", "On branch main"),
                    ("branch", "rigger/u/u"),
                ],
            )
        };
        // Each row: the case, the template, the refusals, the tree, its status and its branch,
        // and the render expected.
        type Row<'a> = (&'a str, &'a str, &'a [&'a str], [&'a str; 3], String);
        let rows: [Row; 4] = [
            (
                "a checkpoint over the slots' own names",
                STOP_HOOK_HELD,
                &["{refusals}"],
                ["{dir}", "{status}", "{branch}"],
                held.clone(),
            ),
            (
                "a checkpoint's two refusals",
                STOP_HOOK_HELD,
                &["a merge is in progress", "refusing to commit"],
                ["/wt", "On branch main", "rigger/u/u"],
                filled(&held, "a merge is in progress\nrefusing to commit"),
            ),
            (
                "own commits over the slots' own names",
                STOP_HOOK_UNCOMMITTED,
                &["{refusals}"],
                ["{dir}", "{status}", ""],
                uncommitted.clone(),
            ),
            (
                "own commits' two refusals",
                STOP_HOOK_UNCOMMITTED,
                &[
                    "/wt holds work in specs/ that no commit records",
                    "/wt also holds work outside specs/ that no commit records",
                ],
                ["/wt", "On branch main", ""],
                filled(
                    &uncommitted,
                    "/wt holds work in specs/ that no commit records\n/wt also holds work \
                     outside specs/ that no commit records",
                ),
            ),
        ];
        for (case, template, refusals, [dir, status, branch], expected) in rows {
            let refusals: Vec<String> = refusals.iter().map(|r| r.to_string()).collect();
            let render = stop_hook_reason(template, &refusals, dir, status, branch);
            assert_renders(case, &render, &expected);
        }
    }

    /// `rigger hook stop` takes `--spawn` and `--dir`, each with a non-empty value, and exactly
    /// one duty, `--branch` with a non-empty value or `--own-commits` with the producer's output,
    /// in any order; anything else is an error the verb answers by allowing the stop.
    #[test]
    fn rigger_hook_stop_reads_its_spawn_its_tree_and_one_duty() {
        let check = StopCheck {
            spawn: "u/implementer#0".to_string(),
            dir: "/wt".to_string(),
            duty: TreeDuty::Checkpoint {
                branch: "rigger/u/u".to_string(),
            },
        };
        let producer = StopCheck {
            spawn: "plan/implementer#0".to_string(),
            dir: "/wt".to_string(),
            duty: TreeDuty::OwnCommits {
                output: "requirements/".to_string(),
            },
        };
        let rows: [(&str, &[&str], Result<&StopCheck, &str>); 11] = [
            (
                "a branch",
                &[
                    "--spawn",
                    "u/implementer#0",
                    "--dir",
                    "/wt",
                    "--branch",
                    "rigger/u/u",
                ],
                Ok(&check),
            ),
            (
                "another order",
                &[
                    "--branch",
                    "rigger/u/u",
                    "--dir",
                    "/wt",
                    "--spawn",
                    "u/implementer#0",
                ],
                Ok(&check),
            ),
            (
                "own commits",
                &[
                    "--own-commits",
                    "requirements/",
                    "--spawn",
                    "plan/implementer#0",
                    "--dir",
                    "/wt",
                ],
                Ok(&producer),
            ),
            (
                "own commits naming no output",
                &[
                    "--spawn",
                    "plan/implementer#0",
                    "--dir",
                    "/wt",
                    "--own-commits",
                ],
                Err("--own-commits expects a non-empty value"),
            ),
            (
                "own commits naming an empty output",
                &[
                    "--spawn",
                    "plan/implementer#0",
                    "--own-commits",
                    " ",
                    "--dir",
                    "/wt",
                ],
                Err("--own-commits expects a non-empty value"),
            ),
            (
                "no duty",
                &["--spawn", "u/implementer#0", "--dir", "/wt"],
                Err(STOP_ARGS_REQUIRED),
            ),
            (
                "two duties",
                &[
                    "--spawn",
                    "u/implementer#0",
                    "--dir",
                    "/wt",
                    "--branch",
                    "rigger/u/u",
                    "--own-commits",
                    "specs/",
                ],
                Err(STOP_ARGS_REQUIRED),
            ),
            (
                "a missing dir",
                &["--spawn", "plan/implementer#0", "--own-commits", "specs/"],
                Err(STOP_ARGS_REQUIRED),
            ),
            (
                "an empty dir",
                &[
                    "--spawn",
                    "u/implementer#0",
                    "--dir",
                    " ",
                    "--branch",
                    "rigger/u/u",
                ],
                Err("--dir expects a non-empty value"),
            ),
            (
                "a dangling spawn",
                &["--dir", "/wt", "--branch", "rigger/u/u", "--spawn"],
                Err("--spawn expects a non-empty value"),
            ),
            (
                "an unknown argument",
                &["--class", "x"],
                Err("unknown argument \"--class\""),
            ),
        ];
        for (case, args, expected) in rows {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            let parsed = parse_hook_stop_args(&args).map_err(|e| e.to_string());
            match expected {
                Ok(check) => assert_eq!(parsed.as_ref(), Ok(check), "{case}"),
                Err(message) => assert_eq!(parsed, Err(message.to_string()), "{case}"),
            }
        }
    }

    /// A hook handed no run names it by the latest `RunStarted` alone: over a log holding a superseded
    /// run, the knowledge carried out of it and the current run's own events, it reads that one
    /// event, asserted through the counting store double, since the stop hook runs at every stop
    /// of every writer under a timeout. With no run started it names none. A hook handed its run
    /// names that one, whatever run is the newest, and reads nothing.
    #[test]
    fn a_hook_reads_the_current_run_id_alone() {
        use crate::test_support::{ev, run_started, ReadCountingStore};

        let rows: [(&str, Vec<Event>, &str, usize); 2] = [
            (
                "a run after a superseded one",
                vec![
                    run_started("run-a", &["a prior campaign"]),
                    ev(
                        "DecisionMade",
                        r#"{"id":"d-a","summary":"chose a","governs":["a.rs"]}"#,
                    ),
                    ev("RunNote", "{}"),
                    run_started("run-b", &["this campaign"]),
                    ev("UnitStarted", r#"{"id":"ub","unit":"ub","agent":"impl"}"#),
                    ev("RunNote", "{}"),
                ],
                "run-b",
                1,
            ),
            ("no run started", Vec::new(), "", 0),
        ];
        for (case, seeded, run_id, materialized) in rows {
            let inner = Store::open(":memory:").unwrap();
            if !seeded.is_empty() {
                inner
                    .append(conductor::STREAM, ExpectedRevision::Any, &seeded)
                    .unwrap();
            }
            let store = ReadCountingStore::new(&inner);
            let of_no_run = Stamp::of_clone("/work/a", "host-a", None);
            for handed in [None, Some(&of_no_run)] {
                assert_eq!(session_run_id(handed, &store).unwrap(), run_id, "{case}");
            }
            assert_eq!(
                store.materialized(),
                2 * materialized,
                "{case}: {:?}",
                store.reads()
            );
            let store = ReadCountingStore::new(&inner);
            let handed = of_no_run.of_run("run-a", &[]);
            assert_eq!(session_run_id(Some(&handed), &store).unwrap(), "run-a");
            assert_eq!(store.materialized(), 0, "{case}: {:?}", store.reads());
        }
    }
}
