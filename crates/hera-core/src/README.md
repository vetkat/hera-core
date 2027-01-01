# hera-core source

## Overview

The router and the property store of the Hera core. `decide` in `router.rs` takes the router state
and one input, and returns a list of actions. An input is a plugin that connects, disconnects or sends a request, or
an event from Matrix. An action is something for the caller to do: write to a plugin, send to
Matrix, use the property store, look up room members or close a connection. The router does none
of these itself. `state.rs`, `input.rs` and `action.rs` hold the types.

`traits.rs` holds the trait `PropertyStore`, the key-value store for the state of plugins.
`store.rs` holds its two implementations: `SqliteStore` for production and `MemStore` for tests.
Nothing connects the store to the router yet.

`socket.rs` holds the plugin socket. `SocketServer` accepts TCP connections, gives each a number,
turns the bytes of a plugin into `Input` values and sends them into a channel. `Writers` is the
table of open connections; it implements the trait `PluginSocket` of `traits.rs`, which the
runtime will use to send a frame to a plugin or to close a connection. Nothing connects the socket
to the router yet.

The runtime and the Matrix transport are not in this directory yet. The tasks T11 and T12 in
[ROADMAP.md](../../../ROADMAP.md) add them. The designs are in
[docs/designs/property-store.md](../../../docs/designs/property-store.md) and
[docs/designs/plugin-socket.md](../../../docs/designs/plugin-socket.md).

## Interface

`lib.rs`

- `pub mod action`, `pub mod input`, `pub mod router`, `pub mod socket`, `pub mod state`,
  `pub mod store`, `pub mod traits`. The crate root re-exports nothing.

`router.rs`

- `pub fn decide(state: &mut RouterState, input: Input) -> Vec<Action>`: the only public function.

`state.rs`

- `pub type ConnId = u64`
- `pub struct CommandReg { pub admin_only: bool, pub rooms: Option<BTreeSet<String>> }`
- `pub struct Connection { pub plugin_id: Option<String>, pub authed: bool, pub subscriptions: BTreeSet<String>, pub commands: BTreeMap<String, CommandReg> }`
- `pub struct RouterState { pub plugin_token: String, pub command_prefix: String, pub admins: BTreeSet<String>, pub rooms: BTreeSet<String>, pub config: BTreeMap<String, String>, pub connections: BTreeMap<ConnId, Connection> }`

`input.rs`

- `pub enum Input { PluginConnected(ConnId), PluginDisconnected(ConnId), PluginRequest(ConnId, Request), Matrix(MatrixInput) }`.
  `Input` and `MatrixInput` implement `Debug` and `PartialEq`.
- `pub enum MatrixInput { Message { room, sender, body, event_id, formatted_html, thread_root }, Reaction { room, sender, target_event_id, emoji }, Redaction { room, sender, redacted_event_id }, Connected, Disconnected }`

`action.rs`

- `pub enum Action { ToPlugin(ConnId, Vec<u8>), Matrix(MatrixAction), Property { conn, did, op }, MembersQuery { conn, did, room }, CloseConnection(ConnId) }`
- `pub enum MatrixAction { Message { room, body }, MessageFormatted { room, plain, html }, Reply { room, in_reply_to, body }, React { room, target, emoji }, Redact { room, target, reason } }`
- `pub enum PropertyOp { Get { key }, Set { key, value }, Delete { key }, Keys { prefix } }`

`traits.rs`

- `pub trait PropertyStore: Send + Sync`, with asynchronous methods:
  - `get(&self, key: &str) -> anyhow::Result<Option<String>>`
  - `set(&self, key: &str, value: &str) -> anyhow::Result<()>`
  - `delete(&self, key: &str) -> anyhow::Result<()>`
  - `keys(&self, prefix: &str) -> anyhow::Result<Vec<String>>`
- `pub trait PluginSocket: Send + Sync`, with methods that return at once and give no error:
  - `send(&self, conn: ConnId, frame: Vec<u8>)`
  - `close(&self, conn: ConnId)`

`socket.rs`

- `pub struct SocketServer`, with `Clone`. A copy shares the numbers and the table.
  - `SocketServer::new(inbound: mpsc::Sender<Input>) -> Self`
  - `SocketServer::writers(&self) -> Writers`
  - `SocketServer::run(self, listener: TcpListener)`, asynchronous. It never returns.
- `pub struct Writers`, with `Clone` and `Default`. It implements `PluginSocket`.

`store.rs`

