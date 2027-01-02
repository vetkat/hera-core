//! The error type of the crate.

/// The text of the failure that the core gives when its queue of sends is full. It is part of
/// the wire protocol.
const BUSY: &str = "busy";

/// Why a call of this crate did not succeed.
///
/// [`Error::is_fatal`] tells if the client is still usable. [`Error::is_busy`] tells if the
/// plugin can send the same request again later.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A read or a write failed. The client is not usable after it.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The core closed the connection. The client is not usable after it.
    #[error("the core closed the connection")]
    Closed,
    /// The connection ended with no response to the hello. The core gives no reason.
    #[error(
        "the core refused the hello and gave no reason. The causes: the token is wrong, \
         the plugin id is empty or has a dot, another connection has the plugin id, \
         the hello is larger than 4096 bytes, or the core has 64 connections"
    )]
    Refused,
    /// The core sent bytes that are not a frame, a response or an event, or a response to
    /// another request. The client is not usable after it.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The events that wait in the client hold more bytes than the limit. The client is not
    /// usable after it.
    #[error("too many events arrived while a request waited for its response")]
    Overrun,
    /// An earlier call failed on the connection, or the plugin cancelled it. Connect again.
    #[error("the client is not usable: an earlier call failed, or the plugin cancelled it")]
    Unusable,
    /// The core answered `success: false`. The client stays usable.
    #[error("the request `{action}` failed: {error}")]
    Failed {
        /// The name of the request.
        action: String,
        /// The text that the core gave.
        error: String,
    },
    /// The request does not fit in a frame. The client sent nothing and stays usable.
    #[error("the request does not fit in a frame")]
    TooLarge,
}

impl Error {
    /// True when the core refused a send or a `members` request because its queue of sends
    /// to the homeserver is full. The plugin can send the request again later.
    pub fn is_busy(&self) -> bool {
        matches!(self, Error::Failed { error, .. } if error == BUSY)
    }

    /// True when the client is not usable after this error. Give the client to
    /// `Connector::reconnect`, or drop it and connect again.
    pub fn is_fatal(&self) -> bool {
        matches!(
            self,
            Error::Io(_) | Error::Closed | Error::Protocol(_) | Error::Overrun | Error::Unusable
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn failed(error: &str) -> Error {
        Error::Failed {
            action: "message".into(),
            error: error.into(),
        }
    }

    #[test]
    fn only_the_failure_busy_is_busy() {
        assert!(failed("busy").is_busy());
        assert!(!failed("not busy").is_busy());
        assert!(!Error::Closed.is_busy());
    }

    #[test]
    fn the_errors_that_end_a_client_are_fatal() {
        let io = Error::Io(std::io::Error::from(std::io::ErrorKind::TimedOut));
        for error in [
            io,
            Error::Closed,
            Error::Protocol("x".into()),
            Error::Overrun,
            Error::Unusable,
        ] {
            assert!(error.is_fatal(), "{error}");
        }
        for error in [failed("busy"), Error::TooLarge, Error::Refused] {
            assert!(!error.is_fatal(), "{error}");
        }
    }

    #[test]
    fn a_refusal_names_its_causes() {
        let text = Error::Refused.to_string();
        for cause in ["token", "plugin id", "4096", "64 connections"] {
            assert!(text.contains(cause), "{text}");
        }
    }
}
