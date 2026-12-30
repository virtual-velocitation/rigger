//! The one read of this machine's name, which with a clone's path says which clone a record is of,
//! and of whether that clone still stands.

use std::path::Path;

/// This machine's name as its OS gives it: the node name on unix, and on Windows the computer name
/// every process is started with, empty where none is set.
pub fn host_name() -> String {
    std::cfg_select! {
        unix => { rustix::system::uname().nodename().to_string_lossy().into_owned() }
        _ => { std::env::var("COMPUTERNAME").unwrap_or_default() }
    }
}

/// Whether `host`, the name a clone is known by, is this machine's.
pub fn is_this_machine(host: &str) -> bool {
    host == host_name()
}

/// Whether the clone at `path` on the machine `host` is gone, so that its runs can never go on
/// (spec 215): only where `host` is this machine and nothing stands at `path`. One on another
/// machine, and one whose path cannot be read, may stand.
pub fn clone_is_gone(path: &str, host: &str) -> bool {
    is_this_machine(host) && matches!(Path::new(path).try_exists(), Ok(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On unix the name is the one the machine's own tool prints.
    #[cfg(unix)]
    #[test]
    fn on_unix_the_name_is_the_one_uname_prints() {
        let out = std::process::Command::new("uname").arg("-n").output();
        let printed = String::from_utf8(out.unwrap().stdout).unwrap();
        assert_eq!(format!("{}\n", host_name()), printed);
    }

    /// A CLONE THAT IS GONE (spec 215): given the path and the host a run's start names, then its clone
    /// is gone only where that host is this machine and nothing stands at the path: one on another
    /// host, and one whose path this machine cannot ask about, stand.
    #[test]
    fn a_clone_is_gone_only_where_its_own_host_finds_nothing_at_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let here = host_name();
        let elsewhere = format!("not-{here}");
        let rows = [
            (
                "a clone that stands",
                dir.path().to_path_buf(),
                &here,
                false,
            ),
            ("nothing at its path", dir.path().join("gone"), &here, true),
            (
                "nothing here at another host's path",
                dir.path().join("gone"),
                &elsewhere,
                false,
            ),
            (
                "a path that cannot be asked",
                // Every OS refuses a path that holds a NUL.
                dir.path().join("a\0path"),
                &here,
                false,
            ),
        ];
        for (case, path, host, gone) in rows {
            assert_eq!(clone_is_gone(path.to_str().unwrap(), host), gone, "{case}");
        }
    }
}
