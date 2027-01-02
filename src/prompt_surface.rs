//! The binary crate's prompt texts (spec 121, criterion 16), each one `pub const` whose doc
//! comment opens with its class: `rigger grep-guard`'s two deny reasons, `rigger guard-write`'s deny
//! reason and the stderr texts of its exit-2 refusals, `rigger prime`'s fixed texts, its count of
//! the open obligations and its seat lines among them, and `rigger owed`'s fixed lines: what it
//! prints with nothing owed, which prime's count prints too, and its age bound line. The
//! renderers in `src/cli` format from these through `fill` wherever a const carries a `{slot}`.
//! [`all_groups`] is the one enumeration of every crate's registry groups. The registry types
//! and `fill` are `rigger_domain::prompt_surface`'s. The consts and this crate's own groups are
//! pure and compile in every lane; the outer crates' groups carry the lib's store predicate.

use rigger_domain::prompt_surface::Group;

/// CONTRACT: the graph-first lookup hook's stated bounce message, whose `# --literal` marker the
/// guard parses: first the combined lookup, which answers a name, path or word from the graph,
/// the caller's tree and the project's prose in one call, then the graph calls that answer the
/// narrower name lookups (who calls a name, where a name is defined), with a `<name>` placeholder
/// so it names no language, then the guard's rule and its escape hatch. The hatch is named in the
/// one spelling that survives a sibling PreToolUse hook's rewrite: `--literal` inside a trailing
/// shell comment, which the shell discards before the command runs
/// (lesson-u101c2r3-grep-guard-literal-not-stripped).
pub const GREP_GUARD_MESSAGE: &str =
    "A name lookup is a graph call: rigger_graph `lookup` <term>... \
     answers a name, path or word from the graph, your working tree and the project's prose in one \
     call; who calls <name> is rigger_graph `around` <name>, and where <name> is defined is \
     rigger_graph `show` <name>. A grep, or a sed or awk pattern search, is for literal text - end \
     the command with a `# --literal` comment to proceed";

/// FRAMING: `rigger grep-guard`'s refusal of a `Bash` command holding a `cat` that names no file and
/// is given no input. It says the input can stay open, never that it does, which is the host's to
/// decide.
pub const GREP_GUARD_CAT_WAITS: &str = "The `cat` in this command names no file and is given no \
     input, so it would read the session's own input, which can stay open until the tool's time \
     limit. Write the command again without that `cat`, or name the file it is to read.";

/// FRAMING: `rigger guard-write`'s deny reason, naming in `{root}` the first root the write falls
/// outside of, on every denial, the unreadable-target one included.
pub const GUARD_WRITE_DENY: &str = "write target is outside the allowed root: {root}";

/// FRAMING: the prefix of every exit-2 stderr text of `rigger guard-write`.
pub const GUARD_WRITE_STDERR_PREFIX: &str = "rigger guard-write: ";

/// FRAMING: the refusal of a `--root` with no directory after it.
pub const GUARD_WRITE_ROOT_MISSING: &str =
    "guard-write: --root expects a directory: rigger guard-write --root <dir>...";

/// FRAMING: the refusal of an empty `--root` directory.
pub const GUARD_WRITE_ROOT_EMPTY: &str = "guard-write: --root expects a non-empty directory";

/// FRAMING: the refusal of a relative `--root` directory, quoted in `{dir}` as its `Debug` form
/// escapes it.
pub const GUARD_WRITE_ROOT_RELATIVE: &str =
    "guard-write: --root expects an absolute directory, got \"{dir}\"";

/// FRAMING: the refusal of an argument other than `--root`, quoted in `{arg}` as its `Debug` form
/// escapes it.
pub const GUARD_WRITE_UNKNOWN_ARG: &str =
    "guard-write: unknown argument \"{arg}\": rigger guard-write --root <dir>...";

/// FRAMING: the refusal of an invocation that names no `--root`.
pub const GUARD_WRITE_NO_ROOT: &str = "guard-write: at least one --root is required";

/// FRAMING: the refusal when the PreToolUse payload cannot be read from stdin, the read's
/// `{error}` after it.
pub const GUARD_WRITE_PAYLOAD_UNREADABLE: &str =
    "failed to read the PreToolUse payload from stdin: {error}";

