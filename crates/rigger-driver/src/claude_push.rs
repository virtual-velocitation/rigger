//! The push of Claude Code (spec 226), the [`HostPush`] of the host whose sessions take one from an attached
//! server, which it calls a channel: a server that declares the capability sends a notification, and an idle
//! session begins a turn on it. A session takes none unless it was started for it ([`start_command`]), a headless
//! one never does, and the host answers nothing either way.

use rigger_domain::messages::HostPush;
use serde_json::{json, Value};

use crate::hooks::MCP_SERVER_NAME;

/// What Claude Code names itself to a server it attaches.
const CLIENT: &str = "claude-code";

/// How Claude Code takes a push.
pub struct ClaudePush;

impl HostPush for ClaudePush {
    fn offered(&self, client: &str) -> Option<Value> {
        (client == CLIENT).then(|| json!({"claude/channel": {}}))
    }

    fn pushed(&self, notice: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/claude/channel",
            "params": {"content": notice},
        })
    }
}

/// The command that starts a session which takes what rigger's server pushes, given at each start. The flag is
/// the one for a server the host does not list as an approved channel, and names it as `rigger setup`
/// registers it. The seat's brief (`seat.md`) and the handbook's tools-and-context page are plain text and spell
/// it by hand, so a change here is made there too.
pub fn start_command() -> String {
    format!("claude --dangerously-load-development-channels server:{MCP_SERVER_NAME}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PUSH IS OFFERED TO CLAUDE CODE ALONE, by the very name it gives itself.
    #[test]
    fn a_push_is_offered_to_claude_code_alone() {
        let channel = Some(json!({"claude/channel": {}}));
        for (client, offered) in [
            ("claude-code", channel),
            ("claude-code-2", None),
            ("claude", None),
            ("Claude-Code", None),
            ("", None),
        ] {
            assert_eq!(ClaudePush.offered(client), offered, "{client:?}");
        }
    }
}
