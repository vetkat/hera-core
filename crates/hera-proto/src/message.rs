use crate::frame::{encode_frame, FrameError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A request from a plugin: an action keyword plus positional parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// The action keyword (wire field `do`, also accepted as `get`).
    #[serde(rename = "do", alias = "get")]
    pub action: String,
    /// Positional parameters for the action.
    #[serde(default)]
    pub params: Vec<Value>,
}

/// A response to a [`Request`]: success flag, optional echoed action / error, and result fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// The action this responds to (echoes the request's `do`), if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub did: Option<String>,
    /// True when the request succeeded.
    pub success: bool,
    /// A human-readable error message when `success` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Arbitrary result fields, flattened into the response object.
    #[serde(flatten)]
    pub result: Map<String, Value>,
}

impl Response {
    /// A successful response echoing the action `did`, with no result fields yet.
    pub fn ok(did: &str) -> Self {
        Self {
            did: Some(did.to_owned()),
            success: true,
            error: None,
            result: Map::new(),
        }
    }

    /// A failure response echoing the action `did` and carrying an `error` message.
    pub fn fail(did: &str, error: &str) -> Self {
        Self {
            did: Some(did.to_owned()),
            success: false,
            error: Some(error.to_owned()),
            result: Map::new(),
        }
    }

    /// Inserts a result field `k` = `v` and returns `self`, in the style of a builder.
    pub fn with(mut self, k: &str, v: Value) -> Self {
        self.result.insert(k.to_owned(), v);
        self
    }
}

/// A server-pushed event: an event name plus positional parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// The event name (e.g. `MESSAGE`).
    pub event: String,
    /// Positional parameters describing the event.
    pub params: Vec<Value>,
}

/// Why a [`Response`] or an [`Event`] did not become a frame.
#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    /// The value did not become JSON text.
    #[error("not JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The JSON text is not a frame. [`FrameError::Oversize`]: it is longer than
    /// [`MAX_FRAME`](crate::frame::MAX_FRAME).
    #[error("not a frame: {0}")]
    Frame(#[from] FrameError),
}

/// Serialize a [`Response`] to JSON and wrap it in a length-prefixed frame.
pub fn encode_response(r: &Response) -> Result<Vec<u8>, EncodeError> {
    Ok(encode_frame(&serde_json::to_string(r)?)?)
}

/// Serialize an [`Event`] to JSON and wrap it in a length-prefixed frame.
pub fn encode_event(e: &Event) -> Result<Vec<u8>, EncodeError> {
    Ok(encode_frame(&serde_json::to_string(e)?)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_parses_do_and_get_aliases() {
        let a: Request =
            serde_json::from_str(r#"{"do":"hello","params":["t","ping","1"]}"#).unwrap();
        assert_eq!(a.action, "hello");
        assert_eq!(a.params.len(), 3);
        let b: Request = serde_json::from_str(r#"{"get":"rooms"}"#).unwrap();
        assert_eq!(b.action, "rooms");
        assert!(b.params.is_empty());
    }

    #[test]
    fn response_ok_serializes_flat() {
        let r = Response::ok("rooms").with("rooms", json!(["!a:hs"]));
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains(r#""did":"rooms""#));
        assert!(s.contains(r#""success":true"#));
        assert!(s.contains(r#""rooms":["!a:hs"]"#));
        assert!(!s.contains("error"));
    }

    #[test]
    fn response_fail_carries_error() {
        let r = Response::fail("property", "permission denied");
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains(r#""success":false"#));
        assert!(s.contains(r#""error":"permission denied""#));
    }

    #[test]
    fn event_round_trips_through_a_frame() {
        let e = Event {
            event: "MESSAGE".into(),
            params: vec![json!("!r:hs"), json!("@u:hs")],
        };
        let framed = encode_event(&e).unwrap();
        let (jsons, _) = crate::frame::decode_frame(&framed).unwrap().unwrap();
        let back: Event = serde_json::from_str(&jsons).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn a_response_or_event_larger_than_a_frame_is_refused() {
        let large = "a".repeat(crate::frame::MAX_FRAME);
        let response = Response::ok("config").with("value", json!(large));
        assert!(matches!(
            encode_response(&response),
            Err(EncodeError::Frame(FrameError::Oversize))
        ));
        let event = Event {
            event: "MESSAGE".into(),
            params: vec![json!(large)],
        };
        assert!(matches!(
            encode_event(&event),
            Err(EncodeError::Frame(FrameError::Oversize))
        ));
    }
}
