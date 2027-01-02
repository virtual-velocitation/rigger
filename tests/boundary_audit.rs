//! THE BOUNDARY GATE: Clean Architecture made mechanical over the whole workspace. Every crate
//! sits in one ring of the workspace plan (entities and interfaces innermost, the composition root
//! outermost) and four rules hold on the checked-out tree:
//!
//! 1. DEPENDENCY DIRECTION. A crate's `[dependencies]` / `[build-dependencies]` (including
//!    target-specific tables) name only workspace crates in its own ring or an inner one, the
//!    domain's none at all, and an external crate that reaches an OS facility or parses source
//!    only where [`SOLE_HOLDERS`] lists the crate that holds it. Dev
//!    dependencies are exempt: a test is its own composition root, the same reason test code
//!    may construct adapters below.
//! 2. ADAPTERS ARE WIRED ONLY IN THE COMPOSITION ROOT. An adapter constructor (a store opener,
//!    a graph opener, an agent driver) is named in production code only inside the composition
//!    root or inside that adapter's own files. Anything else reaches past an interface. Beside it,
//!    THE APPENDER AUDIT lists, as `file:item`, every production call to an appender the audit
//!    names whose arguments name the project stream's constant, and every production call to a
//!    graph opener the audit names: a new site fails the suite until it is listed, and a listed
//!    site that vanished fails it until it is deleted. An appender that holds the stream by
//!    reference is reached through its graph open instead: the MCP server's emit
//!    (`crates/rigger-servers/src/mcpserver.rs:449`), handed `conductor::STREAM` at
//!    `src/cli/dashboard.rs:852`, is reached through `cmd_mcp`'s graph open. THE SPAWN AUDIT
//!    lists, the same way, every production `Command::new`, which only the base constructor
//!    calls, and THE SCRATCH-ROOT AUDIT lists every site under `crates/rigger-conductor/src`
//!    whose code names `scratch_root_from_env` or `scratch_root_of` (a call, a value or a `use`),
//!    which only their home in `conductor/build_env.rs` holds. THE RUN-BRANCH NAMING AUDIT lists
//!    every site under `src/` whose code names `RUN_BRANCH` (an identifier, its definition
//!    included, or a string literal holding `{RUN_BRANCH`), which only its definition,
//!    `run_branch_at`, the start's refusal while the shared branch still exists and any caller
//!    still handing it to a reader hold.
//!    Beside them, NO INNER RING REACHES OUTSIDE ITSELF: the domain's production code names no
//!    `std::fs`, and the conductor's neither the environment, a process nor the network.
//! 3. THE PRINCIPLE LINTS CARRY NO EXEMPTION. Every workspace crate inherits the root manifest's
//!    lints, and no item opts out of one it denies.
//! 4. THE CORE NAMES NO GATE. A gate is a command a project's workflow wires into a stage, so no
//!    file under `src/` or `crates/` names the one gate the core once knew, or its tool.
//!
//! Rules 1 and 2 each carry an allowlist of today's offenders that may only shrink: an entry that no
//! longer matches an offender fails the suite until it is deleted, so the list is the follow-up
//! work queue and never outlives the work. The appender audit's two lists, the spawn audit's list,
//! the scratch-root audit's two lists and the run-branch naming audit's list are no offender
//! queue: each is the whole set of its family's sites, compared both ways.

mod common;
use common::repo::{
    collect_rs_files, files_under, production_part, production_sources, repo_root,
    rs_sources_under, table_lines,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[path = "common/source_audit.rs"]
mod source_audit;
use source_audit::{
    assert_real_tree_clean, called_at, cfg_test_ranges, close_of, enclosing_fn_line, fn_sig_lines,
    gate_name_in, holds_whole_word, imported_names, in_ranges, is_definition_site,
    qualifier_before, ref_punct, ref_token, tokenize, write_file, Finding, RawKind, RawTok,
    GATE_WORD,
};

// ---------------------------------------------------------------------------------------------
// Rule 1: dependency direction
// ---------------------------------------------------------------------------------------------

/// The ring of every workspace crate, innermost first: 1 entities, use-case rules and interfaces;
/// 2 application; 3 adapters; 4 delivery; 5 the composition root. A crate may depend only on
/// crates whose ring is less than or equal to its own.
const RINGS: &[(&str, u8)] = &[
    ("rigger-domain", 1),
    ("rigger-interfaces", 1),
    ("rigger-conductor", 2),
    ("rigger-persistence", 3),
    ("rigger-graph", 3),
    ("rigger-store-segments", 3),
    ("rigger-graph-mmap", 3),
    ("rigger-agent-host", 3),
    ("rigger-worktree", 3),
    ("rigger-os", 3),
    ("rigger-gates", 3),
    ("rigger-grounder", 3),
    ("rigger-code-store", 3),
    ("rigger-config", 3),
    ("rigger-servers", 4),
    ("rigger-console", 4),
    ("rigger-console-wasm", 4),
    ("rigger", 5),
];

/// Outward edges that exist today, `(from, to)`, each deleted by the extraction commit named
/// beside it.
const EDGE_ALLOWLIST: &[(&str, &str)] = &[
    // The conductor still calls these adapters directly; each edge goes when the interface its lesson
    // names is introduced and the composition root injects the adapter.
    ("rigger-conductor", "rigger-persistence"), // lesson-split-conductor-store-sqlite-edge
    ("rigger-conductor", "rigger-os"),          // lesson-split-conductor-process-edge
    ("rigger-conductor", "rigger-worktree"),    // lesson-split-conductor-worktree-git-edge
    ("rigger-conductor", "rigger-gates"),       // lesson-split-conductor-gates-shell-edge
    ("rigger-conductor", "rigger-agent-host"),  // lesson-split-conductor-driver-edge
    ("rigger-conductor", "rigger-grounder"),    // lesson-split-conductor-grounder-edge
    ("rigger-conductor", "rigger-config"),      // lesson-split-conductor-config-files-edge
];

/// One workspace crate: its package name and the workspace crates it depends on (normal and
/// build dependencies only).
struct Member {
    name: String,
    deps: Vec<String>,
}

/// The quoted strings in `text`, in order.
fn quoted(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The package manifest of the crate or workspace at `dir`.
fn manifest_at(dir: &Path) -> PathBuf {
    dir.join("Cargo.toml")
}

/// The member directories `[workspace] members` names under `root`, a trailing `/*` expanded
/// to every child directory holding a `Cargo.toml`.
fn member_dirs(root: &Path) -> Vec<PathBuf> {
    let manifest = common::fixtures::read_text(&manifest_at(root));
    let table = table_lines(&manifest, "workspace").join("\n");
    let Some(start) = table.find("members") else {
        return vec![root.to_path_buf()];
    };
    let list = &table[start..table[start..].find(']').map_or(table.len(), |e| start + e)];
    let mut dirs = Vec::new();
    for member in quoted(list) {
        match member.strip_suffix("/*") {
            Some(parent) => {
                let mut children: Vec<PathBuf> = fs::read_dir(root.join(parent))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| manifest_at(p).is_file())
                    .collect();
                children.sort();
                dirs.extend(children);
            }
            None => dirs.push(root.join(member)),
        }
    }
    dirs
}

/// Whether a manifest table header names a normal or build dependency table (a target-specific
/// one included); dev dependencies are exempt.
fn is_dependency_table(header: &str) -> bool {
    ["dependencies", "build-dependencies"]
        .iter()
        .any(|t| header == *t || header.ends_with(&format!(".{t}")))
}

/// The package name and every dependency key (renames resolved through `package = "..."`) the
/// manifest at `dir` declares in its normal and build dependency tables.
fn read_member(dir: &Path) -> (String, Vec<String>) {
    let manifest = common::fixtures::read_text(&manifest_at(dir));
    let name = table_lines(&manifest, "package")
        .iter()
        .find(|l| l.trim_start().starts_with("name"))
        .and_then(|l| quoted(l).into_iter().next())
        .unwrap_or_else(|| panic!("{}/Cargo.toml names no package", dir.display()));
    let mut deps = Vec::new();
    let mut header = String::new();
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            header = line.trim_matches(|c| c == '[' || c == ']').to_string();
            if let Some(dep) = header.strip_prefix("dependencies.") {
                deps.push(dep.to_string());
            }
            continue;
        }
        if !is_dependency_table(&header) || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().split('.').next().unwrap_or_default().to_string();
        let renamed = value
            .split_once("package")
            .and_then(|(_, rest)| quoted(rest).into_iter().next());
        deps.push(renamed.unwrap_or(key));
    }
    (name, deps)
}

/// Every workspace member under `root`, its dependencies narrowed to workspace crates.
fn workspace(root: &Path) -> Vec<Member> {
    let raw = manifests(root);
    let names: Vec<String> = raw.iter().map(|(n, _)| n.clone()).collect();
    raw.into_iter()
        .map(|(name, deps)| Member {
            name,
            deps: deps.into_iter().filter(|d| names.contains(d)).collect(),
        })
        .collect()
}

/// Every dependency-direction violation in the workspace at `root`, each a sentence naming the
/// fix: an unknown crate (with the line to add to [`RINGS`]), or an outward edge.
fn direction_violations(
    root: &Path,
    rings: &[(&str, u8)],
    allowed: &[(&str, &str)],
) -> Vec<String> {
    let ring: BTreeMap<&str, u8> = rings.iter().copied().collect();
    let mut out = Vec::new();
    for member in workspace(root) {
        let Some(&from) = ring.get(member.name.as_str()) else {
            out.push(format!(
                "crate `{}` has no ring; add `(\"{}\", <ring>),` to RINGS in tests/boundary_audit.rs \
                 per the workspace plan's ring table",
                member.name, member.name
            ));
            continue;
        };
        for dep in &member.deps {
            let to = ring.get(dep.as_str()).copied().unwrap_or(u8::MAX);
            if to > from && !allowed.contains(&(member.name.as_str(), dep.as_str())) {
                out.push(format!(
                    "`{}` (ring {from}) depends on `{dep}` (ring {to}): dependencies point inward \
                     only; move the shared item inward or invert the dependency through an interface",
                    member.name
                ));
            }
        }
    }
    out
}

#[test]
fn every_workspace_crate_depends_only_inward() {
    let violations = direction_violations(&repo_root(), RINGS, EDGE_ALLOWLIST);
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn every_allowlisted_outward_edge_still_exists() {
    let root = repo_root();
    let stale: Vec<String> = EDGE_ALLOWLIST
        .iter()
        .filter(|&&(from, to)| {
            !workspace(&root)
                .iter()
                .any(|m| m.name == from && m.deps.iter().any(|d| d == to))
        })
        .map(|(from, to)| format!("({from:?}, {to:?})"))
        .collect();
    assert!(
        stale.is_empty(),
        "EDGE_ALLOWLIST entries whose edge is gone - delete them: {}",
        stale.join(", ")
    );
}

#[test]
fn an_outward_edge_and_an_unknown_crate_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"rigger\"\n\n[workspace]\nmembers = [\".\", \"crates/*\"]\n",
    );
    write_file(
        root,
        "crates/domain/Cargo.toml",
        "[package]\nname = \"rigger-domain\"\n\n[dependencies]\nserde = \"1\"\n\
         conductor = { path = \"../conductor\", package = \"rigger-conductor\" }\n\n\
         [dev-dependencies]\nrigger = { path = \"../..\" }\n",
    );
    write_file(
        root,
        "crates/conductor/Cargo.toml",
        "[package]\nname = \"rigger-conductor\"\n\n[target.'cfg(unix)'.dependencies]\n\
         rigger-domain = { path = \"../domain\" }\n",
    );
    write_file(
        root,
        "crates/stray/Cargo.toml",
        "[package]\nname = \"rigger-stray\"\n",
    );
    let violations = direction_violations(root, RINGS, &[]);
    assert_eq!(violations.len(), 2, "{violations:#?}");
    assert!(
        violations[0].contains("`rigger-domain` (ring 1) depends on `rigger-conductor` (ring 2)")
    );
    assert!(violations[1].contains("add `(\"rigger-stray\", <ring>),` to RINGS"));
    assert!(direction_violations(root, RINGS, &[("rigger-domain", "rigger-conductor")]).len() == 1);
}

