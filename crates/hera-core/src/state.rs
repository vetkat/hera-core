use std::collections::{BTreeMap, BTreeSet};

/// A plugin connection's unique id within the router.
pub type ConnId = u64;

/// Dispatch constraints registered for a plugin command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandReg {
    /// Only admins may invoke this command.
    pub admin_only: bool,
    /// If set, the command is only dispatched in these rooms.
    pub rooms: Option<BTreeSet<String>>,
}

/// Per-connection state for one plugin.
#[derive(Debug, Clone, Default)]
pub struct Connection {
    /// The plugin's self-declared id, set once it authenticates.
    pub plugin_id: Option<String>,
    /// Whether the plugin has completed the `hello` handshake.
    pub authed: bool,
    /// Event names the plugin is subscribed to.
    pub subscriptions: BTreeSet<String>,
    /// Commands the plugin has registered, keyed by keyword.
    pub commands: BTreeMap<String, CommandReg>,
}

/// The router's entire mutable state. Pure data — no I/O handles.
#[derive(Debug, Clone, Default)]
pub struct RouterState {
    /// Shared secret a plugin must present in its `hello`.
    pub plugin_token: String,
    /// Prefix that marks a Matrix message as a command (e.g. `!`).
    pub command_prefix: String,
    /// Matrix ids with admin privileges.
    pub admins: BTreeSet<String>,
    /// The room ids of the rooms that the bot works in. It is an allow-list: the router gives no
    /// action for an event of another room, and refuses a request for one. An empty set allows
    /// no room.
    pub rooms: BTreeSet<String>,
    /// Values a plugin may read with the `config` request. Every authenticated plugin can read
    /// every entry, so the host must put no secret here.
    pub config: BTreeMap<String, String>,
    /// Active plugin connections, keyed by id.
    pub connections: BTreeMap<ConnId, Connection>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_state_is_empty() {
        let s = RouterState::default();
        assert!(s.connections.is_empty());
        assert!(s.admins.is_empty());
    }
}
