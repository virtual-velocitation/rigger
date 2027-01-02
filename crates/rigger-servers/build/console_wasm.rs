//! Spec 93 criterion 3, THE BUILD EMBEDS IT: the pure decision logic behind `build.rs`'s
//! nested `wasm32-unknown-unknown` cross-compile of `crates/rigger-console-wasm`, extracted into
//! its own file so it can be proven from a test binary via the same `#[path]` inclusion
//! `build/gitsemver.rs` and `build/watch.rs` already established - a build script cannot be
//! exercised by `cargo test` directly (it is compiled and run as its own crate before the
//! package builds, never linked into a test binary).
//!
//! Three seams live here:
//!
//! - [`watched_files`]: what the build script tells cargo to watch, read from the dep-info the
//!   nested build writes beside its artifact ([`workspace_sources`]), so that "the script reruns
//!   only when a `core` module or the member crate changes" (spec 93 Design, THE BUILD) holds
//!   for exactly the files the core compiles: a gate's sweep over an unrelated `store`-only file
//!   (e.g. `conductor.rs`) never re-triggers the cross-compile.
//! - [`target_installed`]: whether the `wasm32-unknown-unknown` target is installed, checked
//!   BEFORE attempting the nested build at all - by looking for the target's standard-library
//!   directory under the resolved rustc sysroot, the same directory `rustup target add`
//!   populates and `rustup target remove` empties. This is toolchain-manager-agnostic and
//!   immune to rustc/cargo's own diagnostic wording changing across versions, unlike matching
//!   on a failed build's stderr text.
//! - [`missing_target_message`]: the exact failure text (spec 93 Design, THE BUILD: "the
//!   build fails with a message that names the exact command, `rustup target add
//!   wasm32-unknown-unknown`").
//!
//! [`build_wasm_artifact`] is the one nested-cargo-invocation seam itself, shared between
//! `build.rs`'s production use and an opt-in periphery test that reproduces the same command
//! independently and compares its output byte-for-byte against the embedded artifact - never
//! two independent implementations of the same subprocess command.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The workspace files a cargo dep-info names as compiled, relative to the workspace root:
/// [`build_wasm_artifact`] has cargo write those relative, so an absolute path is a file outside
/// the workspace. Each line is `target: file file ...`, a space inside a path escaped `\ `.
pub fn workspace_sources(dep_info: &str) -> BTreeSet<PathBuf> {
    dep_info
        .lines()
        .filter_map(|line| line.split_once(": "))
        .flat_map(|(_, files)| {
            files
                .replace("\\ ", "\0")
                .split_whitespace()
                .map(|file| PathBuf::from(file.replace('\0', " ")))
                .collect::<Vec<_>>()
        })
        .filter(|file| file.is_relative())
        .collect()
}

/// Every file of the workspace at `project_root` whose change can change `artifact`: the sources
/// its dep-info names, the manifest of each crate they belong to, the workspace's own, and
/// `Cargo.lock`, which is where a change outside the workspace (a registry crate) shows.
pub fn watched_files(project_root: &Path, artifact: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let dep_info = artifact.with_extension("d");
    let text = std::fs::read_to_string(&dep_info).map_err(|e| {
        format!(
            "reading {}, which names the files to watch: {e}",
            dep_info.display()
        )
    })?;
    let mut files = workspace_sources(&text);
    if files.is_empty() {
        return Err(format!(
            "{} names no file of this workspace, so nothing would rebuild the module",
            dep_info.display()
        ));
    }
    let manifests: Vec<PathBuf> = files
        .iter()
        .flat_map(|file| file.ancestors().skip(1))
        .map(|dir| dir.join("Cargo.toml"))
        .filter(|manifest| project_root.join(manifest).is_file())
        .collect();
    files.extend(manifests);
    files.insert(PathBuf::from("Cargo.lock"));
    Ok(files.iter().map(|file| project_root.join(file)).collect())
}

/// True when `target`'s standard-library directory exists under `sysroot` - the directory
/// `rustup target add <target>` populates and `rustup target remove <target>` empties. A
/// toolchain-manager-agnostic, version-independent signal: it works the same whether the
/// target was installed via rustup, a distro package, or a vendored sysroot, and it never
/// depends on matching rustc/cargo's own diagnostic wording (which changes across versions).
pub fn target_installed(sysroot: &Path, target: &str) -> bool {
    sysroot
        .join("lib")
        .join("rustlib")
        .join(target)
        .join("lib")
        .is_dir()
}

/// The exact failure text for a missing `target` (spec 93 Design, THE BUILD: "the build
/// fails with a message that names the exact command, `rustup target add
/// wasm32-unknown-unknown`; it never skips the module silently"). A free function so a test
/// can assert its wording without spawning rustc or cargo at all.
pub fn missing_target_message(target: &str) -> String {
    format!(
        "rigger-console-wasm failed to cross-compile for `{target}` (spec 93 criterion 3): the \
         target is not installed on this toolchain. Install it with:\n\n    rustup target add {target}\n\n\
         This is an operator/CI prerequisite - no rigger unit installs it for you."
    )
}

