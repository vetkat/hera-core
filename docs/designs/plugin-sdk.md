# `hera-rs`: the plugin SDK for Rust

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

A plugin is a separate process that connects to the core over TCP and speaks the wire protocol.
Today a plugin author must write the framing, the JSON and the order of the parameters by hand.
This design is task T13 of the
[implementation plan](../superpowers/plans/2026-06-26-hera-core.md). It adds the crate
`hera-rs`, a library for plugins in Rust. A plugin calls `message(room, body)` and the library
does the protocol.

The plan for T13 is out of date. It was written before the protocol hardening, the runtime and
the `busy` response. It also leaves five decisions open. The Problem section lists them. This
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

## The Problem

The old plan gives a list of methods and one test. It does not decide these points:

1. **Responses and events share one connection.** While a plugin waits for the response to
   `rooms`, a `MESSAGE` event can arrive first. The plan does not say what happens to it.
2. **A refused hello gives no response.** The core closes the connection when the token is
   wrong, when the plugin id is not valid, or when another connection has the plugin id. The
   [protocol hardening](protocol-hardening.md) asks the SDK to wait before it connects again,
   longer each time. The plan has no such wait.
3. **A send can fail with `busy`.** Since the [runtime](runtime.md), `ok` for a send means that
   the send is in the queue of the core. When 64 sends wait, the response is the failure
   `busy`. The plugin must be able to tell this failure from the others.
4. **A call can be cancelled.** A plugin can put a time limit around a call. If the limit ends
   the call after the request left and before the response came, the response arrives later.
   The client must not take it as the answer to the next request.
5. **Where the test runs.** The issue asks for a test of the client against the real
   `SocketServer`. The tests of this project use no real network. The function that serves a
   connection from memory, `SocketServer::accept_loop`, is visible only inside `hera-core`.

The plan also uses `anyhow` for errors. A plugin must react to the kind of error (`busy`,
refused, closed), so the library needs an error type of its own.

## Goals

* A plugin author writes no framing and no JSON for the 16 requests that the router knows.
* The client sends `hello` at once after it connects. The core ends a connection that makes no
  request within 10 seconds.
* An event that arrives while the client waits for a response is not lost and not reordered.
* Each failure is a value of one error type. No input of the core makes the library panic.
* After a call that was cancelled or that failed on the connection, the client refuses each
  later call. It never gives a response to the wrong request.
* A plugin can connect again with a wait that grows from 1 second to 60 seconds.
* The tests use no real network and no real clock.
* A test drives the client against the real `SocketServer` and the real runtime loop.

## Non-Goals

* **Requests from two tasks at once.** Each call takes `&mut self`. A plugin is a loop that
  takes an event and answers it.
* **A second try after `busy` inside the library.** The plugin knows if a late message is
  still worth sending. The library only names the failure.
* **A time limit inside the library.** The plugin can wrap a call in `tokio::time::timeout`.
* **TCP keepalive or a ping from the plugin.** A plugin on the machine of the core learns of
  the end of the core from the system. The protocol ping is an idea in the roadmap.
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
that the core refused the hello and names the three possible causes. The plugin uses
`connect_retrying`: it waits 1 second, then 2, then 4. TCP keepalive ends the old connection
in the core after about one minute, and the next try connects.

### CUJ 4: The homeserver is slow

The plugin sends a message while 64 sends wait in the core. The call returns an error, and
`is_busy()` on it is true. The plugin waits and sends again, or drops the message. The
connection stays usable.

### CUJ 5: A call is cancelled

The plugin wraps `members` in a time limit of 5 seconds. The limit ends the call. The next call
on the client returns the error `Unusable`. The plugin drops the client and connects again.

## Technical Plan (Architecture)

### The crate

`crates/hera-rs` is a new member of the workspace. It depends on `hera-proto`, `tokio`,
`serde_json`, `thiserror` and `tracing`. It does not depend on `hera-core`: a plugin must not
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
* **`Inbox`.** It holds the bytes that arrived and are not used yet. `extend(bytes)` adds
  bytes. `next()` gives the next complete frame as `Inbound::Response` or `Inbound::Event`,
  or `None` when the buffer has no complete frame. It finds the frame with
  `hera_proto::frame::frame_bounds`. A JSON object with the field `event` is an event. A JSON
  object with the field `success` is a response. Anything else is a protocol error.
