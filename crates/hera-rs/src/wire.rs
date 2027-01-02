//! The pure part of the protocol: the requests, the readers of the responses, and the buffer
//! that turns bytes into responses and events. Nothing here does I/O.

use crate::error::Error;
use hera_proto::frame::frame_bounds;
use hera_proto::message::{Event, Request, Response};
use serde_json::{json, Map, Value};

/// For which users and in which rooms a command of a plugin works.
///
/// The default is a command for every user in every room of the bot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandOptions {
    /// Only an admin of the bot can use the command.
    pub admin_only: bool,
    /// The rooms in which the command works. `None`: every room of the bot.
    pub rooms: Option<Vec<String>>,
}

/// A request with the name `action` and the parameters `params`.
pub(crate) fn request(action: &str, params: Vec<Value>) -> Request {
    Request {
        action: action.to_owned(),
        params,
    }
}

/// A request whose parameters are texts.
fn with_texts(action: &str, texts: &[&str]) -> Request {
    request(
        action,
        texts.iter().map(|text| Value::from(*text)).collect(),
    )
}

/// The request `subscribe` for the events with the names `events`.
pub(crate) fn subscribe(events: &[&str]) -> Request {
    with_texts("subscribe", events)
}

/// The request `unsubscribe` for the events with the names `events`.
pub(crate) fn unsubscribe(events: &[&str]) -> Request {
    with_texts("unsubscribe", events)
}

/// The request `command`, which registers the command `keyword`.
pub(crate) fn command(keyword: &str, options: &CommandOptions) -> Request {
    let mut wire = Map::new();
    wire.insert("admin_only".to_owned(), Value::from(options.admin_only));
    if let Some(rooms) = &options.rooms {
        wire.insert("rooms".to_owned(), json!(rooms));
    }
    request("command", vec![Value::from(keyword), Value::Object(wire)])
}

/// The request `message`.
pub(crate) fn message(room: &str, body: &str) -> Request {
    with_texts("message", &[room, body])
}

/// The request `message_formatted`.
pub(crate) fn message_formatted(room: &str, plain: &str, html: &str) -> Request {
    with_texts("message_formatted", &[room, plain, html])
}

/// The request `reply`.
pub(crate) fn reply(room: &str, event_id: &str, body: &str) -> Request {
    with_texts("reply", &[room, event_id, body])
}

/// The request `react`.
pub(crate) fn react(room: &str, event_id: &str, emoji: &str) -> Request {
    with_texts("react", &[room, event_id, emoji])
}

/// The request `redact`, with or without a reason.
pub(crate) fn redact(room: &str, event_id: &str, reason: Option<&str>) -> Request {
    match reason {
        Some(reason) => with_texts("redact", &[room, event_id, reason]),
        None => with_texts("redact", &[room, event_id]),
    }
}

/// The request `rooms`.
pub(crate) fn rooms() -> Request {
    with_texts("rooms", &[])
}

/// The request `is_admin`.
pub(crate) fn is_admin(user_id: &str) -> Request {
    with_texts("is_admin", &[user_id])
}

/// The request `members`.
pub(crate) fn members(room: &str) -> Request {
    with_texts("members", &[room])
}

/// The request `config`.
pub(crate) fn config(key: &str) -> Request {
    with_texts("config", &[key])
}

/// The request `property` with the operation `get`.
pub(crate) fn property_get(key: &str) -> Request {
    with_texts("property", &["get", key])
}

/// The request `property` with the operation `set`.
pub(crate) fn property_set(key: &str, value: &str) -> Request {
    with_texts("property", &["set", key, value])
}

/// The request `property` with the operation `delete`.
pub(crate) fn property_delete(key: &str) -> Request {
    with_texts("property", &["delete", key])
}

/// The request `property` with the operation `keys`.
pub(crate) fn property_keys(prefix: &str) -> Request {
    with_texts("property", &["keys", prefix])
}

