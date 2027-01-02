//! The client: one connection to the core.

use crate::error::Error;
use crate::event::PluginEvent;
use crate::wire::{self, CommandOptions, Inbound, Inbox};
use hera_proto::frame::{encode_frame, FrameError};
use hera_proto::message::{Event, Request, Response};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt;
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The most bytes of JSON text that the events in the queue of a client can hold.
///
/// The queue grows only while a request waits for its response. Past this limit the request
/// fails with [`Error::Overrun`].
pub const MAX_PENDING_BYTES: usize = 16 * 1024 * 1024;

/// The most bytes that one read takes from the core.
const READ_CHUNK: usize = 8192;

/// The most characters of `did` in the response of the core that stands in for a response
/// that is too large for a frame.
const SHORT_DID: usize = 64;

/// The first request of a connection: the plugin token, the plugin id and the version of the
/// plugin.
///
/// The `Debug` text hides the token.
#[derive(Clone)]
pub struct Hello {
    token: String,
    plugin_id: String,
    version: String,
}

impl Hello {
    /// A hello with the plugin token of the core, the id of the plugin and the version of the
    /// plugin.
    ///
    /// The plugin id must not be empty and must have no dot. The core checks it, and refuses a
    /// hello with a wrong token or a wrong id with no reason: see [`Error::Refused`].
    pub fn new(token: &str, plugin_id: &str, version: &str) -> Self {
        Self {
            token: token.to_owned(),
            plugin_id: plugin_id.to_owned(),
            version: version.to_owned(),
        }
    }

    /// The request `hello`.
    fn request(&self) -> Request {
        wire::request(
            "hello",
            vec![
                Value::from(self.token.as_str()),
                Value::from(self.plugin_id.as_str()),
                Value::from(self.version.as_str()),
            ],
        )
    }
}