/// FRAMING: `rigger hook stop`'s reason for holding a writing session from stopping, handed to
/// the session as the reason to continue: in `{refusals}` why the conductor's next step on the
/// session's tree at `{dir}` would be refused, one line each, then in `{status}` git's own account
/// of that tree, and last the one sentence of what must be true before the session stops, the
/// branch the tree is committed onto in `{branch}`. It says how to fix nothing beyond that.
pub const STOP_HOOK_HELD: &str = "This session cannot end yet. Once it ends, the conductor \
     commits the tree at {dir} onto the branch {branch}, and that step would be refused:\n\
     {refusals}\n\n\
     git status in {dir} reads:\n\
     {status}\n\n\
     Before this session stops, HEAD must be on the branch {branch}, no merge, cherry-pick, revert \
     or rebase may be in progress there, and no file the commit would carry may hold \
     conflict-marker lines its committed text does not already hold (a start, a separator and an \
     end line in that order, or, in a file git tracks, a start or end line in no such set); then \
     end as your task asks.";

/// FRAMING: `rigger hook stop`'s reason for holding a producer's session from stopping, handed to
/// the session as the reason to continue: in `{refusals}` the line saying the session's tree at
/// `{dir}` holds work in the stage's output that no commit records, which the conductor never
/// lands, to commit, and beside it any line naming work outside that output, which never lands,
/// to leave out of the commit and which may be taken out of the tree; then in `{status}` git's own
/// account of that tree, and last the one sentence of what must be true before the session stops.
pub const STOP_HOOK_UNCOMMITTED: &str = "This session cannot end yet. Once it ends, the \
     conductor lands only the commits this session made in {dir}, and work of the stage's output \
     there is in no commit:\n\
     {refusals}\n\n\
     git status in {dir} reads:\n\
     {status}\n\n\
     Before this session stops, commit the work in the stage's output at {dir}; work outside that \
     output never lands, so leave it out of the commit - it may be taken out of the tree; then end \
     as your task asks.";

/// FRAMING: `rigger hook tell`'s refusal of a call whose words are longer than the host adds whole
/// beside a result: the words in `{words}`, and that the call is only to be made again.
pub const TELL_HOOK_REFUSAL: &str = "This call was not run, only because the words below are too \
     long to come beside its result. Read them, then make the call again.\n\n{words}";

/// FRAMING: what `rigger hook tell` adds beside a [`TELL_HOOK_REFUSAL`], since the session is shown one
/// refusal of a call and another hook's may be it: whose words they are in `{said}`
/// ([`TELL_HOOK_OPERATOR`], [`TELL_HOOK_MESSAGES`] or [`TELL_HOOK_OPERATOR_AND_MESSAGES`] in a run's
/// session, and [`TELL_HOOK_ORCHESTRATORS`], [`TELL_HOOK_OWNER`] or
/// [`TELL_HOOK_OWNER_AND_ORCHESTRATORS`] in an orchestrator's own), the ids of the records it tells in
/// `{ids}` and how to read each.
pub const TELL_HOOK_REFUSED: &str = "rigger refused this call to give you what {said}: {ids}. If the refusal you see does not hold it, read each \
     id with the rigger_graph tool's `show`. Then make the call again.";

/// FRAMING: the `{said}` of [`TELL_HOOK_REFUSED`] in a run's session told what the operator recorded alone.
pub const TELL_HOOK_OPERATOR: &str = "the operator has recorded since your session began";

/// FRAMING: the `{said}` of [`TELL_HOOK_REFUSED`] in a run's session given what others said and decided alone
/// (spec 225).
pub const TELL_HOOK_MESSAGES: &str =
    "others have said or decided since your session began about files your piece names";

/// FRAMING: the `{said}` of [`TELL_HOOK_REFUSED`] in a run's session told both.
pub const TELL_HOOK_OPERATOR_AND_MESSAGES: &str =
    "the operator has recorded, and others have said or decided about files your piece names, since your session began";

/// FRAMING: the `{said}` of [`TELL_HOOK_REFUSED`] in an orchestrator's own session (spec 216), where none
/// of the messages is the owner's word.
pub const TELL_HOOK_ORCHESTRATORS: &str = "other orchestrators, or agents of runs, have said";

/// FRAMING: the `{said}` of [`TELL_HOOK_REFUSED`] where each message is the owner's word (spec 227).
pub const TELL_HOOK_OWNER: &str = "the owner himself has said";

/// FRAMING: the `{said}` of [`TELL_HOOK_REFUSED`] where only some of the messages are the owner's word.
pub const TELL_HOOK_OWNER_AND_ORCHESTRATORS: &str =
    "the owner himself and other orchestrators, or agents of runs, have said";