- `pub struct MemStore`, with `Default`. It implements `PropertyStore`.
- `pub struct SqliteStore`. It implements `PropertyStore`.
  - `SqliteStore::open(path: &Path) -> anyhow::Result<Self>`
  - `SqliteStore::open_in_memory() -> anyhow::Result<Self>`

Requests that a plugin can send. `decide_hello` handles `hello`, `decide_command_reg` handles
`command`, `decide_property` handles `property`, and `decide_authed_request` handles the others:

| Request | Parameters | Result |
| --- | --- | --- |
| `hello` | token, plugin id | Authenticates the connection. |
| `subscribe`, `unsubscribe` | event names | Changes the subscriptions of the connection. |
| `command` | keyword, optional `{admin_only, rooms}` | Registers a command keyword. |
| `message` | room, body | `MatrixAction::Message` |
| `message_formatted` | room, plain, html | `MatrixAction::MessageFormatted` |
| `reply` | room, event id, body | `MatrixAction::Reply` |
| `react` | room, event id, emoji | `MatrixAction::React` |
| `redact` | room, event id, optional reason | `MatrixAction::Redact` |
| `rooms` | none | Response field `rooms`, from `RouterState::rooms`: the rooms that the bot works in. |
| `is_admin` | user id | Response field `is_admin`. |
| `members` | room id | `Action::MembersQuery`. The caller sends the response. |
| `config` | key | Response field `value`, from `RouterState::config`. |
| `property` | `get` or `delete` and a key; `set`, a key and a value; `keys` and an optional prefix | `Action::Property`. The caller sends the response. |
| any other | | Failure response `unknown request`. |

Events that the router sends to plugins: `MESSAGE`, `REACTION`, `REDACTION`, `COMMAND`, `CONNECT`
and `DISCONNECT`.

## Invariants

- Before a correct `hello`, every other request closes the connection (`decide_request`).
- When `decide` returns `CloseConnection` for a connection, that connection is no longer in the
  state. A request for a connection that is not in the state gives no action. So nothing that a
  connection sends is handled after the router asked for its close (`decide`, `decide_request`).
- At most one connection has a given plugin id. A correct `hello` with an id that another
  connection has closes that other connection: the new one wins (`decide_hello`).
- `hello` is valid once. On an authenticated connection it gets the failure response
  `already authenticated`, and the connection stays as it is.
- `RouterState::rooms` is an allow-list of room ids. A message, a reaction or a redaction in
  another room gives no action (`decide_matrix`). A request `message`, `message_formatted`,
  `reply`, `react`, `redact` or `members` for another room gets the failure response
  `room not allowed` and has no other effect (`in_allowed_room`). An empty list allows no room.
- With an empty `command_prefix`, no message is a command. `MESSAGE` events are still sent.
- `hello` is refused, and the connection closed, when the configured token is empty, the token
  differs, the plugin id is empty or the plugin id contains a dot (`decide_hello`). The dot rule
  keeps the property keys of two plugins apart.
- A new connection starts unauthenticated. A disconnect removes the connection (`decide`).
- Each property key or prefix in an `Action::Property` is `<plugin_id>.` followed by the text from
  the plugin. The plugin id comes from the connection, not from the request (`decide_property`).
- `get`, `set` and `delete` need a key that is not empty. `keys` accepts an empty or absent
  prefix, which gives `<plugin_id>.` (`decide_property`).
- A command with `admin_only` is never sent to a plugin when the sender is not in
  `RouterState::admins`. One dispatch sends at most one `permission denied` message to the room
  (`dispatch_command`). This gate holds for `COMMAND` only: a subscriber to `MESSAGE` still gets
  the message.
- A command with `rooms` is dispatched only in those rooms. The room check comes before the admin
  check (`dispatch_command`).
- A command keyword is a string that is not empty (`decide_command_reg`).
- `MESSAGE`, `REACTION` and `REDACTION` go only to authenticated connections that subscribed to
  that name (`subscribers`). `CONNECT` and `DISCONNECT` go to all authenticated connections
  (`broadcast`).
- An outbound request with bad parameters gives a failure response and no Matrix action. This
  check comes before the room check.
- A response that is larger than a frame is replaced by the failure response
  `response too large`, with at most the first 64 characters of `did`. An event that is larger
  than a frame is not sent to that plugin. Neither closes the connection. Any other response or
  event that cannot be encoded closes it (`reply`, `event_to`).
