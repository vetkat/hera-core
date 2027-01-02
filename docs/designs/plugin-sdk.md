# `hera-rs`: the plugin SDK for Rust

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted. The design had five EGM rounds. The last one found no Blocker and no Major.
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

A plugin is a separate process that connects to the core over TCP and speaks the wire protocol.
Today a plugin author must write the framing, the JSON and the order of the parameters by hand.
This design is task T13 of the
[implementation plan](../superpowers/plans/2026-06-26-hera-core.md). It adds the crate
`hera-rs`, a library for plugins in Rust. A plugin calls `message(room, body)` and the library
does the protocol.

The plan for T13 is out of date. Its list of methods is older than the protocol
hardening, the runtime and the `busy` response. A later note under its heading states the rule
for the wait before a new connection, but the list of methods does not follow it. The plan
also leaves five decisions open. The Problem section lists them. This
design replaces the text of the plan for T13.

### Terms

* **Core**: the daemon `hera`.
* **Request**: what a plugin sends to the core, such as `message`. The wire field is `do`.
* **Response**: the answer of the core to one request. It has the field `success`, and the
  field `did` repeats the name of the request.
* **Event**: what the core sends to a plugin with no request, such as `MESSAGE`. It has the
  field `event`.
* **Frame**: one JSON text on the connection, with its size in front. The crate `hera-proto`
  encodes and decodes frames.
* **Hello**: the first request of a connection. It carries the plugin token, the plugin id
  and a version text.
* **Client**: a value of the type `Plugin`. It holds one connection to the core.
* **Router**: the pure function `decide` of the core. It reads each request and decides the
  answer. **Runtime**: the loop of the core that calls the router and does what it decides.
* **Property store**: a small key-value store that the core keeps for each plugin.
* **Kani**: a model checker for Rust. A Kani harness proves a rule for every input of a small
  function. [`docs/verification.md`](../verification.md) lists the harnesses.
* **Crate text**: the documentation at the top of `src/lib.rs`, which `cargo doc` shows as the
  first page of the crate.