/// FRAMING: the instructions-in-force line after the domain's `INSTRUCTIONS_HEADING`: the
/// built-ins in force in `{builtin}`, and in `{extra}` the operator file count
/// ([`PRIME_OPERATOR_FILES`]) when an operator file is in force.
pub const PRIME_IN_FORCE: &str = " in force: {builtin}{extra} - see rigger instructions";

/// FRAMING: the `{extra}` of [`PRIME_IN_FORCE`] and of [`PRIME_SEAT_IN_FORCE`], the count of
/// operator files in `{operator}`.
pub const PRIME_OPERATOR_FILES: &str = " (+{operator} operator files)";

/// FRAMING: the seat's in-force line `rigger prime` prints outside a run (spec 144): the seat's
/// built-in in `{builtin}` (`seat`, `seat (replaced)` or `none`), and in `{extra}` the count of the
/// other seat files ([`PRIME_OPERATOR_FILES`]) when one is in force.
pub const PRIME_SEAT_IN_FORCE: &str = "# Rigger seat in force: {builtin}{extra}";

/// FRAMING: the line `rigger prime` prints in place of the seat outside a run when the seat
/// directory or a seat file cannot be read (spec 144), the read's error in `{error}`.
pub const PRIME_SEAT_UNREADABLE: &str = "# Rigger seat unreadable: {error}";

/// FRAMING: the decisions line of a project with no store.
pub const PRIME_NO_STORE: &str = "# Rigger: no decisions recorded yet (run `rigger run` to start).";

/// FRAMING: the header of the recent decisions a project's store holds.
pub const PRIME_DECISIONS_HEADER: &str = "# Rigger: recent decisions";

/// FRAMING: the line under the decisions header when no decision shows.
pub const PRIME_NONE_YET: &str = "(none yet)";

/// FRAMING: `rigger prime`'s first line outside a run with an obligation or a question open: the
/// obligations' count in `{n}`, in `{overdue}` [`PRIME_OBLIGATIONS_OVERDUE`] when an age bound is
/// declared, else nothing, and in `{questions}` [`PRIME_QUESTIONS`] when a question is open, else
/// nothing.
pub const PRIME_OBLIGATIONS: &str =
    "open obligations: {n}{overdue}{questions} - rigger owed lists them";

/// FRAMING: the `{overdue}` of [`PRIME_OBLIGATIONS`] with an age bound declared, the count of the
/// open obligations older than it in `{k}`.
pub const PRIME_OBLIGATIONS_OVERDUE: &str = " ({k} overdue)";

/// FRAMING: the `{questions}` of [`PRIME_OBLIGATIONS`] with a question about a spec open (spec
/// 201), their count in `{q}`.
pub const PRIME_QUESTIONS: &str = ", open questions: {q}";

/// FRAMING: what `rigger owed` prints, and `rigger prime` prints first outside a run, when no
/// obligation and no question is open or no store exists.
pub const NOTHING_OWED: &str = "nothing owed";

/// FRAMING: the bound line of `rigger owed` and of the console's list of what is owed, with an age
/// bound declared, in whole seconds in `{bound}`.
pub const OWED_BOUND: &str = "an obligation older than {bound}s is overdue \
     (defaults.obligation_age_bound in .rigger/workflow.yml)";

/// FRAMING: that bound line with no age bound declared.
pub const OWED_NO_BOUND: &str = "no obligation age bound declared \
     (defaults.obligation_age_bound in .rigger/workflow.yml): nothing is marked overdue";

/// FRAMING: that bound line over a workflow store resolution reads and its defaults
/// read refuses, naming that read's error in `{error}`; the obligations print as with no bound.
pub const OWED_BOUND_UNREADABLE: &str =
    "the obligation age bound could not be read from .rigger/workflow.yml: {error}";

