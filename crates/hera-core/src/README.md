# hera-core source

## Overview

The router and the property store of the Hera core. `decide` in `router.rs` takes the router state
and one input, and returns a list of actions. An input is a plugin that connects, disconnects or sends a request, or
an event from Matrix. An action is something for the caller to do: write to a plugin, send to
Matrix, use the property store, look up room members or close a connection. The router does none
of these itself. `state.rs`, `input.rs` and `action.rs` hold the types.

`traits.rs` holds the trait `PropertyStore`, the key-value store for the state of plugins.
`store.rs` holds its two implementations: `SqliteStore` for production and `MemStore` for tests.
The runtime performs the store actions of the router on it.

`socket.rs` holds the plugin socket. `SocketServer` accepts TCP connections, gives each a number,
turns the bytes of a plugin into `Input` values and sends them into a channel. `Writers` is the
table of open connections. It implements the trait `PluginSocket` of `traits.rs`. The runtime
uses that trait to send a frame to a plugin or to close a connection.

`matrix.rs` holds the Matrix transport. `MatrixClient` is one device of the Matrix account of the
bot, on the crate `matrix-sdk`. It turns the events of Matrix into `Input` values and sends them
into a channel. It implements the trait `MatrixTransport` of `traits.rs`. The runtime uses that
trait to send to a room and to look up the members of one. `FakeMatrix` in `traits.rs` is the
implementation for tests.

`runtime.rs` holds the loop. `run` owns the router state: for each input it calls `decide` and
performs each action. It waits for the property store. Sends to Matrix and member queries go
into a queue of 64 entries, and one worker performs them in order, so the loop never waits for
the homeserver.

`config.rs` reads the configuration from environment variables. `main.rs` is
the binary `hera`: it builds the real parts and runs them until SIGINT, SIGTERM or the end of
one part. No test runs `main.rs`.

The designs are in [docs/designs/runtime.md](../../../docs/designs/runtime.md),
[docs/designs/property-store.md](../../../docs/designs/property-store.md),
[docs/designs/plugin-socket.md](../../../docs/designs/plugin-socket.md),
[docs/designs/matrix-transport.md](../../../docs/designs/matrix-transport.md) and
[docs/designs/protocol-hardening.md](../../../docs/designs/protocol-hardening.md).

## Interface

`lib.rs`

- `pub mod action`, `pub mod config`, `pub mod input`, `pub mod matrix`, `pub mod router`, `pub mod runtime`, `pub mod socket`,
  `pub mod state`, `pub mod store`, `pub mod traits`. The crate root re-exports nothing.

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

- `pub enum Action { ToPlugin(ConnId, Vec<u8>), Matrix(MatrixAction), Send { conn, did, action }, Property { conn, did, op }, MembersQuery { conn, did, room }, CloseConnection(ConnId) }`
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

- `pub trait MatrixTransport: Send + Sync`, with asynchronous methods:
  - `send(&self, action: MatrixAction) -> anyhow::Result<()>`
  - `members(&self, room: &str) -> anyhow::Result<Vec<String>>`
- `pub struct FakeMatrix`, with `Default`. It implements `MatrixTransport`, for tests.
  - `sent(&self) -> Vec<MatrixAction>`: the actions that the fake got, in order.
  - `set_members(&self, room: &str, members: &[&str])`
  - `set_failing(&self, failing: bool)`: while set, `send` and `members` return an error.

`matrix.rs`

- `pub struct MatrixConfig { pub homeserver_url: String, pub user_id: String, pub device_id: String, pub access_token: String, pub store_dir: PathBuf, pub store_passphrase: String, pub recovery_key: Option<String> }`.
  Its `Debug` text shows no secret.
- `pub struct MatrixClient`, with `Clone`. It implements `MatrixTransport`.
  - `MatrixClient::connect(config: &MatrixConfig) -> anyhow::Result<Self>`
  - `MatrixClient::run_sync(&self, inbound: mpsc::Sender<Input>) -> anyhow::Result<()>`: call
    it once. It returns only with an error. To stop it, drop its future.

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
| `message` | room, body | `Action::Send` with `MatrixAction::Message`. The caller sends the response, as for each send below. |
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

`config.rs`

- `pub struct Config { matrix, plugin_token, property_db, listen_addr, admins, rooms, command_prefix }`.
  Its `Debug` text shows no secret.
  - `Config::from_env() -> Result<Config, ConfigError>` reads the environment of the process.
  - `Config::from_lookup(get) -> Result<Config, ConfigError>` is the same over a function, with
    no I/O.
  - `warnings(&self) -> Vec<String>`: the texts for an empty list of rooms, an empty command
    prefix and a listen address that is not loopback.
  - `router_state(&self) -> RouterState`: the state that the router starts with.