* **The issue**: [issue 6](https://github.com/vetkat/hera-core/issues/6), which asks for T13.

## The Problem

The old plan gives a list of methods and one test. It does not decide these points:

1. **Responses and events share one connection.** While a plugin waits for the response to
   `rooms`, a `MESSAGE` event can arrive first. The plan does not say what happens to it.
2. **A refused hello gives no response.** The core closes the connection and gives no reason.
   [Hello](#hello) lists the causes. The
   [protocol hardening](protocol-hardening.md) asks the SDK to wait before it connects again,
   longer each time. The note in the plan repeats that rule. The methods of the plan give no
numbers for the wait, no way to connect again and no error that tells a refusal from
another failure.
3. **A send can fail with `busy`.** Since the [runtime](runtime.md), `ok` for a send means that
   the send is in the queue of the core. When 64 sends wait, the response is the failure
   `busy`. A `members` request gets the same failure when the queue is full. The plugin must
   be able to tell this failure from the others.
4. **A plugin can cancel a call.** A plugin can put a time limit around a call. If the limit ends
   the call after the request left and before the response came, the response arrives later.
   The client must not take it as the answer to the next request.
5. **Where the test runs.** The issue asks for a test of the client against the real
   `SocketServer`. The tests of this project use no real network. The function that serves a
   connection from memory, `SocketServer::accept_loop`, is visible only inside `hera-core`.

The plan also uses `anyhow` for errors. A plugin must react to the kind of error (`busy`,
refused, closed), so the library needs an error type of its own.

## Goals

* A plugin author writes no framing and no JSON for the 16 operations that the router knows
  after `hello`. They are 13 request names, and the request `property` has 4 operations. The
  old plan names 7 of the 16. The others cost one builder and one reader each,
  and a library that lacks half of the protocol sends its user back to raw JSON.
* A public method `request` sends any request by name. A plugin can use a request of a newer
  core that this library does not know.
* The client sends `hello` at once after it connects. The core ends a connection that makes no
  request within 10 seconds.
* An event that arrives while the client waits for a response is not lost and not reordered.
* Each failure is a value of one error type. No input of the core makes the library panic.
* After a call that the plugin cancelled or that failed on the connection, the client
  refuses each later call. It never gives a response to the wrong request.
* A plugin can connect again with a wait that grows from 1 second to 60 seconds. A plugin
  whose connections end soon after each hello waits too.
* A plugin that waits for events learns within about one minute that the machine of the core
  failed.
* The tests use no real network and no real clock.
* A test drives the client against the real `SocketServer` and the real runtime loop.

## Non-Goals

* **Requests from two tasks at once.** Each call takes `&mut self`. A plugin is a loop that
  takes an event and answers it.
* **A second try after `busy` inside the library.** The plugin knows if a late message is
  still worth sending. The library only names the failure.
* **A time limit for a request.** The plugin can wrap a call in `tokio::time::timeout`. Only
  the tries of the `Connector` have a time limit of their own.
* **A ping from the plugin.** The protocol ping is an idea in the roadmap.
* **A random part in the wait.** It spreads many clients that start at one moment. A bot has a
  few plugins.
* **SDKs for other languages**, and a release to crates.io.
* **The reference plugin.** That is T14.

## Open Questions

None for the maintainer. The defaults of this design that the maintainer can change are the
limits in the table under [Limits](#limits).

## Critical User Journeys (CUJs)

### CUJ 1: A plugin answers a command

Julia writes a plugin that answers `!ping`. Her program connects, registers the command `ping`
and waits for events. A user writes `!ping` in a room. The client gives her the event
`Command` with the room and the event id as named fields. She calls `reply`, and the answer
appears in the room.

### CUJ 2: An event arrives in the middle of a request

The plugin of Julia also counts messages in the property store. It calls `property_get`. Before
the response comes, the core sends two `MESSAGE` events. The call returns the stored value. The
next two calls of `next_event` give the two events, in the order in which the core sent them.

### CUJ 3: The old copy of the plugin still holds the id

The machine of Julia lost power, and her plugin starts again on a second machine. The core
still holds the old connection, so it closes the new one with no response. The client reports
that the core refused the hello. This plugin uses a `Connector` from its start, because it
must wait for the core. The `Connector` waits 1 second, then 2, then 4. TCP keepalive ends the old connection
in the core after about one minute, and the next try connects.

### CUJ 4: The homeserver is slow

The plugin sends a message while 64 sends wait in the core. The call returns an error, and
`is_busy()` on it is true. A `members` request at that moment gets the same error. The plugin waits and sends again, or drops the message. The
connection stays usable.

### CUJ 5: A time limit ends a call

The plugin wraps `members` in a time limit of 5 seconds. The limit ends the call. The next call
that sends a request returns the error `Unusable`. `is_fatal()` on it is true. The plugin
gives the client to `Connector::reconnect`, which drops it and connects again.

## Technical Plan (Architecture)

### The crate

`crates/hera-rs` is a new member of the workspace. It depends on `hera-proto`, `tokio`,
`serde_json`, `thiserror`, `tracing` and `socket2`. It does not depend on `hera-core`: a plugin must not
build the Matrix client.

The crate has a pure part and a thin part that does I/O:

```mermaid
flowchart LR
    P[plugin code] -- call --> C[Plugin: I/O]
    C -- builds --> R[request: pure]
    C -- bytes --> I[Inbox: pure]
    I -- response or event --> C
    C -- typed --> E[PluginEvent: pure]
    C <-- frames --> K[core]
```

### The pure part

These functions and types do no I/O. Unit tests call them with plain values.

* **Request builders.** One function for each request builds a `hera_proto::message::Request`
  from typed arguments. Example: `reply(room, event_id, body)` gives the request `reply` with
  the three parameters in the order of the router.
* **`Inbox`.** It holds the bytes that arrived and that nothing used yet. `extend(bytes)`
  adds bytes. `next()` gives the next complete frame as `Inbound::Response` or
  `Inbound::Event`, or `None` when the buffer has no complete frame. It finds the frame with
  `hera_proto::frame::frame_bounds`.

  It removes line ends in front of a frame as they arrive, as the reader of the core does.
  So a peer that sends only line ends does not fill the buffer. A JSON object with the field `event` is an event. A JSON
  object with the field `success` is a response. Anything else is a protocol error.
* **Response readers.** One function for each request that returns data takes the `Response`
  and gives the typed value. Example: the response to `rooms` gives `Vec<String>`. A response
  with `success: false` gives `Error::Failed`. A response that lacks its field, or has it with
  the wrong type, gives `Error::Protocol`.
* **`PluginEvent::from_event`.** It turns an `Event` into a typed event. See
  [Events](#events).
* **`retry_delay(failures)`.** The wait before the next try, after `failures` tries in a row
  that gave no connection of one minute or more. It is 1 second for 1 failure and doubles with each failure,
  up to 60 seconds. For 0 failures it is zero.

  A Kani harness proves four
  rules for every `u32` `n`. The function does not panic. The result is at most 60 seconds.
  It is at least 1 second for `n > 0`. And
  `retry_delay(n) <= retry_delay(n.saturating_add(1))`.
* **`Hello::new(token, plugin_id, version)`.** It holds the three texts of the hello. See
  [Hello](#hello).

### The client

`Plugin<S>` holds a stream `S`, an `Inbox`, a queue of events that wait, and a flag that says
if the client is usable. `S` is any type with `AsyncRead + AsyncWrite + Unpin`. The tests give
it one end of `tokio::io::duplex`, which is a connection in memory. A real plugin gives it a
`TcpStream`.

```rust
pub async fn connect(addr: &str, hello: &Hello) -> Result<Plugin<TcpStream>, Error>;

impl Connector {
    pub fn new(addr: &str, hello: Hello) -> Self;
    pub async fn connect(&mut self) -> Plugin<TcpStream>;
    pub async fn reconnect(&mut self, old: Plugin<TcpStream>) -> Plugin<TcpStream>;
}

impl<S: AsyncRead + AsyncWrite + Unpin> Plugin<S> {
    pub async fn handshake(stream: S, hello: &Hello) -> Result<Self, Error>;
    pub async fn next_event(&mut self) -> Result<PluginEvent, Error>;
    pub async fn request(&mut self, action: &str, params: Vec<Value>) -> Result<Response, Error>;
    // One method for each request. See the table.
}
```

| Method | Request and parameters | Returns, from the response field |
| --- | --- | --- |
| `subscribe(&[&str])` | `subscribe`, the event names | `()` |
| `unsubscribe(&[&str])` | `unsubscribe`, the event names | `()` |
| `register_command(keyword, &CommandOptions)` | `command`, `[keyword, {"admin_only": bool, "rooms": [..]}]` | `()` |
| `message(room, body)` | `message`, `[room, body]` | `()` |
| `message_formatted(room, plain, html)` | `message_formatted`, `[room, plain, html]` | `()` |
| `reply(room, event_id, body)` | `reply`, `[room, event_id, body]` | `()` |
| `react(room, event_id, emoji)` | `react`, `[room, event_id, emoji]` | `()` |
| `redact(room, event_id, Option<reason>)` | `redact`, `[room, event_id]` or `[room, event_id, reason]` | `()` |
| `rooms()` | `rooms`, no parameters | `Vec<String>` from `rooms` |
| `is_admin(user_id)` | `is_admin`, `[user_id]` | `bool` from `is_admin` |
| `members(room)` | `members`, `[room]` | `Vec<String>` from `members` |
| `config(key)` | `config`, `[key]` | `String` from `value` |
| `property_get(key)` | `property`, `["get", key]` | `Option<String>` from `value`, where `null` is `None` |
| `property_set(key, value)` | `property`, `["set", key, value]` | `()` |
| `property_delete(key)` | `property`, `["delete", key]` | `()` |
| `property_keys(prefix)` | `property`, `["keys", prefix]` | `Vec<String>` from `keys` |

The router (`decide_authed_request` in `crates/hera-core/src/router.rs`) and the runtime
(`property_response` and `members_response` in `runtime.rs`) are the source of this table. The
test against the real core fails when the two drift apart.

The key `rooms` of the command options is left out when `CommandOptions::rooms` is `None`.

`CommandOptions` has `admin_only: bool` and `rooms: Option<Vec<String>>`. Its default is a
command for every user in every room of the bot.

`property_set` takes the value as text. The core stores text, and `property_get` returns text.

The four property methods send the request `property`, and `did` of their responses is
`property`.

`ok` from `message`, `message_formatted`, `reply`, `react` and `redact` means that the send is
in the queue of the core. It does not mean that the message reached the room. The crate text
says so.

### One request

`request(action, params)` does these steps. Each method of the table calls it.

1. If the client is not usable, return `Error::Unusable`.
2. Encode the request as a frame. If it does not fit in a frame, return `Error::TooLarge`.
   The client wrote nothing, so it stays usable.
3. Mark the client as not usable.
4. Write the frame.
5. Take frames from the `Inbox` until a response arrives. Read from the stream only when the
   `Inbox` has no complete frame. Put each event that arrives first at the end of the queue
   of events. If the events in the queue then hold more than `MAX_PENDING_BYTES`, return
   `Error::Overrun`.
6. If `did` of the response is not `action`, return `Error::Protocol`. One exception: when a
   response is too large for a frame, the core answers with a failure and cuts `did` to its
   first 64 characters. So for an `action` of more than 64 characters, `did` can also be
   those first 64 characters.
7. Mark the client as usable again, and return the response.

The rule behind the steps: the client is not usable from the moment before the first wait
until a complete response to this request arrived. So a call that the plugin cancels in step 4 or 5
leaves the client not usable. A call that fails in step 4, 5 or 6 does the same.

A method of the table then reads the response:

* `success: false` gives `Error::Failed`. That is a complete answer, and the client stays
  usable.
* A response that lacks the field of the request, or has it with the wrong type, gives
  `Error::Protocol`, and the method marks the client as not usable. A core that answers in
  another shape is not the core that this library knows.

The client sends one request and reads its response before it sends the next one. The core
gives one response to each request of a connection with a good hello, or it closes the
connection. So the client needs no rule for the order of responses.

When the stream ends, the error is `Error::Closed`, also when it ends inside a frame.

### Events

`next_event` does these steps:

1. If the queue of events is not empty, return its first event. This works on a client that
   is not usable too, so the events that arrived before a failure are not lost.
2. If the client is not usable, return `Error::Unusable`.
3. Take the next frame from the `Inbox`. Read from the stream only when the `Inbox` has no
   complete frame. An event can be there already, from the read that brought a response. An
   event is the result. A response
   here has no request: mark the client as not usable and return `Error::Protocol`. Bytes
   that are no frame, a read error and the end of the stream mark the client as not usable
   too.

A plugin can cancel `next_event` at any point with no loss. Its only point of waiting is one read
from the stream, and bytes that were read are in the `Inbox` before the next wait. A plugin
can use it in `tokio::select!` beside a timer.

`PluginEvent` is an enum with `#[non_exhaustive]`:

| Variant | Fields |
| --- | --- |
| `Message` | `room`, `sender`, `body`, `event_id`, `sender_is_admin`, `formatted_html: Option`, `thread_root: Option` |
| `Command` | `keyword`, `room`, `sender`, `args: Vec<String>`, `event_id`, `sender_is_admin` |
| `Reaction` | `room`, `sender`, `target_event_id`, `emoji`, `sender_is_admin` |
| `Redaction` | `room`, `sender`, `redacted_event_id` |
| `Connect` | none |
| `Disconnect` | none |
| `Other(Event)` | the event as the core sent it |

The fields of a variant are the parameters of the event, in this order on the wire. `args`
is a JSON array of texts. The two `Option` fields are `null` on the wire when they are
absent. The source is `decide_matrix` and `dispatch_command` in `router.rs`.

`from_event` gives a named variant when the name of the event is known and the parameters
that the variant needs have the right types. It ignores more parameters at the end: the
[versioning rules](../versioning.md) let a minor version add an optional parameter. Each other
event becomes `Other`. So a newer core does not break an older plugin, and no event is lost.

`Connect` and `Disconnect` tell that the bot got or lost its connection to the homeserver.
Every connection with a good hello gets them, with no subscription.

### Hello

`Hello::new(token, plugin_id, version)` holds the plugin token, the plugin id and a version
text. The version text is the version of the plugin. The core does not read it today. Its
`Debug` text shows the plugin id and the version and hides the token. The `Connector` keeps
the `Hello`, because it sends it again.

`Plugin::handshake` writes the hello frame at once and reads the response. The results:

* A response with `success: true`: the client is ready.
* A response with `success: false`: `Error::Failed`.
* The connection ends before a complete response arrived, also inside a frame:
  `Error::Refused`. The core gives no reason, so the
  text of the error lists the causes:
  * the token is wrong
  * the plugin id is empty or has a dot
  * another connection has the plugin id
  * the hello is larger than 4096 bytes
  * the core has 64 connections
* Anything else: `Error::Protocol` or `Error::Io`.

"The connection ends" has three forms. The stream can end, or a read or a write can fail
with `ConnectionReset`, `ConnectionAborted` or `BrokenPipe`. At its limit of 64 connections the
core drops a new connection and does not read the hello. The plugin then sees the end of the
stream or a reset, which depends on the timing. All three forms give `Error::Refused`. A stream in memory shows only the first form,
so a unit test gives `handshake` a stream whose read or write fails with those errors.

The library checks neither the plugin id nor the size of the hello. Both rules are in the
core, and a copy in the library could drift from them.

### A new connection

A private function `open(addr)` opens a TCP connection and turns on TCP keepalive. Each
connection of the library comes from it.

`connect(addr, hello)` calls `open` and then `handshake`. It tries once and has no time
limit of its own. A plugin calls it at its start. A wrong token gives an error at once. An
address that does not answer gives one after the time limit of the system.

Keepalive uses the numbers of the core. The first probe comes after 30 seconds of silence.
Then one probe comes each 10 seconds. After 3 probes with no answer the connection ends.

Without keepalive, a plugin that waits in `next_event` sends nothing and never learns that the
machine of the core failed. With it the read fails after about one minute. `open` logs an
error of the system call and does not return it: the connection works without keepalive.

No test covers `open`, because it needs a real socket. It is a few lines. The three numbers are a copy of private constants of the core
(`KEEPALIVE_IDLE`, `KEEPALIVE_INTERVAL` and `KEEPALIVE_PROBES` in `socket.rs`). If the copy
drifts, each side still finds a dead peer, only after another time.

A `Connector` is for a plugin that runs for a long time. `Connector::connect` tries until a
hello succeeds, so it returns no error. The `Connector` holds two values between calls: the
count of failures, and the time of its last good hello (`Option<tokio::time::Instant>`, so the
paused clock of the tests moves it).

1. Take the time of the last good hello out of the `Connector`. If the `Connector` has no time, do
   nothing: that is the first call, or a call after one that the plugin cancelled. If the connection lasted
   less than 60 seconds, count one failure more. If it lasted 60 seconds or more, set the
   count to zero.
2. Wait `retry_delay(failures)`.
3. Call `open` and do the handshake, with a time limit of 15 seconds for both. On success,
   put the time in the `Connector` and return the client.
4. If not, count one failure more, log a warning and go to step 2. The warning has the error,
   or the text `no answer in 15 seconds` when the time limit ended the try.

The count does not pass `u32::MAX`.

A plugin can cancel `Connector::connect`. The count stays as it was at that moment. A try
that did not end does not count.

`Connector::reconnect(old)` drops the client `old` and then does the steps of `connect`. The
order matters. The core keeps the first connection of a plugin id and refuses a second one.
A client that is not usable still holds its connection, and the machine of the plugin still
answers the keepalive probes for it. So a plugin that connects again before it drops the old
client gets a refusal for ever. `reconnect` takes the old client by value, so a plugin cannot get
the order wrong.

The core frees a plugin id when its loop handles the end of the old connection. The new hello
comes on another connection and can arrive first. The core then refuses the first try of
`reconnect`, and the next try, after the wait of step 2, succeeds.

In the loop of the crate text, the first client comes from `connect`, so the `Connector` has
no time of a good hello for it. If that first connection ends soon, the first `reconnect` has
no wait. That is one try with no wait in the life of a plugin.

Step 1 is for a plugin whose connection ends soon after each good hello. Without it such a
plugin would connect again with no wait, for ever.

The time limit of step 3 is for a core that accepts the connection and never answers. Without
it one try would wait for ever and no second try would come. The core has no time limit for
its answer to a hello. It answers at once when its loop runs. The 15 seconds are a choice of
this library.

Some causes never heal: a wrong token, a plugin id with a dot, an address that does not
exist. The `Connector` cannot tell them from a cause that heals, so it tries for ever, at most
once each minute after the first tries. The core logs each refused hello, and the plugin logs
each failed try. The crate text tells the author to call `connect` once first.

The work is in a private function that takes a source of streams. `Connector` gives it
`open`. The tests give it streams in memory, on the paused clock of tokio.

The subscriptions and the commands belong to a connection in the core. After a new connection
the plugin must subscribe and register again. The crate text shows the loop:

```rust
let hello = Hello::new(token, "ping", "1.0");
let mut plugin = hera_rs::connect(addr, &hello).await?;
let mut connector = Connector::new(addr, hello);
loop {
    if let Err(error) = serve(&mut plugin).await {
        tracing::warn!(%error, "the connection to the core ended");
    }
    plugin = connector.reconnect(plugin).await;
}
```

### Errors

`Error` is one enum with `#[non_exhaustive]`:

| Variant | Meaning | Client usable after it |
| --- | --- | --- |
| `Io(std::io::Error)` | A read or a write failed. | No |
| `Closed` | The core closed the connection. | No |
| `Refused` | The connection ended before a complete response to the hello arrived. | No client exists |
| `Protocol(String)` | The core sent bytes that are not a frame, a response or an event, or a response to another request. | No |
| `Overrun` | The events in the queue hold more than `MAX_PENDING_BYTES`. | No |
| `Unusable` | An earlier call failed on the connection or was cancelled. | No |
| `Failed { action, error }` | The core answered `success: false`. `action` is the name of the request. | Yes |
| `TooLarge` | The request does not fit in a frame of 1 MiB. | Yes |

`Error::is_busy()` is true for `Failed` with the error text `busy`. That text is part of the
wire protocol.

`Error::is_fatal()` is true for `Io`, `Closed`, `Protocol`, `Overrun` and `Unusable`. For each
of them the plugin does the same thing: it drops the client and connects again.

### Limits

| Name | Value | Why |
| --- | --- | --- |
| `MAX_PENDING_BYTES` | 16 MiB: the sum of the sizes of the JSON texts of the events in the queue. Each entry of the queue keeps its size, which is added when the event goes in and taken off when it goes out. | The queue of events grows only while a request waits for its response, because the client then reads each frame. A `members` request behind 64 sends can wait long. The limit of the core, 256 frames, does not help here: it counts frames that the plugin has not read. |
| first wait | 1 second | Short enough for a core that starts a moment after the plugin. |
| longest wait | 60 seconds | Keepalive of the core frees a dead plugin id after about one minute ([protocol hardening](protocol-hardening.md)). |
| lasting connection | 60 seconds | A connection that lasted this long was a good one. |
| time limit of one try | 15 seconds | A choice of this library. The core answers a hello at once when its loop runs. |

### The tests

The unit tests of `hera-rs` cover the pure part with plain values. For the client they use a
scripted core. It is a task that holds the other end of a `tokio::io::duplex` stream. It reads
frames and writes the bytes that the test chose. This shows the cases that the real core
cannot show on demand:

* an event before a response
* a response with the wrong `did`
* bytes that are no frame
* `busy`
* a close at each point

The test against the real core is in `hera-core`, in a new test module
`crates/hera-core/src/sdk_tests.rs`. `hera-core` gets `hera-rs` as a dev-dependency. The test
starts `SocketServer::accept_loop` with streams in memory and `runtime::run` with `FakeMatrix`
and `MemStore` (the fakes of the core for the homeserver and the property store), as the test
`a_burst_of_500_messages_reaches_a_plugin_that_reads` already does. Then it drives a `Plugin`.

The test is inside `src/` because `accept_loop` is visible only in the crate. The dependency
has one direction in each build: `hera-rs` never depends on `hera-core`.

| What | Scripted core (`hera-rs`) | Real core (`hera-core`) |
| --- | --- | --- |
| CUJ 1, a command and a reply | | yes: `reply` returns when the send is in the queue, so the test calls `members` next and then looks at `FakeMatrix`. One worker does both in order. |
| CUJ 2, events before a response | yes | yes: the test puts two Matrix messages in the input queue of the runtime before the client sends its request |
| CUJ 3, a second client with the same id gets `Refused` | a close after the hello | yes |
| CUJ 3, the waits of the `Connector` | yes, on the paused clock | |
| The `Connector`: a short connection counts as a failure, 60 seconds set the count to zero, 15 seconds for a try with no answer, a cancelled call | yes, on the paused clock | |
| `reconnect` drops the old client first | yes: the source of streams sees the old stream closed | In part. `reconnect` needs a real socket, so the test shows the rule under it: while the old `Plugin` lives, a `handshake` with the same id gives `Refused`. After the test drops it, a `handshake` with the same id succeeds. The test tries again until the core handled the disconnect. |
| The forms of a refusal | yes: a stream whose read or write fails | |
| CUJ 4, `busy` | yes | |
| CUJ 5, a cancelled call gives `Unusable` | yes | |
| Each request of the table, once | the builders and the readers | yes |
| A wrong token gives `Refused` | | yes |
| Wrong bytes, a wrong `did`, a close at each point, `Overrun` | yes | |

Each test runs on the paused clock of tokio with a time limit, so a wait that never ends
fails at once.

### Verification

`retry_delay` gets one Kani harness (see [The pure part](#the-pure-part)). It is the rule
that keeps a plugin from connecting without a pause. The Kani job runs 19 harnesses today: 11
in `hera-proto` and 8 in `hera-core`. With this one it runs
`cargo kani -p hera-proto -p hera-core -p hera-rs` and expects 20.
[`docs/verification.md`](../verification.md) gets the new line.

The job is in `.github/workflows/verify.yml`, a protected path. `CLAUDE.md` tells the author
of a harness to raise the expected number there. The new `-p hera-rs` is one step more. The
maintainer allowed changes to CI for this work and asked for a formal proof of each relevant
part. The pull request of this task makes the change and says so.

The `Inbox` has no Kani harness. It calls `frame_bounds`, which has its harnesses in
`hera-proto`, and `serde_json`, on which Kani does not finish. Unit tests give it each kind of
wrong input, and a test feeds it each split of a stream of frames.

## Alternatives Considered

### Alternative A: Pair a late response with its request

The client could stay usable after a cancelled call. It would keep a list of the requests
whose responses are still to come, and drop those responses when they arrive.

* **Pros**: A plugin keeps its connection, its subscriptions and its commands after a time
  limit.
* **Cons**: Two responses with the same `did` can only be told apart by their order. The
  `members` response comes from a worker and can pass other responses. The rule for the order
  would be a new contract between the core and each SDK.
* **Reason for Rejection**: A wrong pairing gives a plugin the answer to another question.
  The `Unusable` rule is one flag and cannot pair wrongly. If plugins with time limits lose
  their connection often, this alternative is the next step.

### Alternative B: A reader half and a writer half

`Plugin` could split into a half that reads events and a half that sends requests, for two
tasks.

* **Pros**: A plugin can send while it waits for an event.
* **Cons**: The halves need a task or a lock between them to bring each response to its
  caller. That is more code and more states than the whole client of this design.
* **Reason for Rejection**: No plugin needs it yet. T14 is a loop.

### Alternative C: The reader in `hera-proto`, for the core and the SDK

The [plugin socket design](plugin-socket.md) left this to T13 (its Alternative E).

* **Pros**: One piece of code finds frames in a buffer for both sides.
* **Cons**: A reader that gives each payload as text would serve both sides. It would hold
  about fifteen lines: a call of `frame_bounds`, a `drain`, and the removal of line ends. The
  rule of the core for the first frame works on the buffer before a frame is complete. So the
  core would still need its own code around the shared reader. The reader would be public API
  of `hera-proto`, with a Kani harness.
* **Reason for Rejection**: The shared part is too small to be worth a public contract. The
  same holds for `tokio_util::codec::FramedRead`, which the plugin socket design (its
  Alternative F) also left to T13: it is a new dependency for those fifteen lines.

### Alternative D: `next_event` returns the raw `Event`

That is what the old plan says.

* **Pros**: Less API.
* **Cons**: Each plugin then reads parameters by position: the room of a `COMMAND` is
  parameter 1, and the room of a `MESSAGE` is parameter 0. That is the mistake an SDK exists
  to prevent.
* **Reason for Rejection**: The typed event costs one pure function. `Other` keeps the raw
  event for what the library does not know.

### Alternative E: The library sends again after `busy`

* **Pros**: The simple plugin needs no code for `busy`.
* **Cons**: The library would hold a call for an unknown time, and a late answer in a chat
  can be worse than none.
* **Reason for Rejection**: The plugin knows the worth of its message. The library does not.

### Alternative G: The library checks the size of the hello

The core closes a connection whose first frame has more than 4096 bytes. The library could
refuse such a hello with an error of its own.

* **Pros**: The author reads the reason.
* **Cons**: A constant that must follow the core, one more error, and a test that compares
  the two numbers. A token has at most 1024 characters, so only a very long plugin id or
  version text reaches the limit.
* **Reason for Rejection**: The text of `Refused` names this cause. That is enough for a case
  this rare.

### Alternative H: A limit on the number of events in the queue

* **Pros**: Simpler to count.
* **Cons**: An event can be 1 MiB, so 1024 events can be 1 GiB.
* **Reason for Rejection**: The limit exists for memory, so it counts bytes.

### Alternative F: The test in `hera-rs`, with `accept_loop` made public

* **Pros**: The test is beside the code that it tests.
* **Cons**: `hera-core` would get a public function that exists for tests, and `hera-rs`
  would build `matrix-sdk` for its tests.
* **Reason for Rejection**: The test module in `hera-core` needs no new public API.

## Risks & Mitigations

* **Risk:** an author uses only the `Connector` and mistypes the token. The plugin then tries
  for ever and shows nothing without a log subscriber. **Mitigation:** the crate text starts
  with `connect`, which fails at once.
* **Risk:** the core gets a new event or a new parameter. **Mitigation:** `Other`, and the
  rule that the library ignores more parameters at the end.
* **Risk:** a plugin author reads `ok` from `message` as a receipt. **Mitigation:** the text
  of each send method and the crate text say what `ok` means.
* **Risk:** a plugin waits for ever for a response when the core process hangs and its machine
  still answers. Keepalive does not see this. **Mitigation:** the plugin can use a time limit
  around a request. CUJ 5 shows the result. For a plugin that only waits for events, the
  protocol ping in the roadmap is the answer.
* **Risk:** the Kani job gets slower with a third crate. **Mitigation:** the harness is on
  integers. The plan measures the job before and after.

## Future Improvements

* Alternative A or B, when a plugin needs it.
* The protocol ping.
* A release of `hera-proto` and `hera-rs` to crates.io.

## Detailed Implementation Plan

The plan is in
[`docs/superpowers/plans/2027-01-02-plugin-sdk.md`](../superpowers/plans/2027-01-02-plugin-sdk.md).