/// `Ok` for a response with `success: true`. A failure response gives [`Error::Failed`].
pub(crate) fn done(response: &Response) -> Result<(), Error> {
    if response.success {
        return Ok(());
    }
    Err(Error::Failed {
        action: response.did.clone().unwrap_or_default(),
        error: response.error.clone().unwrap_or_default(),
    })
}

/// The field `field` of a response with `success: true`.
fn field<'a>(response: &'a Response, field: &str) -> Result<&'a Value, Error> {
    done(response)?;
    response
        .result
        .get(field)
        .ok_or_else(|| Error::Protocol(format!("the response has no field `{field}`")))
}

/// The error for a field of a wrong type.
fn wrong_type(field: &str) -> Error {
    Error::Protocol(format!(
        "the field `{field}` of the response has a wrong type"
    ))
}

/// The field `name` of the response, which must be a text.
pub(crate) fn text(response: &Response, name: &str) -> Result<String, Error> {
    match field(response, name)? {
        Value::String(text) => Ok(text.clone()),
        _ => Err(wrong_type(name)),
    }
}

/// The field `name` of the response, which must be a text or `null`.
pub(crate) fn optional_text(response: &Response, name: &str) -> Result<Option<String>, Error> {
    match field(response, name)? {
        Value::String(text) => Ok(Some(text.clone())),
        Value::Null => Ok(None),
        _ => Err(wrong_type(name)),
    }
}

/// The field `name` of the response, which must be `true` or `false`.
pub(crate) fn flag(response: &Response, name: &str) -> Result<bool, Error> {
    field(response, name)?
        .as_bool()
        .ok_or_else(|| wrong_type(name))
}

/// The field `name` of the response, which must be a list of texts.
pub(crate) fn text_list(response: &Response, name: &str) -> Result<Vec<String>, Error> {
    field(response, name)?
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .ok_or_else(|| wrong_type(name))
}

/// What the core sent in one frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Inbound {
    /// The answer to a request.
    Response(Response),
    /// An event.
    Event(Event),
}

/// Turns the bytes of the core into responses and events. It does no I/O.
#[derive(Debug, Default)]
pub(crate) struct Inbox {
    /// The bytes that arrived and are not used yet.
    buf: Vec<u8>,
}

impl Inbox {
    /// Adds bytes that arrived.
    pub(crate) fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Gives the next complete frame with the size of its JSON text, or `None` when the buffer
    /// holds no complete frame.
    ///
    /// A JSON object with the field `event` is an event. One with the field `success` is a
    /// response. After an error, do not use the inbox again.
    pub(crate) fn next(&mut self) -> Result<Option<(Inbound, usize)>, Error> {
        let bounds = frame_bounds(&self.buf)
            .map_err(|error| Error::Protocol(format!("bad frame: {error}")))?;
        let Some((start, end)) = bounds else {
            // The decoder skips line ends in front of a frame, so they can go now. A core that
            // sends only line ends then does not fill the buffer.
            let line_ends = self
                .buf
                .iter()
                .take_while(|byte| matches!(byte, b'\n' | b'\r'))
                .count();
            self.buf.drain(..line_ends);
            return Ok(None);
        };
        let inbound = self.buf.get(start..end).and_then(classify);
        self.buf.drain(..end);
        inbound
            .map(|inbound| Some((inbound, end - start)))
            .ok_or_else(|| Error::Protocol("a frame is neither a response nor an event".to_owned()))
    }
}

