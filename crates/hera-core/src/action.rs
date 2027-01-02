use crate::state::ConnId;

/// An effect the router asks the host to perform. The router itself does no I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send raw framed bytes to the plugin on connection `ConnId`.
    ToPlugin(ConnId, Vec<u8>),
    /// Perform a Matrix-side effect that no plugin asked for, such as the refusal of a command.
    /// No plugin gets a response.
    Matrix(MatrixAction),
    /// Perform a Matrix-side effect on behalf of a plugin. The router does not know if the host
    /// can take the action, so the host sends the response: `ok` when it accepts the action,
    /// and the failure `busy` when it cannot take it now.
    Send {
        /// The connection the action is for (and whose response goes back to).
        conn: ConnId,
        /// The action keyword to echo in the response.
        did: String,
        /// The effect to perform.
        action: MatrixAction,
    },
    /// Run a property-store operation on behalf of a plugin.
    Property {
        /// The connection the operation is for (and whose response goes back to).
        conn: ConnId,
        /// The action keyword to echo in the response.
        did: String,
        /// The store operation to perform.
        op: PropertyOp,
    },
    /// Look up the members of a room on behalf of a plugin. The router cannot answer this from its
    /// own state, so the host asks the Matrix transport and sends the response.
    MembersQuery {
        /// The connection the query is for (and whose response goes back to).
        conn: ConnId,
        /// The action keyword to echo in the response.
        did: String,
        /// The room whose members to list.
        room: String,
    },
    /// Close the connection `ConnId` (e.g. after a protocol violation).
    CloseConnection(ConnId),
}

/// A Matrix-side effect the host should carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatrixAction {
    /// Send a plain-text message to a room.
    Message {
        /// Target room id.
        room: String,
        /// Plain-text body.
        body: String,
    },
    /// Send a message with both plain and HTML-formatted bodies.
    MessageFormatted {
        /// Target room id.
        room: String,
        /// Plain-text fallback body.
        plain: String,
        /// HTML-formatted body.
        html: String,
    },
    /// Send a reply referencing another event.
    Reply {
        /// Target room id.
        room: String,
        /// Event id this message replies to.
        in_reply_to: String,
        /// Reply body.
        body: String,
    },
    /// React to an event with an emoji.
    React {
        /// Target room id.
        room: String,
        /// Event id to react to.
        target: String,
        /// The reaction emoji.
        emoji: String,
    },
    /// Redact (delete) an event.
    Redact {
        /// Target room id.
        room: String,
        /// Event id to redact.
        target: String,
        /// Optional reason for the redaction.
        reason: Option<String>,
    },
}

/// A property-store operation requested by a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyOp {
    /// Read the value at `key`.
    Get {
        /// The property key.
        key: String,
    },
    /// Write `value` at `key`.
    Set {
        /// The property key.
        key: String,
        /// The value to store.
        value: String,
    },
    /// Delete the value at `key`.
    Delete {
        /// The property key.
        key: String,
    },
    /// List keys under `prefix`.
    Keys {
        /// The key prefix to enumerate.
        prefix: String,
    },
}
