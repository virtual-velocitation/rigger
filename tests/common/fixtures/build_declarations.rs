//! The `build.env` declarations the tests of the domain's `BuildEnv` share with every other
//! crate's: one a site resolves, and every one the check refuses.

/// The criterion's declaration: `B` over the site's build cache, `J` the jobs cap, `L` a literal.
pub const DECLARED_BJL: [(&str, &str); 3] =
    [("B", "{build_cache}/x"), ("J", "{jobs}"), ("L", "lit")];

/// The `build` block declaring `pairs` under `build.env`, with `build.jobs` set to `jobs` and
/// every other key at its default.
pub fn build_declaring(pairs: &[(&str, &str)], jobs: u32) -> rigger_domain::config::BuildConfig {
    rigger_domain::config::BuildConfig {
        env: pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        jobs,
        ..Default::default()
    }
}

/// One `build.env` entry the check refuses, and the refusal, which names the variable.
pub struct RefusedDeclaration {
    pub name: &'static str,
    pub value: &'static str,
    pub message: &'static str,
}

/// Every refused `build.env` entry: a name that is not a variable name, each name rigger sets
/// itself and one of them in another letter case, an unknown placeholder and a stray brace.
pub const REFUSED_DECLARATIONS: &[RefusedDeclaration] = &[
    refused(
        "9B",
        "lit",
        "build.env: \"9B\" is not a variable name; a name is a letter or underscore followed by letters, digits and underscores",
    ),
    refused(
        "B-1",
        "lit",
        "build.env: \"B-1\" is not a variable name; a name is a letter or underscore followed by letters, digits and underscores",
    ),
    refused(
        "",
        "lit",
        "build.env: \"\" is not a variable name; a name is a letter or underscore followed by letters, digits and underscores",
    ),
    refused(
        "É",
        "lit",
        "build.env: \"É\" is not a variable name; a name is a letter or underscore followed by letters, digits and underscores",
    ),
    refused(
        "RIGGER_STORE_FENCE_DIR",
        "lit",
        "build.env: RIGGER_STORE_FENCE_DIR is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_GATE_SCRATCH",
        "lit",
        "build.env: RIGGER_GATE_SCRATCH is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_RUN_BASE",
        "lit",
        "build.env: RIGGER_RUN_BASE is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_RUN_BRANCH",
        "lit",
        "build.env: RIGGER_RUN_BRANCH is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_RUN",
        "lit",
        "build.env: RIGGER_RUN is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_CLONE",
        "lit",
        "build.env: RIGGER_CLONE is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_HOST",
        "lit",
        "build.env: RIGGER_HOST is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_ORCHESTRATOR",
        "lit",
        "build.env: RIGGER_ORCHESTRATOR is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_SPAWN",
        "lit",
        "build.env: RIGGER_SPAWN is set by rigger itself; declare another name",
    ),
    refused(
        "rigger_spawn",
        "lit",
        "build.env: rigger_spawn is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_GATE_SOCKET",
        "lit",
        "build.env: RIGGER_GATE_SOCKET is set by rigger itself; declare another name",
    ),
    refused(
        "KURRENTDB_CONN",
        "lit",
        "build.env: KURRENTDB_CONN is set by rigger itself; declare another name",
    ),
    refused(
        "CLAUDE_CODE_OAUTH_TOKEN",
        "lit",
        "build.env: CLAUDE_CODE_OAUTH_TOKEN is set by rigger itself; declare another name",
    ),
    refused(
        "RIGGER_CLAUDE_CODE_OAUTH_TOKEN",
        "lit",
        "build.env: RIGGER_CLAUDE_CODE_OAUTH_TOKEN is set by rigger itself; declare another name",
    ),
    refused(
        "B",
        "{cache}",
        "build.env: B: unknown placeholder {cache} in \"{cache}\"; a value knows {build_cache} and {jobs}, and {{ and }} for a literal brace",
    ),
    refused(
        "B",
        "a{}b",
        "build.env: B: unknown placeholder {} in \"a{}b\"; a value knows {build_cache} and {jobs}, and {{ and }} for a literal brace",
    ),
    refused(
        "J",
        "{JOBS}",
        "build.env: J: unknown placeholder {JOBS} in \"{JOBS}\"; a value knows {build_cache} and {jobs}, and {{ and }} for a literal brace",
    ),
    refused(
        "B",
        "{build_cache",
        "build.env: B: a stray brace in \"{build_cache\"; write {{ or }} for a literal brace",
    ),
    refused(
        "B",
        "a}b",
        "build.env: B: a stray brace in \"a}b\"; write {{ or }} for a literal brace",
    ),
    refused(
        "B",
        "{{build_cache}",
        "build.env: B: a stray brace in \"{{build_cache}\"; write {{ or }} for a literal brace",
    ),
    refused(
        "B",
        "{a{jobs}}",
        "build.env: B: a stray brace in \"{a{jobs}}\"; write {{ or }} for a literal brace",
    ),
    refused(
        "B",
        "}}}",
        "build.env: B: a stray brace in \"}}}\"; write {{ or }} for a literal brace",
    ),
];

const fn refused(
    name: &'static str,
    value: &'static str,
    message: &'static str,
) -> RefusedDeclaration {
    RefusedDeclaration {
        name,
        value,
        message,
    }
}