/// The nested build's target directory: one beside the outer build's `build` directory, which
/// every variant of this build script shares (clippy's, a test build's, each feature set's), so
/// one target directory builds the module once. Runs that meet there wait on the nested cargo's
/// own lock.
pub fn nested_target_dir(out_dir: &Path) -> PathBuf {
    // Cargo names a build script no shared directory, so this walks up from OUT_DIR
    // (`build/<package>-<hash>/out` or `build/<package>/<hash>/out`), and stays in it when no
    // `build` is there.
    out_dir
        .ancestors()
        .skip(2)
        .take(2)
        .find(|dir| dir.ends_with("build"))
        .and_then(Path::parent)
        .unwrap_or(out_dir)
        .join("rigger-console-wasm-target")
}

/// Cross-compile `crates/rigger-console-wasm` for `target` in release mode, `--locked`, into its
/// own `target_dir` (never the caller's shared build cache/lock), with the caller's own
/// `RUSTFLAGS` (plain and encoded) and rustc wrapper cleared so neither can leak into the
/// nested compile. `cargo`
/// is the resolved cargo binary (build scripts get this via the `CARGO` env var; a plain
/// invocation passes `"cargo"`). Returns the produced `.wasm` artifact's path on success, or
/// the nested command's failure as an `Err` (never a panic, so a caller - `build.rs` or a
/// test - decides how to report it).
pub fn build_wasm_artifact(
    project_root: &Path,
    cargo: &str,
    target: &str,
    target_dir: &Path,
) -> Result<PathBuf, String> {
    let mut cmd = Command::new(cargo);
    cmd.args([
        "build",
        "--release",
        "--locked",
        "-p",
        "rigger-console-wasm",
        "--target",
        target,
        "--target-dir",
    ])
    .arg(target_dir)
    .current_dir(project_root)
    // Cleared, not merely removed: a config-file-set `build.rustc-wrapper` (this
    // project's own `.cargo/config.toml` sets one) is NOT undone by removing the env
    // var, since cargo would just fall back to reading the config file - only an
    // explicit empty-string override clears it (verified empirically against this
    // exact config file).
    .env("RUSTC_WRAPPER", "")
    .env("RUSTC_WORKSPACE_WRAPPER", "")
    .env_remove("RUSTFLAGS")
    // Cargo sets this in every build script's environment to the OUTER host build's flags
    // and a nested cargo reads it ahead of `RUSTFLAGS`, so a host-only flag (a linker
    // choice such as `-fuse-ld=mold`) would otherwise reach the wasm link and fail it.
    .env_remove("CARGO_ENCODED_RUSTFLAGS")
    // The dep-info names this workspace's files relative to its root, whatever the
    // operator's own cargo configuration says (see `workspace_sources`).
    .env("CARGO_BUILD_DEP_INFO_BASEDIR", ".");

    // THE LEAK THIS CLOSES (found by running the real nested build, not reasoned about):
    // this function is called from INSIDE `rigger`'s own build script, a process Cargo
    // already populated with `CARGO_FEATURE_<NAME>=1` for every one of the OUTER build's
    // own active features (e.g. `CARGO_FEATURE_STORE=1` for a default build) - and,
    // unlike `OUT_DIR`/`PROFILE`/`CARGO_MANIFEST_DIR` (which Cargo unconditionally
    // OVERWRITES for every build script it spawns), `CARGO_FEATURE_*` is only ever
    // ADDED for a package's actually-active features, never explicitly cleared for an
    // inactive one. `std::process::Command` inherits the parent's environment by
    // default, so without this scrub the nested cargo process (and, transitively, ITS
    // OWN build-script invocations) inherits the outer build's `CARGO_FEATURE_STORE=1`
    // ALONGSIDE the correctly-resolved `CARGO_FEATURE_CORE=1` for `rigger-console-wasm`'s
    // default `core` lane - which means
    // `rigger`'s build script sees BOTH set inside the nested build too, evaluates
    // `needs_wasm` true again, and spawns ANOTHER nested build inside itself: genuine,
    // unbounded recursion (observed in practice terminating only when a `--target-dir`
    // path nested deep enough hit the OS argv-length limit). Scrubbing every inherited
    // `CARGO_FEATURE_*` name gives the nested invocation a clean slate that reflects
    // ONLY what `rigger-console-wasm`'s own manifest declares, regardless of which features
    // happened to be active in whatever process is calling this function.
    for (key, _) in std::env::vars() {
        if key.starts_with("CARGO_FEATURE_") {
            cmd.env_remove(key);
        }
    }

    let status = cmd
        .status()
        .map_err(|e| format!("spawning `{cargo} build ... --target {target}`: {e}"))?;
    if !status.success() {
        return Err(format!(
            "nested `{cargo} build -p rigger-console-wasm --target {target}` failed ({status})"
        ));
    }
    Ok(target_dir
        .join(target)
        .join("release")
        .join("rigger_console_wasm.wasm"))
}