/// External crates only the listed workspace crates may depend on, `(crates, holders)`: what reaches
/// past the process (an OS facility, a store engine, a parser) is one adapter's own, behind the
/// interface that adapter implements.
const SOLE_HOLDERS: &[(&[&str], &[&str])] = &[
    (&["libc", "rustix", "windows-sys", "zbus"], &["rigger-os"]),
    (&["kurrentdb"], &["rigger-persistence"]),
    (&["rusqlite"], &["rigger-graph", "rigger-persistence"]),
    (
        &[
            "fst",
            "grep-matcher",
            "grep-regex",
            "grep-searcher",
            "tantivy",
            "tree-sitter",
            "tree-sitter-c-sharp",
            "tree-sitter-go",
            "tree-sitter-javascript",
            "tree-sitter-python",
            "tree-sitter-rust",
            "tree-sitter-typescript",
        ],
        &["rigger-grounder"],
    ),
];

/// Every dependency `members` (as [`read_member`] reads each) declare on an external crate another
/// crate alone holds, and every workspace crate the domain depends on, each a sentence.
fn held_dependency_violations(
    members: &[(String, Vec<String>)],
    holders: &[(&[&str], &[&str])],
) -> Vec<String> {
    let mut out = Vec::new();
    for (name, deps) in members {
        for dep in deps {
            if name == "rigger-domain" && members.iter().any(|(member, _)| member == dep) {
                out.push(format!(
                    "`{name}` depends on `{dep}`: the domain depends on no workspace crate"
                ));
            }
            let held = holders
                .iter()
                .find(|(crates, _)| crates.contains(&dep.as_str()));
            if let Some((_, by)) = held.filter(|(_, by)| !by.contains(&name.as_str())) {
                out.push(format!(
                    "`{name}` depends on `{dep}`, which only {} may: reach it through that crate's \
                     interface",
                    by.join(", ")
                ));
            }
        }
    }
    out
}

/// Each manifest of `root`'s members, as [`read_member`] reads it.
fn manifests(root: &Path) -> Vec<(String, Vec<String>)> {
    member_dirs(root).iter().map(|d| read_member(d)).collect()
}