- `pub enum Lookup { Absent, NotText, Value(String) }`
- `pub enum ConfigError { Missing(name), NotText(name), Invalid(name, reason) }`. Its text names
  the variable and shows no value.

`runtime.rs`

- `pub struct Effects { socket, matrix, store }`: the three effect traits, each in an `Arc`.
- `pub async fn run(state: RouterState, inbound: mpsc::Receiver<Input>, effects: Effects)`. It
  returns when the senders closed `inbound` and the Matrix worker did what was in its queue. It
  starts no task.

## Invariants

The router changes the map of connections only through `hera_conn::connect`, `disconnect`,
`claim` and `forget`, which have a Verus proof. Do not write to `state.connections` in another
way.

[`docs/verification.md`](../../../docs/verification.md) names the check of each rule: a Kani
proof, the test over every reachable state of the router, or a unit test. When you change a
rule here, keep its proof or its test. Add a new kind of `Input` to the list of inputs of
`the_safety_rules_hold_in_every_reachable_state`.

- Before a correct `hello`, every other request closes the connection (`decide_request`).
- When `decide` returns `CloseConnection` for a connection, that connection is no longer in the
  state. A request for a connection that is not in the state gives no action. So the router
  handles nothing that a connection sends after the router asked for its close (`decide`,
  `decide_request`).
- At most one connection has a given plugin id. The router refuses a correct `hello` with an id
  that another connection has, and it closes the new connection: the first one stays
  (`decide_hello`). The id is free again when its connection left the state.
- `hello` is valid once. On an authenticated connection it gets the failure response
  `already authenticated`, and the connection stays as it is.
- `RouterState::rooms` is an allow-list of room ids. A message, a reaction or a redaction in
  another room gives no action (`decide_matrix`). A request `message`, `message_formatted`,
  `reply`, `react`, `redact` or `members` for another room gets the failure response
  `room not allowed` and has no other effect (`in_allowed_room`). An empty list allows no room.
- With an empty `command_prefix`, no message is a command. The router still sends `MESSAGE`
  events.
- The router refuses `hello`, and closes the connection, in four cases (`decide_hello`):
  - The configured token is empty.
  - The token differs.
  - The plugin id is empty.
  - The plugin id contains a dot. The dot rule keeps the property keys of two plugins apart.
- A new connection starts unauthenticated. A disconnect removes the connection (`decide`).
- Each property key or prefix in an `Action::Property` is `<plugin_id>.` followed by the text from
  the plugin. The plugin id comes from the connection, not from the request (`decide_property`).
- `get`, `set` and `delete` need a key that is not empty. `keys` accepts an empty or absent
  prefix, which gives `<plugin_id>.` (`decide_property`).
- A command with `admin_only` never goes to a plugin when the sender is not in
  `RouterState::admins`. One dispatch sends at most one `permission denied` message to the room
  (`dispatch_command`). This gate holds for `COMMAND` only: a subscriber to `MESSAGE` still gets
  the message.
- The router dispatches a command with `rooms` only in those rooms. The room check comes before
  the admin check (`dispatch_command`).
- A command keyword is a string that is not empty (`decide_command_reg`).
- `MESSAGE`, `REACTION` and `REDACTION` go only to authenticated connections that subscribed to
  that name (`subscribers`). `CONNECT` and `DISCONNECT` go to all authenticated connections
  (`broadcast`).
- An outbound request with bad parameters gives a failure response and no Matrix action. This
  check comes before the room check.
- The failure response `response too large` replaces a response that is larger than a frame,
  with at most the first 64 characters of `did`. An event that is larger than a frame does not
  go to that plugin. Neither closes the connection. Any other response or event that the codec
  cannot encode closes it (`reply`, `event_to`).
- `PropertyStore::keys(prefix)` returns each stored key that starts with `prefix`, compared byte
  for byte, and no other key. `_`, `%`, letter case and a zero byte have no special meaning. The
  keys are full keys, in ascending byte order. An empty prefix returns all keys. The shared test
  cases in `store.rs` and a random comparison of `SqliteStore` with `MemStore` check this.
- `PropertyStore::delete` of a key that does not exist succeeds.
- The store does not know about plugins. The router adds `<plugin_id>.` to each key.
- For each connection the socket sends one `PluginConnected`, then each request in the order of
  the plugin, then one `PluginDisconnected`, and nothing after that. The connection is in the
  table of `Writers` before the socket sends `PluginConnected` (`SocketServer::serve`).
