use crate::state::ConnId;

/// An event fed into the router's [`crate::router::decide`] function.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// A plugin opened a connection.
    PluginConnected(ConnId),
    /// A plugin's connection closed.
    PluginDisconnected(ConnId),
    /// A plugin sent a request on its connection.
    PluginRequest(ConnId, hera_proto::message::Request),
    /// Something happened on the Matrix side.
    Matrix(MatrixInput),
}

/// A Matrix-originated event delivered to the router.
#[derive(Debug, Clone, PartialEq)]
pub enum MatrixInput {
    /// A message was posted in a room.
    Message {
        /// Room id the message was posted in.
        room: String,
        /// Sender's Matrix id.
        sender: String,
        /// Plain-text body.
        body: String,
        /// The message's event id.
        event_id: String,
        /// HTML-formatted body, if the message had one.
        formatted_html: Option<String>,
        /// The thread root event id, if the message is in a thread.
        thread_root: Option<String>,
    },
    /// A reaction was added to an event.
    Reaction {
        /// Room id the reaction occurred in.
        room: String,
        /// Sender's Matrix id.
        sender: String,
        /// The event the reaction targets.
        target_event_id: String,
        /// The reaction emoji.
        emoji: String,
    },
    /// An event was redacted.
    Redaction {
        /// Room id the redaction occurred in.
        room: String,
        /// Sender's Matrix id.
        sender: String,
        /// The event id that was redacted.
        redacted_event_id: String,
    },
    /// The Matrix client connected/synced.
    Connected,
    /// The Matrix client disconnected.
    Disconnected,
}