#[test]
fn each_outside_facility_is_one_crates_dependency() {
    let violations = held_dependency_violations(&manifests(&repo_root()), SOLE_HOLDERS);
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn a_dependency_another_crate_holds_and_a_domain_edge_are_reported() {
    let member = |name: &str, deps: &[&str]| {
        (
            name.to_string(),
            deps.iter().map(|d| (*d).to_string()).collect(),
        )
    };
    let members = [
        member("rigger-domain", &["serde", "rigger-os"]),
        member("rigger-os", &["libc"]),
        member("rigger-gates", &["libc", "rigger-domain"]),
    ];
    assert_eq!(
        held_dependency_violations(&members, SOLE_HOLDERS),
        [
            "`rigger-domain` depends on `rigger-os`: the domain depends on no workspace crate",
            "`rigger-gates` depends on `libc`, which only rigger-os may: reach it through that \
             crate's interface",
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Rule 1b: domain items still outside the domain crate
// ---------------------------------------------------------------------------------------------

/// Domain-responsibility items still in the root crate, `(file, item, lesson)`: each one's code,
/// or a type it cannot be separated from, reaches for an adapter (the clock, a process, the
/// filesystem, an adapter's type), so it waits for an interface. The lesson records the interface plus the
/// adapter move that lets it join `rigger-domain`.
const DEFERRED_DOMAIN_ITEMS: &[(&str, &str, &str)] = &[
    (
        "crates/rigger-config/src/config.rs",
        "Config",
        "lesson-split-domain-config-validate",
    ),
    (
        "crates/rigger-config/src/config.rs",
        "lint_gating_verdict_lines",
        "lesson-split-domain-config-validate",
    ),
    (
        "crates/rigger-config/src/config.rs",
        "unbounded_wall_clock_advisory",
        "lesson-split-domain-config-validate",
    ),
    (
        "crates/rigger-conductor/src/blast_radius_eval.rs",
        "corpus_gates",
        "lesson-split-domain-blast-radius-eval",
    ),
    (
        "crates/rigger-conductor/src/conductor.rs",
        "validate_acyclic",
        "lesson-split-domain-conductor-error",
    ),
    (
        "crates/rigger-conductor/src/conductor.rs",
        "assert_no_ungated_fanout_unit",
        "lesson-split-domain-conductor-error",
    ),
    (
        "crates/rigger-gates/src/gate.rs",
        "Runner",
        "lesson-split-domain-gate-runner-port",
    ),
];

/// The domain crate's sources.
const DOMAIN_SRC: &str = "crates/rigger-domain/src";

/// Whether `text` declares an item named `item`.
fn declares(text: &str, item: &str) -> bool {
    declares_as(text, "struct|enum|trait|type|fn|const|static|mod", item)
}

/// Whether `text` declares an item named `item` as one of the `|`-separated `kinds`, under any
/// prefix.
fn declares_as(text: &str, kinds: &str, item: &str) -> bool {
    regex::Regex::new(&format!(r"\b({kinds})\s+{item}\b"))
        .unwrap()
        .is_match(text)
}

/// Every [`DEFERRED_DOMAIN_ITEMS`]-shaped entry under `root` that no longer describes a deferred
/// item: its file or item is gone, or the item now lives in one of the `homes` crate sources it
/// waits to join.
fn stale_deferred_items(
    root: &Path,
    homes: &[&str],
    entries: &[(&str, &str, &str)],
) -> Vec<String> {
    let home_text: Vec<(&str, String)> = homes
        .iter()
        .flat_map(|home| {
            let mut files = Vec::new();
            collect_rs_files(&root.join(home), &mut files);
            files
                .into_iter()
                .map(move |p| (*home, fs::read_to_string(p).unwrap_or_default()))
        })
        .collect();
    entries
        .iter()
        .filter_map(|&(file, item, lesson)| {
            let text = fs::read_to_string(root.join(file)).unwrap_or_default();
            if !declares(&text, item) {
                Some(format!(
                    "({file:?}, {item:?}, {lesson:?}): `{item}` is no longer declared in {file}; \
                     delete the entry"
                ))
            } else if let Some((home, _)) = home_text.iter().find(|(_, t)| declares(t, item)) {
                Some(format!(
                    "({file:?}, {item:?}, {lesson:?}): `{item}` is now declared in {home}; \
                     finish the move and delete the entry"
                ))
            } else {
                None
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Rule 1c: inward-dependency violations inside the domain crate
// ---------------------------------------------------------------------------------------------

/// Items placed in `rigger-domain` by their responsibility that still reach for something the
/// domain must not know, `(file, item, what it reaches for, lesson)`. The lesson records the interface
/// that removes the reach; the entry goes when the item stops declaring it at that location.
const DOMAIN_VIOLATIONS: &[(&str, &str, &str, &str)] = &[(
    "crates/rigger-domain/src/eventstore.rs",
    "mint",
    "the clock (SystemTime::now) and entropy (uuid::Uuid::new_v4)",
    "lesson-split-domain-event-mint-clock-id",
)];

/// Every [`DOMAIN_VIOLATIONS`]-shaped entry under `root` whose item is no longer declared in its
/// file, or whose file is outside the `homes` crate sources the list covers.
fn stale_violations(
    root: &Path,
    homes: &[&str],
    entries: &[(&str, &str, &str, &str)],
) -> Vec<String> {
    entries
        .iter()
        .filter_map(|&(file, item, reach, lesson)| {
            let text = fs::read_to_string(root.join(file)).unwrap_or_default();
            if !homes.iter().any(|home| file.starts_with(home)) {
                Some(format!(
                    "({file:?}, {item:?}, {reach:?}, {lesson:?}): {file} is not in {}",
                    homes.join(", ")
                ))
            } else if !declares(&text, item) {
                Some(format!(
                    "({file:?}, {item:?}, {reach:?}, {lesson:?}): `{item}` is no longer declared \
                     in {file}; delete the entry"
                ))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn every_split_allowlist_entry_is_still_live() {
    let root = repo_root();
    let mut stale = stale_deferred_items(&root, &[DOMAIN_SRC], DEFERRED_DOMAIN_ITEMS);
    stale.extend(stale_violations(&root, &[DOMAIN_SRC], DOMAIN_VIOLATIONS));
    stale.extend(stale_deferred_items(
        &root,
        ADAPTER_SRCS,
        DEFERRED_ADAPTER_ITEMS,
    ));
    stale.extend(stale_violations(&root, ADAPTER_SRCS, ADAPTER_VIOLATIONS));
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

#[test]
fn a_domain_allowlist_entry_that_moved_or_vanished_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(
        root,
        "src/ledger.rs",
        "pub struct RunState;\npub fn fold() {}\n",
    );
    write_file(
        root,
        "crates/rigger-domain/src/ledger.rs",
        "pub fn fold() {}\nimpl RunState {\n    fn mint() {}\n}\n",
    );
    let deferred = [
        ("src/ledger.rs", "RunState", "l1"),
        ("src/ledger.rs", "fold", "l2"),
        ("src/ledger.rs", "Gone", "l3"),
    ];
    let stale = stale_deferred_items(root, &[DOMAIN_SRC], &deferred);
    assert_eq!(stale.len(), 2, "{stale:#?}");
    assert!(stale[0].contains("`fold` is now declared in crates/rigger-domain/src"));
    assert!(stale[1].contains("`Gone` is no longer declared in src/ledger.rs"));
    let violations = [
        (
            "crates/rigger-domain/src/ledger.rs",
            "mint",
            "the clock",
            "l4",
        ),
        (
            "crates/rigger-domain/src/ledger.rs",
            "gone",
            "the clock",
            "l5",
        ),
        ("src/ledger.rs", "fold", "the clock", "l6"),
    ];
    let stale = stale_violations(root, &[DOMAIN_SRC], &violations);
    assert_eq!(stale.len(), 2, "{stale:#?}");
    assert!(stale[0].contains("`gone` is no longer declared"));
    assert!(stale[1].contains("is not in crates/rigger-domain/src"));
}

// ---------------------------------------------------------------------------------------------
// The conductor's layout: each leaf region is its own child module
// ---------------------------------------------------------------------------------------------

/// The conductor's source, whose leaf regions [`LEAF_REGIONS`] lists.
const CONDUCTOR_RS: &str = "crates/rigger-conductor/src/conductor.rs";

/// Each leaf region of the conductor that is its own child module, `(module path, names)`: the
/// region's free items and `RunCtx` methods, never a moved type's own methods. A method is left
/// out when a kept conductor.rs item declares the same name.
const LEAF_REGIONS: &[(&str, &[&str])] = &[
    (
        "crates/rigger-conductor/src/conductor/lessons.rs",
        &["emit_lesson", "record_lesson"],
    ),
    (
        "crates/rigger-conductor/src/conductor/attempts.rs",
        &[
            "logged_unit",
            "refold",
            "effective_attempts",
            "logged_prior_failure",
            "recorded_keeps",
            "re_entry_failure",
            "max_retries_for",
            "remediation",
            "charge_failed_attempt",
            "charge_refused_work",
            "kept_at_the_bound",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/build_env.rs",
        &[
            "build_env_of",
            "build_budget_of",
            "reviewer_cache",
            "reviewer_carries_build_cache",
            "shared_build_cache_paths_of",
            "run_base_of",
            "build_env",
            "reviewer_has_build_cache",
            "run_base_env",
            "spawn_env",
            "build_budget",
            "shared_build_cache_paths",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/events.rs",
        &[
            "event_with_meta",
            "emit",
            "append_and_fold",
            "append_and_fold_batch",
            "stamped",
            "emit_with_actor",
            "emit_meta",
            "emit_agent",
            "emit_keyed",
            "emit_keyed_meta",
            "keyed_event",
            "emit_keyed_together",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/faults.rs",
        &[
            "is_parked",
            "is_interrupted",
            "is_store_fault",
            "carries_marker",
            "marked",
            "RefusedRecord",
            "rerun_once_on_refusal",
            "SpawnHalt",
            "spawn_halt",
            "is_parked_or_refused",
            "MISMATCH_MARKER",
            "PLAN_LANDING_MARKER",
            "plan_landing_failed",
            "LAND_REFUSED_MARKER",
            "landing_refused",
            "PROBE_FAULT_MARKER",
            "probe_fault_halt",
            "GIT_STEP_MARKER",
            "git_step",
            "checkout_branch",
            "CONTENT_REFUSAL_MARKER",
            "UNIT_RETRY_MARKER",
            "without_refusal_markers",
            "on_regenerable_paths",
            "refused_unit_work",
            "refusal_text",
            "HALT_MARKERS",
            "without_halt_markers",
            "INFRA_MARKER",
            "infra_fault",
            "keyed_events_lost",
            "SPAWN_CRASH_MARKER",
            "spawn_crash",
            "spawn_failed",
            "spawn_crash_of",
            "infra_crash",
            "STATUS_INFRA_RETRY",
            "STATUS_INFRA_HALT",
            "infra_mark_key",
            "infra_halt",
            "handover_halt",
            "InfraRetries",
            "CAUSE_REJECT",
            "CAUSE_INTEGRATE_CONFLICT",
            "CAUSE_INFRA_SPAWN",
            "CAUSE_INFRA_GATE",
            "CAUSE_INFRA_REVIEW",
            "CAUSE_INFRA_HANDOVER",
            "CAUSE_GIT_REFUSED",
            "CAUSE_UNANSWERED",
            "HANDOVER_LAST_LINE_CHARS",
            "is_infra_cause",
            "review_failure_cause",
            "gate_failure_cause",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/prompt_context.rs",
        &[
            "build_system_prompt",
            "ground_query",
            "implementer_agent",
            "plan_protocol",
            "grounded_blast_radius",
            "grounded_blast_radius_stamped",
            "grounded_blast_radius_at",
            "graph_tiered",
            "grounded_seed",
            "record_blast_radius",
            "build_prompt",
            "build_review_prompt",
            "review_base_prompt",
            "review_gate_evidence",
            "build_prompt_with_failure",
            "seeded_subgraph",
            "review_resume_task",
            "graph_context",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/gates.rs",
        &[
            "GATE_VERB_INFIX",
            "gate_verb_key",
            "reverify_key",
            "canonical_dir",
            "gate_verdict_high_water",
            "attempt_gates_started",
            "emit_gate_skip",
            "emit_gate_verdict",
            "record_gate_verdict",
            "latest_verdict",
            "recorded_verdict",
            "settle_battery",
            "live_unit",
            "answer_gate_request",
            "gate_request",
            "run_gates",
            "run_gates_at",
            // `classify_gate_failure` is left out: conductor.rs keeps a free fn of that name.
            "run_deferred_gates",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/review.rs",
        &[
            "no_verdict_line",
            "select_review_panel",
            "log_review_tier",
            "reviewer_spawn_opts",
            "review_round_start_sha",
            "round_delta",
            "reuse_approve",
            "review_packet",
            "review_unit",
            "split_reject",
            "guard_review_round_tree",
            "guard_review_round_tree_on_tier_err",
            "run_fan_out_review_loop",
            "run_review_agents_concurrently",
            "run_finding_reviewer",
            "run_reviewer",
            "gating_spawn_emitted_approve",
            "review_spawn_errored",
            "reviewer_result_is_degenerate",
            "run_adjudicator",
            "rejects_without_required",
            "CONVERGED",
            "approve_reused",
            "reusable_approve",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/planning.rs",
        &[
            "spec_defect_lesson_key",
            "spec_defect_key",
            "PROPOSAL_CHOOSER",
            "dag_unit_blast_radii",
            "re_plan",
            "re_plan_proposed",
            "run_plan_critique_gate",
            "plan_critique_loop",
            "stopped_on_spec_defect",
            "harvest_proposed",
            "resolve_served_criterion",
            "part_coverage",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/speculation.rs",
        &[
            "lane_refused",
            "remove_lane",
            "speculates",
            "lane_error",
            "speculation_lane_worktree",
            "record_lane_breaks",
            "emit_speculation_winner_status",
            "record_speculation_reject",
            "cancel_speculation_candidates",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/adoption.rs",
        &[
            "quarantine_record_key",
            "agent_isolated",
            "read_lifecycle",
            "land_if_landed",
            "adopt_prior_criterion_branch",
            "resume_phase",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/infra_retry.rs",
        &[
            "retry_infra_failure",
            "integrate_under_infra_retry",
            "emit_infra_mark",
        ],
    ),
];

/// Every way the [`LEAF_REGIONS`]-shaped `regions` under `root` are not child modules of the
/// `conductor` source, in row and name order: a name its module does not declare, a name
/// `conductor` still declares, then a module whose `mod <stem>;` line `conductor` does not hold.
fn misplaced_leaf_items(root: &Path, conductor: &str, regions: &[(&str, &[&str])]) -> Vec<String> {
    let parent = fs::read_to_string(root.join(conductor)).unwrap();
    let mut misplaced = Vec::new();
    for &(module, names) in regions {
        let text = fs::read_to_string(root.join(module)).unwrap_or_default();
        let stem = Path::new(module).file_stem().unwrap().to_str().unwrap();
        for name in names {
            if !declares(&text, name) {
                misplaced.push(format!("{module} does not declare `{name}`"));
            }
            // `declares`'s kinds without `trait` and `mod`: `mod <m>;` names a module, not an item.
            if declares_as(&parent, "fn|const|static|struct|enum|type", name) {
                misplaced.push(format!("{conductor} still declares `{name}`"));
            }
        }
        if !parent.lines().any(|line| line == format!("mod {stem};")) {
            misplaced.push(format!("{conductor} does not hold `mod {stem};`"));
        }
    }
    misplaced
}

#[test]
fn each_leaf_region_of_the_conductor_is_its_own_module() {
    assert_eq!(
        misplaced_leaf_items(&repo_root(), CONDUCTOR_RS, LEAF_REGIONS),
        Vec::<String>::new()
    );
}

#[test]
fn a_leaf_region_outside_its_own_module_is_reported() {
    const PARENT: &str = "crates/x/src/parent.rs";
    const LEAF: &str = "crates/x/src/parent/leaf.rs";
    // (case, parent text, module text or no module file, names, the misplaced lines)
    type Row = (
        &'static str,
        &'static str,
        Option<&'static str>,
        &'static [&'static str],
        &'static [&'static str],
    );
    let rows: &[Row] = &[
        (
            "a region moved whole into its module",
            "mod leaf;\npub use leaf::*;\n",
            Some("pub(super) fn moved() {}\n"),
            &["moved"],
            &[],
        ),
        (
            "an item the parent still declares",
            "mod leaf;\nfn moved() {}\n",
            Some("fn moved() {}\n"),
            &["moved"],
            &["crates/x/src/parent.rs still declares `moved`"],
        ),
        (
            "an item a missing module file does not declare",
            "mod leaf;\n",
            None,
            &["moved"],
            &["crates/x/src/parent/leaf.rs does not declare `moved`"],
        ),
        (
            "a parent without the module's mod line",
            "fn other() {}\n",
            Some("fn moved() {}\n"),
            &["moved"],
            &["crates/x/src/parent.rs does not hold `mod leaf;`"],
        ),
        (
            "an item named as its module is not read from the parent's mod line",
            "mod leaf;\n",
            Some("fn leaf() {}\n"),
            &["leaf"],
            &[],
        ),
        (
            "each miss in name order, the mod line last",
            "fn moved() {}\n",
            Some("fn moved() {}\n"),
            &["kept", "moved"],
            &[
                "crates/x/src/parent/leaf.rs does not declare `kept`",
                "crates/x/src/parent.rs still declares `moved`",
                "crates/x/src/parent.rs does not hold `mod leaf;`",
            ],
        ),
    ];
    for &(case, parent, module, names, expected) in rows {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), PARENT, parent);
        if let Some(module) = module {
            write_file(dir.path(), LEAF, module);
        }
        assert_eq!(
            misplaced_leaf_items(dir.path(), PARENT, &[(LEAF, names)]),
            expected,
            "{case}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Rule 1d: adapter items still outside their adapter crate, or reaching outward inside it
// ---------------------------------------------------------------------------------------------

/// The adapter crates' sources.
const ADAPTER_SRCS: &[&str] = &[
    "crates/rigger-persistence/src",
    "crates/rigger-graph/src",
    "crates/rigger-os/src",
    "crates/rigger-worktree/src",
    "crates/rigger-gates/src",
    "crates/rigger-agent-host/src",
    "crates/rigger-grounder/src",
    "crates/rigger-config/src",
];

/// Items the workspace plan assigns to an adapter crate that still live in the root crate,
/// `(file, item, lesson)`: each one's code names a type from a crate that does not exist yet (the
/// conductor, a driver, the grounder), so it cannot compile in the adapter crate. The lesson
/// records what it reaches for and the extraction that lets it move; the entry goes when the item
/// leaves the file or lands in an adapter crate.
const DEFERRED_ADAPTER_ITEMS: &[(&str, &str, &str)] = &[];

/// Items placed in an adapter crate by their responsibility that still reach outward for
/// something an adapter must not know (the conductor, a driver, the dash, the CLI),
/// `(file, item, what it reaches for, lesson)`. The lesson records the move that removes the
/// reach; the entry goes when the item stops declaring it at that location.
const ADAPTER_VIOLATIONS: &[(&str, &str, &str, &str)] = &[
    (
        "crates/rigger-graph/src/contextgraph/sqlite.rs",
        "a_blast_radius_computed_event_folds_to_nothing_idempotently",
        "metrics' TYPE_BLAST_RADIUS_COMPUTED, named through the conductor, through a \
         dev-dependency on the root crate",
        "lesson-split-graph-sqlite-test-blast-radius-type",
    ),
    (
        "crates/rigger-graph/src/contextgraph/sqlite.rs",
        "consumers_read_the_log_not_the_dropped_machinery_nodes",
        "metrics::project, through a dev-dependency on the root crate",
        "lesson-split-graph-sqlite-test-metrics-project",
    ),
    (
        "crates/rigger-agent-host/src/driver/replay.rs",
        "tests",
        "the conductor's run loop, Deps, park recognition and meta/event keys, the root Config and \
         the gate runner, through a dev-dependency on the root crate",
        "lesson-split-driver-replay-tests-drive-the-conductor",
    ),
    (
        "crates/rigger-agent-host/src/lib.rs",
        "conductor_fixtures",
        "the shared conductor and config fixtures' conductor, Config and gate vocabulary, through a \
         dev-dependency on the root crate",
        "lesson-split-driver-fixtures-name-the-conductor",
    ),
    (
        "crates/rigger-worktree/src/worktree.rs",
        "tests",
        "the conductor's run STREAM and the SQLite store it reads the run log from, through a \
         dev-dependency on the root crate",
        "lesson-split-worktree-git-tests-reach-the-root",
    ),
    (
        "crates/rigger-worktree/src/lib.rs",
        "conductor_fixtures",
        "the shared conductor, config, store and registry fixtures' conductor, Config, gate, \
         ingest and registry vocabulary, through a dev-dependency on the root crate",
        "lesson-split-worktree-git-tests-reach-the-root",
    ),
];

// ---------------------------------------------------------------------------------------------
// Rule 2: adapters are wired only in the composition root
// ---------------------------------------------------------------------------------------------

/// The composition root: the one place production code constructs adapters.
const COMPOSITION_ROOT: &[&str] = &["src/main.rs", "src/cli/"];

/// An adapter family: the constructor shape that builds it, matched where it is called or named
/// as a value for a callee to call, and the files that ARE the adapter (an adapter may use its own
/// constructor internally).
struct Adapter {
    family: &'static str,
    constructor: &'static str,
    home: &'static [&'static str],
}

const ADAPTERS: &[Adapter] = &[
    Adapter {
        family: "sqlite opener",
        constructor: r"\bopen_connection\b",
        home: &["crates/rigger-persistence/", "crates/rigger-graph/"],
    },
    Adapter {
        family: "event store",
        constructor: r"\bStore::open\b",
        home: &["crates/rigger-persistence/"],
    },
    Adapter {
        family: "graph projection",
        constructor: r"\bProjector::open\b",
        home: &["crates/rigger-graph/"],
    },
    Adapter {
        family: "agent driver",
        constructor: r"\b(ReplayDriver::new|Driver::new|Driver::default)\(|\bDriver \{",
        home: &["crates/rigger-agent-host/"],
    },
    Adapter {
        family: "keep-awake",
        constructor: r"\bOsSleepHold\b",
        home: &["crates/rigger-os/"],
    },
];

/// Production adapter construction outside the composition root, `file:item` (`item` is the
/// enclosing function, or `<top level>`) with the adapter family it reaches for. Each entry
/// carries the LessonLearned that records the interface-plus-adapter move that deletes it.
const CONSTRUCTOR_ALLOWLIST: &[(&str, &str)] = &[];

/// The pinned size of [`CONSTRUCTOR_ALLOWLIST`]: it may only fall.
const CONSTRUCTOR_ALLOWLIST_PIN: usize = 0;

/// The name of the function declared on `line` (the identifier after `fn `).
fn fn_name(line: &str) -> String {
    let after = line.split("fn ").nth(1).unwrap_or_default();
    after
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}

/// One production file read for a site scan: its production part (the text before its
/// `mod tests` block), that part's lines, the `#[cfg(test)]` item ranges among them and the
/// lines that declare a function.
struct ProductionFile<'t> {
    part: &'t str,
    lines: Vec<&'t str>,
    tests: Vec<(usize, usize)>,
    sigs: Vec<usize>,
}

impl<'t> ProductionFile<'t> {
    fn read(text: &'t str) -> Self {
        let part = production_part(text);
        let lines: Vec<&str> = part.lines().collect();
        let tests = cfg_test_ranges(&lines);
        let sigs = fn_sig_lines(&lines, &tests);
        Self {
            part,
            lines,
            tests,
            sigs,
        }
    }

    /// Whether 0-based line `at` lies inside a `#[cfg(test)]` item.
    fn in_test(&self, at: usize) -> bool {
        in_ranges(at, &self.tests)
    }

    /// The production part's tokens ([`tokenize`]), so a name spelled in a comment or a string
    /// literal is none, with each token on a `#[cfg(test)]` item's line dropped.
    fn tokens(&self) -> Vec<RawTok> {
        let chars: Vec<char> = self.part.chars().collect();
        tokenize(&chars)
            .into_iter()
            .filter(|tok| !self.in_test(tok.line - 1))
            .collect()
    }

    /// The site of 0-based line `at` in the file at `rel`: `rel:item`, `item` the function
    /// enclosing the line, or `<top level>` when none does.
    fn site(&self, rel: &str, at: usize) -> String {
        let item = enclosing_fn_line(&self.lines, &self.sigs, at)
            .map_or_else(|| "<top level>".to_string(), |s| fn_name(self.lines[s]));
        format!("{rel}:{item}")
    }
}

/// The `file:item` sites ([`ProductionFile::site`]) of `sources`, each a production file's path
/// and text as [`production_sources`] yields them, at each index `hits` answers among the
/// file's tokens ([`ProductionFile::tokens`]). `hits` runs once per file, so a reading it needs
/// of the whole file is made once.
fn token_sites<'s>(
    sources: impl IntoIterator<Item = &'s (String, String)>,
    mut hits: impl FnMut(&[RawTok]) -> Vec<usize>,
) -> BTreeSet<String> {
    let mut sites = BTreeSet::new();
    for (rel, text) in sources {
        let file = ProductionFile::read(text);
        let toks = file.tokens();
        for at in hits(&toks) {
            sites.insert(file.site(rel, toks[at].line - 1));
        }
    }
    sites
}

/// Every production adapter construction under `root` outside the composition root and the
/// adapter's own files, as `(file:item, family)`, sorted and deduplicated.
fn misplaced_constructors(root: &Path) -> Vec<(String, &'static str)> {
    let patterns: Vec<(regex::Regex, &Adapter)> = ADAPTERS
        .iter()
        .map(|a| (regex::Regex::new(a.constructor).unwrap(), a))
        .collect();
    let mut hits = Vec::new();
    for (rel, text) in production_sources(root) {
        if COMPOSITION_ROOT.iter().any(|r| rel.starts_with(r)) {
            continue;
        }
        let file = ProductionFile::read(&text);
        for (i, line) in file.lines.iter().enumerate() {
            if file.in_test(i) || line.trim_start().starts_with("//") {
                continue;
            }
            for (re, adapter) in &patterns {
                if re.is_match(line) && !adapter.home.iter().any(|h| rel.starts_with(h)) {
                    hits.push((file.site(&rel, i), adapter.family));
                }
            }
        }
    }
    hits.sort();
    hits.dedup();
    hits
}

#[test]
fn adapters_are_constructed_only_in_the_composition_root() {
    let allowed: Vec<&str> = CONSTRUCTOR_ALLOWLIST
        .iter()
        .map(|(site, _)| *site)
        .collect();
    let found = misplaced_constructors(&repo_root());
    let new: Vec<String> = found
        .iter()
        .filter(|(site, _)| !allowed.contains(&site.as_str()))
        .map(|(site, family)| format!("{site} constructs the {family} adapter"))
        .collect();
    assert!(
        new.is_empty(),
        "production code constructs an adapter outside the composition root ({}); take the \
         interface as a parameter and construct the adapter in the root:\n{}",
        COMPOSITION_ROOT.join(", "),
        new.join("\n")
    );
    let stale: Vec<&str> = allowed
        .iter()
        .copied()
        .filter(|site| !found.iter().any(|(s, _)| s == site))
        .collect();
    assert!(
        stale.is_empty(),
        "CONSTRUCTOR_ALLOWLIST entries that no longer construct an adapter - delete them and \
         lower CONSTRUCTOR_ALLOWLIST_PIN: {stale:?}"
    );
    assert_eq!(
        CONSTRUCTOR_ALLOWLIST.len(),
        CONSTRUCTOR_ALLOWLIST_PIN,
        "CONSTRUCTOR_ALLOWLIST only shrinks: a new offender is fixed with an interface, never listed"
    );
}

#[test]
fn a_constructor_outside_the_root_is_reported_by_file_and_item() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(
        root,
        "src/conductor.rs",
        "fn wave() {\n    let s = Store::open(path);\n}\n\n#[cfg(test)]\nmod tests {\n    \
         fn t() {\n        let s = Store::open(\":memory:\");\n    }\n}\n",
    );
    write_file(
        root,
        "src/main.rs",
        "fn main() {\n    let s = Store::open(path);\n}\n",
    );
    write_file(
        root,
        "crates/rigger-persistence/src/eventstore/sqlite.rs",
        "fn open() {\n    let c = open_connection(path);\n}\n",
    );
    write_file(
        root,
        "crates/rigger-servers/src/lib.rs",
        "fn serve() {\n    let g = Projector::open(p, q);\n}\n",
    );
    write_file(
        root,
        "crates/rigger-servers/src/pass.rs",
        "fn passes() {\n    let g = read(p, q, Projector::open);\n    \
         let s = read(p, Store::open);\n    let c = read(p, open_connection);\n}\n",
    );
    let constructors = misplaced_constructors(root);
    let passes = || "crates/rigger-servers/src/pass.rs:passes".to_string();
    assert_eq!(
        constructors,
        vec![
            (
                "crates/rigger-servers/src/lib.rs:serve".to_string(),
                "graph projection"
            ),
            (passes(), "event store"),
            (passes(), "graph projection"),
            (passes(), "sqlite opener"),
            ("src/conductor.rs:wave".to_string(), "event store"),
        ],
        "a constructor called or named as a value for a callee to call is one"
    );
    let projections: Vec<&str> = (constructors.iter())
        .filter(|(_, family)| *family == "graph projection")
        .map(|(site, _)| site.as_str())
        .collect();
    assert_eq!(
        stream_sites(root),
        StreamSites {
            appends: BTreeSet::new(),
            opens: site_set(&projections),
        },
        "the appender audit's Projector::open is Rule 2's graph projection constructor"
    );
}

// ---------------------------------------------------------------------------------------------
// Rule 2, beside it: the appender audit
// ---------------------------------------------------------------------------------------------

/// Every production append call whose arguments name the project stream's constant, as
/// `file:item`: a call to an [`APPEND_CALLS`] name or a method `.append(` whose argument list,
/// read to its matching `)`, holds `STREAM` right after a [`STREAM_MODULES`] segment
/// (`run::STREAM`, `conductor::STREAM`) or a bare `STREAM` in a file that imports it from one of
/// them. An appender that holds the stream by reference is no entry: the MCP server's emit
/// (`crates/rigger-servers/src/mcpserver.rs:449`), handed `conductor::STREAM` at
/// `src/cli/dashboard.rs:852`, is reached through its graph open, `src/cli/dashboard.rs:cmd_mcp`
/// in [`GRAPH_OPENS`]. Spec 124's THE APPENDER AUDIT names the store each one's call reaches.
const PROJECT_STREAM_APPENDS: &[&str] = &[
    "crates/rigger-conductor/src/conductor/events.rs:append_and_fold_batch",
    "crates/rigger-persistence/src/listening_store.rs:record",
    "crates/rigger-persistence/src/message_store.rs:say",
    "crates/rigger-persistence/src/run_store.rs:append_at_head",
    "crates/rigger-persistence/src/run_store.rs:record_rebase",
    "crates/rigger-persistence/src/run_store.rs:tell",
    "crates/rigger-persistence/src/spawn_store.rs:one_position",
    "src/cli/graph.rs:cmd_emit",
    "src/cli/hygiene.rs:close_landed_units",
    "src/cli/mod.rs:cmd_replay",
    "src/cli/mod.rs:migrate_project_identity",
    "src/cli/run.rs:cmd_resume_unit",
];

/// Every production call to a graph opener the audit names, as `file:item`: a call to an
/// [`OPEN_CALLS`] name, a method `.graph(`, or `Projector::open` called or passed as a value.
const GRAPH_OPENS: &[&str] = &[
    "src/cli/critique.rs:cmd_critique",
    "src/cli/dashboard.rs:cmd_mcp",
    "src/cli/dashboard.rs:dash_open",
    "src/cli/graph.rs:cmd_emit",
    "src/cli/graph.rs:cmd_graph_build",
    "src/cli/hygiene.rs:reset_derived",
    "src/cli/hygiene.rs:reset_menu",
    "src/cli/hygiene.rs:reset_runs",
    "src/cli/mod.rs:graph",
    "src/cli/mod.rs:migrate_identity_at",
    "src/cli/mod.rs:on_the_run",
    "src/cli/mod.rs:open_graph",
    "src/cli/mod.rs:open_graph_for_write",
    "src/cli/mod.rs:open_graph_to_read",
    "src/cli/mod.rs:standing_graph",
    "src/cli/run.rs:fold_recorded_result",
    "src/cli/run.rs:run_cli",
    "src/cli/setup.rs:rebuild_owed_graph",
];

/// The appender audit's two token families as a tree spells them, each a set of `file:item`
/// sites.
#[derive(Debug, Default, PartialEq)]
struct StreamSites {
    appends: BTreeSet<String>,
    opens: BTreeSet<String>,
}

/// `sites` as a set.
fn site_set(sites: &[&str]) -> BTreeSet<String> {
    sites.iter().map(|s| (*s).to_string()).collect()
}

/// The appender audit's verdict on one family: the `found` sites `listed` lacks, each new and
/// to be listed, then the `listed` sites `found` lacks, each vanished and to be deleted.
fn list_drift(listed: &[&str], found: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
    let listed = site_set(listed);
    (
        found.difference(&listed).cloned().collect(),
        listed.difference(found).cloned().collect(),
    )
}

/// One fixture row of a site reader's table: (case, file, its source, the sites it holds).
type SiteCase = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);

/// Writes each of `cases`' file into a fresh tree of its own and expects `reader` over that tree
/// to report exactly the row's sites.
fn assert_site_cases(reader: impl Fn(&Path) -> BTreeSet<String>, cases: &[SiteCase]) {
    for (case, file, source, sites) in cases {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), file, source);
        assert_eq!(reader(dir.path()), site_set(sites), "{case}");
    }
}

/// The names whose call appends when its argument list names the project stream's constant, in
/// every call form, free, path or method; `append` does too, as a method `.append(` only.
const APPEND_CALLS: &[&str] = &["append_and_fold", "append_entry_and_fold", "emit_event"];

/// The names whose call opens the context graph, in every call form, free, path or method;
/// `graph` does too as a method `.graph(` only. `Projector::open` opens it wherever it is named
/// ([`names_projector_open`]).
const OPEN_CALLS: &[&str] = &["open_graph_for_write", "open_graph"];

/// Whether the token at `at` names the graph projection's opener, `Projector::open`, called or
/// passed as a value for a callee to call: either way the graph opens at that site.
fn names_projector_open(toks: &[RawTok], at: usize) -> bool {
    ref_token(toks.get(at), RawKind::Ident, "open")
        && qualifier_before(toks, at).as_deref() == Some("Projector")
}

/// The modules whose `STREAM` is the project stream's constant: `run` defines it and
/// `conductor` re-exports it.
const STREAM_MODULES: &[&str] = &["conductor", "run"];

/// The name of the project stream's constant.
const STREAM_NAME: &str = "STREAM";

/// Whether `tok` is the identifier [`STREAM_NAME`].
fn names_stream(tok: &RawTok) -> bool {
    ref_token(Some(tok), RawKind::Ident, STREAM_NAME)
}

/// Whether the token at `at` is the project stream's constant: `STREAM` qualified by a
/// [`STREAM_MODULES`] segment, or bare in a file that imports it from one of them
/// (`bare_is_project_stream`).
fn is_project_stream(toks: &[RawTok], at: usize, bare_is_project_stream: bool) -> bool {
    names_stream(&toks[at])
        && qualifier_before(toks, at).map_or(bare_is_project_stream, |m| {
            STREAM_MODULES.contains(&m.as_str())
        })
}

/// Whether a `use` declaration among `toks` imports [`STREAM_NAME`] owned by a
/// [`STREAM_MODULES`] segment, as [`imported_names`] reads each import's owner: a path ending
/// `run::STREAM` or `conductor::STREAM`, in a group or not, or a `STREAM` member of a `run::{..}`
/// or `conductor::{..}` group with no path of its own. A rename on either side of `as`
/// (`run::STREAM as S`, `run::{Event as STREAM}`) is neither.
fn imports_project_stream(toks: &[RawTok]) -> bool {
    imported_names(toks)
        .iter()
        .any(|(name, owner)| name == STREAM_NAME && STREAM_MODULES.contains(&owner.as_str()))
}

/// The production sites under `root` of the appender audit's two token families: each append
/// call whose arguments name the project stream's constant, as [`PROJECT_STREAM_APPENDS`] reads
/// it, and each call to a graph opener, as [`GRAPH_OPENS`] reads it. Each file's production part
/// is read through [`tokenize`], so a call spelled in a comment or a string literal is none, and
/// a token on a `#[cfg(test)]` item's line is dropped.
fn stream_sites(root: &Path) -> StreamSites {
    let sources = production_sources(root);
    // Whether the token at `at` is a method's name, a `.` in front of it.
    let method =
        |toks: &[RawTok], at: usize| ref_punct(at.checked_sub(1).and_then(|b| toks.get(b)), ".");
    StreamSites {
        appends: token_sites(&sources, |toks| {
            let bare_is_project_stream = imports_project_stream(toks);
            (0..toks.len())
                .filter(|&at| {
                    called_at(toks, at).is_some_and(|name| {
                        APPEND_CALLS.contains(&name) || name == "append" && method(toks, at)
                    }) && (at + 2..close_of(toks, at + 1, ")"))
                        .any(|arg| is_project_stream(toks, arg, bare_is_project_stream))
                })
                .collect()
        }),
        opens: token_sites(&sources, |toks| {
            (0..toks.len())
                .filter(|&at| {
                    names_projector_open(toks, at)
                        || called_at(toks, at).is_some_and(|name| {
                            OPEN_CALLS.contains(&name) || name == "graph" && method(toks, at)
                        })
                })
                .collect()
        }),
    }
}

#[test]
fn the_project_stream_appenders_and_graph_opens_are_the_listed_sites() {
    let found = stream_sites(&repo_root());
    for (list, listed, found) in [
        (
            "PROJECT_STREAM_APPENDS",
            PROJECT_STREAM_APPENDS,
            &found.appends,
        ),
        ("GRAPH_OPENS", GRAPH_OPENS, &found.opens),
    ] {
        assert_eq!(
            list_drift(listed, found),
            (vec![], vec![]),
            "{list} differs from the tree: list each new site (the first set) in it and delete \
             each vanished site (the second set) from it"
        );
    }
}

/// Given a tree holding an appender its list lacks and a list naming a site the tree no longer
/// holds, the audit's verdict names the first new and the second vanished; a site the tree and
/// the list both hold is in neither set.
#[test]
fn an_unlisted_site_is_new_and_a_listed_site_the_tree_lacks_is_vanished() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "src/lib.rs",
        "fn kept() {\n    store.append(conductor::STREAM, &events);\n}\n\
         fn added() {\n    emit_event(&store, run::STREAM, event);\n}\n",
    );
    assert_eq!(
        list_drift(
            &["src/lib.rs:kept", "src/lib.rs:removed"],
            &stream_sites(dir.path()).appends
        ),
        (
            vec!["src/lib.rs:added".to_string()],
            vec!["src/lib.rs:removed".to_string()],
        )
    );
}

#[test]
fn each_append_and_open_token_is_reported_by_file_and_item() {
    /// (case, file, its source, the appends it holds, the opens it holds)
    type Case = (
        &'static str,
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    );
    let cases: &[Case] = &[
        (
            "a conductor::STREAM argument of .append(",
            "src/lib.rs",
            "fn wave() {\n    store.append(conductor::STREAM, &events);\n}\n",
            &["src/lib.rs:wave"],
            &[],
        ),
        (
            "a run::STREAM argument of append_and_fold(, read across lines to its close",
            "src/lib.rs",
            "fn fold() {\n    store.append_and_fold(\n        key(&unit),\n        run::STREAM,\n    \
             );\n}\n",
            &["src/lib.rs:fold"],
            &[],
        ),
        (
            "a STREAM after the call's close parenthesis is outside its arguments",
            "src/lib.rs",
            "fn later() {\n    store.append(other(), &events).tag(run::STREAM);\n}\n",
            &[],
            &[],
        ),
        (
            "a bare STREAM of append_entry_and_fold( under a use of run's group naming STREAM",
            "crates/rigger-conductor/src/lib.rs",
            "use crate::run::{Event, STREAM};\n\nfn keyed() {\n    \
             store.append_entry_and_fold(STREAM, entry);\n}\n",
            &["crates/rigger-conductor/src/lib.rs:keyed"],
            &[],
        ),
        (
            "a bare STREAM of emit_event( under a use of run::STREAM",
            "src/lib.rs",
            "use crate::run::STREAM;\n\nfn emit() {\n    emit_event(&store, STREAM, event);\n}\n",
            &["src/lib.rs:emit"],
            &[],
        ),
        (
            "a bare STREAM of .append( under a use of conductor::STREAM",
            "src/lib.rs",
            "use crate::conductor::STREAM;\n\nfn reexport() {\n    \
             store.append(STREAM, &events);\n}\n",
            &["src/lib.rs:reexport"],
            &[],
        ),
        (
            "a bare STREAM imported from another module's group",
            "src/lib.rs",
            "use crate::canary::{Probe, STREAM};\n\nfn probe() {\n    \
             store.append(STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "a bare STREAM imported from another module beside a use of run",
            "src/lib.rs",
            "use crate::{canary::STREAM, run::Event};\n\nfn probe() {\n    \
             store.append(STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "a bare STREAM in a run group nested inside another group",
            "src/lib.rs",
            "use crate::{run::{Event, STREAM}};\n\nfn nested() {\n    \
             store.append(STREAM, &events);\n}\n",
            &["src/lib.rs:nested"],
            &[],
        ),
        (
            "a bare STREAM after a closed run group belongs to the outer group",
            "src/lib.rs",
            "use crate::{run::{Event}, STREAM};\n\nfn after() {\n    \
             store.append(STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "a run::STREAM member of another module's group",
            "src/lib.rs",
            "use crate::{eventstore::Event, run::STREAM};\n\nfn member() {\n    \
             store.append(STREAM, &events);\n}\n",
            &["src/lib.rs:member"],
            &[],
        ),
        (
            "a bare STREAM beside a renamed run::STREAM import",
            "src/lib.rs",
            "use crate::run::STREAM as S;\n\nfn renamed() {\n    \
             store.append(STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "a bare STREAM that renames another of run's names",
            "src/lib.rs",
            "use crate::run::{Event as STREAM};\n\nfn alias() {\n    \
             store.append(STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "another module's qualified STREAM",
            "src/lib.rs",
            "fn other() {\n    store.append(canary::STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "a run::STREAM outside a use declaration imports nothing",
            "src/lib.rs",
            "use crate::canary::Probe;\n\nfn later() {\n    store.append(STREAM, &events);\n    \
             let _ = run::STREAM;\n}\n",
            &[],
            &[],
        ),
        (
            "a free append( is no method append",
            "src/lib.rs",
            "fn free() {\n    append(conductor::STREAM, &events);\n}\n",
            &[],
            &[],
        ),
        (
            "an append naming no stream",
            "src/lib.rs",
            "fn plain() {\n    events.append(&mut more);\n}\n",
            &[],
            &[],
        ),
        (
            "a comment and a string literal",
            "src/lib.rs",
            "// store.append(conductor::STREAM, &events);\nfn text() -> &'static str {\n    \
             \"emit_event(run::STREAM) open_graph(p)\"\n}\n",
            &[],
            &[],
        ),
        (
            "a cfg(test) item",
            "src/lib.rs",
            "#[cfg(test)]\nfn helper() {\n    store.append(conductor::STREAM, &events);\n    \
             open_graph(p);\n}\n",
            &[],
            &[],
        ),
        (
            "each open token",
            "src/lib.rs",
            "fn opens() {\n    let a = Projector::open(p, q);\n}\nfn writes() {\n    \
             let b = open_graph_for_write(p, q, s);\n}\nfn reads() {\n    \
             let c = open_graph(p, q, s);\n}\nfn located() {\n    \
             let d = location.graph(&selection);\n}\n",
            &[],
            &[
                "src/lib.rs:located",
                "src/lib.rs:opens",
                "src/lib.rs:reads",
                "src/lib.rs:writes",
            ],
        ),
        (
            "the graph projection's opener named as a value, for a callee to call",
            "src/lib.rs",
            "fn passed() {\n    let g = graph_to_read(p, q, Projector::open)?;\n}\n",
            &[],
            &["src/lib.rs:passed"],
        ),
        (
            "near misses of an open token and a declaration",
            "src/lib.rs",
            "fn misses() {\n    let a = Store::open(p);\n    let b = location.with_graph(&s);\n    \
             let c = graph(&s);\n    let d = Projector::opened(p);\n}\n\
             fn open_graph(p: &Path) -> Graph {\n    build(p)\n}\n",
            &[],
            &[],
        ),
        (
            "a site outside any function",
            "src/lib.rs",
            "static GRAPH: Graph = open_graph(PATH);\n",
            &[],
            &["src/lib.rs:<top level>"],
        ),
    ];
    for (case, file, source, appends, opens) in cases {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), file, source);
        assert_eq!(
            stream_sites(dir.path()),
            StreamSites {
                appends: site_set(appends),
                opens: site_set(opens),
            },
            "{case}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Rule 2, beside it: the spawn audit
// ---------------------------------------------------------------------------------------------

/// Every production site that constructs a child process, as `file:item`, each with why it may:
/// a `Command::new` called or named as a value, under `Command`'s own name or one a `use` renames
/// it to. Every other site reaches past the base constructor and the rules it owns, the agents'
/// login token no child inherits among them, so it fails the suite until it is built through
/// `rigger_os::subprocess::command`; a listed site that vanished fails it until it is deleted.
const SPAWN_SITES: &[(&str, &str)] = &[(
    "crates/rigger-os/src/subprocess.rs:command",
    "the base constructor every child is built through, which removes the agents' login token",
)];

/// The type whose `new` constructs a child process.
const COMMAND: &str = "Command";

/// [`COMMAND`] and each name a `use` among `toks` renames it to (`Command as Spawn`).
fn command_names(toks: &[RawTok]) -> Vec<String> {
    let renames = toks.windows(3).filter(|w| {
        ref_token(Some(&w[0]), RawKind::Ident, COMMAND)
            && ref_token(Some(&w[1]), RawKind::Keyword, "as")
    });
    let mut names = vec![COMMAND.to_string()];
    names.extend(renames.map(|w| w[2].text.clone()));
    names
}

/// The production sites under `root` that construct a child process, as [`SPAWN_SITES`] reads
/// them: each `new` qualified by one of [`command_names`], called or named as a value.
fn spawn_sites(root: &Path) -> BTreeSet<String> {
    token_sites(&production_sources(root), |toks| {
        let names = command_names(toks);
        (0..toks.len())
            .filter(|&at| {
                ref_token(toks.get(at), RawKind::Ident, "new")
                    && qualifier_before(toks, at).is_some_and(|q| names.contains(&q))
            })
            .collect()
    })
}

#[test]
fn every_production_child_is_built_by_the_base_constructor() {
    let listed: Vec<&str> = SPAWN_SITES.iter().map(|(site, _)| *site).collect();
    assert_eq!(
        list_drift(&listed, &spawn_sites(&repo_root())),
        (vec![], vec![]),
        "SPAWN_SITES differs from the tree: build each new site (the first set) through \
         rigger_os::subprocess::command, and delete each vanished site (the second set)"
    );
}

#[test]
fn each_command_construction_is_reported_by_file_and_item() {
    let cases: &[SiteCase] = &[
        (
            "a call under Command's own name",
            "src/lib.rs",
            "fn git() {\n    let out = Command::new(\"git\").output();\n}\n",
            &["src/lib.rs:git"],
        ),
        (
            "a call through the full path",
            "src/lib.rs",
            "fn full() {\n    std::process::Command::new(\"sh\").status();\n}\n",
            &["src/lib.rs:full"],
        ),
        (
            "the constructor named as a value, for a callee to call",
            "src/lib.rs",
            "fn mapped() {\n    let cmds: Vec<_> = names.iter().map(Command::new).collect();\n}\n",
            &["src/lib.rs:mapped"],
        ),
        (
            "a call under a name a use renames Command to",
            "src/lib.rs",
            "use std::process::Command as Spawn;\n\nfn renamed() {\n    Spawn::new(\"git\");\n}\n",
            &["src/lib.rs:renamed"],
        ),
        (
            "one spelled in a comment, a string literal or a test item",
            "src/lib.rs",
            "fn quiet() {\n    // Command::new(\"git\")\n    let s = \"Command::new\";\n}\n\
             #[cfg(test)]\nfn probe() {\n    Command::new(\"git\");\n}\n",
            &[],
        ),
        (
            "another type's new and the base constructor's own call",
            "src/lib.rs",
            "fn other() {\n    let c = Child::new();\n    let g = command(\"git\");\n}\n",
            &[],
        ),
    ];
    assert_site_cases(spawn_sites, cases);
}

/// Given a tree holding a construction the list lacks and a list naming a site the tree no
/// longer holds, the verdict names the first new and the second vanished.
#[test]
fn an_unlisted_command_construction_is_new_and_a_vanished_one_is_named() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "src/lib.rs",
        "fn kept() {\n    Command::new(\"git\");\n}\nfn added() {\n    Command::new(\"sh\");\n}\n",
    );
    assert_eq!(
        list_drift(
            &["src/lib.rs:kept", "src/lib.rs:removed"],
            &spawn_sites(dir.path())
        ),
        (
            vec!["src/lib.rs:added".to_string()],
            vec!["src/lib.rs:removed".to_string()],
        )
    );
}

// ---------------------------------------------------------------------------------------------
// Rule 2, beside it: the scratch-root audit
// ---------------------------------------------------------------------------------------------

/// The production sites under `root`'s `crates/rigger-conductor/src/` whose code names `name`, as
/// `file:item`: a call, the function named as a value, or a `use` of it, which is where a call
/// under a name the `use` renames it to is reported. Each file's production part is read through
/// [`ProductionFile::tokens`], so a name spelled in a comment or a string literal, or on a
/// `#[cfg(test)]` item's line, is none, and a definition `fn name(` names nothing; a site in
/// another crate or in the `rigger` binary is none either, since spec 155 holds only the
/// conductor's reads to one home.
fn conductor_sites_naming(root: &Path, name: &str) -> BTreeSet<String> {
    sites_under(root, "crates/rigger-conductor/src/", |toks, at| {
        ref_token(toks.get(at), RawKind::Ident, name) && !is_definition_site(toks, at)
    })
}

/// The `file:item` sites ([`token_sites`]) of the production files under `root` whose path starts
/// with `prefix`, at each index of a file's tokens `pick` keeps.
fn sites_under(
    root: &Path,
    prefix: &str,
    pick: impl Fn(&[RawTok], usize) -> bool,
) -> BTreeSet<String> {
    let sources = production_sources(root);
    let under = sources.iter().filter(|(rel, _)| rel.starts_with(prefix));
    token_sites(under, |toks| {
        (0..toks.len()).filter(|&at| pick(toks, at)).collect()
    })
}

/// Spec 155, THE SITES READ THE HOME: the conductor names the scratch root's precedence,
/// `scratch_root_from_env`, only in `scratch_root_of`, and `scratch_root_of` only in the run's
/// method and the shared build cache's resolver, so a change to what keys the root has one
/// place to change.
#[test]
fn the_conductor_resolves_the_scratch_root_only_at_its_home() {
    let root = repo_root();
    let cases: [(&str, &[&str]); 2] = [
        (
            "scratch_root_from_env",
            &["crates/rigger-conductor/src/conductor/build_env.rs:scratch_root_of"],
        ),
        (
            "scratch_root_of",
            &[
                "crates/rigger-conductor/src/conductor/build_env.rs:scratch_root",
                "crates/rigger-conductor/src/conductor/build_env.rs:shared_build_cache_paths_of",
            ],
        ),
    ];
    for (name, listed) in cases {
        assert_eq!(
            list_drift(listed, &conductor_sites_naming(&root, name)),
            (vec![], vec![]),
            "the conductor's sites naming {name} differ from its home: resolve each new site (the \
             first set) through RunCtx::scratch_root, and delete each vanished site (the second \
             set) from this list"
        );
    }
}

#[test]
fn each_scratch_root_from_env_reference_is_reported_by_file_and_item() {
    let cases: &[SiteCase] = &[
        (
            "a call in another conductor file's function",
            "crates/rigger-conductor/src/conductor.rs",
            "fn place() {\n    let s = crate::worktree::scratch_root_from_env(repo, w);\n}\n",
            &["crates/rigger-conductor/src/conductor.rs:place"],
        ),
        (
            "the resolver named as a value, for a binding to call",
            "crates/rigger-conductor/src/conductor.rs",
            "fn bound() {\n    let resolve = crate::worktree::scratch_root_from_env;\n    \
             let s = resolve(repo, w);\n}\n",
            &["crates/rigger-conductor/src/conductor.rs:bound"],
        ),
        (
            "a use that renames the resolver, its renamed call reported at the use",
            "crates/rigger-conductor/src/conductor.rs",
            "use crate::worktree::scratch_root_from_env as resolve;\n\nfn renamed() {\n    \
             let s = resolve(repo, w);\n}\n",
            &["crates/rigger-conductor/src/conductor.rs:<top level>"],
        ),
        (
            "one spelled in a comment, a string literal, a test item or its own definition",
            "crates/rigger-conductor/src/conductor.rs",
            "fn quiet() {\n    // scratch_root_from_env(repo, w)\n    \
             let s = \"scratch_root_from_env(repo, w)\";\n}\n\
             #[cfg(test)]\nfn probe() {\n    scratch_root_from_env(repo, w);\n}\n\
             pub fn scratch_root_from_env(repo: &str, w: &str) -> String {\n    \
             String::new()\n}\n",
            &[],
        ),
        (
            "a call outside the conductor crate",
            "src/cli/run.rs",
            "fn project() {\n    let s = worktree::scratch_root_from_env(repo, w);\n}\n",
            &[],
        ),
    ];
    assert_site_cases(
        |root| conductor_sites_naming(root, "scratch_root_from_env"),
        cases,
    );
}

// ---------------------------------------------------------------------------------------------
// Rule 2, beside it: what the inner rings may not reach for
// ---------------------------------------------------------------------------------------------

/// The `std` modules each inner ring's production code may not name, `(sources, modules)`: each is
/// an adapter's, reached through an interface the composition root injects. The domain's
/// `clippy.toml` bans the rest of its list, tests included; these are the modules a test of the
/// crate names and its production code may not, which a Clippy list cannot tell apart.
const OUTSIDE_MODULES: &[(&str, &[&str])] = &[
    ("crates/rigger-domain/src/", &["fs"]),
    ("crates/rigger-conductor/src/", &["env", "net", "process"]),
];

/// The production sites under `root` where an inner ring names one of its [`OUTSIDE_MODULES`], as
/// `file:item`: the module's name under `std::`, or with no qualifier and `::` after it, the shape a
/// call or a `use std::{..}` member takes. Another crate's or module's own `process` is none.
fn outside_reaches(root: &Path) -> BTreeSet<String> {
    let reaches = |modules: &[&str], toks: &[RawTok], at: usize| {
        let before = |back: usize| at.checked_sub(back).and_then(|i| toks.get(i));
        let qualified = ref_punct(before(1), ":") && ref_punct(before(2), ":");
        let heads_a_path = ref_punct(toks.get(at + 1), ":") && ref_punct(toks.get(at + 2), ":");
        toks[at].kind == RawKind::Ident
            && modules.contains(&toks[at].text.as_str())
            && if qualified {
                qualifier_before(toks, at).as_deref() == Some("std")
            } else {
                heads_a_path
            }
    };
    OUTSIDE_MODULES
        .iter()
        .flat_map(|(sources, modules)| {
            sites_under(root, sources, |toks, at| reaches(modules, toks, at))
        })
        .collect()
}

#[test]
fn no_inner_ring_names_what_an_adapter_holds() {
    assert_eq!(
        outside_reaches(&repo_root()),
        BTreeSet::new(),
        "an inner ring reaches outside itself at each of these sites: take the value, or an \
         interface, as a parameter"
    );
}

#[test]
fn each_reach_outside_an_inner_ring_is_reported_by_file_and_item() {
    const FILE: &str = "crates/rigger-conductor/src/lib.rs";
    let cases: &[SiteCase] = &[
        (
            "a call through the full path",
            FILE,
            "fn full() {\n    std::env::var(\"X\");\n}\n",
            &["crates/rigger-conductor/src/lib.rs:full"],
        ),
        (
            "a use of the module and a call through it",
            FILE,
            "use std::net;\n\nfn call() {\n    net::TcpStream::connect(a);\n}\n",
            &[
                "crates/rigger-conductor/src/lib.rs:<top level>",
                "crates/rigger-conductor/src/lib.rs:call",
            ],
        ),
        (
            "a member of a std group",
            FILE,
            "use std::{fmt, process::Command};\n",
            &["crates/rigger-conductor/src/lib.rs:<top level>"],
        ),
        (
            "another module of the name, a value, the macro, a comment, a string and a test item",
            FILE,
            "fn quiet(env: &Env) {\n    crate::process::end();\n    let e = env.get(env!(\"X\"));\n    \
             // std::env::var\n    let s = \"std::env::var\";\n}\n\
             #[cfg(test)]\nfn probe() {\n    std::env::var(\"X\");\n}\n",
            &[],
        ),
        (
            "a file the domain reads, and an environment read its clippy.toml bans",
            "crates/rigger-domain/src/lib.rs",
            "fn read() {\n    std::fs::read(p);\n}\nfn var() {\n    std::env::var(\"X\");\n}\n",
            &["crates/rigger-domain/src/lib.rs:read"],
        ),
        (
            "an adapter crate",
            "crates/rigger-os/src/lib.rs",
            "fn os() {\n    std::env::var(\"X\");\n}\n",
            &[],
        ),
    ];
    assert_site_cases(outside_reaches, cases);
}

// ---------------------------------------------------------------------------------------------
// Rule 2, beside it: the run-branch naming audit
// ---------------------------------------------------------------------------------------------

/// The constant spec 156's naming audit reads.
const RUN_BRANCH_NAME: &str = "RUN_BRANCH";

/// The production sites under `root`'s `src/` that name [`RUN_BRANCH_NAME`], as `file:item`: an
/// identifier spelling it, its definition included, or a string literal holding `{RUN_BRANCH`, as
/// a format argument names it. The literal is matched on that text alone, so an escaped
/// `{{RUN_BRANCH}}` or a longer name such as `{RUN_BRANCH_X}` is a site too. Each file's production
/// part is read through [`ProductionFile::tokens`], so a name spelled in a comment, in a literal
/// without the brace or on a `#[cfg(test)]` item's line is none, and so is a site outside `src/`.
fn run_branch_sites(root: &Path) -> BTreeSet<String> {
    let in_format = format!("{{{RUN_BRANCH_NAME}");
    sites_under(root, "src/", |toks, at| {
        let tok = &toks[at];
        ref_token(Some(tok), RawKind::Ident, RUN_BRANCH_NAME)
            || (tok.kind == RawKind::Lit && tok.text.contains(&in_format))
    })
}

/// Spec 156, ONLY THE CALLERS AND THE KEPT READERS NAME RUN_BRANCH: under `src/` the constant is
/// named only at its definition, by `run_branch_at` (spec 168: a reporting surface's answer where
/// the repository does not hold the current run's item), by the start's refusal while the shared
/// branch still exists and by any caller still handing it to a reader (spec 164: `run_cli` names
/// it nowhere; spec 166: no reader is kept on it). The audit reads the name only: a reader
/// reaching the branch through another name or spelling `"rigger-run"` is no site, and a site is a
/// `file:item`, so another top-level item of `src/cli/mod.rs` naming the constant folds into its
/// definition's `<top level>`.
#[test]
fn only_the_callers_and_the_kept_readers_name_run_branch() {
    assert_eq!(
        list_drift(
            &[
                "src/cli/mod.rs:<top level>",
                "src/cli/mod.rs:refuse_while_the_shared_run_branch_exists",
                "src/cli/mod.rs:run_branch_at",
            ],
            &run_branch_sites(&repo_root())
        ),
        (vec![], vec![]),
        "the sites naming RUN_BRANCH differ from its definition, run_branch_at, its callers \
         and the start's refusal: hand each new site \
         (the first set) the branch it reads as a parameter, and delete each vanished site (the \
         second set) from this list"
    );
}

#[test]
fn each_run_branch_naming_is_reported_by_file_and_item() {
    let cases: &[SiteCase] = &[
        (
            "a function in another file naming it as a value",
            "src/cli/other.rs",
            "fn hand() {\n    let tip = tip_of(&repo, RUN_BRANCH);\n}\n",
            &["src/cli/other.rs:hand"],
        ),
        (
            "a function naming it only inside a format string",
            "src/cli/other.rs",
            "fn say() {\n    eprintln!(\"landed on {RUN_BRANCH:?}\");\n}\n",
            &["src/cli/other.rs:say"],
        ),
        (
            "a function naming it only in a comment",
            "src/cli/other.rs",
            "fn quiet() {\n    // reads RUN_BRANCH\n    let tip = tip_of(&repo, branch);\n}\n",
            &[],
        ),
        (
            "its definition, at the top level",
            "src/cli/mod.rs",
            "const RUN_BRANCH: &str = \"rigger-run\";\n",
            &["src/cli/mod.rs:<top level>"],
        ),
        (
            "a string spelling it with no brace, or its value",
            "src/cli/other.rs",
            "fn plain() {\n    let a = \"RUN_BRANCH\";\n    let b = \"rigger-run\";\n}\n",
            &[],
        ),
        (
            "an escaped brace, or a longer name after the brace, in a format string",
            "src/cli/other.rs",
            "fn escaped() {\n    println!(\"{{RUN_BRANCH}}\");\n}\n\
             fn longer() {\n    println!(\"{RUN_BRANCH_X}\");\n}\n",
            &["src/cli/other.rs:escaped", "src/cli/other.rs:longer"],
        ),
        (
            "a function outside src naming it as a value",
            "crates/rigger-conductor/src/lib.rs",
            "fn hand() {\n    let tip = tip_of(&repo, RUN_BRANCH);\n}\n",
            &[],
        ),
    ];
    assert_site_cases(run_branch_sites, cases);
}

// ---------------------------------------------------------------------------------------------
// Rule 3: the principle lints carry no exemption
// ---------------------------------------------------------------------------------------------

/// Every lint the manifest at `root` sets in its `[workspace.lints.*]` tables, as an attribute
/// names it (`clippy::module_inception`, `unused_lifetimes`).
fn principle_lints(root: &Path) -> Vec<String> {
    let manifest = common::fixtures::read_text(&manifest_at(root));
    [("clippy", "clippy::"), ("rust", "")]
        .iter()
        .flat_map(|(tool, prefix)| {
            table_lines(&manifest, &format!("workspace.lints.{tool}"))
                .iter()
                .filter(|line| !line.trim_start().starts_with('#'))
                .filter_map(|line| line.split_once('='))
                .map(|(lint, _)| format!("{prefix}{}", lint.trim()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Every `allow`/`expect`/`warn` attribute of one of `lints` over every `.rs` file under `root`'s
/// `src/`, `crates/` and `tests/`, as `file:line: lint`.
fn lint_exemptions(root: &Path, lints: &[String]) -> Vec<String> {
    let attribute = regex::Regex::new(r"\b(?:allow|expect|warn)\(([^()]*)\)").unwrap();
    let mut out = Vec::new();
    for (rel, text) in rs_sources_under(root, &["src", "crates", "tests"]) {
        for found in attribute.captures_iter(&text) {
            let line = text[..found.get(0).unwrap().start()].matches('\n').count() + 1;
            for lint in found[1].split(',').map(str::trim) {
                if lints.iter().any(|l| l == lint) {
                    out.push(format!("{rel}:{line}: exempts `{lint}`; fix the item"));
                }
            }
        }
    }
    out
}

/// Every member of the workspace at `root` whose manifest does not inherit the workspace's lints,
/// so none of them holds its code.
fn members_without_the_lints(root: &Path) -> Vec<String> {
    member_dirs(root)
        .iter()
        .filter(|dir| {
            !table_lines(&common::fixtures::read_text(&manifest_at(dir)), "lints")
                .iter()
                .any(|line| line.replace(' ', "") == "workspace=true")
        })
        .map(|dir| read_member(dir).0)
        .collect()
}

#[test]
fn principle_lints_carry_no_exemption() {
    let root = repo_root();
    let lints = principle_lints(&root);
    assert!(lints.contains(&"clippy::module_inception".to_string()));
    let problems = lint_exemptions(&root, &lints);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_workspace_crate_inherits_the_principle_lints() {
    assert_eq!(
        members_without_the_lints(&repo_root()),
        Vec::<String>::new(),
        "add `[lints]` with `workspace = true` to each of these crates' manifests"
    );
}

#[test]
fn an_exempted_lint_and_a_member_without_the_lints_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"rigger\"\n\n[workspace]\nmembers = [\".\", \"crates/*\"]\n\n\
         [workspace.lints.rust]\nheld = \"deny\"\n\n[workspace.lints.clippy]\n# a comment = none\n\
         held_too = \"deny\"\n\n[lints]\nworkspace = true\n",
    );
    write_file(
        root,
        "crates/stray/Cargo.toml",
        "[package]\nname = \"rigger-stray\"\n",
    );
    // Assembled, so the attribute is no exemption this file carries.
    let attribute = |lints: &str| format!("#[{}({lints})]\nfn f() {{}}\n", "allow");
    write_file(
        root,
        "src/one.rs",
        &attribute("dead_code, clippy::held_too"),
    );
    write_file(root, "src/other.rs", &attribute("clippy::other, held_too"));
    write_file(root, "tests/split.rs", &attribute("\n    held,\n"));
    assert_eq!(
        lint_exemptions(root, &principle_lints(root)),
        [
            "src/one.rs:1: exempts `clippy::held_too`; fix the item",
            "tests/split.rs:1: exempts `held`; fix the item",
        ]
    );
    assert_eq!(members_without_the_lints(root), ["rigger-stray"]);
}

// ---------------------------------------------------------------------------------------------
// Rule 4: the core names no gate
// ---------------------------------------------------------------------------------------------

/// The 0-based lines of the Rust source `text` that begin inside a string literal an earlier
/// line opened, read off the one lexer's literal tokens: a literal starting on 1-based line `L`
/// that crosses `k` newlines makes 1-based lines `L+1..=L+k` begin inside it.
fn lines_inside_a_literal(text: &str) -> BTreeSet<usize> {
    let chars: Vec<char> = text.chars().collect();
    tokenize(&chars)
        .into_iter()
        .filter(|tok| tok.kind == RawKind::Lit)
        .flat_map(|tok| tok.line..tok.line + tok.text.matches('\n').count())
        .collect()
}

/// Every line under `root`'s `src/` and `crates/` holding a banned gate or tool token, as a
/// finding naming its file, line and token. Every file the walk lists is read, of any
/// extension, tracked or not, as lossy UTF-8; only a `.rs` file holds a string literal, so only
/// it can hold the YAML key form.
fn gate_token_lines(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    for file in files_under(root, &["src", "crates"]) {
        let path = root.join(&file);
        let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {file}: {e}"));
        let text = String::from_utf8_lossy(&bytes);
        let in_string = if path.extension().is_some_and(|ext| ext == "rs") {
            lines_inside_a_literal(&text)
        } else {
            BTreeSet::new()
        };
        for (at, line) in text.lines().enumerate() {
            if let Some(shape) = gate_name_in(line, in_string.contains(&at)) {
                out.push(Finding {
                    file: file.clone(),
                    line_no: at + 1,
                    shape,
                    line_text: line.to_string(),
                });
            }
        }
    }
    out
}

#[test]
fn the_core_names_no_gate() {
    assert_real_tree_clean(
        gate_token_lines,
        "rule 4 (a gate is a command the workflow wires into a stage; name the generic mechanism)",
        "lines under src/ or crates/ naming a gate or its tool",
    );
}

/// `file:line: token` for each of `findings`, the shape a fixture pins.
fn located(findings: &[Finding]) -> Vec<String> {
    findings
        .iter()
        .map(|f| format!("{}:{}: {}", f.file, f.line_no, f.shape))
        .collect()
}

#[test]
fn a_file_naming_a_gate_is_reported_by_file_and_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(
        root,
        "src/fixture.rs",
        concat!(
            "// cargo-mutants\n",
            "let a = \"cargo mutants\";\n",
            "let b = \"sh .rigger/gates/mutation.sh\";\n",
            "let c = \"/cache/rigger-mutants\";\n",
            "let d = \"echo $MUTANTS\";\n",
            "const MUTATION_GATE_ID: u8 = 0;\n",
            "let e = \"mutation\";\n",
            "let f = \"gate:mutation\";\n",
            "let q = '\"';\n",
            "let y = \"gates:\n",
            "  mutation:\n",
            "  sweep mutation: no\n",
            "\";\n",
            "let cfg = BuildConfig {\n",
            "    mutation: Some(on),\n",
            "};\n",
            "let inline = \"build:\\n  mutation: on\\n\";\n",
            "let p = UNIT_MUTANTS_PREFIX;\n",
            "let m = MUTANTS_DIR;\n",
            "// \"\n",
            "mutation: after_a_line_comment\n",
            "/* \"\n",
            "mutation: in_a_block_comment */\n",
            "let r = br#\"\n",
            "   mutation: raw\n",
            "\"#;\n",
            "fn g<'a>(x: &'a str) {}\n",
            "mutation: after_a_lifetime\n",
            "let rr = \"a\\\n",
            "mutation: continued\";\n",
            "// cargo-mutants twice, and \"mutation\" too\n",
        ),
    );
    write_file(
        root,
        "crates/rigger-x/src/lib.rs.orig",
        "x = \"\n  mutation: on\n\"\nMUTANTS\n",
    );
    fs::write(root.join("src/blob.bin"), b"\xff rigger-mutants\n").unwrap();
    write_file(root, "tests/outside.rs", "// cargo-mutants\n");
    write_file(root, "docs/outside.md", "cargo-mutants\n");
    assert_eq!(
        located(&gate_token_lines(root)),
        vec![
            "src/blob.bin:1: rigger-mutants",
            "src/fixture.rs:1: cargo-mutants",
            "src/fixture.rs:2: cargo mutants",
            "src/fixture.rs:3: mutation.sh",
            "src/fixture.rs:4: rigger-mutants",
            "src/fixture.rs:5: MUTANTS",
            "src/fixture.rs:6: MUTATION_GATE_ID",
            "src/fixture.rs:7: \"mutation\"",
            "src/fixture.rs:8: gate:mutation",
            "src/fixture.rs:11: mutation:",
            "src/fixture.rs:25: mutation:",
            "src/fixture.rs:30: mutation:",
            "src/fixture.rs:31: cargo-mutants",
            "crates/rigger-x/src/lib.rs.orig:4: MUTANTS",
        ]
    );
}

#[test]
fn a_tree_naming_no_gate_reports_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(
        root,
        "src/clean.rs",
        "let a = \"sweep\";\nlet b = \"x\ny\n\";\nlet c = MUTANTS_DIR;\n",
    );
    write_file(root, "crates/rigger-x/src/notes.md", "a mutation sweep\n");
    assert_eq!(located(&gate_token_lines(root)), Vec::<String>::new());
}

#[test]
fn mutants_is_banned_only_as_a_whole_word() {
    for (line, held) in [
        ("MUTANTS", true),
        ("$MUTANTS", true),
        ("\"MUTANTS\"", true),
        ("x MUTANTS y", true),
        ("UNIT_MUTANTS_PREFIX", false),
        ("MUTANTS_DIR", false),
        ("XMUTANTS", false),
        ("MUTANTS9", false),
        ("MUTANTS_DIR and $MUTANTS", true),
        ("mutants", false),
    ] {
        assert_eq!(holds_whole_word(line, GATE_WORD), held, "{line:?}");
    }
}

/// Rule 4 over the REAL core tree, copied byte for byte under a fresh root with four injections:
/// a YAML gate key on a line of the real conductor source that begins inside its first
/// escaped-newline string continuation, the same key leading the line that opens that literal and
/// on the line just after it closes (both outside it, so never reported), and a tool token appended
/// to the last non-`.rs` file the
/// `crates/` walk lists. Exactly the two banned lines are reported, at their file and line, so the
/// real-tree check above is not vacuous (the walk reads every real file of any extension at its
/// real path) and the lexer keeps its line count aligned across the real source's literals,
/// comments and lifetimes. The injection points are found from the text alone (a line ending in
/// a backslash continues a string), never from the lexer under test.
#[test]
fn the_real_core_tree_with_injected_gate_names_reports_exactly_the_banned_lines() {
    let real = repo_root();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut listed = BTreeMap::new();
    for top in ["src", "crates"] {
        let rels = files_under(&real, &[top]);
        for rel in &rels {
            let to = root.join(rel);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(real.join(rel), &to).unwrap();
        }
        listed.insert(top, rels);
    }

    let conductor = CONDUCTOR_RS;
    let text = fs::read_to_string(root.join(conductor)).unwrap();
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let continues = |at: usize| {
        let line = lines[at].trim_end();
        line.ends_with('\\') && !line.trim_start().starts_with("//")
    };
    let opening = (0..lines.len())
        .find(|&at| continues(at))
        .expect("the real conductor source holds an escaped-newline string continuation");
    let inside = opening + 1;
    let closing = (inside..lines.len()).find(|&at| !continues(at)).unwrap();
    assert!(
        lines[closing].contains('"'),
        "line {} of {conductor} closes the literal: {:?}",
        closing + 1,
        lines[closing]
    );
    let opened_by_the_key = format!("mutation: {}", lines[opening].trim_start());
    lines[opening] = &opened_by_the_key;
    lines.insert(closing + 1, "mutation: injected_after_the_literal\n");
    lines.insert(inside, "mutation: injected\n");
    write_file(root, conductor, &lines.concat());

    let last_other = listed["crates"]
        .iter()
        .rev()
        .find(|rel| !rel.ends_with(".rs"))
        .expect("the crates/ walk lists a file that is not Rust source")
        .clone();
    let mut tail = fs::read(root.join(&last_other)).unwrap();
    if !tail.is_empty() && !tail.ends_with(b"\n") {
        tail.push(b'\n');
    }
    let appended_at = tail.iter().filter(|&&b| b == b'\n').count() + 1;
    tail.extend_from_slice(b"rigger-mutants\n");
    fs::write(root.join(&last_other), tail).unwrap();

    assert_eq!(
        located(&gate_token_lines(root)),
        vec![
            format!("{conductor}:{}: mutation:", inside + 1),
            format!("{last_other}:{appended_at}: rigger-mutants"),
        ]
    );
}

/// THE STREAMS A MOVE COPIES ARE THE STREAMS THERE ARE (spec 217): a stream's name is declared as a
/// `STREAM` constant, and these are all of them. The run's and the canary's are what `streams_of` in
/// `crates/rigger-persistence/src/record_move.rs` copies, beside a critique's, a run's in a namespace
/// of its own; the progress stream is of the clone's `progress.db`, which a move starts afresh.
#[test]
fn each_stream_of_a_projects_record_is_one_a_move_copies() {
    let declared: Vec<String> = production_sources(&repo_root())
        .into_iter()
        .filter(|(_, text)| production_part(text).contains("pub const STREAM: &str"))
        .map(|(rel, _)| rel)
        .collect();
    assert_eq!(
        declared,
        ["canary", "progress", "run"].map(|of| format!("crates/rigger-domain/src/{of}.rs")),
        "a stream this list does not hold: where it is of the project's record, a move leaves it \
         behind until `streams_of` names it"
    );
}