- The socket writes the frames for one connection in the order of the `send` calls.
- `send` and `close` never wait. A `send` to a connection that does not exist, and a `close` of
  one, do nothing.
- The limits of one connection:
  - The reader holds at most 7 + `MAX_FRAME` bytes and one read of 8 KiB.
  - A size of more than 7 digits ends the connection (a rule of the codec).
  - 256 frames can wait for the plugin, and one frame more closes the connection.
  - The write of one frame has 10 seconds.
- The limits for a peer that made no request yet:
  - At most 64 connection tasks exist. The socket drops one connection more when it arrives,
    with no word to the runtime.
  - A connection ends when it gave no complete request 10 seconds after its `PluginConnected`.
    Bytes that arrive do not move that time.
  - The payload of the first frame is at most 4096 bytes, for each way that the peer can split
    it.

  After the first request, a connection has no time limit and the size limit is `MAX_FRAME`.
- A close by the core, from `close` or from a full queue, drops the frames in the queue and the
  bytes that the socket reads after it.
- Bytes that are not a frame, and a payload that is not a request, end the connection with no
  response.
- The socket never logs bytes of a frame. The first frame of a plugin holds the token.
- The bot has no password. `MatrixClient::connect` restores the session of one device from the
  user id, the device id and the access token of the configuration. It asks the homeserver
  whose token it is, and fails when the answer names another user or device. It uses the
  recovery key only when the device does not have the cross-signing keys.
- An event of Matrix gives an input only when all of these hold (`message_input`,
  `reaction_input`, `redaction_input`, `is_current`):
  - The bot did not send it.
  - Its time stamp differs at most 120 seconds from the clock, before or after.
  - For a message: its type is `m.text` and it is not an edit.

  Because of the age rule the bot does not answer old commands after a long stop.
- The transport does not filter by room. It gives the events of every room that the account
  is a member of, and the router filters with `RouterState::rooms`.
- `MatrixInput::Connected` comes once when `run_sync` starts and once for each change from a
  sync that failed to one that worked. `MatrixInput::Disconnected` comes once for each change
  the other way (`link_input`). The SDK tries a request three times before a sync counts as
  failed, so `Disconnected` can come minutes after the link went down.
- `run_sync` returns only when the homeserver refuses the access token. The client logs any
  other error of a sync, and the next sync starts after 5 seconds.
- `send` and `members` refuse a room id or an event id that is not valid, before any request.
  They also refuse a room that the bot is not a member of. Each has 30 seconds. After that the result of a
  `send` is not known.
