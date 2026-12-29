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

The runtime, the socket server and the Matrix transport are not in this directory yet. The tasks
T10 to T12 in [ROADMAP.md](../../../ROADMAP.md) add them. The design of the store is in
[docs/designs/property-store.md](../../../docs/designs/property-store.md).

## Interface

`lib.rs`

- `pub mod action`, `pub mod input`, `pub mod router`, `pub mod state`, `pub mod store`,
  `pub mod traits`. The crate root re-exports nothing.

`router.rs`

- `pub fn decide(state: &mut RouterState, input: Input) -> Vec<Action>`: the only public function.

`state.rs`

- `pub type ConnId = u64`
- `pub struct CommandReg { pub admin_only: bool, pub rooms: Option<BTreeSet<String>> }`
- `pub struct Connection { pub plugin_id: Option<String>, pub authed: bool, pub subscriptions: BTreeSet<String>, pub commands: BTreeMap<String, CommandReg> }`
- `pub struct RouterState { pub plugin_token: String, pub command_prefix: String, pub admins: BTreeSet<String>, pub rooms: BTreeSet<String>, pub config: BTreeMap<String, String>, pub connections: BTreeMap<ConnId, Connection> }`

`input.rs`

- `pub enum Input { PluginConnected(ConnId), PluginDisconnected(ConnId), PluginRequest(ConnId, Request), Matrix(MatrixInput) }`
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
| `rooms` | none | Response field `rooms`, from `RouterState::rooms`. |
| `is_admin` | user id | Response field `is_admin`. |
| `members` | room id | `Action::MembersQuery`. The caller sends the response. |
| `config` | key | Response field `value`, from `RouterState::config`. |
| `property` | `get` or `delete` and a key; `set`, a key and a value; `keys` and an optional prefix | `Action::Property`. The caller sends the response. |
| any other | | Failure response `unknown request`. |

Events that the router sends to plugins: `MESSAGE`, `REACTION`, `REDACTION`, `COMMAND`, `CONNECT`
and `DISCONNECT`.

## Invariants

- Before a correct `hello`, every other request closes the connection (`decide_request`).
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
- An outbound request with bad parameters gives a failure response and no Matrix action.
- If a response or event cannot be encoded, the connection is closed (`reply`, `event_to`).
- `PropertyStore::keys(prefix)` returns each stored key that starts with `prefix`, compared byte
  for byte, and no other key. `_`, `%`, letter case and a zero byte have no special meaning. The
  keys are full keys, in ascending byte order. An empty prefix returns all keys. The shared test
  cases in `store.rs` and a random comparison of `SqliteStore` with `MemStore` check this.
- `PropertyStore::delete` of a key that does not exist succeeds.
- The store does not know about plugins. The router adds `<plugin_id>.` to each key.
- Lints: `#![deny(missing_docs)]` in `lib.rs`; the workspace lints forbid `unsafe` and deny
  `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.

Known limits. The code does not check these:

- Two connections can use the same plugin id. They then share one key namespace.
- A correct `hello` for a connection id that is not in the state gets a success response, but no
  connection is made.
- A second `hello` on an authenticated connection gets `unknown request`.
- The target room of an outbound request is not checked against `RouterState::rooms`, and inbound
  events are not filtered by it.
- With an empty `command_prefix`, each message that is not blank is read as a command.
- `RouterState::config` must hold no secrets, because each authenticated plugin can read every
  entry. Only a doc comment says so.

## Side Effects

- The router has none outside the process: no I/O, no global state, no clock and no logging.
- `SqliteStore` reads and writes one SQLite database: a file for `open`, memory for
  `open_in_memory`. A call blocks the thread until SQLite returns. `MemStore` keeps its data in
  memory.
- `decide` changes the `RouterState` that the caller passes in: the connections, their
  authentication, their subscriptions and their commands.
- Writes to plugin sockets, Matrix sends, property-store operations, member lookups and
  connection closes are returned as `Action` values. The caller performs them.

## Verification

- Run: `cargo test -p hera-core`