* **Response readers.** One function for each request that returns data takes the `Response`
  and gives the typed value. Example: the response to `rooms` gives `Vec<String>`. A response
  with `success: false` gives `Error::Failed`. A response that lacks its field, or has it with
  the wrong type, gives `Error::Protocol`.
* **`PluginEvent::from_event`.** It turns an `Event` into a typed event. See
  [Events](#events).
* **`retry_delay(attempt)`.** The wait before try number `attempt + 1` to connect. It is
  1 second for attempt 0 and doubles with each attempt, up to 60 seconds. A Kani harness proves
  for every `u32` that it does not panic, that the result is from 1 to 60 seconds, and that a
  later attempt never waits less.
* **`Hello::new(token, plugin_id, version)`.** It builds the hello request once and checks its
  size. See [Hello](#hello).

### The client

`Plugin<S>` holds a stream `S`, an `Inbox`, a queue of events that wait, and a flag that says
if the client is usable. `S` is any type with `AsyncRead + AsyncWrite + Unpin`. The tests give
it one end of `tokio::io::duplex`, which is a connection in memory. A real plugin gives it a
`TcpStream`.

```rust
pub async fn connect(addr: impl ToSocketAddrs, hello: &Hello) -> Result<Plugin<TcpStream>, Error>;
pub async fn connect_retrying(addr: impl ToSocketAddrs + Clone, hello: &Hello) -> Plugin<TcpStream>;

impl<S: AsyncRead + AsyncWrite + Unpin> Plugin<S> {
    pub async fn handshake(stream: S, hello: &Hello) -> Result<Self, Error>;
    pub async fn next_event(&mut self) -> Result<PluginEvent, Error>;
    // One method for each request. See the table.
}
```

| Method | Request | Returns |
| --- | --- | --- |
| `subscribe(&[&str])` | `subscribe` | `()` |
| `unsubscribe(&[&str])` | `unsubscribe` | `()` |
| `register_command(keyword, &CommandOptions)` | `command` | `()` |
| `message(room, body)` | `message` | `()` |
| `message_formatted(room, plain, html)` | `message_formatted` | `()` |
| `reply(room, event_id, body)` | `reply` | `()` |
| `react(room, event_id, emoji)` | `react` | `()` |
| `redact(room, event_id, Option<reason>)` | `redact` | `()` |
| `rooms()` | `rooms` | `Vec<String>` |
| `is_admin(user_id)` | `is_admin` | `bool` |
| `members(room)` | `members` | `Vec<String>` |
| `config(key)` | `config` | `String` |
| `property_get(key)` | `property get` | `Option<String>` |
| `property_set(key, value)` | `property set` | `()` |
| `property_delete(key)` | `property delete` | `()` |
| `property_keys(prefix)` | `property keys` | `Vec<String>` |

`CommandOptions` has `admin_only: bool` and `rooms: Option<Vec<String>>`. Its default is a
command for every user in every room of the bot.

`property_set` takes the value as text. The core stores text, and `property_get` returns text.

`ok` from `message`, `message_formatted`, `reply`, `react` and `redact` means that the send is
in the queue of the core. It does not mean that the message reached the room. The crate text
says so.

### One request

Each method does these steps:

1. If the client is not usable, return `Error::Unusable`.
2. Mark the client as not usable.
3. Encode the request as a frame and write it.
4. Read until a response arrives. Put each event that arrives first at the end of the queue
   of events.
5. Check that `did` of the response is the name of the request. If not, return
   `Error::Protocol`.
6. Mark the client as usable again.
7. Give the response to the response reader of the request.

Step 2 comes before the first point where the call can wait. So a call that is cancelled in
step 3 or 4 leaves the client not usable. A call that fails in step 3, 4 or 5 does the same.
A failure response of the core (`success: false`) is a complete answer: the client stays
usable, and the method returns `Error::Failed`.

The client sends one request and reads its response before it sends the next one. So it needs
no rule for the order of responses.

### Events

`next_event` gives the first event of the queue. If the queue is empty, it reads from the
stream until a complete event arrives. A response that arrives here has no request, so it is a
protocol error.

`next_event` can be cancelled at any point with no loss. Its only point of waiting is one read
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

`from_event` gives a named variant when the name of the event is known and the parameters
that the variant needs have the right types. More parameters at the end are ignored: the
[versioning rules](../versioning.md) let a minor version add an optional parameter. Each other
event becomes `Other`. So a newer core does not break an older plugin, and no event is lost.

`Connect` and `Disconnect` tell that the bot got or lost its connection to the homeserver.
Every connection with a good hello gets them, with no subscription.

### Hello

`Hello::new` builds the request `hello` with the token, the plugin id and the version text. It
returns `Error::HelloTooLarge` when the JSON text is larger than `MAX_HELLO`, 4096 bytes. The
core closes a connection whose first frame is larger, and gives no reason. The check in the
library gives the reason.

`Hello` keeps the token, because `connect_retrying` sends it again. Its `Debug` text shows
the plugin id and the version and hides the token.

`Plugin::handshake` writes the hello frame at once and reads the response. The three results:

* A response with `success: true`: the client is ready.
* The stream ends with no response: `Error::Refused`. Its text names the causes that the
  plugin cannot tell apart: the token is wrong, the plugin id is empty or has a dot, another
  connection has the plugin id, or the core has 64 connections.
* Anything else: `Error::Protocol` or `Error::Io`.

The library does not check the plugin id itself. The rule is in the router with a Kani proof,
and a copy in the library could drift from it.

### Connecting again

`connect(addr, hello)` opens a TCP connection, turns on `TCP_NODELAY` and calls `handshake`.
It tries once.

`connect_retrying(addr, hello)` tries until a hello succeeds. After failed try number `n`
(from 0) it logs a warning with the error and waits `retry_delay(n)`. It returns no error:
`Hello::new` already refused the one input that can never work, and each other failure can
heal. A plugin that wants to stop trying wraps the call in a time limit.

The work is in a private function `retrying(dial, hello)`, where `dial` gives the next stream.
`connect_retrying` gives it `TcpStream::connect`. The tests give it streams in memory, on the
paused clock of tokio.

A plugin with a wrong token tries for ever, at most once each minute after the first tries.
The core logs each refused hello, so the operator sees it.

The subscriptions and the commands belong to a connection in the core. After a new connection
the plugin must subscribe and register again. The crate text shows the loop:

```rust
loop {
    let mut plugin = hera_rs::connect_retrying(addr, &hello).await;
    if let Err(error) = serve(&mut plugin).await {
        tracing::warn!(%error, "the connection to the core ended");
    }
}
```

### Errors

`Error` is one enum with `#[non_exhaustive]`:

| Variant | Meaning | Client usable after it |
| --- | --- | --- |
| `Io(std::io::Error)` | A read or a write failed. | No |
| `Closed` | The core closed the connection. | No |
| `Refused` | The core closed the connection with no response to the hello. | No client exists |
| `Protocol(String)` | The core sent bytes that are not a frame, a response or an event, or a response to another request. | No |
| `Overrun` | More than `MAX_PENDING` events arrived while one request waited. | No |
| `Unusable` | An earlier call failed on the connection or was cancelled. | No |
| `Failed { action, error }` | The core answered `success: false`. | Yes |
| `HelloTooLarge` | The hello does not fit in 4096 bytes. | No client exists |
| `TooLarge` | The request does not fit in a frame of 1 MiB. | Yes |

`Error::is_busy()` is true for `Failed` with the error text `busy`. That text is part of the
wire protocol.

`TooLarge` is found before a byte is written, so the client stays usable.

### Limits

| Name | Value | Why |
| --- | --- | --- |
| `MAX_HELLO` | 4096 bytes | The limit of the core for the first frame (`MAX_FIRST_FRAME`). A test in `hera-core` fails when the two numbers differ. |
| `MAX_PENDING` | 1024 events | An event can be 1 MiB. Without a limit, a request that waits long lets the queue grow with no end. The core closes a plugin with 256 frames in its queue, so a plugin that reads is far from this limit. |
| first wait | 1 second | Short enough for a core that starts a moment after the plugin. |
| longest wait | 60 seconds | Keepalive frees a dead plugin id after about one minute. |
| read size | 8192 bytes | The same as the core. |

### The tests

The unit tests of `hera-rs` cover the pure part with plain values. For the client they use a
scripted core: a task that holds the other end of a `tokio::io::duplex` stream, reads frames
and writes the bytes that the test chose. This shows the cases that the real core cannot show
on demand: an event before a response, a response with the wrong `did`, bytes that are no
frame, `busy`, and a close at each point.

The test against the real core is in `hera-core`, in a new test module
`crates/hera-core/src/sdk_tests.rs`. `hera-core` gets `hera-rs` as a dev-dependency. The test
starts `SocketServer::accept_loop` with streams in memory and `runtime::run` with `FakeMatrix`
and `MemStore`, as the test `a_burst_of_500_messages_reaches_a_plugin_that_reads` already
does. Then it drives a `Plugin`. It covers CUJ 1, CUJ 2 and CUJ 3 (a second client with the
same id gets `Refused`), each request of the table once, and the equality of `MAX_HELLO` and
`MAX_FIRST_FRAME`.

The test is inside `src/` because `accept_loop` is visible only in the crate. The dependency
has one direction in each build: `hera-rs` never depends on `hera-core`.

Each test runs on the paused clock of tokio with a time limit, so a wait that never ends
fails at once.

### Verification

`retry_delay` gets one Kani harness (see [The pure part](#the-pure-part)). The Kani job then
runs `cargo kani -p hera-proto -p hera-core -p hera-rs` and expects 20 harnesses.
[`docs/verification.md`](../verification.md) gets the new line. The change to
`.github/workflows/verify.yml` is the one that `CLAUDE.md` asks for when a harness is added.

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
* **Cons**: The two readers share about ten lines: a call of `frame_bounds` and a `drain`.
  The rest differs. The core reads requests and has the rule for the first frame. The SDK
  reads responses and events. A shared reader would be public API of `hera-proto`.
* **Reason for Rejection**: The shared part is too small to be worth a public contract.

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

### Alternative F: The test in `hera-rs`, with `accept_loop` made public

* **Pros**: The test is beside the code that it tests.
* **Cons**: `hera-core` would get a public function that exists for tests, and `hera-rs`
  would build `matrix-sdk` for its tests.
* **Reason for Rejection**: The test module in `hera-core` needs no new public API.

## Risks & Mitigations

* **Risk:** a plugin that loses its connection right after each good hello connects again
  with no wait, because the wait grows only inside one call of `connect_retrying`.
  **Mitigation:** the core closes a good connection only for a plugin that is too slow or
  that breaks the protocol, and the library sends only valid frames. The core has a limit of
  64 connections. If this loop shows in a log, the fix is a wait that the caller keeps
  between calls.
* **Risk:** `MAX_HELLO` in the library and `MAX_FIRST_FRAME` in the core drift apart.
  **Mitigation:** the test in `hera-core` compares them.
* **Risk:** the core gets a new event or a new parameter. **Mitigation:** `Other`, and the
  rule that more parameters at the end are ignored.
* **Risk:** a plugin author reads `ok` from `message` as a receipt. **Mitigation:** the text
  of each send method and the crate text say what `ok` means.
* **Risk:** a plugin waits for ever for a response when the core hangs. **Mitigation:** the
  plugin can use a time limit. CUJ 5 shows the result. The protocol ping in the roadmap is the
  full answer.
* **Risk:** the Kani job gets slower with a third crate. **Mitigation:** the harness is on
  integers. The plan measures the job before and after.

## Future Improvements

* Alternative A or B, when a plugin needs it.
* TCP keepalive on the side of the plugin, with the protocol ping.
* A release of `hera-proto` and `hera-rs` to crates.io.

## Detailed Implementation Plan

The plan is in
[`docs/superpowers/plans/2027-01-02-plugin-sdk.md`](../superpowers/plans/2027-01-02-plugin-sdk.md).