- `PropertyStore::keys(prefix)` returns each stored key that starts with `prefix`, compared byte
  for byte, and no other key. `_`, `%`, letter case and a zero byte have no special meaning. The
  keys are full keys, in ascending byte order. An empty prefix returns all keys. The shared test
  cases in `store.rs` and a random comparison of `SqliteStore` with `MemStore` check this.
- `PropertyStore::delete` of a key that does not exist succeeds.
- The store does not know about plugins. The router adds `<plugin_id>.` to each key.
- For each connection the socket sends one `PluginConnected`, then each request in the order of
  the plugin, then one `PluginDisconnected`, and nothing after that. The connection is in the
  table of `Writers` before `PluginConnected` is sent (`SocketServer::serve`).
- Frames for one connection are written in the order of the `send` calls.
- `send` and `close` never wait. A `send` to a connection that does not exist, and a `close` of
  one, do nothing.
- The limits of one connection: the reader holds at most 7 + `MAX_FRAME` bytes and one read of
  8 KiB; a size of more than 7 digits ends the connection (a rule of the codec); 256 frames can
  wait for the plugin,
  and one frame more closes the connection; the write of one frame has 10 seconds.
- The limits for a peer that has not made a request: at most 64 connection tasks exist, and a
  connection more is dropped when it arrives, with no word to the runtime; a connection ends
  when it has given no complete request 10 seconds after its `PluginConnected`, and bytes that
  arrive do not move that time; the payload of the first frame is at most 4096 bytes, however
  the peer splits it. After the first request, a connection has no time limit and the size
  limit is `MAX_FRAME`.
- A close by the core, from `close` or from a full queue, drops the frames in the queue and the
  bytes that are read after it.
- Bytes that are not a frame, and a payload that is not a request, end the connection with no
  response.
- The socket never logs bytes of a frame. The first frame of a plugin holds the token.
- Lints: `#![deny(missing_docs)]` in `lib.rs`; the workspace lints forbid `unsafe` and deny
  `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.

Known limits. The code does not check these:

- Two processes that use one plugin id push each other out, each time one of them connects.
  The router cannot log; the runtime must report it.
- An entry of `RouterState::rooms` that is not a room id, such as an alias, matches no room, and
  the router cannot report it.
- `RouterState::config` must hold no secrets, because each authenticated plugin can read every
  entry. Only a doc comment says so.
- A peer without the token can hold all 64 places, 10 seconds each, and so keep plugins out.
  The port must be on a network that only plugins reach.
- The small size limit ends when the first request is read, not when the router accepts it. A
  peer without the token can send a small request and a frame of 1 MiB behind it, before the
  close of the router arrives.
- A connection that said `hello` can be silent for ever. Nothing ends it.
- A connection that waits to give `PluginConnected` to a full channel holds its place with no
  time limit.
- The queue of a connection is bounded in frames, not in bytes. Accepted: the frames come from
  the router, and the codec builds none larger than `MAX_FRAME` and its digits.
- When the socket closes a connection whose queue is full, the router does not hear of it until
  `PluginDisconnected`. Requests that were read before that close are still handled.
- A connection ends at once after a close, except that a write in progress can take 10 seconds
  and that the task can wait for the runtime to take requests. The last frames before a close can
  be lost.
- `SocketServer::run`, which joins the TCP listener to the accept loop, has no test. The loop has.

## Side Effects

- The router has none outside the process: no I/O, no global state, no clock and no logging.
- `SqliteStore` reads and writes one SQLite database: a file for `open`, memory for
  `open_in_memory`. A call blocks the thread until SQLite returns. `MemStore` keeps its data in
  memory.
- `decide` changes the `RouterState` that the caller passes in: the connections, their
  authentication, their subscriptions and their commands.
- Writes to plugin sockets, Matrix sends, property-store operations, member lookups and
  connection closes are returned as `Action` values. The caller performs them.
- `SocketServer::run` accepts TCP connections on the listener that the caller gives it, and starts
  one tokio task for each. A task reads and writes its connection and sends `Input` values into
  the inbound channel. When that channel is full, the task waits and reads no more.
- The socket is the first code of the crate that logs, with `tracing`: a connect and a disconnect
  with its cause at `info`, a full queue and an error of `accept` at `warn`.

## Verification

- Run: `cargo test -p hera-core`
- The tests in `socket.rs` use in-memory streams and the paused clock of tokio. No test opens a
  real socket. The accept loop is tested through `accept_loop`, which takes any source of
  connections. `run` only joins a `TcpListener` to that loop, and no test calls `run`.