/// The response or the event in the JSON text `payload`, if it is one.
fn classify(payload: &[u8]) -> Option<Inbound> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    let object = value.as_object()?;
    if object.contains_key("event") {
        serde_json::from_value(value).ok().map(Inbound::Event)
    } else if object.contains_key("success") {
        serde_json::from_value(value).ok().map(Inbound::Response)
    } else {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use hera_proto::message::{encode_event, encode_response};
    use serde_json::json;

    fn wire(request: &Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn each_request_has_the_parameters_of_the_router() {
        let options = CommandOptions {
            admin_only: true,
            rooms: Some(vec!["!a:hs".into()]),
        };
        let cases = [
            (
                subscribe(&["MESSAGE", "COMMAND"]),
                json!({"do": "subscribe", "params": ["MESSAGE", "COMMAND"]}),
            ),
            (
                unsubscribe(&["MESSAGE"]),
                json!({"do": "unsubscribe", "params": ["MESSAGE"]}),
            ),
            (
                command("ping", &options),
                json!({"do": "command", "params": ["ping", {"admin_only": true, "rooms": ["!a:hs"]}]}),
            ),
            (
                message("!r:hs", "hi"),
                json!({"do": "message", "params": ["!r:hs", "hi"]}),
            ),
            (
                message_formatted("!r:hs", "hi", "<b>hi</b>"),
                json!({"do": "message_formatted", "params": ["!r:hs", "hi", "<b>hi</b>"]}),
            ),
            (
                reply("!r:hs", "$e", "pong"),
                json!({"do": "reply", "params": ["!r:hs", "$e", "pong"]}),
            ),
            (
                react("!r:hs", "$e", "+1"),
                json!({"do": "react", "params": ["!r:hs", "$e", "+1"]}),
            ),
            (
                redact("!r:hs", "$e", None),
                json!({"do": "redact", "params": ["!r:hs", "$e"]}),
            ),
            (
                redact("!r:hs", "$e", Some("spam")),
                json!({"do": "redact", "params": ["!r:hs", "$e", "spam"]}),
            ),
            (rooms(), json!({"do": "rooms", "params": []})),
            (
                is_admin("@u:hs"),
                json!({"do": "is_admin", "params": ["@u:hs"]}),
            ),
            (
                members("!r:hs"),
                json!({"do": "members", "params": ["!r:hs"]}),
            ),
            (config("key"), json!({"do": "config", "params": ["key"]})),
            (
                property_get("k"),
                json!({"do": "property", "params": ["get", "k"]}),
            ),
            (
                property_set("k", "v"),
                json!({"do": "property", "params": ["set", "k", "v"]}),
            ),
            (
                property_delete("k"),
                json!({"do": "property", "params": ["delete", "k"]}),
            ),
            (
                property_keys("pre"),
                json!({"do": "property", "params": ["keys", "pre"]}),
            ),
        ];
        for (request, expected) in cases {
            assert_eq!(wire(&request), expected);
        }
    }

    #[test]
    fn a_command_for_every_room_has_no_list_of_rooms() {
        let request = command("ping", &CommandOptions::default());
        assert_eq!(
            wire(&request),
            json!({"do": "command", "params": ["ping", {"admin_only": false}]})
        );
    }

    #[test]
    fn a_failure_response_is_the_error_failed() {
        let response = Response::fail("message", "busy");
        for result in [
            done(&response).map(|()| String::new()),
            text(&response, "value"),
            text_list(&response, "rooms").map(|_| String::new()),
        ] {
            match result {
                Err(Error::Failed { action, error }) => {
                    assert_eq!((action.as_str(), error.as_str()), ("message", "busy"));
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn the_readers_give_the_field_of_the_response() {
        let response = Response::ok("x")
            .with("rooms", json!(["!a:hs", "!b:hs"]))
            .with("is_admin", json!(true))
            .with("value", json!("text"))
            .with("nothing", Value::Null);
        assert!(done(&response).is_ok());
        assert_eq!(text_list(&response, "rooms").unwrap(), ["!a:hs", "!b:hs"]);
        assert!(flag(&response, "is_admin").unwrap());
        assert_eq!(text(&response, "value").unwrap(), "text");
        assert_eq!(
            optional_text(&response, "value").unwrap().as_deref(),
            Some("text")
        );
        assert_eq!(optional_text(&response, "nothing").unwrap(), None);
    }

    #[test]
    fn a_field_that_is_absent_or_of_the_wrong_type_is_a_protocol_error() {
        let response = Response::ok("x")
            .with("rooms", json!(["!a:hs", 3]))
            .with("is_admin", json!("yes"))
            .with("value", json!(7));
        let results = [
            text_list(&response, "rooms").map(|_| ()),
            text_list(&response, "absent").map(|_| ()),
            flag(&response, "is_admin").map(|_| ()),
            flag(&response, "absent").map(|_| ()),
            text(&response, "value").map(|_| ()),
            text(&response, "absent").map(|_| ()),
            optional_text(&response, "value").map(|_| ()),
            optional_text(&response, "absent").map(|_| ()),
        ];
        for result in results {
            assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
        }
    }

    fn frames() -> (Vec<u8>, Response, Event) {
        let response = Response::ok("rooms").with("rooms", json!(["!a:hs"]));
        let event = Event {
            event: "MESSAGE".into(),
            params: vec![json!("!a:hs")],
        };
        let mut bytes = encode_response(&response).unwrap();
        bytes.extend(encode_event(&event).unwrap());
        (bytes, response, event)
    }

    #[test]
    fn the_inbox_gives_responses_and_events_in_order() {
        let (bytes, response, event) = frames();
        let mut inbox = Inbox::default();
        inbox.extend(&bytes);
        let first = inbox.next().unwrap().unwrap();
        assert_eq!(first.0, Inbound::Response(response));
        let second = inbox.next().unwrap().unwrap();
        assert_eq!(second.0, Inbound::Event(event));
        assert_eq!(inbox.next().unwrap(), None);
    }

    #[test]
    fn the_inbox_gives_the_size_of_the_json_text() {
        let event = Event {
            event: "CONNECT".into(),
            params: vec![],
        };
        let json = serde_json::to_string(&event).unwrap();
        let mut inbox = Inbox::default();
        inbox.extend(&encode_event(&event).unwrap());
        assert_eq!(inbox.next().unwrap().unwrap().1, json.len());
    }

    #[test]
    fn each_split_of_the_stream_gives_the_same_frames() {
        let (bytes, response, event) = frames();
        for cut in 0..=bytes.len() {
            let mut inbox = Inbox::default();
            let mut got = Vec::new();
            for part in [&bytes[..cut], &bytes[cut..]] {
                inbox.extend(part);
                while let Some((inbound, _)) = inbox.next().unwrap() {
                    got.push(inbound);
                }
            }
            assert_eq!(
                got,
                [
                    Inbound::Response(response.clone()),
                    Inbound::Event(event.clone())
                ],
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn line_ends_in_front_of_a_frame_are_skipped_and_do_not_fill_the_buffer() {
        let (bytes, ..) = frames();
        let mut inbox = Inbox::default();
        for _ in 0..1000 {
            inbox.extend(b"\r\n\n");
            assert_eq!(inbox.next().unwrap(), None);
        }
        assert_eq!(inbox.buf.len(), 0);
        inbox.extend(b"\n");
        inbox.extend(&bytes);
        assert!(matches!(
            inbox.next().unwrap(),
            Some((Inbound::Response(_), _))
        ));
    }

    #[test]
    fn bytes_that_are_no_frame_are_a_protocol_error() {
        for bytes in [
            &b"hello"[..],
            b"99999999{}",
            b"2[]",
            b"2{}",
            b"7{\"a\":1}",
            b"3{x}",
        ] {
            let mut inbox = Inbox::default();
            inbox.extend(bytes);
            assert!(matches!(inbox.next(), Err(Error::Protocol(_))), "{bytes:?}");
        }
    }

    #[test]
    fn a_frame_with_event_and_success_is_an_event_only_with_the_shape_of_one() {
        let mut inbox = Inbox::default();
        let json = r#"{"event":"X","success":true}"#;
        inbox.extend(&hera_proto::frame::encode_frame(json).unwrap());
        assert!(matches!(inbox.next(), Err(Error::Protocol(_))));
    }
}