/// This crate's groups by surface, each named by its renderer and in render order: the
/// discipline docs' grep-guard message, `rigger grep-guard`'s deny reasons (that message, or that a
/// `cat` has nothing to read), `rigger guard-write`'s deny reason and its
/// exit-2 prefix and refusals, `rigger hook stop`'s reason, `rigger hook tell`'s refusal and the note
/// beside it with whose words it gives, `rigger prime`'s fixed texts, its
/// count line ([`PRIME_OBLIGATIONS`] with the slot-filling [`PRIME_OBLIGATIONS_OVERDUE`] and
/// [`PRIME_QUESTIONS`], or [`NOTHING_OWED`]) ahead of its in-force line, the slot-filling
/// [`PRIME_OPERATOR_FILES`] included, its seat line after it ([`PRIME_SEAT_IN_FORCE`] or
/// [`PRIME_SEAT_UNREADABLE`]), and `rigger owed`'s [`NOTHING_OWED`] and its three bound lines.
pub fn prompt_groups() -> &'static [Group] {
    rigger_domain::prompt_groups![
        "cli::docs_context" => [GREP_GUARD_MESSAGE],
        "guard::grep_guard_decision" => [GREP_GUARD_MESSAGE, GREP_GUARD_CAT_WAITS],
        "guard::guard_write_deny_outside_first_root" => [GUARD_WRITE_DENY],
        "guard::cmd_guard_write" => [
            GUARD_WRITE_STDERR_PREFIX,
            GUARD_WRITE_ROOT_MISSING,
            GUARD_WRITE_ROOT_EMPTY,
            GUARD_WRITE_ROOT_RELATIVE,
            GUARD_WRITE_UNKNOWN_ARG,
            GUARD_WRITE_NO_ROOT,
            GUARD_WRITE_PAYLOAD_UNREADABLE,
        ],
        "guard::stop_hook_reason" => [STOP_HOOK_HELD, STOP_HOOK_UNCOMMITTED],
        "guard::tell_output" => [
            TELL_HOOK_REFUSAL,
            TELL_HOOK_REFUSED,
            TELL_HOOK_OPERATOR,
            TELL_HOOK_MESSAGES,
            TELL_HOOK_OPERATOR_AND_MESSAGES,
            TELL_HOOK_ORCHESTRATORS,
            TELL_HOOK_OWNER,
            TELL_HOOK_OWNER_AND_ORCHESTRATORS,
        ],
        "prime::cmd_prime" => [
            PRIME_OBLIGATIONS,
            PRIME_OBLIGATIONS_OVERDUE,
            PRIME_QUESTIONS,
            NOTHING_OWED,
            PRIME_IN_FORCE,
            PRIME_OPERATOR_FILES,
            PRIME_SEAT_IN_FORCE,
            PRIME_SEAT_UNREADABLE,
            PRIME_NO_STORE,
            PRIME_DECISIONS_HEADER,
            PRIME_NONE_YET,
        ],
        "observe::cmd_owed" => [NOTHING_OWED, OWED_BOUND, OWED_NO_BOUND, OWED_BOUND_UNREADABLE],
    ]
}

/// Every crate's registry groups, the one enumeration: the domain's, the conductor's, the
/// driver's, the dash's, then this crate's, each list in its own order. The outer crates' lists
/// carry the lib's store predicate, so the `core` lane holds the domain's and this crate's alone.
pub fn all_groups() -> Vec<&'static Group> {
    [
        rigger_domain::prompt_surface::prompt_groups(),
        #[cfg(any(feature = "store", not(feature = "core")))]
        rigger_conductor::prompt_surface::prompt_groups(),
        #[cfg(any(feature = "store", not(feature = "core")))]
        rigger_agent_host::prompt_surface::prompt_groups(),
        #[cfg(any(feature = "store", not(feature = "core")))]
        rigger_servers::prompt_surface::prompt_groups(),
        prompt_groups(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod tests {
    use super::*;

    /// `all_groups()` holds every crate's `prompt_groups()`, each group once, in the order
    /// domain, conductor, driver, dash, then this crate's.
    #[test]
    fn all_groups_holds_every_crate_s_groups_in_crate_order() {
        let crate_lists = [
            rigger_domain::prompt_surface::prompt_groups(),
            rigger_conductor::prompt_surface::prompt_groups(),
            rigger_agent_host::prompt_surface::prompt_groups(),
            rigger_servers::prompt_surface::prompt_groups(),
            prompt_groups(),
        ];
        let expected: Vec<(&str, &str, &str)> = crate_lists
            .iter()
            .flat_map(|groups| groups.iter())
            .map(|g| (g.surface, g.name, g.text))
            .collect();
        let held: Vec<(&str, &str, &str)> = all_groups()
            .iter()
            .map(|g| (g.surface, g.name, g.text))
            .collect();
        assert_eq!(
            held, expected,
            "all_groups() is the five crates' groups in crate order"
        );
    }
}