- A reply carries the relation to its target and no quoted text (`outgoing`).
- `matrix.rs` is the only file that names a type of the SDK.
- Lints: `#![deny(missing_docs)]` in `lib.rs`. The workspace lints forbid `unsafe` and deny
  `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.

Known limits. The code does not check these:

- A plugin cannot connect again while the core still holds its old connection. When a plugin
  process ends, the core sees the end of the connection at once.

  When the machine or the network of the plugin fails, TCP keepalive ends the dead connection.
  The system probes a
  connection after 30 seconds without traffic. It ends the connection after 3 probes, 10
  seconds apart, without an answer. So the plugin cannot connect for about one minute.
  Keepalive does not see a plugin process that is alive and does nothing. It also does not see
  a dead plugin behind a proxy that answers the probes.
- A `hello` with a plugin id that is in use gets no response, as each `hello` that the router
  refuses. The connection closes. The router cannot log, so the runtime must report it.
- An entry of `RouterState::rooms` that is not a room id, such as an alias, matches no room, and
  the router cannot report it.
- `RouterState::config` must hold no secrets, because each authenticated plugin can read every
  entry. Only a doc comment says so.
- A peer without the token can hold all 64 places, 10 seconds each, and so keep plugins out.
  The port must be on a network that only plugins reach.
- The small size limit ends when the first request is read, not when the router accepts it. A
  peer without the token can send a small request and a frame of 1 MiB behind it, before the
  close of the router arrives.
- A connection that said `hello` can be silent for ever, while its machine answers the
  keepalive probes. Nothing in the protocol ends it.
- A connection that waits to give `PluginConnected` to a full channel holds its place with no
  time limit.
- A message that the bot can decrypt only later gives no input, and neither does one that it
  cannot decrypt at all.
- A command gets no answer when a user sends it while the bot does not run, or while the
  network is down, for more than 120 seconds. The limit is the constant `MAX_AGE` in
  `matrix.rs`, and the configuration cannot change it. The rule compares with the clock of the
  machine of the bot. So a clock that is wrong by more than 120 seconds makes the bot ignore
  every event.
- A reply of the bot shows no quoted text in a Matrix client that does not read the relation.
  A reply to a message in a thread does not go into the thread.
- The bot has no way to change the store passphrase. The SDK encrypts the store with a random
  key and keeps that key in each database file, wrapped with the passphrase. It has no call
  that wraps the key again. Today a new passphrase needs a new store directory and a new
  manual login, which makes a new device. The recovery key gives that device the cross-signing
  keys. A tool that wraps the key again, while the bot does not run, is an idea in
  [ROADMAP.md](../../../ROADMAP.md).
- The queue of a connection has a limit in frames and none in bytes. We accept this: the
  frames come from the router, and the codec builds none larger than `MAX_FRAME` and its
  digits.
- When the socket closes a connection whose queue is full, the router does not hear of it until
  `PluginDisconnected`. The router still handles the requests that the socket read before that
  close.
- A connection ends at once after a close, with two exceptions. A write in progress can take
  10 seconds. And the task can wait for the runtime to take requests. The last frames before
  a close can get lost.
- `SocketServer::run`, which joins the TCP listener to the accept loop and turns on keepalive,
  has no test: the tests use no real socket. The loop has tests. The keepalive settings were
  read back from a real socket by hand on 2027-01-01.

- The runtime never prints an action, a property value or the router state in a log line: they
  hold message text and the plugin token. The log shows the plugin id of a refused `hello`
  only in one case. The id is valid, has at most 64 characters and is not the token.
- The loop waits for the property store and never for Matrix. A full Matrix queue (64 entries)
  gives the failure `busy` for a send of a plugin and for a `members` request. `ok` for a send
  means that it is in the queue.
- The responses to one plugin come in the order of its requests, but for `members`, which names
  its room.

## Side Effects

- The router has none outside the process: no I/O, no global state, no clock and no logging.
- `SqliteStore` reads and writes one SQLite database: a file for `open`, memory for
  `open_in_memory`. A call blocks the thread until SQLite returns. `MemStore` keeps its data in
  memory.
- `decide` changes the `RouterState` that the caller passes in: the connections, their
  authentication, their subscriptions and their commands.
- `decide` returns writes to plugin sockets, Matrix sends, property-store operations, member
  lookups and connection closes as `Action` values. The caller performs them.
- `SocketServer::run` turns on TCP keepalive for each connection that it accepts.
- `SocketServer::run` accepts TCP connections on the listener that the caller gives it, and starts
  one tokio task for each. A task reads and writes its connection and sends `Input` values into
  the inbound channel. When that channel is full, the task waits and reads no more.
- `MatrixClient` talks to the homeserver over HTTPS: one long request for the sync at all
  times, and one request or more for each `send` and `members`. It reads the system clock for
  the age rule. It keeps the SDK store as SQLite files in `store_dir`, encrypted with the
  store passphrase. That store holds the encryption keys of the device. It logs with
  `tracing`: the joined rooms after the first sync at `info`, a sync that failed at `warn`.
- The socket is the first code of the crate that logs, with `tracing`. A connect and a
  disconnect with its cause are at `info`. A full queue and an error of `accept` are at `warn`.

## Verification

- Run: `cargo test -p hera-core`
- No test runs `MatrixClient`: `connect`, `run_sync`, `send` and `members` talk to a
  homeserver. The tests in `matrix.rs` run the pure functions that hold its rules
  (`is_current`, `message_input`, `reaction_input`, `redaction_input`, `link_input`,
  `outgoing`) and the `Debug` text of `MatrixConfig`. A check that the compiler does, and that
  never runs, proves that the futures of the client are `Send`.

  We tried the client by hand
  against a local homeserver on 2027-01-01. Two starts from one access token kept one device
  and its keys. The second start decrypted the messages that a user sent between the starts.
  The runbook of T16 repeats that test.
- The tests in `socket.rs` use in-memory streams and the paused clock of tokio. No test opens a
  real socket. The tests reach the accept loop through `accept_loop`, which takes any source of
  connections. `run` only joins a `TcpListener` to that loop, and no test calls `run`.
- The tests in `sdk_tests.rs` run the plugin SDK `hera-rs` against `accept_loop` and the
  runtime loop, with in-memory streams. They fail when the SDK and the core do not agree on a
  request, a response or an event.
- The tests in `ping_tests.rs` run the reference plugin `hera-plugin-ping` in the same way. A
  Matrix message `!ping` must give a reply `pong` at the fake homeserver.
