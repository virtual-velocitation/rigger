//! Rigger's process adapters, ring 3 of the workspace: the one process-spawn interface every child
//! is built through, the one interface every fact about a running process is read through, the
//! reaper that ends processes rooted inside a directory, the read-only check for a process still
//! holding a directory, the machine-wide
//! build-slot budget, the default width of a parallel walk, the whole-line writer for a stream other processes share, the
//! escaping of text for XML and HTML, the keep-awake adapter behind the domain's
//! `SleepHold` interface, the login-start adapter a run registers its relaunch with, the detached
//! start of a process that outlives its starter, the trigger an interactive interrupt fires, the
//! names, liveness markers and scratch of a spawn's files, whether a failed read found no file, and
//! the one read each of the user's home directory, of the machine's name and of whether a clone on it
//! still stands. They know
//! `std::process`, the filesystem, threads and the host's OS facilities; the root `rigger` crate
//! re-exports every public module but `file_absence`, `file_trust`, `home`, `host`, `spawn_files` and
//! `xml_text` under its own name, and shows `spawn_files` as the file half of `rigger::liveness`.

#[cfg(any(feature = "store", not(feature = "core")))]
pub mod budget;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod child_tree;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod detached;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod file_absence;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod file_trust;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod gate_socket;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod holders;
pub mod home;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod host;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod interrupt;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod keep_awake;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod login_start;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod os_process;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod parallel;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod reap;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod spawn_files;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod subprocess;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod whole_line;
/// The Win32 conversions the Windows adapters of `gate_socket` and `os_process` share.
#[cfg(all(windows, any(feature = "store", not(feature = "core"))))]
mod win32;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod xml_text;

pub use home::home_dir;

// The parameterised-test macro the moved tests name by its historical `crate::` path. Every
// module whose tests expand it is store-gated, so it is imported where those modules compile.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::test_cases;

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests, compiled
/// here from the same file. They name the crate as `rigger::...`, which
/// `extern crate self as rigger` makes resolve to this crate, whose modules sit at the same
/// paths the root facade re-exports them under. Only the store-gated modules' tests use them, so
/// they compile where those modules do.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
extern crate self as rigger;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/host.rs"]
mod host_fixtures;
/// The fake buses the Linux keep-awake adapter's tests share with this crate's graphical-session
/// suite, compiled where that adapter is.
#[cfg(all(
    test,
    target_os = "linux",
    any(feature = "store", not(feature = "core"))
))]
#[path = "../../../tests/common/fixtures/keep_awake.rs"]
mod keep_awake_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/whole_line.rs"]
mod whole_line_fixtures;
/// The FIFO witness the ends' tests read a fixture's process tree through, the one the root
/// crate's tests read a session's through.
#[cfg(all(test, unix, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code)]
#[path = "../../../tests/common/witness.rs"]
mod witness_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod test_support {
    pub use crate::host_fixtures::*;
    #[cfg(target_os = "linux")]
    pub use crate::keep_awake_fixtures::*;
    pub use crate::whole_line_fixtures::*;
    #[cfg(unix)]
    pub use crate::witness_fixtures::*;
}
