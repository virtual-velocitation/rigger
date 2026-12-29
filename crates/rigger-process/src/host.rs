//! The one read of this machine's name, which with a clone's path says which clone a record is of.

/// This machine's name as its OS gives it: the node name on unix, and on Windows the computer name
/// every process is started with, empty where none is set.
pub fn host_name() -> String {
    std::cfg_select! {
        unix => { rustix::system::uname().nodename().to_string_lossy().into_owned() }
        _ => { std::env::var("COMPUTERNAME").unwrap_or_default() }
    }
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
}
