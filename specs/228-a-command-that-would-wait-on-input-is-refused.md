# 228: A command that would wait on input is refused

## Goal

An agent's shell command is run by its host with an input that stays open and never delivers
anything. A command that reads that input waits until the tool's time limit ends it: the edit or
test written after it on the same line never starts, and the agent finds out minutes later. In
275 agent sessions of one day there were seven such commands among 3,848, costing 3,240 seconds
of waiting and 1,175 more in loops that polled for the output of a command that never ran. All
seven had one shape, `cat > /dev/null; python3 - <<'E' ... E`: a `cat` with nothing to read,
written before a here-document that feeds the next command. The command hook refuses that shape
before it runs, so the agent learns at once and writes the command again without it.

## What exists today

- The hook an agent's host calls before each `Bash` or `Grep` tool call is `rigger grep-guard`
  (`cmd_grep_guard`, `src/cli/guard.rs`). Its decision is the pure function
  `grep_guard_decision`, which splits the command line as a shell does (`shell_words`) and denies
  a search for a name with `GREP_GUARD_MESSAGE` (`src/prompt_surface.rs`). It refuses nothing
  else.
- The hook is installed where the workflow declares `defaults.grep_guard`, by
  `install_grep_guard` for the operator's sessions and through `resolve_spawn_host` for each
  spawn (`crates/rigger-driver/src/hooks.rs`).
- Nothing gives an agent's command an input that is closed: the host owns it.

## Constraints

- The refusal is a second reason `grep_guard_decision` denies a `Bash` command, in force
  wherever that hook is installed. No hook is added, none is renamed, and `defaults.grep_guard`
  keeps its meaning.
- Refused: a `cat` that names no file and is given no input, where input is a pipe into it, a
  `<` redirection, a here-document or a here-string of its own. A `cat` whose only operand is
  `-` names no file. Options and redirections of its output do not count as a file.
- Everything else passes, a `cat` whose operand the hook cannot read as text among them (a
  variable, a substitution, a glob): the hook refuses only what it is sure waits.
- The refusal says, in one or two plain sentences, that the command's input never ends, which
  word waits on it, and that the command should be written again without it or with a file. It
  is a registered prompt text like the hook's other one, and names no language or tool but
  `cat`.
- The `# --literal` comment does not let it through: that comment answers the name-search
  refusal alone.
- A command the hook cannot parse passes, as it does today.
- Other commands that read their input when given nothing (`read`, `wc`, `sort` and the like)
  are left alone: none was seen to hang a session.
- The mechanism is the builder's.

## Done when

- [ ] `grep_guard_decision` denies a `Bash` command in which a `cat` names no file and is given
  no input, with the registered refusal text, and allows every command where the `cat` names a
  file, is fed by a pipe, a redirection, a here-document or a here-string, or has an operand the
  hook cannot read as text. A table of command lines proves each row, the seven-times-seen
  `cat > /dev/null; python3 - <<'E'` shape and a `cat` fed by its own here-document among them,
  and one test drives `rigger grep-guard` with a hook payload to prove the denial reaches the
  host.

## Out

- Closing the input of every command an agent runs: the host owns it, and rewriting a command
  in a hook races any other hook that rewrites it.
- Installing this refusal where `defaults.grep_guard` is off.