impl fmt::Debug for Hello {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hello")
            .field("plugin_id", &self.plugin_id)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// One connection of a plugin to the core, after a good hello.
///
/// Each method sends one request and waits for its response. An event that arrives first
/// waits in a queue for [`Plugin::next_event`].
///
/// When a call fails on the connection, or when the plugin cancels a call that sends a
/// request, the client is not usable any more: each later request returns
/// [`Error::Unusable`]. The client never gives a response to the wrong request.
/// [`Error::is_fatal`] tells this case from a failure that the core answered.
///
/// `S` is the stream. A plugin gets a `Plugin<TcpStream>` from [`connect`](crate::connect).
#[derive(Debug)]
pub struct Plugin<S> {
    stream: S,
    inbox: Inbox,
    /// The events that arrived while a request waited, each with the size of its JSON text.
    events: VecDeque<(Event, usize)>,
    /// The sum of the sizes in `events`.
    pending_bytes: usize,
    /// The limit for `pending_bytes`. It is [`MAX_PENDING_BYTES`]; a test sets a small one.
    max_pending_bytes: usize,
    /// False from the moment before a request is written until its complete response
    /// arrived, and after each error of the connection.
    usable: bool,
}

/// True when `did` of a response is the answer to the request `action`.
///
/// `did` repeats the name of the request. One exception: the failure response that stands in
/// for a response that is too large carries only the first 64 characters of the name.
fn did_matches(did: Option<&str>, action: &str) -> bool {
    let Some(did) = did else {
        return false;
    };
    did == action
        || (did.chars().count() == SHORT_DID
            && action.chars().count() > SHORT_DID
            && action.starts_with(did))
}

/// True for the errors with which a system tells that the peer ended the connection.
fn ended_by_peer(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

/// In the handshake, an end of the connection is a refusal: the core closes a connection
/// whose hello it does not accept, and gives no response.
fn refusal(error: Error) -> Error {
    match error {
        Error::Closed => Error::Refused,
        Error::Io(error) if ended_by_peer(&error) => Error::Refused,
        other => other,
    }
}

/// The frame of a request. A request that is larger than a frame gives [`Error::TooLarge`].
fn frame_of(request: &Request) -> Result<Vec<u8>, Error> {
    let json = serde_json::to_string(request)
        .map_err(|error| Error::Protocol(format!("the request is not JSON: {error}")))?;
    encode_frame(&json).map_err(|error| match error {
        FrameError::Oversize => Error::TooLarge,
        other => Error::Protocol(format!("the request is not a frame: {other}")),
    })
}

impl<S: AsyncRead + AsyncWrite + Unpin> Plugin<S> {
    /// Sends the hello on a new connection and waits for the answer of the core.
    ///
    /// The hello is the first thing on the connection: the core ends a connection that makes
    /// no request within 10 seconds.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when the connection ends before a complete response arrived. The
    /// core gives no reason; the text of the error lists the causes. [`Error::Failed`] for a
    /// failure response, and [`Error::Protocol`] or [`Error::Io`] for anything else.
    pub async fn handshake(stream: S, hello: &Hello) -> Result<Self, Error> {
        let mut plugin = Self {
            stream,
            inbox: Inbox::default(),
            events: VecDeque::new(),
            pending_bytes: 0,
            max_pending_bytes: MAX_PENDING_BYTES,
            usable: true,
        };
        // The core sends events only after it accepted the hello, so the limit for the events
        // in the queue is zero here: an event in place of the response is an error.
        plugin.max_pending_bytes = 0;
        let response =
            plugin
                .exchange(hello.request())
                .await
                .map_err(|error| match refusal(error) {
                    Error::Overrun => Error::Protocol(
                        "an event arrived before the response to the hello".to_owned(),
                    ),
                    other => other,
                })?;
        wire::done(&response)?;
        plugin.max_pending_bytes = MAX_PENDING_BYTES;
        Ok(plugin)
    }

    /// Sends the request `action` with the parameters `params` and gives the response.
    ///
    /// Each other method that sends a request calls this one. Use it for a request of a newer
    /// core that this crate does not know. The response can be a failure response: look at
    /// its field `success`.
    ///
    /// # Errors
    ///
    /// [`Error::TooLarge`] when the request does not fit in a frame; the client stays usable.
    /// Each other error ends the client: see [`Error::is_fatal`].
    pub async fn request(&mut self, action: &str, params: Vec<Value>) -> Result<Response, Error> {
        self.exchange(wire::request(action, params)).await
    }

    /// One request and its response. The steps are in the design, under "One request".
    async fn exchange(&mut self, request: Request) -> Result<Response, Error> {
        if !self.usable {
            return Err(Error::Unusable);
        }
        let frame = frame_of(&request)?;
        // From here to the complete response the client is not usable. So a call that is
        // cancelled at a point of waiting below, or that fails there, leaves it that way.
        self.usable = false;
        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;
        loop {
            match self.inbox.next()? {
                Some((Inbound::Response(response), _)) => {
                    if !did_matches(response.did.as_deref(), &request.action) {
                        return Err(Error::Protocol(format!(
                            "a response to another request than `{}`",
                            request.action
                        )));
                    }
                    self.usable = true;
                    return Ok(response);
                }
                Some((Inbound::Event(event), size)) => {
                    self.pending_bytes = self.pending_bytes.saturating_add(size);
                    self.events.push_back((event, size));
                    if self.pending_bytes > self.max_pending_bytes {
                        return Err(Error::Overrun);
                    }
                }
                None => self.fill().await?,
            }
        }
    }

    /// Reads once from the stream into the inbox. The end of the stream is [`Error::Closed`].
    ///
    /// The read is the only point of waiting, and bytes that were read are in the inbox
    /// before the function returns. So a caller can be cancelled here with no loss.
    async fn fill(&mut self) -> Result<(), Error> {
        let mut chunk = [0u8; READ_CHUNK];
        let count = self.stream.read(&mut chunk).await?;
        match chunk.get(..count) {
            Some(bytes) if count > 0 => {
                self.inbox.extend(bytes);
                Ok(())
            }
            _ => Err(Error::Closed),
        }
    }

    /// Gives the next event.
    ///
    /// Events that arrived while a request waited come first, in the order in which the core
    /// sent them. They are given out also when the client is not usable.
    ///
    /// This call can be cancelled with no loss, so it works in `tokio::select!`.
    ///
    /// # Errors
    ///
    /// [`Error::Unusable`] on a client that is not usable and has no event left. An error of
    /// the connection ends the client: see [`Error::is_fatal`].
    pub async fn next_event(&mut self) -> Result<PluginEvent, Error> {
        if let Some((event, size)) = self.events.pop_front() {
            self.pending_bytes = self.pending_bytes.saturating_sub(size);
            return Ok(PluginEvent::from_event(event));
        }
        if !self.usable {
            return Err(Error::Unusable);
        }
        let result = self.read_event().await;
        if result.is_err() {
            self.usable = false;
        }
        result
    }

    /// Takes frames from the inbox, and reads when it has none, until an event is there.
    async fn read_event(&mut self) -> Result<PluginEvent, Error> {
        loop {
            match self.inbox.next()? {
                Some((Inbound::Event(event), _)) => return Ok(PluginEvent::from_event(event)),
                Some((Inbound::Response(_), _)) => {
                    return Err(Error::Protocol(
                        "a response arrived that no request asked for".to_owned(),
                    ))
                }
                None => self.fill().await?,
            }
        }
    }

    /// Sends `request` and reads its response with `read`.
    ///
    /// A response of another shape than the one that this crate knows ends the client: the
    /// peer is then not the core that this crate knows.
    async fn call<T>(
        &mut self,
        request: Request,
        read: impl FnOnce(&Response) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let response = self.exchange(request).await?;
        let result = read(&response);
        if matches!(result, Err(Error::Protocol(_))) {
            self.usable = false;
        }
        result
    }

    /// Asks for the events with the names `events`, such as `MESSAGE`, `REACTION` and
    /// `REDACTION`. A command needs no subscription: see [`Plugin::register_command`].
    pub async fn subscribe(&mut self, events: &[&str]) -> Result<(), Error> {
        self.call(wire::subscribe(events), wire::done).await
    }

    /// Ends the subscription to the events with the names `events`.
    pub async fn unsubscribe(&mut self, events: &[&str]) -> Result<(), Error> {
        self.call(wire::unsubscribe(events), wire::done).await
    }

    /// Registers the command `keyword`. The plugin then gets [`PluginEvent::Command`] when a
    /// user writes the command prefix of the bot and the keyword.
    pub async fn register_command(
        &mut self,
        keyword: &str,
        options: &CommandOptions,
    ) -> Result<(), Error> {
        self.call(wire::command(keyword, options), wire::done).await
    }

    /// Sends a plain message to a room.
    ///
    /// `Ok` means that the send is in the queue of the core. It does not mean that the
    /// message reached the room. The same holds for each method that sends to a room. When
    /// the queue is full, the error is a failure for which [`Error::is_busy`] is true.
    pub async fn message(&mut self, room: &str, body: &str) -> Result<(), Error> {
        self.call(wire::message(room, body), wire::done).await
    }

    /// Sends a message with a plain form and an HTML form to a room. `Ok` has the meaning
    /// that [`Plugin::message`] describes.
    pub async fn message_formatted(
        &mut self,
        room: &str,
        plain: &str,
        html: &str,
    ) -> Result<(), Error> {
        self.call(wire::message_formatted(room, plain, html), wire::done)
            .await
    }

    /// Sends a reply to the event `event_id`. `Ok` has the meaning that [`Plugin::message`]
    /// describes.
    pub async fn reply(&mut self, room: &str, event_id: &str, body: &str) -> Result<(), Error> {
        self.call(wire::reply(room, event_id, body), wire::done)
            .await
    }

    /// Sends a reaction to the event `event_id`. `Ok` has the meaning that
    /// [`Plugin::message`] describes.
    pub async fn react(&mut self, room: &str, event_id: &str, emoji: &str) -> Result<(), Error> {
        self.call(wire::react(room, event_id, emoji), wire::done)
            .await
    }

    /// Removes the event `event_id`, with or without a reason. `Ok` has the meaning that
    /// [`Plugin::message`] describes.
    pub async fn redact(
        &mut self,
        room: &str,
        event_id: &str,
        reason: Option<&str>,
    ) -> Result<(), Error> {
        self.call(wire::redact(room, event_id, reason), wire::done)
            .await
    }

    /// Gives the rooms in which the bot works.
    pub async fn rooms(&mut self) -> Result<Vec<String>, Error> {
        self.call(wire::rooms(), |response| wire::text_list(response, "rooms"))
            .await
    }

    /// Tells if the user is an admin of the bot.
    pub async fn is_admin(&mut self, user_id: &str) -> Result<bool, Error> {
        self.call(wire::is_admin(user_id), |response| {
            wire::flag(response, "is_admin")
        })
        .await
    }

    /// Gives the user ids of the members of a room, sorted. When the queue of the core is
    /// full, the error is a failure for which [`Error::is_busy`] is true.
    pub async fn members(&mut self, room: &str) -> Result<Vec<String>, Error> {
        self.call(wire::members(room), |response| {
            wire::text_list(response, "members")
        })
        .await
    }

    /// Gives the value of the key `key` in the configuration that the core has for plugins.
    /// A key that is not there gives [`Error::Failed`].
    pub async fn config(&mut self, key: &str) -> Result<String, Error> {
        self.call(wire::config(key), |response| wire::text(response, "value"))
            .await
    }

    /// Gives the value of `key` in the property store of this plugin. `None`: the key is
    /// not there.
    pub async fn property_get(&mut self, key: &str) -> Result<Option<String>, Error> {
        self.call(wire::property_get(key), |response| {
            wire::optional_text(response, "value")
        })
        .await
    }

    /// Stores `value` under `key` in the property store of this plugin.
    pub async fn property_set(&mut self, key: &str, value: &str) -> Result<(), Error> {
        self.call(wire::property_set(key, value), wire::done).await
    }

    /// Removes `key` from the property store of this plugin.
    pub async fn property_delete(&mut self, key: &str) -> Result<(), Error> {
        self.call(wire::property_delete(key), wire::done).await
    }

    /// Gives the keys of this plugin in the property store that start with `prefix`.
    pub async fn property_keys(&mut self, prefix: &str) -> Result<Vec<String>, Error> {
        self.call(wire::property_keys(prefix), |response| {
            wire::text_list(response, "keys")
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::{pair, within, Broken, Core, TOKEN};
    use serde_json::json;
    use std::io::ErrorKind;
    use std::time::Duration;
    use tokio::io::DuplexStream;

    fn hello() -> Hello {
        Hello::new(TOKEN, "ping", "1.0")
    }

    /// A client after a good hello, and its scripted core.
    async fn ready() -> (Plugin<DuplexStream>, Core) {
        let (stream, mut core) = pair();
        let hello = hello();
        let (plugin, _) =
            within(async { tokio::join!(Plugin::handshake(stream, &hello), core.ok("hello")) })
                .await;
        (plugin.unwrap(), core)
    }

    #[tokio::test(start_paused = true)]
    async fn the_hello_is_the_first_frame_and_has_the_token_the_id_and_the_version() {
        let (stream, mut core) = pair();
        let hello = hello();
        let (plugin, request) =
            within(async { tokio::join!(Plugin::handshake(stream, &hello), core.ok("hello")) })
                .await;
        assert!(plugin.is_ok());
        assert_eq!(request.params, [json!(TOKEN), json!("ping"), json!("1.0")]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_debug_text_of_a_hello_hides_the_token() {
        let text = format!("{:?}", hello());
        assert!(!text.contains(TOKEN), "{text}");
        assert!(text.contains("ping") && text.contains("1.0"), "{text}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_close_after_the_hello_is_a_refusal() {
        let (stream, mut core) = pair();
        let hello = hello();
        let (plugin, ()) = within(async {
            tokio::join!(Plugin::handshake(stream, &hello), async {
                core.request().await.unwrap();
                drop(core);
            })
        })
        .await;
        assert!(matches!(plugin, Err(Error::Refused)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_close_inside_the_hello_response_is_a_refusal() {
        let (stream, mut core) = pair();
        let hello = hello();
        let (plugin, ()) = within(async {
            tokio::join!(Plugin::handshake(stream, &hello), async {
                core.request().await.unwrap();
                core.bytes(b"30{\"did\":\"hel").await;
                drop(core);
            })
        })
        .await;
        assert!(matches!(plugin, Err(Error::Refused)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_response_to_the_hello_is_the_error_failed() {
        let (stream, mut core) = pair();
        let hello = hello();
        let (plugin, ()) = within(async {
            tokio::join!(Plugin::handshake(stream, &hello), async {
                core.request().await.unwrap();
                core.respond(Response::fail("hello", "no")).await;
            })
        })
        .await;
        assert!(matches!(plugin, Err(Error::Failed { .. })));
    }

    #[tokio::test(start_paused = true)]
    async fn another_response_or_an_event_in_place_of_the_hello_response_is_a_protocol_error() {
        for wrong in ["response", "event"] {
            let (stream, mut core) = pair();
            let hello = hello();
            let (plugin, ()) = within(async {
                tokio::join!(Plugin::handshake(stream, &hello), async {
                    core.request().await.unwrap();
                    if wrong == "response" {
                        core.respond(Response::ok("rooms")).await;
                    } else {
                        core.event("CONNECT", json!([])).await;
                    }
                })
            })
            .await;
            assert!(matches!(plugin, Err(Error::Protocol(_))), "{wrong}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_reset_or_a_broken_pipe_in_the_handshake_is_a_refusal() {
        let kinds = [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
        ];
        for kind in kinds {
            for on_read in [true, false] {
                let stream = Broken {
                    read: on_read.then_some(kind),
                    write: (!on_read).then_some(kind),
                };
                let result = within(Plugin::handshake(stream, &hello())).await;
                assert!(matches!(result, Err(Error::Refused)), "{kind:?} {on_read}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn another_io_error_in_the_handshake_is_an_io_error() {
        for on_read in [true, false] {
            let stream = Broken {
                read: on_read.then_some(ErrorKind::TimedOut),
                write: (!on_read).then_some(ErrorKind::TimedOut),
            };
            let result = within(Plugin::handshake(stream, &hello())).await;
            assert!(matches!(result, Err(Error::Io(_))), "{on_read}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_gives_its_response() {
        let (mut plugin, mut core) = ready().await;
        let (response, request) = within(async {
            tokio::join!(plugin.request("later", vec![json!(1)]), async {
                let request = core.request().await.unwrap();
                core.respond(Response::ok("later").with("x", json!(2)))
                    .await;
                request
            })
        })
        .await;
        assert_eq!(request.action, "later");
        assert_eq!(request.params, [json!(1)]);
        assert_eq!(response.unwrap().result.get("x"), Some(&json!(2)));
    }

    #[tokio::test(start_paused = true)]
    async fn events_before_a_response_wait_in_order() {
        let (mut plugin, mut core) = ready().await;
        let (value, ()) = within(async {
            tokio::join!(plugin.property_get("count"), async {
                core.request().await.unwrap();
                core.event("REDACTION", json!(["!r:hs", "@u:hs", "$1"]))
                    .await;
                core.event("REDACTION", json!(["!r:hs", "@u:hs", "$2"]))
                    .await;
                core.respond(Response::ok("property").with("value", json!("7")))
                    .await;
                core.event("REDACTION", json!(["!r:hs", "@u:hs", "$3"]))
                    .await;
            })
        })
        .await;
        assert_eq!(value.unwrap().as_deref(), Some("7"));
        for id in ["$1", "$2", "$3"] {
            match within(plugin.next_event()).await.unwrap() {
                PluginEvent::Redaction {
                    redacted_event_id, ..
                } => assert_eq!(redacted_event_id, id),
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_response_to_another_request_is_a_protocol_error_and_ends_the_client() {
        let (mut plugin, mut core) = ready().await;
        let (result, ()) = within(async {
            tokio::join!(plugin.rooms(), async {
                core.request().await.unwrap();
                core.respond(Response::ok("members")).await;
            })
        })
        .await;
        assert!(matches!(result, Err(Error::Protocol(_))));
        assert!(matches!(within(plugin.rooms()).await, Err(Error::Unusable)));
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Unusable)
        ));
    }

    #[test]
    fn did_is_the_action_or_its_first_64_characters() {
        let long = "é".repeat(70);
        let short: String = long.chars().take(64).collect();
        assert!(did_matches(Some("rooms"), "rooms"));
        assert!(did_matches(Some(&long), &long));
        assert!(did_matches(Some(&short), &long));
        assert!(!did_matches(Some("room"), "rooms"));
        assert!(!did_matches(Some(""), "rooms"));
        assert!(!did_matches(None, "rooms"));
        assert!(!did_matches(Some(&"é".repeat(63)), &long));
        assert!(!did_matches(Some(&"é".repeat(65)), &long));
    }

    #[tokio::test(start_paused = true)]
    async fn a_close_is_the_error_closed_also_inside_a_frame() {
        for partial in [&b""[..], b"30{\"did\":"] {
            let (mut plugin, mut core) = ready().await;
            let (result, ()) = within(async {
                tokio::join!(plugin.rooms(), async {
                    core.request().await.unwrap();
                    core.bytes(partial).await;
                    drop(core);
                })
            })
            .await;
            assert!(matches!(result, Err(Error::Closed)), "{partial:?}");
            assert!(matches!(within(plugin.rooms()).await, Err(Error::Unusable)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_larger_than_a_frame_is_refused_and_the_client_stays_usable() {
        let (mut plugin, mut core) = ready().await;
        let large = "a".repeat(hera_proto::frame::MAX_FRAME);
        assert!(matches!(
            plugin.message("!r:hs", &large).await,
            Err(Error::TooLarge)
        ));
        let (result, _) =
            within(async { tokio::join!(plugin.message("!r:hs", "hi"), core.ok("message")) }).await;
        assert!(result.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn busy_is_an_error_that_leaves_the_client_usable() {
        let (mut plugin, mut core) = ready().await;
        let (result, ()) = within(async {
            tokio::join!(plugin.message("!r:hs", "hi"), async {
                core.request().await.unwrap();
                core.respond(Response::fail("message", "busy")).await;
            })
        })
        .await;
        assert!(result.unwrap_err().is_busy());
        let (result, _) =
            within(async { tokio::join!(plugin.message("!r:hs", "hi"), core.ok("message")) }).await;
        assert!(result.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_request_ends_the_client() {
        let (mut plugin, mut core) = ready().await;
        let limit = tokio::time::timeout(Duration::from_secs(5), plugin.members("!r:hs"));
        assert!(limit.await.is_err());
        assert_eq!(within(core.request()).await.unwrap().action, "members");
        let error = within(plugin.rooms()).await.unwrap_err();
        assert!(matches!(error, Error::Unusable));
        assert!(error.is_fatal());
    }

    #[tokio::test(start_paused = true)]
    async fn too_many_bytes_of_events_in_the_queue_are_an_overrun() {
        assert_eq!(MAX_PENDING_BYTES, 16 * 1024 * 1024);
        let (mut plugin, mut core) = ready().await;
        plugin.max_pending_bytes = 120;
        let (result, ()) = within(async {
            tokio::join!(plugin.rooms(), async {
                core.request().await.unwrap();
                // Each event is 53 bytes of JSON text. Two fit, the third does not.
                for _ in 0..3 {
                    core.event("REDACTION", json!(["!r:hs", "@u:hs", "$1"]))
                        .await;
                }
            })
        })
        .await;
        assert!(matches!(result, Err(Error::Overrun)));
        assert!(matches!(within(plugin.rooms()).await, Err(Error::Unusable)));
    }

    #[tokio::test(start_paused = true)]
    async fn events_that_went_out_of_the_queue_do_not_count() {
        let (mut plugin, mut core) = ready().await;
        plugin.max_pending_bytes = 120;
        for _ in 0..3 {
            let (result, ()) = within(async {
                tokio::join!(plugin.rooms(), async {
                    core.request().await.unwrap();
                    core.event("REDACTION", json!(["!r:hs", "@u:hs", "$1"]))
                        .await;
                    core.event("REDACTION", json!(["!r:hs", "@u:hs", "$1"]))
                        .await;
                    core.respond(Response::ok("rooms").with("rooms", json!([])))
                        .await;
                })
            })
            .await;
            assert!(result.is_ok());
            within(plugin.next_event()).await.unwrap();
            within(plugin.next_event()).await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn next_event_gives_an_event() {
        let (mut plugin, mut core) = ready().await;
        core.event("CONNECT", json!([])).await;
        assert_eq!(
            within(plugin.next_event()).await.unwrap(),
            PluginEvent::Connect
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_response_with_no_request_is_a_protocol_error() {
        let (mut plugin, mut core) = ready().await;
        core.respond(Response::ok("rooms")).await;
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Unusable)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn bytes_that_are_no_frame_and_a_close_end_the_client() {
        let (mut plugin, mut core) = ready().await;
        core.bytes(b"nonsense").await;
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Unusable)
        ));

        let (mut plugin, core) = ready().await;
        drop(core);
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Closed)
        ));
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Unusable)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn the_queue_is_given_out_on_a_client_that_is_not_usable() {
        let (mut plugin, mut core) = ready().await;
        let (result, ()) = within(async {
            tokio::join!(plugin.rooms(), async {
                core.request().await.unwrap();
                core.event("CONNECT", json!([])).await;
                core.respond(Response::ok("members")).await;
            })
        })
        .await;
        assert!(matches!(result, Err(Error::Protocol(_))));
        assert_eq!(
            within(plugin.next_event()).await.unwrap(),
            PluginEvent::Connect
        );
        assert!(matches!(
            within(plugin.next_event()).await,
            Err(Error::Unusable)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_next_event_loses_nothing() {
        let (mut plugin, mut core) = ready().await;
        let frame = hera_proto::frame::encode_frame(r#"{"event":"CONNECT","params":[]}"#).unwrap();
        let (first, second) = frame.split_at(10);
        core.bytes(first).await;
        let limit = tokio::time::timeout(Duration::from_secs(5), plugin.next_event());
        assert!(limit.await.is_err());
        core.bytes(second).await;
        assert_eq!(
            within(plugin.next_event()).await.unwrap(),
            PluginEvent::Connect
        );
    }

    /// Runs one method against the scripted core, which checks the request and answers.
    macro_rules! exchange {
        ($plugin:ident, $core:ident, $call:expr, $action:expr, $params:expr, $response:expr) => {{
            let (result, ()) = within(async {
                tokio::join!($call, async {
                    let request = $core.request().await.unwrap();
                    assert_eq!(request.action, $action);
                    assert_eq!(serde_json::Value::from(request.params), $params);
                    $core.respond($response).await;
                })
            })
            .await;
            result.unwrap()
        }};
    }

    #[tokio::test(start_paused = true)]
    async fn each_method_sends_its_request_and_reads_its_response() {
        let (mut plugin, mut core) = ready().await;
        let ok = Response::ok;
        exchange!(
            plugin,
            core,
            plugin.subscribe(&["MESSAGE"]),
            "subscribe",
            json!(["MESSAGE"]),
            ok("subscribe")
        );
        exchange!(
            plugin,
            core,
            plugin.unsubscribe(&["MESSAGE"]),
            "unsubscribe",
            json!(["MESSAGE"]),
            ok("unsubscribe")
        );
        let options = CommandOptions {
            admin_only: true,
            rooms: None,
        };
        exchange!(
            plugin,
            core,
            plugin.register_command("ping", &options),
            "command",
            json!(["ping", {"admin_only": true}]),
            ok("command")
        );
        exchange!(
            plugin,
            core,
            plugin.message("!r", "hi"),
            "message",
            json!(["!r", "hi"]),
            ok("message")
        );
        exchange!(
            plugin,
            core,
            plugin.message_formatted("!r", "hi", "<b>hi</b>"),
            "message_formatted",
            json!(["!r", "hi", "<b>hi</b>"]),
            ok("message_formatted")
        );
        exchange!(
            plugin,
            core,
            plugin.reply("!r", "$e", "pong"),
            "reply",
            json!(["!r", "$e", "pong"]),
            ok("reply")
        );
        exchange!(
            plugin,
            core,
            plugin.react("!r", "$e", "+1"),
            "react",
            json!(["!r", "$e", "+1"]),
            ok("react")
        );
        exchange!(
            plugin,
            core,
            plugin.redact("!r", "$e", Some("spam")),
            "redact",
            json!(["!r", "$e", "spam"]),
            ok("redact")
        );
        let rooms = exchange!(
            plugin,
            core,
            plugin.rooms(),
            "rooms",
            json!([]),
            ok("rooms").with("rooms", json!(["!a", "!b"]))
        );
        assert_eq!(rooms, ["!a", "!b"]);
        let admin = exchange!(
            plugin,
            core,
            plugin.is_admin("@u"),
            "is_admin",
            json!(["@u"]),
            ok("is_admin").with("is_admin", json!(true))
        );
        assert!(admin);
        let members = exchange!(
            plugin,
            core,
            plugin.members("!r"),
            "members",
            json!(["!r"]),
            ok("members")
                .with("members", json!(["@a", "@b"]))
                .with("room", json!("!r"))
        );
        assert_eq!(members, ["@a", "@b"]);
        let value = exchange!(
            plugin,
            core,
            plugin.config("key"),
            "config",
            json!(["key"]),
            ok("config").with("value", json!("v"))
        );
        assert_eq!(value, "v");
        let value = exchange!(
            plugin,
            core,
            plugin.property_get("k"),
            "property",
            json!(["get", "k"]),
            ok("property").with("value", json!(null))
        );
        assert_eq!(value, None);
        exchange!(
            plugin,
            core,
            plugin.property_set("k", "v"),
            "property",
            json!(["set", "k", "v"]),
            ok("property")
        );
        exchange!(
            plugin,
            core,
            plugin.property_delete("k"),
            "property",
            json!(["delete", "k"]),
            ok("property")
        );
        let keys = exchange!(
            plugin,
            core,
            plugin.property_keys("pre"),
            "property",
            json!(["keys", "pre"]),
            ok("property").with("keys", json!(["pre.a"]))
        );
        assert_eq!(keys, ["pre.a"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_response_of_another_shape_ends_the_client() {
        let (mut plugin, mut core) = ready().await;
        let (result, ()) = within(async {
            tokio::join!(plugin.rooms(), async {
                core.request().await.unwrap();
                core.respond(Response::ok("rooms").with("rooms", json!("!a")))
                    .await;
            })
        })
        .await;
        assert!(matches!(result, Err(Error::Protocol(_))));
        assert!(matches!(within(plugin.rooms()).await, Err(Error::Unusable)));
    }
}
