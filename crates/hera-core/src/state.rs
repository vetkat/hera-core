use std::collections::{BTreeMap, BTreeSet};

// The types of a connection are in `hera-conn`, with the steps on the map of connections that
// Verus proves.
pub use hera_conn::{CommandReg, ConnId, Connection};

/// The router's entire mutable state. Pure data, with no I/O handles.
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
